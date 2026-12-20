mod config_io;
mod connection;
mod effect;
mod geo;
mod process_slot;
mod profile_test;
mod subscription;
mod traffic;

use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};

use crate::app::effect::Effect;
use crate::app::model::{AppStatus, ConnectionState, Model, StatusKey};
use crate::app::msg::{IpcCommand, LogSessionOffsets, Msg, StateSnapshot};
use crate::app::update::update;
use crate::doctor::AutoConnectBlock;
use crate::ipc::{IpcServer, cleanup_socket};
use crate::runtime_lock::RuntimeLock;

use crate::config::profile::ConfigFile;
use config_io::commit_file_change;
use effect::{EditReply, execute_daemon_effect};
use process_slot::{ProcessSlot, lock_process_slot, spawn_ticker, stop_retired};

struct DaemonShared {
    process_slot: Arc<Mutex<ProcessSlot>>,
    connect_coordinator: Arc<Mutex<()>>,
    singbox_log_pruned_at: Arc<Mutex<Option<Instant>>>,
}

const PREVIOUS_DAEMON_EXIT_TIMEOUT: Duration = Duration::from_secs(3);

pub fn start() -> Result<()> {
    let _instance = RuntimeLock::try_acquire_within(
        &crate::paths::daemon_lock_path()?,
        PREVIOUS_DAEMON_EXIT_TIMEOUT,
    )?
    .context("kvn daemon is already running")?;
    let state = crate::paths::state_dir().context("Cannot locate state directory")?;
    let warnings = match crate::paths::migration::Migration::inspect()? {
        Some(plan) => plan.apply(&state)?,
        None => Vec::new(),
    };
    crate::paths::ensure_config_dirs()?;
    crate::initialize_logging();
    for error in warnings {
        tracing::warn!("{error:#}");
    }
    if let Err(error) = crate::paths::migration::migrate_singbox_cache(&state) {
        tracing::warn!("Failed to migrate the sing-box cache: {error:#}");
    }
    if let Some(wants) = crate::systemd::autostart_wants_dir()
        && let Err(error) = crate::systemd::migrate_autostart(&wants)
    {
        tracing::warn!("Failed to migrate daemon autostart: {error:#}");
    }
    run(Model::new()?)
}

fn run(mut model: Model) -> Result<()> {
    if let Err(error) = crate::config::recovery::maintain() {
        tracing::warn!("Failed to maintain config recovery files: {error:#}");
    }
    let (tx, rx) = channel::<Msg>();
    let ipc_server = IpcServer::bind(tx.clone())?;

    let app_log_path = crate::paths::app_log_path();
    if let Err(error) = crate::services::log_tailer::prune_log_to_lines(
        &app_log_path,
        model.config.settings.logs.line_retention.app,
    ) {
        tracing::warn!(
            "Failed to enforce log line limit for {:?}: {}",
            app_log_path,
            error
        );
    }
    let singbox_log_path = crate::paths::singbox_log_path();
    let singbox_log_pruned_at = match crate::services::log_tailer::prune_log_to_lines(
        &singbox_log_path,
        model.config.settings.logs.line_retention.singbox,
    ) {
        Ok(()) => Some(Instant::now()),
        Err(error) => {
            tracing::warn!(
                "Failed to enforce log line limit for {:?}: {}",
                singbox_log_path,
                error
            );
            None
        }
    };
    let log_session_offsets = LogSessionOffsets {
        app: log_file_len(crate::paths::app_log_path()),
        singbox: log_file_len(crate::paths::singbox_log_path()),
    };

    spawn_suspend_watcher(tx.clone());
    if let Err(e) = spawn_signal_handler(tx.clone()) {
        tracing::warn!("Failed to install signal handler: {e}");
    }

    reconcile_kill_switch_state(&mut model);
    reconcile_auto_connect_state(&mut model);
    probe_integration_setup(&mut model);
    model.omakvn = crate::omarchy::omakvn_status();

    let shared = DaemonShared {
        process_slot: Arc::new(Mutex::new(ProcessSlot::new(model.connect_attempt_id))),
        connect_coordinator: Arc::new(Mutex::new(())),
        singbox_log_pruned_at: Arc::new(Mutex::new(singbox_log_pruned_at)),
    };
    spawn_ticker(tx.clone(), Arc::downgrade(&shared.process_slot));

    let result = run_loop(
        &mut model,
        rx,
        &tx,
        &shared,
        &ipc_server,
        log_session_offsets,
    );

    {
        let mut slot = lock_process_slot(&shared.process_slot);
        slot.attempt_id = slot.attempt_id.wrapping_add(1);
    }
    let _coordinator = shared
        .connect_coordinator
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    lock_process_slot(&shared.process_slot).retire_handle();
    stop_retired(&shared.process_slot);
    cleanup_socket();

    result
}

fn run_loop(
    model: &mut Model,
    rx: std::sync::mpsc::Receiver<Msg>,
    tx: &Sender<Msg>,
    shared: &DaemonShared,
    ipc_server: &IpcServer,
    log_session_offsets: LogSessionOffsets,
) -> Result<()> {
    loop {
        let msg = rx.recv()?;
        let response_to = match &msg {
            Msg::IpcRequest { request_id, .. } => Some(*request_id),
            _ => None,
        };
        let profiles_edit_requested = matches!(
            &msg,
            Msg::IpcRequest {
                command: IpcCommand::ApplyEditedProfiles { .. },
                ..
            }
        );
        let settings_edit_requested = matches!(
            &msg,
            Msg::IpcRequest {
                command: IpcCommand::ApplyEditedSettings { .. },
                ..
            }
        );
        let routing_edit_requested = matches!(
            &msg,
            Msg::IpcRequest {
                command: IpcCommand::ApplyEditedRouting { .. },
                ..
            }
        );
        let edit_requested =
            profiles_edit_requested || settings_edit_requested || routing_edit_requested;
        let mut profiles_edit_result = profiles_edit_requested.then(missing_edit_result);
        let mut settings_edit_result = settings_edit_requested.then(missing_edit_result);
        let mut routing_edit_result = routing_edit_requested.then(missing_edit_result);
        let mut config_repair_error = None;
        let before = config_io::UpdateBaseline::capture(model);
        let mut effects = update(model, msg);
        config_io::persist_config_changes(model, before, &mut effects);
        lock_process_slot(&shared.process_slot).attempt_id = model.connect_attempt_id;
        let mut should_broadcast = false;

        for effect in &effects {
            if matches!(
                effect,
                Effect::Connect { .. }
                    | Effect::Disconnect
                    | Effect::DownloadRuleSets { .. }
                    | Effect::ResetGeoUpdateSchedules
                    | Effect::WriteState
                    | Effect::SaveProfiles
                    | Effect::SaveSettings
                    | Effect::PersistConfirmedProfiles
                    | Effect::PersistConfirmedSettings
                    | Effect::PersistSupportPrompt { .. }
                    | Effect::PersistOnboarding { .. }
                    | Effect::CommitEditedConfig { .. }
                    | Effect::CommitEditedRouting { .. }
                    | Effect::CheckConfig
                    | Effect::ReloadConfig
                    | Effect::RepairConfig { .. }
                    | Effect::UpdateSubscription { .. }
                    | Effect::BroadcastState
                    | Effect::ApplyKillSwitch { .. }
                    | Effect::CheckAutoConnectPolkit
            ) {
                should_broadcast = true;
            }
        }

        for effect in effects {
            match execute_daemon_effect(effect, tx, model, shared, edit_requested) {
                Some(EditReply::Config {
                    file: ConfigFile::Profiles,
                    result,
                }) if profiles_edit_requested => {
                    profiles_edit_result =
                        Some(result.map_current(|current| current.profiles_document()));
                }
                Some(EditReply::Config {
                    file: ConfigFile::Settings,
                    result,
                }) if settings_edit_requested => {
                    settings_edit_result =
                        Some(result.map_current(|current| current.settings_document()));
                }
                Some(EditReply::Routing(result)) if routing_edit_requested => {
                    routing_edit_result = Some(result);
                }
                Some(EditReply::Repair(result)) if response_to.is_some() => {
                    config_repair_error = result.err();
                }
                _ => {}
            }
        }

        if model.should_quit {
            break;
        }

        if should_broadcast {
            let mut snapshot = build_snapshot(model, log_session_offsets, response_to);
            snapshot.profiles_edit_result = profiles_edit_result;
            snapshot.settings_edit_result = settings_edit_result;
            snapshot.routing_edit_result = routing_edit_result;
            snapshot.config_repair_error = config_repair_error;
            if response_to.is_some() {
                snapshot.scroll_result = model.scroll_result.take();
            }
            ipc_server.broadcast(&snapshot);
        }
    }
    Ok(())
}

fn missing_edit_result<T>() -> crate::app::msg::ConfigEditResult<T> {
    crate::app::msg::ConfigEditResult::Failed {
        message: "Internal error: the daemon did not produce a configuration save result".into(),
    }
}

fn reconcile_kill_switch_state(model: &mut Model) {
    let active = match crate::services::killswitch::is_active() {
        Ok(v) => v,
        Err(e) => {
            tracing::warn!("Failed to query kill switch unit state: {}", e);
            return;
        }
    };
    if model.config.settings.kill_switch != active {
        tracing::info!(
            "Reconciling kill switch state: config={}, systemd={}",
            model.config.settings.kill_switch,
            active
        );
        let base = model.config.clone();
        let mut edited = base.clone();
        edited.settings.kill_switch = active;
        match commit_file_change(model, ConfigFile::Settings, &base, &edited) {
            Ok(config) => model.replace_config_preserving_selection(config),
            Err(e) => {
                tracing::warn!("Failed to persist reconciled kill switch state: {}", e);
                model.config.settings.kill_switch = active;
            }
        }
    }
}

fn probe_integration_setup(model: &mut Model) {
    if model.onboarding.is_complete() {
        return;
    }
    model.integration_setup = crate::doctor::integration_setup(std::path::Path::new("/"));
}

fn reconcile_auto_connect_state(model: &mut Model) {
    if model.config_issue.is_some() || !model.config.settings.auto_connect {
        return;
    }
    let Some(block) = crate::doctor::auto_connect_block(std::path::Path::new("/")) else {
        return;
    };
    if block == AutoConnectBlock::Denied {
        disable_auto_connect(model);
    }
    cancel_startup_auto_connect(model, block);
}

fn disable_auto_connect(model: &mut Model) {
    tracing::info!("Disabling auto-connect: passwordless polkit is not set up");
    let base = model.config.clone();
    let mut edited = base.clone();
    edited.settings.auto_connect = false;
    match commit_file_change(model, ConfigFile::Settings, &base, &edited) {
        Ok(config) => model.replace_config_preserving_selection(config),
        Err(e) => {
            tracing::warn!("Failed to persist disabled auto-connect: {}", e);
            model.config.settings.auto_connect = false;
        }
    }
}

fn cancel_startup_auto_connect(model: &mut Model, block: AutoConnectBlock) {
    if model.connection == ConnectionState::Connecting {
        model.connection = ConnectionState::Idle;
        model.connecting_profile_id = None;
    }
    let message = match block {
        AutoConnectBlock::PendingReboot => {
            "Auto-connect paused: reboot to activate the `kvn-sing-box` group"
        }
        AutoConnectBlock::Denied => {
            "Auto-connect disabled: passwordless polkit is not set up; run `sudo kvn setup --polkit`"
        }
    };
    model.set_status(StatusKey::Connection, AppStatus::Info(message.into()));
}

pub(crate) fn build_snapshot(
    model: &Model,
    log_session_offsets: LogSessionOffsets,
    response_to: Option<uuid::Uuid>,
) -> StateSnapshot {
    StateSnapshot {
        daemon_version: env!("CARGO_PKG_VERSION").to_string(),
        ipc_version: crate::ipc::IPC_VERSION,
        supports_viewport_scroll: true,
        response_to,
        profiles_edit_result: None,
        settings_edit_result: None,
        routing_edit_result: None,
        config_repair_error: None,
        config_issue: model.config_issue.clone(),
        scroll_result: None,
        connection: model.connection,
        status: model.status_text().to_string(),
        status_is_error: model.status_is_error(),
        status_revision: model.status_revision,
        status_events: model.status_events.iter().cloned().collect(),
        singbox_pid: model.singbox_pid,
        active_profile_id: model.active_profile_id.map(|id| id.to_string()),
        selected: model.selected,
        routing_selected: model.routing_selected,
        geo_region_selected: model.geo_region_selected,
        theme_draft: model.theme_draft.clone(),
        onboarding_awaiting: model.onboarding.awaiting,
        onboarding_omarchy: model.onboarding.include_omarchy_card,
        onboarding_complete: model.onboarding.is_complete(),
        integration_setup: model.integration_setup,
        omakvn: model.omakvn.clone(),
        settings_menu_selected: model.settings_menu_selected,
        routing_settings_draft: model.routing_settings_draft.clone(),
        connection_settings_draft: model.connection_settings_draft,
        auto_connect_pending: model.auto_connect_pending,
        kill_switch_pending: model.kill_switch_pending,
        interface_settings_draft: model.interface_settings_draft,
        geo_updating: model.geo_updating(),
        routing_fallback: model.routing_fallback,
        rule_set_updates: model.rule_set_updates.clone(),
        rule_set_states: model.rule_set_states.clone(),
        overlay: model.overlay,
        main_pane_focus: model.main_pane_focus,
        profiles: model.config.profiles.clone(),
        subscriptions: model.config.subscriptions.clone(),
        settings: model.config.settings.clone(),
        routing: model.routing.clone(),
        traffic: model.traffic.clone(),
        log_session_offsets: Some(log_session_offsets),
        profile_latencies: model
            .profile_latencies
            .iter()
            .map(|(id, ms)| (id.to_string(), *ms))
            .collect(),
        testing_profiles: model
            .testing_profiles
            .iter()
            .map(|id| id.to_string())
            .collect(),
    }
}

fn log_file_len(path: std::path::PathBuf) -> u64 {
    std::fs::metadata(path)
        .map(|metadata| metadata.len())
        .unwrap_or(0)
}

fn spawn_suspend_watcher(tx: Sender<Msg>) {
    thread::spawn(move || {
        crate::services::suspend::listen_blocking(tx);
    });
}

fn spawn_signal_handler(tx: Sender<Msg>) -> Result<()> {
    use signal_hook::consts::{SIGINT, SIGTERM};
    use signal_hook::iterator::Signals;
    let mut signals =
        Signals::new([SIGTERM, SIGINT]).context("Failed to register SIGTERM/SIGINT handler")?;
    thread::spawn(move || {
        if let Some(sig) = signals.forever().next() {
            tracing::info!("Received signal {sig}, shutting down");
            let _ = tx.send(Msg::IpcCommand(IpcCommand::Quit));
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::cancel_startup_auto_connect;

    #[test]
    fn repair_requests_advance_through_one_file_at_a_time() {
        use super::*;
        use crate::config::repair::RepairFile;
        use crate::ipc::IpcClient;
        use crate::test_helpers::{ENV_LOCK, EnvVarGuard};

        let _guard = ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _runtime = EnvVarGuard::set("XDG_RUNTIME_DIR", dir.path());
        let _config = EnvVarGuard::set("XDG_CONFIG_HOME", dir.path());
        let _state = EnvVarGuard::set("XDG_STATE_HOME", dir.path());
        let profile = crate::config::profile::Profile::new_vless(
            "Test".into(),
            "192.0.2.1".into(),
            443,
            uuid::Uuid::new_v4().to_string(),
        );
        let profile_id = profile.id;
        let mut config = crate::test_helpers::saved_config();
        config.profiles.push(profile);
        config.settings.last_connected_profile = Some(profile_id);
        config.settings.auto_connect = true;
        config.settings.geo_routing.legacy_service_routes =
            Some(serde_json::json!({"telegram": "proxy"}));
        crate::config::save_config(&config).unwrap();
        let mut routing = crate::config::load_routing(&config.settings.geo_routing, true).unwrap();
        let valid_routing = serde_json::to_string_pretty(&routing).unwrap();
        let telegram = routing.rule_sets.remove("geosite-telegram").unwrap();
        routing
            .rule_sets
            .insert("geosite-telegram-alias".into(), telegram);
        std::fs::write(
            RepairFile::Routing.path().unwrap(),
            serde_json::to_string_pretty(&routing).unwrap(),
        )
        .unwrap();

        let broken = "{\n  broken\n}";
        let files = [
            RepairFile::Settings,
            RepairFile::Routing,
            RepairFile::Profiles,
        ];
        let valid = files.map(|file| {
            let path = file.path().unwrap();
            let valid = std::fs::read_to_string(&path).unwrap();
            std::fs::write(path, broken).unwrap();
            valid
        });
        let mut model = Model::new().unwrap();
        assert_eq!(model.connection, ConnectionState::Idle);
        let (tx, rx) = channel();
        let server = IpcServer::bind(tx.clone()).unwrap();
        let worker = thread::spawn(move || {
            let shared = DaemonShared {
                process_slot: Arc::new(Mutex::new(ProcessSlot::new(0))),
                connect_coordinator: Arc::new(Mutex::new(())),
                singbox_log_pruned_at: Arc::new(Mutex::new(None)),
            };
            run_loop(
                &mut model,
                rx,
                &tx,
                &shared,
                &server,
                LogSessionOffsets::default(),
            )
            .unwrap();
        });
        let mut client = IpcClient::connect().unwrap();
        let mut request = |command| {
            let id = client.send_request(&command).unwrap();
            client.read_response(id, Duration::from_secs(2)).unwrap()
        };
        let mut snapshot = request(IpcCommand::CheckConfig);
        for (file, edited) in files.into_iter().zip(valid) {
            let issue = snapshot.config_issue.take().unwrap();
            assert_eq!(issue.file, file);
            assert_eq!(issue.details.line, Some(2));
            let blocked = request(IpcCommand::ConnectProfile { profile_id });
            assert!(blocked.status.starts_with(&issue.blocked_message()));
            assert_eq!(blocked.connection, ConnectionState::Idle);

            let rejected = request(IpcCommand::RepairConfig {
                file,
                original: b"outdated contents".to_vec(),
                edited: edited.clone(),
            });
            assert!(rejected.config_repair_error.unwrap().contains("changed"));
            assert_eq!(
                std::fs::read_to_string(file.path().unwrap()).unwrap(),
                broken
            );
            snapshot = request(IpcCommand::RepairConfig {
                file,
                original: broken.as_bytes().to_vec(),
                edited,
            });
            assert!(snapshot.config_repair_error.is_none());
        }
        let issue = snapshot.config_issue.unwrap();
        assert!(issue.retry_migration);
        assert!(issue.details.message.contains("geosite-telegram-alias"));
        let blocked = request(IpcCommand::ConnectProfile { profile_id });
        assert!(blocked.status.starts_with(&issue.blocked_message()));
        assert_eq!(blocked.connection, ConnectionState::Idle);
        let saved = crate::config::load_config_read_only()
            .into_result()
            .unwrap();
        assert!(saved.settings.geo_routing.legacy_service_routes.is_some());

        std::fs::write(RepairFile::Routing.path().unwrap(), valid_routing).unwrap();
        let snapshot = request(IpcCommand::CheckConfig);
        assert!(snapshot.config_issue.is_none());
        assert_eq!(snapshot.connection, ConnectionState::Idle);
        assert!(
            snapshot
                .routing
                .mode("global")
                .unwrap()
                .rules
                .iter()
                .any(|rule| {
                    rule.matches
                        == crate::config::routing::RuleMatch::RuleSet("geosite-telegram".into())
                        && rule.route == crate::config::routing::RuleRoute::Proxy
                })
        );
        assert!(
            snapshot
                .settings
                .geo_routing
                .legacy_service_routes
                .is_none()
        );
        client.send(&IpcCommand::Quit).unwrap();
        worker.join().unwrap();
    }

    #[test]
    fn editor_requests_report_commit_results_without_leaking_into_later_snapshots() {
        use super::*;
        use crate::app::msg::ConfigEditResult;
        use crate::ipc::IpcClient;
        use crate::test_helpers::{ENV_LOCK, EnvVarGuard};
        use std::time::Duration;

        let _guard = ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _runtime = EnvVarGuard::set("XDG_RUNTIME_DIR", dir.path());
        let _config = EnvVarGuard::set("XDG_CONFIG_HOME", dir.path());
        let _state = EnvVarGuard::set("XDG_STATE_HOME", dir.path());
        let base = crate::test_helpers::saved_config();
        let mut current = base.clone();
        current.settings.theme = "nord".into();
        crate::config::save_config(&current).unwrap();
        let mut model = Model::test_new(current.clone());
        let (tx, rx) = channel();
        let server = IpcServer::bind(tx.clone()).unwrap();
        let worker = thread::spawn(move || {
            let shared = DaemonShared {
                process_slot: Arc::new(Mutex::new(ProcessSlot::new(0))),
                connect_coordinator: Arc::new(Mutex::new(())),
                singbox_log_pruned_at: Arc::new(Mutex::new(None)),
            };
            run_loop(
                &mut model,
                rx,
                &tx,
                &shared,
                &server,
                LogSessionOffsets::default(),
            )
            .unwrap();
        });
        let mut client = IpcClient::connect().unwrap();
        let mut request = |command| {
            let id = client.send_request(&command).unwrap();
            client.read_response(id, Duration::from_secs(2)).unwrap()
        };
        let mut edited = base.clone();
        edited.settings.theme = "catppuccin".into();
        let response = request(IpcCommand::ApplyEditedSettings {
            base: Box::new(base.settings_document()),
            edited: Box::new(edited.settings_document()),
        });
        assert!(
            matches!(response.settings_edit_result, Some(ConfigEditResult::Conflict { current: actual, paths }) if *actual == current.settings_document() && paths == vec!["theme"])
        );
        let response = request(IpcCommand::Attach);
        assert!(response.settings_edit_result.is_none());
        let response = request(IpcCommand::ApplyEditedSettings {
            base: Box::new(current.settings_document()),
            edited: Box::new(edited.settings_document()),
        });
        assert!(matches!(
            response.settings_edit_result,
            Some(ConfigEditResult::Saved)
        ));
        assert_eq!(
            crate::config::load_config_read_only()
                .into_result()
                .unwrap()
                .settings
                .theme,
            "catppuccin"
        );
        let recovery = crate::paths::profiles_path()
            .unwrap()
            .parent()
            .unwrap()
            .join("recovery");
        assert!(!recovery.exists());
        client.send(&IpcCommand::Quit).unwrap();
        worker.join().unwrap();
        cleanup_socket();
    }

    #[test]
    fn a_routing_edit_request_saves_the_file_and_applies_it() {
        use super::*;
        use crate::app::msg::RoutingEditResult;
        use crate::config::routing::{RoutingConfig, RoutingEditBase};
        use crate::ipc::IpcClient;
        use crate::test_helpers::{ENV_LOCK, EnvVarGuard};
        use std::time::Duration;

        let _guard = ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _runtime = EnvVarGuard::set("XDG_RUNTIME_DIR", dir.path());
        let _config = EnvVarGuard::set("XDG_CONFIG_HOME", dir.path());
        let _state = EnvVarGuard::set("XDG_STATE_HOME", dir.path());
        crate::paths::ensure_config_dirs().unwrap();
        let routing_path = crate::paths::routing_path().unwrap();
        let mut base = RoutingConfig::with_region_modes(&[crate::config::profile::GeoRegion::Ru]);
        base.modes[1].rules = serde_json::from_value(serde_json::json!([{"domain":"example.com","route":"direct"},{"ip":"private","route":"direct"}])).unwrap();
        std::fs::write(&routing_path, serde_json::to_string_pretty(&base).unwrap()).unwrap();
        let mut edited = base.clone();
        edited.modes[1].dns.proxy = "quad9_doh".into();
        edited.modes[1].rules.swap(0, 1);
        let mut model = Model::test_new(crate::config::profile::Config::for_first_run());
        model.routing = base.clone();
        let (tx, rx) = channel();
        let server = IpcServer::bind(tx.clone()).unwrap();
        let worker = thread::spawn(move || {
            let shared = DaemonShared {
                process_slot: Arc::new(Mutex::new(ProcessSlot::new(0))),
                connect_coordinator: Arc::new(Mutex::new(())),
                singbox_log_pruned_at: Arc::new(Mutex::new(None)),
            };
            run_loop(
                &mut model,
                rx,
                &tx,
                &shared,
                &server,
                LogSessionOffsets::default(),
            )
            .unwrap();
        });
        let mut client = IpcClient::connect().unwrap();
        let mut request = |command| {
            let id = client.send_request(&command).unwrap();
            client.read_response(id, Duration::from_secs(2)).unwrap()
        };

        let response = request(IpcCommand::ApplyEditedRouting {
            selected_mode: Some("bypass_ru".into()),
            base: RoutingEditBase::Parsed(Box::new(base)),
            edited: Box::new(edited.clone()),
        });

        assert!(
            matches!(response.routing_edit_result, Some(RoutingEditResult::Saved)),
            "{:?}",
            response.routing_edit_result
        );
        assert!(response.profiles_edit_result.is_none());
        assert_eq!(response.routing, edited);
        assert_eq!(response.settings.geo_routing.mode, "bypass_ru");
        assert!(request(IpcCommand::Attach).routing_edit_result.is_none());
        client.send(&IpcCommand::Quit).unwrap();
        worker.join().unwrap();
        cleanup_socket();
    }

    #[test]
    fn startup_auto_connect_is_cancelled_with_the_matching_polkit_remedy() {
        use crate::app::model::{AppStatus, ConnectionState};
        use crate::doctor::AutoConnectBlock;

        for (block, remedy) in [
            (AutoConnectBlock::PendingReboot, "reboot"),
            (AutoConnectBlock::Denied, "sudo kvn setup --polkit"),
        ] {
            let mut model = crate::app::model::Model::test_new(Default::default());
            model.connection = ConnectionState::Connecting;
            model.connecting_profile_id = Some(uuid::Uuid::new_v4());

            cancel_startup_auto_connect(&mut model, block);

            assert_eq!(model.connection, ConnectionState::Idle);
            assert!(model.connecting_profile_id.is_none());
            assert!(matches!(
                &model.status,
                Some(AppStatus::Info(text)) if text.contains(remedy)
            ));
        }
    }
}
