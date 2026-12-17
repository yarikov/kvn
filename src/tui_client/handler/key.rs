mod clipboard;
mod editor;
mod log_pane;
mod onboarding;
mod quit;
mod routing_rules;
mod support;

use anyhow::Result;
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::Rect;

use crate::app::model::{MainPaneFocus, Overlay, SettingsMenuPage};
use crate::app::msg::IpcCommand;
use crate::app::update::TOGGLE_LOG_PANE;
use crate::tui_client::editor::retry::{PromptAction, RetryPrompt};

use super::{ClientLoop, Flow};

pub(super) fn handle(state: &mut ClientLoop, key: KeyEvent) -> Result<Flow> {
    if quit::is_interrupt(&key) {
        return Ok(quit::stop_daemon(state));
    }
    if key.kind == KeyEventKind::Press
        && std::mem::take(&mut state.exit_on_next_cancel)
        && key.modifiers.is_empty()
        && matches!(key.code, KeyCode::Char('q') | KeyCode::Esc)
    {
        return quit::detach(state);
    }
    if let Some(issue) = &state.model.config_issue {
        if let Some(prompt) = &mut state.config_prompt {
            state.needs_redraw = true;
            match prompt.handle(&crate::tui_client::input::InputEvent::Key(key)) {
                Some(PromptAction::Continue) => {
                    state.config_repair_failure = None;
                    if issue.retry_migration
                        || !editor::open(state, editor::EditedFile::Repair(issue.file))?
                    {
                        state.client.send(&IpcCommand::CheckConfig)?;
                    }
                }
                Some(PromptAction::Cancel) => {
                    state.config_prompt = None;
                    state.exit_on_next_cancel = true;
                }
                Some(PromptAction::Back) => state.config_prompt = None,
                None => {}
            }
            return Ok(Flow::Continue);
        }
        if key.modifiers.is_empty() && matches!(key.code, KeyCode::Enter | KeyCode::Char('r')) {
            state.config_prompt = Some(RetryPrompt::for_config_issue(issue));
            state.needs_redraw = true;
            return Ok(Flow::Continue);
        }
    }
    let area = state.terminal_area()?;
    if !crate::ui::layout::terminal_size_supported(area) {
        return quit::handle_unsupported_size(state, key);
    }
    let completes_go_first = state.go_first_sequence.feed(&key.code);
    match state.model.overlay {
        Overlay::Onboarding(step) => onboarding::handle(state, step, key, completes_go_first),
        Overlay::Support => support::handle(state, key, completes_go_first),
        Overlay::None => main_screen(state, key, completes_go_first, area),
        _ => overlay(state, key, completes_go_first),
    }
}

fn main_screen(
    state: &mut ClientLoop,
    key: KeyEvent,
    completes_go_first: bool,
    area: Rect,
) -> Result<Flow> {
    if is_log_toggle(&key) {
        if crate::ui::layout::log_pane_fits(area) {
            state.forward_key(TOGGLE_LOG_PANE)?;
        }
        return Ok(Flow::Continue);
    }
    if let Some(focus) = pane_focus_shortcut(&key) {
        if focus == MainPaneFocus::Sources || crate::ui::layout::logs_visible(state.model, area) {
            state.focus_pane(focus)?;
        }
        return Ok(Flow::Continue);
    }
    match key.code {
        KeyCode::Char('g') => {
            if completes_go_first {
                if state.pane_focus == MainPaneFocus::Logs {
                    log_pane::select_oldest(state);
                } else {
                    state.client.send(&IpcCommand::GoFirst)?;
                }
            }
            state.needs_redraw = true;
            Ok(Flow::Continue)
        }
        KeyCode::Esc
            if state.pane_focus == MainPaneFocus::Logs && state.logs.navigation.is_visual() =>
        {
            state.logs.navigation.cancel_visual();
            state.needs_redraw = true;
            Ok(Flow::Continue)
        }
        KeyCode::Char('q') | KeyCode::Esc => quit::detach(state),
        _ => match state.pane_focus {
            MainPaneFocus::Logs => log_pane::handle(state, key),
            MainPaneFocus::Sources => sources(state, key),
        },
    }
}

fn overlay(state: &mut ClientLoop, key: KeyEvent, completes_go_first: bool) -> Result<Flow> {
    if key.code == KeyCode::Char('g') {
        if completes_go_first {
            state.client.send(&IpcCommand::GoFirst)?;
        }
        state.needs_redraw = true;
        return Ok(Flow::Continue);
    }
    if key.code == KeyCode::Char('e') && edits_settings_file(&state.model.overlay) {
        let pointer = state.model.settings_file_pointer();
        editor::open(state, editor::EditedFile::Settings { pointer })?;
        return Ok(Flow::Continue);
    }
    if state.model.overlay == Overlay::SettingsMenu(SettingsMenuPage::Routing) {
        match key.code {
            KeyCode::Char('e') => {
                editor::open(state, editor::EditedFile::Routing)?;
                return Ok(Flow::Continue);
            }
            KeyCode::Enter => {
                routing_rules::apply(state, key)?;
                return Ok(Flow::Continue);
            }
            _ => {}
        }
    }
    state.forward_key(key)?;
    Ok(Flow::Continue)
}

fn edits_settings_file(overlay: &Overlay) -> bool {
    matches!(
        overlay,
        Overlay::SettingsMenu(
            SettingsMenuPage::Root | SettingsMenuPage::Connection | SettingsMenuPage::Interface
        ) | Overlay::DnsSettings
    )
}

fn sources(state: &mut ClientLoop, key: KeyEvent) -> Result<Flow> {
    match key.code {
        KeyCode::Char('p') => clipboard::paste(state)?,
        KeyCode::Char('v')
            if key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::SUPER) =>
        {
            clipboard::paste(state)?
        }
        KeyCode::Char('y') => clipboard::copy_selected(state)?,
        KeyCode::Char('e') => {
            editor::open(state, editor::EditedFile::Profiles)?;
        }
        _ => state.forward_key(key)?,
    }
    Ok(Flow::Continue)
}

#[derive(Debug, Default)]
pub(super) struct GoFirstSequence {
    pending: bool,
}

impl GoFirstSequence {
    fn feed(&mut self, code: &KeyCode) -> bool {
        if *code != KeyCode::Char('g') {
            self.pending = false;
            return false;
        }
        if self.pending {
            self.pending = false;
            true
        } else {
            self.pending = true;
            false
        }
    }
}

fn is_log_toggle(key: &KeyEvent) -> bool {
    KeyEvent::new(key.code, key.modifiers) == TOGGLE_LOG_PANE
}

fn pane_focus_shortcut(key: &KeyEvent) -> Option<MainPaneFocus> {
    if !key.modifiers.contains(KeyModifiers::CONTROL) {
        return None;
    }
    match key.code {
        KeyCode::Left | KeyCode::Char('h') => Some(MainPaneFocus::Sources),
        KeyCode::Right | KeyCode::Char('l') => Some(MainPaneFocus::Logs),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_toggle_accepts_shifted_l_without_intercepting_focus() {
        for (letter, modifiers, toggles) in [
            ('L', KeyModifiers::NONE, true),
            ('L', KeyModifiers::SHIFT, true),
            ('l', KeyModifiers::SHIFT, true),
            ('l', KeyModifiers::NONE, false),
            ('l', KeyModifiers::CONTROL, false),
            ('L', KeyModifiers::ALT | KeyModifiers::SHIFT, false),
        ] {
            assert_eq!(
                is_log_toggle(&KeyEvent::new(KeyCode::Char(letter), modifiers)),
                toggles
            );
        }
    }

    #[test]
    fn pane_focus_shortcuts_require_ctrl() {
        for (code, focus) in [
            (KeyCode::Char('h'), MainPaneFocus::Sources),
            (KeyCode::Left, MainPaneFocus::Sources),
            (KeyCode::Char('l'), MainPaneFocus::Logs),
            (KeyCode::Right, MainPaneFocus::Logs),
        ] {
            assert_eq!(
                pane_focus_shortcut(&KeyEvent::new(code, KeyModifiers::CONTROL)),
                Some(focus)
            );
            assert_eq!(
                pane_focus_shortcut(&KeyEvent::new(code, KeyModifiers::NONE)),
                None
            );
        }
    }

    #[test]
    fn go_first_sequence_requires_two_consecutive_g_keys() {
        let mut sequence = GoFirstSequence::default();
        assert!(!sequence.feed(&KeyCode::Char('g')));
        assert!(sequence.feed(&KeyCode::Char('g')));
        assert!(!sequence.feed(&KeyCode::Char('g')));
    }

    #[test]
    fn go_first_sequence_is_cancelled_by_another_key() {
        let mut sequence = GoFirstSequence::default();
        assert!(!sequence.feed(&KeyCode::Char('g')));
        assert!(!sequence.feed(&KeyCode::Char('j')));
        assert!(!sequence.feed(&KeyCode::Char('g')));
        assert!(sequence.feed(&KeyCode::Char('g')));
    }
}
