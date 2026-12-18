use crate::app::model::{
    ConnectionSettingsDraft, ConnectionState, MainPaneFocus, Overlay, RoutingSettingsDraft,
    TrafficStats,
};
use crate::config::profile::{GeoRegion, Profile, Settings, Subscription};
use crate::geo::{RuleSetReport, RuleSetStates};
use crate::ui::styles::Theme;
use crossterm::event::{KeyEvent, MouseEvent};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct IpcError {
    pub chain: Vec<String>,
}

impl IpcError {
    #[cfg(test)]
    pub fn new<S: Into<String>>(msg: S) -> Self {
        Self {
            chain: vec![msg.into()],
        }
    }
}

impl std::fmt::Display for IpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for (i, msg) in self.chain.iter().enumerate() {
            if i > 0 {
                write!(f, ": ")?;
            }
            write!(f, "{msg}")?;
        }
        Ok(())
    }
}

impl From<anyhow::Error> for IpcError {
    fn from(err: anyhow::Error) -> Self {
        Self {
            chain: err.chain().map(|c| c.to_string()).collect(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectRetryReason {
    BinaryBeingWritten,
    TunNotPermitted,
}

pub enum Msg {
    Key(KeyEvent),
    Mouse(MouseEvent),
    Paste(String),
    Tick,
    Resize,
    RuleSetsUpdated {
        reports: Vec<RuleSetReport>,
        states: RuleSetStates,
        epoch: u64,
    },
    RuleSetStatesRefreshed {
        states: RuleSetStates,
        epoch: u64,
    },
    SystemResumed,
    Connected {
        pid: u32,
        attempt_id: u64,
        profile_id: Uuid,
        routing_fallback: Option<crate::config::profile::RoutingFallback>,
        skipped_rule_sets: Vec<crate::geo::RuleSet>,
    },
    ConnectFailed {
        attempt_id: u64,
        error: IpcError,
    },
    ConnectRetrying {
        attempt_id: u64,
        reason: ConnectRetryReason,
        limit: std::time::Duration,
    },
    SingBoxExited {
        attempt_id: u64,
        code: Option<i32>,
        signal: Option<i32>,
    },
    SubscriptionFetched {
        id: Uuid,
        result: Result<Vec<crate::config::profile::Profile>, IpcError>,
    },

    IpcCommand(IpcCommand),
    IpcRequest {
        command: IpcCommand,
        request_id: Uuid,
    },
    StateUpdate {
        snapshot: Box<StateSnapshot>,
    },
    IpcReadFailed {
        message: String,
    },
    DaemonDisconnected,
    ConfigReloaded(Box<Result<crate::config::profile::Config, IpcError>>),
    RoutingReloaded(Box<Result<crate::config::routing::RoutingConfig, IpcError>>),
    RegionModesSaved {
        region: GeoRegion,
        result: Box<Result<crate::config::routing::RoutingConfig, IpcError>>,
    },
    KillSwitchApplied {
        enabled: bool,
        error: Option<IpcError>,
    },
    AutoConnectPolkitChecked {
        error: Option<IpcError>,
    },
    IntegrationSetupChecked(crate::onboarding::IntegrationSetup),
    OmakvnChanged,
    TrafficStatsUpdated {
        attempt_id: u64,
        request_id: u64,
        up_total: u64,
        down_total: u64,
        conn_count: usize,
        sampled_at_ms: u64,
    },
    ThemeChanged(Theme),
    TestResult {
        id: Uuid,
        result: Result<Option<u64>, IpcError>,
    },
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(tag = "cmd")]
pub enum IpcCommand {
    Attach,
    ClearErrorStatus {
        status_revision: u64,
    },
    CheckOnboarding,
    CheckSupportPrompt,
    Detach,
    Key {
        code: String,
        char: Option<char>,
        ctrl: bool,
        #[serde(default)]
        alt: bool,
    },
    SelectSource {
        index: usize,
    },
    ScrollViewport {
        context: Overlay,
        start: usize,
        visible: usize,
        delta: isize,
    },
    MoveSourceSelection {
        delta: isize,
    },
    SetMainPaneFocus {
        focus: MainPaneFocus,
    },
    GoFirst,
    ConnectProfile {
        profile_id: Uuid,
    },
    Disconnect,
    Reconnect,
    Toggle,
    SetRoutingMode {
        mode: String,
    },
    SetKillSwitch {
        enabled: bool,
    },
    SetAutoConnect {
        enabled: bool,
    },
    ResolveSupportPrompt {
        resolution: SupportPromptResolution,
    },
    DismissSupportPrompt,
    Paste {
        text: String,
    },
    Copied {
        target: CopiedTarget,
    },
    ReloadConfig,
    CheckConfig,
    RepairConfig {
        file: crate::config::repair::RepairFile,
        original: Vec<u8>,
        edited: String,
    },
    ApplyEditedProfiles {
        base: Box<crate::config::profile::ProfilesDocument>,
        edited: Box<crate::config::profile::ProfilesDocument>,
    },
    ApplyEditedSettings {
        base: Box<crate::config::profile::SettingsDocument>,
        edited: Box<crate::config::profile::SettingsDocument>,
    },
    ApplyEditedRouting {
        base: crate::config::routing::RoutingEditBase,
        edited: Box<crate::config::routing::RoutingConfig>,
    },
    Quit,
    ClientError {
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CopiedTarget {
    Profile { name: String },
    Subscription { name: String },
    Logs,
    Command,
}

#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SupportPromptResolution {
    RemindLater,
    Supported,
    Dismiss,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipc_error_display_joins_chain_with_colons() {
        let err = IpcError {
            chain: vec!["top".into(), "middle".into(), "root cause".into()],
        };
        assert_eq!(err.to_string(), "top: middle: root cause");
    }

    #[test]
    fn ipc_error_display_single_element() {
        let err = IpcError::new("only");
        assert_eq!(err.to_string(), "only");
    }

    #[test]
    fn ipc_error_display_empty_chain() {
        let err = IpcError { chain: vec![] };
        assert_eq!(err.to_string(), "");
    }

    #[test]
    fn ipc_error_from_anyhow_captures_context_chain() {
        let err: anyhow::Error = anyhow::anyhow!("inner").context("middle").context("top");
        let ipc: IpcError = err.into();
        assert!(ipc.chain.first().unwrap().contains("top"));
        assert!(ipc.chain.last().unwrap().contains("inner"));
        assert!(ipc.chain.len() >= 3);
    }

    #[test]
    fn ipc_command_serde_roundtrip_each_variant() {
        let cmds = vec![
            IpcCommand::Attach,
            IpcCommand::ClearErrorStatus { status_revision: 7 },
            IpcCommand::CheckOnboarding,
            IpcCommand::CheckSupportPrompt,
            IpcCommand::Detach,
            IpcCommand::Key {
                code: "Char".into(),
                char: Some('a'),
                ctrl: false,
                alt: false,
            },
            IpcCommand::SelectSource { index: 1 },
            IpcCommand::MoveSourceSelection { delta: -3 },
            IpcCommand::ScrollViewport {
                context: Overlay::None,
                start: 5,
                visible: 10,
                delta: -3,
            },
            IpcCommand::SetMainPaneFocus {
                focus: MainPaneFocus::Logs,
            },
            IpcCommand::GoFirst,
            IpcCommand::ConnectProfile {
                profile_id: Uuid::nil(),
            },
            IpcCommand::Disconnect,
            IpcCommand::Reconnect,
            IpcCommand::Toggle,
            IpcCommand::SetRoutingMode {
                mode: "bypass_ru".into(),
            },
            IpcCommand::SetKillSwitch { enabled: true },
            IpcCommand::SetAutoConnect { enabled: false },
            IpcCommand::ResolveSupportPrompt {
                resolution: SupportPromptResolution::RemindLater,
            },
            IpcCommand::ResolveSupportPrompt {
                resolution: SupportPromptResolution::Supported,
            },
            IpcCommand::Paste {
                text: "hello".into(),
            },
            IpcCommand::Copied {
                target: CopiedTarget::Profile { name: "A".into() },
            },
            IpcCommand::Copied {
                target: CopiedTarget::Subscription { name: "B".into() },
            },
            IpcCommand::Copied {
                target: CopiedTarget::Logs,
            },
            IpcCommand::Copied {
                target: CopiedTarget::Command,
            },
            IpcCommand::ReloadConfig,
            IpcCommand::ApplyEditedProfiles {
                base: Box::default(),
                edited: Box::default(),
            },
            IpcCommand::ApplyEditedSettings {
                base: Box::default(),
                edited: Box::default(),
            },
            IpcCommand::ApplyEditedRouting {
                base: crate::config::routing::RoutingEditBase::Raw("{".into()),
                edited: Box::default(),
            },
            IpcCommand::Quit,
        ];
        for cmd in cmds {
            let json = serde_json::to_string(&cmd).unwrap();
            let back: IpcCommand = serde_json::from_str(&json).unwrap();
            assert_eq!(format!("{:?}", cmd), format!("{:?}", back));
        }
    }

    #[test]
    fn ipc_error_serde_roundtrip() {
        let err = IpcError {
            chain: vec!["a".into(), "b".into()],
        };
        let json = serde_json::to_string(&err).unwrap();
        let back: IpcError = serde_json::from_str(&json).unwrap();
        assert_eq!(err, back);
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ConfigEditResult<T> {
    Saved,
    Conflict { current: Box<T>, paths: Vec<String> },
    Failed { message: String },
}

impl<T> ConfigEditResult<T> {
    pub fn map_current<U>(self, document: impl FnOnce(T) -> U) -> ConfigEditResult<U> {
        match self {
            Self::Saved => ConfigEditResult::Saved,
            Self::Conflict { current, paths } => ConfigEditResult::Conflict {
                current: Box::new(document(*current)),
                paths,
            },
            Self::Failed { message } => ConfigEditResult::Failed { message },
        }
    }
}

pub type ProfilesEditResult = ConfigEditResult<crate::config::profile::ProfilesDocument>;
pub type SettingsEditResult = ConfigEditResult<crate::config::profile::SettingsDocument>;
pub type RoutingEditResult = ConfigEditResult<crate::config::routing::RoutingConfig>;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct StateSnapshot {
    #[serde(default)]
    pub daemon_version: String,
    #[serde(default)]
    pub ipc_version: u32,
    #[serde(default)]
    pub supports_viewport_scroll: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_to: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profiles_edit_result: Option<ProfilesEditResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings_edit_result: Option<SettingsEditResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routing_edit_result: Option<RoutingEditResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_repair_error: Option<String>,
    #[serde(default)]
    pub config_issue: Option<crate::config::repair::ConfigIssue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scroll_result: Option<crate::app::scroll::ScrollPosition>,
    pub connection: ConnectionState,
    pub status: String,
    pub status_is_error: bool,
    #[serde(default)]
    pub status_revision: u64,
    #[serde(default)]
    pub status_events: Vec<crate::app::model::StatusEvent>,
    pub singbox_pid: Option<u32>,
    pub active_profile_id: Option<String>,
    pub selected: usize,
    pub routing_selected: usize,
    pub geo_region_selected: usize,
    pub dns_selected: usize,
    #[serde(default)]
    pub dns_preset_draft: Option<String>,
    #[serde(default)]
    pub dns_fakeip_draft: Option<bool>,
    #[serde(default)]
    pub theme_draft: Option<String>,
    #[serde(default)]
    pub onboarding_awaiting: Option<crate::onboarding::OnboardingStep>,
    #[serde(default)]
    pub onboarding_omarchy: bool,
    #[serde(default)]
    pub onboarding_complete: bool,
    #[serde(default)]
    pub integration_setup: crate::onboarding::IntegrationSetup,
    #[serde(default)]
    pub omakvn: crate::omarchy::OmakvnStatus,
    #[serde(default)]
    pub settings_menu_selected: usize,
    #[serde(default)]
    pub routing_settings_draft: Option<RoutingSettingsDraft>,
    #[serde(default)]
    pub connection_settings_draft: Option<ConnectionSettingsDraft>,
    #[serde(default)]
    pub auto_connect_pending: bool,
    #[serde(default)]
    pub kill_switch_pending: Option<bool>,
    #[serde(default)]
    pub interface_settings_draft: Option<crate::config::profile::IconSet>,
    pub geo_updating: bool,
    #[serde(default)]
    pub routing_fallback: Option<crate::config::profile::RoutingFallback>,
    #[serde(default)]
    pub rule_set_updates: std::collections::HashMap<String, crate::app::model::UpdateTrigger>,
    #[serde(default)]
    pub rule_set_states: RuleSetStates,
    pub overlay: Overlay,
    #[serde(default)]
    pub main_pane_focus: MainPaneFocus,
    pub profiles: Vec<Profile>,
    pub subscriptions: Vec<Subscription>,
    pub settings: Settings,
    #[serde(default)]
    pub routing: crate::config::routing::RoutingConfig,
    #[serde(default)]
    pub traffic: TrafficStats,
    #[serde(default)]
    pub log_session_offsets: Option<LogSessionOffsets>,
    #[serde(default)]
    pub profile_latencies: std::collections::HashMap<String, Option<u64>>,
    #[serde(default)]
    pub testing_profiles: Vec<String>,
}

#[derive(Debug, Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
pub struct LogSessionOffsets {
    pub app: u64,
    pub singbox: u64,
}
