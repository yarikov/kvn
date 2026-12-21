use crate::app::model::{AppState, Model};
use crate::singbox::process_handle::{STOP_GRACE_PERIOD, signal_process};
use anyhow::{Context, Result};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::time::{Duration, Instant};

pub fn write_state(model: &Model) {
    let state = build_state(model);
    if let Err(e) =
        crate::paths::ensure_state_json_path().and_then(|path| write_state_to(&state, &path))
    {
        tracing::warn!("state write failed: {e:#}");
    }
}

fn build_state(model: &Model) -> AppState {
    AppState {
        connected: model.connection == crate::app::model::ConnectionState::Connected,
        profile_name: model.active_profile_id.and_then(|id| {
            model
                .config
                .profiles
                .iter()
                .find(|p| p.id == id)
                .map(|p| p.name.clone())
        }),
        active_profile_id: model.active_profile_id.map(|id| id.to_string()),
        singbox_pid: model.singbox_pid,
    }
}

pub fn clear_state() {
    if let Err(e) = crate::paths::ensure_state_json_path()
        .and_then(|path| write_state_to(&AppState::default(), &path))
    {
        tracing::warn!("state clear failed: {e:#}");
    }
}

// TODO: drop the legacy state.json fallback once upgrades from releases that
// wrote ~/.config/kvn-tui/state.json are no longer supported.
pub(crate) fn legacy_state_at(path: &Path) -> Option<AppState> {
    if !path.symlink_metadata().ok()?.is_file() {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    let state: AppState = serde_json::from_slice(&bytes).ok()?;
    let json: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    (serde_json::to_value(&state).ok()? == json).then_some(state)
}

fn write_state_to(state: &AppState, path: impl AsRef<std::path::Path>) -> Result<()> {
    let json = serde_json::to_string_pretty(state).expect("AppState serialization is infallible");
    crate::atomic_write::write(path.as_ref(), json.as_bytes())
}

fn read_state_from(path: impl AsRef<std::path::Path>) -> AppState {
    std::fs::read_to_string(path.as_ref())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn read_state() -> AppState {
    match crate::paths::state_json_path() {
        Ok(path) if path.exists() => read_state_from(&path),
        _ => crate::paths::legacy_state_json_path()
            .and_then(|path| legacy_state_at(&path))
            .unwrap_or_default(),
    }
}

pub fn cleanup_stale_session() -> Result<Option<u32>> {
    let state = read_state();
    let Some(pid) = state.singbox_pid else {
        return Ok(None);
    };
    if !is_singbox_alive(pid) {
        return Ok(None);
    }

    let proc_dir = std::path::PathBuf::from(format!("/proc/{pid}"));
    let owner = match std::fs::metadata(&proc_dir) {
        Ok(metadata) => metadata.uid(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(e).with_context(|| format!("Failed to inspect stale sing-box PID {pid}"));
        }
    };
    #[allow(unsafe_code)]
    let current_uid = unsafe { libc::getuid() };
    anyhow::ensure!(
        owner == current_uid,
        "Refusing to stop stale sing-box PID {pid}: owned by UID {owner}, current UID is {current_uid}"
    );

    signal_process(pid, libc::SIGTERM)?;
    if wait_until_stopped(pid, STOP_GRACE_PERIOD) {
        return Ok(Some(pid));
    }

    anyhow::ensure!(
        is_singbox_alive(pid),
        "Stale sing-box PID {pid} changed identity while stopping"
    );
    signal_process(pid, libc::SIGKILL)?;
    anyhow::ensure!(
        wait_until_stopped(pid, Duration::from_secs(1)),
        "Stale sing-box PID {pid} did not stop"
    );
    Ok(Some(pid))
}

fn wait_until_stopped(pid: u32, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if !is_singbox_alive(pid) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    !is_singbox_alive(pid)
}

pub fn print_status() {
    print_waybar_from_state(&displayed_state(read_state()));
}

fn displayed_state(state: AppState) -> AppState {
    if state.connected && !state.singbox_pid.is_some_and(is_singbox_alive) {
        return AppState::default();
    }
    state
}

pub fn is_singbox_alive(pid: u32) -> bool {
    let comm = std::path::PathBuf::from(format!("/proc/{pid}/comm"));
    let named_singbox = std::fs::read_to_string(&comm)
        .map(|name| name.trim() == "sing-box")
        .unwrap_or(false);
    if !named_singbox {
        return false;
    }

    let status = std::path::PathBuf::from(format!("/proc/{pid}/status"));
    std::fs::read_to_string(status)
        .map(|contents| {
            !contents
                .lines()
                .find(|line| line.starts_with("State:"))
                .is_some_and(|line| line.split_whitespace().nth(1) == Some("Z"))
        })
        .unwrap_or(false)
}

fn format_waybar(state: &AppState) -> String {
    let (icon, tooltip, class) = if state.connected {
        let name = state.profile_name.as_deref().unwrap_or("unknown");
        ("󰦝", format!("Connected: {}", name), "connected")
    } else {
        ("󰦜", "Disconnected".to_string(), "disconnected")
    };

    serde_json::json!({
        "text": icon,
        "tooltip": tooltip,
        "class": class
    })
    .to_string()
}

fn print_waybar_from_state(state: &AppState) {
    println!("{}", format_waybar(state));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::model::AppState;
    use std::io::{BufRead, BufReader};
    use std::os::unix::process::ExitStatusExt;
    use std::process::{Command, Stdio};

    #[test]
    fn clear_state_writes_disconnected() {
        let temp = tempfile::NamedTempFile::new().unwrap();
        let connected = AppState {
            connected: true,
            profile_name: Some("Alpha".to_string()),
            active_profile_id: Some("550e8400-e29b-41d4-a716-446655440000".to_string()),
            singbox_pid: Some(1234),
        };
        let _ = write_state_to(&connected, temp.path());

        let _ = write_state_to(
            &AppState {
                connected: false,
                profile_name: None,
                active_profile_id: None,
                singbox_pid: None,
            },
            temp.path(),
        );

        let read = read_state_from(temp.path());
        assert!(!read.connected);
        assert!(read.profile_name.is_none());
        assert!(read.active_profile_id.is_none());
    }

    #[test]
    fn write_state_to_creates_valid_json() {
        let state = AppState {
            connected: true,
            profile_name: Some("Test Profile".to_string()),
            active_profile_id: Some("550e8400-e29b-41d4-a716-446655440000".to_string()),
            singbox_pid: Some(1234),
        };
        let temp = tempfile::NamedTempFile::new().unwrap();
        let _ = write_state_to(&state, temp.path());

        let read = read_state_from(temp.path());
        assert!(read.connected);
        assert_eq!(read.profile_name, Some("Test Profile".to_string()));
        assert_eq!(
            read.active_profile_id,
            Some("550e8400-e29b-41d4-a716-446655440000".to_string())
        );
    }

    #[test]
    fn read_state_from_returns_default_when_missing() {
        let temp = tempfile::TempDir::new().unwrap();
        let missing = temp.path().join("nonexistent.json");
        let state = read_state_from(&missing);
        assert!(!state.connected);
        assert!(state.profile_name.is_none());
        assert!(state.active_profile_id.is_none());
    }

    #[test]
    fn is_singbox_alive_false_for_nonexistent_pid() {
        assert!(!is_singbox_alive(999_999));
    }

    #[test]
    fn is_singbox_alive_false_for_systemd() {
        assert!(!is_singbox_alive(1));
    }

    #[test]
    fn cleanup_stale_session_stops_owned_singbox_process() {
        let _guard = crate::test_helpers::ENV_LOCK.lock().unwrap();
        let config = tempfile::tempdir().unwrap();
        let _config = crate::test_helpers::EnvVarGuard::set("XDG_CONFIG_HOME", config.path());
        let _runtime = crate::test_helpers::EnvVarGuard::set("XDG_RUNTIME_DIR", config.path());

        let mut child = Command::new("/bin/sh")
            .args([
                "-c",
                "printf sing-box > /proc/self/comm && echo ready && read -r line",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let mut ready = String::new();
        stdout.read_line(&mut ready).unwrap();
        assert_eq!(ready, "ready\n");
        let pid = child.id();
        write_state_to(
            &AppState {
                connected: true,
                profile_name: Some("Stale".into()),
                active_profile_id: Some("550e8400-e29b-41d4-a716-446655440000".to_string()),
                singbox_pid: Some(pid),
            },
            crate::paths::ensure_state_json_path().unwrap(),
        )
        .unwrap();

        let stopped = cleanup_stale_session();
        let status = child.wait().unwrap();
        assert_eq!(stopped.unwrap(), Some(pid));
        assert_eq!(status.signal(), Some(libc::SIGTERM));
        assert!(!is_singbox_alive(pid));
    }

    #[test]
    fn a_connected_state_without_a_live_singbox_is_shown_disconnected() {
        let stale = AppState {
            connected: true,
            profile_name: Some("Stale".to_string()),
            active_profile_id: Some("550e8400-e29b-41d4-a716-446655440000".to_string()),
            singbox_pid: Some(999_999),
        };

        let shown = displayed_state(stale);

        assert!(!shown.connected);
        assert!(shown.profile_name.is_none());
        assert!(shown.singbox_pid.is_none());
    }

    #[test]
    fn the_legacy_state_file_is_read_until_cleared() {
        let _guard = crate::test_helpers::ENV_LOCK.lock().unwrap();
        let config = tempfile::tempdir().unwrap();
        let runtime = tempfile::tempdir().unwrap();
        let _config = crate::test_helpers::EnvVarGuard::set("XDG_CONFIG_HOME", config.path());
        let _runtime = crate::test_helpers::EnvVarGuard::set("XDG_RUNTIME_DIR", runtime.path());
        let legacy = crate::paths::legacy_state_json_path().unwrap();
        std::fs::create_dir_all(legacy.parent().unwrap()).unwrap();
        write_state_to(
            &AppState {
                singbox_pid: Some(4321),
                ..AppState::default()
            },
            &legacy,
        )
        .unwrap();

        assert_eq!(read_state().singbox_pid, Some(4321));
        let personal = crate::paths::config_dir().unwrap().join("state.json");
        std::fs::create_dir_all(personal.parent().unwrap()).unwrap();
        write_state_to(&AppState::default(), &personal).unwrap();
        let original = std::fs::read(&personal).unwrap();
        crate::paths::migration::Migration::inspect()
            .unwrap()
            .unwrap()
            .apply(config.path())
            .unwrap();
        assert!(!legacy.exists());
        assert_eq!(read_state().singbox_pid, Some(4321));

        clear_state();

        assert_eq!(std::fs::read(&personal).unwrap(), original);
        assert!(crate::paths::state_json_path().unwrap().exists());
        assert_eq!(read_state().singbox_pid, None);
    }

    #[test]
    fn build_state_connected() {
        use crate::app::model::{ConnectionState, Model};
        use crate::config::profile::{Config, Profile};
        let mut model = Model::test_new(Config::default());
        model.connection = ConnectionState::Connected;
        let profile = Profile::new_vless(
            "Test".to_string(),
            "1.1.1.1".to_string(),
            443,
            "u".to_string(),
        );
        let id = profile.id;
        model.config.profiles.push(profile);
        model.active_profile_id = Some(id);
        model.singbox_pid = Some(1234);

        let state = build_state(&model);
        assert!(state.connected);
        assert_eq!(state.profile_name, Some("Test".to_string()));
        assert_eq!(state.active_profile_id, Some(id.to_string()));
        assert_eq!(state.singbox_pid, Some(1234));
    }

    #[test]
    fn build_state_idle() {
        use crate::app::model::Model;
        use crate::config::profile::Config;
        let model = Model::test_new(Config::default());
        let state = build_state(&model);
        assert!(!state.connected);
        assert!(state.profile_name.is_none());
        assert!(state.active_profile_id.is_none());
        assert!(state.singbox_pid.is_none());
    }

    #[test]
    fn print_waybar_from_state_outputs_json() {
        let state = AppState {
            connected: true,
            profile_name: Some("Alpha".to_string()),
            active_profile_id: None,
            singbox_pid: None,
        };
        print_waybar_from_state(&state);

        let state = AppState {
            connected: false,
            profile_name: None,
            active_profile_id: None,
            singbox_pid: None,
        };
        print_waybar_from_state(&state);
    }

    #[test]
    fn format_waybar_connected() {
        let state = AppState {
            connected: true,
            profile_name: Some("Alpha".to_string()),
            active_profile_id: None,
            singbox_pid: Some(1234),
        };
        let json = format_waybar(&state);
        assert!(json.contains("󰦝"));
        assert!(json.contains("Connected: Alpha"));
        assert!(json.contains("\"class\":\"connected\""));
    }

    #[test]
    fn format_waybar_disconnected() {
        let state = AppState {
            connected: false,
            profile_name: None,
            active_profile_id: None,
            singbox_pid: None,
        };
        let json = format_waybar(&state);
        assert!(json.contains("󰦜"));
        assert!(json.contains("Disconnected"));
        assert!(json.contains("\"class\":\"disconnected\""));
    }
}
