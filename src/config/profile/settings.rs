use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::dns::DnsStrategy;
use super::{ConfigDiagnostic, DnsConfig, GeoRouting};

/// Per-file on-disk log line limits.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LineRetention {
    #[serde(default = "default_app_line_retention")]
    #[schemars(range(min = MIN_LOG_LINES))]
    pub app: u32,
    #[serde(default = "default_singbox_line_retention")]
    #[schemars(range(min = MIN_LOG_LINES))]
    pub singbox: u32,
}

impl Default for LineRetention {
    fn default() -> Self {
        Self {
            app: default_app_line_retention(),
            singbox: default_singbox_line_retention(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct LogsConfig {
    #[schemars(extend("enum" = LOG_LEVELS))]
    pub level: String,
    /// Show the log pane when the terminal is at least 90 columns wide. Toggle with Shift+L.
    pub show_pane: bool,
    pub line_retention: LineRetention,
}

impl Default for LogsConfig {
    fn default() -> Self {
        Self {
            level: "info".into(),
            show_pane: true,
            line_retention: LineRetention::default(),
        }
    }
}

/// Endpoint used only by manual profile latency tests (`t` / `T`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConnectivityProbeConfig {
    #[serde(default = "default_connectivity_probe_enabled")]
    pub enabled: bool,
    #[serde(default = "default_connectivity_probe_url")]
    pub url: Option<String>,
}

const DEFAULT_CONNECTIVITY_PROBE_URL: &str = "https://connectivitycheck.gstatic.com/generate_204";

fn default_connectivity_probe_enabled() -> bool {
    true
}

fn default_connectivity_probe_url() -> Option<String> {
    Some(DEFAULT_CONNECTIVITY_PROBE_URL.to_string())
}

impl Default for ConnectivityProbeConfig {
    fn default() -> Self {
        Self {
            enabled: default_connectivity_probe_enabled(),
            url: default_connectivity_probe_url(),
        }
    }
}

const MISSING_HWID: &str = "settings.hwid is missing; stop the daemon (systemctl --user stop kvn.service) and run `kvn config reset --hwid` to create a new one";

/// Application settings stored in settings.json.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    #[serde(default, rename = "default_profile", skip_serializing)]
    #[schemars(skip)]
    pub(crate) legacy_default_profile: Option<Uuid>,
    #[serde(default = "default_tun_interface")]
    pub tun_interface: String,
    #[serde(default, rename = "dns_strategy", skip_serializing)]
    #[schemars(skip)]
    pub(crate) legacy_dns_strategy: Option<DnsStrategy>,
    #[serde(default, rename = "dns", skip_serializing)]
    #[schemars(skip)]
    pub(crate) legacy_dns: DnsConfig,
    #[serde(default)]
    pub geo_routing: GeoRouting,
    #[serde(default)]
    pub auto_connect: bool,
    #[serde(default)]
    pub kill_switch: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_connected_profile: Option<Uuid>,
    /// Active UI theme slug. The literal `"omarchy"` is a sentinel that
    /// means "follow Omarchy's active XDG state theme.name"; any other value
    /// names a bundled palette (see `src/ui/palette.rs`).
    #[serde(default = "default_theme")]
    #[schemars(extend("enum" = theme_slugs()))]
    pub theme: String,
    #[serde(default)]
    pub logs: LogsConfig,
    /// Pre-v4 compatibility field promoted into `logs.level` by the explicit
    /// profile-schema migration.
    #[serde(default, rename = "log_level", skip_serializing)]
    pub(crate) legacy_log_level: Option<String>,
    /// Stable installation identifier (`lnx-` + UUID v4), generated once on
    /// first launch and persisted via the atomic config write path. Sent as
    /// `X-Hwid` only by subscriptions with `send_hwid: true` — never derived
    /// from the subscription URL so rotating a token or changing a domain
    /// does not make the provider see a new device.
    #[serde(default)]
    pub hwid: String,
    #[serde(default)]
    pub allow_insecure_http_subscriptions: bool,
    #[serde(default)]
    pub connectivity_probe: ConnectivityProbeConfig,
    #[serde(default = "IconSet::for_this_desktop")]
    #[schemars(transform = super::json_schema::without_default)]
    pub icons: IconSet,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum IconSet {
    Nerd,
    Unicode,
}

impl IconSet {
    pub fn for_this_desktop() -> Self {
        if crate::omarchy::detect_omarchy_theme().is_some() {
            Self::Nerd
        } else {
            Self::Unicode
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Nerd => Self::Unicode,
            Self::Unicode => Self::Nerd,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Nerd => "nerd",
            Self::Unicode => "unicode",
        }
    }
}

pub(super) fn default_tun_interface() -> String {
    "kvn0".to_string()
}

pub fn default_theme() -> String {
    "tokyo-night".to_string()
}

pub fn parse_connectivity_probe_url(input: &str) -> anyhow::Result<url::Url> {
    const MAX_PROBE_URL_LEN: usize = 2_048;

    anyhow::ensure!(
        input.len() <= MAX_PROBE_URL_LEN,
        "settings.connectivity_probe.url exceeds {MAX_PROBE_URL_LEN} bytes"
    );
    let url = url::Url::parse(input)
        .map_err(|_| anyhow::anyhow!("settings.connectivity_probe.url is not a valid URL"))?;
    anyhow::ensure!(
        matches!(url.scheme(), "http" | "https"),
        "settings.connectivity_probe.url must use HTTP or HTTPS"
    );
    anyhow::ensure!(
        url.host_str().is_some(),
        "settings.connectivity_probe.url must include a host"
    );
    anyhow::ensure!(
        url.username().is_empty() && url.password().is_none(),
        "settings.connectivity_probe.url must not contain credentials"
    );
    anyhow::ensure!(
        url.fragment().is_none(),
        "settings.connectivity_probe.url must not contain a fragment"
    );
    Ok(url)
}

pub fn default_app_line_retention() -> u32 {
    1_000
}

pub fn default_singbox_line_retention() -> u32 {
    100_000
}

pub const LOG_LEVELS: &[&str] = &["trace", "debug", "info", "warn", "error"];

const MIN_LOG_LINES: u32 = 1_000;

const MAX_TUN_INTERFACE_LEN: usize = 15;

pub const OMARCHY_THEME_SENTINEL: &str = "omarchy";

include!(concat!(env!("OUT_DIR"), "/bundled_theme_names.rs"));

pub fn normalized_log_level(level: &str) -> &'static str {
    match level {
        "trace" => "trace",
        "debug" => "debug",
        "info" => "info",
        "warn" => "warn",
        "error" => "error",
        _ => "info",
    }
}

fn theme_slugs() -> Vec<&'static str> {
    std::iter::once(OMARCHY_THEME_SENTINEL)
        .chain(BUNDLED_THEME_NAMES.iter().copied())
        .collect()
}

fn is_safe_slug_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '-' || c == '_'
}

impl Settings {
    pub fn follows_omarchy_theme(&self) -> bool {
        self.theme == OMARCHY_THEME_SENTINEL
    }

    pub fn for_this_desktop() -> Self {
        Self {
            icons: IconSet::for_this_desktop(),
            ..Self::default()
        }
    }

    pub fn diagnostics(&self) -> Vec<ConfigDiagnostic> {
        let mut diagnostics = Vec::new();
        if self.hwid.is_empty() {
            diagnostics.push(ConfigDiagnostic::new("/hwid", MISSING_HWID));
        }
        diagnostics.extend(
            self.tun_interface_problem()
                .map(|message| ConfigDiagnostic::new("/tun_interface", message)),
        );

        if !self.follows_omarchy_theme() && !BUNDLED_THEME_NAMES.contains(&self.theme.as_str()) {
            diagnostics.push(ConfigDiagnostic::new(
                "/theme",
                format!(
                    "settings.theme {:?} is not a bundled palette slug (expected {:?} or one of {} bundled themes)",
                    self.theme,
                    OMARCHY_THEME_SENTINEL,
                    BUNDLED_THEME_NAMES.len(),
                ),
            ));
        }

        if !LOG_LEVELS.contains(&self.logs.level.as_str()) {
            diagnostics.push(ConfigDiagnostic::new(
                "/logs/level",
                format!(
                    "settings.logs.level {:?} is not one of {:?}",
                    self.logs.level, LOG_LEVELS,
                ),
            ));
        }

        for (field, lines) in [
            ("app", self.logs.line_retention.app),
            ("singbox", self.logs.line_retention.singbox),
        ] {
            if lines < MIN_LOG_LINES {
                diagnostics.push(ConfigDiagnostic::new(
                    format!("/logs/line_retention/{field}"),
                    format!(
                        "settings.logs.line_retention.{field} must be at least {MIN_LOG_LINES}"
                    ),
                ));
            }
        }

        if self.connectivity_probe.enabled {
            let problem = match self.connectivity_probe.url.as_deref() {
                None => Some(
                    "settings.connectivity_probe.url is required when connectivity probing is enabled"
                        .to_string(),
                ),
                Some(url) => parse_connectivity_probe_url(url)
                    .err()
                    .map(|error| error.to_string()),
            };
            diagnostics.extend(
                problem.map(|message| ConfigDiagnostic::new("/connectivity_probe/url", message)),
            );
        }

        diagnostics
    }

    fn tun_interface_problem(&self) -> Option<String> {
        let tun = self.tun_interface.trim();
        if tun.is_empty() {
            return Some("settings.tun_interface must not be empty".into());
        }
        if tun.len() > MAX_TUN_INTERFACE_LEN {
            return Some(format!(
                "settings.tun_interface {:?} exceeds Linux IFNAMSIZ limit ({} chars)",
                self.tun_interface, MAX_TUN_INTERFACE_LEN,
            ));
        }
        if !tun.chars().all(is_safe_slug_char) {
            return Some(format!(
                "settings.tun_interface {:?} contains disallowed characters (allowed: a-z, A-Z, 0-9, `-`, `_`)",
                self.tun_interface,
            ));
        }
        if !tun.starts_with("kvn") {
            return Some("settings.tun_interface must start with \"kvn\"".into());
        }
        None
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            legacy_default_profile: None,
            tun_interface: default_tun_interface(),
            legacy_dns_strategy: None,
            legacy_dns: DnsConfig::default(),
            geo_routing: GeoRouting::default(),
            auto_connect: false,
            kill_switch: false,
            last_connected_profile: None,
            theme: default_theme(),
            logs: LogsConfig::default(),
            legacy_log_level: None,
            hwid: String::new(),
            allow_insecure_http_subscriptions: false,
            connectivity_probe: ConnectivityProbeConfig::default(),
            icons: IconSet::Nerd,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::profile::*;

    #[test]
    fn settings_default() {
        let s = crate::test_helpers::saved_settings();
        assert_eq!(s.tun_interface, "kvn0");
        assert!(!s.auto_connect);
        assert!(!s.kill_switch);
        assert!(s.last_connected_profile.is_none());
        assert_eq!(s.geo_routing.auto_update, GeoAutoUpdate::Off);
        assert_eq!(
            s.geo_routing
                .mode(&crate::config::routing::RoutingConfig::default()),
            "global"
        );
        assert!(s.logs.show_pane);
        assert_eq!(s.logs.level, "info");
        assert_eq!(s.logs.line_retention.app, 1_000);
        assert_eq!(s.logs.line_retention.singbox, 100_000);
    }

    #[test]
    fn existing_log_settings_default_to_showing_the_pane() {
        let settings: Settings = serde_json::from_str(r#"{"logs":{"level":"debug"}}"#).unwrap();
        assert!(settings.logs.show_pane);
    }

    #[test]
    fn log_settings_round_trip_through_json() {
        let mut s = crate::test_helpers::saved_settings();
        s.logs.level = "debug".to_string();
        s.logs.show_pane = false;
        let json = serde_json::to_string(&s).unwrap();
        assert!(json.contains("\"logs\":{\"level\":\"debug\""));
        assert!(!json.contains("\"log_level\""));
        let restored: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(restored.logs.level, "debug");
        assert!(!restored.logs.show_pane);
        assert_eq!(restored.logs.line_retention.app, 1_000);
        assert_eq!(restored.logs.line_retention.singbox, 100_000);
    }

    #[test]
    fn settings_load_and_drop_legacy_default_profile() {
        let json = format!(r#"{{"default_profile":"{}"}}"#, Uuid::new_v4());
        let s: Settings = serde_json::from_str(&json).unwrap();
        let saved = serde_json::to_value(&s).unwrap();
        assert!(saved.get("default_profile").is_none());
    }

    #[test]
    fn settings_load_and_drop_legacy_dns_strategy() {
        let s: Settings = serde_json::from_str(r#"{"dns_strategy":"ipv4_only"}"#).unwrap();
        assert_eq!(s.legacy_dns_strategy, Some(DnsStrategy::OnlyIpv4));
        let saved = serde_json::to_value(&s).unwrap();
        assert!(saved.get("dns_strategy").is_none());
    }

    #[test]
    fn normalized_log_level_passes_canonical_levels_through() {
        for level in ["trace", "debug", "info", "warn", "error"] {
            assert_eq!(normalized_log_level(level), level);
        }
    }

    #[test]
    fn normalized_log_level_falls_back_to_info_on_garbage() {
        for bad in ["verbose", "", "INFO", "fatal", "panic", "kvn_tui=debug"] {
            assert_eq!(normalized_log_level(bad), "info");
        }
    }

    #[test]
    fn settings_log_level_defaults_when_absent() {
        let json = r#"{
            "tun_interface": "kvn0",
            "dns_strategy": "prefer_ipv4",
            "geo_routing": {},
            "auto_connect": false
        }"#;
        let s: Settings = serde_json::from_str(json).unwrap();
        assert_eq!(s.logs.level, "info");
        assert_eq!(s.logs.line_retention.app, 1_000);
        assert_eq!(s.logs.line_retention.singbox, 100_000);
        assert_eq!(s.geo_routing.auto_update, GeoAutoUpdate::Off);
    }

    #[test]
    fn icon_set_serde_values_round_trip() {
        for (icons, wire) in [
            (IconSet::Nerd, "\"nerd\""),
            (IconSet::Unicode, "\"unicode\""),
        ] {
            assert_eq!(serde_json::to_string(&icons).unwrap(), wire);
            assert_eq!(serde_json::from_str::<IconSet>(wire).unwrap(), icons);
        }
        assert!(serde_json::from_str::<IconSet>("\"emoji\"").is_err());
        assert_eq!(IconSet::Nerd.next(), IconSet::Unicode);
        assert_eq!(IconSet::Unicode.next(), IconSet::Nerd);
        assert_eq!(IconSet::Nerd.label(), "nerd");
        assert_eq!(IconSet::Unicode.label(), "unicode");
    }

    #[test]
    fn settings_serde_roundtrip_with_kill_switch() {
        let s = Settings {
            kill_switch: true,
            ..crate::test_helpers::saved_settings()
        };
        let json = serde_json::to_string(&s).unwrap();
        assert!(json.contains("\"kill_switch\":true"));
        let restored: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(s, restored);
        assert!(restored.kill_switch);
    }

    #[test]
    fn settings_serde_kill_switch_defaults_when_absent() {
        let json = r#"{
            "tun_interface": "kvn0",
            "dns_strategy": "prefer_ipv4",
            "geo_routing": {},
            "auto_connect": false
        }"#;
        let s: Settings = serde_json::from_str(json).unwrap();
        assert!(!s.kill_switch);
    }

    #[test]
    fn settings_diagnostics_default_ok() {
        assert_eq!(crate::test_helpers::saved_settings().diagnostics(), []);
    }

    #[test]
    fn connectivity_probe_defaults_to_https_and_missing_field_is_backward_compatible() {
        let default = crate::test_helpers::saved_settings();
        assert!(default.connectivity_probe.enabled);
        assert_eq!(
            default.connectivity_probe.url.as_deref(),
            Some("https://connectivitycheck.gstatic.com/generate_204")
        );

        let restored: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(restored.connectivity_probe, default.connectivity_probe);
    }

    #[test]
    fn new_settings_disable_http_subscriptions_by_default() {
        let default = crate::test_helpers::saved_settings();
        let restored: Settings = serde_json::from_str("{}").unwrap();

        assert!(!default.allow_insecure_http_subscriptions);
        assert!(!restored.allow_insecure_http_subscriptions);
    }

    #[test]
    fn connectivity_probe_disabled_preserves_url_without_validating_it() {
        let settings: Settings =
            serde_json::from_str(r#"{"hwid":"lnx-d415f1264a264924aa76e7f55380b0c7","connectivity_probe":{"enabled":false,"url":"not a URL"}}"#)
                .unwrap();
        assert!(!settings.connectivity_probe.enabled);
        assert_eq!(
            settings.connectivity_probe.url.as_deref(),
            Some("not a URL")
        );
        assert_eq!(settings.diagnostics(), []);
        assert!(
            serde_json::to_string(&settings)
                .unwrap()
                .contains("\"connectivity_probe\":{\"enabled\":false,\"url\":\"not a URL\"}")
        );
    }

    #[test]
    fn connectivity_probe_partial_object_fills_missing_fields_with_defaults() {
        let empty: Settings = serde_json::from_str(r#"{"connectivity_probe":{}}"#).unwrap();
        assert_eq!(empty.connectivity_probe, ConnectivityProbeConfig::default());

        let url_only: Settings =
            serde_json::from_str(r#"{"connectivity_probe":{"url":"https://probe.example/204"}}"#)
                .unwrap();
        assert_eq!(
            url_only.connectivity_probe,
            ConnectivityProbeConfig {
                enabled: true,
                url: Some("https://probe.example/204".to_string()),
            }
        );
    }

    #[test]
    fn connectivity_probe_enabled_requires_url() {
        let settings: Settings =
            serde_json::from_str(r#"{"hwid":"lnx-d415f1264a264924aa76e7f55380b0c7","connectivity_probe":{"enabled":true,"url":null}}"#).unwrap();
        let error = crate::test_helpers::single_diagnostic(settings.diagnostics()).message;
        assert!(error.contains("url is required"), "got: {error}");
    }

    #[test]
    fn connectivity_probe_validation_accepts_http_and_https() {
        for endpoint in [
            "https://example.com/generate_204?source=kvn",
            "http://127.0.0.1:8080/health",
            "https://[2001:db8::1]/",
        ] {
            parse_connectivity_probe_url(endpoint).unwrap();
        }
    }

    #[test]
    fn connectivity_probe_validation_rejects_unsafe_or_unsupported_urls() {
        for endpoint in [
            "ftp://example.com/file",
            "https://user:password@example.com/",
            "https://example.com/#fragment",
            "not a URL",
        ] {
            assert!(
                parse_connectivity_probe_url(endpoint).is_err(),
                "accepted {endpoint}"
            );
        }
    }

    #[test]
    fn settings_diagnostics_rejects_empty_tun_interface() {
        let s = Settings {
            tun_interface: "   ".into(),
            ..crate::test_helpers::saved_settings()
        };
        let err = crate::test_helpers::single_diagnostic(s.diagnostics()).message;
        assert!(err.contains("tun_interface"), "Error was: {}", err);
    }

    #[test]
    fn settings_diagnostics_rejects_overlong_tun_interface() {
        let s = Settings {
            tun_interface: "a".repeat(16),
            ..crate::test_helpers::saved_settings()
        };
        let err = crate::test_helpers::single_diagnostic(s.diagnostics()).message;
        assert!(err.contains("IFNAMSIZ"), "Error was: {}", err);
    }

    #[test]
    fn settings_diagnostics_rejects_tun_interface_with_bad_chars() {
        let s = Settings {
            tun_interface: "tun 0".into(),
            ..crate::test_helpers::saved_settings()
        };
        let err = crate::test_helpers::single_diagnostic(s.diagnostics()).message;
        assert!(err.contains("disallowed"), "Error was: {}", err);
    }

    #[test]
    fn settings_diagnostics_accepts_tun_interfaces_with_kvn_prefix() {
        for tun_interface in ["kvn", "kvn0", "kvn-work"] {
            let s = Settings {
                tun_interface: tun_interface.into(),
                ..crate::test_helpers::saved_settings()
            };
            assert_eq!(s.diagnostics(), []);
        }
    }

    #[test]
    fn settings_diagnostics_rejects_tun_interface_without_kvn_prefix() {
        let s = Settings {
            tun_interface: "tun0".into(),
            ..crate::test_helpers::saved_settings()
        };
        let err = crate::test_helpers::single_diagnostic(s.diagnostics()).message;
        assert!(err.contains("must start with \"kvn\""), "Error was: {err}");
    }

    #[test]
    fn settings_diagnostics_accepts_omarchy_sentinel() {
        let s = Settings {
            theme: OMARCHY_THEME_SENTINEL.into(),
            ..crate::test_helpers::saved_settings()
        };
        assert_eq!(s.diagnostics(), []);
    }

    #[test]
    fn settings_diagnostics_accepts_bundled_theme() {
        let s = Settings {
            theme: "tokyo-night".into(),
            ..crate::test_helpers::saved_settings()
        };
        assert_eq!(s.diagnostics(), []);
    }

    #[test]
    fn settings_diagnostics_rejects_unknown_theme() {
        let s = Settings {
            theme: "not-a-bundled-slug".into(),
            ..crate::test_helpers::saved_settings()
        };
        let err = crate::test_helpers::single_diagnostic(s.diagnostics()).message;
        assert!(err.contains("theme"), "Error was: {}", err);
    }

    #[test]
    fn settings_diagnostics_rejects_empty_theme() {
        let s = Settings {
            theme: String::new(),
            ..crate::test_helpers::saved_settings()
        };
        assert_eq!(
            crate::test_helpers::single_diagnostic(s.diagnostics()).pointer,
            "/theme"
        );
    }

    #[test]
    fn settings_diagnostics_accepts_every_canonical_log_level() {
        for level in LOG_LEVELS {
            let mut s = crate::test_helpers::saved_settings();
            s.logs.level = (*level).to_string();
            assert_eq!(s.diagnostics(), []);
        }
    }

    #[test]
    fn settings_diagnostics_rejects_unknown_log_level() {
        let mut s = crate::test_helpers::saved_settings();
        s.logs.level = "verbose".into();
        let err = crate::test_helpers::single_diagnostic(s.diagnostics()).message;
        assert!(err.contains("logs.level"), "Error was: {}", err);
    }

    #[test]
    fn settings_diagnostics_rejects_log_line_limits_below_minimum() {
        for value in [0, 1, 999] {
            let mut app = crate::test_helpers::saved_settings();
            app.logs.line_retention.app = value;
            assert_eq!(
                crate::test_helpers::single_diagnostic(app.diagnostics()).pointer,
                "/logs/line_retention/app"
            );

            let mut singbox = crate::test_helpers::saved_settings();
            singbox.logs.line_retention.singbox = value;
            assert_eq!(
                crate::test_helpers::single_diagnostic(singbox.diagnostics()).pointer,
                "/logs/line_retention/singbox"
            );
        }
    }

    #[test]
    fn settings_diagnostics_accepts_minimum_log_line_limits() {
        let mut settings = crate::test_helpers::saved_settings();
        settings.logs.line_retention.app = MIN_LOG_LINES;
        settings.logs.line_retention.singbox = MIN_LOG_LINES;
        assert_eq!(settings.diagnostics(), []);
    }

    #[test]
    fn settings_diagnostics_rejects_uppercased_log_level() {
        let mut s = crate::test_helpers::saved_settings();
        s.logs.level = "INFO".into();
        assert_eq!(
            crate::test_helpers::single_diagnostic(s.diagnostics()).pointer,
            "/logs/level"
        );
    }
}
