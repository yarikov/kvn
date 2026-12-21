use crate::app::effect::Effect;
use crate::app::model::{
    AppStatus, Model, Overlay, SettingsMenuEntry, SettingsMenuPage, StatusKey,
};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::app::update::key::reorder::Direction;
use crate::app::update::key::routing_rules::{
    cycle_selected_rule_route, delete_selected_rule, move_selected_rule,
};
use crate::app::update::routing::commit_routing_settings;
use crate::app::update::status::push_status;

pub(in crate::app::update) fn handle_settings_menu(
    model: &mut Model,
    page: SettingsMenuPage,
    key: KeyEvent,
) -> Vec<Effect> {
    if page == SettingsMenuPage::Routing {
        model.settings_menu_selected = model.routing_settings_selected();
    }
    let len = model.settings_menu_len(page);
    if page == SettingsMenuPage::Root
        && let KeyCode::Char(key) = key.code
        && let Some(entry) = SettingsMenuEntry::from_key(key)
    {
        open_settings_entry(model, entry);
        return vec![];
    }
    match (page, key.code) {
        (SettingsMenuPage::Routing, KeyCode::Char('j') | KeyCode::Down)
            if key.modifiers.contains(KeyModifiers::ALT) =>
        {
            return move_selected_rule(model, Direction::Down);
        }
        (SettingsMenuPage::Routing, KeyCode::Char('k') | KeyCode::Up)
            if key.modifiers.contains(KeyModifiers::ALT) =>
        {
            return move_selected_rule(model, Direction::Up);
        }
        (_, KeyCode::Char('j') | KeyCode::Down) => {
            crate::ui::nav::select_next(&mut model.settings_menu_selected, len);
        }
        (_, KeyCode::Char('k') | KeyCode::Up) => {
            crate::ui::nav::select_prev(&mut model.settings_menu_selected);
        }
        (_, KeyCode::Char('G')) => {
            crate::ui::nav::select_last(&mut model.settings_menu_selected, len);
        }
        (SettingsMenuPage::Root, KeyCode::Enter) => {
            if let Some(&entry) = SettingsMenuEntry::ALL.get(model.settings_menu_selected) {
                open_settings_entry(model, entry);
            }
        }
        (SettingsMenuPage::Routing, KeyCode::Char('l') | KeyCode::Right)
            if model.settings_menu_selected == 0 =>
        {
            cycle_routing_draft(model, true);
        }
        (SettingsMenuPage::Routing, KeyCode::Char('h') | KeyCode::Left)
            if model.settings_menu_selected == 0 =>
        {
            cycle_routing_draft(model, false);
        }
        (SettingsMenuPage::Routing, KeyCode::Char('l') | KeyCode::Right) => {
            return cycle_selected_rule_route(model, true);
        }
        (SettingsMenuPage::Routing, KeyCode::Char('h') | KeyCode::Left) => {
            return cycle_selected_rule_route(model, false);
        }
        (SettingsMenuPage::Routing, KeyCode::Char('d')) => {
            return delete_selected_rule(model);
        }
        (SettingsMenuPage::Routing, KeyCode::Enter) => {
            let mode = model
                .routing_settings_draft
                .as_mut()
                .and_then(|draft| draft.mode.take());
            model.drop_empty_routing_settings_draft();
            return match mode {
                Some(mode) => commit_routing_settings(model, &mode),
                None => vec![],
            };
        }
        (SettingsMenuPage::Connection, KeyCode::Char('l') | KeyCode::Right) => {
            cycle_connection_draft(model);
        }
        (SettingsMenuPage::Connection, KeyCode::Char('h') | KeyCode::Left) => {
            cycle_connection_draft(model);
        }
        (SettingsMenuPage::Connection, KeyCode::Enter) => {
            let Some(draft) = model.connection_settings_draft.take() else {
                return vec![];
            };
            let mut effects = vec![];
            if let Some(enabled) = draft.auto_connect {
                effects.extend(set_auto_connect(model, enabled));
            }
            if let Some(enabled) = draft.kill_switch {
                effects.extend(set_kill_switch(model, enabled));
            }
            return effects;
        }
        (SettingsMenuPage::Interface, KeyCode::Char('l') | KeyCode::Right) => {
            cycle_interface_draft(model, true);
        }
        (SettingsMenuPage::Interface, KeyCode::Char('h') | KeyCode::Left) => {
            cycle_interface_draft(model, false);
        }
        (SettingsMenuPage::Interface, KeyCode::Enter) => {
            return commit_interface_settings(model);
        }
        (
            SettingsMenuPage::Routing | SettingsMenuPage::Connection | SettingsMenuPage::Interface,
            KeyCode::Backspace,
        ) => {
            model.settings_menu_selected = page.entry().map_or(0, SettingsMenuEntry::index);
            clear_settings_drafts(model);
            model.overlay = Overlay::SettingsMenu(SettingsMenuPage::Root);
        }
        (_, KeyCode::Char('q' | ' ') | KeyCode::Esc) => {
            clear_settings_drafts(model);
            model.overlay = Overlay::None;
        }
        _ => {}
    }
    vec![]
}

fn theme_slugs() -> Vec<String> {
    let mut out = Vec::new();
    if crate::omarchy::detect_omarchy_theme().is_some() {
        out.push(crate::config::profile::OMARCHY_THEME_SENTINEL.to_string());
    }
    out.extend(
        crate::ui::palette::Palette::bundled_names()
            .into_iter()
            .map(str::to_string),
    );
    out
}

fn open_settings_entry(model: &mut Model, entry: SettingsMenuEntry) {
    match entry {
        SettingsMenuEntry::Connection => open_connection_settings(model),
        SettingsMenuEntry::Interface => open_interface_settings(model),
        SettingsMenuEntry::Routing => open_routing_settings(model),
    }
}

fn open_routing_settings(model: &mut Model) {
    model.routing_settings_draft = None;
    model.settings_menu_selected = 0;
    model.overlay = Overlay::SettingsMenu(SettingsMenuPage::Routing);
}

fn open_interface_settings(model: &mut Model) {
    model.theme_draft = None;
    model.interface_settings_draft = None;
    model.settings_menu_selected = 0;
    model.overlay = Overlay::SettingsMenu(SettingsMenuPage::Interface);
}

fn cycle_interface_draft(model: &mut Model, forward: bool) {
    match model.settings_menu_selected {
        0 => {
            let slugs = theme_slugs();
            if slugs.is_empty() {
                return;
            }
            let shown = model
                .theme_draft
                .as_deref()
                .unwrap_or(&model.config.settings.theme);
            let next = match slugs.iter().position(|slug| slug == shown) {
                Some(current) if forward => (current + 1) % slugs.len(),
                Some(current) => (current + slugs.len() - 1) % slugs.len(),
                None => 0,
            };
            model.theme_draft = Some(slugs[next].clone());
        }
        1 => model.interface_settings_draft = Some(model.icon_set().next()),
        _ => {}
    }
}

fn commit_interface_settings(model: &mut Model) -> Vec<Effect> {
    let mut effects = vec![];
    if let Some(icons) = model.interface_settings_draft.take()
        && icons != model.config.settings.icons
    {
        model.config.settings.icons = icons;
        effects.push(Effect::SaveSettings);
    }
    if let Some(slug) = model.theme_draft.take()
        && slug != model.config.settings.theme
    {
        model.config.settings.theme = slug.clone();
        if effects.is_empty() {
            effects.push(Effect::SaveSettings);
        }
        push_status(
            &mut effects,
            model,
            StatusKey::Interface,
            AppStatus::Info(format!("Theme selected: {slug}")),
        );
    }
    effects
}

fn open_connection_settings(model: &mut Model) {
    model.connection_settings_draft = None;
    model.settings_menu_selected = 0;
    model.overlay = Overlay::SettingsMenu(SettingsMenuPage::Connection);
}

fn clear_settings_drafts(model: &mut Model) {
    model.routing_settings_draft = None;
    model.connection_settings_draft = None;
    model.interface_settings_draft = None;
    model.theme_draft = None;
}

fn cycle_routing_draft(model: &mut Model, forward: bool) {
    let modes = model.routing.mode_ids();
    if modes.is_empty() {
        return;
    }
    let shown = model.shown_routing_mode();
    let current = modes.iter().position(|id| *id == shown).unwrap_or(0);
    let next = if forward {
        (current + 1) % modes.len()
    } else {
        (current + modes.len() - 1) % modes.len()
    };
    let mode = modes[next].to_string();
    model.routing_settings_draft.get_or_insert_default().mode = Some(mode);
}

fn cycle_connection_draft(model: &mut Model) {
    let shown = model.shown_connection_settings();
    match model.settings_menu_selected {
        0 => {
            model
                .connection_settings_draft
                .get_or_insert_default()
                .auto_connect = Some(!shown.auto_connect);
        }
        1 if model.kill_switch_pending.is_none() => {
            model
                .connection_settings_draft
                .get_or_insert_default()
                .kill_switch = Some(!shown.kill_switch);
        }
        _ => {}
    }
}

pub(in crate::app::update) fn set_auto_connect(model: &mut Model, enabled: bool) -> Vec<Effect> {
    if enabled {
        if model.config.settings.auto_connect || model.auto_connect_pending {
            return vec![];
        }
        model.auto_connect_pending = true;
        return vec![Effect::CheckAutoConnectPolkit];
    }
    model.auto_connect_pending = false;
    if !model.config.settings.auto_connect {
        return vec![];
    }
    model.config.settings.auto_connect = false;
    let mut effects = vec![];
    push_status(
        &mut effects,
        model,
        StatusKey::AutoConnect,
        AppStatus::Info("Auto-connect disabled".into()),
    );
    effects.push(Effect::SaveSettings);
    effects
}

pub(in crate::app::update) fn set_kill_switch(model: &mut Model, enabled: bool) -> Vec<Effect> {
    if model.kill_switch_pending.is_some() || model.config.settings.kill_switch == enabled {
        return vec![];
    }
    model.kill_switch_pending = Some(enabled);
    let mut effects = vec![];
    push_status(
        &mut effects,
        model,
        StatusKey::KillSwitch,
        AppStatus::Info(format!(
            "{} kill switch…",
            if enabled { "Enabling" } else { "Disabling" }
        )),
    );
    effects.push(Effect::ApplyKillSwitch { enabled });
    effects
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::model::ConnectionSettingsDraft;
    use crate::app::msg::Msg;
    use crate::app::update::key::handle_key;
    use crate::app::update::key::sources::handle_sources;
    use crate::app::update::update;
    use crate::config::profile::IconSet;
    use crate::test_helpers::*;

    #[test]
    fn toggle_auto_connect() {
        let mut model = model_with_profiles(vec![]);
        assert!(!model.config.settings.auto_connect);
        let effects = handle_sources(&mut model, key('A'));
        assert!(!model.config.settings.auto_connect);
        assert!(model.auto_connect_pending);
        assert_eq!(effects, vec![Effect::CheckAutoConnectPolkit]);

        assert!(handle_sources(&mut model, key('A')).is_empty());

        update(&mut model, Msg::AutoConnectPolkitChecked { error: None });
        assert!(model.config.settings.auto_connect);
        assert!(model.status_text().contains("enabled"));

        handle_sources(&mut model, key('A'));
        let effects = handle_key(&mut model, key('y'));
        assert!(!model.config.settings.auto_connect);
        assert!(model.status_text().contains("disabled"));
        assert_eq!(
            effects,
            vec![app_log_info("Auto-connect disabled"), Effect::SaveSettings]
        );
    }

    #[test]
    fn toggle_kill_switch_emits_apply_effect_and_does_not_flip_bool() {
        let mut model = model_with_profiles(vec![]);
        assert!(!model.config.settings.kill_switch);

        let effects = handle_sources(&mut model, key('K'));
        assert!(!model.config.settings.kill_switch);
        assert_eq!(model.kill_switch_pending, Some(true));
        assert!(model.status_text().contains("Enabling"));
        assert_eq!(
            effects,
            vec![
                app_log_info("Enabling kill switch…"),
                Effect::ApplyKillSwitch { enabled: true },
            ]
        );
    }

    #[test]
    fn repeated_kill_switch_toggle_is_ignored_while_pending() {
        let mut model = model_with_profiles(vec![]);
        let first = handle_sources(&mut model, key('K'));
        let status = model.status.clone();

        let second = handle_sources(&mut model, key('K'));

        assert!(first.contains(&Effect::ApplyKillSwitch { enabled: true }));
        assert!(second.is_empty());
        assert_eq!(model.kill_switch_pending, Some(true));
        assert_eq!(model.status, status);
    }

    #[test]
    fn settings_menu_opens_routing_group_and_returns_to_root() {
        let mut model = model_with_profiles(vec![]);
        model.overlay = Overlay::SettingsMenu(SettingsMenuPage::Root);

        handle_key(&mut model, key('r'));
        assert_eq!(
            model.overlay,
            Overlay::SettingsMenu(SettingsMenuPage::Routing)
        );

        handle_key(&mut model, KeyEvent::from(KeyCode::Backspace));
        assert_eq!(model.overlay, Overlay::SettingsMenu(SettingsMenuPage::Root));
        assert_eq!(model.settings_menu_selected, 2);
    }

    #[test]
    fn settings_menu_connection_commits_all_drafts_and_stays_on_page() {
        let mut model = model_with_profiles(vec![]);
        model.overlay = Overlay::SettingsMenu(SettingsMenuPage::Root);

        assert!(handle_key(&mut model, key('c')).is_empty());
        assert_eq!(
            model.overlay,
            Overlay::SettingsMenu(SettingsMenuPage::Connection)
        );

        assert!(handle_key(&mut model, key('l')).is_empty());
        assert!(handle_key(&mut model, key('j')).is_empty());
        assert!(handle_key(&mut model, key('l')).is_empty());
        assert!(!model.config.settings.auto_connect);
        assert_eq!(model.kill_switch_pending, None);

        let effects = handle_key(&mut model, KeyEvent::from(KeyCode::Enter));
        assert!(effects.contains(&Effect::CheckAutoConnectPolkit));
        assert!(effects.contains(&Effect::ApplyKillSwitch { enabled: true }));
        assert!(!model.config.settings.auto_connect);
        assert!(model.auto_connect_pending);
        assert_eq!(model.kill_switch_pending, Some(true));
        assert_eq!(
            model.overlay,
            Overlay::SettingsMenu(SettingsMenuPage::Connection)
        );
        assert_eq!(model.settings_menu_selected, 1);
        assert_eq!(model.connection_settings_draft, None);

        assert!(handle_key(&mut model, key('k')).is_empty());
        assert!(handle_key(&mut model, key('l')).is_empty());
        assert_eq!(
            model.connection_settings_draft,
            Some(ConnectionSettingsDraft {
                auto_connect: Some(false),
                kill_switch: None,
            })
        );

        assert!(handle_key(&mut model, KeyEvent::from(KeyCode::Backspace)).is_empty());
        assert_eq!(model.overlay, Overlay::SettingsMenu(SettingsMenuPage::Root));
        assert_eq!(model.connection_settings_draft, None);
        assert_eq!(model.settings_menu_selected, 0);
    }

    #[test]
    fn settings_menu_interface_previews_and_saves_theme_and_icons() {
        let _guard = crate::test_helpers::ENV_LOCK.lock().unwrap();
        let slugs = theme_slugs();
        let mut model = model_with_profiles(vec![]);
        model.config.settings.theme = slugs[0].clone();
        model.overlay = Overlay::SettingsMenu(SettingsMenuPage::Root);

        assert!(handle_key(&mut model, key('i')).is_empty());
        assert_eq!(
            model.overlay,
            Overlay::SettingsMenu(SettingsMenuPage::Interface)
        );
        assert_eq!(model.theme_draft, None);
        assert_eq!(model.interface_settings_draft, None);

        assert!(handle_key(&mut model, key('h')).is_empty());
        assert_eq!(model.theme_draft.as_ref(), slugs.last());
        assert!(handle_key(&mut model, key('l')).is_empty());
        assert!(handle_key(&mut model, key('l')).is_empty());
        assert_eq!(model.theme_draft.as_ref(), slugs.get(1));

        assert!(handle_key(&mut model, key('j')).is_empty());
        assert!(handle_key(&mut model, key('l')).is_empty());
        assert_eq!(model.icon_set(), IconSet::Unicode);
        assert_eq!(model.config.settings.icons, IconSet::Nerd);
        assert_eq!(model.config.settings.theme, slugs[0]);

        let effects = handle_key(&mut model, KeyEvent::from(KeyCode::Enter));
        assert_eq!(
            effects
                .iter()
                .filter(|effect| matches!(effect, Effect::SaveSettings))
                .count(),
            1
        );
        assert!(effects.iter().any(|effect| matches!(
            effect,
            Effect::AppendAppLog { message, .. } if *message == format!("Theme selected: {}", slugs[1])
        )));
        assert_eq!(model.config.settings.theme, slugs[1]);
        assert_eq!(model.config.settings.icons, IconSet::Unicode);
        assert_eq!(model.theme_draft, None);
        assert_eq!(model.interface_settings_draft, None);
        assert_eq!(
            model.overlay,
            Overlay::SettingsMenu(SettingsMenuPage::Interface)
        );
        assert_eq!(model.settings_menu_selected, 1);
        assert!(handle_key(&mut model, KeyEvent::from(KeyCode::Enter)).is_empty());
    }

    #[test]
    fn settings_menu_interface_saves_icons_without_theme_status() {
        let mut model = model_with_profiles(vec![]);
        model.overlay = Overlay::SettingsMenu(SettingsMenuPage::Root);

        handle_key(&mut model, key('i'));
        handle_key(&mut model, key('j'));
        handle_key(&mut model, key('h'));
        let effects = handle_key(&mut model, KeyEvent::from(KeyCode::Enter));

        assert_eq!(effects, vec![Effect::SaveSettings]);
        assert_eq!(model.config.settings.icons, IconSet::Unicode);
    }

    #[test]
    fn settings_menu_interface_discards_drafts_on_close() {
        let _guard = crate::test_helpers::ENV_LOCK.lock().unwrap();
        let mut model = model_with_profiles(vec![]);
        let saved_theme = model.config.settings.theme.clone();
        model.overlay = Overlay::SettingsMenu(SettingsMenuPage::Root);

        handle_key(&mut model, key('i'));
        handle_key(&mut model, key('l'));
        handle_key(&mut model, key('j'));
        handle_key(&mut model, key('l'));
        assert!(handle_key(&mut model, KeyEvent::from(KeyCode::Esc)).is_empty());

        assert_eq!(model.overlay, Overlay::None);
        assert_eq!(model.theme_draft, None);
        assert_eq!(model.interface_settings_draft, None);
        assert_eq!(model.config.settings.theme, saved_theme);
        assert_eq!(model.icon_set(), IconSet::Nerd);
    }

    #[test]
    fn settings_menu_root_navigates_and_opens_selected_page() {
        let mut model = model_with_profiles(vec![]);
        handle_key(&mut model, key(' '));
        handle_key(&mut model, key('j'));
        handle_key(&mut model, key('j'));
        handle_key(&mut model, key('j'));
        handle_key(&mut model, KeyEvent::from(KeyCode::Enter));

        assert_eq!(
            model.overlay,
            Overlay::SettingsMenu(SettingsMenuPage::Routing)
        );
        assert_eq!(model.settings_menu_selected, 0);
        assert!(model.routing_settings_draft.is_none());
    }

    #[test]
    fn connection_menu_does_not_replace_pending_kill_switch_target() {
        let mut model = model_with_profiles(vec![]);
        model.kill_switch_pending = Some(true);
        model.overlay = Overlay::SettingsMenu(SettingsMenuPage::Root);

        handle_key(&mut model, key('c'));
        handle_key(&mut model, key('j'));
        handle_key(&mut model, key('l'));
        let effects = handle_key(&mut model, KeyEvent::from(KeyCode::Enter));

        assert_eq!(model.kill_switch_pending, Some(true));
        assert!(
            !effects
                .iter()
                .any(|effect| matches!(effect, Effect::ApplyKillSwitch { .. }))
        );
    }

    #[test]
    fn blocked_kill_switch_toggle_after_apply_creates_no_draft() {
        let mut model = model_with_profiles(vec![]);
        model.overlay = Overlay::SettingsMenu(SettingsMenuPage::Root);
        handle_key(&mut model, key('c'));
        handle_key(&mut model, key('j'));
        handle_key(&mut model, key('l'));
        handle_key(&mut model, KeyEvent::from(KeyCode::Enter));

        handle_key(&mut model, key('l'));
        update(
            &mut model,
            Msg::KillSwitchApplied {
                enabled: true,
                error: Some(crate::app::msg::IpcError::new("helper failed")),
            },
        );

        assert_eq!(model.connection_settings_draft, None);
        assert!(!model.connection_settings().kill_switch);
    }

    #[test]
    fn auto_connect_edit_during_kill_switch_apply_leaves_kill_switch_untouched() {
        let mut model = model_with_profiles(vec![]);
        model.overlay = Overlay::SettingsMenu(SettingsMenuPage::Root);
        handle_key(&mut model, key('c'));
        handle_key(&mut model, key('j'));
        handle_key(&mut model, key('l'));
        handle_key(&mut model, KeyEvent::from(KeyCode::Enter));

        handle_key(&mut model, key('k'));
        handle_key(&mut model, key('l'));
        update(
            &mut model,
            Msg::KillSwitchApplied {
                enabled: true,
                error: Some(crate::app::msg::IpcError::new("helper failed")),
            },
        );
        assert!(!model.shown_connection_settings().kill_switch);

        let effects = handle_key(&mut model, KeyEvent::from(KeyCode::Enter));
        assert_eq!(effects, vec![Effect::CheckAutoConnectPolkit]);
    }

    #[test]
    fn settings_menu_has_no_separate_dns_shortcut() {
        let mut model = model_with_profiles(vec![]);
        model.overlay = Overlay::SettingsMenu(SettingsMenuPage::Root);
        handle_key(&mut model, key('d'));
        assert_eq!(model.overlay, Overlay::SettingsMenu(SettingsMenuPage::Root));
    }

    #[test]
    fn settings_routing_menu_ignores_letter_shortcuts() {
        for shortcut in ['m', 'r', 's'] {
            let mut model = model_with_profiles(vec![]);
            model.overlay = Overlay::SettingsMenu(SettingsMenuPage::Root);
            handle_key(&mut model, key('r'));
            handle_key(&mut model, key(shortcut));
            assert_eq!(
                model.overlay,
                Overlay::SettingsMenu(SettingsMenuPage::Routing)
            );
            assert_eq!(model.settings_menu_selected, 0);
        }
    }

    #[test]
    fn dns_and_rules_stay_with_each_mode_until_cancelled() {
        use crate::app::model::DnsRow;
        let mut model = model_with_profiles(vec![]);
        model
            .routing
            .add_region_modes(crate::config::profile::GeoRegion::Ru);
        model.overlay = Overlay::SettingsMenu(SettingsMenuPage::Root);
        for c in "rjlkljjljjl".chars() {
            handle_key(&mut model, key(c));
        }
        assert_eq!(model.shown_routing_mode(), "bypass_ru");
        let direct = model.shown_dns().direct.clone();
        assert_ne!(direct, "yandex_doh");
        assert!(model.shown_dns().fakeip_enabled);
        for c in "jjl".chars() {
            handle_key(&mut model, key(c));
        }
        assert!(!model.dns_rows().contains(&DnsRow::Direct));
        handle_key(&mut model, key('h'));
        assert!(model.dns_rows().contains(&DnsRow::Direct));
        let edit = model.routing_rules_edit().unwrap();
        let global = &edit.edited.mode("global").unwrap().dns;
        assert_eq!(global.proxy, "google_dot");
        assert_eq!(global.direct, "cloudflare_doh");
        assert_eq!(
            global.server_resolver,
            edit.base.mode("global").unwrap().dns.server_resolver
        );
        assert_eq!(edit.edited.mode("bypass_ru").unwrap().dns.direct, direct);
        assert_eq!(edit.selected_mode.as_deref(), Some("bypass_ru"));
        handle_key(&mut model, key('q'));
        assert!(model.routing_settings_draft.is_none());
        assert_eq!(model.routing, edit.base);
    }

    #[test]
    fn settings_routing_cycles_every_mode_of_routing_json() {
        let mut model = model_with_profiles(vec![]);
        model
            .routing
            .add_region_modes(crate::config::profile::GeoRegion::Ru);
        model
            .routing
            .add_region_modes(crate::config::profile::GeoRegion::Cn);
        model.config.settings.geo_routing.set_mode("bypass_ru");
        model.overlay = Overlay::SettingsMenu(SettingsMenuPage::Root);
        handle_key(&mut model, key('r'));

        handle_key(&mut model, key('l'));
        assert_eq!(model.shown_routing_mode(), "bypass_cn");
        handle_key(&mut model, key('l'));
        assert_eq!(model.shown_routing_mode(), "global");
        handle_key(&mut model, key('h'));
        assert_eq!(model.shown_routing_mode(), "bypass_cn");
        assert_eq!(model.config.settings.geo_routing.mode, "bypass_ru");
    }

    #[test]
    fn settings_routing_moves_through_the_rules_and_changes_the_mode_only_on_mode() {
        let mut model = model_with_profiles(vec![]);
        model
            .routing
            .add_region_modes(crate::config::profile::GeoRegion::Ru);
        model.config.settings.geo_routing.set_mode("bypass_ru");
        model.overlay = Overlay::SettingsMenu(SettingsMenuPage::Root);
        handle_key(&mut model, key('r'));
        let rules = model.shown_mode_rules().len();

        handle_key(&mut model, key('G'));
        assert_eq!(model.settings_menu_selected, rules + model.first_rule_row());
        assert_eq!(
            model.routing_settings_row(),
            crate::app::model::RoutingSettingsRow::Final
        );
        handle_key(&mut model, key('j'));
        assert_eq!(model.settings_menu_selected, rules + model.first_rule_row());

        handle_key(&mut model, key('k'));
        assert_eq!(
            model.routing_settings_row(),
            crate::app::model::RoutingSettingsRow::Rule(rules - 1)
        );
        handle_key(&mut model, key('l'));
        assert_eq!(model.shown_routing_mode(), "bypass_ru");
        assert_eq!(
            model.routing_settings_draft.and_then(|draft| draft.mode),
            None
        );
    }

    #[test]
    fn a_selection_past_the_rules_of_a_shorter_mode_moves_back_onto_them() {
        let mut model = model_with_profiles(vec![]);
        model
            .routing
            .add_region_modes(crate::config::profile::GeoRegion::Ru);
        model.config.settings.geo_routing.set_mode("bypass_ru");
        model.overlay = Overlay::SettingsMenu(SettingsMenuPage::Root);
        handle_key(&mut model, key('r'));
        handle_key(&mut model, key('G'));

        model.config.settings.geo_routing.set_mode("global");
        assert_eq!(
            model.routing_settings_row(),
            crate::app::model::RoutingSettingsRow::Final
        );
        handle_key(&mut model, key('k'));
        assert_eq!(model.settings_menu_selected, model.first_rule_row() - 1);
    }

    fn routing_page_on_second_rule() -> Model {
        let mut model = model_with_profiles(vec![]);
        model
            .routing
            .add_region_modes(crate::config::profile::GeoRegion::Ru);
        model
            .routing
            .add_region_modes(crate::config::profile::GeoRegion::Cn);
        model.config.settings.geo_routing.set_mode("bypass_ru");
        model.overlay = Overlay::SettingsMenu(SettingsMenuPage::Routing);
        model.settings_menu_selected = model.first_rule_row() + 1;
        model
    }

    #[test]
    fn alt_with_a_vertical_key_moves_the_selected_rule() {
        for (code, direction) in [
            (KeyCode::Char('j'), Direction::Down),
            (KeyCode::Down, Direction::Down),
            (KeyCode::Char('k'), Direction::Up),
            (KeyCode::Up, Direction::Up),
        ] {
            let mut model = routing_page_on_second_rule();
            let mut expected = routing_page_on_second_rule();

            handle_key(&mut model, KeyEvent::new(code, KeyModifiers::ALT));
            move_selected_rule(&mut expected, direction);

            assert_eq!(
                model.routing_settings_draft,
                expected.routing_settings_draft
            );
            assert_eq!(
                model.settings_menu_selected,
                expected.settings_menu_selected
            );
        }
    }

    #[test]
    fn a_horizontal_key_on_a_rule_cycles_its_route() {
        for (code, forward) in [
            (KeyCode::Char('l'), true),
            (KeyCode::Right, true),
            (KeyCode::Char('h'), false),
            (KeyCode::Left, false),
        ] {
            let mut model = routing_page_on_second_rule();
            let mut expected = routing_page_on_second_rule();

            handle_key(&mut model, KeyEvent::from(code));
            cycle_selected_rule_route(&mut expected, forward);

            assert_eq!(
                model.routing_settings_draft,
                expected.routing_settings_draft
            );
        }
    }

    #[test]
    fn d_deletes_the_selected_rule() {
        let mut model = routing_page_on_second_rule();
        let mut expected = routing_page_on_second_rule();

        handle_key(&mut model, key('d'));
        delete_selected_rule(&mut expected);

        assert_eq!(
            model.routing_settings_draft,
            expected.routing_settings_draft
        );
    }

    #[test]
    fn enter_applies_the_drafted_mode_and_keeps_the_moved_rules() {
        let mut model = routing_page_on_second_rule();
        move_selected_rule(&mut model, Direction::Down);
        let moved = model.routing_settings_draft.clone().unwrap().mode_rules;

        assert!(handle_key(&mut model, KeyEvent::from(KeyCode::Enter)).is_empty());
        model.routing_settings_draft.as_mut().unwrap().mode = Some("bypass_cn".into());
        assert!(!handle_key(&mut model, KeyEvent::from(KeyCode::Enter)).is_empty());

        assert_eq!(model.config.settings.geo_routing.mode, "bypass_cn");
        assert_eq!(
            model.routing_settings_draft,
            Some(crate::app::model::RoutingSettingsDraft {
                mode: None,
                mode_dns: Default::default(),
                mode_rules: moved,
            })
        );
    }

    #[test]
    fn repeated_routing_enter_keeps_the_mode_merged_from_disk() {
        let mut model = model_with_profiles(vec![]);
        model
            .routing
            .add_region_modes(crate::config::profile::GeoRegion::Ru);
        model
            .routing
            .add_region_modes(crate::config::profile::GeoRegion::Cn);
        model.overlay = Overlay::SettingsMenu(SettingsMenuPage::Root);
        handle_key(&mut model, key('r'));
        handle_key(&mut model, key('l'));
        handle_key(&mut model, KeyEvent::from(KeyCode::Enter));

        let mut merged = model.config.clone();
        merged.settings.geo_routing.set_mode("bypass_cn");
        model.replace_config_preserving_selection(merged);

        assert!(handle_key(&mut model, KeyEvent::from(KeyCode::Enter)).is_empty());
        assert_eq!(
            model.config.settings.geo_routing.mode(&model.routing),
            "bypass_cn"
        );
    }

    #[test]
    fn settings_menu_closes_or_ignores_keys_as_expected() {
        for code in [KeyCode::Char('q'), KeyCode::Esc] {
            let mut model = model_with_profiles(vec![]);
            model.overlay = Overlay::SettingsMenu(SettingsMenuPage::Root);
            handle_key(&mut model, KeyEvent::from(code));
            assert_eq!(model.overlay, Overlay::None);
        }

        for code in [KeyCode::Backspace, KeyCode::Char('x')] {
            let mut model = model_with_profiles(vec![]);
            model.overlay = Overlay::SettingsMenu(SettingsMenuPage::Root);
            handle_key(&mut model, KeyEvent::from(code));
            assert_eq!(model.overlay, Overlay::SettingsMenu(SettingsMenuPage::Root));
        }
    }

    #[test]
    fn space_closes_each_settings_page() {
        for entry in SettingsMenuEntry::ALL {
            let mut model = model_with_profiles(vec![]);
            handle_key(&mut model, key(' '));
            handle_key(&mut model, key(entry.key()));

            assert!(handle_key(&mut model, key(' ')).is_empty());
            assert_eq!(model.overlay, Overlay::None, "{entry:?}");
        }
    }

    #[test]
    fn backspace_returns_from_settings_overlays_and_discards_drafts() {
        let mut routing = model_with_profiles(vec![]);
        routing.overlay = Overlay::SettingsMenu(SettingsMenuPage::Root);
        handle_key(&mut routing, key('r'));
        handle_key(&mut routing, key('l'));
        handle_key(&mut routing, KeyEvent::from(KeyCode::Backspace));
        assert_eq!(
            routing.overlay,
            Overlay::SettingsMenu(SettingsMenuPage::Root)
        );
        assert_eq!(routing.routing_settings_draft, None);
        assert_eq!(routing.settings_menu_selected, 2);

        let _guard = crate::test_helpers::ENV_LOCK.lock().unwrap();
        let mut interface = model_with_profiles(vec![]);
        interface.overlay = Overlay::SettingsMenu(SettingsMenuPage::Root);
        handle_key(&mut interface, key('i'));
        handle_key(&mut interface, key('l'));
        handle_key(&mut interface, key('j'));
        handle_key(&mut interface, key('l'));
        handle_key(&mut interface, KeyEvent::from(KeyCode::Backspace));
        assert_eq!(
            interface.overlay,
            Overlay::SettingsMenu(SettingsMenuPage::Root)
        );
        assert_eq!(interface.theme_draft, None);
        assert_eq!(interface.interface_settings_draft, None);
        assert_eq!(interface.settings_menu_selected, 1);
    }

    #[test]
    fn enter_applies_and_keeps_the_settings_page_open() {
        let mut routing = model_with_profiles(vec![]);
        routing
            .routing
            .add_region_modes(crate::config::profile::GeoRegion::Ru);
        routing.overlay = Overlay::SettingsMenu(SettingsMenuPage::Root);
        handle_key(&mut routing, key('r'));
        handle_key(&mut routing, key('l'));
        let effects = handle_key(&mut routing, KeyEvent::from(KeyCode::Enter));
        assert_eq!(
            routing.overlay,
            Overlay::SettingsMenu(SettingsMenuPage::Routing)
        );
        assert_eq!(
            routing.config.settings.geo_routing.mode(&routing.routing),
            "bypass_ru"
        );
        assert_eq!(
            effects
                .iter()
                .filter(|effect| matches!(effect, Effect::SaveSettings))
                .count(),
            1
        );
        assert_eq!(routing.routing_settings_draft, None);

        let _guard = crate::test_helpers::ENV_LOCK.lock().unwrap();
        let mut theme = model_with_profiles(vec![]);
        theme.overlay = Overlay::SettingsMenu(SettingsMenuPage::Root);
        handle_key(&mut theme, key('i'));
        handle_key(&mut theme, key('l'));
        let selected_theme = theme.theme_draft.clone().unwrap();
        handle_key(&mut theme, KeyEvent::from(KeyCode::Enter));
        assert_eq!(
            theme.overlay,
            Overlay::SettingsMenu(SettingsMenuPage::Interface)
        );
        assert_eq!(theme.config.settings.theme, selected_theme);
        assert_eq!(theme.theme_draft, None);
    }
}
