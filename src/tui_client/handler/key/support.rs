use std::time::{Duration, Instant};

use anyhow::Result;
use crossterm::event::{KeyCode, KeyEvent};

use crate::app::msg::{IpcCommand, SupportPromptResolution};
use crate::support_prompt::{SUPPORT_URL, SupportAction};
use crate::tui_client::browser;

use super::super::{ClientLoop, Flow};

const LINK_REPEAT_INTERVAL: Duration = Duration::from_secs(1);

pub(super) fn handle(
    state: &mut ClientLoop,
    key: KeyEvent,
    completes_go_first: bool,
) -> Result<Flow> {
    match key.code {
        KeyCode::Char('g') => {
            if completes_go_first {
                state.model.support_selected = 0;
            }
            state.needs_redraw = true;
        }
        KeyCode::Char('q') | KeyCode::Esc => {
            state.client.send(&IpcCommand::ResolveSupportPrompt {
                resolution: SupportPromptResolution::RemindLater,
            })?
        }
        KeyCode::Char('j') | KeyCode::Down => {
            crate::ui::nav::select_next(
                &mut state.model.support_selected,
                SupportAction::ALL.len(),
            );
            state.needs_redraw = true;
        }
        KeyCode::Char('k') | KeyCode::Up => {
            crate::ui::nav::select_prev(&mut state.model.support_selected);
            state.needs_redraw = true;
        }
        KeyCode::Char('G') => {
            crate::ui::nav::select_last(
                &mut state.model.support_selected,
                SupportAction::ALL.len(),
            );
            state.needs_redraw = true;
        }
        KeyCode::Enter => activate_selected(state)?,
        _ => state.forward_key(key)?,
    }
    Ok(Flow::Continue)
}

fn activate_selected(state: &mut ClientLoop) -> Result<()> {
    let Some(action) = SupportAction::ALL.get(state.model.support_selected) else {
        return Ok(());
    };
    let resolution = match action {
        SupportAction::Donate => return open_page(state, SUPPORT_URL, "Support page"),
        SupportAction::StarOnGitHub => {
            return open_page(state, env!("CARGO_PKG_REPOSITORY"), "GitHub page");
        }
        SupportAction::RemindLater => SupportPromptResolution::RemindLater,
        SupportAction::Dismiss => SupportPromptResolution::Dismiss,
    };
    state
        .client
        .send(&IpcCommand::ResolveSupportPrompt { resolution })
}

fn open_page(state: &mut ClientLoop, url: &'static str, page: &str) -> Result<()> {
    if should_open_link(&mut state.last_support_link_press, url, Instant::now())
        && let Err(error) = browser::open_url(url)
    {
        state.report_error(format!("{page} open failed: {error:#}"))?;
    }
    Ok(())
}

fn should_open_link(
    last_press: &mut Option<(&'static str, Instant)>,
    url: &'static str,
    now: Instant,
) -> bool {
    let previous_press = last_press.replace((url, now));
    !previous_press.is_some_and(|(previous_url, pressed_at)| {
        previous_url == url && now.saturating_duration_since(pressed_at) < LINK_REPEAT_INTERVAL
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_held_enter_opens_the_link_once_until_input_pauses() {
        let mut last_press = None;
        let mut now = Instant::now();
        assert!(should_open_link(&mut last_press, SUPPORT_URL, now));

        for _ in 0..5 {
            now += Duration::from_millis(500);
            assert!(!should_open_link(&mut last_press, SUPPORT_URL, now));
        }

        now += LINK_REPEAT_INTERVAL;
        assert!(should_open_link(&mut last_press, SUPPORT_URL, now));
    }

    #[test]
    fn switching_links_allows_the_other_link_to_open_immediately() {
        let mut last_press = None;
        let now = Instant::now();
        assert!(should_open_link(&mut last_press, SUPPORT_URL, now));
        assert!(should_open_link(
            &mut last_press,
            env!("CARGO_PKG_REPOSITORY"),
            now + Duration::from_millis(100),
        ));
    }
}
