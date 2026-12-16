use ratatui::Frame;
use ratatui::layout::{Alignment, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};

use crate::app::model::Model;
use crate::config::profile::GeoRegion;
use crate::onboarding::{OnboardingStep, SetupState};
use crate::ui::layout::text::visual_width;

use super::overlay_footer;
use super::popup::{
    centered_fixed_width_rect, clear_popup, overlay_max_height, vertically_placed_rect,
};

pub(super) const ONBOARDING_POPUP_WIDTH: u16 = 56;
const TEXT_MARGIN: usize = 1;

pub(super) fn draw(frame: &mut Frame, model: &Model, step: OnboardingStep, area: Rect) {
    let horizontal_area = centered_fixed_width_rect(ONBOARDING_POPUP_WIDTH, area);
    let content_width = horizontal_area.width.saturating_sub(2).max(1) as usize;

    let build_lines = |compact: bool| {
        let mut lines = vec![Line::from(Span::styled(
            format!(
                "Getting started · {}/{}",
                step.index(model.onboarding.include_omarchy_card) + 1,
                OnboardingStep::total(model.onboarding.include_omarchy_card)
            ),
            model.theme.accent(),
        ))];
        let push_blank = |lines: &mut Vec<Line>| {
            if !compact {
                lines.push(Line::from(""));
            }
        };
        push_blank(&mut lines);
        lines.push(title_line(model, step));
        push_blank(&mut lines);
        for passage in body(model, step) {
            match passage {
                Passage::Blank => push_blank(&mut lines),
                Passage::Text(runs) => lines.extend(wrap(&runs, content_width)),
                Passage::Command { text, style } => lines.extend(command_lines(&text, style)),
            }
        }
        push_blank(&mut lines);
        lines.push(Line::from(footer(model, step)));
        lines
    };

    let measure = |lines: &[Line]| -> u16 {
        lines
            .iter()
            .map(|line| line.width().max(1).div_ceil(content_width) as u16)
            .sum()
    };
    let mut lines = build_lines(false);
    let mut content_height = measure(&lines);
    if content_height.saturating_add(2) > overlay_max_height(area) {
        lines = build_lines(true);
        content_height = measure(&lines);
    }

    let popup_area =
        vertically_placed_rect(horizontal_area, area, content_height.saturating_add(2));
    clear_popup(frame, &model.theme, popup_area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(model.theme.accent())
        .style(model.theme.popup_bg());
    let paragraph = Paragraph::new(lines)
        .style(model.theme.normal())
        .alignment(Alignment::Center)
        .wrap(Wrap { trim: false });
    frame.render_widget(paragraph.block(block), popup_area);
}

fn title_line(model: &Model, step: OnboardingStep) -> Line<'static> {
    Line::from(Span::styled(title(model, step), model.theme.normal())).centered()
}

struct Run {
    text: String,
    style: Option<Style>,
}

enum Passage {
    Blank,
    Text(Vec<Run>),
    Command { text: String, style: Style },
}

fn text(value: impl Into<String>) -> Passage {
    Passage::Text(vec![Run {
        text: value.into(),
        style: None,
    }])
}

impl Run {
    fn plain(text: &str) -> Self {
        Self {
            text: text.to_string(),
            style: None,
        }
    }

    fn key(text: &str, style: Style) -> Self {
        Self {
            text: text.to_string(),
            style: Some(style),
        }
    }
}

fn runs(runs: Vec<Run>) -> Passage {
    Passage::Text(runs)
}

fn marked(before: &str, marked: &str, after: &str, style: Style) -> Passage {
    runs(vec![
        Run::plain(before),
        Run::key(marked, style),
        Run::plain(after),
    ])
}

fn command_lines(text: &str, style: Style) -> Vec<Line<'static>> {
    let indent = " ".repeat(TEXT_MARGIN);
    text.lines()
        .map(|line| {
            Line::from(vec![
                Span::raw(indent.clone()),
                Span::styled(line.to_string(), style),
            ])
            .left_aligned()
        })
        .collect()
}

fn wrap(runs: &[Run], width: usize) -> Vec<Line<'static>> {
    let usable = width.saturating_sub(TEXT_MARGIN * 2).max(1);
    let indent = " ".repeat(TEXT_MARGIN);
    let mut lines = Vec::new();
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut row_width = 0;
    for (word, style) in runs.iter().flat_map(|run| {
        run.text
            .split_whitespace()
            .map(move |word| (word.to_string(), run.style))
    }) {
        let word_width = visual_width(&word);
        let added = if spans.is_empty() {
            word_width
        } else {
            1 + word_width
        };
        if !spans.is_empty() && row_width + added > usable {
            lines.push(Line::from(std::mem::take(&mut spans)).left_aligned());
            row_width = 0;
        }
        if spans.is_empty() {
            spans.push(Span::raw(indent.clone()));
        } else {
            spans.push(Span::raw(" "));
        }
        spans.push(match style {
            Some(style) => Span::styled(word, style),
            None => Span::raw(word),
        });
        row_width += added;
    }
    if !spans.is_empty() {
        lines.push(Line::from(spans).left_aligned());
    }
    lines
}

pub(super) fn wrap_plain(value: &str, width: usize) -> Vec<Line<'static>> {
    wrap(&[Run::plain(value)], width)
}

fn title(model: &Model, step: OnboardingStep) -> &'static str {
    match step {
        OnboardingStep::Welcome => "Welcome to kvn",
        OnboardingStep::Region => "Choose a region",
        OnboardingStep::Routing => match offers_modes(model) {
            true => "Choose a routing mode",
            false => "Routing mode",
        },
        OnboardingStep::Profiles => "Add your first profile",
        OnboardingStep::Connected => "You’re connected!",
        OnboardingStep::AutoConnect => "Set up auto-connect",
        OnboardingStep::KillSwitch => "Set up the kill switch",
        OnboardingStep::Doctor => "Check your setup",
        OnboardingStep::Omarchy => "Set up Omarchy integration",
        OnboardingStep::Finish => "You’re all set",
    }
}

fn primary_action(model: &Model, step: OnboardingStep) -> &'static str {
    match step {
        OnboardingStep::Welcome => "start",
        OnboardingStep::Region => "choose a region",
        OnboardingStep::Routing => match offers_modes(model) {
            true => "choose a mode",
            false => "continue",
        },
        OnboardingStep::Profiles => "open profile list",
        OnboardingStep::Connected => "continue",
        OnboardingStep::AutoConnect => "continue",
        OnboardingStep::KillSwitch => "continue",
        OnboardingStep::Doctor => "continue",
        OnboardingStep::Omarchy => "continue",
        OnboardingStep::Finish => "finish",
    }
}

fn footer(model: &Model, step: OnboardingStep) -> String {
    let mut footer = overlay_footer(model, Some(primary_action(model, step)), false, false);
    if step == OnboardingStep::Profiles {
        footer.push_str(" · p add profile");
    }
    if command(model, step).is_some() {
        footer.push_str(" · y copy command");
    }
    footer
}

fn command(model: &Model, step: OnboardingStep) -> Option<&'static str> {
    step.command(model.integration_setup, model.omakvn.state)
}

fn command_block(model: &Model, step: OnboardingStep) -> Passage {
    Passage::Command {
        text: command(model, step).unwrap_or_default().to_string(),
        style: model.theme.success(),
    }
}

fn body(model: &Model, step: OnboardingStep) -> Vec<Passage> {
    match step {
        OnboardingStep::Welcome => vec![text(
            "This quick tour will help you get kvn set up and ready to use \
             by guiding you through routing, your first VPN profile, \
             auto-connect, and the kill switch.",
        )],
        OnboardingStep::Region => vec![text(
            "Your region helps kvn pick the right routing rules and makes \
             the relevant routing modes available. Choose Global if you \
             don’t need country-specific modes.",
        )],
        OnboardingStep::Routing => routing_body(model),
        OnboardingStep::Profiles => {
            let key = model.theme.success();
            vec![
                marked(
                    "Copy a VPN share link or subscription URL, then press ",
                    "p",
                    " to add it to kvn.",
                    key,
                ),
                Passage::Blank,
                marked(
                    "Open the profile list, select a profile, and press ",
                    "Enter",
                    " to connect.",
                    key,
                ),
            ]
        }
        OnboardingStep::Connected => vec![
            text("Your first VPN connection is up and running."),
            Passage::Blank,
            text("Next, let’s make sure everything is set up correctly."),
        ],
        OnboardingStep::AutoConnect => protection_body(
            model,
            &AUTO_CONNECT_CARD,
            model.integration_setup.polkit,
            model.integration_setup.polkit_group_active,
        ),
        OnboardingStep::KillSwitch => protection_body(
            model,
            &KILL_SWITCH_CARD,
            model.integration_setup.kill_switch,
            model.integration_setup.kill_switch_group_active,
        ),
        OnboardingStep::Doctor => vec![
            text("If something isn’t working, run:"),
            Passage::Blank,
            command_block(model, step),
            Passage::Blank,
            text(
                "It checks your kvn setup and points out problems with clear \
                 instructions on how to fix them.",
            ),
        ],
        OnboardingStep::Omarchy => match model.omakvn.is_installed() {
            true => vec![text(
                "kvn is integrated with your Omarchy desktop: the widget is on your bar.",
            )],
            false => vec![
                text("Run this command to integrate kvn with your Omarchy desktop:"),
                Passage::Blank,
                command_block(model, step),
            ],
        },
        OnboardingStep::Finish => {
            let key = model.theme.success();
            vec![
                text("kvn is ready to use."),
                Passage::Blank,
                runs(vec![
                    Run::plain("Press "),
                    Run::key("?", key),
                    Run::plain(" anytime for help and "),
                    Run::key("Space", key),
                    Run::plain(" to open settings."),
                ]),
            ]
        }
    }
}

fn offers_modes(model: &Model) -> bool {
    OnboardingStep::Routing
        .handoff_screen(&model.routing)
        .is_some()
}

fn country_region(model: &Model) -> Option<GeoRegion> {
    model
        .routing
        .mode_ids()
        .into_iter()
        .filter_map(GeoRegion::of_default_mode)
        .find(|region| *region != GeoRegion::Global)
}

fn routing_body(model: &Model) -> Vec<Passage> {
    let modes = match country_region(model) {
        Some(region) => {
            let code = region.code_upper();
            format!(
                "Bypass {code} keeps {code} traffic outside the VPN, while \
                 Only {code} routes only {code} traffic through it."
            )
        }
        None => "Country-specific routing modes become available when you \
                 select a country region."
            .to_string(),
    };
    vec![
        text("Global routes all traffic through the VPN."),
        Passage::Blank,
        text(modes),
    ]
}

struct ProtectionCard {
    step: OnboardingStep,
    intro: &'static str,
    setup_lead: &'static str,
    pending_lead: &'static str,
    toggle: &'static str,
    subject: &'static str,
}

const AUTO_CONNECT_CARD: ProtectionCard = ProtectionCard {
    step: OnboardingStep::AutoConnect,
    intro: "Auto-connect reconnects to your last used profile when the kvn daemon starts.",
    setup_lead: "First, set up polkit:",
    pending_lead: "Polkit setup is complete. Reboot once to activate it, then press ",
    toggle: "Shift+A",
    subject: "auto-connect",
};

const KILL_SWITCH_CARD: ProtectionCard = ProtectionCard {
    step: OnboardingStep::KillSwitch,
    intro: "The kill switch prevents new internet connections from going outside the VPN \
            if the tunnel goes down.",
    setup_lead: "First, set it up:",
    pending_lead: "Kill switch setup is complete. Reboot once to activate it, then press ",
    toggle: "Shift+K",
    subject: "the kill switch",
};

fn protection_body(
    model: &Model,
    card: &ProtectionCard,
    setup: SetupState,
    group_active: bool,
) -> Vec<Passage> {
    let key = model.theme.success();
    let toggle_sentence = |lead: &str| {
        runs(vec![
            Run::plain(lead),
            Run::key(card.toggle, key),
            Run::plain(&format!(" to toggle {}.", card.subject)),
        ])
    };
    let mut passages = vec![text(card.intro), Passage::Blank];
    match setup {
        SetupState::Missing => passages.extend([
            text(card.setup_lead),
            Passage::Blank,
            command_block(model, card.step),
            Passage::Blank,
            toggle_sentence(match group_active {
                true => "Then press ",
                false => "Reboot once, then press ",
            }),
        ]),
        SetupState::PendingReboot => passages.push(toggle_sentence(card.pending_lead)),
        SetupState::Ready => passages.push(toggle_sentence("Press ")),
    }
    passages
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::model::Overlay;
    use crate::test_helpers::{
        APP_WINDOW_COLS, APP_WINDOW_ROWS, model_with_profiles, snapshot_styles, snapshot_terminal,
    };
    use crate::ui::layout::{MIN_TERMINAL_HEIGHT, MIN_TERMINAL_WIDTH};

    fn card(step: OnboardingStep) -> Model {
        let mut model = model_with_profiles(vec![]);
        model
            .routing
            .add_region_modes(crate::config::profile::GeoRegion::Ru);
        model.onboarding.state.step = step;
        model.onboarding.include_omarchy_card = true;
        model.overlay = Overlay::Onboarding(step);
        model
    }

    #[test]
    fn draw_every_onboarding_card_snapshot() {
        for step in OnboardingStep::ORDER {
            let model = card(step);
            let label = format!("{step:?}").to_lowercase();
            insta::with_settings!({snapshot_suffix => label}, {
                insta::assert_snapshot!(snapshot_terminal(
                    &model,
                    APP_WINDOW_COLS,
                    APP_WINDOW_ROWS
                ));
            });
        }
    }

    #[test]
    fn without_omarchy_the_last_card_closes_a_shorter_tour() {
        let mut model = card(OnboardingStep::Finish);
        model.onboarding.include_omarchy_card = false;
        insta::assert_snapshot!(snapshot_terminal(&model, APP_WINDOW_COLS, APP_WINDOW_ROWS));
    }

    #[test]
    fn draw_routing_card_for_the_global_region_snapshot() {
        let mut model = card(OnboardingStep::Routing);
        model.routing = crate::config::routing::RoutingConfig::for_new_file(&Default::default());
        insta::assert_snapshot!(snapshot_terminal(&model, APP_WINDOW_COLS, APP_WINDOW_ROWS));
    }

    #[test]
    fn draw_onboarding_cards_at_the_minimum_terminal_size_snapshot() {
        for step in [OnboardingStep::Welcome, OnboardingStep::KillSwitch] {
            let model = card(step);
            let label = format!("{step:?}").to_lowercase();
            insta::with_settings!({snapshot_suffix => label}, {
                insta::assert_snapshot!(snapshot_terminal(
                    &model,
                    MIN_TERMINAL_WIDTH,
                    MIN_TERMINAL_HEIGHT
                ));
            });
        }
    }

    #[test]
    fn protection_cards_follow_their_setup_state_snapshot() {
        let cases = [
            (SetupState::Missing, true, "missing-groupactive"),
            (SetupState::PendingReboot, false, "pendingreboot"),
            (SetupState::Ready, true, "ready"),
        ];
        for step in [OnboardingStep::AutoConnect, OnboardingStep::KillSwitch] {
            for (state, group_active, name) in cases {
                let mut model = card(step);
                model.integration_setup = crate::onboarding::IntegrationSetup {
                    polkit: state,
                    kill_switch: state,
                    polkit_group_active: group_active && step == OnboardingStep::AutoConnect,
                    kill_switch_group_active: group_active && step == OnboardingStep::KillSwitch,
                };
                let label = format!("{step:?}-{name}").to_lowercase();
                insta::with_settings!({snapshot_suffix => label}, {
                    insta::assert_snapshot!(snapshot_terminal(
                        &model,
                        APP_WINDOW_COLS,
                        APP_WINDOW_ROWS
                    ));
                });
            }
        }
    }

    #[test]
    fn the_omarchy_card_confirms_an_installed_plugin_snapshot() {
        let mut model = card(OnboardingStep::Omarchy);
        model.omakvn.state = crate::omarchy::OmakvnState::Installed;
        insta::assert_snapshot!(snapshot_terminal(&model, APP_WINDOW_COLS, APP_WINDOW_ROWS));
    }

    #[test]
    fn the_keys_and_commands_a_card_asks_for_are_picked_out() {
        for step in [
            OnboardingStep::Profiles,
            OnboardingStep::Doctor,
            OnboardingStep::Omarchy,
            OnboardingStep::AutoConnect,
            OnboardingStep::KillSwitch,
        ] {
            let model = card(step);
            let label = format!("{step:?}").to_lowercase();
            insta::with_settings!({snapshot_suffix => label}, {
                insta::assert_snapshot!(snapshot_styles(
                    &model,
                    APP_WINDOW_COLS,
                    APP_WINDOW_ROWS
                ));
            });
        }
    }
}
