use std::io::Write;
use std::time::Instant;

use anyhow::Result;
use crossterm::ExecutableCommand;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};

use crate::app::model::{AppStatus, Model, RoutingRulesEdit};
use crate::config::profile::ConfigFile;
use crate::config::repair::RepairFile;
use crate::config::routing::RoutingConfig;
use crate::tui_client::{OSC_POINTER_DEFAULT, editor, input};

use super::super::ClientLoop;
use super::super::pointer::PointerShape;
use super::super::toast::ToastKey;

pub(super) enum EditedFile {
    Repair(RepairFile),
    Profiles,
    Settings {
        pointer: Option<&'static str>,
    },
    Routing,
    RoutingRulesConflict {
        edit: Box<RoutingRulesEdit>,
        current: Box<RoutingConfig>,
        paths: Vec<String>,
    },
}

impl EditedFile {
    fn label(&self) -> &'static str {
        match self {
            Self::Repair(file) => file.name(),
            Self::Profiles => "Configuration",
            Self::Settings { .. } => "Settings",
            Self::Routing | Self::RoutingRulesConflict { .. } => "Routing configuration",
        }
    }
}

pub(super) fn open(state: &mut ClientLoop, file: EditedFile) -> Result<bool> {
    state.logs.selection = None;
    if !state.event_reader_control.pause() {
        state.event_reader_control.resume();
        anyhow::bail!("Timed out while pausing terminal input for external editor");
    }
    let label = file.label();
    let repairing = matches!(file, EditedFile::Repair(_));
    let icon_set = state.model.icon_set();
    let (result, restored) = match editor::prepared_editor() {
        Ok(command) if command.is_graphical() => {
            let mut editor = editor::ExternalEditor::new(command, Some(state.terminal), icon_set);
            (edit_file(state.model, file, &mut editor), Ok(()))
        }
        Ok(command) => {
            let mut editor = editor::ExternalEditor::new(command, None, icon_set);
            let result =
                leave_terminal(state).and_then(|()| edit_file(state.model, file, &mut editor));
            (result, restore_terminal(state))
        }
        Err(error) => (Err(error), Ok(())),
    };
    input::discard_pending_input();
    state.event_reader_control.resume();
    let saved = matches!(result, Ok(editor::EditorOutcome::Saved));
    if matches!(result, Ok(editor::EditorOutcome::Cancelled { .. })) {
        state.exit_on_next_cancel = true;
        if repairing {
            state.config_prompt = None;
        }
    }
    let status = editor_status(label, result);
    if repairing && let Some(AppStatus::Error(message)) = &status {
        state.config_repair_failure = Some(message.clone());
    }
    let reported = if let Some(AppStatus::Error(message)) = &status {
        state.report_error(message.clone())
    } else {
        if let Some(AppStatus::Info(message)) = &status {
            crate::services::log_tailer::append_app_log("INFO", message);
            state
                .toast
                .show_info(ToastKey::Editor, message, Instant::now());
        }
        Ok(())
    };
    finish_terminal_return(restored, reported, status.as_ref())?;
    state.refresh_pointer_shape()?;
    state.needs_redraw = true;
    Ok(saved)
}

fn edit_file(
    model: &Model,
    file: EditedFile,
    editor: &mut editor::ExternalEditor<'_>,
) -> Result<editor::EditorOutcome> {
    match file {
        EditedFile::Repair(file) => editor::open_repair_editor(file, editor),
        EditedFile::Profiles => {
            let target = model
                .selected_row()
                .map(|row| editor::EditorTarget::from(row).pointer());
            editor::open_config_editor(ConfigFile::Profiles, target, model.config.clone(), editor)
        }
        EditedFile::Settings { pointer } => editor::open_config_editor(
            ConfigFile::Settings,
            pointer.map(String::from),
            model.config.clone(),
            editor,
        ),
        EditedFile::Routing => editor::open_routing_editor(
            model.shown_routing_mode(),
            model.routing_settings_row(),
            model.routing_rules_edit(),
            editor,
        ),
        EditedFile::RoutingRulesConflict {
            edit,
            current,
            paths,
        } => editor::resolve_routing_rules_conflict(*edit, *current, &paths, editor),
    }
}

fn editor_status(label: &str, result: Result<editor::EditorOutcome>) -> Option<AppStatus> {
    match result {
        Ok(editor::EditorOutcome::Saved | editor::EditorOutcome::Unchanged) => None,
        Ok(editor::EditorOutcome::Cancelled { recovery }) => {
            Some(AppStatus::Info(match recovery {
                Some(path) => format!(
                    "{label} edit cancelled; edited version saved to {}",
                    path.display()
                ),
                None => format!("{label} edit cancelled"),
            }))
        }
        Err(error) => Some(AppStatus::Error(format!("{label} edit failed: {error:#}"))),
    }
}

fn finish_terminal_return(
    restored: Result<()>,
    reported: Result<()>,
    status: Option<&AppStatus>,
) -> Result<()> {
    let mut failures = Vec::new();
    if let Err(error) = restored {
        failures.push(format!("Failed to restore terminal: {error:#}"));
    }
    if let Err(error) = reported {
        failures.push(format!("Failed to report editor result: {error:#}"));
    }
    if failures.is_empty() {
        return Ok(());
    }
    if let Some(AppStatus::Info(message) | AppStatus::Error(message)) = status {
        failures.push(message.clone());
    }
    anyhow::bail!("{}", failures.join("; "))
}

fn leave_terminal(state: &mut ClientLoop) -> Result<()> {
    input::discard_pending_input();
    state
        .terminal
        .backend_mut()
        .write_all(OSC_POINTER_DEFAULT.as_bytes())?;
    input::disable_bracketed_paste(state.terminal.backend_mut())?;
    input::disable_mouse_capture(state.terminal.backend_mut())?;
    input::disable_keyboard_protocol(state.terminal.backend_mut())?;
    disable_raw_mode()?;
    state.terminal.backend_mut().execute(LeaveAlternateScreen)?;
    Ok(())
}

fn restore_terminal(state: &mut ClientLoop) -> Result<()> {
    let result = enable_raw_mode().map_err(anyhow::Error::from);
    let result = result.and(
        state
            .terminal
            .backend_mut()
            .execute(EnterAlternateScreen)
            .map(|_| ())
            .map_err(anyhow::Error::from),
    );
    let result = result.and(
        input::enable_keyboard_protocol(state.terminal.backend_mut()).map_err(anyhow::Error::from),
    );
    let result = result.and(
        input::enable_mouse_capture(state.terminal.backend_mut()).map_err(anyhow::Error::from),
    );
    let result = result.and(
        input::enable_bracketed_paste(state.terminal.backend_mut()).map_err(anyhow::Error::from),
    );
    state.pointer_shape = PointerShape::Default;
    result.and(state.terminal.clear().map_err(anyhow::Error::from))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_cancellation_uses_an_informational_status() {
        for recovery in [None, Some(std::path::PathBuf::from("/tmp/recovery.json"))] {
            let expected_path = recovery.clone();
            let status = editor_status(
                "Configuration",
                Ok(editor::EditorOutcome::Cancelled { recovery }),
            );
            let Some(AppStatus::Info(message)) = status else {
                panic!("expected informational cancellation")
            };
            assert!(message.contains("cancelled"));
            if let Some(path) = expected_path {
                assert!(message.contains(path.to_str().unwrap()));
            }
        }
    }

    #[test]
    fn restoration_and_reporting_failures_keep_the_editor_error_and_recovery_path() {
        let status = editor_status(
            "Configuration",
            Err(anyhow::anyhow!(
                "Edited version saved to /tmp/recovery.json: editor failed"
            )),
        );
        let error = finish_terminal_return(
            Err(anyhow::anyhow!("raw mode unavailable")),
            Err(anyhow::anyhow!("socket closed")),
            status.as_ref(),
        )
        .unwrap_err();
        let message = error.to_string();
        assert!(message.contains("raw mode unavailable"));
        assert!(message.contains("socket closed"));
        assert!(message.contains("editor failed"));
        assert!(message.contains("/tmp/recovery.json"));
    }

    #[test]
    fn restoration_failure_keeps_cancellation_recovery_path() {
        let status = editor_status(
            "Configuration",
            Ok(editor::EditorOutcome::Cancelled {
                recovery: Some("/tmp/recovery.json".into()),
            }),
        );
        let error = finish_terminal_return(
            Err(anyhow::anyhow!("terminal closed")),
            Ok(()),
            status.as_ref(),
        )
        .unwrap_err();
        assert!(error.to_string().contains("cancelled"));
        assert!(error.to_string().contains("/tmp/recovery.json"));
    }
}
