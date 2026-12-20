use crate::app::effect::Effect;
use crate::app::model::{AppStatus, ConnectionState, Model, StatusKey};
use crate::config::profile::{ConfigFile, Profile};
use uuid::Uuid;

use crate::app::update::connection::reconnect_with_new_settings;
use crate::app::update::routing::download_missing_selectable_rule_sets;
use crate::app::update::status::{
    DownloadKind, download_allowed, push_download_blocked, push_status,
};
use crate::config::routing::RoutingConfig;
use crate::route_plan::RoutePlan;

pub(crate) fn handle_config_reloaded(
    model: &mut Model,
    result: Result<crate::config::profile::Config, crate::app::msg::IpcError>,
) -> Vec<Effect> {
    if result.is_ok() {
        model.profiles_persistence = Default::default();
        model.settings_persistence = Default::default();
    }
    apply_config(model, result)
}

pub(crate) fn handle_config_edit_saved(
    model: &mut Model,
    file: ConfigFile,
    config: crate::config::profile::Config,
) -> Vec<Effect> {
    *model.persistence_mut(file) = Default::default();
    apply_config(model, Ok(config))
}

pub(crate) fn handle_config_repaired(
    model: &mut Model,
    mut config: crate::config::profile::Config,
    routing: RoutingConfig,
) -> Vec<Effect> {
    let old_selectable = model.selectable_rule_sets();
    config.settings.kill_switch = model.config.settings.kill_switch;
    model.profiles_persistence = Default::default();
    model.settings_persistence = Default::default();
    model.config_issue = None;
    model.routing_error = None;
    model.replace_config_preserving_selection(config);
    keep_declared_routing_drafts(model, &routing);
    model.routing = routing;
    let mut effects = vec![Effect::BroadcastState];
    if model.selectable_rule_sets() != old_selectable {
        effects.push(Effect::RefreshRuleSetStates);
    }
    push_status(
        &mut effects,
        model,
        StatusKey::Config,
        AppStatus::Info("Configuration repaired. Connecting is allowed again.".into()),
    );
    effects
}

fn apply_config(
    model: &mut Model,
    result: Result<crate::config::profile::Config, crate::app::msg::IpcError>,
) -> Vec<Effect> {
    match result {
        Ok(mut config) => {
            let old_settings = model.config.settings.clone();
            let kill_switch_ignored = config.settings.kill_switch != old_settings.kill_switch;
            config.settings.kill_switch = old_settings.kill_switch;
            let runtime_settings_changed =
                connection_settings_changed(&old_settings, &config.settings, &model.routing);
            let active_profile_changed = model.active_profile_id.is_some_and(|id| {
                profile_runtime_changed_for_id(&model.config.profiles, &config.profiles, id)
            });
            let connecting_profile_changed = model.connecting_profile_id.is_some_and(|id| {
                profile_runtime_changed_for_id(&model.config.profiles, &config.profiles, id)
            });
            let active_missing = model.connection == ConnectionState::Connected
                && model
                    .active_profile_id
                    .is_some_and(|id| !config.profiles.iter().any(|profile| profile.id == id));
            let connecting_missing = matches!(
                model.connection,
                ConnectionState::Connecting | ConnectionState::ConnectPending
            ) && model
                .connecting_profile_id
                .is_some_and(|id| !config.profiles.iter().any(|profile| profile.id == id));
            model.replace_config_preserving_selection(config);
            let mut effects = vec![Effect::BroadcastState];
            if active_missing || connecting_missing {
                effects.push(Effect::Disconnect);
            } else {
                let runtime_changed = runtime_settings_changed
                    || match model.connection {
                        ConnectionState::Connected => active_profile_changed,
                        ConnectionState::Connecting | ConnectionState::ConnectPending => {
                            connecting_profile_changed
                        }
                        _ => false,
                    };
                if runtime_changed {
                    match model.connection {
                        ConnectionState::Connected | ConnectionState::ConnectPending => {
                            reconnect_with_new_settings(model, &mut effects);
                        }
                        ConnectionState::Connecting | ConnectionState::Idle => {}
                    }
                }
            }
            let reconnecting = model.connection == ConnectionState::Connecting
                && (active_profile_changed
                    || connecting_profile_changed
                    || runtime_settings_changed);
            let status = if kill_switch_ignored && reconnecting {
                "Kill switch edit ignored (use K); configuration changed — reconnecting"
            } else if kill_switch_ignored {
                "Kill switch edit ignored — use K to change it"
            } else if reconnecting {
                "Configuration changed — reconnecting"
            } else {
                "Configuration reloaded"
            };
            push_status(
                &mut effects,
                model,
                StatusKey::Config,
                AppStatus::Info(status.into()),
            );
            effects
        }
        Err(e) => {
            let mut effects = vec![Effect::BroadcastState];
            push_status(
                &mut effects,
                model,
                StatusKey::Config,
                AppStatus::Error(format!("Configuration reload failed: {}", e)),
            );
            effects
        }
    }
}

pub(crate) fn handle_routing_edit_saved(
    model: &mut Model,
    routing: RoutingConfig,
    settings: Option<crate::config::profile::Config>,
) -> Vec<Effect> {
    if let Some(draft) = &mut model.routing_settings_draft {
        draft.mode_rules.clear();
        draft.mode_dns.clear();
    }
    if settings.is_some() {
        model.routing_settings_draft = None;
    }
    model.drop_empty_routing_settings_draft();
    apply_routing(model, Ok(routing), settings)
}

pub(crate) fn handle_routing_reloaded(
    model: &mut Model,
    result: Result<RoutingConfig, crate::app::msg::IpcError>,
) -> Vec<Effect> {
    apply_routing(model, result, None)
}

fn apply_routing(
    model: &mut Model,
    result: Result<RoutingConfig, crate::app::msg::IpcError>,
    settings: Option<crate::config::profile::Config>,
) -> Vec<Effect> {
    let mut effects = vec![Effect::BroadcastState];
    let routing = match result {
        Ok(routing) => routing,
        Err(e) => {
            model.routing_error = Some(e.to_string());
            if let Some(draft) = &mut model.routing_settings_draft {
                draft.mode_rules.clear();
                draft.mode_dns.clear();
            }
            push_status(
                &mut effects,
                model,
                StatusKey::Config,
                AppStatus::Error(format!(
                    "Routing configuration reload failed; new connections are blocked until routing.json is fixed (Space r e): {e}"
                )),
            );
            return effects;
        }
    };
    if model.routing_error.take().is_some() {
        push_status(
            &mut effects,
            model,
            StatusKey::Config,
            AppStatus::Info("Routing configuration loaded; connecting is allowed again".into()),
        );
    }
    keep_declared_routing_drafts(model, &routing);
    let old_plan = RoutePlan::for_settings(&model.config.settings, &model.routing);
    let old_dns = model.routing.active_dns(&model.config.settings);
    let old_selectable = model.selectable_rule_sets();
    let mut runtime_changed = false;
    if let Some(config) = settings {
        runtime_changed =
            connection_settings_changed(&model.config.settings, &config.settings, &routing);
        model.replace_config_preserving_selection(config);
    }
    model.routing = routing;
    runtime_changed |= old_dns != model.routing.active_dns(&model.config.settings);
    if model.selectable_rule_sets() != old_selectable {
        effects.push(Effect::RefreshRuleSetStates);
        if download_allowed(model) {
            effects.extend(download_missing_selectable_rule_sets(model));
        } else {
            push_download_blocked(&mut effects, model, DownloadKind::Geo);
        }
    }
    let new_plan = RoutePlan::for_settings(&model.config.settings, &model.routing);
    let awaits_download = new_plan
        .rule_sets()
        .filter(|rule_set| !old_plan.rule_sets().any(|old| old.url == rule_set.url))
        .any(|rule_set| downloads(&effects, rule_set));
    if (runtime_changed || new_plan != old_plan)
        && !awaits_download
        && reconnect_with_new_settings(model, &mut effects)
    {
        model
            .logs
            .push_back("Routing configuration changed — reconnecting".into());
    }
    effects
}

fn keep_declared_routing_drafts(model: &mut Model, routing: &RoutingConfig) {
    if let Some(draft) = &mut model.routing_settings_draft {
        if draft
            .mode
            .as_deref()
            .is_some_and(|mode| !routing.declares(mode))
        {
            draft.mode = None;
        }
        draft.mode_dns.retain(|id, _| routing.declares(id));
        draft
            .mode_rules
            .retain(|mode, _| routing.mode(mode).is_some());
    }
}

pub(crate) fn handle_region_modes_saved(
    model: &mut Model,
    region: crate::config::profile::GeoRegion,
    result: Result<RoutingConfig, crate::app::msg::IpcError>,
) -> Vec<Effect> {
    if let Err(e) = &result {
        let mut effects = vec![Effect::BroadcastState];
        push_status(
            &mut effects,
            model,
            StatusKey::Config,
            AppStatus::Error(format!(
                "Routing modes of region {} were not saved to routing.json: {e}",
                region.code_upper()
            )),
        );
        return effects;
    }
    handle_routing_reloaded(model, result)
}

fn downloads(effects: &[Effect], rule_set: &crate::geo::RuleSet) -> bool {
    effects.iter().any(|effect| {
        matches!(effect, Effect::DownloadRuleSets { rule_sets, .. }
            if rule_sets.iter().any(|queued| queued.key() == rule_set.key()))
    })
}

fn profile_runtime_changed_for_id(old: &[Profile], new: &[Profile], id: Uuid) -> bool {
    let old = old.iter().find(|profile| profile.id == id);
    let new = new.iter().find(|profile| profile.id == id);
    match (old, new) {
        (Some(old), Some(new)) => profile_runtime_changed(old, new),
        _ => false,
    }
}

pub(in crate::app::update) fn profile_runtime_changed(old: &Profile, new: &Profile) -> bool {
    old.address != new.address
        || old.port != new.port
        || old.config != new.config
        || old.share_link_params != new.share_link_params
}

fn connection_settings_changed(
    old: &crate::config::profile::Settings,
    new: &crate::config::profile::Settings,
    routing: &RoutingConfig,
) -> bool {
    old.tun_interface != new.tun_interface
        || old.geo_routing.mode(routing) != new.geo_routing.mode(routing)
        || old.logs.level != new.logs.level
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::msg::Msg;
    use crate::app::update::connection::queue_connect;
    use crate::app::update::tick::handle_tick;
    use crate::app::update::update;
    use crate::config::profile::GeoRegion;
    use crate::test_helpers::*;

    #[test]
    fn a_saved_edit_resets_only_the_state_of_its_own_file() {
        let mut model = model_with_profiles(vec![]);
        let config = model.config.clone();
        model.settings_persistence.unsaved_merge_base = Some(config.clone());
        model.profiles_persistence.unsaved_merge_base = Some(config.clone());

        handle_config_edit_saved(&mut model, ConfigFile::Profiles, config.clone());

        assert_eq!(model.profiles_persistence, Default::default());
        assert_eq!(model.settings_persistence.unsaved_merge_base, Some(config));
    }

    #[test]
    fn config_reloaded_updates_model() {
        let mut model = model_with_profiles(vec![Profile::new_vless(
            "A".to_string(),
            "1.1.1.1".to_string(),
            443,
            "u1".to_string(),
        )]);
        model.routing.add_region_modes(GeoRegion::Ru);
        let config = model.config.clone();
        model.settings_persistence.blocked = true;
        model.profiles_persistence.unsaved_merge_base = Some(config.clone());
        let effects = update(&mut model, Msg::ConfigReloaded(Box::new(Ok(config))));
        assert_eq!(model.settings_persistence, Default::default());
        assert_eq!(model.profiles_persistence, Default::default());
        assert_eq!(
            effects,
            vec![
                Effect::BroadcastState,
                app_log_info("Configuration reloaded")
            ]
        );
    }

    fn reload_routing(model: &mut Model, routing: RoutingConfig) -> Vec<Effect> {
        update(model, Msg::RoutingReloaded(Box::new(Ok(routing))))
    }

    fn connected_with_dns() -> Model {
        let profile = Profile::new_vless("A".into(), "vpn.example".into(), 443, "u1".into());
        let id = profile.id;
        let mut model = model_with_profiles(vec![profile]);
        model.routing.add_region_modes(GeoRegion::Ru);
        model.routing.dns_presets = serde_json::from_value(serde_json::json!([{"name":"home","servers":[{"type":"udp","tag":"remote","server":"192.168.1.2"}],"final_server":"remote"}])).unwrap();
        model.connection = ConnectionState::Connected;
        model.active_profile_id = Some(id);
        model
    }

    #[test]
    fn reload_compares_used_dns_including_the_contents_of_a_preset() {
        for change in [
            "server",
            "rules",
            "proxy",
            "bootstrap",
            "fakeip",
            "direct",
            "inactive",
        ] {
            let mut model = connected_with_dns();
            if matches!(change, "server" | "rules") {
                model.routing.modes[0].dns.proxy = "home".into();
            }
            let mut routing = model.routing.clone();
            match change {
                "server" | "inactive" => {
                    routing.dns_presets[0].servers[0] = serde_json::from_value(serde_json::json!({"type":"udp","tag":"remote","server":"192.168.1.3"})).unwrap();
                    routing.modes[1].dns.fakeip_enabled = true;
                    routing.modes[0].dns.direct = "home".into();
                }
                "rules" => routing.dns_presets[0].rules.push(serde_json::from_value(serde_json::json!({"domain":["test.example"],"server":"remote","disable_cache":true})).unwrap()),
                "proxy" => routing.modes[0].dns.proxy="home".into(),
                "bootstrap" => routing.modes[0].dns.server_resolver="home".into(),
                "direct" => {
                    model.config.settings.geo_routing.set_mode("bypass_ru");
                    routing.modes[1].dns.direct="home".into();
                }
                _ => routing.modes[0].dns.fakeip_enabled=true,
            }
            reload_routing(&mut model, routing);
            assert_eq!(
                model.connection == ConnectionState::Connecting,
                change != "inactive",
                "{change}"
            );
        }
    }

    #[test]
    fn applying_mode_dns_and_rule_order_queues_one_connection() {
        let mut model = connected_with_dns();
        let mut config = model.config.clone();
        config.settings.geo_routing.set_mode("bypass_ru");
        let mut routing = model.routing.clone();
        routing.modes[1].rules.swap(0, 1);
        routing.modes[1].dns.proxy = "home".into();
        let attempt = model.connect_attempt_id;
        handle_routing_edit_saved(&mut model, routing, Some(config));
        assert_eq!(model.connect_attempt_id, attempt + 1);
    }

    #[test]
    fn a_reloaded_rule_set_url_downloads_before_it_reconnects() {
        let profile = Profile::new_vless("A".into(), "1.1.1.1".into(), 443, "u1".into());
        let profile_id = profile.id;
        let mut model = model_with_profiles(vec![profile]);
        model.routing.add_region_modes(GeoRegion::Ru);
        model.config.settings.geo_routing.set_mode("bypass_ru");
        model.connection = ConnectionState::Connected;
        model.active_profile_id = Some(profile_id);
        let mut routing = model.routing.clone();
        routing.rule_sets.get_mut("geoip-ru").unwrap().url =
            "https://mirror.example/geoip-ru.srs".into();

        let effects = reload_routing(&mut model, routing.clone());

        assert_eq!(model.routing, routing);
        assert!(effects.contains(&Effect::RefreshRuleSetStates));
        assert!(downloads_rule_sets(&effects));
        assert_eq!(model.connection, ConnectionState::Connected);
    }

    #[test]
    fn a_reloaded_rule_set_kind_reconnects_at_once() {
        let profile = Profile::new_vless("A".into(), "1.1.1.1".into(), 443, "u1".into());
        let profile_id = profile.id;
        let mut model = model_with_profiles(vec![profile]);
        model.routing.add_region_modes(GeoRegion::Ru);
        model.config.settings.geo_routing.set_mode("bypass_ru");
        model.connection = ConnectionState::Connected;
        model.active_profile_id = Some(profile_id);
        let mut routing = model.routing.clone();
        routing.rule_sets.get_mut("geoip-ru").unwrap().kind =
            crate::config::routing::RuleSetKind::Geosite;

        reload_routing(&mut model, routing);

        assert_eq!(model.connection, ConnectionState::Connecting);
    }

    #[test]
    fn a_reloaded_rule_set_no_mode_routes_changes_nothing_else() {
        let mut model = model_with_profiles(vec![]);
        model.routing.add_region_modes(GeoRegion::Ru);
        let mut routing = model.routing.clone();
        routing.rule_sets.insert(
            "ads".into(),
            crate::config::routing::RuleSetSource {
                kind: crate::config::routing::RuleSetKind::Geosite,
                url: "https://example.com/ads.srs".into(),
            },
        );

        let effects = reload_routing(&mut model, routing.clone());

        assert_eq!(model.routing, routing);
        assert_eq!(effects, vec![Effect::BroadcastState]);
    }

    #[test]
    fn a_failed_routing_reload_keeps_the_connection_and_blocks_new_ones() {
        let mut model = model_with_profiles(vec![Profile::new_vless(
            "A".into(),
            "1.1.1.1".into(),
            443,
            "u1".into(),
        )]);
        let profile_id = model.config.profiles[0].id;
        model.connection = ConnectionState::Connected;
        model.active_profile_id = Some(profile_id);
        model.routing.rule_sets.remove("geoip-ir");
        let before = model.routing.clone();
        model.routing_settings_draft = Some(crate::app::model::RoutingSettingsDraft {
            mode: Some("global".into()),
            mode_dns: Default::default(),
            mode_rules: [(
                "global".to_string(),
                crate::app::model::ModeRulesDraft {
                    saved: vec![],
                    rules: vec![],
                },
            )]
            .into(),
        });

        let effects = update(
            &mut model,
            Msg::RoutingReloaded(Box::new(Err(crate::app::msg::IpcError::new("bad url")))),
        );

        assert_eq!(model.routing, before);
        assert_eq!(
            model.routing_settings_draft,
            Some(crate::app::model::RoutingSettingsDraft {
                mode: Some("global".into()),
                ..Default::default()
            })
        );
        assert_eq!(model.routing_error.as_deref(), Some("bad url"));
        assert_eq!(model.connection, ConnectionState::Connected);
        assert_eq!(
            effects,
            vec![
                Effect::BroadcastState,
                app_log_error(
                    "Routing configuration reload failed; new connections are blocked until routing.json is fixed (Space r e): bad url"
                ),
            ]
        );
    }

    #[test]
    fn a_routing_reload_drops_the_drafts_of_a_mode_the_file_no_longer_has() {
        let mut model = model_with_profiles(vec![]);
        model.routing.add_region_modes(GeoRegion::Ir);
        model.routing.add_region_modes(GeoRegion::Ru);
        let mut routing = model.routing.clone();
        let order = |mode: &str| {
            let rules = routing.mode(mode).unwrap().rules.clone();
            let draft = crate::app::model::ModeRulesDraft {
                saved: rules.clone(),
                rules: rules.into_iter().rev().collect(),
            };
            (mode.to_string(), draft)
        };
        model.routing_settings_draft = Some(crate::app::model::RoutingSettingsDraft {
            mode: Some("bypass_ir".into()),
            mode_dns: Default::default(),
            mode_rules: [order("bypass_ir"), order("bypass_ru")].into(),
        });
        let drafted_modes = |model: &Model| {
            let draft = model.routing_settings_draft.as_ref().unwrap();
            (
                draft.mode.clone(),
                draft.mode_rules.keys().cloned().collect::<Vec<_>>(),
            )
        };

        update(
            &mut model,
            Msg::RoutingReloaded(Box::new(Ok(routing.clone()))),
        );
        assert_eq!(
            drafted_modes(&model),
            (
                Some("bypass_ir".into()),
                vec!["bypass_ir".into(), "bypass_ru".into()]
            )
        );

        routing.modes.retain(|mode| mode.id != "bypass_ir");
        update(&mut model, Msg::RoutingReloaded(Box::new(Ok(routing))));
        assert_eq!(drafted_modes(&model), (None, vec!["bypass_ru".into()]));
    }

    #[test]
    fn a_saved_routing_edit_drops_every_mode_rules_draft_and_keeps_the_mode() {
        let mut model = model_with_profiles(vec![]);
        model.routing.add_region_modes(GeoRegion::Ru);
        let routing = model.routing.clone();
        let rules = routing.mode("bypass_ru").unwrap().rules.clone();
        model.routing_settings_draft = Some(crate::app::model::RoutingSettingsDraft {
            mode: Some("bypass_ru".into()),
            mode_dns: Default::default(),
            mode_rules: [(
                "bypass_ru".to_string(),
                crate::app::model::ModeRulesDraft {
                    saved: rules.clone(),
                    rules: rules.into_iter().rev().collect(),
                },
            )]
            .into(),
        });

        handle_routing_edit_saved(&mut model, routing, None);

        assert_eq!(
            model.routing_settings_draft,
            Some(crate::app::model::RoutingSettingsDraft {
                mode: Some("bypass_ru".into()),
                ..Default::default()
            })
        );
    }

    #[test]
    fn a_routing_reload_that_loads_unblocks_connecting() {
        let mut model = model_with_profiles(vec![]);
        model.routing_error = Some("bad url".into());
        let routing = model.routing.clone();

        let effects = update(&mut model, Msg::RoutingReloaded(Box::new(Ok(routing))));

        assert_eq!(model.routing_error, None);
        assert!(effects.contains(&app_log_info(
            "Routing configuration loaded; connecting is allowed again"
        )));
    }

    #[test]
    fn saved_region_modes_apply_the_file_as_written() {
        let mut model = model_with_profiles(vec![]);
        model.routing.add_region_modes(GeoRegion::Ru);
        let mut written = model.routing.clone();
        written.modes[1].name = "Home".into();

        let effects = update(
            &mut model,
            Msg::RegionModesSaved {
                region: GeoRegion::Ru,
                result: Box::new(Ok(written.clone())),
            },
        );

        assert_eq!(model.routing, written);
        assert_eq!(effects, vec![Effect::BroadcastState]);
    }

    #[test]
    fn unsaved_region_modes_are_reported_and_kept_in_memory() {
        let mut model = model_with_profiles(vec![]);
        model.routing.add_region_modes(GeoRegion::Cn);
        let before = model.routing.clone();

        let effects = update(
            &mut model,
            Msg::RegionModesSaved {
                region: GeoRegion::Cn,
                result: Box::new(Err(crate::app::msg::IpcError::new("read-only"))),
            },
        );

        assert_eq!(model.routing, before);
        assert_eq!(
            effects,
            vec![
                Effect::BroadcastState,
                app_log_error(
                    "Routing modes of region CN were not saved to routing.json: read-only"
                ),
            ]
        );
    }

    #[test]
    fn config_reloaded_preserves_selected_profile() {
        let mut model = model_with_profiles(vec![
            Profile::new_vless(
                "A".to_string(),
                "1.1.1.1".to_string(),
                443,
                "u1".to_string(),
            ),
            Profile::new_vless(
                "B".to_string(),
                "2.2.2.2".to_string(),
                443,
                "u2".to_string(),
            ),
        ]);
        model.selected = 1;
        let selected_id = model.selected_profile().unwrap().id;
        let mut config = model.config.clone();
        config.profiles[1].name = "B edited".to_string();

        update(&mut model, Msg::ConfigReloaded(Box::new(Ok(config))));

        assert_eq!(model.selected, 1);
        assert_eq!(model.selected_profile().unwrap().id, selected_id);
        assert_eq!(model.selected_profile().unwrap().name, "B edited");
    }

    #[test]
    fn config_reloaded_error_updates_status() {
        let mut model = model_with_profiles(vec![]);
        let effects = update(
            &mut model,
            Msg::ConfigReloaded(Box::new(Err(crate::app::msg::IpcError::new("parse error")))),
        );
        assert_eq!(
            effects,
            vec![
                Effect::BroadcastState,
                app_log_error("Configuration reload failed: parse error")
            ]
        );
    }

    #[test]
    fn config_reload_disconnects_when_active_profile_was_removed() {
        let profile = Profile::new_vless("A".into(), "1.1.1.1".into(), 443, "u1".into());
        let profile_id = profile.id;
        let mut model = model_with_profiles(vec![profile]);
        model.connection = ConnectionState::Connected;
        model.active_profile_id = Some(profile_id);
        let mut config = model.config.clone();
        config.profiles.clear();

        let effects = update(&mut model, Msg::ConfigReloaded(Box::new(Ok(config))));

        assert!(effects.contains(&Effect::Disconnect));
    }

    #[test]
    fn config_reload_cancels_missing_queued_connection() {
        let profile = Profile::new_vless("A".into(), "1.1.1.1".into(), 443, "u1".into());
        let profile_id = profile.id;
        let mut model = model_with_profiles(vec![profile]);
        assert!(queue_connect(&mut model, profile_id, &mut vec![]));
        let mut config = model.config.clone();
        config.profiles.clear();

        let effects = update(&mut model, Msg::ConfigReloaded(Box::new(Ok(config))));

        assert_eq!(model.connection, ConnectionState::Connecting);
        assert_eq!(model.connecting_profile_id, Some(profile_id));
        assert!(effects.contains(&Effect::Disconnect));
        assert!(
            !effects
                .iter()
                .any(|effect| matches!(effect, Effect::Connect { .. }))
        );
    }

    #[test]
    fn config_reload_disconnects_missing_connect_pending_profile() {
        let profile = Profile::new_vless("A".into(), "1.1.1.1".into(), 443, "u1".into());
        let profile_id = profile.id;
        let mut model = model_with_profiles(vec![profile]);
        assert!(queue_connect(&mut model, profile_id, &mut vec![]));
        let connect_effects = handle_tick(&mut model);
        assert!(
            connect_effects
                .iter()
                .any(|effect| matches!(effect, Effect::Connect { .. }))
        );
        model.connection = ConnectionState::ConnectPending;
        let mut config = model.config.clone();
        config.profiles.clear();

        let effects = update(&mut model, Msg::ConfigReloaded(Box::new(Ok(config))));

        assert_eq!(model.connecting_profile_id, Some(profile_id));
        assert!(effects.contains(&Effect::Disconnect));
    }

    #[test]
    fn config_reload_keeps_connect_pending_profile_with_same_id() {
        let profile = Profile::new_vless("A".into(), "1.1.1.1".into(), 443, "u1".into());
        let profile_id = profile.id;
        let mut model = model_with_profiles(vec![profile]);
        assert!(queue_connect(&mut model, profile_id, &mut vec![]));
        model.connection = ConnectionState::ConnectPending;
        let mut config = model.config.clone();
        config.profiles[0].name = "A renamed".into();

        let effects = update(&mut model, Msg::ConfigReloaded(Box::new(Ok(config))));

        assert!(!effects.contains(&Effect::Disconnect));
        assert_eq!(model.connecting_profile_id, Some(profile_id));
    }

    #[test]
    fn config_reload_reconnects_changed_active_profile() {
        let profile = Profile::new_vless("A".into(), "1.1.1.1".into(), 443, "u1".into());
        let profile_id = profile.id;
        let mut model = model_with_profiles(vec![profile]);
        model.connection = ConnectionState::Connected;
        model.active_profile_id = Some(profile_id);
        let mut config = model.config.clone();
        config.profiles[0].address = "2.2.2.2".into();

        let effects = update(&mut model, Msg::ConfigReloaded(Box::new(Ok(config))));

        assert_eq!(model.connection, ConnectionState::Connecting);
        assert_eq!(model.connecting_profile_id, Some(profile_id));
        assert_eq!(model.status_text(), "Configuration changed — reconnecting");
        assert!(!effects.contains(&Effect::Disconnect));
    }

    #[test]
    fn config_reload_reconnects_when_share_link_params_change() {
        let profile = Profile::new_vless("A".into(), "1.1.1.1".into(), 443, "u1".into());
        let profile_id = profile.id;
        let mut model = model_with_profiles(vec![profile]);
        model.connection = ConnectionState::Connected;
        model.active_profile_id = Some(profile_id);
        let mut config = model.config.clone();
        config.profiles[0]
            .share_link_params
            .insert("encryption".into(), "mlkem768".into());

        update(&mut model, Msg::ConfigReloaded(Box::new(Ok(config))));

        assert_eq!(model.connection, ConnectionState::Connecting);
        assert_eq!(model.connecting_profile_id, Some(profile_id));
    }

    #[test]
    fn config_reload_does_not_reconnect_for_profile_metadata() {
        let profile = Profile::new_vless("A".into(), "1.1.1.1".into(), 443, "u1".into());
        let profile_id = profile.id;
        let mut model = model_with_profiles(vec![profile]);
        model.connection = ConnectionState::Connected;
        model.active_profile_id = Some(profile_id);
        let mut config = model.config.clone();
        config.profiles[0].name = "Renamed".into();
        config.profiles[0].tags.push("metadata".into());

        let effects = update(&mut model, Msg::ConfigReloaded(Box::new(Ok(config))));

        assert_eq!(model.connection, ConnectionState::Connected);
        assert_eq!(model.connecting_profile_id, None);
        assert_eq!(model.status_text(), "Configuration reloaded");
        assert!(!effects.contains(&Effect::Disconnect));
    }

    #[test]
    fn config_reload_reconnects_for_runtime_settings_only() {
        let profile = Profile::new_vless("A".into(), "1.1.1.1".into(), 443, "u1".into());
        let profile_id = profile.id;
        let mut model = model_with_profiles(vec![profile]);
        model.connection = ConnectionState::Connected;
        model.active_profile_id = Some(profile_id);
        let mut config = model.config.clone();
        config.settings.tun_interface = "tun9".into();

        update(&mut model, Msg::ConfigReloaded(Box::new(Ok(config))));

        assert_eq!(model.connection, ConnectionState::Connecting);
        assert_eq!(model.connecting_profile_id, Some(profile_id));
    }

    #[test]
    fn connection_settings_comparison_covers_singbox_inputs() {
        let original = crate::config::profile::Settings::default();
        let mut changed = original.clone();
        changed.logs.level = "debug".into();
        assert!(connection_settings_changed(
            &original,
            &changed,
            &RoutingConfig::default()
        ));

        let mut changed = original.clone();
        changed.geo_routing.set_mode("bypass_ru");
        assert!(connection_settings_changed(
            &original,
            &changed,
            &RoutingConfig::default()
        ));
    }

    #[test]
    fn config_reload_ignores_ui_settings_and_external_kill_switch_value() {
        let profile = Profile::new_vless("A".into(), "1.1.1.1".into(), 443, "u1".into());
        let profile_id = profile.id;
        let mut model = model_with_profiles(vec![profile]);
        model.connection = ConnectionState::Connected;
        model.active_profile_id = Some(profile_id);
        let mut config = model.config.clone();
        config.settings.theme = "gruvbox".into();
        config.settings.auto_connect = !config.settings.auto_connect;
        config.settings.kill_switch = !config.settings.kill_switch;

        update(&mut model, Msg::ConfigReloaded(Box::new(Ok(config))));

        assert_eq!(model.connection, ConnectionState::Connected);
        assert!(!model.config.settings.kill_switch);
        assert_eq!(
            model.status_text(),
            "Kill switch edit ignored — use K to change it"
        );
    }

    #[test]
    fn config_reload_reports_ignored_kill_switch_alongside_reconnect() {
        let profile = Profile::new_vless("A".into(), "1.1.1.1".into(), 443, "u1".into());
        let profile_id = profile.id;
        let mut model = model_with_profiles(vec![profile]);
        model.connection = ConnectionState::Connected;
        model.active_profile_id = Some(profile_id);
        let mut config = model.config.clone();
        config.settings.kill_switch = true;
        config.settings.tun_interface = "tun9".into();

        let effects = update(&mut model, Msg::ConfigReloaded(Box::new(Ok(config))));

        assert_eq!(model.connection, ConnectionState::Connecting);
        assert!(!model.config.settings.kill_switch);
        assert_eq!(
            model.status_text(),
            "Kill switch edit ignored (use K); configuration changed — reconnecting"
        );
        assert!(effects.contains(&app_log_info(
            "Kill switch edit ignored (use K); configuration changed — reconnecting"
        )));
    }

    #[test]
    fn config_reload_requeues_changed_connect_pending_attempt() {
        let profile = Profile::new_vless("A".into(), "1.1.1.1".into(), 443, "u1".into());
        let profile_id = profile.id;
        let mut model = model_with_profiles(vec![profile]);
        assert!(queue_connect(&mut model, profile_id, &mut vec![]));
        model.connection = ConnectionState::ConnectPending;
        let old_attempt = model.connect_attempt_id;
        let mut config = model.config.clone();
        config.profiles[0].port = 8443;

        update(&mut model, Msg::ConfigReloaded(Box::new(Ok(config))));

        assert_eq!(model.connection, ConnectionState::Connecting);
        assert_eq!(model.connect_attempt_id, old_attempt + 1);
        assert_eq!(model.connecting_profile_id, Some(profile_id));
    }
}
