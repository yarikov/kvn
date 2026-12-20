mod diagnostic;
mod dns;
mod entry;
mod json_schema;
mod migrate;
mod profiles_document;
mod protocol;
mod protocol_config;
mod protocol_options;
mod routing;
mod schedule;
mod schema;
mod settings;
mod settings_document;
mod share_link;
mod subscription;
mod tls;

pub use diagnostic::ConfigDiagnostic;
pub(crate) use diagnostic::into_result;
pub use dns::{ActiveDns, DnsConfig, DnsPreset, DnsRule, DnsServer, FakeIpServer};
pub use dns::{CustomDnsPreset, FakeIpRanges};
pub(crate) use dns::{is_ip_prefix, preset_diagnostics};
pub use entry::Profile;
pub(crate) use json_schema::schema_diagnostics_against;
pub use json_schema::{
    profiles_json_schema, profiles_schema_diagnostics, settings_json_schema,
    settings_schema_diagnostics,
};
pub use profiles_document::ProfilesDocument;
pub use protocol::Protocol;
pub use protocol_config::{
    AnytlsConfig, HttpConfig, Hysteria2Config, NaiveConfig, ProtocolConfig, ShadowsocksConfig,
    ShadowtlsConfig, SocksConfig, SshConfig, TrojanConfig, TuicConfig, VlessConfig, VmessConfig,
};
pub use protocol_options::{
    Hysteria2Obfs, Hysteria2ObfsType, ShadowsocksCipher, ShadowtlsVersion, SocksVersion,
    TuicCongestion, TuicUdpRelayMode, VmessSecurity,
};
pub use routing::{GeoRegion, GeoRouting, RoutingFallback};
pub use schedule::{
    GeoAutoUpdate, RetryState, SubscriptionAutoUpdate, next_update_window_date, update_window_open,
};
pub use schema::{CURRENT_SCHEMA_VERSION, Config, ConfigFile};
pub use settings::{
    ConnectivityProbeConfig, IconSet, OMARCHY_THEME_SENTINEL, Settings, normalized_log_level,
    parse_connectivity_probe_url,
};
pub use settings_document::{SETTINGS_SCHEMA_VERSION, SettingsDocument};
pub(crate) use share_link::{
    FINALMASK_PARAM, decode_b64_lenient, read_hysteria2_finalmask, read_stream_finalmask,
};
pub use share_link::{
    SUPPORTED_SHARE_SCHEMES, encode_share_link, is_http_proxy_link, parse_share_link,
};
pub use subscription::Subscription;
#[cfg(test)]
pub use tls::WebSocketEarlyData;
pub use tls::{
    EchSettings, Flow, RealitySettings, Security, TlsCommon, TransportConfig, TransportType,
};
