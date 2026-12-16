use std::env;
use std::fs;
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use anyhow::Result;

use crate::config::json_pointer::JsonIndex;
use crate::config::profile::{Config, ConfigFile};
use crate::config::routing::{RoutingConfig, RoutingProblem};
use crate::config::{ConfigPaths, ConfigSource};
use crate::onboarding::{IntegrationSetup, SetupState};
use crate::services::integration_groups::{GroupStatus, IntegrationGroups};

const MIN_SINGBOX_VERSION: (u64, u64, u64) = (1, 14, 0);
const LEGACY_AUR_PACKAGE_LICENSE: &str = "usr/share/licenses/kvn-tui-bin/LICENSE";
const FLUSH_CACHES_ACTION: &str = "org.freedesktop.resolve1.flush-caches";
const POLKIT_DNS_ACTIONS: [&str; 6] = [
    "org.freedesktop.resolve1.set-dns-servers",
    "org.freedesktop.resolve1.set-domains",
    "org.freedesktop.resolve1.set-default-route",
    "org.freedesktop.resolve1.set-dns-over-tls",
    "org.freedesktop.resolve1.revert",
    FLUSH_CACHES_ACTION,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Level {
    Pass,
    Warning,
    Failure,
    Optional,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Check {
    level: Level,
    message: String,
    remedy: Option<String>,
    details: Vec<Check>,
}

impl Check {
    fn pass(message: impl Into<String>) -> Self {
        Self::new(Level::Pass, message, None)
    }

    fn warning(message: impl Into<String>, remedy: impl Into<String>) -> Self {
        Self::new(Level::Warning, message, Some(remedy.into()))
    }

    fn failure(message: impl Into<String>, remedy: impl Into<String>) -> Self {
        Self::new(Level::Failure, message, Some(remedy.into()))
    }

    fn optional(message: impl Into<String>) -> Self {
        Self::new(Level::Optional, message, None)
    }

    fn new(level: Level, message: impl Into<String>, remedy: Option<String>) -> Self {
        Self {
            level,
            message: message.into(),
            remedy,
            details: Vec::new(),
        }
    }

    fn failure_count(&self) -> usize {
        if self.details.is_empty() {
            usize::from(self.level == Level::Failure)
        } else {
            self.details.iter().map(Self::failure_count).sum()
        }
    }
}

pub fn run() -> Result<()> {
    run_at(Path::new("/"))
}

fn run_at(root: &Path) -> Result<()> {
    let checks = collect(root);
    print_report(&checks)?;
    let failures: usize = checks.iter().map(Check::failure_count).sum();
    if failures > 0 {
        anyhow::bail!("doctor found {failures} required check(s) that need attention");
    }
    Ok(())
}

fn collect(root: &Path) -> Vec<Check> {
    let mut checks = vec![Check::pass(format!("kvn {}", env!("CARGO_PKG_VERSION")))];
    checks.extend(check_legacy_aur_package(root));

    match find_singbox() {
        Some(path) => {
            checks.push(check_singbox_version(&path));
            checks.push(check_capabilities(&path));
        }
        None => checks.push(Check::failure(
            "sing-box was not found",
            "Install it with `sudo pacman -S sing-box` or set SING_BOX_PATH.",
        )),
    }

    checks.extend(check_migration());
    checks.extend(check_config());
    checks.extend(check_daemon());
    checks.push(check_clipboard());
    checks.push(check_killswitch(root));
    checks.push(check_polkit(root));
    checks.extend(check_omarchy());
    checks
}

fn print_report(checks: &[Check]) -> io::Result<()> {
    let stdout = io::stdout();
    let use_color = stdout.is_terminal();
    write_report(stdout.lock(), checks, use_color)
}

fn write_report(mut writer: impl Write, checks: &[Check], use_color: bool) -> io::Result<()> {
    for check in checks {
        write_check(&mut writer, check, "", use_color)?;
    }
    Ok(())
}

fn write_check(
    writer: &mut impl Write,
    check: &Check,
    indent: &str,
    use_color: bool,
) -> io::Result<()> {
    let (symbol, color) = match check.level {
        Level::Pass => ("✓", 10),
        Level::Warning => ("!", 11),
        Level::Failure => ("✗", 9),
        Level::Optional => ("○", 15),
    };
    let mut lines = check.message.lines();
    let message = lines.next().unwrap_or_default();
    if use_color {
        writeln!(
            writer,
            "{indent}\x1b[38;5;{color}m{symbol}\x1b[39m {message}"
        )?;
    } else {
        writeln!(writer, "{indent}{symbol} {message}")?;
    }
    for line in lines {
        writeln!(writer, "{indent}  {line}")?;
    }
    if let Some(remedy) = &check.remedy {
        writeln!(writer, "{indent}  Fix: {remedy}")?;
    }
    for detail in &check.details {
        write_check(writer, detail, &format!("{indent}  "), use_color)?;
    }
    Ok(())
}

fn check_legacy_aur_package(root: &Path) -> Option<Check> {
    root.join(LEGACY_AUR_PACKAGE_LICENSE).exists().then(|| {
        Check::warning(
            "Installed from kvn-tui-bin, which is renamed to kvn-bin and will stop receiving updates",
            "Run `yay -S kvn-bin` and confirm the removal of kvn-tui-bin; profiles, settings and daemon autostart are kept.",
        )
    })
}

fn find_singbox() -> Option<PathBuf> {
    if let Some(value) = env::var_os("SING_BOX_PATH") {
        let path = PathBuf::from(value);
        return executable_file(&path).then_some(path);
    }
    find_on_path("sing-box")
}

fn find_on_path(name: &str) -> Option<PathBuf> {
    let path = env::var_os("PATH")?;
    env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|candidate| executable_file(candidate))
}

fn executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;

    path.metadata()
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

fn check_singbox_version(path: &Path) -> Check {
    let display = path.display();
    let output = Command::new(path).arg("version").output();
    let Ok(output) = output else {
        return Check::failure(
            format!("sing-box found at {display}, but could not be executed"),
            "Check the binary permissions or SING_BOX_PATH.",
        );
    };
    if !output.status.success() {
        return Check::failure(
            format!("sing-box found at {display}, but `version` failed"),
            "Reinstall sing-box and run `kvn doctor` again.",
        );
    }

    let text = combined_output(&output);
    match parse_version(&text) {
        Some(version) if version >= MIN_SINGBOX_VERSION => Check::pass(format!(
            "sing-box found: {display} ({})",
            format_version(version)
        )),
        Some(version) => Check::failure(
            format!(
                "sing-box {} is too old; version {} or newer is required",
                format_version(version),
                format_version(MIN_SINGBOX_VERSION)
            ),
            "Upgrade it with `sudo pacman -Syu sing-box`.",
        ),
        None => Check::failure(
            format!("could not determine the sing-box version from {display}"),
            "Run `sing-box version` and verify that the installation is valid.",
        ),
    }
}

fn combined_output(output: &Output) -> String {
    format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn parse_version(text: &str) -> Option<(u64, u64, u64)> {
    text.split_whitespace().find_map(|word| {
        let candidate = word
            .trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '.' && c != '-')
            .trim_start_matches('v');
        let core = candidate
            .split_once('-')
            .map_or(candidate, |(core, _)| core);
        let mut parts = core.split('.');
        let major = parts.next()?.parse().ok()?;
        let minor = parts.next()?.parse().ok()?;
        let patch = parts.next()?.parse().ok()?;
        Some((major, minor, patch))
    })
}

fn format_version(version: (u64, u64, u64)) -> String {
    format!("{}.{}.{}", version.0, version.1, version.2)
}

fn check_capabilities(path: &Path) -> Check {
    let output = Command::new("getcap").arg(path).output();
    let Ok(output) = output else {
        return Check::warning(
            "could not inspect sing-box capabilities because `getcap` is unavailable",
            "Install `libcap` and run `kvn doctor` again.",
        );
    };
    let text = String::from_utf8_lossy(&output.stdout).to_ascii_lowercase();
    if output.status.success()
        && text.contains("cap_net_admin")
        && text.contains("cap_net_raw")
        && (text.contains("=ep") || text.contains("+ep"))
    {
        Check::pass("sing-box has cap_net_admin and cap_net_raw")
    } else {
        Check::failure(
            "sing-box is missing the capabilities required for TUN mode",
            format!(
                "Run `sudo setcap cap_net_admin,cap_net_raw+ep {}`.",
                path.display()
            ),
        )
    }
}

fn unresolved_config_directory() -> Check {
    Check::failure(
        "the configuration directory could not be resolved",
        "Ensure HOME or XDG_CONFIG_HOME points to a writable directory.",
    )
}

fn check_migration() -> Option<Check> {
    match crate::paths::migration::Migration::inspect() {
        Ok(None) => None,
        Ok(Some(plan)) => Some(Check::warning(
            format!("Legacy directory remains at {}", plan.legacy.display()),
            if plan.has_config() {
                "Open kvn to migrate your files. If startup fails, check the kvn.service journal."
            } else {
                "Check for logs or geo files left behind after migration."
            },
        )),
        Err(error) => Some(Check::failure(
            format!("{error:#}"),
            "Resolve the migration problem before starting kvn.",
        )),
    }
}

fn check_config() -> Vec<Check> {
    let (Ok(paths), Some(routing_path)) = (ConfigPaths::current(), crate::paths::routing_path())
    else {
        return vec![unresolved_config_directory()];
    };
    let directory = paths.profiles.parent().expect("profiles path has a parent");
    let load = crate::config::load_config_read_only_at(&paths);
    let check_file = |file: ConfigFile, missing| {
        let name = file.name();
        if missing {
            Check::optional(format!("{name} (not created yet)"))
        } else if let Some(error) = load.error(file) {
            let message = config_file_error(error, paths.of(file));
            Check::failure(
                format!("{name} — {message}"),
                format!("Correct {name} or restore its backup."),
            )
        } else {
            Check::pass(name)
        }
    };
    let (profiles, settings) = match load.source {
        ConfigSource::Split {
            profiles_missing,
            settings_missing,
        } => (
            check_file(ConfigFile::Profiles, profiles_missing),
            check_file(ConfigFile::Settings, settings_missing),
        ),
        ConfigSource::Combined => (
            check_file(ConfigFile::Profiles, false),
            Check::optional("settings.json (stored in legacy profiles.json)"),
        ),
        ConfigSource::Unresolved => return vec![unresolved_config_directory()],
    };
    let (routing_check, routing) = check_routing(&routing_path);
    let group = config_group(directory, [profiles, settings, routing_check]);
    let rule_order = routing
        .filter(|_| group.level != Level::Failure)
        .and_then(|routing| check_rule_order(&load.config, &routing));
    std::iter::once(group).chain(rule_order).collect()
}

fn config_group(directory: &Path, files: [Check; 3]) -> Check {
    let directory = directory.display();
    if files.iter().all(|file| file.level == Level::Optional) {
        return Check::pass(format!(
            "configuration files have not been created in {directory}/"
        ));
    }
    let valid: Vec<_> = files
        .iter()
        .filter(|file| file.level == Level::Pass)
        .map(|file| file.message.as_str())
        .collect();
    if valid.len() == files.len() {
        return Check::pass(format!(
            "configuration is valid in {directory}/\n{}",
            valid.join(", ")
        ));
    }
    let mut group = if files.iter().any(|file| file.level == Level::Failure) {
        Check::new(
            Level::Failure,
            format!("configuration needs attention in {directory}/"),
            None,
        )
    } else {
        Check::pass(format!("configuration in {directory}/"))
    };
    if !valid.is_empty() {
        group.details.push(Check::pass(valid.join(", ")));
    }
    group
        .details
        .extend(files.into_iter().filter(|file| file.level != Level::Pass));
    group
}

fn config_file_error(error: &anyhow::Error, path: &Path) -> String {
    let message = error.root_cause().to_string();
    let path_prefix = format!("{path:?} ");
    let detail = message
        .strip_prefix(&path_prefix)
        .or_else(|| message.strip_prefix("config ")?.strip_prefix(&path_prefix));
    match detail {
        Some(detail) => detail.to_owned(),
        None => message,
    }
}

fn check_routing(path: &Path) -> (Check, Option<RoutingConfig>) {
    let name = "routing.json";
    let result = match crate::config::read_optional(path) {
        Ok(Some(contents)) => match crate::config::routing::check_routing(&contents) {
            Ok(routing) => return (Check::pass(name), Some(routing)),
            Err(problem) => routing_problem_message(&contents, path, problem),
        },
        Ok(None) => return (Check::optional("routing.json (not created yet)"), None),
        Err(error) => format!("{name} — {}", config_file_error(&error, path)),
    };
    (
        Check::failure(
            result,
            "Correct routing.json or delete it to recreate the defaults.",
        ),
        None,
    )
}

fn routing_problem_message(contents: &str, path: &Path, problem: RoutingProblem) -> String {
    let at_line = |line: Option<usize>, message: &str| match line {
        Some(line) => format!("routing.json:{line} — {message}"),
        None => format!("routing.json — {message}"),
    };
    match problem {
        RoutingProblem::Invalid(diagnostics) => {
            let index = JsonIndex::new(contents);
            diagnostics
                .iter()
                .map(|problem| at_line(index.nearest_line(&problem.pointer), &problem.message))
                .collect::<Vec<_>>()
                .join("\n")
        }
        RoutingProblem::NewerSchema(_) => {
            let line = JsonIndex::new(contents).line("/schema_version");
            let message = config_file_error(&problem.into_error(path), path);
            at_line(line, &message)
        }
        RoutingProblem::Json(error) | RoutingProblem::Shape(error) => {
            at_line(None, &error.to_string())
        }
    }
}

fn check_rule_order(config: &Config, routing: &RoutingConfig) -> Option<Check> {
    let profile = config
        .settings
        .last_connected_profile
        .and_then(|id| config.profiles.iter().find(|profile| profile.id == id))
        .or(config.profiles.first())?;
    let states = if crate::paths::geo_dir().is_dir() {
        crate::geo::GeoManager::new()
            .ok()?
            .states(&crate::route_plan::active_rule_sets(
                &config.settings,
                routing,
            ))
    } else {
        Default::default()
    };
    let warning = crate::singbox::config::rule_order_dns_warning(
        profile,
        &config.settings,
        routing,
        &states,
    )?;
    Some(Check::warning(
        warning,
        "Move the rule above the IP rule in routing.json.",
    ))
}

fn check_daemon() -> Vec<Check> {
    let unit = crate::systemd::DAEMON_UNIT;
    let mut checks = Vec::with_capacity(2);
    match systemctl_user_is_enabled() {
        Some(true) => checks.push(Check::pass("daemon autostart is enabled")),
        Some(false) => checks.push(Check::warning(
            "daemon autostart is not enabled",
            format!("Run `systemctl --user enable --now {unit}`."),
        )),
        None => checks.push(Check::warning(
            "systemd user service status could not be checked",
            format!("Run `systemctl --user status {unit}` to inspect it."),
        )),
    }

    let stale = crate::systemd::autostart_wants_dir()
        .map(|dir| stale_autostart_units(&dir))
        .unwrap_or_default();
    for unit_name in stale {
        checks.push(Check::warning(
            format!("daemon autostart points at {unit_name}, which is no longer installed"),
            format!("Run `systemctl --user disable {unit_name}`, then `systemctl --user enable --now {unit}`."),
        ));
    }

    match crate::ipc::reachable_socket() {
        Err(error) => checks.push(Check::failure(
            format!("daemon IPC path is unavailable: {error}"),
            "Run kvn from a desktop user session with XDG_RUNTIME_DIR set.",
        )),
        Ok(Some(path)) => checks.push(Check::pass(format!(
            "daemon IPC socket is reachable: {}",
            path.display()
        ))),
        Ok(None) => checks.push(Check::warning(
            "daemon IPC socket is not reachable",
            format!(
                "Start it with `systemctl --user start {unit}`; kvn can also start it on demand."
            ),
        )),
    }
    checks
}

fn stale_autostart_units(wants_dir: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(wants_dir) else {
        return Vec::new();
    };
    let mut stale: Vec<String> = entries
        .flatten()
        .filter(|entry| entry.path().is_symlink() && !entry.path().exists())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| name.starts_with("kvn") && name.ends_with(".service"))
        .collect();
    stale.sort();
    stale
}

fn systemctl_user_is_enabled() -> Option<bool> {
    let output = Command::new("systemctl")
        .arg("--user")
        .args(["is-enabled", crate::systemd::DAEMON_UNIT])
        .output()
        .ok()?;
    if output.status.success() {
        return Some(true);
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    matches!(stdout.trim(), "disabled" | "static" | "indirect").then_some(false)
}

fn check_clipboard() -> Check {
    let wayland = env::var_os("WAYLAND_DISPLAY").is_some();
    let x11 = env::var("XDG_SESSION_TYPE").is_ok_and(|value| value.eq_ignore_ascii_case("x11"));
    if wayland && find_on_path("wl-paste").is_some() && find_on_path("wl-copy").is_some() {
        Check::pass("clipboard backend: wl-clipboard")
    } else if x11 && find_on_path("xclip").is_some() {
        Check::pass("clipboard backend: xclip")
    } else if x11 && find_on_path("xsel").is_some() {
        Check::pass("clipboard backend: xsel")
    } else if find_on_path("wl-paste").is_some() && find_on_path("wl-copy").is_some() {
        Check::pass("clipboard backend: wl-clipboard")
    } else if find_on_path("xclip").is_some() {
        Check::pass("clipboard backend: xclip")
    } else if find_on_path("xsel").is_some() {
        Check::pass("clipboard backend: xsel")
    } else {
        Check::warning(
            "no clipboard backend was found; import and export will be unavailable",
            "Install `wl-clipboard` on Wayland or `xclip`/`xsel` on X11.",
        )
    }
}

fn check_killswitch(root: &Path) -> Check {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let helper = crate::integration_files::under_root(
        root,
        crate::integration_files::KILLSWITCH_HELPER_PATH,
    );
    let path = helper.as_path();
    if crate::integration_files::legacy_killswitch_installed(root) {
        return Check::failure(
            "kill switch migration is incomplete",
            "Run `sudo kvn refresh --killswitch --polkit --if-outdated`.",
        );
    }
    if !path.is_file() {
        return Check::optional("kill switch is not installed (optional)");
    }
    let Ok(metadata) = path.metadata() else {
        return Check::warning(
            "kill switch helper metadata could not be read",
            "Reinstall it with `sudo kvn setup --killswitch`.",
        );
    };
    let mode = metadata.permissions().mode() & 0o777;
    if metadata.uid() != 0 || mode & 0o022 != 0 {
        return Check::warning(
            format!(
                "kill switch helper has unsafe ownership or mode (uid {}, {:03o})",
                metadata.uid(),
                mode
            ),
            "Reinstall it with `sudo kvn setup --killswitch`.",
        );
    }
    if let Some(check) =
        outdated_killswitch_check(crate::integration_files::outdated_killswitch_files(root))
    {
        return check;
    }
    if let Some(check) = check_killswitch_session(IntegrationGroups::probe().kill_switch) {
        return check;
    }

    match Command::new("sudo")
        .arg("-n")
        .arg(path)
        .arg("check")
        .output()
    {
        Ok(output) if output.status.success() => {
            Check::pass("kill switch helper and passwordless authorization are active")
        }
        Ok(_) => Check::warning(
            "kill switch helper is installed but passwordless authorization is unavailable",
            "Run `sudo kvn setup --killswitch`, then reboot to activate the `kvn-killswitch` group.",
        ),
        Err(_) => Check::warning(
            "kill switch helper is installed but `sudo` could not be executed",
            "Install sudo and run `sudo kvn setup --killswitch`.",
        ),
    }
}

fn outdated_killswitch_check(outdated: Vec<&str>) -> Option<Check> {
    (!outdated.is_empty()).then(|| {
        Check::failure(
            format!(
                "kill switch system files are outdated: {}",
                outdated.join(", ")
            ),
            "Run `sudo kvn setup --killswitch`.",
        )
    })
}

fn check_killswitch_session(status: Option<GroupStatus>) -> Option<Check> {
    match status? {
        GroupStatus::Active => None,
        GroupStatus::PendingActivation => Some(Check::warning(
            "kill switch is installed but the current session does not include the `kvn-killswitch` group",
            "Reboot to activate the `kvn-killswitch` group.",
        )),
        GroupStatus::NotMember => Some(Check::warning(
            "kill switch is installed but the current user is not in the `kvn-killswitch` group",
            "Run `sudo kvn setup --killswitch`, then reboot to activate the `kvn-killswitch` group.",
        )),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PolkitStatus {
    Ready,
    IdentityUnknown,
    PkcheckUnavailable,
    Denied { action: &'static str },
    CheckFailed { action: &'static str, error: String },
    GroupPendingActivation,
}

fn polkit_status(root: &Path) -> PolkitStatus {
    let group = IntegrationGroups::probe().polkit;
    let status = polkit_status_for(group);
    if matches!(status, PolkitStatus::Denied { .. }) && polkit_reboot_pending(root, group) {
        return PolkitStatus::GroupPendingActivation;
    }
    status
}

fn polkit_action_registered(action: &str) -> Result<bool> {
    let output = Command::new("pkaction").output()?;
    anyhow::ensure!(
        output.status.success(),
        "{}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(String::from_utf8(output.stdout)?
        .lines()
        .any(|id| id == action))
}

fn polkit_status_for(group: Option<GroupStatus>) -> PolkitStatus {
    let Some(identity) = polkit_process_identity() else {
        return PolkitStatus::IdentityUnknown;
    };
    for action in POLKIT_DNS_ACTIONS {
        if action == FLUSH_CACHES_ACTION {
            match polkit_action_registered(action) {
                Ok(false) => continue,
                Ok(true) => {}
                Err(error) => {
                    return PolkitStatus::CheckFailed {
                        action,
                        error: format!("pkaction: {error}"),
                    };
                }
            }
        }
        let output = Command::new("pkcheck")
            .args(["--action-id", action, "--process", &identity])
            .output();
        let Ok(output) = output else {
            return PolkitStatus::PkcheckUnavailable;
        };

        // NOTE: pkcheck exits 2 when authorization would need an authentication
        // dialog; doctor never passes --allow-user-interaction, so that is a denial.
        match output.status.code() {
            Some(0) => {}
            Some(1 | 2) => return PolkitStatus::Denied { action },
            _ => {
                return PolkitStatus::CheckFailed {
                    action,
                    error: String::from_utf8_lossy(&output.stderr).trim().to_string(),
                };
            }
        }
    }
    if group == Some(GroupStatus::PendingActivation) {
        return PolkitStatus::GroupPendingActivation;
    }
    PolkitStatus::Ready
}

fn polkit_reboot_pending(root: &Path, group: Option<GroupStatus>) -> bool {
    group == Some(GroupStatus::PendingActivation)
        && crate::integration_files::polkit_rule_state(root)
            == crate::integration_files::StampState::Current
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum AutoConnectBlock {
    PendingReboot,
    Denied,
}

pub(crate) fn auto_connect_block(root: &Path) -> Option<AutoConnectBlock> {
    let group = IntegrationGroups::probe().polkit;
    if !matches!(polkit_status_for(group), PolkitStatus::Denied { .. }) {
        return None;
    }
    Some(if polkit_reboot_pending(root, group) {
        AutoConnectBlock::PendingReboot
    } else {
        AutoConnectBlock::Denied
    })
}

pub(crate) fn polkit_readiness() -> Result<()> {
    polkit_readiness_from(polkit_status(Path::new("/")))
}

fn polkit_readiness_from(status: PolkitStatus) -> Result<()> {
    match status {
        PolkitStatus::Ready => Ok(()),
        PolkitStatus::IdentityUnknown => {
            anyhow::bail!("polkit authorization could not be verified")
        }
        PolkitStatus::PkcheckUnavailable => {
            anyhow::bail!("polkit authorization could not be verified: `pkcheck` is unavailable")
        }
        PolkitStatus::Denied { .. } => anyhow::bail!(
            "passwordless polkit is not set up; run `sudo kvn setup --polkit`, then reboot"
        ),
        PolkitStatus::CheckFailed { error, .. } => {
            anyhow::bail!("polkit authorization could not be verified: {error}")
        }
        PolkitStatus::GroupPendingActivation => {
            anyhow::bail!("reboot to activate the `kvn-sbx` group")
        }
    }
}

pub(crate) fn integration_setup(root: &Path) -> IntegrationSetup {
    let groups = IntegrationGroups::probe();
    IntegrationSetup {
        polkit: polkit_setup_state_from(
            polkit_status_for(groups.polkit),
            crate::integration_files::polkit_rule_state(root),
            groups.polkit,
        ),
        kill_switch: killswitch_setup_state_from(
            killswitch_files_installed(root),
            groups.kill_switch,
        ),
        polkit_group_active: groups.polkit == Some(GroupStatus::Active),
        kill_switch_group_active: groups.kill_switch == Some(GroupStatus::Active),
    }
}

fn killswitch_files_installed(root: &Path) -> bool {
    crate::integration_files::under_root(root, crate::integration_files::KILLSWITCH_HELPER_PATH)
        .is_file()
        && crate::integration_files::outdated_killswitch_files(root).is_empty()
}

// NOTE: an unverifiable polkit answer (`pkcheck` missing, identity unknown)
// reads as `Missing`: rerunning `sudo kvn setup --polkit` is harmless, while
// claiming the setup is done is not.
fn polkit_setup_state_from(
    status: PolkitStatus,
    rule: crate::integration_files::StampState,
    group: Option<GroupStatus>,
) -> SetupState {
    use crate::integration_files::StampState;

    // NOTE: a denial is one reboot away only while the group itself is pending.
    // With the group active the rule is simply not effective, and a user who is
    // not a member needs `setup --polkit` to be added — neither is fixed by
    // rebooting, so both keep the setup command.
    match status {
        PolkitStatus::Ready => SetupState::Ready,
        PolkitStatus::GroupPendingActivation | PolkitStatus::Denied { .. }
            if rule == StampState::Current && group == Some(GroupStatus::PendingActivation) =>
        {
            SetupState::PendingReboot
        }
        _ => SetupState::Missing,
    }
}

fn killswitch_setup_state_from(files_installed: bool, group: Option<GroupStatus>) -> SetupState {
    if !files_installed {
        return SetupState::Missing;
    }
    match group {
        Some(GroupStatus::Active) => SetupState::Ready,
        Some(GroupStatus::PendingActivation) => SetupState::PendingReboot,
        Some(GroupStatus::NotMember) | None => SetupState::Missing,
    }
}

fn check_polkit(root: &Path) -> Check {
    polkit_check(
        polkit_status(root),
        crate::integration_files::polkit_rule_state(root),
    )
}

fn polkit_check(status: PolkitStatus, rule: crate::integration_files::StampState) -> Check {
    use crate::integration_files::StampState;

    let rule_grants_access = matches!(
        status,
        PolkitStatus::Ready | PolkitStatus::GroupPendingActivation
    );
    match rule {
        StampState::Outdated => return polkit_outdated_check(),
        StampState::Missing if rule_grants_access => return polkit_outdated_check(),
        _ => {}
    }
    match status {
        PolkitStatus::Ready => Check::pass("all required polkit DNS authorizations are active"),
        PolkitStatus::IdentityUnknown => Check::warning(
            "polkit authorization could not be checked",
            "Run `kvn doctor` again or inspect polkit with `sudo kvn setup --polkit`.",
        ),
        PolkitStatus::PkcheckUnavailable => Check::warning(
            "`pkcheck` is unavailable, so polkit authorization could not be checked",
            "Install the `polkit` package and run `kvn doctor` again.",
        ),
        PolkitStatus::Denied { action } => Check::warning(
            format!("passwordless polkit authorization is missing for {action}"),
            "Run `sudo kvn setup --polkit`, then reboot to activate the `kvn-sbx` group.",
        ),
        PolkitStatus::CheckFailed { action, error } => Check::warning(
            format!("polkit authorization for {action} could not be checked: {error}"),
            "Verify that polkit is running, then run `kvn doctor` again.",
        ),
        PolkitStatus::GroupPendingActivation => polkit_group_pending_check(),
    }
}

fn polkit_outdated_check() -> Check {
    Check::failure("polkit rule is outdated", "Run `sudo kvn setup --polkit`.")
}

fn polkit_group_pending_check() -> Check {
    Check::warning(
        "polkit rule is installed but the current session does not include the `kvn-sbx` group",
        "Reboot to activate the `kvn-sbx` group.",
    )
}

fn polkit_process_identity() -> Option<String> {
    use std::os::unix::fs::MetadataExt;

    let pid = std::process::id();
    let stat = std::fs::read_to_string("/proc/self/stat").ok()?;
    let start_time = proc_start_time(&stat)?;
    let uid = std::fs::metadata("/proc/self").ok()?.uid();
    Some(format!("{pid},{start_time},{uid}"))
}

// NOTE: field 2 of /proc/<pid>/stat is the command name in parentheses and may
// itself contain spaces and `)`, so fields are counted after the last `) `;
// starttime is field 22.
fn proc_start_time(stat: &str) -> Option<&str> {
    stat.rsplit_once(") ")?.1.split_whitespace().nth(19)
}

fn check_omarchy() -> Vec<Check> {
    let theme = crate::omarchy::detect_omarchy_theme();
    match (theme, crate::omarchy::installed_major_version()) {
        (None, None) => vec![Check::optional("Omarchy was not detected (optional)")],
        (_, Some(major)) if major < 4 => vec![Check::warning(
            format!("Omarchy {major} detected; kvn requires Omarchy 4 or newer"),
            "Upgrade Omarchy, then run `kvn setup --omarchy`.",
        )],
        (theme, _) => check_omarchy_integration(
            theme,
            crate::omarchy::installed_omakvn(),
            crate::omarchy::launcher_needs_update(),
        ),
    }
}

fn check_omarchy_integration(
    theme: Option<String>,
    plugin: Option<crate::omarchy::OmakvnPlugin>,
    launcher_files_need_update: bool,
) -> Vec<Check> {
    use crate::omarchy::{
        OMAKVN_MIN_VERSION, OMAKVN_PLUGIN_ID, OMARCHY_SETUP_COMMAND, omakvn_update_command,
    };

    let Some(plugin) = plugin else {
        return vec![Check::warning(
            format!("Omarchy detected; {OMAKVN_PLUGIN_ID} plugin is not installed"),
            "Run `kvn setup --omarchy` to install the plugin, app launcher, and icons.",
        )];
    };
    let plugin_version = match &plugin.version {
        Some(version) => format!("{OMAKVN_PLUGIN_ID} {version}"),
        None => format!("{OMAKVN_PLUGIN_ID} without a version"),
    };
    if plugin.state() == crate::omarchy::OmakvnState::Outdated {
        let message = if launcher_files_need_update {
            format!(
                "Omarchy integration needs an update — {plugin_version} (minimum {OMAKVN_MIN_VERSION}) and launcher files"
            )
        } else {
            format!("{plugin_version} is older than {OMAKVN_MIN_VERSION}, which this kvn requires")
        };
        let command = omakvn_update_command(launcher_files_need_update);
        return vec![Check::warning(message, format!("Run `{command}`."))];
    }
    let status = match theme {
        Some(theme) => Check::pass(format!(
            "Omarchy detected; active theme: {theme}; {plugin_version}"
        )),
        None => Check::pass(format!("Omarchy detected; {plugin_version}")),
    };
    let mut checks = vec![status];
    if launcher_files_need_update {
        checks.push(Check::warning(
            "kvn launcher files need an update",
            format!("Run `{OMARCHY_SETUP_COMMAND}` to update the app launcher."),
        ));
    }
    checks
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::omarchy::OMAKVN_PLUGIN_ID;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn legacy_aur_package_check_warns_only_for_kvn_tui_bin() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(check_legacy_aur_package(root.path()), None);

        let license = root.path().join(LEGACY_AUR_PACKAGE_LICENSE);
        std::fs::create_dir_all(license.parent().unwrap()).unwrap();
        std::fs::write(&license, "MIT").unwrap();
        let check = check_legacy_aur_package(root.path()).unwrap();
        assert_eq!(check.level, Level::Warning);
        assert!(check.remedy.unwrap().contains("yay -S kvn-bin"));
    }

    #[test]
    fn stale_autostart_units_reports_a_dangling_enable_symlink() {
        let wants = tempfile::tempdir().unwrap();
        assert!(stale_autostart_units(wants.path()).is_empty());

        std::os::unix::fs::symlink(
            wants.path().join("gone/kvn-tui.service"),
            wants.path().join("kvn-tui.service"),
        )
        .unwrap();

        assert_eq!(stale_autostart_units(wants.path()), vec!["kvn-tui.service"]);
    }

    #[test]
    fn stale_autostart_units_ignores_resolving_and_foreign_links() {
        let wants = tempfile::tempdir().unwrap();
        let unit = wants.path().join("installed.service");
        fs::write(&unit, "[Unit]\n").unwrap();
        std::os::unix::fs::symlink(&unit, wants.path().join("kvn.service")).unwrap();
        std::os::unix::fs::symlink(
            wants.path().join("gone/pipewire.service"),
            wants.path().join("pipewire.service"),
        )
        .unwrap();

        assert!(stale_autostart_units(wants.path()).is_empty());
    }

    #[test]
    fn stale_autostart_units_tolerates_a_missing_directory() {
        let root = tempfile::tempdir().unwrap();
        assert!(stale_autostart_units(&root.path().join("nope")).is_empty());
    }

    struct EnvGuard {
        key: &'static str,
        previous: Option<std::ffi::OsString>,
    }

    impl EnvGuard {
        fn set(key: &'static str, value: impl AsRef<std::ffi::OsStr>) -> Self {
            let previous = env::var_os(key);
            unsafe { env::set_var(key, value) };
            Self { key, previous }
        }

        fn remove(key: &'static str) -> Self {
            let previous = env::var_os(key);
            unsafe { env::remove_var(key) };
            Self { key, previous }
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            match &self.previous {
                Some(value) => unsafe { env::set_var(self.key, value) },
                None => unsafe { env::remove_var(self.key) },
            }
        }
    }

    fn executable(dir: &Path, name: &str, body: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[test]
    fn parses_release_and_prerelease_versions() {
        assert_eq!(parse_version("sing-box version 1.13.15"), Some((1, 13, 15)));
        assert_eq!(parse_version("sing-box v1.12.0-beta.1"), Some((1, 12, 0)));
    }

    #[test]
    fn rejects_output_without_semver() {
        assert_eq!(parse_version("sing-box development build"), None);
    }

    #[test]
    fn version_comparison_rejects_old_releases() {
        assert!((1, 13, 99) < MIN_SINGBOX_VERSION);
        assert!((1, 14, 0) >= MIN_SINGBOX_VERSION);
    }

    #[test]
    fn executable_file_checks_execute_bits() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tool");
        std::fs::write(&path, b"tool").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(!executable_file(&path));
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(executable_file(&path));
    }

    #[test]
    fn failure_check_has_remedy() {
        let check = Check::failure("broken", "fix it");
        assert_eq!(check.level, Level::Failure);
        assert_eq!(check.remedy.as_deref(), Some("fix it"));
    }

    #[test]
    fn optional_check_does_not_have_remedy() {
        let check = Check::optional("not installed");
        assert_eq!(check.level, Level::Optional);
        assert!(check.remedy.is_none());
    }

    #[test]
    fn parses_start_time_from_proc_stat() {
        let stat = "123 (kvn tui) S 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 424242 20";
        assert_eq!(proc_start_time(stat), Some("424242"));
    }

    #[test]
    fn rejects_malformed_proc_stat() {
        assert_eq!(proc_start_time("not proc stat"), None);
    }

    #[test]
    fn singbox_version_check_covers_success_and_failures() {
        let _lock = crate::test_helpers::ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();

        let current = executable(dir.path(), "current", "echo 'sing-box version 1.14.0'");
        assert_eq!(check_singbox_version(&current).level, Level::Pass);

        let old = executable(dir.path(), "old", "echo 'sing-box version 1.13.2'");
        assert_eq!(check_singbox_version(&old).level, Level::Failure);

        let unknown = executable(dir.path(), "unknown", "echo 'development build'");
        assert_eq!(check_singbox_version(&unknown).level, Level::Failure);

        let failing = executable(dir.path(), "failing", "exit 7");
        assert_eq!(check_singbox_version(&failing).level, Level::Failure);

        assert_eq!(
            check_singbox_version(&dir.path().join("missing")).level,
            Level::Failure
        );
    }

    #[test]
    fn path_and_singbox_resolution_use_environment() {
        let _lock = crate::test_helpers::ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let binary = executable(dir.path(), "sing-box", "exit 0");
        let _path = EnvGuard::set("PATH", dir.path());
        let _override = EnvGuard::remove("SING_BOX_PATH");
        assert_eq!(find_on_path("sing-box"), Some(binary.clone()));
        assert_eq!(find_singbox(), Some(binary.clone()));

        let _override = EnvGuard::set("SING_BOX_PATH", &binary);
        assert_eq!(find_singbox(), Some(binary));
    }

    #[test]
    fn capability_check_classifies_getcap_output() {
        let _lock = crate::test_helpers::ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let binary = executable(dir.path(), "sing-box", "exit 0");

        executable(
            dir.path(),
            "getcap",
            "echo \"$1 cap_net_admin,cap_net_raw=ep\"",
        );
        let _path = EnvGuard::set("PATH", dir.path());
        assert_eq!(check_capabilities(&binary).level, Level::Pass);

        executable(dir.path(), "getcap", "exit 0");
        assert_eq!(check_capabilities(&binary).level, Level::Failure);
    }

    #[test]
    fn capability_check_warns_when_getcap_is_missing() {
        let _lock = crate::test_helpers::ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let binary = executable(dir.path(), "sing-box", "exit 0");
        let empty = tempfile::tempdir().unwrap();
        let _path = EnvGuard::set("PATH", empty.path());
        assert_eq!(check_capabilities(&binary).level, Level::Warning);
    }

    #[test]
    fn config_report_groups_valid_files_and_locates_routing_errors() {
        let _lock = crate::test_helpers::ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _xdg = EnvGuard::set("XDG_CONFIG_HOME", dir.path());
        let directory = crate::paths::config_dir().unwrap();
        let routing = crate::paths::routing_path().unwrap();

        assert_eq!(
            check_config(),
            vec![Check::pass(format!(
                "configuration files have not been created in {}/",
                directory.display()
            ))]
        );
        assert!(!directory.exists());
        crate::config::save_config(&crate::test_helpers::saved_config()).unwrap();
        fs::write(
            &routing,
            serde_json::to_vec(&RoutingConfig::default()).unwrap(),
        )
        .unwrap();
        let mut output = Vec::new();
        write_report(&mut output, &check_config(), false).unwrap();
        assert_eq!(
            String::from_utf8(output).unwrap(),
            format!(
                "✓ configuration is valid in {}/\n  profiles.json, settings.json, routing.json\n",
                directory.display()
            ),
        );

        fs::write(
            &routing,
            "{\n  \"schema_version\": 1,\n  \"modes\": [],\n  \"rule_sets\": {}\n}",
        )
        .unwrap();
        let mut output = Vec::new();
        write_report(&mut output, &check_config(), false).unwrap();
        assert_eq!(
            String::from_utf8(output).unwrap(),
            format!(
                concat!(
                    "✗ configuration needs attention in {}/\n",
                    "  ✓ profiles.json, settings.json\n",
                    "  ✗ routing.json:3 — /modes: the global mode is missing; it is required\n",
                    "    Fix: Correct routing.json or delete it to recreate the defaults.\n",
                ),
                directory.display()
            ),
        );
    }

    #[test]
    fn config_report_includes_errors_from_both_split_files() {
        let _lock = crate::test_helpers::ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _xdg = EnvGuard::set("XDG_CONFIG_HOME", dir.path());
        let paths = ConfigPaths::current().unwrap();
        fs::create_dir_all(paths.profiles.parent().unwrap()).unwrap();
        fs::write(&paths.profiles, "not json").unwrap();
        fs::write(
            &paths.settings,
            "{\n  \"schema_version\": 1,\n  \"theme\": \"missing\"\n}",
        )
        .unwrap();

        let checks = check_config();
        assert_eq!(checks[0].failure_count(), 2);
        let failures: Vec<_> = checks[0]
            .details
            .iter()
            .filter(|check| check.level == Level::Failure)
            .collect();
        assert_eq!(failures.len(), 2);
        assert!(failures[0].message.starts_with("profiles.json — "));
        assert!(failures[0].message.contains("line 1 column"));
        assert!(failures[1].message.starts_with("settings.json — line 3:"));
    }

    #[test]
    fn config_report_recognizes_combined_profiles_without_creating_settings() {
        let _lock = crate::test_helpers::ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _xdg = EnvGuard::set("XDG_CONFIG_HOME", dir.path());
        let paths = ConfigPaths::current().unwrap();
        fs::create_dir_all(paths.profiles.parent().unwrap()).unwrap();
        let mut combined = serde_json::to_value(crate::test_helpers::saved_config()).unwrap();
        combined["schema_version"] = 8.into();
        fs::write(&paths.profiles, combined.to_string()).unwrap();

        let checks = check_config();
        assert_eq!(checks[0].level, Level::Pass);
        assert_eq!(checks[0].details[0], Check::pass("profiles.json"));
        assert_eq!(
            checks[0].details[1],
            Check::optional("settings.json (stored in legacy profiles.json)")
        );
        assert!(!paths.settings.exists());
    }

    #[test]
    fn migration_report_distinguishes_pending_files_from_conflicts() {
        let _lock = crate::test_helpers::ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _xdg = EnvGuard::set("XDG_CONFIG_HOME", dir.path());
        let old = dir.path().join("kvn-tui");
        fs::create_dir(&old).unwrap();
        fs::write(old.join("profiles.json"), "original").unwrap();
        let pending = check_migration().unwrap();
        assert_eq!(pending.level, Level::Warning);
        assert!(pending.message.contains(old.to_str().unwrap()));
        let new = dir.path().join("kvn");
        fs::create_dir(&new).unwrap();
        fs::write(new.join("profiles.json"), "edited").unwrap();
        let conflict = check_migration().unwrap();
        assert_eq!(conflict.level, Level::Failure);
        assert!(conflict.message.contains("kvn-tui/profiles.json"));
        assert!(conflict.message.contains("kvn/profiles.json"));
    }

    #[test]
    fn rule_order_check_counts_only_downloaded_rule_sets() {
        let _lock = crate::test_helpers::ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _state = EnvGuard::set("XDG_STATE_HOME", dir.path());
        let mut config = crate::test_helpers::saved_config();
        config
            .profiles
            .push(crate::config::profile::Profile::new_vless(
                "A".into(),
                "1.1.1.1".into(),
                443,
                crate::test_helpers::TEST_UUID.into(),
            ));
        config.settings.geo_routing.set_mode("only_ru");
        config.settings.dns.fakeip_enabled = true;
        let mut routing = crate::config::routing::RoutingConfig::default();
        routing
            .modes
            .iter_mut()
            .find(|mode| mode.id == "only_ru")
            .unwrap()
            .rules
            .push(
                serde_json::from_value(serde_json::json!({
                    "domain": "youtube.com", "route": "proxy"
                }))
                .unwrap(),
            );
        assert!(check_rule_order(&config, &routing).is_none());

        let geo = crate::geo::GeoManager::new().unwrap();
        for rule_set in crate::test_helpers::region_rule_sets(crate::config::profile::GeoRegion::Ru)
        {
            std::fs::write(
                geo.rule_set_path(&rule_set),
                crate::test_helpers::RULE_SET_BYTES,
            )
            .unwrap();
        }
        let check = check_rule_order(&config, &routing).unwrap();
        assert_eq!(check.level, Level::Warning);
        assert!(
            check
                .message
                .starts_with("youtube.com is looked up past the VPN")
        );
    }

    #[test]
    fn systemd_check_classifies_enabled_disabled_and_errors() {
        let _lock = crate::test_helpers::ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _path = EnvGuard::set("PATH", dir.path());

        executable(dir.path(), "systemctl", "echo enabled");
        assert_eq!(systemctl_user_is_enabled(), Some(true));
        executable(dir.path(), "systemctl", "echo disabled; exit 1");
        assert_eq!(systemctl_user_is_enabled(), Some(false));
        executable(dir.path(), "systemctl", "echo error >&2; exit 1");
        assert_eq!(systemctl_user_is_enabled(), None);
    }

    #[test]
    fn clipboard_check_detects_backends_and_missing_tools() {
        let _lock = crate::test_helpers::ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _path = EnvGuard::set("PATH", dir.path());
        let _wayland = EnvGuard::set("WAYLAND_DISPLAY", "wayland-1");
        let _session = EnvGuard::remove("XDG_SESSION_TYPE");

        assert_eq!(check_clipboard().level, Level::Warning);
        executable(dir.path(), "wl-paste", "exit 0");
        executable(dir.path(), "wl-copy", "exit 0");
        assert_eq!(check_clipboard().level, Level::Pass);
    }

    #[test]
    fn kill_switch_session_check_requires_active_integration_group() {
        assert!(check_killswitch_session(Some(GroupStatus::Active)).is_none());

        let check = check_killswitch_session(Some(GroupStatus::PendingActivation)).unwrap();
        assert_eq!(check.level, Level::Warning);
        assert!(check.message.contains("current session"));
        assert_eq!(
            check.remedy.as_deref(),
            Some("Reboot to activate the `kvn-killswitch` group.")
        );

        let check = check_killswitch_session(Some(GroupStatus::NotMember)).unwrap();
        assert_eq!(check.level, Level::Warning);
        assert!(check.message.contains("not in the `kvn-killswitch` group"));
        assert!(
            check
                .remedy
                .as_deref()
                .unwrap()
                .starts_with("Run `sudo kvn setup --killswitch`")
        );

        assert!(check_killswitch_session(None).is_none());
    }

    #[test]
    fn omarchy_check_reports_changed_or_missing_launcher_assets() {
        let _lock = crate::test_helpers::ENV_LOCK.lock().unwrap();
        let state = tempfile::tempdir().unwrap();
        let config = tempfile::tempdir().unwrap();
        let scratch = tempfile::tempdir().unwrap();
        let _state = EnvGuard::set("XDG_STATE_HOME", state.path());
        let _config = EnvGuard::set("XDG_CONFIG_HOME", config.path());
        let _path = EnvGuard::set("PATH", scratch.path());
        let _home = EnvGuard::set("HOME", scratch.path());
        let current = state.path().join("omarchy/current");
        std::fs::create_dir_all(&current).unwrap();
        std::fs::write(current.join("theme.name"), "tokyo-night\n").unwrap();

        let checks = check_omarchy();
        let [missing] = checks.as_slice() else {
            panic!("expected only a plugin warning, got {checks:?}");
        };
        assert_eq!(missing.level, Level::Warning);
        assert!(missing.message.contains(OMAKVN_PLUGIN_ID));
        assert_eq!(
            missing.remedy.as_deref(),
            Some("Run `kvn setup --omarchy` to install the plugin, app launcher, and icons.")
        );

        let plugin = config.path().join("omarchy/plugins").join(OMAKVN_PLUGIN_ID);
        std::fs::create_dir_all(&plugin).unwrap();
        std::fs::write(
            plugin.join("manifest.json"),
            format!(
                r#"{{"id":"{OMAKVN_PLUGIN_ID}","version":"{}"}}"#,
                crate::omarchy::OMAKVN_MIN_VERSION
            ),
        )
        .unwrap();

        let checks = check_omarchy();
        let [installed] = checks.as_slice() else {
            panic!("expected only the plugin status, got {checks:?}");
        };
        assert_eq!(installed.level, Level::Pass);
        assert!(installed.message.contains("active theme: tokyo-night"));

        let desktop = scratch.path().join(crate::omarchy::LAUNCHER_DESKTOP_PATH);
        fs::create_dir_all(desktop.parent().unwrap()).unwrap();
        fs::write(&desktop, crate::omarchy::LAUNCHER_DESKTOP_ENTRY).unwrap();
        assert_eq!(check_omarchy(), vec![installed.clone()]);

        let warning = Check::warning(
            "kvn launcher files need an update",
            "Run `kvn setup --omarchy` to update the app launcher.",
        );
        let mut changed_desktop = crate::omarchy::LAUNCHER_DESKTOP_ENTRY.to_vec();
        changed_desktop.push(b'\n');
        fs::write(&desktop, changed_desktop).unwrap();
        assert_eq!(check_omarchy(), vec![installed.clone(), warning.clone()]);
        fs::write(&desktop, crate::omarchy::LAUNCHER_DESKTOP_ENTRY).unwrap();

        let applications = scratch.path().join(".local/share/applications");
        let legacy_desktop = applications.join("kvn-tui.desktop");
        fs::write(&legacy_desktop, "[Desktop Entry]\nName=Old kvn-tui\n").unwrap();
        assert_eq!(check_omarchy(), vec![installed.clone(), warning.clone()]);
        fs::remove_file(legacy_desktop).unwrap();

        let launcher = scratch.path().join(".local/bin/omarchy-launch-kvn-tui");
        fs::create_dir_all(launcher.parent().unwrap()).unwrap();
        fs::write(launcher, "#!/bin/bash\n").unwrap();
        fs::remove_file(desktop).unwrap();
        assert_eq!(check_omarchy(), vec![installed.clone(), warning]);

        fs::remove_file(plugin.join("manifest.json")).unwrap();
        assert_eq!(check_omarchy(), vec![missing.clone()]);
    }

    #[test]
    fn outdated_omakvn_only_requires_setup_with_outdated_launcher_files() {
        let minimum = crate::omarchy::OMAKVN_MIN_VERSION;
        for (version, plugin_version) in [(Some("1.1.0"), "1.1.0"), (None, "without a version")] {
            let plugin = crate::omarchy::OmakvnPlugin {
                version: version.map(|version| semver::Version::parse(version).unwrap()),
            };
            assert_eq!(
                check_omarchy_integration(None, Some(plugin.clone()), false),
                vec![Check::warning(
                    format!(
                        "{OMAKVN_PLUGIN_ID} {plugin_version} is older than {minimum}, which this kvn requires"
                    ),
                    "Run `omarchy plugin update yarikov.omakvn`.",
                )]
            );
            assert_eq!(
                check_omarchy_integration(None, Some(plugin), true),
                vec![Check::warning(
                    format!(
                        "Omarchy integration needs an update — {OMAKVN_PLUGIN_ID} {plugin_version} (minimum {minimum}) and launcher files"
                    ),
                    "Run `kvn setup --omarchy`.",
                )]
            );
        }
    }

    #[test]
    fn omarchy_three_check_reports_an_unsupported_generation() {
        let _lock = crate::test_helpers::ENV_LOCK.lock().unwrap();
        let state = tempfile::tempdir().unwrap();
        let config = tempfile::tempdir().unwrap();
        let scratch = tempfile::tempdir().unwrap();
        let _state = EnvGuard::set("XDG_STATE_HOME", state.path());
        let _config = EnvGuard::set("XDG_CONFIG_HOME", config.path());
        let _path = EnvGuard::set("PATH", scratch.path());
        let _home = EnvGuard::set("HOME", scratch.path());

        assert_eq!(check_omarchy()[0].level, Level::Optional);

        let legacy = config.path().join("omarchy/current");
        std::fs::create_dir_all(&legacy).unwrap();
        std::fs::write(legacy.join("theme.name"), "gruvbox\n").unwrap();
        assert_eq!(
            check_omarchy()[0].level,
            Level::Optional,
            "a stale legacy theme file alone must not be reported as Omarchy 3"
        );

        let command = scratch.path().join("omarchy");
        std::fs::write(&command, "#!/bin/sh\nprintf '3.4.0\\n'\n").unwrap();
        std::fs::set_permissions(&command, std::fs::Permissions::from_mode(0o755)).unwrap();

        let checks = check_omarchy();
        let check = &checks[0];
        assert_eq!(check.level, Level::Warning);
        assert!(check.message.contains("Omarchy 3"));
        assert_eq!(
            check.remedy.as_deref(),
            Some("Upgrade Omarchy, then run `kvn setup --omarchy`.")
        );

        std::fs::write(&command, "#!/bin/sh\nprintf '4.2.0-1\\n'\n").unwrap();
        let checks = check_omarchy();
        let check = &checks[0];
        assert_eq!(check.level, Level::Warning);
        assert!(check.message.contains(OMAKVN_PLUGIN_ID));

        let plugin = config.path().join("omarchy/plugins").join(OMAKVN_PLUGIN_ID);
        std::fs::create_dir_all(&plugin).unwrap();
        std::fs::write(
            plugin.join("manifest.json"),
            format!(
                r#"{{"id":"{OMAKVN_PLUGIN_ID}","version":"{}"}}"#,
                crate::omarchy::OMAKVN_MIN_VERSION
            ),
        )
        .unwrap();
        assert_eq!(
            check_omarchy(),
            vec![Check::pass(format!(
                "Omarchy detected; {OMAKVN_PLUGIN_ID} {}",
                crate::omarchy::OMAKVN_MIN_VERSION
            ))]
        );
    }

    fn current_polkit_root() -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        crate::integration_files::install_current(root.path());
        std::fs::remove_file(crate::integration_files::under_root(
            root.path(),
            crate::integration_files::KILLSWITCH_HELPER_PATH,
        ))
        .unwrap();
        root
    }

    #[test]
    fn polkit_check_classifies_authorized_denied_and_errors() {
        let _lock = crate::test_helpers::ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _path = EnvGuard::set("PATH", dir.path());
        let root = current_polkit_root();
        let check_polkit = || check_polkit(root.path());

        executable(
            dir.path(),
            "pkaction",
            "echo org.freedesktop.resolve1.flush-caches",
        );
        executable(dir.path(), "pkcheck", "exit 0");
        assert_eq!(check_polkit().level, Level::Pass);
        executable(dir.path(), "pkcheck", "exit 2");
        let check = check_polkit();
        assert_eq!(check.level, Level::Warning);
        assert_eq!(
            check.remedy.as_deref(),
            Some("Run `sudo kvn setup --polkit`, then reboot to activate the `kvn-sbx` group.")
        );
        executable(dir.path(), "pkcheck", "echo unavailable >&2; exit 127");
        assert_eq!(check_polkit().level, Level::Warning);
    }

    #[test]
    fn polkit_checks_dns_over_tls_revert_and_registered_cache_flush() {
        let _lock = crate::test_helpers::ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _path = EnvGuard::set("PATH", dir.path());
        let revert = "org.freedesktop.resolve1.revert";
        executable(
            dir.path(),
            "pkaction",
            &format!("echo {FLUSH_CACHES_ACTION}"),
        );
        for action in [
            "org.freedesktop.resolve1.set-dns-over-tls",
            revert,
            FLUSH_CACHES_ACTION,
        ] {
            executable(
                dir.path(),
                "pkcheck",
                &format!(r#"[ "$2" != "{action}" ] || exit 2"#),
            );
            assert_eq!(polkit_status_for(None), PolkitStatus::Denied { action });
        }
        executable(dir.path(), "pkaction", &format!("echo {revert}"));
        assert_eq!(polkit_status_for(None), PolkitStatus::Ready);
        executable(dir.path(), "pkaction", "echo unavailable >&2; exit 1");
        assert!(matches!(
            polkit_status_for(None),
            PolkitStatus::CheckFailed {
                action: FLUSH_CACHES_ACTION,
                ..
            }
        ));
    }

    #[test]
    fn polkit_group_pending_check_asks_to_relogin() {
        let check = polkit_group_pending_check();
        assert_eq!(check.level, Level::Warning);
        assert!(check.message.contains("current session"));
        assert_eq!(
            check.remedy.as_deref(),
            Some("Reboot to activate the `kvn-sbx` group.")
        );
    }

    #[test]
    fn polkit_setup_state_claims_a_pending_reboot_only_for_a_pending_group() {
        use crate::integration_files::StampState;

        let unverifiable = [
            PolkitStatus::IdentityUnknown,
            PolkitStatus::PkcheckUnavailable,
            PolkitStatus::CheckFailed {
                action: "a",
                error: "boom".into(),
            },
        ];
        for group in [
            Some(GroupStatus::Active),
            Some(GroupStatus::PendingActivation),
            Some(GroupStatus::NotMember),
            None,
        ] {
            for stamp in [
                StampState::Current,
                StampState::Outdated,
                StampState::Missing,
            ] {
                assert_eq!(
                    polkit_setup_state_from(PolkitStatus::Ready, stamp, group),
                    SetupState::Ready,
                    "{stamp:?} {group:?}"
                );
                for status in &unverifiable {
                    assert_eq!(
                        polkit_setup_state_from(status.clone(), stamp, group),
                        SetupState::Missing,
                        "{status:?} {stamp:?} {group:?}"
                    );
                }
            }

            let installed = match group {
                Some(GroupStatus::PendingActivation) => SetupState::PendingReboot,
                _ => SetupState::Missing,
            };
            for status in [
                PolkitStatus::GroupPendingActivation,
                PolkitStatus::Denied { action: "a" },
            ] {
                assert_eq!(
                    polkit_setup_state_from(status.clone(), StampState::Current, group),
                    installed,
                    "{status:?} {group:?}"
                );
                for stamp in [StampState::Outdated, StampState::Missing] {
                    assert_eq!(
                        polkit_setup_state_from(status.clone(), stamp, group),
                        SetupState::Missing,
                        "{status:?} {stamp:?} {group:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn killswitch_setup_state_follows_the_group_once_the_files_are_installed() {
        for group in [
            Some(GroupStatus::Active),
            Some(GroupStatus::PendingActivation),
            Some(GroupStatus::NotMember),
            None,
        ] {
            assert_eq!(
                killswitch_setup_state_from(false, group),
                SetupState::Missing,
                "{group:?}"
            );
        }

        assert_eq!(
            killswitch_setup_state_from(true, Some(GroupStatus::Active)),
            SetupState::Ready
        );
        assert_eq!(
            killswitch_setup_state_from(true, Some(GroupStatus::PendingActivation)),
            SetupState::PendingReboot
        );
        assert_eq!(
            killswitch_setup_state_from(true, Some(GroupStatus::NotMember)),
            SetupState::Missing
        );
        assert_eq!(killswitch_setup_state_from(true, None), SetupState::Missing);
    }

    #[test]
    fn polkit_readiness_reports_setup_problems() {
        let _lock = crate::test_helpers::ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _path = EnvGuard::set("PATH", dir.path());

        let missing = polkit_readiness().unwrap_err().to_string();
        assert!(missing.contains("`pkcheck` is unavailable"));
        executable(dir.path(), "pkcheck", "exit 1");
        let denied = polkit_readiness().unwrap_err().to_string();
        assert!(denied.contains("sudo kvn setup --polkit"));
        executable(dir.path(), "pkcheck", "echo broken >&2; exit 127");
        let failed = polkit_readiness().unwrap_err().to_string();
        assert!(failed.contains("could not be verified: broken"));
    }

    #[test]
    fn polkit_denial_is_detected_only_for_refused_authorization() {
        let _lock = crate::test_helpers::ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _path = EnvGuard::set("PATH", dir.path());

        let root = current_polkit_root();
        let block = || auto_connect_block(root.path());
        assert_eq!(block(), None);
        executable(dir.path(), "pkcheck", "exit 2");
        assert_eq!(block(), Some(AutoConnectBlock::Denied));
        executable(
            dir.path(),
            "id",
            r#"case "$*" in
                -Gn) echo kvn-killswitch ;;
                -un) echo alice ;;
                "-Gn alice") echo kvn-killswitch kvn-sbx ;;
            esac"#,
        );
        assert_eq!(block(), Some(AutoConnectBlock::PendingReboot));
        assert_eq!(
            polkit_status(root.path()),
            PolkitStatus::GroupPendingActivation
        );
        assert_eq!(
            auto_connect_block(dir.path()),
            Some(AutoConnectBlock::Denied)
        );
        executable(dir.path(), "pkcheck", "exit 127");
        assert_eq!(block(), None);
    }

    #[test]
    fn polkit_readiness_maps_every_status() {
        assert!(polkit_readiness_from(PolkitStatus::Ready).is_ok());
        assert!(
            polkit_readiness_from(PolkitStatus::IdentityUnknown)
                .unwrap_err()
                .to_string()
                .contains("could not be verified")
        );
        assert!(
            polkit_readiness_from(PolkitStatus::GroupPendingActivation)
                .unwrap_err()
                .to_string()
                .contains("reboot to activate")
        );
    }

    #[test]
    fn polkit_check_warns_when_pkcheck_is_missing() {
        let _lock = crate::test_helpers::ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _path = EnvGuard::set("PATH", dir.path());
        assert_eq!(check_polkit(dir.path()).level, Level::Warning);
    }

    #[test]
    fn polkit_check_fails_for_outdated_or_unrecorded_rule() {
        use crate::integration_files::StampState;

        for (status, rule) in [
            (PolkitStatus::Ready, StampState::Outdated),
            (PolkitStatus::Denied { action: "a" }, StampState::Outdated),
            (PolkitStatus::Ready, StampState::Missing),
            (PolkitStatus::GroupPendingActivation, StampState::Missing),
        ] {
            let check = polkit_check(status, rule);
            assert_eq!(check.level, Level::Failure);
            assert!(check.message.contains("outdated"));
            assert_eq!(
                check.remedy.as_deref(),
                Some("Run `sudo kvn setup --polkit`.")
            );
        }
        assert_eq!(
            polkit_check(PolkitStatus::Denied { action: "a" }, StampState::Missing).level,
            Level::Warning
        );
        assert_eq!(
            polkit_check(PolkitStatus::Ready, StampState::Current).level,
            Level::Pass
        );
    }

    #[test]
    fn outdated_killswitch_check_lists_files() {
        assert!(outdated_killswitch_check(Vec::new()).is_none());
        let check = outdated_killswitch_check(vec!["killswitch.nft", "sudoers rule"]).unwrap();
        assert_eq!(check.level, Level::Failure);
        assert!(check.message.ends_with("killswitch.nft, sudoers rule"));
        assert_eq!(
            check.remedy.as_deref(),
            Some("Run `sudo kvn setup --killswitch`.")
        );
    }

    #[test]
    fn legacy_unit_without_new_helper_reports_incomplete_migration() {
        let root = tempfile::tempdir().unwrap();
        let unit = root
            .path()
            .join("etc/systemd/system/kvn-tui-killswitch.service");
        fs::create_dir_all(unit.parent().unwrap()).unwrap();
        fs::write(unit, "old unit").unwrap();
        let check = check_killswitch(root.path());
        assert_eq!(check.level, Level::Failure);
        assert!(check.remedy.unwrap().contains("kvn refresh"));
    }

    #[test]
    fn killswitch_check_fails_for_outdated_installation() {
        let root = tempfile::tempdir().unwrap();
        crate::integration_files::install_current(root.path());
        let helper = crate::integration_files::under_root(
            root.path(),
            crate::integration_files::KILLSWITCH_HELPER_PATH,
        );
        std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755)).unwrap();
        let check = check_killswitch(root.path());
        assert_eq!(check.level, Level::Warning);
        assert!(check.message.contains("unsafe ownership"));

        let empty = tempfile::tempdir().unwrap();
        assert_eq!(check_killswitch(empty.path()).level, Level::Optional);
    }

    #[test]
    fn report_without_color_is_plain_text() {
        let checks = [
            Check::pass("ready"),
            Check::warning("warning", "fix"),
            Check::failure("failure", "fix"),
            Check::optional("optional"),
        ];
        let mut output = Vec::new();

        write_report(&mut output, &checks, false).unwrap();

        assert_eq!(
            String::from_utf8(output).unwrap(),
            concat!(
                "✓ ready\n",
                "! warning\n",
                "  Fix: fix\n",
                "✗ failure\n",
                "  Fix: fix\n",
                "○ optional\n",
            )
        );
    }

    #[test]
    fn report_colors_only_status_symbols() {
        let checks = [
            Check::pass("ready"),
            Check::warning("warning", "fix"),
            Check::failure("failure", "fix"),
            Check::optional("optional"),
        ];
        let mut output = Vec::new();

        write_report(&mut output, &checks, true).unwrap();

        assert_eq!(
            String::from_utf8(output).unwrap(),
            concat!(
                "\x1b[38;5;10m✓\x1b[39m ready\n",
                "\x1b[38;5;11m!\x1b[39m warning\n",
                "  Fix: fix\n",
                "\x1b[38;5;9m✗\x1b[39m failure\n",
                "  Fix: fix\n",
                "\x1b[38;5;15m○\x1b[39m optional\n",
            )
        );
    }

    #[test]
    fn process_identity_has_three_numeric_fields() {
        let identity = polkit_process_identity().unwrap();
        let fields: Vec<_> = identity.split(',').collect();
        assert_eq!(fields.len(), 3);
        assert!(fields.iter().all(|field| field.parse::<u64>().is_ok()));
    }

    #[test]
    fn full_doctor_run_succeeds_with_required_dependencies() {
        let _lock = crate::test_helpers::ENV_LOCK.lock().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let config = tempfile::tempdir().unwrap();
        executable(bin.path(), "sing-box", "echo 'sing-box version 1.14.0'");
        executable(
            bin.path(),
            "getcap",
            "echo \"$1 cap_net_admin,cap_net_raw=ep\"",
        );
        executable(bin.path(), "systemctl", "echo disabled; exit 1");
        executable(
            bin.path(),
            "pkaction",
            "echo org.freedesktop.resolve1.flush-caches",
        );
        executable(bin.path(), "pkcheck", "exit 0");
        executable(bin.path(), "wl-paste", "exit 0");
        executable(bin.path(), "wl-copy", "exit 0");

        let _path = EnvGuard::set("PATH", bin.path());
        let _override = EnvGuard::remove("SING_BOX_PATH");
        let _xdg = EnvGuard::set("XDG_CONFIG_HOME", config.path());
        let _wayland = EnvGuard::set("WAYLAND_DISPLAY", "wayland-test");
        let root = current_polkit_root();
        assert!(run_at(root.path()).is_ok());
    }

    #[test]
    fn full_doctor_run_fails_without_singbox() {
        let _lock = crate::test_helpers::ENV_LOCK.lock().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let config = tempfile::tempdir().unwrap();
        executable(bin.path(), "systemctl", "echo disabled; exit 1");
        executable(bin.path(), "pkcheck", "exit 2");

        let _path = EnvGuard::set("PATH", bin.path());
        let _override = EnvGuard::remove("SING_BOX_PATH");
        let _xdg = EnvGuard::set("XDG_CONFIG_HOME", config.path());
        let _wayland = EnvGuard::remove("WAYLAND_DISPLAY");
        let _session = EnvGuard::remove("XDG_SESSION_TYPE");
        assert!(run_at(config.path()).is_err());
    }
}
