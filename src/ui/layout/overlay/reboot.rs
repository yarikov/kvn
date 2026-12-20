use ratatui::Frame;
use ratatui::text::{Line, Span};
use ratatui::widgets::Block;

use super::{footer_with_icons, popup::draw_modal};
use crate::config::profile::IconSet;
use crate::ui::layout::{draw_terminal_too_small, terminal_size_supported};
use crate::ui::styles::Theme;

pub(crate) fn draw(frame: &mut Frame, theme: &Theme, icons: IconSet, failed: bool) {
    let area = frame.area();
    frame.render_widget(Block::default().style(theme.background()), area);
    if !terminal_size_supported(area) {
        draw_terminal_too_small(frame, theme, area);
        return;
    }
    frame.render_widget(
        Block::bordered()
            .title(Span::styled(" kvn ", theme.panel_title()))
            .border_style(theme.border()),
        area,
    );
    let mut lines = vec![
        Line::from(Span::styled("Reboot required", theme.warning())),
        Line::from(""),
        Line::from("Reboot your system to activate the new"),
        Line::from("DNS permissions and finish the upgrade."),
        Line::from(""),
    ];
    if failed {
        lines.push(Line::from(Span::styled(
            "Reboot failed. Try again or reboot manually.",
            theme.error(),
        )));
        lines.push(Line::from(""));
    }
    lines.push(Line::from(footer_with_icons(
        icons,
        Some("reboot"),
        true,
        false,
    )));
    draw_modal(frame, theme, area, lines);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_helpers::{APP_WINDOW_COLS, APP_WINDOW_ROWS, render_to_string};
    use crate::ui::layout::{MIN_TERMINAL_HEIGHT, MIN_TERMINAL_WIDTH};

    #[test]
    fn reboot_prompt() {
        insta::assert_snapshot!(render_to_string(
            APP_WINDOW_COLS,
            APP_WINDOW_ROWS,
            |frame| {
                draw(frame, &Theme::default(), IconSet::Unicode, false);
            }
        ));
    }

    #[test]
    fn reboot_failure_at_minimum_size() {
        insta::assert_snapshot!(render_to_string(
            MIN_TERMINAL_WIDTH,
            MIN_TERMINAL_HEIGHT,
            |frame| {
                draw(frame, &Theme::default(), IconSet::Nerd, true);
            }
        ));
    }
}
