use std::sync::mpsc::Sender;
use std::thread;

use anyhow::Context;

use crate::app::effect::Effect;
use crate::app::model::{AppStatus, ConnectionState, Model, Overlay, StatusKey};
use crate::app::msg::{ConfigEditResult, IpcError, Msg, RoutingEditResult};
use crate::config::profile::{Config, ConfigFile};
use crate::config::repair::{self, ConfigIssue};
use crate::onboarding::{OnboardingProgress, OnboardingRecovery};
use crate::support_prompt::SupportPromptState;

use super::DaemonShared;
use super::effect::execute_daemon_effect;

#[derive(Debug)]
struct ConfigConflict {
    current: Box<Config>,
    paths: Vec<String>,
}

impl std::fmt::Display for ConfigConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "config conflicts at {}", self.paths.join(", "))
    }
}

impl std::error::Error for ConfigConflict {}

pub(super) struct UpdateBaseline {
    config: Config,
    support_prompt: SupportPromptState,
    onboarding: OnboardingProgress,
}

impl UpdateBaseline {
    pub(super) fn capture(model: &Model) -> Self {
        Self {
            config: model.config.clone(),
            support_prompt: model.support_prompt.clone(),
            onboarding: model.onboarding,
        }
    }
}

const COMMIT_ORDER: [ConfigFile; 2] = [ConfigFile::Settings, ConfigFile::Profiles];

fn save_effect(file: ConfigFile) -> Effect {
    match file {
        ConfigFile::Profiles => Effect::SaveProfiles,
        ConfigFile::Settings => Effect::SaveSettings,
    }
}

fn confirmed_state_effect(file: ConfigFile) -> Effect {
    match file {
        ConfigFile::Profiles => Effect::PersistConfirmedProfiles,
        ConfigFile::Settings => Effect::PersistConfirmedSettings,
    }
}

pub(super) fn persist_config_changes(
    model: &mut Model,
    before: UpdateBaseline,
    effects: &mut Vec<Effect>,
) {
    let requested: Vec<ConfigFile> = COMMIT_ORDER
        .into_iter()
        .filter(|file| effects.contains(&save_effect(*file)))
        .collect();
    let confirmed: Vec<ConfigFile> = COMMIT_ORDER
        .into_iter()
        .filter(|file| effects.contains(&confirmed_state_effect(*file)))
        .filter(|file| !requested.contains(file))
        .collect();
    effects.retain(|effect| {
        !COMMIT_ORDER
            .into_iter()
            .any(|file| *effect == confirmed_state_effect(file))
    });
    for file in confirmed {
        persist_confirmed_state(model, &before.config, file, effects);
    }
    if !requested.is_empty() {
        persist_requested_change(model, before, &requested, effects);
    }
}

fn persist_requested_change(
    model: &mut Model,
    before: UpdateBaseline,
    files: &[ConfigFile],
    effects: &mut Vec<Effect>,
) {
    let onboarding_transition = onboarding_transition(effects);
    let edited = model.config.clone();
    effects.retain(|effect| !files.iter().any(|file| *effect == save_effect(*file)));
    let mut committed = before.config.clone();
    for (index, file) in files.iter().enumerate() {
        if let Err(error) = commit_model_file(model, &before.config, *file) {
            model.replace_config_preserving_selection(committed);
            model.support_prompt = before.support_prompt;
            if let Some(recovery) = onboarding_transition {
                restore_onboarding_after_failure(model, before.onboarding, recovery);
            }
            let preserved = preserve_unsaved_files(&files[index..], &edited);
            report_save_failure(
                model,
                &format!("Configuration save failed: {error:#}; {preserved}"),
            );
            effects.retain(|effect| {
                matches!(effect, Effect::BroadcastState | Effect::AppendAppLog { .. })
            });
            ensure_broadcast(effects);
            return;
        }
        committed = committed.with_file_of(*file, &model.config);
    }
}

fn preserve_unsaved_files(files: &[ConfigFile], edited: &Config) -> String {
    files
        .iter()
        .map(
            |file| match crate::config::save_conflict_file(*file, edited) {
                Ok(path) => format!("unsaved {} preserved at {}", file.name(), path.display()),
                Err(error) => format!("unsaved {} preservation failed: {error:#}", file.name()),
            },
        )
        .collect::<Vec<_>>()
        .join("; ")
}

fn persist_confirmed_state(
    model: &mut Model,
    before: &Config,
    file: ConfigFile,
    effects: &mut Vec<Effect>,
) {
    if let Err(error) = commit_model_file(model, before, file) {
        model
            .unsaved_merge_base_mut(file)
            .get_or_insert_with(|| before.clone());
        report_save_failure(model, &format!("Configuration save failed: {error:#}"));
        ensure_broadcast(effects);
    }
}

fn commit_model_file(model: &mut Model, before: &Config, file: ConfigFile) -> anyhow::Result<()> {
    let base = model.unsaved_merge_base(file).unwrap_or(before).clone();
    let config = commit_file_change(model, file, &base, &model.config)?;
    model.replace_config_preserving_selection(config);
    *model.unsaved_merge_base_mut(file) = None;
    Ok(())
}

fn report_save_failure(model: &mut Model, message: &str) {
    model.set_status(StatusKey::Config, AppStatus::Error(message.to_string()));
    crate::services::log_tailer::append_app_log("ERROR", message);
}

fn ensure_broadcast(effects: &mut Vec<Effect>) {
    if !effects.contains(&Effect::BroadcastState) {
        effects.push(Effect::BroadcastState);
    }
}

fn with_file_on_disk(
    config: &Config,
    base: &Config,
    file: ConfigFile,
    contents: Option<&[u8]>,
    path: &std::path::Path,
) -> anyhow::Result<Config> {
    Ok(match (file, contents) {
        (ConfigFile::Profiles, Some(bytes)) => {
            config.with_profiles(crate::config::read_profiles_document(bytes, path)?)
        }
        (ConfigFile::Profiles, None) => config.with_profiles(Default::default()),
        (ConfigFile::Settings, Some(bytes)) => {
            config.with_settings(crate::config::read_settings_document(bytes, path)?)
        }
        (ConfigFile::Settings, None) => config.with_settings(base.settings_document()),
    })
}

pub(super) fn commit_file_change(
    model: &Model,
    file: ConfigFile,
    base: &Config,
    edited: &Config,
) -> anyhow::Result<Config> {
    prepare_file_change(model, file, base, edited)?.save()
}

struct PreparedFile {
    file: ConfigFile,
    path: std::path::PathBuf,
    expected: Option<Vec<u8>>,
    merged: Config,
}

impl PreparedFile {
    fn save(self) -> anyhow::Result<Config> {
        crate::config::save_file_at_revision(
            self.file,
            &self.path,
            &self.merged,
            self.expected.as_deref(),
        )?;
        Ok(self.merged)
    }
}

fn prepare_file_change(
    model: &Model,
    file: ConfigFile,
    base: &Config,
    edited: &Config,
) -> anyhow::Result<PreparedFile> {
    anyhow::ensure!(
        !model.persistence_blocked(file),
        "{} previously failed to load",
        file.name()
    );
    let path = crate::config::config_file_path(file)?;
    let expected = match std::fs::read(&path) {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error).context("Failed to read config revision"),
    };
    let current = with_file_on_disk(edited, base, file, expected.as_deref(), &path)?;
    let mut merged = crate::config::merge::merge_file(file, base, &current, edited).map_err(
        |error| match error {
            crate::config::merge::MergeError::Conflicts(paths) => {
                anyhow::Error::new(ConfigConflict {
                    current: Box::new(current.clone()),
                    paths,
                })
            }
            error => anyhow::Error::new(error),
        },
    )?;
    merged.settings.kill_switch = edited.settings.kill_switch;
    merged.normalize();
    merged.validate_file(file)?;
    Ok(PreparedFile {
        file,
        path,
        expected,
        merged,
    })
}

pub(super) fn report_uncommitted_save(model: &mut Model) {
    model.set_status(
        StatusKey::Config,
        AppStatus::Error("Configuration save failed: uncommitted save effect".into()),
    );
}

pub(super) fn persist_support_prompt(
    model: &mut Model,
    previous: SupportPromptState,
    reopen_prompt: bool,
) {
    let result = crate::paths::support_prompt_path()
        .context("Failed to determine support prompt state path")
        .and_then(|path| crate::support_prompt::save_at(&path, &model.support_prompt));
    if let Err(error) = result {
        model.support_prompt = previous;
        if reopen_prompt && model.support_prompt.is_due(jiff::Timestamp::now()) {
            model.overlay = Overlay::Support;
        }
        let message = format!("Support prompt save failed: {error:#}");
        model.set_status(StatusKey::Config, AppStatus::Error(message.clone()));
        crate::services::log_tailer::append_app_log("ERROR", &message);
    }
}

pub(super) fn persist_onboarding(
    model: &mut Model,
    previous: OnboardingProgress,
    recovery: OnboardingRecovery,
) {
    let result = crate::paths::onboarding_path()
        .context("Failed to determine onboarding state path")
        .and_then(|path| crate::onboarding::save_at(&path, &model.onboarding.state));
    match result {
        Ok(()) => arm_support_prompt_after_onboarding(model),
        Err(error) => {
            restore_onboarding_after_failure(model, previous, recovery);
            let message = format!("Onboarding progress save failed: {error:#}");
            model.set_status(StatusKey::Config, AppStatus::Error(message.clone()));
            crate::services::log_tailer::append_app_log("ERROR", &message);
        }
    }
}

pub(super) fn restore_onboarding_after_failure(
    model: &mut Model,
    previous: OnboardingProgress,
    recovery: OnboardingRecovery,
) {
    model.onboarding.state = previous.state;
    model.onboarding.awaiting = None;
    match recovery {
        OnboardingRecovery::RestoreCard => {
            model.overlay = Overlay::Onboarding(model.onboarding.step());
            model.onboarding.card_pending = false;
        }
        OnboardingRecovery::WaitForIdle => model.onboarding.card_pending = true,
    }
}

fn onboarding_transition(effects: &[Effect]) -> Option<OnboardingRecovery> {
    effects.iter().find_map(|effect| match effect {
        Effect::PersistOnboarding { recovery, .. } => Some(*recovery),
        _ => None,
    })
}

fn arm_support_prompt_after_onboarding(model: &mut Model) {
    let Some(completed_at) = model.onboarding.state.completed_at else {
        return;
    };
    let previous = model.support_prompt.clone();
    if model.support_prompt.schedule_initial(completed_at) {
        persist_support_prompt(model, previous, false);
    }
}

pub(super) fn save_conflict(
    model: &mut Model,
    file: ConfigFile,
    edited: Box<Config>,
    conflicts: Vec<String>,
) {
    match crate::config::save_conflict_file(file, &edited) {
        Ok(path) => model.set_status(
            StatusKey::Config,
            AppStatus::Error(format!(
                "Configuration edit failed: conflicts at {}; edited version saved to {}",
                conflicts.join(", "),
                path.display()
            )),
        ),
        Err(error) => model.set_status(
            StatusKey::Config,
            AppStatus::Error(format!(
                "Configuration edit failed: conflicts at {}; edited version save failed: {error:#}",
                conflicts.join(", ")
            )),
        ),
    }
}

pub(super) fn commit_edited(
    tx: &Sender<Msg>,
    model: &mut Model,
    shared: &DaemonShared,
    file: ConfigFile,
    base: Box<Config>,
    edited: Box<Config>,
    reply_requested: bool,
) -> ConfigEditResult<Config> {
    let mut edited_for_commit = (*edited).clone();
    edited_for_commit.settings.kill_switch = model.config.settings.kill_switch;
    let result = commit_file_change(model, file, &base, &edited_for_commit);
    match result {
        Ok(config) => {
            for nested in crate::app::update::handle_config_edit_saved(model, file, config) {
                execute_daemon_effect(nested, tx, model, shared, false);
            }
            ConfigEditResult::Saved
        }
        Err(error) => {
            if reply_requested {
                return match error.downcast::<ConfigConflict>() {
                    Ok(conflict) => ConfigEditResult::Conflict {
                        current: conflict.current,
                        paths: conflict.paths,
                    },
                    Err(error) => ConfigEditResult::Failed {
                        message: format!("{error:#}"),
                    },
                };
            }
            let message = match crate::config::save_conflict_file(file, &edited) {
                Ok(path) => format!(
                    "Configuration edit failed: {error:#}; edited version saved to {}",
                    path.display()
                ),
                Err(save_error) => format!(
                    "Configuration edit failed: {error:#}; edited version preservation failed: {save_error:#}"
                ),
            };
            model.set_status(StatusKey::Config, AppStatus::Error(message.clone()));
            crate::services::log_tailer::append_app_log("ERROR", &message);
            ConfigEditResult::Failed { message }
        }
    }
}

pub(super) fn commit_edited_routing(
    tx: &Sender<Msg>,
    model: &mut Model,
    shared: &DaemonShared,
    base: crate::config::routing::RoutingEditBase,
    edited: Box<crate::config::routing::RoutingConfig>,
    selected_mode: Option<String>,
) -> RoutingEditResult {
    let settings = if let Some(mode) = &selected_mode {
        let mut updated = model.config.clone();
        updated.settings.geo_routing.set_mode(mode);
        match prepare_file_change(model, ConfigFile::Settings, &model.config, &updated) {
            Ok(settings) => Some(settings),
            Err(error) => {
                return RoutingEditResult::Failed {
                    message: format!("{error:#}"),
                };
            }
        }
    } else {
        None
    };
    let commit = crate::paths::routing_path()
        .context("Failed to determine routing config path")
        .and_then(|path| {
            crate::config::routing::commit_edit_with_mode(
                &path,
                &base,
                &edited,
                selected_mode.as_deref(),
            )
        });
    match commit {
        Ok(crate::config::routing::RoutingCommit::Saved(routing)) => {
            let saved = match settings.map(PreparedFile::save).transpose() {
                Ok(config) => config,
                Err(error) => {
                    return RoutingEditResult::Failed {
                        message: format!(
                            "routing.json saved, mode not applied. Retry Enter: {error:#}"
                        ),
                    };
                }
            };
            for nested in crate::app::update::handle_routing_edit_saved(model, routing, saved) {
                execute_daemon_effect(nested, tx, model, shared, false);
            }
            RoutingEditResult::Saved
        }
        Ok(crate::config::routing::RoutingCommit::Conflict { current, paths }) => {
            RoutingEditResult::Conflict { current, paths }
        }
        Err(error) => RoutingEditResult::Failed {
            message: format!("{error:#}"),
        },
    }
}

pub(super) fn add_region_modes(tx: &Sender<Msg>, region: crate::config::profile::GeoRegion) {
    let tx = tx.clone();
    thread::spawn(move || {
        let result = crate::paths::routing_path()
            .context("Failed to determine routing config path")
            .and_then(|path| {
                crate::config::routing::update_routing_at(&path, |routing| {
                    routing.add_region_modes(region)
                })
            })
            .map_err(IpcError::from);
        let _ = tx.send(Msg::RegionModesSaved {
            region,
            result: Box::new(result),
        });
    });
}

pub(super) fn check_config(
    model: &mut Model,
    shared: &DaemonShared,
    tx: &Sender<Msg>,
    reload: bool,
) -> bool {
    let recovering = model.config_issue.is_some();
    let apply = reload || recovering;
    let load = if apply {
        crate::config::load_config()
    } else {
        crate::config::load_config_read_only()
    };
    let routing = crate::config::load_routing(
        &load.config.settings.geo_routing,
        apply && load.settings_error.is_none(),
    );
    if let Some(issue) = repair::first_issue(&load, routing.as_ref().err()) {
        model.profiles_persistence.blocked = load.profiles_error.is_some();
        model.settings_persistence.blocked = load.settings_error.is_some();
        model.routing_error = routing.as_ref().err().map(|error| format!("{error:#}"));
        report_config_issue(model, shared, issue);
        return false;
    }
    if !apply {
        return true;
    }
    let mut config = load
        .into_result()
        .expect("successful configuration check has valid settings and profiles");
    config.settings.geo_routing.forget_legacy_regions();
    let mut routing = routing.expect("successful configuration check has valid routing");
    if let Err(error) = crate::config::move_service_routes(&mut config, &mut routing) {
        report_config_issue(
            model,
            shared,
            ConfigIssue::service_routes_migration_failed(&error),
        );
        return false;
    }
    let effects = if recovering {
        crate::app::update::handle_config_repaired(model, config, routing)
    } else {
        let mut effects =
            crate::app::update::update(model, Msg::ConfigReloaded(Box::new(Ok(config))));
        effects.extend(crate::app::update::update(
            model,
            Msg::RoutingReloaded(Box::new(Ok(routing))),
        ));
        effects
    };
    for effect in effects {
        execute_daemon_effect(effect, tx, model, shared, false);
    }
    true
}

fn report_config_issue(model: &mut Model, shared: &DaemonShared, issue: ConfigIssue) {
    if matches!(
        model.connection,
        ConnectionState::Connecting | ConnectionState::ConnectPending
    ) {
        super::connection::cancel_connection_for_config(model, shared);
    }
    let message = issue.blocked_message();
    if model.config_issue.as_ref() != Some(&issue) {
        crate::services::log_tailer::append_app_log(
            "ERROR",
            &format!("{message}\n{}", issue.details.message),
        );
    }
    model.config_issue = Some(issue);
    model.set_status(StatusKey::Config, AppStatus::Error(message));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::effect::Effect;
    use crate::app::model::{Model, Overlay, SettingsMenuPage};
    use crate::app::msg::Msg;
    use crate::app::update::update;
    use crate::config::profile::GeoRegion;
    use crate::onboarding::{
        OnboardingProgress, OnboardingRecovery, OnboardingState, OnboardingStep,
    };
    use crate::test_helpers::{ENV_LOCK, EnvVarGuard, enter, model_with_profiles};
    use jiff::{ToSpan, tz::TimeZone};
    use std::path::Path;

    fn unwritable_state_home(dir: &Path) -> EnvVarGuard {
        let guard = EnvVarGuard::set("XDG_STATE_HOME", dir);
        std::fs::write(dir.join("kvn"), "not a directory").unwrap();
        guard
    }

    fn apply_onboarding_writes(model: &mut Model, effects: Vec<Effect>) {
        for effect in effects {
            if let Effect::PersistOnboarding { previous, recovery } = effect {
                persist_onboarding(model, previous, recovery);
            }
        }
    }

    fn tour_at(step: OnboardingStep) -> Model {
        let mut model = model_with_profiles(vec![]);
        model.onboarding.state.step = step;
        model.overlay = Overlay::Onboarding(step);
        model
    }

    #[test]
    fn a_failed_card_write_restores_the_card_so_the_step_can_be_repeated() {
        let _guard = ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _state_home = unwritable_state_home(dir.path());

        let mut model = tour_at(OnboardingStep::Doctor);
        model.routing.add_region_modes(GeoRegion::Ru);
        let effects = update(&mut model, Msg::Key(enter()));
        assert_eq!(
            model.overlay,
            Overlay::Onboarding(OnboardingStep::AutoConnect)
        );

        apply_onboarding_writes(&mut model, effects);

        assert_eq!(model.onboarding.state.step, OnboardingStep::Doctor);
        assert_eq!(model.overlay, Overlay::Onboarding(OnboardingStep::Doctor));
        assert!(!model.onboarding.card_pending);
        assert_eq!(model.onboarding.awaiting, None);
        assert!(model.status_is_error());

        let writable = tempfile::tempdir().unwrap();
        let _writable_home = EnvVarGuard::set("XDG_STATE_HOME", writable.path());
        let effects = update(&mut model, Msg::Key(enter()));
        apply_onboarding_writes(&mut model, effects);
        assert_eq!(model.onboarding.state.step, OnboardingStep::AutoConnect);
        assert_eq!(
            crate::onboarding::load_at(&crate::paths::onboarding_path().unwrap())
                .unwrap()
                .map(|state| state.step),
            Some(OnboardingStep::AutoConnect)
        );
    }

    #[test]
    fn a_failed_screen_write_keeps_the_committed_setting_and_reopens_the_card() {
        let _guard = ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _state_home = unwritable_state_home(dir.path());

        let mut model = tour_at(OnboardingStep::Routing);
        model.routing.add_region_modes(GeoRegion::Ru);
        update(&mut model, Msg::Key(enter()));
        assert_eq!(model.overlay, Overlay::RoutingMode);

        let effects = update(&mut model, Msg::Key(enter()));
        assert!(matches!(
            effects.first(),
            Some(Effect::PersistOnboarding {
                recovery: OnboardingRecovery::WaitForIdle,
                ..
            })
        ));
        let committed = model
            .config
            .settings
            .geo_routing
            .mode(&model.routing)
            .to_string();
        apply_onboarding_writes(&mut model, effects);

        assert_eq!(model.onboarding.state.step, OnboardingStep::Routing);
        assert_eq!(model.onboarding.awaiting, None);
        assert!(model.onboarding.card_pending);
        assert_eq!(model.overlay, Overlay::None);
        assert_eq!(
            model.config.settings.geo_routing.mode(&model.routing),
            committed
        );
    }

    #[test]
    fn a_successful_finish_arms_the_support_prompt_from_the_completion_time() {
        let _guard = ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _state_home = EnvVarGuard::set("XDG_STATE_HOME", dir.path());

        let mut model = tour_at(OnboardingStep::Finish);
        model.routing.add_region_modes(GeoRegion::Ru);
        let effects = update(&mut model, Msg::Key(enter()));
        let completed_at = model.onboarding.state.completed_at.unwrap();
        apply_onboarding_writes(&mut model, effects);

        let deadline = completed_at.to_zoned_datetime(TimeZone::UTC)
            + crate::support_prompt::INITIAL_DELAY_DAYS.days();
        assert_eq!(
            model.support_prompt.next_show_at,
            Some(deadline.timestamp())
        );
        assert_eq!(
            crate::support_prompt::load_at(&crate::paths::support_prompt_path().unwrap()).unwrap(),
            Some(model.support_prompt.clone())
        );
    }

    #[test]
    fn only_a_tour_transition_may_revert_tour_progress() {
        assert_eq!(onboarding_transition(&[Effect::SaveSettings]), None);
        assert_eq!(
            onboarding_transition(&[
                Effect::SaveSettings,
                Effect::PersistOnboarding {
                    previous: OnboardingProgress::default(),
                    recovery: OnboardingRecovery::RestoreCard,
                },
            ]),
            Some(OnboardingRecovery::RestoreCard)
        );
    }

    #[test]
    fn restoring_after_a_failure_repairs_the_screen_the_recovery_names() {
        let mut completed = OnboardingState::default();
        completed.complete(jiff::Timestamp::now());
        let previous = OnboardingProgress {
            state: OnboardingState {
                step: OnboardingStep::Region,
                ..OnboardingState::default()
            },
            awaiting: Some(OnboardingStep::Region),
            card_pending: false,
            include_omarchy_card: false,
        };

        let mut model = tour_at(OnboardingStep::Routing);
        restore_onboarding_after_failure(&mut model, previous, OnboardingRecovery::RestoreCard);
        assert_eq!(model.overlay, Overlay::Onboarding(OnboardingStep::Region));
        assert!(!model.onboarding.card_pending);
        assert_eq!(model.onboarding.awaiting, None);

        let mut model = model_with_profiles(vec![]);
        model.overlay = Overlay::SettingsMenu(SettingsMenuPage::Root);
        restore_onboarding_after_failure(&mut model, previous, OnboardingRecovery::WaitForIdle);
        assert_eq!(model.overlay, Overlay::SettingsMenu(SettingsMenuPage::Root));
        assert!(model.onboarding.card_pending);
    }

    use super::commit_file_change;

    #[test]
    fn config_commit_merges_external_and_model_changes() {
        let _guard = crate::test_helpers::ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _config_home = crate::test_helpers::EnvVarGuard::set("XDG_CONFIG_HOME", dir.path());
        let base = crate::test_helpers::saved_config();
        crate::config::save_config(&base).unwrap();
        let mut external = base.clone();
        external.settings.theme = "nord".into();
        crate::config::save_config(&external).unwrap();
        let mut edited = base.clone();
        edited.settings.auto_connect = true;
        let model = crate::app::model::Model::test_new(edited.clone());

        let merged = commit_file_change(&model, ConfigFile::Settings, &base, &edited).unwrap();
        assert_eq!(merged.settings.theme, "nord");
        assert!(merged.settings.auto_connect);
        assert_eq!(
            crate::config::load_config_read_only()
                .into_result()
                .unwrap(),
            merged
        );
    }

    #[test]
    fn config_commit_hands_back_profiles_in_source_order() {
        let _guard = crate::test_helpers::ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _config_home = crate::test_helpers::EnvVarGuard::set("XDG_CONFIG_HOME", dir.path());
        let base = crate::test_helpers::saved_config();
        crate::config::save_config(&base).unwrap();
        let subscription = crate::test_helpers::subscription_with_hwid(false, None);
        let profile = |name: &str| {
            crate::config::profile::Profile::new_vless(
                name.into(),
                "h".into(),
                1,
                uuid::Uuid::new_v4().to_string(),
            )
        };
        let mut owned = profile("Owned");
        owned.subscription_id = Some(subscription.id);
        let standalone = profile("Standalone");
        let mut edited = base.clone();
        edited.subscriptions.push(subscription);
        edited.profiles = vec![owned, standalone];
        let model = crate::app::model::Model::test_new(edited.clone());

        let merged = commit_file_change(&model, ConfigFile::Profiles, &base, &edited).unwrap();

        let names: Vec<&str> = merged.profiles.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Standalone", "Owned"]);
    }

    fn update_with_unwritable_config(model: &mut Model, msg: Msg) -> Vec<Effect> {
        model.profiles_persistence.blocked = true;
        model.settings_persistence.blocked = true;
        let before = UpdateBaseline::capture(model);
        let mut effects = update(model, msg);
        persist_config_changes(model, before, &mut effects);
        effects
    }

    #[test]
    fn a_failed_save_keeps_the_kill_switch_state_the_helper_applied() {
        let _guard = ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _config_home = EnvVarGuard::set("XDG_CONFIG_HOME", dir.path());

        for enabled in [true, false] {
            let mut model = model_with_profiles(vec![]);
            model.config.settings.kill_switch = !enabled;
            model.kill_switch_pending = Some(enabled);

            let effects = update_with_unwritable_config(
                &mut model,
                Msg::KillSwitchApplied {
                    enabled,
                    error: None,
                },
            );

            assert_eq!(model.config.settings.kill_switch, enabled);
            assert!(model.status_text().contains("Configuration save failed"));
            assert!(effects.contains(&Effect::BroadcastState));
            assert!(!effects.contains(&Effect::PersistConfirmedSettings));
        }
    }

    #[test]
    fn a_failed_save_after_connecting_still_writes_the_connection_state() {
        let _guard = ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _config_home = EnvVarGuard::set("XDG_CONFIG_HOME", dir.path());
        let mut model = model_with_profiles(vec![]);
        let profile_id = uuid::Uuid::new_v4();

        let effects = update_with_unwritable_config(
            &mut model,
            Msg::Connected {
                pid: 42,
                profile_id,
                attempt_id: 0,
                routing_fallback: None,
                skipped_rule_sets: Vec::new(),
            },
        );

        assert!(effects.contains(&Effect::WriteState));
        assert_eq!(
            model.config.settings.last_connected_profile,
            Some(profile_id)
        );
        assert!(model.status_text().contains("Configuration save failed"));
    }

    #[test]
    fn the_next_save_keeps_confirmed_state_an_earlier_save_lost() {
        let _guard = ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _config_home = EnvVarGuard::set("XDG_CONFIG_HOME", dir.path());
        let mut model = model_with_profiles(crate::test_helpers::sample_profiles());
        crate::config::save_config(&model.config).unwrap();
        let profile_id = model.config.profiles[0].id;
        update_with_unwritable_config(
            &mut model,
            Msg::Connected {
                pid: 42,
                profile_id,
                attempt_id: 0,
                routing_fallback: None,
                skipped_rule_sets: Vec::new(),
            },
        );

        model.profiles_persistence.blocked = false;
        let before = UpdateBaseline::capture(&model);
        model.config.profiles[0].name = "Renamed".into();
        let mut effects = vec![Effect::SaveProfiles];
        persist_config_changes(&mut model, before, &mut effects);

        let saved = crate::config::load_config_read_only()
            .into_result()
            .unwrap();
        assert_eq!(saved.profiles[0].name, "Renamed");
        assert_eq!(saved.settings.last_connected_profile, Some(profile_id));
        assert_eq!(model.profiles_persistence.unsaved_merge_base, None);
    }

    #[test]
    fn a_failed_save_preserves_every_file_it_did_not_write() {
        let _guard = ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _config_home = EnvVarGuard::set("XDG_CONFIG_HOME", dir.path());
        let mut model = model_with_profiles(crate::test_helpers::sample_profiles());
        model.settings_persistence.blocked = true;
        let before = UpdateBaseline::capture(&model);
        model.config.settings.theme = "nord".into();
        model.config.profiles[0].name = "Renamed".into();
        let mut effects = vec![Effect::SaveSettings, Effect::SaveProfiles];

        persist_config_changes(&mut model, before, &mut effects);

        let status = model.status_text();
        assert!(
            status.contains("unsaved settings.json preserved"),
            "{status}"
        );
        assert!(
            status.contains("unsaved profiles.json preserved"),
            "{status}"
        );
        assert_eq!(model.config.profiles[0].name, "A");
    }

    #[test]
    fn confirmed_state_is_saved_without_reaching_the_effect_executor() {
        let _guard = ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _config_home = EnvVarGuard::set("XDG_CONFIG_HOME", dir.path());
        let mut model = model_with_profiles(vec![]);
        model.kill_switch_pending = Some(true);

        let before = UpdateBaseline::capture(&model);
        let mut effects = update(
            &mut model,
            Msg::KillSwitchApplied {
                enabled: true,
                error: None,
            },
        );
        persist_config_changes(&mut model, before, &mut effects);

        assert!(!effects.contains(&Effect::PersistConfirmedSettings));
        assert!(
            crate::config::load_config_read_only()
                .into_result()
                .unwrap()
                .settings
                .kill_switch
        );
    }
}
