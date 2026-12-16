use anyhow::{Context, Result};
use clap::{ArgGroup, Parser, Subcommand};
use std::ffi::{OsStr, OsString};
use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use uuid::Uuid;

use crate::app::model::ConnectionState;
use crate::app::msg::{IpcCommand, StateSnapshot};
use crate::ipc::IpcClient;
use crate::services::waybar;

mod clean_all;
mod config;

use config::ConfigCommand;

const SNAPSHOT_TIMEOUT: Duration = Duration::from_secs(5);

const LEGACY_COMMAND_WARNING: &str = "Warning: `kvn-tui` is a legacy command and will be removed in a future release.\nUse `kvn` instead.\n\n";
const LEGACY_COMMAND_WARNING_YELLOW: &str = "\x1b[33mWarning: `kvn-tui` is a legacy command and will be removed in a future release.\nUse `kvn` instead.\x1b[0m\n\n";

#[derive(Parser)]
#[command(name = "kvn", bin_name = "kvn", version, about)]
pub struct Cli {
    #[command(subcommand)]
    command: Option<Command>,

    #[arg(
        long,
        help = "Print connection status as JSON for status-bar integrations"
    )]
    waybar_status: bool,

    #[arg(long, help = "Run the headless daemon that manages sing-box")]
    pub daemon: bool,
}

pub fn warn_if_legacy_invocation(args: &[OsString]) {
    if !should_warn_for_legacy_invocation(args) {
        return;
    }

    let stderr = std::io::stderr();
    let warning = legacy_command_warning(stderr.is_terminal());
    let _ = stderr.lock().write_all(warning.as_bytes());
}

fn legacy_command_warning(use_color: bool) -> &'static str {
    if use_color {
        LEGACY_COMMAND_WARNING_YELLOW
    } else {
        LEGACY_COMMAND_WARNING
    }
}

fn should_warn_for_legacy_invocation(args: &[OsString]) -> bool {
    let Some(executable) = args.first() else {
        return false;
    };
    let is_legacy = Path::new(executable)
        .file_name()
        .is_some_and(|name| name == OsStr::new("kvn-tui"));
    let is_quiet_invocation = args.len() == 1
        || (args.len() == 2
            && args
                .get(1)
                .is_some_and(|arg| arg == "--daemon" || arg == "--waybar-status"));

    is_legacy && !is_quiet_invocation
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Render a side-effect-free fixture used to capture documentation images.
    #[cfg(any(test, feature = "docs-preview"))]
    #[command(hide = true)]
    DocsPreview {
        /// Bundled theme slug to render.
        #[arg(long)]
        theme: String,
    },

    /// Check whether kvn and its runtime dependencies are ready.
    Doctor,

    /// Show the daemon's current status as a summary line.
    Status {
        /// Print the full state snapshot as JSON instead of a summary.
        #[arg(long)]
        json: bool,
    },

    /// Connect to a profile (by UUID, exact name, or unique name prefix).
    Connect {
        /// Profile UUID or name.
        profile: String,
    },

    /// Disconnect the active VPN tunnel or cancel an in-progress connection.
    Disconnect,

    /// Restart the active or in-progress profile connection.
    Reconnect,

    /// Connect the last successfully connected profile, or disconnect/cancel.
    Toggle,

    #[command(
        about = "Enable one or more runtime integrations",
        group(
            ArgGroup::new("targets")
                .required(true)
                .args(["killswitch"])
        )
    )]
    Enable {
        #[arg(
            long,
            help = "Enable the kill switch and immediately block non-VPN traffic"
        )]
        killswitch: bool,
    },

    #[command(
        about = "Disable one or more runtime integrations",
        group(
            ArgGroup::new("targets")
                .required(true)
                .args(["killswitch", "support_prompt"])
        )
    )]
    Disable {
        #[arg(long, help = "Disable the nftables-based kill switch")]
        killswitch: bool,

        #[arg(long, help = "Never show the support prompt again")]
        support_prompt: bool,
    },

    /// Reset or recover profiles.json, settings.json and routing.json while the daemon is stopped.
    Config {
        #[command(subcommand)]
        command: ConfigCommand,
    },

    /// Set up one or more optional kvn integrations.
    #[command(group(
        ArgGroup::new("targets")
            .required(true)
            .multiple(true)
            .args(["omarchy", "polkit", "killswitch"])
    ))]
    Setup {
        /// Set up Omarchy Shell/Waybar, launcher, and Hyprland integration.
        #[arg(long, conflicts_with_all = ["polkit", "killswitch"])]
        omarchy: bool,

        /// Set up polkit access for passwordless DNS management.
        #[arg(long)]
        polkit: bool,

        /// Set up the nftables-based kill switch.
        #[arg(long)]
        killswitch: bool,
    },

    /// Rewrite installed polkit and kill-switch files with this release's versions.
    #[command(group(
        ArgGroup::new("targets")
            .required(true)
            .multiple(true)
            .args(["polkit", "killswitch"])
    ))]
    Refresh {
        /// Refresh the polkit rule if it is installed.
        #[arg(long)]
        polkit: bool,

        /// Refresh the kill-switch files if they are installed.
        #[arg(long)]
        killswitch: bool,

        /// Skip an integration whose files already match this release.
        #[arg(long)]
        if_outdated: bool,
    },

    /// Remove files left behind by optional integration setup.
    #[command(group(
        ArgGroup::new("targets")
            .required(true)
            .multiple(true)
            .args(["omarchy", "omarchy_backups", "polkit", "killswitch", "all"])
    ))]
    Clean {
        /// Remove the Omarchy integration added by `setup --omarchy`, backups included.
        #[arg(long, conflicts_with_all = ["omarchy_backups", "polkit", "killswitch"])]
        omarchy: bool,

        /// Remove only the backup files created by `setup --omarchy`.
        #[arg(long, conflicts_with_all = ["polkit", "killswitch"])]
        omarchy_backups: bool,

        /// Remove the optional passwordless DNS polkit rule.
        #[arg(long)]
        polkit: bool,

        /// Disable and remove the nftables-based kill switch.
        #[arg(long)]
        killswitch: bool,

        /// Stop the daemon and remove every file kvn created, profiles included.
        #[arg(long, conflicts_with_all = ["omarchy", "omarchy_backups", "polkit", "killswitch"])]
        all: bool,

        /// Skip the confirmation prompt of `--all`.
        #[arg(long, conflicts_with_all = ["omarchy", "omarchy_backups", "polkit", "killswitch"])]
        yes: bool,
    },
}

fn confirm<R: BufRead, W: Write>(input: &mut R, output: &mut W, question: &str) -> Result<bool> {
    write!(output, "{question} [y/N] ")?;
    output.flush()?;
    let mut answer = String::new();
    input.read_line(&mut answer)?;
    Ok(matches!(
        answer.trim().to_ascii_lowercase().as_str(),
        "y" | "yes"
    ))
}

fn run_embedded_script(name: &str, script: &str, args: &[&str]) -> Result<()> {
    run_embedded_script_command(name, embedded_script_command(name, script, args))
}

fn embedded_script_command(name: &str, script: &str, args: &[&str]) -> std::process::Command {
    let mut command = std::process::Command::new("bash");
    command.arg("-c").arg(script).arg(name).args(args);
    command
}

fn run_embedded_script_command(name: &str, mut command: std::process::Command) -> Result<()> {
    let status = command
        .status()
        .with_context(|| format!("failed to run {name}"))?;
    if !status.success() {
        anyhow::bail!("{name} exited with status {status}");
    }
    Ok(())
}

fn install_omarchy() -> Result<()> {
    let directory =
        tempfile::tempdir().context("creating temporary directory for Omarchy launcher")?;
    let desktop_entry = directory.path().join("kvn.desktop");
    std::fs::write(&desktop_entry, crate::omarchy::LAUNCHER_DESKTOP_ENTRY)
        .context("extracting Omarchy launcher kvn.desktop")?;
    let mut command = embedded_script_command(
        "setup-omarchy.sh",
        include_str!("../contrib/setup-omarchy.sh"),
        &[],
    );
    command.env("KVN_DESKTOP_ENTRY_SOURCE", desktop_entry);
    run_embedded_script_command("setup-omarchy.sh", command)
}

fn clean_omarchy() -> Result<()> {
    run_embedded_script(
        "clean-omarchy.sh",
        include_str!("../contrib/clean-omarchy.sh"),
        &[],
    )
}

fn remove_omarchy() -> Result<()> {
    run_embedded_script(
        "remove-omarchy.sh",
        include_str!("../contrib/remove-omarchy.sh"),
        &[],
    )
}

fn install_polkit() -> Result<()> {
    run_embedded_script_command("setup-polkit.sh", polkit_setup_command())
}

fn install_killswitch() -> Result<()> {
    run_embedded_script_command("setup-killswitch.sh", killswitch_setup_command())
}

fn polkit_setup_command() -> std::process::Command {
    embedded_script_command(
        "setup-polkit.sh",
        include_str!("../contrib/setup-polkit.sh"),
        &[crate::integration_files::POLKIT_RULE],
    )
}

fn killswitch_setup_command() -> std::process::Command {
    embedded_script_command(
        "setup-killswitch.sh",
        include_str!("../contrib/setup-killswitch.sh"),
        &[
            crate::integration_files::KILLSWITCH_HELPER,
            crate::integration_files::KILLSWITCH_RULESET,
            crate::integration_files::KILLSWITCH_UNIT,
            crate::integration_files::killswitch_sudoers(Path::new("/")),
        ],
    )
}

fn lock_system_integrations() -> Result<std::fs::File> {
    let directory = Path::new("/var/lib/kvn");
    std::fs::create_dir_all(directory)?;
    let lock = std::fs::File::open(directory)?;
    lock.lock().context("Failed to lock system integrations")?;
    Ok(lock)
}

fn migrate_integrations(root: &Path, polkit: bool, killswitch: bool, setup: bool) -> Result<()> {
    use crate::integration_files as files;

    let Some(migration) = files::pending_migration(root, polkit, killswitch, setup) else {
        return Ok(());
    };

    run_embedded_script(
        "migrate-integrations.sh",
        include_str!("../contrib/migrate-integrations.sh"),
        &[
            if migration.polkit { "1" } else { "0" },
            if migration.killswitch { "1" } else { "0" },
            include_str!("../contrib/setup-polkit.sh"),
            include_str!("../contrib/setup-killswitch.sh"),
            files::POLKIT_RULE,
            files::KILLSWITCH_HELPER,
            files::KILLSWITCH_RULESET,
            files::KILLSWITCH_UNIT,
            files::killswitch_sudoers(root),
            if setup { "setup" } else { "refresh" },
        ],
    )
}

fn refresh_integrations(polkit: bool, killswitch: bool, if_outdated: bool) -> Result<()> {
    #[allow(unsafe_code)]
    let effective_uid = unsafe { libc::geteuid() };
    anyhow::ensure!(
        effective_uid == 0,
        "refreshing system integrations requires root privileges; run `sudo kvn refresh`"
    );
    let root = Path::new("/");
    let _lock = lock_system_integrations()?;
    migrate_integrations(root, polkit, killswitch, false)?;
    let mut failures = Vec::new();
    if killswitch
        && let Err(e) = refresh_integration(
            "Kill switch",
            "setup-killswitch.sh",
            killswitch_setup_command(),
            crate::integration_files::killswitch_installed(root),
            if_outdated && !crate::integration_files::killswitch_outdated(root),
            if_outdated,
        )
    {
        failures.push(e);
    }
    // TODO: remove this skip, `polkit_rule_grants_legacy_group` and its docs once
    // upgrades from kvn before 0.28 (2026-09-04) are no longer supported. Until
    // then, rewriting that rule, which grants the `network` group, would take
    // passwordless DNS away from users who never reran `setup --polkit`.
    if polkit && crate::integration_files::polkit_rule_grants_legacy_group(root) {
        if !if_outdated {
            println!(
                "The polkit rule predates kvn 0.28; run `sudo kvn setup --polkit` to replace it."
            );
        }
    } else if polkit
        && let Err(e) = refresh_integration(
            "Polkit rule",
            "setup-polkit.sh",
            polkit_setup_command(),
            crate::integration_files::polkit_rule_installed(root),
            if_outdated && !crate::integration_files::polkit_rule_outdated(root),
            if_outdated,
        )
    {
        failures.push(e);
    }
    combine_failures(failures)
}

fn combine_failures(failures: Vec<anyhow::Error>) -> Result<()> {
    if failures.is_empty() {
        return Ok(());
    }
    let messages: Vec<String> = failures.iter().map(|e| format!("{e:#}")).collect();
    anyhow::bail!(messages.join("; "))
}

fn refresh_integration(
    label: &str,
    script: &str,
    mut command: std::process::Command,
    installed: bool,
    up_to_date: bool,
    quiet_when_missing: bool,
) -> Result<()> {
    if !installed {
        if !quiet_when_missing {
            println!("{label} is not installed; nothing to refresh.");
        }
        return Ok(());
    }
    if up_to_date {
        return Ok(());
    }
    command.env("KVN_SETUP_REFRESH", "1");
    run_embedded_script_command(script, command).with_context(|| format!("{label} refresh failed"))
}

fn clean_polkit() -> Result<()> {
    run_embedded_script(
        "clean-polkit.sh",
        include_str!("../contrib/clean-polkit.sh"),
        &[],
    )
}

fn clean_killswitch() -> Result<()> {
    run_embedded_script(
        "clean-killswitch.sh",
        include_str!("../contrib/clean-killswitch.sh"),
        &[],
    )
}

fn sudo_user_runtime_root(sudo_uid: Option<&str>) -> Option<PathBuf> {
    let uid = sudo_uid?.parse::<u32>().ok()?;
    Some(PathBuf::from(format!("/run/user/{uid}")))
}

fn turn_off_daemon_setting(
    command: IpcCommand,
    settled: impl Fn(&StateSnapshot) -> Option<Result<()>>,
) -> Option<Result<()>> {
    let runtime = sudo_user_runtime_root(std::env::var("SUDO_UID").ok().as_deref())?;
    let mut client = IpcClient::connect_in(&runtime).ok()?;
    Some((|| {
        if matches!(settled(&fetch_snapshot(&mut client)?), Some(Ok(()))) {
            return Ok(());
        }
        client.send(&command)?;
        let deadline = Instant::now() + SNAPSHOT_TIMEOUT;
        loop {
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .context("timed out waiting for the kvn daemon")?;
            if let Some(result) = settled(&client.read_snapshot(remaining)?) {
                return result;
            }
        }
    })())
}

fn report_daemon_setting_off(setting: &str, result: Option<Result<()>>) {
    match result {
        Some(Ok(())) => println!("{setting} turned off in kvn settings."),
        Some(Err(error)) => {
            eprintln!("Warning: could not turn off {setting} in kvn settings: {error:#}")
        }
        None => println!(
            "kvn daemon is not running; {} will be turned off on its next start.",
            setting.to_lowercase()
        ),
    }
}

fn validate_integration_privileges(
    omarchy_flag: Option<&str>,
    system: bool,
    effective_uid: u32,
    sudo_user: Option<&str>,
    action: &str,
) -> Result<()> {
    if let Some(flag) = omarchy_flag
        && effective_uid == 0
    {
        anyhow::bail!(
            "Omarchy integration changes user files; run `kvn {action} {flag}` without sudo"
        );
    }

    if system {
        if effective_uid != 0 {
            anyhow::bail!(
                "system integration requires root privileges; run `sudo kvn {action} --polkit` and/or `sudo kvn {action} --killswitch`"
            );
        }
        if !matches!(sudo_user, Some(user) if !user.is_empty() && user != "root") {
            anyhow::bail!(
                "could not identify a non-root invoking user; run this command via sudo from a non-root account"
            );
        }
    }

    Ok(())
}

fn validate_current_integration_privileges(
    omarchy_flag: Option<&str>,
    polkit: bool,
    killswitch: bool,
    action: &str,
) -> Result<()> {
    #[allow(unsafe_code)]
    let effective_uid = unsafe { libc::geteuid() };
    let sudo_user = std::env::var("SUDO_USER").ok();
    validate_integration_privileges(
        omarchy_flag,
        polkit || killswitch,
        effective_uid,
        sudo_user.as_deref(),
        action,
    )
}

fn attach_client() -> Result<IpcClient> {
    IpcClient::connect().context(
        "Cannot reach the kvn daemon. Start it with `kvn` or \
         `systemctl --user start kvn.service`.",
    )
}

fn attach_or_start_client() -> Result<IpcClient> {
    if !crate::ipc::is_daemon_running() {
        crate::start_daemon()?;
        if !crate::ipc::wait_for_daemon(Duration::from_millis(2000)) {
            anyhow::bail!("daemon failed to start within 2s");
        }
    }
    attach_client()
}

fn fetch_snapshot(client: &mut IpcClient) -> Result<StateSnapshot> {
    client.send(&IpcCommand::Attach)?;
    let value = client.read_snapshot_value(SNAPSHOT_TIMEOUT)?;
    ensure_snapshot_compatible(&value)?;
    serde_json::from_value(value).context("Malformed state snapshot from the daemon")
}

fn ensure_snapshot_compatible(value: &serde_json::Value) -> Result<()> {
    let daemon_version = value
        .get("daemon_version")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("unknown");
    let ipc_version = value
        .get("ipc_version")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or_default();
    anyhow::ensure!(
        daemon_version == env!("CARGO_PKG_VERSION")
            && ipc_version == u64::from(crate::ipc::IPC_VERSION)
            && value.get("config_issue").is_some(),
        "running daemon {} (IPC {}) is incompatible with kvn {} (IPC {}); restart kvn.service or open the TUI",
        daemon_version,
        ipc_version,
        env!("CARGO_PKG_VERSION"),
        crate::ipc::IPC_VERSION
    );
    Ok(())
}

fn send_command(client: &mut IpcClient, cmd: IpcCommand) -> Result<StateSnapshot> {
    let request_id = client.send_request(&cmd)?;
    client.read_response(request_id, SNAPSHOT_TIMEOUT)
}

fn print_command_result(snapshot: &StateSnapshot) -> Result<()> {
    if snapshot.status_is_error {
        anyhow::bail!(snapshot.status.clone());
    }
    println!("{}", format_status_line(snapshot));
    Ok(())
}

fn run_status(json: bool) -> Result<()> {
    let mut client = attach_client()?;
    let snap = fetch_snapshot(&mut client)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&snap)?);
    } else {
        println!("{}", format_status_line(&snap));
    }
    Ok(())
}

fn run_connect(query: &str) -> Result<()> {
    let mut client = attach_or_start_client()?;
    fetch_snapshot(&mut client)?;
    let snap = send_command(&mut client, IpcCommand::CheckConfig)?;
    ensure_config_allows_connection(&snap)?;
    let id = resolve_profile(&snap, query)?;
    let snap = send_command(&mut client, IpcCommand::ConnectProfile { profile_id: id })?;
    print_command_result(&snap)
}

fn run_disconnect() -> Result<()> {
    if !crate::ipc::is_daemon_running() {
        println!("Disconnected");
        return Ok(());
    }
    let mut client = attach_client()?;
    fetch_snapshot(&mut client)?;
    let snap = send_command(&mut client, IpcCommand::Disconnect)?;
    print_command_result(&snap)
}

fn run_reconnect() -> Result<()> {
    anyhow::ensure!(
        crate::ipc::is_daemon_running(),
        "cannot reconnect while VPN is disconnected"
    );
    let mut client = attach_client()?;
    fetch_snapshot(&mut client)?;
    let snap = send_command(&mut client, IpcCommand::CheckConfig)?;
    ensure_config_allows_connection(&snap)?;
    ensure_can_reconnect(snap.connection)?;
    let snap = send_command(&mut client, IpcCommand::Reconnect)?;
    print_command_result(&snap)
}

fn ensure_config_allows_connection(snapshot: &StateSnapshot) -> Result<()> {
    if let Some(issue) = &snapshot.config_issue {
        anyhow::bail!("{}\n{}", issue.blocked_message(), issue.details.message);
    }
    Ok(())
}

fn ensure_can_reconnect(connection: ConnectionState) -> Result<()> {
    anyhow::ensure!(
        connection != ConnectionState::Idle,
        "cannot reconnect while VPN is disconnected"
    );
    Ok(())
}

fn run_toggle() -> Result<()> {
    let mut client = attach_or_start_client()?;
    let snapshot = fetch_snapshot(&mut client)?;
    if snapshot.connection == ConnectionState::Idle {
        let snapshot = send_command(&mut client, IpcCommand::CheckConfig)?;
        ensure_config_allows_connection(&snapshot)?;
    }
    let snap = send_command(&mut client, IpcCommand::Toggle)?;
    print_command_result(&snap)
}

fn run_kill_switch(enabled: bool) -> Result<()> {
    let active_before = crate::services::killswitch::is_active().ok();
    let already = complete_kill_switch_apply(
        enabled,
        active_before,
        try_apply_kill_switch_via_daemon(enabled, active_before),
        crate::services::killswitch::apply,
    )?;
    println!("{}", kill_switch_status(enabled, already));
    Ok(())
}

fn run_dismiss_support_prompt() -> Result<()> {
    if crate::ipc::is_daemon_running() {
        let mut client = attach_client()?;
        let before = fetch_snapshot(&mut client)?;
        let status_revision_before = before.status_revision;
        let snap = send_command(&mut client, IpcCommand::DismissSupportPrompt)?;
        ensure_support_prompt_dismissed(&snap, status_revision_before)?;
    } else {
        let path = crate::paths::support_prompt_path()
            .context("Failed to determine support prompt state path")?;
        crate::support_prompt::dismiss_at(&path)?;
    }
    println!("Support prompt disabled.");
    Ok(())
}

fn ensure_support_prompt_dismissed(
    snapshot: &StateSnapshot,
    status_revision_before: u64,
) -> Result<()> {
    let failed_now = snapshot.status_is_error && snapshot.status_revision != status_revision_before;
    anyhow::ensure!(!failed_now, snapshot.status.clone());
    Ok(())
}

fn complete_kill_switch_apply(
    enabled: bool,
    active_before: Option<bool>,
    daemon_result: Option<Result<()>>,
    apply_directly: impl FnOnce(bool) -> Result<()>,
) -> Result<bool> {
    match daemon_result {
        Some(result) => result?,
        None => apply_directly(enabled)?,
    }
    Ok(active_before == Some(enabled))
}

fn try_apply_kill_switch_via_daemon(
    enabled: bool,
    active_before: Option<bool>,
) -> Option<Result<()>> {
    let mut client = IpcClient::connect().ok()?;
    let initial = fetch_snapshot(&mut client).ok()?;
    if initial.settings.kill_switch == enabled {
        return (active_before == Some(enabled)).then_some(Ok(()));
    }

    client.send(&IpcCommand::SetKillSwitch { enabled }).ok()?;
    let deadline = Instant::now() + SNAPSHOT_TIMEOUT;
    loop {
        let remaining = deadline.checked_duration_since(Instant::now())?;
        let snapshot = client.read_snapshot(remaining).ok()?;
        if let Some(result) = kill_switch_snapshot_result(&snapshot, enabled) {
            return Some(result);
        }
    }
}

fn kill_switch_status(enabled: bool, already: bool) -> String {
    let state = if enabled { "enabled" } else { "disabled" };
    if already {
        format!("Kill switch already {state}")
    } else {
        format!("Kill switch {state}")
    }
}

fn kill_switch_snapshot_result(snapshot: &StateSnapshot, enabled: bool) -> Option<Result<()>> {
    kill_switch_result(
        snapshot.settings.kill_switch,
        snapshot.status_is_error,
        &snapshot.status,
        enabled,
    )
}

fn kill_switch_result(
    current: bool,
    status_is_error: bool,
    status: &str,
    enabled: bool,
) -> Option<Result<()>> {
    if current == enabled {
        Some(Ok(()))
    } else if status_is_error && status.starts_with("Kill switch failed:") {
        Some(Err(anyhow::anyhow!(status.to_string())))
    } else {
        None
    }
}

fn resolve_profile(snap: &StateSnapshot, query: &str) -> Result<Uuid> {
    if let Ok(id) = Uuid::parse_str(query) {
        anyhow::ensure!(
            snap.profiles.iter().any(|profile| profile.id == id),
            "profile UUID {id} does not exist"
        );
        return Ok(id);
    }
    let lower = query.to_lowercase();
    let exact: Vec<_> = snap
        .profiles
        .iter()
        .filter(|p| p.name.to_lowercase() == lower)
        .collect();
    if exact.len() == 1 {
        return Ok(exact[0].id);
    }
    if exact.len() > 1 {
        anyhow::bail!("multiple profiles are named '{query}'; use a profile UUID");
    }
    let prefix: Vec<_> = snap
        .profiles
        .iter()
        .filter(|p| p.name.to_lowercase().starts_with(&lower))
        .collect();
    match prefix.len() {
        1 => Ok(prefix[0].id),
        0 => anyhow::bail!(
            "no profile matches '{query}' ({} profiles configured)",
            snap.profiles.len()
        ),
        count => anyhow::bail!(
            "profile prefix '{query}' is ambiguous ({count} matches); use a UUID or a longer name"
        ),
    }
}

fn active_profile_name(snap: &StateSnapshot) -> Option<&str> {
    let id = snap.active_profile_id.as_deref()?;
    snap.profiles
        .iter()
        .find(|p| p.id.to_string() == id)
        .map(|p| p.name.as_str())
}

fn format_status_line(snap: &StateSnapshot) -> String {
    match snap.connection {
        ConnectionState::Connected => {
            let name = active_profile_name(snap).unwrap_or("unknown profile");
            let mut line = format!("Connected to {name}");
            if snap.traffic.up_rate_bps > 0 || snap.traffic.down_rate_bps > 0 {
                line.push_str(&format!(
                    " (↑ {}/s · ↓ {}/s)",
                    format_rate(snap.traffic.up_rate_bps),
                    format_rate(snap.traffic.down_rate_bps)
                ));
            }
            if snap.settings.kill_switch {
                line.push_str(" [kill switch]");
            }
            line
        }
        ConnectionState::Connecting | ConnectionState::ConnectPending => {
            if snap.status.is_empty() {
                "Connecting".to_string()
            } else {
                snap.status.clone()
            }
        }
        ConnectionState::Idle => {
            if snap.status_is_error {
                format!("Disconnected — {}", snap.status)
            } else {
                "Disconnected".to_string()
            }
        }
    }
}

fn format_rate(bytes_per_sec: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut value = bytes_per_sec as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{} {}", bytes_per_sec, UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

pub fn try_run_from_parsed(cli: &Cli) -> Option<Result<()>> {
    match &cli.command {
        #[cfg(any(test, feature = "docs-preview"))]
        Some(Command::DocsPreview { theme }) => {
            return Some(crate::tui_client::run_docs_preview(theme));
        }
        Some(Command::Doctor) => return Some(crate::doctor::run()),
        Some(Command::Status { json }) => return Some(run_status(*json)),
        Some(Command::Connect { profile }) => return Some(run_connect(profile)),
        Some(Command::Disconnect) => return Some(run_disconnect()),
        Some(Command::Reconnect) => return Some(run_reconnect()),
        Some(Command::Toggle) => return Some(run_toggle()),
        Some(Command::Enable { killswitch }) => {
            if *killswitch {
                return Some(run_kill_switch(true));
            }
        }
        Some(Command::Disable {
            killswitch,
            support_prompt,
        }) => {
            if *killswitch {
                return Some(run_kill_switch(false));
            }
            if *support_prompt {
                return Some(run_dismiss_support_prompt());
            }
        }
        Some(Command::Config { command }) => {
            return Some(config::run(command));
        }
        Some(Command::Refresh {
            polkit,
            killswitch,
            if_outdated,
        }) => {
            return Some(refresh_integrations(*polkit, *killswitch, *if_outdated));
        }
        Some(Command::Setup {
            omarchy,
            polkit,
            killswitch,
            ..
        }) => {
            let result = (|| {
                validate_current_integration_privileges(
                    omarchy.then_some("--omarchy"),
                    *polkit,
                    *killswitch,
                    "setup",
                )?;
                if *omarchy {
                    return install_omarchy();
                }
                let _lock = lock_system_integrations()?;
                migrate_integrations(Path::new("/"), *polkit, *killswitch, true)?;
                if *polkit {
                    install_polkit()?;
                }
                if *killswitch {
                    install_killswitch()?;
                }
                Ok(())
            })();
            return Some(result);
        }
        Some(Command::Clean { all: true, yes, .. }) => return Some(clean_all::run(*yes)),
        Some(Command::Clean {
            omarchy,
            omarchy_backups,
            polkit,
            killswitch,
            ..
        }) => {
            let result = (|| {
                let omarchy_flag = if *omarchy {
                    Some("--omarchy")
                } else {
                    omarchy_backups.then_some("--omarchy-backups")
                };
                validate_current_integration_privileges(
                    omarchy_flag,
                    *polkit,
                    *killswitch,
                    "clean",
                )?;
                if *omarchy {
                    remove_omarchy()?;
                }
                if *omarchy || *omarchy_backups {
                    clean_omarchy()?;
                }
                let _lock = (*polkit || *killswitch)
                    .then(lock_system_integrations)
                    .transpose()?;
                if *killswitch {
                    clean_killswitch()?;
                    report_daemon_setting_off(
                        "Kill switch",
                        turn_off_daemon_setting(
                            IpcCommand::SetKillSwitch { enabled: false },
                            |snapshot| kill_switch_snapshot_result(snapshot, false),
                        ),
                    );
                }
                if *polkit {
                    clean_polkit()?;
                    report_daemon_setting_off(
                        "Auto-connect",
                        turn_off_daemon_setting(
                            IpcCommand::SetAutoConnect { enabled: false },
                            |snapshot| (!snapshot.settings.auto_connect).then_some(Ok(())),
                        ),
                    );
                }
                Ok(())
            })();
            return Some(result);
        }
        None => {}
    }
    if cli.waybar_status {
        waybar::print_status();
        return Some(Ok(()));
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::Write;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::path::{Path, PathBuf};
    use std::process::{Command as ProcessCommand, Stdio};
    use tempfile::TempDir;

    fn write_executable(path: &Path, contents: &str) {
        fs::write(path, contents).unwrap();
        let mut permissions = fs::metadata(path).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(path, permissions).unwrap();
    }

    fn installer_fixture(version: u8) -> (TempDir, PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        let bin = root.path().join("bin");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&bin).unwrap();
        let omarchy_stub = r#"#!/bin/bash
case "${1:-}:${2:-}" in
version:)
  echo '@VERSION@.0.0-1'
  ;;
plugin:add)
  [[ ${3:-} == --help ]] && exit 0
  target="$HOME/.config/omarchy/plugins/yarikov.omakvn"
  mkdir -p "$target"
  git -C "$target" init -q
  git -C "$target" remote add origin "${3:-}"
  printf '%s\n' '{"schemaVersion":1,"id":"yarikov.omakvn","name":"kvn VPN","version":"1.0.0","kinds":["bar-widget"],"entryPoints":{"barWidget":"Widget.qml"}}' >"$target/manifest.json"
  printf '%s\n' 'import QtQuick' >"$target/Widget.qml"
  printf '%s\n' 'import QtQuick' >"$target/KvnService.qml"
  ;;
plugin:remove)
  [[ -f "$HOME/plugin-remove-fails" ]] && exit 1
  rm -rf "$HOME/.config/omarchy/plugins/${3:-}"
  ;;
plugin:update|plugin:validate|plugin:list|bar:put)
  exit 0
  ;;
esac
"#
        .replace("@VERSION@", &version.to_string());
        write_executable(&bin.join("omarchy"), &omarchy_stub);
        write_executable(
            &bin.join("hyprctl"),
            "#!/bin/bash\ncase ${1:-} in configerrors) exit 0;; reload) exit 0;; esac\n",
        );
        write_executable(&bin.join("pgrep"), "#!/bin/bash\nexit 0\n");
        write_executable(&bin.join("sleep"), "#!/bin/bash\nexit 0\n");
        write_executable(
            &bin.join("omarchy-icons-current"),
            "#!/bin/bash\necho papercraft\n",
        );
        write_executable(
            &bin.join("omarchy-theme-set-icons"),
            "#!/bin/bash\ntouch \"$HOME/icons-refreshed\"\n",
        );
        write_executable(&bin.join("omarchy-shell"), "#!/bin/bash\nexit 0\n");
        (root, home)
    }

    fn run_installer(root: &TempDir, home: &Path, input: &str) -> std::process::Output {
        let _lock = crate::test_helpers::ENV_LOCK.lock().unwrap();
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("contrib/setup-omarchy.sh");
        let path = format!(
            "{}:{}",
            root.path().join("bin").display(),
            std::env::var("PATH").unwrap()
        );
        let mut command = ProcessCommand::new("bash");
        command
            .arg(&script)
            .env("HOME", home)
            .env("PATH", path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    }

    fn run_omarchy_cleanup(root: &TempDir, home: &Path) -> std::process::Output {
        let _lock = crate::test_helpers::ENV_LOCK.lock().unwrap();
        let script = root.path().join("clean-omarchy.sh");
        fs::write(&script, include_str!("../contrib/clean-omarchy.sh")).unwrap();
        let path = format!(
            "{}:{}",
            root.path().join("bin").display(),
            std::env::var("PATH").unwrap()
        );
        ProcessCommand::new("bash")
            .arg(&script)
            .env("HOME", home)
            .env("PATH", path)
            .output()
            .unwrap()
    }

    fn run_omarchy_removal(root: &TempDir, home: &Path) -> std::process::Output {
        let _lock = crate::test_helpers::ENV_LOCK.lock().unwrap();
        let script = root.path().join("remove-omarchy.sh");
        fs::write(&script, include_str!("../contrib/remove-omarchy.sh")).unwrap();
        let path = format!(
            "{}:{}",
            root.path().join("bin").display(),
            std::env::var("PATH").unwrap()
        );
        ProcessCommand::new("bash")
            .arg(&script)
            .env("HOME", home)
            .env("PATH", path)
            .output()
            .unwrap()
    }

    #[test]
    fn confirmation_accepts_only_explicit_yes() {
        for answer in ["y\n", "Y\n", "yes\n", " YES \n"] {
            let mut output = Vec::new();
            assert!(confirm(&mut answer.as_bytes(), &mut output, "Go?").unwrap());
            assert_eq!(String::from_utf8(output).unwrap(), "Go? [y/N] ");
        }
        for answer in ["\n", "n\n", "no\n", "anything\n", ""] {
            assert!(!confirm(&mut answer.as_bytes(), &mut Vec::new(), "Go?").unwrap());
        }
    }

    fn backup_files(path: &Path) -> Vec<PathBuf> {
        let file_name = path.file_name().unwrap().to_string_lossy();
        let prefix = format!("{file_name}.bak.before-kvn");
        let mut backups = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .filter_map(Result::ok)
            .filter_map(|entry| {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                name.strip_prefix(&prefix)
                    .is_some_and(|suffix| {
                        matches!(suffix, "" | "-tui")
                            || suffix.starts_with('.')
                            || suffix.starts_with("-tui.")
                    })
                    .then_some(entry.path())
            })
            .collect::<Vec<_>>();
        backups.sort();
        backups
    }

    fn assert_success(output: &std::process::Output) {
        assert!(
            output.status.success(),
            "stdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn write_omarchy_v4_config(home: &Path) {
        let omarchy = home.join(".config/omarchy");
        let hypr = home.join(".config/hypr");
        fs::create_dir_all(&omarchy).unwrap();
        fs::create_dir_all(&hypr).unwrap();
        fs::write(
            omarchy.join("shell.json"),
            r#"{"version":1,"bar":{"layout":{"left":[],"center":[],"right":[{"id":"omarchy.tray"},{"id":"omarchy.bluetooth"},{"id":"omarchy.network"}]}}}"#,
        )
        .unwrap();
        fs::write(hypr.join("bindings.lua"), "-- personal bindings\n").unwrap();
        fs::write(hypr.join("hyprland.lua"), "-- personal rules\n").unwrap();
    }

    #[test]
    fn version_via_clap() {
        let cli = Cli::try_parse_from(["kvn-tui", "--version"]);
        assert!(cli.is_err());
    }

    #[test]
    fn canonical_clap_name_is_kvn() {
        use clap::CommandFactory;

        let mut command = Cli::command();
        assert_eq!(command.get_name(), "kvn");
        let help = command.render_long_help().to_string();
        assert!(help.contains("Usage: kvn"));
    }

    #[test]
    fn clap_help_uses_package_description() {
        use clap::CommandFactory;

        let help = Cli::command().render_long_help().to_string();
        assert!(help.contains("kvn — keyboard-first TUI for managing VPN connections"));
    }

    #[test]
    fn legacy_warning_invocation_matrix() {
        fn warns(args: &[&str]) -> bool {
            let args = args.iter().map(OsString::from).collect::<Vec<_>>();
            should_warn_for_legacy_invocation(&args)
        }

        for args in [
            &["kvn"][..],
            &["kvn", "doctor"],
            &["kvn", "--daemon"],
            &["kvn", "--help"],
            &["kvn", "--version"],
            &["kvn-tui"],
            &["kvn-tui", "--daemon"],
            &["kvn-tui", "--waybar-status"],
        ] {
            assert!(!warns(args), "unexpected warning for {args:?}");
        }

        for args in [
            &["kvn-tui", "doctor"][..],
            &["kvn-tui", "setup"],
            &["kvn-tui", "status"],
            &["kvn-tui", "--help"],
            &["kvn-tui", "--version"],
        ] {
            assert!(warns(args), "missing warning for {args:?}");
        }
    }

    #[test]
    fn legacy_warning_uses_executable_basename() {
        let legacy = vec![
            OsString::from("/usr/local/bin/kvn-tui"),
            OsString::from("doctor"),
        ];
        let canonical = vec![
            OsString::from("/usr/local/bin/kvn"),
            OsString::from("doctor"),
        ];

        assert!(should_warn_for_legacy_invocation(&legacy));
        assert!(!should_warn_for_legacy_invocation(&canonical));
    }

    #[test]
    fn legacy_warning_is_yellow_only_for_terminals_and_has_a_blank_line() {
        assert_eq!(
            legacy_command_warning(false),
            "Warning: `kvn-tui` is a legacy command and will be removed in a future release.\nUse `kvn` instead.\n\n"
        );
        assert_eq!(
            legacy_command_warning(true),
            "\x1b[33mWarning: `kvn-tui` is a legacy command and will be removed in a future release.\nUse `kvn` instead.\x1b[0m\n\n"
        );
    }

    #[test]
    fn waybar_status_flag_detected() {
        let cli = Cli::parse_from(["kvn-tui", "--waybar-status"]);
        assert!(cli.waybar_status);
    }

    #[test]
    fn setup_omarchy_option_detected() {
        let cli = Cli::parse_from(["kvn-tui", "setup", "--omarchy"]);
        assert!(matches!(
            cli.command,
            Some(Command::Setup {
                omarchy: true,
                polkit: false,
                killswitch: false,
                ..
            })
        ));
    }

    #[test]
    fn enable_killswitch_option_detected() {
        let cli = Cli::parse_from(["kvn", "enable", "--killswitch"]);
        assert!(matches!(
            cli.command,
            Some(Command::Enable { killswitch: true })
        ));
    }

    #[test]
    fn disable_killswitch_option_detected() {
        let cli = Cli::parse_from(["kvn", "disable", "--killswitch"]);
        assert!(matches!(
            cli.command,
            Some(Command::Disable {
                killswitch: true,
                ..
            })
        ));
    }

    #[test]
    fn disable_support_prompt_option_detected_and_exclusive() {
        let cli = Cli::parse_from(["kvn", "disable", "--support-prompt"]);
        assert!(matches!(
            cli.command,
            Some(Command::Disable {
                killswitch: false,
                support_prompt: true,
            })
        ));
        assert!(
            Cli::try_parse_from(["kvn", "disable", "--support-prompt", "--killswitch"]).is_err()
        );
    }

    #[test]
    fn support_prompt_dismissal_fails_only_on_a_new_error_status() {
        let mut snapshot = snapshot_with_profiles();
        snapshot.status_is_error = true;
        snapshot.status_revision = 4;
        snapshot.status = "Support prompt save failed: denied".into();

        assert!(ensure_support_prompt_dismissed(&snapshot, 4).is_ok());
        let error = ensure_support_prompt_dismissed(&snapshot, 3).unwrap_err();
        assert_eq!(error.to_string(), "Support prompt save failed: denied");
    }

    #[test]
    fn clean_targets_the_invoking_users_daemon_socket() {
        assert_eq!(
            sudo_user_runtime_root(Some("1000")),
            Some(PathBuf::from("/run/user/1000"))
        );
        assert_eq!(sudo_user_runtime_root(Some("root")), None);
        assert_eq!(sudo_user_runtime_root(None), None);
    }

    #[test]
    fn kill_switch_commands_require_a_target() {
        assert!(Cli::try_parse_from(["kvn", "enable"]).is_err());
        assert!(Cli::try_parse_from(["kvn", "disable"]).is_err());
    }

    #[test]
    fn kill_switch_result_waits_for_completion() {
        assert!(
            kill_switch_result(false, false, "Kill switch disabling…", false)
                .unwrap()
                .is_ok()
        );
        assert!(kill_switch_result(true, false, "Kill switch disabling…", false).is_none());
    }

    #[test]
    fn kill_switch_result_surfaces_daemon_helper_errors() {
        let error = kill_switch_result(true, true, "Kill switch failed: helper failed", false)
            .unwrap()
            .unwrap_err();
        assert_eq!(error.to_string(), "Kill switch failed: helper failed");
        assert!(kill_switch_result(true, true, "another error", false).is_none());
    }

    #[test]
    fn kill_switch_status_distinguishes_changes_from_existing_state() {
        assert_eq!(kill_switch_status(true, false), "Kill switch enabled");
        assert_eq!(kill_switch_status(false, false), "Kill switch disabled");
        assert_eq!(
            kill_switch_status(true, true),
            "Kill switch already enabled"
        );
        assert_eq!(
            kill_switch_status(false, true),
            "Kill switch already disabled"
        );
    }

    #[test]
    fn kill_switch_fallback_reapplies_an_already_matching_state() {
        let direct_calls = std::cell::Cell::new(0);
        let already = complete_kill_switch_apply(false, Some(false), None, |enabled| {
            assert!(!enabled);
            direct_calls.set(direct_calls.get() + 1);
            Ok(())
        })
        .unwrap();

        assert!(already);
        assert_eq!(direct_calls.get(), 1);
    }

    #[test]
    fn kill_switch_daemon_result_does_not_call_direct_helper() {
        let already = complete_kill_switch_apply(true, Some(false), Some(Ok(())), |_| {
            panic!("direct helper must not be called")
        })
        .unwrap();

        assert!(!already);
    }

    #[test]
    fn enable_help_explains_that_non_vpn_traffic_is_blocked() {
        use clap::CommandFactory;

        let mut enable = Cli::command().find_subcommand("enable").unwrap().clone();
        let help = enable.render_long_help().to_string();
        assert!(help.contains("immediately block non-VPN traffic"));
    }

    #[test]
    fn setup_polkit_option_detected() {
        let cli = Cli::parse_from(["kvn-tui", "setup", "--polkit"]);
        assert!(matches!(
            cli.command,
            Some(Command::Setup {
                omarchy: false,
                polkit: true,
                killswitch: false,
            })
        ));
    }

    #[test]
    fn setup_killswitch_option_detected() {
        let cli = Cli::parse_from(["kvn-tui", "setup", "--killswitch"]);
        assert!(matches!(
            cli.command,
            Some(Command::Setup {
                omarchy: false,
                polkit: false,
                killswitch: true,
            })
        ));
    }

    #[test]
    fn setup_system_options_can_be_combined() {
        let cli = Cli::parse_from(["kvn-tui", "setup", "--polkit", "--killswitch"]);
        assert!(matches!(
            cli.command,
            Some(Command::Setup {
                omarchy: false,
                polkit: true,
                killswitch: true,
                ..
            })
        ));
    }

    #[test]
    fn setup_omarchy_conflicts_with_system_integrations() {
        assert!(Cli::try_parse_from(["kvn-tui", "setup", "--omarchy", "--polkit"]).is_err());
        assert!(Cli::try_parse_from(["kvn-tui", "setup", "--omarchy", "--killswitch"]).is_err());
    }

    #[test]
    fn combine_failures_reports_every_failed_integration() {
        assert!(combine_failures(Vec::new()).is_ok());
        let error = combine_failures(vec![
            anyhow::anyhow!("nft check failed").context("Kill switch refresh failed"),
            anyhow::anyhow!("Polkit rule refresh failed"),
        ])
        .unwrap_err()
        .to_string();
        assert_eq!(
            error,
            "Kill switch refresh failed: nft check failed; Polkit rule refresh failed"
        );
    }

    #[test]
    fn refresh_takes_targets_and_if_outdated() {
        let cli = Cli::parse_from([
            "kvn-tui",
            "refresh",
            "--killswitch",
            "--polkit",
            "--if-outdated",
        ]);
        assert!(matches!(
            cli.command,
            Some(Command::Refresh {
                polkit: true,
                killswitch: true,
                if_outdated: true,
            })
        ));
        assert!(Cli::try_parse_from(["kvn-tui", "refresh"]).is_err());
        assert!(Cli::try_parse_from(["kvn-tui", "refresh", "--if-outdated"]).is_err());
    }

    #[test]
    fn setup_requires_at_least_one_option() {
        assert!(Cli::try_parse_from(["kvn-tui", "setup"]).is_err());
    }

    #[test]
    fn clean_omarchy_option_detected() {
        let cli = Cli::parse_from(["kvn-tui", "clean", "--omarchy"]);
        assert!(matches!(
            cli.command,
            Some(Command::Clean {
                omarchy: true,
                omarchy_backups: false,
                polkit: false,
                killswitch: false,
                all: false,
                yes: false,
            })
        ));
    }

    #[test]
    fn clean_omarchy_backups_option_detected() {
        let cli = Cli::parse_from(["kvn-tui", "clean", "--omarchy-backups"]);
        assert!(matches!(
            cli.command,
            Some(Command::Clean {
                omarchy: false,
                omarchy_backups: true,
                ..
            })
        ));
    }

    #[test]
    fn clean_system_options_can_be_combined() {
        let cli = Cli::parse_from(["kvn-tui", "clean", "--polkit", "--killswitch"]);
        assert!(matches!(
            cli.command,
            Some(Command::Clean {
                omarchy: false,
                omarchy_backups: false,
                polkit: true,
                killswitch: true,
                all: false,
                yes: false,
            })
        ));
    }

    #[test]
    fn clean_omarchy_conflicts_with_system_cleanup() {
        for omarchy in ["--omarchy", "--omarchy-backups"] {
            for other in ["--polkit", "--killswitch", "--all"] {
                assert!(Cli::try_parse_from(["kvn-tui", "clean", omarchy, other]).is_err());
            }
        }
        assert!(
            Cli::try_parse_from(["kvn-tui", "clean", "--omarchy", "--omarchy-backups"]).is_err()
        );
    }

    #[test]
    fn clean_all_parses_alone_with_optional_yes() {
        let cli = Cli::parse_from(["kvn-tui", "clean", "--all", "--yes"]);
        assert!(matches!(
            cli.command,
            Some(Command::Clean {
                all: true,
                yes: true,
                ..
            })
        ));
        for other in ["--omarchy", "--polkit", "--killswitch"] {
            assert!(Cli::try_parse_from(["kvn-tui", "clean", "--all", other]).is_err());
        }
        assert!(Cli::try_parse_from(["kvn-tui", "clean", "--polkit", "--yes"]).is_err());
    }

    #[test]
    fn clean_requires_at_least_one_option() {
        assert!(Cli::try_parse_from(["kvn-tui", "clean"]).is_err());
    }

    #[test]
    fn integration_privileges_separate_user_and_system_actions() {
        assert!(
            validate_integration_privileges(Some("--omarchy"), false, 1000, None, "setup").is_ok()
        );
        assert!(validate_integration_privileges(None, true, 0, Some("alice"), "setup").is_ok());

        let omarchy_as_root = validate_integration_privileges(
            Some("--omarchy-backups"),
            false,
            0,
            Some("alice"),
            "clean",
        )
        .unwrap_err()
        .to_string();
        assert!(omarchy_as_root.contains("run `kvn clean --omarchy-backups` without sudo"));

        let system_as_user = validate_integration_privileges(None, true, 1000, None, "clean")
            .unwrap_err()
            .to_string();
        assert!(system_as_user.contains("sudo kvn clean"));
    }

    #[test]
    fn system_integrations_require_non_root_sudo_user() {
        for sudo_user in [None, Some(""), Some("root")] {
            let error = validate_integration_privileges(None, true, 0, sudo_user, "setup")
                .unwrap_err()
                .to_string();
            assert!(error.contains("non-root invoking user"));
        }
    }

    #[test]
    fn embedded_system_scripts_have_valid_bash_syntax() {
        let _lock = crate::test_helpers::ENV_LOCK.lock().unwrap();
        for (name, script) in [
            (
                "migrate-integrations",
                include_str!("../contrib/migrate-integrations.sh"),
            ),
            ("setup-polkit", include_str!("../contrib/setup-polkit.sh")),
            (
                "setup-killswitch",
                include_str!("../contrib/setup-killswitch.sh"),
            ),
            ("clean-polkit", include_str!("../contrib/clean-polkit.sh")),
            (
                "clean-killswitch",
                include_str!("../contrib/clean-killswitch.sh"),
            ),
            (
                "killswitch-helper",
                include_str!("../contrib/killswitch-helper.sh"),
            ),
        ] {
            let status = ProcessCommand::new("bash")
                .args(["-n", "-c", script])
                .status()
                .unwrap();
            assert!(status.success(), "invalid bash syntax in {name}");
        }
    }

    #[test]
    fn package_notices_prioritize_reboot_until_the_next_boot() {
        let _lock = crate::test_helpers::ENV_LOCK.lock().unwrap();
        for script in [
            include_str!("../pkg/arch/kvn.install"),
            include_str!("../pkg/aur/kvn.install"),
        ] {
            let root = tempfile::tempdir().unwrap();
            let output = ProcessCommand::new("bash")
                .current_dir(root.path())
                .env(
                    "installer",
                    script
                        .replace("/usr/bin/kvn refresh", "kvn refresh")
                        .replace("/usr/share/", "./usr/share/")
                        .replace("/run/", "./run/")
                        .replace("/var/lib/", "./var/lib/"),
                )
                .args(["-c", include_str!("../tests/package_notices.sh")])
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
        }
    }

    #[test]
    fn migration_preserves_unit_state_and_resumes_after_failure() {
        let _lock = crate::test_helpers::ENV_LOCK.lock().unwrap();
        for (scenario, active, enabled) in [
            ("upgrade", "0", "0"),
            ("upgrade", "1", "0"),
            ("upgrade", "0", "1"),
            ("upgrade", "1", "1"),
            ("polkit-only", "0", "0"),
            ("switch-only", "1", "1"),
            ("conflict", "0", "0"),
            ("fail-table", "1", "1"),
            ("fail-rename", "1", "1"),
            ("fail-stop", "1", "1"),
        ] {
            let root = tempfile::tempdir().unwrap();
            let old_helper = root.path().join("usr/lib/kvn-tui/killswitch-helper.sh");
            std::fs::create_dir_all(old_helper.parent().unwrap()).unwrap();
            std::fs::write(old_helper, "legacy").unwrap();
            let isolate = |script: &str| {
                script
                    .replace("$EUID", "0")
                    .replace("EUID", "0")
                    .replace("-o root -g root", "")
                    .replace("/run/", "./run/")
                    .replace("/etc/", "./etc/")
                    .replace("/var/lib/", "./var/lib/")
                    .replace("/usr/lib/", "./usr/lib/")
            };
            let output = ProcessCommand::new("bash")
                .current_dir(root.path())
                .env("scenario", scenario)
                .env("active", active)
                .env("enabled", enabled)
                .env(
                    "migration",
                    isolate(include_str!("../contrib/migrate-integrations.sh")),
                )
                .env(
                    "setup_polkit",
                    isolate(include_str!("../contrib/setup-polkit.sh")),
                )
                .env(
                    "setup_switch",
                    isolate(include_str!("../contrib/setup-killswitch.sh")),
                )
                .env("rule", crate::integration_files::POLKIT_RULE)
                .env("helper", crate::integration_files::KILLSWITCH_HELPER)
                .env("ruleset", crate::integration_files::KILLSWITCH_RULESET)
                .env("unit_file", crate::integration_files::KILLSWITCH_UNIT)
                .env(
                    "sudoers",
                    crate::integration_files::killswitch_sudoers(root.path()),
                )
                .args(["-c", include_str!("../tests/integration_migration.sh")])
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{scenario} {active} {enabled}: {output:?}"
            );
            if scenario != "polkit-only" {
                assert!(!crate::integration_files::killswitch_outdated(root.path()));
            }
            if scenario != "switch-only" {
                assert!(!crate::integration_files::polkit_rule_outdated(root.path()));
            }
            assert_eq!(
                crate::integration_files::pending_migration(root.path(), true, true, false),
                None
            );
        }
    }

    #[test]
    fn cleanup_scripts_account_for_legacy_shared_groups() {
        let polkit = include_str!("../contrib/clean-polkit.sh");
        assert!(polkit.contains("/etc/sudoers.d/kvn-killswitch"));
        assert!(polkit.contains("groupdel \"$GROUP_NAME\""));

        let killswitch = include_str!("../contrib/clean-killswitch.sh");
        assert!(killswitch.contains("/etc/polkit-1/rules.d/49-kvn-sbx.rules"));
        assert!(killswitch.contains("groupdel \"$GROUP_NAME\""));
    }

    #[test]
    fn system_scripts_require_sudo_user() {
        for script in [
            include_str!("../contrib/setup-polkit.sh"),
            include_str!("../contrib/setup-killswitch.sh"),
            include_str!("../contrib/clean-polkit.sh"),
            include_str!("../contrib/clean-killswitch.sh"),
        ] {
            assert!(script.contains("SUDO_USER"));
            assert!(script.contains("non-root invoking user"));
        }
        assert!(!include_str!("../contrib/setup-killswitch.sh").contains("${USER:-}"));
    }

    #[test]
    fn setup_scripts_install_embedded_payloads_and_stamps() {
        let polkit = include_str!("../contrib/setup-polkit.sh");
        assert!(polkit.contains("RULE_SOURCE=\"${1:?"));
        assert!(polkit.contains("/var/lib/kvn/integrations"));
        let killswitch = include_str!("../contrib/setup-killswitch.sh");
        for arg in ["${1:?", "${2:?", "${3:?", "${4:?"] {
            assert!(killswitch.contains(arg));
        }
        assert!(killswitch.contains("killswitch-sudoers.sha256"));
    }

    fn helper_accepts_command_args(args: &[&str]) -> bool {
        let _lock = crate::test_helpers::ENV_LOCK.lock().unwrap();
        ProcessCommand::new("bash")
            .args([
                "-c",
                "source \"$1\"; shift; validate_command_args \"$@\"",
                "helper-test",
                concat!(env!("CARGO_MANIFEST_DIR"), "/contrib/killswitch-helper.sh"),
            ])
            .args(args)
            .status()
            .unwrap()
            .success()
    }

    #[test]
    fn killswitch_helper_enforces_the_command_surface() {
        for args in [&["check"][..], &["enable"][..], &["disable"][..]] {
            assert!(helper_accepts_command_args(args), "rejected {args:?}");
        }
        for args in [
            &[][..],
            &["unknown"][..],
            &["check", "extra"][..],
            &["enable", "extra"][..],
            &["disable", "extra"][..],
            &["revoke"][..],
            &["allow", "192.0.2.1", "tcp", "443"][..],
        ] {
            assert!(!helper_accepts_command_args(args), "accepted {args:?}");
        }
    }

    #[test]
    fn daemon_flag_detected() {
        let cli = Cli::parse_from(["kvn-tui", "--daemon"]);
        assert!(cli.daemon);
    }

    #[test]
    fn doctor_subcommand_detected() {
        let cli = Cli::parse_from(["kvn-tui", "doctor"]);
        assert!(matches!(cli.command, Some(Command::Doctor)));
    }

    #[test]
    fn docs_preview_subcommand_is_parseable_but_hidden() {
        use clap::CommandFactory;

        let cli = Cli::parse_from(["kvn-tui", "docs-preview", "--theme", "tokyo-night"]);
        assert!(matches!(
            cli.command,
            Some(Command::DocsPreview { theme }) if theme == "tokyo-night"
        ));
        let help = Cli::command().render_long_help().to_string();
        assert!(!help.contains("docs-preview"));
    }

    #[test]
    fn ipc_subcommands_detected() {
        let cli = Cli::parse_from(["kvn-tui", "status", "--json"]);
        assert!(matches!(cli.command, Some(Command::Status { json: true })));
        let cli = Cli::parse_from(["kvn-tui", "status"]);
        assert!(matches!(cli.command, Some(Command::Status { json: false })));
        let cli = Cli::parse_from(["kvn-tui", "connect", "Work"]);
        assert!(matches!(
            cli.command,
            Some(Command::Connect { profile }) if profile == "Work"
        ));
        assert!(matches!(
            Cli::parse_from(["kvn-tui", "disconnect"]).command,
            Some(Command::Disconnect)
        ));
        assert!(matches!(
            Cli::parse_from(["kvn-tui", "reconnect"]).command,
            Some(Command::Reconnect)
        ));
        assert!(matches!(
            Cli::parse_from(["kvn-tui", "toggle"]).command,
            Some(Command::Toggle)
        ));
    }

    fn snapshot_with_profiles() -> StateSnapshot {
        let mut snap = StateSnapshot {
            daemon_version: env!("CARGO_PKG_VERSION").into(),
            ipc_version: crate::ipc::IPC_VERSION,
            supports_viewport_scroll: true,
            response_to: None,
            profiles_edit_result: None,
            settings_edit_result: None,
            routing_edit_result: None,
            config_issue: None,
            config_repair_error: None,
            scroll_result: None,
            connection: ConnectionState::Idle,
            status: "ok".into(),
            status_is_error: false,
            status_revision: 1,
            status_events: Vec::new(),
            singbox_pid: None,
            active_profile_id: None,
            selected: 0,
            routing_selected: 0,
            geo_region_selected: 0,
            dns_selected: 0,
            dns_preset_draft: None,
            dns_fakeip_draft: None,
            theme_draft: None,
            onboarding_awaiting: None,
            onboarding_omarchy: false,
            onboarding_complete: true,
            integration_setup: crate::onboarding::IntegrationSetup::default(),
            omakvn: crate::omarchy::OmakvnStatus::default(),
            settings_menu_selected: 0,
            routing_settings_draft: None,
            connection_settings_draft: None,
            auto_connect_pending: false,
            kill_switch_pending: None,
            interface_settings_draft: None,
            geo_updating: false,
            routing_fallback: None,
            rule_set_updates: Default::default(),
            rule_set_states: Default::default(),
            overlay: crate::app::model::Overlay::None,
            main_pane_focus: Default::default(),
            profiles: vec![
                crate::config::profile::Profile::new_vless(
                    "Work VPN".into(),
                    "1.1.1.1".into(),
                    443,
                    "u1".into(),
                ),
                crate::config::profile::Profile::new_vless(
                    "Home".into(),
                    "2.2.2.2".into(),
                    443,
                    "u2".into(),
                ),
            ],
            subscriptions: vec![],
            settings: crate::config::profile::Settings::default(),
            routing: Default::default(),
            traffic: Default::default(),
            log_session_offsets: None,
            profile_latencies: Default::default(),
            testing_profiles: Default::default(),
        };
        snap.settings.last_connected_profile = Some(snap.profiles[0].id);
        snap
    }

    #[test]
    fn resolve_profile_by_uuid_exact_and_prefix() {
        let snap = snapshot_with_profiles();
        let work_id = snap.profiles[0].id;

        assert_eq!(
            resolve_profile(&snap, &work_id.to_string()).unwrap(),
            work_id
        );
        assert_eq!(resolve_profile(&snap, "work").unwrap(), work_id);
        assert_eq!(resolve_profile(&snap, "WORK VPN").unwrap(), work_id);
        assert_eq!(resolve_profile(&snap, "home").unwrap(), snap.profiles[1].id);
        assert!(
            resolve_profile(&snap, "nope")
                .unwrap_err()
                .to_string()
                .contains("no profile matches")
        );
        assert!(
            resolve_profile(&snap, &Uuid::new_v4().to_string())
                .unwrap_err()
                .to_string()
                .contains("does not exist")
        );

        let mut ambiguous = snap.clone();
        ambiguous.profiles[1].name = "Work VPN".into();
        assert!(
            resolve_profile(&ambiguous, "work vpn")
                .unwrap_err()
                .to_string()
                .contains("multiple profiles")
        );
    }

    #[test]
    fn format_status_line_variants() {
        let mut snap = snapshot_with_profiles();
        assert_eq!(format_status_line(&snap), "Disconnected");

        snap.status = "Connect failed: timeout".into();
        snap.status_is_error = true;
        assert_eq!(
            format_status_line(&snap),
            "Disconnected — Connect failed: timeout"
        );

        snap.status_is_error = false;
        snap.status = "Connecting to Work VPN…".into();
        snap.connection = ConnectionState::Connecting;
        assert_eq!(format_status_line(&snap), "Connecting to Work VPN…");

        snap.status = "Reconnecting to Work VPN…".into();
        assert_eq!(format_status_line(&snap), "Reconnecting to Work VPN…");

        snap.status.clear();
        assert_eq!(format_status_line(&snap), "Connecting");

        snap.connection = ConnectionState::Connected;
        snap.active_profile_id = Some(snap.profiles[0].id.to_string());
        assert_eq!(format_status_line(&snap), "Connected to Work VPN");

        snap.traffic.up_rate_bps = 1536;
        snap.traffic.down_rate_bps = 5 * 1024 * 1024;
        assert_eq!(
            format_status_line(&snap),
            "Connected to Work VPN (↑ 1.5 KiB/s · ↓ 5.0 MiB/s)"
        );

        snap.settings.kill_switch = true;
        assert!(format_status_line(&snap).ends_with(" [kill switch]"));
    }

    #[test]
    fn reconnect_requires_an_active_or_in_progress_connection() {
        assert_eq!(
            ensure_can_reconnect(ConnectionState::Idle)
                .unwrap_err()
                .to_string(),
            "cannot reconnect while VPN is disconnected"
        );
        assert!(ensure_can_reconnect(ConnectionState::Connected).is_ok());
        assert!(ensure_can_reconnect(ConnectionState::Connecting).is_ok());
        assert!(ensure_can_reconnect(ConnectionState::ConnectPending).is_ok());
    }

    #[test]
    fn one_shot_commands_reject_incompatible_daemons() {
        let mut snap = snapshot_with_profiles();
        assert!(ensure_snapshot_compatible(&serde_json::to_value(&snap).unwrap()).is_ok());

        snap.daemon_version = "0.0.0".into();
        assert!(
            ensure_snapshot_compatible(&serde_json::to_value(&snap).unwrap())
                .unwrap_err()
                .to_string()
                .contains("incompatible")
        );
    }

    #[test]
    fn command_result_surfaces_status_errors() {
        let mut snap = snapshot_with_profiles();
        snap.status_is_error = true;
        snap.status = "connection failed".into();
        assert_eq!(
            print_command_result(&snap).unwrap_err().to_string(),
            "connection failed"
        );
    }

    #[test]
    fn format_rate_units() {
        assert_eq!(format_rate(0), "0 B");
        assert_eq!(format_rate(999), "999 B");
        assert_eq!(format_rate(1024), "1.0 KiB");
        assert_eq!(format_rate(1024 * 1024), "1.0 MiB");
        assert_eq!(format_rate(3 * 1024 * 1024 * 1024), "3.0 GiB");
    }

    const LEGACY_WINDOW_RULE_BLOCK: &str = r#"-- kvn-tui window rule: begin
-- Float, center, and size kvn like other Omarchy TUIs.
o.window("^org\\.omarchy\\.kvn-tui$", { tag = "+floating-window" })
-- kvn-tui window rule: end
"#;

    #[test]
    fn omarchy_v4_installer_updates_shell_and_lua_idempotently() {
        let (root, home) = installer_fixture(4);
        let omarchy = home.join(".config/omarchy");
        let hypr = home.join(".config/hypr");
        write_omarchy_v4_config(&home);

        assert_success(&run_installer(&root, &home, "y\n\n"));
        assert_success(&run_installer(&root, &home, ""));

        let shell: serde_json::Value =
            serde_json::from_slice(&fs::read(omarchy.join("shell.json")).unwrap()).unwrap();
        let right = shell["bar"]["layout"]["right"].as_array().unwrap();
        assert_eq!(
            right
                .iter()
                .filter(|entry| entry["id"] == "yarikov.omakvn")
                .count(),
            1
        );
        assert_eq!(
            right
                .iter()
                .filter(|entry| entry["id"] == "kvn-tui")
                .count(),
            0
        );
        let kvn_index = right
            .iter()
            .position(|entry| entry["id"] == "yarikov.omakvn")
            .unwrap();
        let bluetooth_index = right
            .iter()
            .position(|entry| entry["id"] == "omarchy.bluetooth")
            .unwrap();
        assert_eq!(kvn_index + 1, bluetooth_index);
        assert!(right[kvn_index].get("exec").is_none());
        assert!(right[kvn_index].get("type").is_none());

        let plugin = home.join(".config/omarchy/plugins/yarikov.omakvn");
        for file in ["manifest.json", "Widget.qml", "KvnService.qml"] {
            assert!(plugin.join(file).is_file(), "missing {file}");
        }
        let manifest = fs::read_to_string(plugin.join("manifest.json")).unwrap();
        assert!(manifest.contains("\"yarikov.omakvn\""));

        let bindings = fs::read_to_string(hypr.join("bindings.lua")).unwrap();
        assert_eq!(bindings.matches("-- kvn keybinding: begin").count(), 1);
        assert!(bindings.contains(r#"hl.unbind("SUPER + CTRL + K")"#));
        assert!(bindings.contains(r#"o.bind("SUPER + CTRL + K", "kvn VPN client", [=["#));
        let rules = fs::read_to_string(hypr.join("hyprland.lua")).unwrap();
        assert_eq!(rules, "-- personal rules\n");

        assert!(!home.join(".local/bin").exists());
        let desktop_entry =
            fs::read_to_string(home.join(".local/share/applications/kvn.desktop")).unwrap();
        for expected in [
            "Type=Application",
            "Name=kvn",
            "GenericName=VPN Client",
            r#"Exec=omarchy-launch-or-focus "^yarikov[.]kvn\\$" "omarchy-launch-tui --app-id=yarikov.kvn kvn""#,
            "TryExec=kvn",
            "Terminal=false",
            "Icon=kvn",
            "StartupWMClass=yarikov.kvn",
            "Categories=Network;Utility;",
            "Keywords=kvn;kvn-tui;VPN;TUI;Terminal;sing-box;",
        ] {
            assert!(
                desktop_entry.lines().any(|line| line == expected),
                "missing {expected}"
            );
        }
        assert!(home.join("icons-refreshed").exists());
        assert!(!omarchy.join("icons").exists());
        let shell_backups = backup_files(&omarchy.join("shell.json"));
        assert_eq!(shell_backups.len(), 1);
        assert!(
            shell_backups[0]
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("shell.json.bak.before-kvn.")
        );
        assert_eq!(backup_files(&hypr.join("bindings.lua")).len(), 1);
        assert!(backup_files(&hypr.join("hyprland.lua")).is_empty());
    }

    #[test]
    fn omarchy_installer_requires_the_shell_plugin_registry() {
        let (root, home) = installer_fixture(4);
        write_executable(
            &root.path().join("bin/omarchy"),
            "#!/bin/bash\ncase ${1:-} in version) echo '4.0.0-1';; plugin) exit 1;; esac\n",
        );
        write_omarchy_v4_config(&home);
        let shell_config = home.join(".config/omarchy/shell.json");
        let before = fs::read_to_string(&shell_config).unwrap();

        let output = run_installer(&root, &home, "y\n\n");

        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("shell plugin registry"),
            "stderr:\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(fs::read_to_string(&shell_config).unwrap(), before);
        assert!(!home.join(".config/omarchy/plugins/yarikov.omakvn").exists());
    }

    #[test]
    fn omarchy_v4_installer_migrates_the_managed_launcher_shortcut() {
        let (root, home) = installer_fixture(4);
        write_omarchy_v4_config(&home);
        let legacy_launcher = home.join(".local/bin/omarchy-launch-kvn-tui");
        fs::create_dir_all(legacy_launcher.parent().unwrap()).unwrap();
        fs::write(&legacy_launcher, "#!/bin/bash\n").unwrap();
        let bindings = home.join(".config/hypr/bindings.lua");
        let original = "-- kvn-tui keybinding: begin\n\
            hl.unbind(\"SUPER + SHIFT + V\")\n\
            o.bind(\"SUPER + SHIFT + V\", \"kvn VPN client\", \"omarchy-launch-kvn-tui\")\n\
            -- kvn-tui keybinding: end\n\
            -- personal shortcuts\n";
        fs::write(&bindings, original).unwrap();

        fs::set_permissions(&bindings, fs::Permissions::from_mode(0o444)).unwrap();
        let read_only = run_installer(&root, &home, "");
        fs::set_permissions(&bindings, fs::Permissions::from_mode(0o644)).unwrap();
        assert_success(&read_only);
        assert_eq!(fs::read_to_string(&bindings).unwrap(), original);
        assert!(legacy_launcher.is_file());

        for suffix in [".bak.before-kvn-tui", ".bak.before-kvn-tui.20261212090000"] {
            let backup = legacy_launcher.with_file_name(format!("omarchy-launch-kvn-tui{suffix}"));
            fs::write(backup, "old backup").unwrap();
        }
        let unrelated =
            legacy_launcher.with_file_name("omarchy-launch-kvn-tui.bak.before-kvn-tui.notes");
        fs::write(&unrelated, "user notes").unwrap();

        assert_success(&run_installer(&root, &home, ""));
        let updated = fs::read_to_string(&bindings).unwrap();
        assert!(updated.contains(r#"hl.unbind("SUPER + SHIFT + V")"#));
        assert!(updated.contains(r#"o.bind("SUPER + SHIFT + V", "kvn VPN client", [=["#));
        assert!(updated.ends_with("-- kvn keybinding: end\n-- personal shortcuts\n"));
        assert!(!updated.contains("omarchy-launch-kvn-tui"));
        assert!(!legacy_launcher.exists());
        assert_eq!(backup_files(&legacy_launcher), vec![unrelated]);
        assert_eq!(
            fs::read_to_string(&backup_files(&bindings)[0]).unwrap(),
            original
        );

        assert_success(&run_installer(&root, &home, ""));
        assert_eq!(fs::read_to_string(&bindings).unwrap(), updated);
        assert_eq!(backup_files(&bindings).len(), 1);
    }

    #[test]
    fn omarchy_v4_installer_leaves_legacy_launcher_files_in_a_read_only_directory() {
        let (root, home) = installer_fixture(4);
        write_omarchy_v4_config(&home);
        let bin = home.join(".local/bin");
        fs::create_dir_all(&bin).unwrap();
        let launcher = bin.join("omarchy-launch-kvn-tui");
        let backup = bin.join("omarchy-launch-kvn-tui.bak.before-kvn-tui.20261212090000");
        fs::write(&launcher, "#!/bin/bash\n").unwrap();
        fs::write(&backup, "old backup").unwrap();

        fs::set_permissions(&bin, fs::Permissions::from_mode(0o555)).unwrap();
        let output = run_installer(&root, &home, "n\n");
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
        assert_success(&output);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("keeping legacy kvn launcher files"),
            "{stderr}"
        );
        assert!(launcher.is_file());
        assert!(backup.is_file());
        assert!(home.join(crate::omarchy::LAUNCHER_DESKTOP_PATH).is_file());

        assert_success(&run_installer(&root, &home, "n\n"));
        assert!(!launcher.exists());
        assert!(backup_files(&launcher).is_empty());
    }

    #[test]
    fn omarchy_v4_installer_keeps_the_launcher_referenced_by_a_manual_shortcut() {
        let (root, home) = installer_fixture(4);
        write_omarchy_v4_config(&home);
        let launcher = home.join(".local/bin/omarchy-launch-kvn-tui");
        fs::create_dir_all(launcher.parent().unwrap()).unwrap();
        fs::write(&launcher, "#!/bin/bash\n").unwrap();
        let bindings = home.join(".config/hypr/bindings.lua");
        let shortcut = r#"o.bind("SUPER + CTRL + K", "kvn", "omarchy-launch-kvn-tui")"#;
        fs::write(&bindings, shortcut).unwrap();

        let output = run_installer(&root, &home, "");
        assert_success(&output);
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("still references a legacy launcher")
        );
        assert_eq!(fs::read_to_string(launcher).unwrap(), "#!/bin/bash\n");
        assert_eq!(fs::read_to_string(bindings).unwrap(), shortcut);
    }

    #[test]
    fn omarchy_v4_installer_refreshes_the_managed_inline_keybinding() {
        let (root, home) = installer_fixture(4);
        write_omarchy_v4_config(&home);
        assert_success(&run_installer(&root, &home, "y\nSUPER SHIFT, V\n"));
        let bindings = home.join(".config/hypr/bindings.lua");
        let current = fs::read_to_string(&bindings).unwrap();
        let (_, binding) = current.split_once("[=[").unwrap();
        let (command, _) = binding.split_once("]=]").unwrap();
        let summon = r#"test -f "${XDG_CONFIG_HOME:-$HOME/.config}/omarchy/plugins/yarikov.omakvn/manifest.json" && test "$(omarchy-shell shell summon yarikov.omakvn '{}' 2>/dev/null)" = ok || gio launch "$HOME/.local/share/applications/kvn.desktop""#;
        let outdated = summon
            .replace("test -f ", "[ -f ")
            .replace("manifest.json\" && test ", "manifest.json\" ] && [ ")
            .replace(" = ok || gio launch ", " = ok ] || gio launch ");

        for previous in [
            current.replace("-- kvn keybinding:", "-- kvn-tui keybinding:"),
            current.replacen(command, summon, 1),
            current.replacen(command, &outdated, 1),
        ] {
            assert_ne!(previous, current);
            fs::write(&bindings, previous).unwrap();

            assert_success(&run_installer(&root, &home, ""));
            assert_eq!(fs::read_to_string(&bindings).unwrap(), current);
        }
    }

    #[test]
    fn omarchy_v4_keybinding_toggles_the_panel_or_falls_back_to_the_desktop_entry() {
        let (root, home) = installer_fixture(4);
        write_omarchy_v4_config(&home);
        assert_success(&run_installer(&root, &home, "y\n\n"));
        let bindings = fs::read_to_string(home.join(".config/hypr/bindings.lua")).unwrap();
        let (_, binding) = bindings.split_once("[=[").unwrap();
        let (command, _) = binding.split_once("]=]").unwrap();
        assert!(
            !command.trim_start().starts_with('['),
            "Hyprland interprets a leading bracket as a window rule: {command}"
        );
        let bin = root.path().join("bin");
        write_executable(
            &bin.join("omarchy-shell"),
            "#!/bin/bash\ncase $2 in\nlistPlugins) printf '%s\\n' \"$PLUGINS\" ;;\ntoggle) printf '%s\\n' \"$*\" > \"$HOME/toggle-args\"; exit \"$TOGGLE_STATUS\" ;;\n*) exit 1 ;;\nesac\n",
        );
        write_executable(
            &bin.join("gio"),
            "#!/bin/bash\nprintf '%s\\n' \"$@\" > \"$HOME/gio-args\"\n",
        );
        let _lock = crate::test_helpers::ENV_LOCK.lock().unwrap();
        let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
        let toggle_args = home.join("toggle-args");
        let gio_args = home.join("gio-args");
        for (enabled, status) in [(true, "0"), (false, "0"), (true, "1")] {
            for path in [&toggle_args, &gio_args] {
                if path.exists() {
                    fs::remove_file(path).unwrap();
                }
            }
            let plugins = serde_json::json!([
                {"id": "omarchy.bluetooth", "enabled": true},
                {"id": "yarikov.omakvn", "enabled": enabled},
            ]);
            let output = ProcessCommand::new("sh")
                .args(["-c", command])
                .env("HOME", &home)
                .env("XDG_CONFIG_HOME", home.join(".config"))
                .env("PATH", &path)
                .env("PLUGINS", plugins.to_string())
                .env("TOGGLE_STATUS", status)
                .output()
                .unwrap();
            assert_success(&output);
            if enabled {
                assert_eq!(
                    fs::read_to_string(&toggle_args).unwrap(),
                    "shell toggle yarikov.omakvn {}\n"
                );
            } else {
                assert!(!toggle_args.exists());
            }
            if enabled && status == "0" {
                assert!(!gio_args.exists());
            } else {
                assert_eq!(
                    fs::read_to_string(&gio_args).unwrap(),
                    format!(
                        "launch\n{}\n",
                        home.join(crate::omarchy::LAUNCHER_DESKTOP_PATH).display()
                    )
                );
            }
        }
    }

    #[test]
    fn omarchy_installer_removes_the_legacy_window_rule_from_a_linked_config() {
        let (root, home) = installer_fixture(4);
        write_omarchy_v4_config(&home);
        let rules = home.join(".config/hypr/hyprland.lua");
        let dotfile = home.join("dotfiles/hyprland.lua");
        fs::create_dir(dotfile.parent().unwrap()).unwrap();
        fs::rename(&rules, &dotfile).unwrap();
        symlink(&dotfile, &rules).unwrap();

        let personal_rule =
            r#"o.window("^org\\.omarchy\\.kvn-tui$", { tag = "+floating-window" })"#;
        let original =
            format!("{personal_rule}\n{LEGACY_WINDOW_RULE_BLOCK}-- personal configuration");
        fs::write(&dotfile, &original).unwrap();

        let expected = format!("{personal_rule}\n-- personal configuration");
        for _ in 0..2 {
            assert_success(&run_installer(&root, &home, "n\n"));
            assert_eq!(fs::read_link(&rules).unwrap(), dotfile);
            assert_eq!(fs::read_to_string(&dotfile).unwrap(), expected);
        }
        let backups = backup_files(&rules);
        assert_eq!(backups.len(), 1);
        assert_eq!(fs::read_to_string(&backups[0]).unwrap(), original);
    }

    #[test]
    fn omarchy_installer_rejects_malformed_window_rule_markers() {
        for markers in [
            "-- kvn-tui window rule: begin\n",
            "-- kvn-tui window rule: end\n",
            "-- kvn-tui window rule: begin\n-- kvn window rule: end\n",
            "-- kvn-tui window rule: begin\n-- kvn-tui window rule: end\n-- kvn-tui window rule: begin\n-- kvn-tui window rule: end\n",
        ] {
            let (root, home) = installer_fixture(4);
            write_omarchy_v4_config(&home);
            let rules = home.join(".config/hypr/hyprland.lua");
            let original = format!("-- personal rules\n{markers}");
            fs::write(&rules, &original).unwrap();

            let output = run_installer(&root, &home, "n\n");
            assert!(!output.status.success());
            assert!(
                String::from_utf8_lossy(&output.stderr)
                    .contains("unpaired or repeated kvn window rule markers")
            );
            assert_eq!(fs::read_to_string(&rules).unwrap(), original);
            assert!(backup_files(&rules).is_empty());
        }
    }

    #[test]
    fn omarchy_installer_preserves_linked_hyprland_configs() {
        for (filename, marker, input) in [
            ("hyprland.lua", "window rule", "n\n"),
            ("bindings.lua", "keybinding", "y\n\n"),
        ] {
            let (root, home) = installer_fixture(4);
            write_omarchy_v4_config(&home);
            let config = home.join(".config/hypr").join(filename);
            let dotfiles = home.join("dotfiles");
            let dotfile = dotfiles.join(filename);
            let link_target = Path::new("../../dotfiles").join(filename);
            let personal = fs::read_to_string(&config).unwrap();
            let original = if filename == "hyprland.lua" {
                let old = format!("{personal}{LEGACY_WINDOW_RULE_BLOCK}");
                fs::write(&config, &old).unwrap();
                old
            } else {
                personal.clone()
            };
            fs::create_dir(&dotfiles).unwrap();
            fs::rename(&config, &dotfile).unwrap();
            symlink(&link_target, &config).unwrap();

            for (file_mode, directory_mode, warning) in [
                (0o444, 0o555, "target directory is read-only"),
                (0o000, 0o755, "cannot read the Hyprland config"),
                (0o644, 0o600, "cannot read the Hyprland config"),
                (0o444, 0o755, "target file is read-only"),
                (0o644, 0o555, "target directory is read-only"),
            ] {
                fs::set_permissions(&dotfile, fs::Permissions::from_mode(file_mode)).unwrap();
                fs::set_permissions(&dotfiles, fs::Permissions::from_mode(directory_mode)).unwrap();
                let output = run_installer(&root, &home, input);
                fs::set_permissions(&dotfiles, fs::Permissions::from_mode(0o755)).unwrap();
                fs::set_permissions(&dotfile, fs::Permissions::from_mode(0o644)).unwrap();
                assert_success(&output);
                let stderr = String::from_utf8_lossy(&output.stderr);
                assert!(
                    stderr.lines().any(|line| {
                        line.starts_with("Warning:")
                            && line.contains(warning)
                            && line.contains(&config.display().to_string())
                    }),
                    "{stderr}"
                );
                assert!(home.join(crate::omarchy::LAUNCHER_DESKTOP_PATH).is_file());
                assert_eq!(fs::read_to_string(&dotfile).unwrap(), original);
            }

            assert_success(&run_installer(&root, &home, input));
            assert_eq!(fs::read_link(&config).unwrap(), link_target);
            let updated = fs::read_to_string(&dotfile).unwrap();
            if filename == "hyprland.lua" {
                assert_eq!(updated, personal);
            } else {
                assert!(updated.starts_with(&original));
                assert!(updated.contains(&format!("-- kvn {marker}: begin\n")));
            }
            let backups = backup_files(&config);
            assert_eq!(backups.len(), 1);
            assert_eq!(fs::read_to_string(&backups[0]).unwrap(), original);

            fs::set_permissions(&dotfiles, fs::Permissions::from_mode(0o555)).unwrap();
            let repeated = run_installer(&root, &home, input);
            fs::set_permissions(&dotfiles, fs::Permissions::from_mode(0o755)).unwrap();
            assert_success(&repeated);
            assert!(!String::from_utf8_lossy(&repeated.stderr).contains("read-only"));
            assert_eq!(fs::read_to_string(&dotfile).unwrap(), updated);
        }
    }

    #[test]
    fn omarchy_skips_configs_inside_an_unresolvable_linked_directory() {
        let (root, home) = installer_fixture(4);
        write_omarchy_v4_config(&home);
        let hypr = home.join(".config/hypr");
        let dotfiles = home.join("dotfiles");
        let target = dotfiles.join("hypr");
        let launcher = home.join(crate::omarchy::LAUNCHER_DESKTOP_PATH);
        fs::create_dir(&dotfiles).unwrap();
        fs::rename(&hypr, &target).unwrap();
        symlink(&target, &hypr).unwrap();
        assert_success(&run_installer(&root, &home, "y\n\n"));
        let configs = [target.join("bindings.lua"), target.join("hyprland.lua")];
        let installed = configs.each_ref().map(|file| fs::read(file).unwrap());
        write_executable(
            &root.path().join("bin/hyprctl"),
            "#!/bin/bash\ntouch \"$HOME/hyprctl-called\"\n",
        );

        fs::set_permissions(&dotfiles, fs::Permissions::from_mode(0o600)).unwrap();
        let cleanup = run_omarchy_removal(&root, &home);
        let launcher_removed = !launcher.exists();
        let setup = run_installer(&root, &home, "");
        fs::set_permissions(&dotfiles, fs::Permissions::from_mode(0o755)).unwrap();

        let warning = format!(
            "cannot resolve the Hyprland config directory at {}",
            hypr.display()
        );
        for output in [&cleanup, &setup] {
            assert_success(output);
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert_eq!(stderr.matches("Warning:").count(), 1, "{stderr}");
            assert!(stderr.contains(&warning), "{stderr}");
        }
        assert!(launcher_removed);
        assert!(launcher.is_file());
        assert!(!home.join("hyprctl-called").exists());
        assert_eq!(fs::read_link(hypr).unwrap(), target);
        assert_eq!(
            configs.each_ref().map(|file| fs::read(file).unwrap()),
            installed
        );
    }

    #[test]
    fn omarchy_v4_installer_upgrades_desktop_entry_idempotently() {
        let (root, home) = installer_fixture(4);
        write_omarchy_v4_config(&home);
        let shell_config = home.join(".config/omarchy/shell.json");
        let mut shell: serde_json::Value =
            serde_json::from_slice(&fs::read(&shell_config).unwrap()).unwrap();
        shell["dock"]["pinned"] =
            serde_json::json!(["browser", "kvn-tui.desktop", "terminal", "kvn", "kvn-tui"]);
        let original_shell = shell.to_string();
        let shell_dotfile = home.join("dotfiles/shell.json");
        fs::create_dir_all(shell_dotfile.parent().unwrap()).unwrap();
        fs::remove_file(&shell_config).unwrap();
        fs::write(&shell_dotfile, &original_shell).unwrap();
        symlink(&shell_dotfile, &shell_config).unwrap();
        let desktop_entry = home.join(".local/share/applications/kvn.desktop");
        let legacy_desktop_entry = home.join(".local/share/applications/kvn-tui.desktop");
        let app_icon = home.join(".local/share/icons/hicolor/scalable/apps/kvn-tui.svg");
        fs::create_dir_all(desktop_entry.parent().unwrap()).unwrap();
        fs::create_dir_all(app_icon.parent().unwrap()).unwrap();
        let original = "[Desktop Entry]\nName=Old kvn-tui\n";
        fs::write(&legacy_desktop_entry, original).unwrap();
        fs::write(&app_icon, "<svg>old</svg>\n").unwrap();

        assert_success(&run_installer(&root, &home, "y\n\n"));

        let contents = fs::read_to_string(&desktop_entry).unwrap();
        assert!(contents.contains("Name=kvn"));
        assert!(contents.contains("Keywords=kvn;kvn-tui;VPN;TUI;Terminal;sing-box;"));
        assert!(!legacy_desktop_entry.exists());
        let backups = backup_files(&legacy_desktop_entry);
        assert_eq!(backups.len(), 1);
        assert_eq!(fs::read_to_string(&backups[0]).unwrap(), original);
        assert!(!app_icon.exists());
        assert_eq!(fs::read_link(&shell_config).unwrap(), shell_dotfile);
        let config_backups = backup_files(&shell_config);
        assert_eq!(config_backups.len(), 1);
        assert_eq!(
            fs::read_to_string(&config_backups[0]).unwrap(),
            original_shell
        );
        let migrated_shell = fs::read(&shell_dotfile).unwrap();
        let shell: serde_json::Value = serde_json::from_slice(&migrated_shell).unwrap();
        assert_eq!(
            shell["dock"]["pinned"],
            serde_json::json!(["browser", "kvn", "terminal"])
        );

        assert_success(&run_installer(&root, &home, ""));
        assert_eq!(fs::read_link(&shell_config).unwrap(), shell_dotfile);
        assert_eq!(fs::read(&shell_dotfile).unwrap(), migrated_shell);
        assert_eq!(backup_files(&shell_config), config_backups);
        assert_eq!(backup_files(&legacy_desktop_entry), backups);
        assert!(backup_files(&desktop_entry).is_empty());
        assert!(backup_files(&app_icon).is_empty());
    }

    #[test]
    fn omarchy_v4_installer_upgrades_command_module_to_plugin() {
        for exec in ["kvn-tui --waybar-status", "kvn --waybar-status"] {
            let (root, home) = installer_fixture(4);
            let shell_config = home.join(".config/omarchy/shell.json");
            write_omarchy_v4_config(&home);
            let mut shell: serde_json::Value =
                serde_json::from_slice(&fs::read(&shell_config).unwrap()).unwrap();
            shell["bar"]["layout"]["left"] = serde_json::json!([{
                "id": "kvn-tui",
                "type": "command",
                "exec": exec,
                "interval": 5,
                "tooltip": "kvn VPN client",
                "onClick": "omarchy-launch-kvn-tui"
            }]);
            fs::write(&shell_config, serde_json::to_vec(&shell).unwrap()).unwrap();

            assert_success(&run_installer(&root, &home, "n\n"));

            let shell: serde_json::Value =
                serde_json::from_slice(&fs::read(&shell_config).unwrap()).unwrap();
            assert_eq!(
                shell["bar"]["layout"],
                serde_json::json!({
                    "left": [],
                    "center": [],
                    "right": [
                        {"id": "omarchy.tray"},
                        {"id": "yarikov.omakvn"},
                        {"id": "omarchy.bluetooth"},
                        {"id": "omarchy.network"}
                    ]
                }),
                "{exec}"
            );
        }
    }

    #[test]
    fn omarchy_v4_installer_leaves_the_old_plugin_directory_in_place() {
        let (root, home) = installer_fixture(4);
        write_omarchy_v4_config(&home);
        let legacy_plugin = home.join(".config/omarchy/plugins/kvn.tui");
        fs::create_dir_all(&legacy_plugin).unwrap();
        let manifest = r#"{"id":"kvn.tui"}"#;
        fs::write(legacy_plugin.join("manifest.json"), manifest).unwrap();
        fs::write(legacy_plugin.join("Widget.qml"), "legacy").unwrap();

        assert_success(&run_installer(&root, &home, "\n"));

        assert!(
            home.join(".config/omarchy/plugins/yarikov.omakvn/.git")
                .is_dir()
        );
        assert_eq!(
            fs::read_to_string(legacy_plugin.join("manifest.json")).unwrap(),
            manifest
        );
        assert_eq!(
            fs::read_to_string(legacy_plugin.join("Widget.qml")).unwrap(),
            "legacy"
        );
    }

    #[test]
    fn omarchy_installer_rolls_back_when_the_plugin_install_fails() {
        let (root, home) = installer_fixture(4);
        write_omarchy_v4_config(&home);
        let plugin = home.join(".config/omarchy/plugins/kvn.tui");
        fs::create_dir_all(&plugin).unwrap();
        fs::write(plugin.join("manifest.json"), r#"{"id":"kvn.tui"}"#).unwrap();
        fs::write(plugin.join("Widget.qml"), "legacy").unwrap();
        write_executable(
            &root.path().join("bin/omarchy"),
            "#!/bin/bash\nif [[ ${1:-} == version ]]; then echo '4.0.0-1'; elif [[ ${1:-}:${2:-}:${3:-} == plugin:add:--help ]]; then exit 0; else exit 1; fi\n",
        );
        let shell_config = home.join(".config/omarchy/shell.json");
        let before = fs::read_to_string(&shell_config).unwrap();

        let output = run_installer(&root, &home, "\n");

        assert!(!output.status.success());
        assert_eq!(fs::read_to_string(&shell_config).unwrap(), before);
        assert!(!home.join(".config/omarchy/plugins/yarikov.omakvn").exists());
        assert!(!plugin.join(".git").exists());
        assert_eq!(
            fs::read_to_string(plugin.join("Widget.qml")).unwrap(),
            "legacy"
        );
    }

    #[test]
    fn omarchy_installer_fails_when_updating_the_plugin_fails() {
        let (root, home) = installer_fixture(4);
        fs::write(
            home.join(".gitconfig"),
            "[url \"ssh://mirror/\"]\n\tinsteadOf = https://github.com/\n",
        )
        .unwrap();
        write_omarchy_v4_config(&home);
        let plugin = home.join(".config/omarchy/plugins/yarikov.omakvn");
        fs::create_dir_all(&plugin).unwrap();
        assert_success(
            &ProcessCommand::new("git")
                .args(["-C", plugin.to_str().unwrap(), "init", "-q"])
                .output()
                .unwrap(),
        );
        assert_success(
            &ProcessCommand::new("git")
                .args([
                    "-C",
                    plugin.to_str().unwrap(),
                    "remote",
                    "add",
                    "origin",
                    "https://github.com/yarikov/omakvn.git",
                ])
                .output()
                .unwrap(),
        );
        write_executable(
            &root.path().join("bin/omarchy"),
            "#!/bin/bash\ncase \"${1:-}:${2:-}\" in version:) echo '4.0.0-1';; plugin:add) exit 0;; plugin:update) exit 1;; esac\n",
        );
        let shell_config = home.join(".config/omarchy/shell.json");
        let before = fs::read_to_string(&shell_config).unwrap();

        let output = run_installer(&root, &home, "\n");

        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("failed to update"),
            "stderr:\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(plugin.join(".git").is_dir());
        assert_eq!(fs::read_to_string(&shell_config).unwrap(), before);
    }

    #[test]
    fn omarchy_v4_failure_removes_new_desktop_entry() {
        let (root, home) = installer_fixture(4);
        write_omarchy_v4_config(&home);
        write_executable(
            &root.path().join("bin/hyprctl"),
            "#!/bin/bash\ncase ${1:-} in\nconfigerrors) marker=$HOME/.hypr-errors-seen; if [[ -e $marker ]]; then echo 'new error'; else touch $marker; fi;;\nreload) exit 0;;\nesac\n",
        );
        let desktop_entry = home.join(".local/share/applications/kvn.desktop");
        let app_icon = home.join(".local/share/icons/hicolor/scalable/apps/kvn-tui.svg");

        let output = run_installer(&root, &home, "n\n");

        assert!(!output.status.success());
        assert!(!desktop_entry.exists());
        assert!(!app_icon.exists());
    }

    #[test]
    fn omarchy_v4_failure_restores_existing_desktop_entry() {
        let (root, home) = installer_fixture(4);
        write_omarchy_v4_config(&home);
        let shell_config = home.join(".config/omarchy/shell.json");
        let original_shell = r#"{"version":1,"dock":{"pinned":["browser","kvn-tui","terminal"]}}"#;
        let shell_dotfile = home.join("dotfiles/shell.json");
        let link_target = Path::new("../../dotfiles/shell.json");
        fs::create_dir_all(shell_dotfile.parent().unwrap()).unwrap();
        fs::remove_file(&shell_config).unwrap();
        fs::write(&shell_dotfile, original_shell).unwrap();
        symlink(link_target, &shell_config).unwrap();
        let hypr_main = home.join(".config/hypr/hyprland.lua");
        let hypr_dotfile = home.join("dotfiles/hyprland.lua");
        fs::write(
            &hypr_main,
            format!("-- personal rules\n{LEGACY_WINDOW_RULE_BLOCK}"),
        )
        .unwrap();
        let original_rules = fs::read(&hypr_main).unwrap();
        fs::rename(&hypr_main, &hypr_dotfile).unwrap();
        symlink(&hypr_dotfile, &hypr_main).unwrap();
        let bindings = home.join(".config/hypr/bindings.lua");
        let bindings_dotfile = home.join("dotfiles/bindings.lua");
        let original_bindings = fs::read(&bindings).unwrap();
        fs::rename(&bindings, &bindings_dotfile).unwrap();
        symlink(&bindings_dotfile, &bindings).unwrap();
        write_executable(
            &root.path().join("bin/hyprctl"),
            "#!/bin/bash\ncase ${1:-} in\nconfigerrors) marker=$HOME/.hypr-errors-seen; if [[ -e $marker ]]; then echo 'new error'; else touch $marker; fi;;\nreload) exit 0;;\nesac\n",
        );
        let desktop_entry = home.join(".local/share/applications/kvn.desktop");
        let legacy_desktop_entry = home.join(".local/share/applications/kvn-tui.desktop");
        let app_icon = home.join(".local/share/icons/hicolor/scalable/apps/kvn-tui.svg");
        fs::create_dir_all(desktop_entry.parent().unwrap()).unwrap();
        fs::create_dir_all(app_icon.parent().unwrap()).unwrap();
        let original = "[Desktop Entry]\nName=Personal kvn\n";
        let legacy_original = "[Desktop Entry]\nName=Personal kvn-tui\n";
        let original_icon = "<svg>personal</svg>\n";
        fs::write(&desktop_entry, original).unwrap();
        fs::write(&legacy_desktop_entry, legacy_original).unwrap();
        fs::write(&app_icon, original_icon).unwrap();

        let output = run_installer(&root, &home, "y\n\n");

        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("Hyprland reported new config errors")
        );
        assert_eq!(fs::read_link(shell_config).unwrap(), link_target);
        assert_eq!(fs::read_to_string(shell_dotfile).unwrap(), original_shell);
        assert_eq!(fs::read_link(hypr_main).unwrap(), hypr_dotfile);
        assert_eq!(fs::read(hypr_dotfile).unwrap(), original_rules);
        assert_eq!(fs::read_link(bindings).unwrap(), bindings_dotfile);
        assert_eq!(fs::read(bindings_dotfile).unwrap(), original_bindings);
        assert_eq!(fs::read_to_string(desktop_entry).unwrap(), original);
        assert_eq!(
            fs::read_to_string(legacy_desktop_entry).unwrap(),
            legacy_original
        );
        assert_eq!(fs::read_to_string(app_icon).unwrap(), original_icon);
    }

    #[test]
    fn omarchy_invalid_linked_shell_config_leaves_no_temporary_copy() {
        let (root, home) = installer_fixture(4);
        write_omarchy_v4_config(&home);
        let shell_config = home.join(".config/omarchy/shell.json");
        let dotfiles = home.join("dotfiles");
        let dotfile = dotfiles.join("shell.json");
        let original = r#"{"version":2,"dock":{"pinned":["kvn-tui"]}}"#;
        fs::create_dir_all(&dotfiles).unwrap();
        fs::write(&dotfile, original).unwrap();
        fs::remove_file(&shell_config).unwrap();
        symlink(&dotfile, &shell_config).unwrap();

        let output = run_installer(&root, &home, "n\n");

        assert!(!output.status.success());
        assert_eq!(fs::read_link(shell_config).unwrap(), dotfile);
        assert_eq!(fs::read_to_string(&dotfile).unwrap(), original);
        let remaining: Vec<_> = fs::read_dir(dotfiles)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        assert_eq!(remaining, vec![dotfile]);
    }

    #[test]
    fn omarchy_installer_keeps_only_five_backups_per_changed_file() {
        let (root, home) = installer_fixture(4);
        let shell_config = home.join(".config/omarchy/shell.json");
        write_omarchy_v4_config(&home);
        let legacy = shell_config.with_file_name("shell.json.bak.before-kvn-tui");
        fs::write(&legacy, "legacy backup").unwrap();
        let older = shell_config.with_file_name("shell.json.bak.before-kvn.20000101000000");
        let newer = shell_config.with_file_name("shell.json.bak.before-kvn-tui.20000102000000");
        fs::write(&older, "older").unwrap();
        fs::write(&newer, "newer").unwrap();

        assert_success(&run_installer(&root, &home, "y\n\n"));
        assert!(legacy.is_file());
        assert_eq!(backup_files(&shell_config).len(), 4);

        for revision in 1..=5 {
            let mut shell: serde_json::Value =
                serde_json::from_slice(&fs::read(&shell_config).unwrap()).unwrap();
            shell["test_revision"] = revision.into();
            fs::write(&shell_config, serde_json::to_vec_pretty(&shell).unwrap()).unwrap();
            assert_success(&run_installer(&root, &home, ""));
            if revision == 3 {
                assert!(!older.exists());
                assert!(newer.exists());
            }
        }

        let backups = backup_files(&shell_config);
        assert_eq!(backups.len(), 5);
        assert!(!legacy.exists());
        let contents = backups
            .iter()
            .map(|path| fs::read_to_string(path).unwrap())
            .collect::<Vec<_>>();
        for revision in 1..=5 {
            assert!(
                contents
                    .iter()
                    .any(|content| content.contains(&format!("\"test_revision\": {revision}")))
            );
        }
    }

    #[test]
    fn omarchy_removal_reverts_setup_and_removes_the_legacy_window_rule() {
        let (root, home) = installer_fixture(4);
        write_omarchy_v4_config(&home);
        let shell_config = home.join(".config/omarchy/shell.json");
        let hypr = home.join(".config/hypr");
        let hypr_main = hypr.join("hyprland.lua");
        let bindings = hypr.join("bindings.lua");
        let dotfiles = home.join("dotfiles");
        let hypr_dotfile = dotfiles.join("hyprland.lua");
        let bindings_dotfile = dotfiles.join("bindings.lua");
        fs::create_dir(&dotfiles).unwrap();
        fs::rename(&hypr_main, &hypr_dotfile).unwrap();
        symlink(&hypr_dotfile, &hypr_main).unwrap();
        fs::rename(&bindings, &bindings_dotfile).unwrap();
        symlink(&bindings_dotfile, &bindings).unwrap();
        assert_success(&run_installer(&root, &home, "y\n\n"));
        fs::write(
            &hypr_dotfile,
            format!("-- personal rules\n{LEGACY_WINDOW_RULE_BLOCK}"),
        )
        .unwrap();
        fs::create_dir_all(home.join(".local/bin")).unwrap();
        fs::write(
            home.join(".local/bin/omarchy-launch-kvn-tui"),
            "#!/bin/bash\n",
        )
        .unwrap();
        fs::write(
            home.join(".local/share/applications/kvn-tui.desktop"),
            "[Desktop Entry]\nName=Old kvn-tui\n",
        )
        .unwrap();

        let installed_rules = fs::read(&hypr_dotfile).unwrap();
        let installed_bindings = fs::read(&bindings_dotfile).unwrap();
        for (file_mode, directory_mode, warning) in [
            (0o000, 0o755, "cannot read the Hyprland config"),
            (0o644, 0o600, "cannot read the Hyprland config"),
            (0o444, 0o755, "target file is read-only"),
            (0o644, 0o555, "target directory is read-only"),
        ] {
            for dotfile in [&hypr_dotfile, &bindings_dotfile] {
                fs::set_permissions(dotfile, fs::Permissions::from_mode(file_mode)).unwrap();
            }
            fs::set_permissions(&dotfiles, fs::Permissions::from_mode(directory_mode)).unwrap();
            let output = run_omarchy_removal(&root, &home);
            fs::set_permissions(&dotfiles, fs::Permissions::from_mode(0o755)).unwrap();
            for dotfile in [&hypr_dotfile, &bindings_dotfile] {
                fs::set_permissions(dotfile, fs::Permissions::from_mode(0o644)).unwrap();
            }
            assert_success(&output);
            let stderr = String::from_utf8_lossy(&output.stderr);
            for config in [&hypr_main, &bindings] {
                assert!(
                    stderr.lines().any(|line| {
                        line.starts_with("Warning:")
                            && line.contains(warning)
                            && line.contains(&config.display().to_string())
                    }),
                    "{stderr}"
                );
            }
            assert!(
                !String::from_utf8_lossy(&output.stdout)
                    .contains("No kvn Omarchy integration found.")
            );
            assert_eq!(fs::read(&hypr_dotfile).unwrap(), installed_rules);
            assert_eq!(fs::read(&bindings_dotfile).unwrap(), installed_bindings);
        }

        let shell: serde_json::Value =
            serde_json::from_slice(&fs::read(&shell_config).unwrap()).unwrap();
        assert_eq!(
            shell["bar"]["layout"]["right"],
            serde_json::json!([
                {"id": "omarchy.tray"},
                {"id": "omarchy.bluetooth"},
                {"id": "omarchy.network"}
            ])
        );
        for path in [
            ".config/omarchy/plugins/yarikov.omakvn",
            ".local/bin/omarchy-launch-kvn-tui",
            ".local/share/applications/kvn.desktop",
            ".local/share/applications/kvn-tui.desktop",
            ".local/share/icons/hicolor/scalable/apps/kvn-tui.svg",
        ] {
            assert!(
                !home.join(path).exists() && !home.join(path).is_symlink(),
                "{path} was not removed"
            );
        }

        let shell_before = fs::read(&shell_config).unwrap();
        assert_success(&run_omarchy_removal(&root, &home));
        assert_eq!(fs::read(&shell_config).unwrap(), shell_before);
        assert_eq!(fs::read_link(hypr_main).unwrap(), hypr_dotfile);
        assert_eq!(fs::read_link(bindings).unwrap(), bindings_dotfile);
        assert_eq!(
            fs::read_to_string(hypr_dotfile).unwrap(),
            "-- personal rules\n"
        );
        assert_eq!(
            fs::read_to_string(bindings_dotfile).unwrap(),
            "-- personal bindings\n"
        );
    }

    #[test]
    fn omarchy_removal_cleans_up_legacy_bar_entries() {
        let (root, home) = installer_fixture(4);
        write_omarchy_v4_config(&home);
        let shell_config = home.join(".config/omarchy/shell.json");
        let shell = serde_json::json!({
            "version": 1,
            "bar": { "layout": {
                "left": [{"id": "kvn-tui", "type": "command", "exec": "kvn-tui --waybar-status"}],
                "center": [{"id": "kvn-tui", "type": "command", "exec": "kvn --waybar-status"}],
                "right": ["kvn.tui", {"id": "omarchy.network"}]
            }}
        });
        fs::write(&shell_config, serde_json::to_vec(&shell).unwrap()).unwrap();

        assert_success(&run_omarchy_removal(&root, &home));

        let shell: serde_json::Value =
            serde_json::from_slice(&fs::read(&shell_config).unwrap()).unwrap();
        assert_eq!(
            shell["bar"]["layout"],
            serde_json::json!({
                "left": [], "center": [], "right": [{"id": "omarchy.network"}]
            })
        );
    }

    #[test]
    fn omarchy_removal_without_an_integration_reloads_nothing() {
        let (root, home) = installer_fixture(4);
        write_omarchy_v4_config(&home);
        let calls = root.path().join("calls");
        for tool in ["hyprctl", "omarchy-shell"] {
            write_executable(
                &root.path().join("bin").join(tool),
                &format!("#!/bin/bash\necho {tool} >>'{}'\n", calls.display()),
            );
        }

        let output = run_omarchy_removal(&root, &home);

        assert_success(&output);
        assert!(!calls.exists());
        assert!(
            String::from_utf8_lossy(&output.stdout).contains("No kvn Omarchy integration found.")
        );
    }

    #[test]
    fn omarchy_removal_fails_on_an_unreadable_shell_config() {
        let (root, home) = installer_fixture(4);
        write_omarchy_v4_config(&home);
        let shell_config = home.join(".config/omarchy/shell.json");
        fs::write(&shell_config, "{\"version\":1,\"bar\":").unwrap();

        let output = run_omarchy_removal(&root, &home);

        assert!(!output.status.success());
        assert_eq!(
            fs::read_to_string(&shell_config).unwrap(),
            "{\"version\":1,\"bar\":"
        );
        assert!(String::from_utf8_lossy(&output.stderr).contains("could not read"));
    }

    #[test]
    fn omarchy_removal_keeps_lua_files_with_unpaired_markers_intact() {
        let (root, home) = installer_fixture(4);
        write_omarchy_v4_config(&home);
        let bindings = home.join(".config/hypr/bindings.lua");
        let original = "-- personal bindings\n\
            \n\
            -- kvn-tui keybinding: begin\n\
            o.bind(\"SUPER + CTRL + K\", \"kvn VPN client\", \"omarchy-launch-kvn-tui\")\n\
            -- kvn-tui keybinding: end\n\
            -- kvn-tui keybinding: begin\n\
            o.bind(\"SUPER + V\", \"clipboard\", \"clipse\")\n\
            -- personal code after the broken block\n";
        for malformed in [
            original,
            "-- kvn-tui keybinding: begin\n-- personal code\n-- kvn keybinding: end\n",
        ] {
            fs::write(&bindings, malformed).unwrap();
            let output = run_omarchy_removal(&root, &home);
            assert_success(&output);
            assert_eq!(fs::read_to_string(&bindings).unwrap(), malformed);
            assert!(
                String::from_utf8_lossy(&output.stderr).contains("unpaired kvn keybinding markers")
            );
        }
    }

    #[test]
    fn omarchy_removal_deletes_only_an_omakvn_checkout_when_plugin_remove_fails() {
        let (root, home) = installer_fixture(4);
        write_omarchy_v4_config(&home);
        assert_success(&run_installer(&root, &home, "n\n"));
        fs::write(home.join("plugin-remove-fails"), "").unwrap();
        let plugin = home.join(".config/omarchy/plugins/yarikov.omakvn");
        let git = |args: &[&str]| {
            assert!(
                ProcessCommand::new("git")
                    .arg("-C")
                    .arg(&plugin)
                    .args(args)
                    .status()
                    .unwrap()
                    .success()
            );
        };

        git(&[
            "remote",
            "set-url",
            "origin",
            "https://example.com/fork.git",
        ]);
        let output = run_omarchy_removal(&root, &home);
        assert_success(&output);
        assert!(plugin.is_dir());
        assert!(String::from_utf8_lossy(&output.stderr).contains("remove it manually"));

        git(&[
            "remote",
            "set-url",
            "origin",
            "https://github.com/yarikov/omakvn.git",
        ]);
        assert_success(&run_omarchy_removal(&root, &home));
        assert!(!plugin.exists());
    }

    #[test]
    fn clean_omarchy_removes_only_backups() {
        let (root, home) = installer_fixture(4);
        let omarchy = home.join(".config/omarchy");
        write_omarchy_v4_config(&home);
        let legacy = omarchy.join("shell.json.bak.before-kvn-tui");
        let timestamped = omarchy.join("shell.json.bak.before-kvn.20260821143012");
        let unrelated = omarchy.join("shell.json.bak.before-kvn-tui.notes");
        fs::write(&legacy, "legacy").unwrap();
        fs::write(&timestamped, "timestamped").unwrap();
        fs::write(&unrelated, "keep").unwrap();
        let bin_dir = home.join(".local/bin");
        fs::create_dir_all(&bin_dir).unwrap();
        let launcher_backup =
            bin_dir.join("omarchy-launch-kvn-tui.bak.before-kvn-tui.20260821143012");
        fs::write(&launcher_backup, "backup").unwrap();
        let applications = home.join(".local/share/applications");
        fs::create_dir_all(&applications).unwrap();
        let desktops = ["kvn.desktop", "kvn-tui.desktop"].map(|name| {
            let entry = applications.join(name);
            let backup = applications.join(format!("{name}.bak.before-kvn-tui.20260821143012"));
            fs::write(&entry, "active").unwrap();
            fs::write(&backup, "backup").unwrap();
            (entry, backup)
        });
        let app_icon = home.join(".local/share/icons/hicolor/scalable/apps/kvn-tui.svg");
        fs::create_dir_all(app_icon.parent().unwrap()).unwrap();
        fs::write(&app_icon, "active").unwrap();
        let icon_backup = app_icon.with_file_name("kvn-tui.svg.bak.before-kvn-tui.20260821143012");
        fs::write(&icon_backup, "backup").unwrap();
        let plugin = omarchy.join("plugins/yarikov.omakvn");
        fs::create_dir_all(&plugin).unwrap();
        fs::write(plugin.join("manifest.json"), "{}").unwrap();
        let legacy_plugin = omarchy.join("plugins/kvn.tui");
        fs::create_dir_all(&legacy_plugin).unwrap();
        fs::write(legacy_plugin.join("manifest.json"), "{}").unwrap();

        let shell_config = omarchy.join("shell.json");
        let mut shell: serde_json::Value =
            serde_json::from_slice(&fs::read(&shell_config).unwrap()).unwrap();
        shell["bar"]["layout"]["right"]
            .as_array_mut()
            .unwrap()
            .insert(0, serde_json::json!({"id": "yarikov.omakvn"}));
        shell["bar"]["layout"]["right"]
            .as_array_mut()
            .unwrap()
            .insert(0, serde_json::json!({"id": "kvn.tui"}));
        fs::write(&shell_config, serde_json::to_vec_pretty(&shell).unwrap()).unwrap();

        assert_success(&run_omarchy_cleanup(&root, &home));

        assert!(!legacy.exists());
        assert!(!timestamped.exists());
        assert!(unrelated.exists());
        assert!(!launcher_backup.exists());
        for (entry, backup) in desktops {
            assert!(entry.exists());
            assert!(!backup.exists());
        }
        assert!(app_icon.exists());
        assert!(!icon_backup.exists());
        assert!(plugin.exists(), "bar plugin directory should be preserved");
        assert!(
            legacy_plugin.exists(),
            "legacy bar plugin directory should be preserved"
        );
        let shell: serde_json::Value =
            serde_json::from_slice(&fs::read(shell_config).unwrap()).unwrap();
        assert!(
            shell["bar"]["layout"]["right"]
                .as_array()
                .unwrap()
                .iter()
                .any(|entry| entry["id"] == "yarikov.omakvn")
        );
        assert!(
            shell["bar"]["layout"]["right"]
                .as_array()
                .unwrap()
                .iter()
                .any(|entry| entry["id"] == "kvn.tui")
        );
    }

    #[test]
    fn omarchy_v4_installer_accepts_custom_keybinding() {
        let (root, home) = installer_fixture(4);
        write_omarchy_v4_config(&home);

        assert_success(&run_installer(&root, &home, "y\nSUPER SHIFT, V\n"));

        let bindings = fs::read_to_string(home.join(".config/hypr/bindings.lua")).unwrap();
        assert!(bindings.contains(r#"hl.unbind("SUPER + SHIFT + V")"#));
        assert!(bindings.contains(r#"o.bind("SUPER + SHIFT + V", "kvn VPN client", [=["#));
        assert!(!bindings.contains("SUPER + CTRL + K"));
    }

    #[test]
    fn omarchy_installer_rejects_omarchy_three() {
        let (root, home) = installer_fixture(3);
        write_omarchy_v4_config(&home);
        let shell_config = home.join(".config/omarchy/shell.json");
        let before = fs::read_to_string(&shell_config).unwrap();

        let output = run_installer(&root, &home, "\n");

        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("Omarchy 4 or newer is required"),
            "stderr:\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(fs::read_to_string(&shell_config).unwrap(), before);
    }
}
