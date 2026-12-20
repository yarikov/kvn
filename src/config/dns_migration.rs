use super::{
    Config, ConfigFile, ConfigPaths, checked_file_json, read_optional,
    recovery::{RecoveryKind, preserve_at},
    routing::{self, ModeDns, RoutingConfig},
    write_file,
};
use anyhow::Result;

#[derive(Debug)]
pub(super) struct MigratingDns;

impl std::fmt::Display for MigratingDns {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Could not migrate DNS to routing.json")
    }
}

pub(super) fn move_dns(paths: &ConfigPaths, config: &mut Config, original: &str) -> Result<()> {
    let settings = checked_file_json(ConfigFile::Settings, config)?;
    write_routing(paths, config, Some(original))?;
    write_file(
        &paths.settings,
        settings.as_bytes(),
        Some(Some(original.as_bytes())),
    )?;
    config.settings.legacy_dns = Default::default();
    Ok(())
}

pub(super) fn write_routing(
    paths: &ConfigPaths,
    config: &Config,
    settings: Option<&str>,
) -> Result<()> {
    let path = paths.settings.with_file_name("routing.json");
    let original = read_optional(&path)?;
    let dns = &config.settings.legacy_dns;
    let routing = match &original {
        Some(text) => {
            let routing =
                routing::check_with_dns(text, dns).map_err(|error| error.into_error(&path))?;
            if super::schema_version_of(text, &path)? == routing::ROUTING_SCHEMA_VERSION {
                if let Some(text) = settings {
                    preserve_at(
                        &paths.settings,
                        RecoveryKind::SettingsMigration,
                        text.as_bytes(),
                    )?;
                }
                return Ok(());
            }
            routing
        }
        None => previous_routing(&config.settings)?,
    };
    let json = serde_json::to_vec_pretty(&routing)?;
    if let Some(text) = settings {
        preserve_at(
            &paths.settings,
            RecoveryKind::SettingsMigration,
            text.as_bytes(),
        )?;
    }
    if let Some(text) = &original {
        preserve_at(&path, RecoveryKind::RoutingMigration, text.as_bytes())?;
    }
    write_file(&path, &json, Some(original.as_deref().map(str::as_bytes)))
}

fn previous_routing(settings: &super::profile::Settings) -> Result<RoutingConfig> {
    let mut routing = RoutingConfig::previous_defaults(&settings.geo_routing);
    routing.dns_presets = settings.legacy_dns.custom_presets.clone();
    for mode in &mut routing.modes {
        mode.dns = ModeDns::from(&settings.legacy_dns);
    }
    super::profile::into_result(routing.diagnostics())?;
    Ok(routing)
}

pub(crate) fn routing_before_settings_change(
    paths: &ConfigPaths,
    replacement: &super::SettingsDocument,
) -> Result<Option<RoutingConfig>> {
    let path = paths.settings.with_file_name("routing.json");
    let current = super::read_optional(&paths.settings)?;
    let legacy = current
        .as_deref()
        .and_then(|text| super::check_settings(text, &paths.settings).ok())
        .filter(|s| s.schema_version == 1);
    let Some(source) = legacy
        .as_ref()
        .or_else(|| (replacement.schema_version == 1).then_some(replacement))
    else {
        return Ok(None);
    };
    match super::read_optional(&path)? {
        None => previous_routing(&source.settings).map(Some),
        Some(text) if super::schema_version_of(&text, &path)? == 1 => {
            super::routing::check_with_dns(&text, &source.settings.legacy_dns)
                .map(Some)
                .map_err(|error| error.into_error(&path))
        }
        _ => Ok(None),
    }
}
