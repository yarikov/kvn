use std::io::{self, IsTerminal};
use std::path::Path;
use std::process::Command;

use anyhow::{Result, ensure};
use crossterm::event::{KeyCode, KeyEventKind, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;

use super::input::{self, InputEvent, PausedInputReader};
use super::{TerminalSession, apply_terminal_colors, stop_daemon_and_wait, theme_watch};
use crate::config::profile::Settings;
use crate::ipc::IpcClient;
use crate::services::integration_groups::{GroupStatus, IntegrationGroups};
use crate::ui::layout;

pub(super) fn required() -> bool {
    required_at(Path::new("/run/kvn-sing-box-reboot-required"))
}

fn required_at(marker: &Path) -> bool {
    marker.exists() && IntegrationGroups::probe().polkit == Some(GroupStatus::PendingActivation)
}

fn settings() -> Settings {
    let legacy = crate::paths::legacy_config_dir().map(|dir| dir.join("settings.json"));
    [crate::paths::settings_path(), legacy]
        .into_iter()
        .flatten()
        .find_map(|path| {
            let contents = std::fs::read_to_string(&path).ok()?;
            crate::config::check_settings(&contents, &path)
                .ok()
                .map(|document| document.settings)
        })
        .unwrap_or_else(Settings::for_this_desktop)
}

#[derive(Debug, PartialEq, Eq)]
enum Action {
    Reboot,
    Close,
    StopDaemon,
}

fn action(event: &InputEvent, visible: bool) -> Option<Action> {
    let InputEvent::Key(key) = event else {
        return None;
    };
    if key.kind != KeyEventKind::Press {
        return None;
    }
    match (key.code, key.modifiers) {
        (KeyCode::Enter, KeyModifiers::NONE) if visible => Some(Action::Reboot),
        (KeyCode::Esc | KeyCode::Char('q'), KeyModifiers::NONE) => Some(Action::Close),
        (KeyCode::Char('c'), modifiers) if modifiers.contains(KeyModifiers::CONTROL) => {
            Some(Action::StopDaemon)
        }
        _ => None,
    }
}

fn stop_running_daemon() -> Result<()> {
    match IpcClient::connect() {
        Ok(client) => stop_daemon_and_wait(client),
        Err(error)
            if error.downcast_ref::<io::Error>().is_some_and(|e| {
                matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                )
            }) =>
        {
            Ok(())
        }
        Err(error) => Err(error),
    }
}

pub(super) fn prompt() -> Result<()> {
    ensure!(
        io::stdin().is_terminal() && io::stdout().is_terminal(),
        "Reboot to activate the new DNS permissions and finish the kvn upgrade"
    );
    let settings = settings();
    let theme = theme_watch::resolve_active(&settings.theme);
    let _session = TerminalSession::enter()?;
    apply_terminal_colors(theme.palette_foreground(), theme.palette_background());
    let mut terminal = Terminal::new(CrosstermBackend::new(io::stdout()))?;
    let mut reader = PausedInputReader::new()?;
    input::discard_pending_input();
    let mut failed = false;
    let mut drawn = None;
    loop {
        let size = terminal.size()?;
        if drawn != Some((size, failed)) {
            terminal.draw(|frame| layout::draw_reboot(frame, &theme, settings.icons, failed))?;
            drawn = Some((size, failed));
        }
        let Some(events) = reader.read_events()? else {
            return Ok(());
        };
        let visible = layout::terminal_size_supported(size.into());
        match events.iter().find_map(|event| action(event, visible)) {
            Some(Action::Close) => return Ok(()),
            Some(Action::StopDaemon) => return stop_running_daemon(),
            Some(Action::Reboot) => {
                if Command::new("systemctl")
                    .arg("reboot")
                    .output()
                    .is_ok_and(|output| output.status.success())
                {
                    return Ok(());
                }
                failed = true;
                input::discard_pending_input();
            }
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_helpers::{ENV_LOCK, EnvVarGuard};
    use crossterm::event::KeyEvent;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn upgrade_prompt_requires_both_the_marker_and_pending_membership() {
        let _lock = ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _path = EnvVarGuard::set("PATH", dir.path());
        let marker = dir.path().join("marker");
        let id = dir.path().join("id");
        fs::write(
            &id,
            r#"#!/bin/sh
case "$*" in
    -Gn) echo users ;;
    -un) echo alice ;;
    "-Gn alice") echo users kvn-sing-box ;;
esac
"#,
        )
        .unwrap();
        fs::set_permissions(&id, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(!required_at(&marker));
        fs::write(&marker, "").unwrap();
        assert!(required_at(&marker));
        for groups in ["users kvn-sing-box", "users"] {
            fs::write(&id, format!("#!/bin/sh\necho {groups}\n")).unwrap();
            assert!(!required_at(&marker));
        }
    }

    #[test]
    fn prompt_reads_the_legacy_settings_without_migrating_them() {
        let _lock = ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _config = EnvVarGuard::set("XDG_CONFIG_HOME", dir.path());
        let legacy = dir.path().join("kvn-tui");
        fs::create_dir(&legacy).unwrap();
        let path = legacy.join("settings.json");
        let original = r#"{"schema_version":1,"theme":"nord","icons":"unicode","hwid":"lnx-0123456789abcdef0123456789abcdef"}"#;
        fs::write(&path, original).unwrap();
        let loaded = settings();
        assert_eq!(loaded.theme, "nord");
        assert_eq!(loaded.icons, crate::config::profile::IconSet::Unicode);
        assert_eq!(fs::read_to_string(path).unwrap(), original);
        assert!(!dir.path().join("kvn").exists());
    }

    #[test]
    fn only_a_plain_enter_press_on_the_visible_prompt_requests_reboot() {
        let enter = KeyEvent::from(KeyCode::Enter);
        let key = InputEvent::Key(enter);
        assert_eq!(action(&key, true), Some(Action::Reboot));
        assert_eq!(action(&key, false), None);
        for event in [
            InputEvent::Paste("\r".into()),
            InputEvent::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT)),
            InputEvent::Key(KeyEvent {
                kind: KeyEventKind::Repeat,
                ..enter
            }),
        ] {
            assert_eq!(action(&event, true), None);
        }
    }

    #[test]
    fn only_ctrl_c_stops_the_daemon_even_when_the_terminal_is_too_small() {
        for (key, expected) in [
            (KeyEvent::from(KeyCode::Esc), Action::Close),
            (KeyEvent::from(KeyCode::Char('q')), Action::Close),
            (
                KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
                Action::StopDaemon,
            ),
        ] {
            for visible in [true, false] {
                assert_eq!(
                    action(&InputEvent::Key(key), visible).as_ref(),
                    Some(&expected)
                );
            }
        }
    }

    #[test]
    fn interrupt_stops_the_legacy_daemon_without_attaching_or_starting_a_replacement() {
        use std::io::{BufRead, BufReader};
        use std::os::unix::net::UnixListener;

        let _lock = ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _runtime = EnvVarGuard::set("XDG_RUNTIME_DIR", dir.path());
        stop_running_daemon().unwrap();
        let socket = dir.path().join("kvn-tui.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let worker = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let line = BufReader::new(stream).lines().next().unwrap().unwrap();
            assert_eq!(line, r#"{"cmd":"Quit"}"#);
        });
        stop_running_daemon().unwrap();
        worker.join().unwrap();
        assert!(!dir.path().join("kvn").exists());
    }
}
