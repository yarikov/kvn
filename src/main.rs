#![warn(unsafe_code)]
#![cfg_attr(test, allow(unsafe_code))]

mod app;
mod atomic_write;
mod cli;
mod config;
mod daemon;
mod doctor;
mod geo;
mod http;
mod integration_files;
mod ipc;
mod net;
mod omarchy;
mod onboarding;
mod paths;
mod redaction;
mod route_plan;
mod runtime_lock;
mod services;
mod singbox;
mod support_prompt;
mod systemd;
mod tui_client;
mod ui;

#[cfg(test)]
mod test_helpers;

use anyhow::{Context, Result};
use clap::Parser;
use tracing::Subscriber;
use tracing_subscriber::{
    EnvFilter, filter::filter_fn, layer::SubscriberExt, util::SubscriberInitExt,
};

use crate::paths::ensure_config_dirs;

fn main() -> Result<()> {
    let args = std::env::args_os().collect::<Vec<_>>();
    cli::warn_if_legacy_invocation(&args);
    let cli = cli::Cli::parse_from(args);

    if let Some(result) = cli::try_run_from_parsed(&cli) {
        return result;
    }

    if cli.daemon {
        initialize_logging()?;
        daemon::start()?;
    } else {
        initialize_logging()?;
        if !ipc::is_daemon_running() {
            start_daemon()?;
            if !ipc::wait_for_daemon(std::time::Duration::from_millis(2000)) {
                anyhow::bail!("daemon failed to start within 2s");
            }
        }
        tui_client::run()?;
    }

    Ok(())
}

fn initialize_logging() -> Result<()> {
    ensure_config_dirs()?;
    // NOTE: read-only on purpose: an older daemon may still be serving the active
    // VPN from this profiles.json while a newer client starts.
    let cfg = crate::config::load_config_read_only().config;
    let (subscriber, invalid_level) = logging_subscriber(&cfg.settings.logs.level);
    subscriber.init();
    if let Some(invalid) = invalid_level {
        tracing::warn!(
            "settings.logs.level={:?} is not one of trace/debug/info/warn/error; using info",
            invalid
        );
    }
    Ok(())
}

fn logging_subscriber(configured_level: &str) -> (impl Subscriber + Send + Sync, Option<&str>) {
    let (filter, invalid_level) = match EnvFilter::try_from_default_env() {
        Ok(filter) => (filter, None),
        Err(_) => {
            let normalized = crate::config::profile::normalized_log_level(configured_level);
            let invalid_level = (normalized != configured_level).then_some(configured_level);
            (EnvFilter::new(normalized), invalid_level)
        }
    };
    let subscriber = tracing_subscriber::registry()
        .with(filter_fn(|metadata| {
            let target = metadata.target();
            target != "notify" && !target.starts_with("notify::")
        }))
        .with(filter)
        .with(tracing_subscriber::fmt::layer().without_time());
    (subscriber, invalid_level)
}

pub(crate) fn start_daemon() -> Result<()> {
    use std::process::{Command, Stdio};

    let systemd_status = Command::new("systemctl")
        .args(["--user", "start", crate::systemd::DAEMON_UNIT])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();

    if matches!(systemd_status, Ok(status) if status.success()) {
        return Ok(());
    }

    spawn_daemon_process()
}

pub(crate) fn start_current_daemon() -> Result<()> {
    let current = std::env::current_exe().context("Failed to determine current executable path")?;
    if paths_refer_to_same_file(&current, std::path::Path::new("/usr/bin/kvn")) {
        start_daemon()
    } else {
        spawn_daemon_process()
    }
}

fn paths_refer_to_same_file(left: &std::path::Path, right: &std::path::Path) -> bool {
    match (left.canonicalize(), right.canonicalize()) {
        (Ok(left), Ok(right)) => left == right,
        _ => left == right,
    }
}

fn spawn_daemon_process() -> Result<()> {
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    let exe = std::env::current_exe().context("Failed to determine current executable path")?;
    Command::new(exe)
        .arg("--daemon")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .context("Failed to spawn daemon process")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use tracing::{Level, event_enabled, subscriber::with_default};

    use super::{logging_subscriber, paths_refer_to_same_file};
    use crate::test_helpers::{ENV_LOCK, EnvVarGuard};

    #[test]
    fn logging_subscriber_suppresses_notify_targets() {
        let _lock = ENV_LOCK.lock().unwrap();
        let _env = EnvVarGuard::set("RUST_LOG", "trace,notify::inotify=trace");
        let (subscriber, _) = logging_subscriber("info");
        with_default(subscriber, || {
            assert!(!event_enabled!(target: "notify", Level::ERROR));
            assert!(!event_enabled!(target: "notify::inotify", Level::TRACE));
            assert!(event_enabled!(target: "notify_types", Level::TRACE));
            assert!(event_enabled!(target: "kvn", Level::ERROR));
        });
    }

    #[test]
    fn executable_path_comparison_handles_identical_missing_paths() {
        let path = Path::new("/definitely/missing/kvn-tui");
        assert!(paths_refer_to_same_file(path, path));
        assert!(!paths_refer_to_same_file(
            path,
            Path::new("/another/missing/kvn-tui")
        ));
    }

    #[test]
    fn logging_subscriber_accepts_five_config_levels() {
        let _lock = ENV_LOCK.lock().unwrap();
        let _env = EnvVarGuard::remove("RUST_LOG");
        for level in ["trace", "debug", "info", "warn", "error"] {
            let (_, invalid_level) = logging_subscriber(level);
            assert!(invalid_level.is_none(), "level {level} should be accepted");
        }
    }

    #[test]
    fn logging_subscriber_falls_back_to_info_for_invalid_levels() {
        let _lock = ENV_LOCK.lock().unwrap();
        let _env = EnvVarGuard::remove("RUST_LOG");
        for level in ["verbose", "", "INFO ", "kvn_tui=debug"] {
            let (subscriber, invalid_level) = logging_subscriber(level);
            assert_eq!(invalid_level, Some(level));
            with_default(subscriber, || {
                assert!(event_enabled!(target: "kvn", Level::INFO));
                assert!(!event_enabled!(target: "kvn", Level::DEBUG));
            });
        }
    }

    #[test]
    fn logging_subscriber_prefers_rust_log_over_config() {
        let _lock = ENV_LOCK.lock().unwrap();
        let _env = EnvVarGuard::set("RUST_LOG", "warn");
        let (subscriber, invalid_level) = logging_subscriber("debug");
        assert!(invalid_level.is_none());
        with_default(subscriber, || {
            assert!(event_enabled!(target: "kvn", Level::WARN));
            assert!(!event_enabled!(target: "kvn", Level::DEBUG));
        });
    }
}
