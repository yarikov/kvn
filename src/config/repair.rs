use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use super::json_pointer::JsonIndex;
use super::profile::{
    Config, ConfigDiagnostic, ConfigFile, profiles_schema_diagnostics, settings_schema_diagnostics,
};
use super::recovery::RecoveryKind;
use super::routing::RoutingProblem;
use super::{ConfigLoad, ConfigSource};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RepairFile {
    Settings,
    Routing,
    Profiles,
}

impl RepairFile {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Settings => "settings.json",
            Self::Routing => "routing.json",
            Self::Profiles => "profiles.json",
        }
    }

    pub(crate) fn path(self) -> Result<PathBuf> {
        match self {
            Self::Settings => super::config_file_path(ConfigFile::Settings),
            Self::Routing => {
                crate::paths::routing_path().context("Failed to determine routing path")
            }
            Self::Profiles => super::config_file_path(ConfigFile::Profiles),
        }
    }

    pub(crate) fn invalid_edit(self) -> RecoveryKind {
        match self {
            Self::Settings => RecoveryKind::SettingsInvalidEdit,
            Self::Routing => RecoveryKind::RoutingInvalidEdit,
            Self::Profiles => RecoveryKind::InvalidEdit,
        }
    }

    fn archive(self) -> RecoveryKind {
        match self {
            Self::Settings => RecoveryKind::SettingsArchive,
            Self::Routing => RecoveryKind::RoutingArchive,
            Self::Profiles => RecoveryKind::Archive,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct EditIssue {
    pub(crate) message: String,
    pub(crate) line: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ConfigIssue {
    pub(crate) file: RepairFile,
    pub(crate) details: EditIssue,
    #[serde(default)]
    pub(crate) retry_migration: bool,
}

impl ConfigIssue {
    pub(crate) fn service_routes_migration_failed(error: &anyhow::Error) -> Self {
        Self {
            file: RepairFile::Routing,
            details: error_issue(error),
            retry_migration: true,
        }
    }

    pub(crate) fn blocked_message(&self) -> String {
        if self.retry_migration {
            return "Connection blocked: Steam and Telegram rules could not be migrated".into();
        }
        format!("Connection blocked: {} is invalid", self.file.name())
    }
}

pub(crate) fn first_issue(
    load: &ConfigLoad,
    routing_error: Option<&anyhow::Error>,
) -> Option<ConfigIssue> {
    let settings_error = match load.source {
        ConfigSource::Combined => None,
        _ if routing_error.is_some()
            && load
                .settings_error
                .as_ref()
                .is_some_and(|error| error.is::<super::dns_migration::MigratingDns>()) =>
        {
            None
        }
        ConfigSource::Split {
            settings_missing: true,
            ..
        } if load.profiles_error.is_some() => None,
        _ => load.settings_error.as_ref(),
    };
    [
        (RepairFile::Settings, settings_error),
        (RepairFile::Routing, routing_error),
        (RepairFile::Profiles, load.profiles_error.as_ref()),
    ]
    .into_iter()
    .find_map(|(file, error)| {
        let error = error?;
        let details = file.path().ok().and_then(|path| {
            let contents = fs::read_to_string(&path).ok()?;
            check_edit(file, &contents, &path).err()
        });
        Some(ConfigIssue {
            file,
            details: details.unwrap_or_else(|| error_issue(error)),
            retry_migration: false,
        })
    })
}

pub(crate) fn error_issue(error: &anyhow::Error) -> EditIssue {
    EditIssue {
        line: error.chain().find_map(|cause| {
            cause
                .downcast_ref::<serde_json::Error>()
                .map(|error| error.line().max(1))
        }),
        message: format!("{error:#}"),
    }
}

pub(crate) fn diagnostics_issue(contents: &str, diagnostics: Vec<ConfigDiagnostic>) -> EditIssue {
    let index = JsonIndex::new(contents);
    let mut located: Vec<_> = diagnostics
        .into_iter()
        .map(|diagnostic| (index.nearest_line(&diagnostic.pointer), diagnostic.message))
        .collect();
    located.sort_by_key(|(line, _)| line.unwrap_or(usize::MAX));
    let count = match located.len() {
        1 => "1 problem".to_string(),
        count => format!("{count} problems"),
    };
    let problems: Vec<_> = located
        .iter()
        .map(|(line, message)| match line {
            Some(line) => format!("• line {line}: {message}"),
            None => format!("• {message}"),
        })
        .collect();
    EditIssue {
        line: located.first().and_then(|(line, _)| *line),
        message: format!("The configuration has {count}:\n\n{}", problems.join("\n")),
    }
}

pub(crate) fn routing_issue(contents: &str, path: &Path, problem: RoutingProblem) -> EditIssue {
    match problem {
        RoutingProblem::Invalid(diagnostics) => diagnostics_issue(contents, diagnostics),
        RoutingProblem::NewerSchema(_) => EditIssue {
            line: JsonIndex::new(contents).line("/schema_version"),
            message: format!("{:#}", problem.into_error(path)),
        },
        RoutingProblem::Json(_) | RoutingProblem::Shape(_) => {
            error_issue(&problem.into_error(path))
        }
    }
}

pub(crate) fn check_edit(file: RepairFile, contents: &str, path: &Path) -> Result<(), EditIssue> {
    if file == RepairFile::Routing {
        return super::routing::check_routing(contents)
            .map(|_| ())
            .map_err(|problem| routing_issue(contents, path, problem));
    }
    let file = match file {
        RepairFile::Settings => ConfigFile::Settings,
        RepairFile::Profiles => ConfigFile::Profiles,
        RepairFile::Routing => unreachable!(),
    };
    let (mut config, combined) = parse_config_edit(file, contents, path)?;
    if file == ConfigFile::Settings {
        config.normalize();
    }
    let diagnostics = if combined {
        config.diagnostics()
    } else {
        config.file_diagnostics(file)
    };
    if diagnostics.is_empty() {
        Ok(())
    } else {
        Err(diagnostics_issue(contents, diagnostics))
    }
}

fn parse_config_edit(
    file: ConfigFile,
    contents: &str,
    path: &Path,
) -> Result<(Config, bool), EditIssue> {
    let document: serde_json::Value =
        serde_json::from_str(contents).map_err(|error| error_issue(&error.into()))?;
    let version = super::schema_version_of(contents, path)
        .and_then(|version| super::ensure_supported(file, version, path).map(|()| version))
        .map_err(|error| EditIssue {
            line: JsonIndex::new(contents).line("/schema_version"),
            message: format!("{error:#}"),
        })?;
    if file == ConfigFile::Profiles && super::is_combined(version) {
        return super::parse_combined(contents, version, path)
            .map(|config| (config, true))
            .map_err(|error| error_issue(&error));
    }
    let config = match file {
        ConfigFile::Settings => {
            let diagnostics = if version == 1 {
                Vec::new()
            } else {
                settings_schema_diagnostics(&document)
            };
            if !diagnostics.is_empty() {
                return Err(diagnostics_issue(contents, diagnostics));
            }
            super::check_settings(contents, path).map(|settings| {
                let profiles_path = path.with_file_name(ConfigFile::Profiles.name());
                let profiles = fs::read(&profiles_path)
                    .ok()
                    .and_then(|bytes| super::read_profiles_document(&bytes, &profiles_path).ok())
                    .unwrap_or_default();
                Config::from_documents(profiles, settings)
            })
        }
        ConfigFile::Profiles => {
            let profiles = super::parse_profiles(contents, version, path);
            if profiles.is_err() {
                let diagnostics = profiles_schema_diagnostics(&document);
                if !diagnostics.is_empty() {
                    return Err(diagnostics_issue(contents, diagnostics));
                }
            }
            profiles.map(|profiles| Config::default().with_profiles(profiles))
        }
    };
    config
        .map(|config| (config, false))
        .map_err(|error| error_issue(&error))
}

pub(crate) fn save(file: RepairFile, original: &[u8], edited: &str) -> Result<()> {
    let path = file.path()?;
    check_edit(file, edited, &path).map_err(|issue| anyhow::anyhow!(issue.message))?;
    let current = fs::read(&path).with_context(|| format!("Failed to read {path:?}"))?;
    anyhow::ensure!(
        current == original,
        "{} changed while it was being edited. Reopen it to edit the current version.",
        file.name()
    );
    super::recovery::preserve_at(&path, file.archive(), original)?;
    crate::atomic_write::write_if_unchanged(&path, edited.as_bytes(), Some(original))
        .with_context(|| format!("Failed to repair {path:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_helpers::{ENV_LOCK, EnvVarGuard, saved_config, subscription_with_hwid};

    #[test]
    fn a_settings_repair_checks_hwid_against_subscriptions_on_disk() {
        let _guard = ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _config_home = EnvVarGuard::set("XDG_CONFIG_HOME", dir.path());
        let mut config = saved_config();
        config
            .subscriptions
            .push(subscription_with_hwid(true, None));
        super::super::save_config(&config).unwrap();
        let path = RepairFile::Settings.path().unwrap();
        let broken = "{ broken";
        fs::write(&path, broken).unwrap();
        config.settings.hwid = "short".into();
        let edited = serde_json::to_string_pretty(&config.settings_document()).unwrap();

        let issue = check_edit(RepairFile::Settings, &edited, &path).unwrap_err();
        let hwid_line = edited
            .lines()
            .position(|line| line.contains("\"hwid\""))
            .unwrap()
            + 1;
        assert_eq!(issue.line, Some(hwid_line));
        assert!(issue.message.contains("invalid HWID"));
        let rejected = save(RepairFile::Settings, broken.as_bytes(), &edited).unwrap_err();
        assert!(rejected.to_string().contains("invalid HWID"));
        assert_eq!(fs::read_to_string(path).unwrap(), broken);
    }
}
