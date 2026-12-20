use std::collections::HashSet;
use std::net::IpAddr;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::ConfigDiagnostic;

pub const FAKEIP_SERVER_TAG: &str = "fakeip";

#[derive(Debug, Clone, Deserialize, PartialEq, Eq, Default)]
pub(crate) enum DnsStrategy {
    #[default]
    #[serde(rename = "prefer_ipv4")]
    PreferIpv4,
    #[serde(rename = "prefer_ipv6")]
    PreferIpv6,
    #[serde(rename = "ipv4_only")]
    OnlyIpv4,
    #[serde(rename = "ipv6_only")]
    OnlyIpv6,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DnsPreset {
    CloudflareDoh,
    GoogleDot,
    Quad9Doh,
    SystemLocal,
    YandexDoh,
    AliDnsDoh,
    GoogleDoh,
    AdguardDoh,
    TencentDoh,
}

impl DnsPreset {
    const ORIGINAL: [Self; 4] = [
        Self::CloudflareDoh,
        Self::GoogleDot,
        Self::Quad9Doh,
        Self::SystemLocal,
    ];

    pub const ALL: [Self; 9] = [
        Self::CloudflareDoh,
        Self::GoogleDot,
        Self::Quad9Doh,
        Self::SystemLocal,
        Self::YandexDoh,
        Self::AliDnsDoh,
        Self::GoogleDoh,
        Self::AdguardDoh,
        Self::TencentDoh,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::CloudflareDoh => "cloudflare_doh",
            Self::GoogleDot => "google_dot",
            Self::Quad9Doh => "quad9_doh",
            Self::SystemLocal => "system_local",
            Self::YandexDoh => "yandex_doh",
            Self::AliDnsDoh => "alidns_doh",
            Self::AdguardDoh => "adguard_doh",
            Self::TencentDoh => "tencent_doh",
            Self::GoogleDoh => "google_doh",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|preset| preset.name() == name)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::CloudflareDoh => "Cloudflare DoH",
            Self::Quad9Doh => "Quad9 DoH",
            Self::GoogleDot => "Google DoT",
            Self::SystemLocal => "System local",
            Self::YandexDoh => "Yandex DoH",
            Self::AliDnsDoh => "AliDNS DoH",
            Self::GoogleDoh => "Google DoH",
            Self::AdguardDoh => "AdGuard DoH (filtered)",
            Self::TencentDoh => "Tencent DNSPod DoH",
        }
    }

    pub fn https_host(self) -> Option<&'static str> {
        match self {
            Self::YandexDoh => Some("common.dot.dns.yandex.net"),
            Self::AliDnsDoh => Some("dns.alidns.com"),
            Self::GoogleDoh => Some("dns.google"),
            Self::AdguardDoh => Some("dns.adguard-dns.com"),
            _ => None,
        }
    }

    fn matches(self, servers: &[DnsServer], final_server: &str) -> bool {
        let (canonical_servers, canonical_final) = self.canonical();
        let configured: Vec<DnsServer> =
            servers.iter().map(DnsServer::with_explicit_port).collect();
        final_server == canonical_final
            && configured.len() == canonical_servers.len()
            && canonical_servers
                .iter()
                .all(|server| configured.contains(&server.with_explicit_port()))
    }

    fn canonical(self) -> (Vec<DnsServer>, &'static str) {
        let local = DnsServer::Local {
            tag: "local".to_string(),
        };
        match self {
            Self::CloudflareDoh => (
                vec![
                    local,
                    DnsServer::Https {
                        domain_resolver: None,
                        tag: "remote".to_string(),
                        server: "1.1.1.1".to_string(),
                        server_port: None,
                        path: "/dns-query".to_string(),
                    },
                ],
                "remote",
            ),
            Self::GoogleDot => (
                vec![
                    local,
                    DnsServer::Tls {
                        domain_resolver: None,
                        tag: "remote".to_string(),
                        server: "8.8.8.8".to_string(),
                        server_port: Some(853),
                    },
                ],
                "remote",
            ),
            Self::Quad9Doh => (
                vec![
                    local,
                    DnsServer::Https {
                        domain_resolver: None,
                        tag: "remote".to_string(),
                        server: "9.9.9.9".to_string(),
                        server_port: None,
                        path: "/dns-query".to_string(),
                    },
                ],
                "remote",
            ),
            Self::SystemLocal => (vec![local], "local"),
            provider => {
                let address = match provider {
                    Self::YandexDoh => "77.88.8.8",
                    Self::AliDnsDoh => "223.5.5.5",
                    Self::GoogleDoh => "8.8.8.8",
                    Self::AdguardDoh => "94.140.14.14",
                    Self::TencentDoh => "doh.pub",
                    _ => unreachable!(),
                };
                (
                    vec![DnsServer::Https {
                        domain_resolver: None,
                        tag: "remote".into(),
                        server: address.into(),
                        server_port: None,
                        path: default_doh_path(),
                    }],
                    "remote",
                )
            }
        }
    }
}

/// A single sing-box DNS server. Variants map 1:1 onto sing-box 1.14 server types.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum DnsServer {
    Local {
        tag: String,
    },
    Udp {
        tag: String,
        server: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        server_port: Option<u16>,
        /// Tag in this preset that resolves the server hostname.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        domain_resolver: Option<String>,
    },
    Tcp {
        tag: String,
        server: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        server_port: Option<u16>,
        /// Tag in this preset that resolves the server hostname.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        domain_resolver: Option<String>,
    },
    Tls {
        tag: String,
        server: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        server_port: Option<u16>,
        /// Tag in this preset that resolves the server hostname.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        domain_resolver: Option<String>,
    },
    Https {
        tag: String,
        server: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        server_port: Option<u16>,
        /// Tag in this preset that resolves the server hostname.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        domain_resolver: Option<String>,
        #[serde(default = "default_doh_path")]
        path: String,
    },
    Quic {
        tag: String,
        server: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        server_port: Option<u16>,
        /// Tag in this preset that resolves the server hostname.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        domain_resolver: Option<String>,
    },
}

impl DnsServer {
    pub fn tag(&self) -> &str {
        match self {
            DnsServer::Local { tag }
            | DnsServer::Udp { tag, .. }
            | DnsServer::Tcp { tag, .. }
            | DnsServer::Tls { tag, .. }
            | DnsServer::Https { tag, .. }
            | DnsServer::Quic { tag, .. } => tag,
        }
    }

    pub(crate) fn tag_mut(&mut self) -> &mut String {
        match self {
            DnsServer::Local { tag }
            | DnsServer::Udp { tag, .. }
            | DnsServer::Tcp { tag, .. }
            | DnsServer::Tls { tag, .. }
            | DnsServer::Https { tag, .. }
            | DnsServer::Quic { tag, .. } => tag,
        }
    }

    pub fn resolver(&self) -> Option<&str> {
        match self {
            Self::Local { .. } => None,
            Self::Udp {
                domain_resolver, ..
            }
            | Self::Tcp {
                domain_resolver, ..
            }
            | Self::Tls {
                domain_resolver, ..
            }
            | Self::Https {
                domain_resolver, ..
            }
            | Self::Quic {
                domain_resolver, ..
            } => domain_resolver.as_deref(),
        }
    }

    fn set_resolver(&mut self, tag: String) {
        match self {
            Self::Local { .. } => {}
            Self::Udp {
                domain_resolver, ..
            }
            | Self::Tcp {
                domain_resolver, ..
            }
            | Self::Tls {
                domain_resolver, ..
            }
            | Self::Https {
                domain_resolver, ..
            }
            | Self::Quic {
                domain_resolver, ..
            } => *domain_resolver = Some(tag),
        }
    }

    pub fn address(&self) -> Option<&str> {
        match self {
            DnsServer::Udp { server, .. }
            | DnsServer::Tcp { server, .. }
            | DnsServer::Tls { server, .. }
            | DnsServer::Https { server, .. }
            | DnsServer::Quic { server, .. } => Some(server),
            DnsServer::Local { .. } => None,
        }
    }

    pub fn hostname(&self) -> Option<&str> {
        self.address()
            .filter(|address| address.parse::<IpAddr>().is_err())
    }

    fn with_explicit_port(&self) -> Self {
        let mut server = self.clone();
        let (port, default_port) = match &mut server {
            DnsServer::Udp { server_port, .. } | DnsServer::Tcp { server_port, .. } => {
                (server_port, 53)
            }
            DnsServer::Tls { server_port, .. } | DnsServer::Quic { server_port, .. } => {
                (server_port, 853)
            }
            DnsServer::Https { server_port, .. } => (server_port, 443),
            DnsServer::Local { .. } => return server,
        };
        port.get_or_insert(default_port);
        server
    }

    pub fn kind_label(&self) -> &'static str {
        match self {
            DnsServer::Local { .. } => "local",
            DnsServer::Udp { .. } => "UDP",
            DnsServer::Tcp { .. } => "TCP",
            DnsServer::Tls { .. } => "DoT",
            DnsServer::Https { .. } => "DoH",
            DnsServer::Quic { .. } => "DoQ",
        }
    }
}

/// A per-domain DNS routing rule. Maps onto sing-box `dns.rules[*]`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DnsRule {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub domain: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub domain_suffix: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub domain_keyword: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub domain_regex: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rule_set: Vec<String>,
    /// Must match a server tag of the same preset.
    pub server: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub disable_cache: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CustomDnsPreset {
    #[schemars(length(min = 1))]
    pub name: String,
    pub servers: Vec<DnsServer>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<DnsRule>,
    pub final_server: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FakeIpRanges {
    #[serde(default = "default_fakeip_v4")]
    pub inet4_range: String,
    #[serde(default = "default_fakeip_v6")]
    pub inet6_range: String,
}

impl Default for FakeIpRanges {
    fn default() -> Self {
        Self {
            inet4_range: default_fakeip_v4(),
            inet6_range: default_fakeip_v6(),
        }
    }
}

impl FakeIpRanges {
    pub(crate) fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// User-controlled DNS configuration. Replaces the hard-coded DNS section.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DnsConfig {
    #[serde(default = "default_current_preset")]
    pub current_preset: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_presets: Vec<CustomDnsPreset>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fakeip_enabled: bool,
    #[serde(default, skip_serializing_if = "FakeIpRanges::is_default")]
    pub fakeip_ranges: FakeIpRanges,
    #[serde(default, rename = "strategy", skip_serializing)]
    #[schemars(skip)]
    pub(super) legacy_strategy: Option<DnsStrategy>,
    #[serde(default, rename = "servers", skip_serializing)]
    #[schemars(skip)]
    pub(super) legacy_servers: Option<Vec<LegacyDnsServer>>,
    #[serde(default, rename = "rules", skip_serializing)]
    #[schemars(skip)]
    pub(super) legacy_rules: Option<Vec<DnsRule>>,
    #[serde(default, rename = "final_server", skip_serializing)]
    #[schemars(skip)]
    pub(super) legacy_final_server: Option<String>,
}

impl Default for DnsConfig {
    fn default() -> Self {
        Self {
            current_preset: default_current_preset(),
            custom_presets: Vec::new(),
            fakeip_enabled: false,
            fakeip_ranges: FakeIpRanges::default(),
            legacy_strategy: None,
            legacy_servers: None,
            legacy_rules: None,
            legacy_final_server: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub(super) enum LegacyDnsServer {
    Server(DnsServer),
    FakeIp(LegacyFakeIpServer),
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(super) enum LegacyFakeIpServer {
    FakeIp {
        tag: String,
        #[serde(default = "default_fakeip_v4")]
        inet4_range: String,
        #[serde(default = "default_fakeip_v6")]
        inet6_range: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveDns {
    pub https_host: Option<&'static str>,
    pub servers: Vec<DnsServer>,
    pub rules: Vec<DnsRule>,
    pub final_server: String,
    pub fakeip: Option<FakeIpServer>,
    pub fakeip_catch_all: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FakeIpServer {
    pub tag: String,
    pub ranges: FakeIpRanges,
}

impl ActiveDns {
    pub fn resolve(
        name: &str,
        presets: &[CustomDnsPreset],
        fakeip_enabled: bool,
        ranges: &FakeIpRanges,
    ) -> Option<Self> {
        let (servers, rules, final_server) = match DnsPreset::from_name(name) {
            Some(preset) => {
                let (servers, final_server) = preset.canonical();
                (servers, Vec::new(), final_server.to_string())
            }
            None => {
                let preset = presets.iter().find(|p| p.name == name)?;
                (
                    preset.servers.clone(),
                    preset.rules.clone(),
                    preset.final_server.clone(),
                )
            }
        };
        let rules_use_fakeip = rules.iter().any(|rule| rule.server == FAKEIP_SERVER_TAG);
        let fakeip = (fakeip_enabled || rules_use_fakeip).then(|| FakeIpServer {
            tag: FAKEIP_SERVER_TAG.to_string(),
            ranges: ranges.clone(),
        });
        Some(ActiveDns {
            https_host: DnsPreset::from_name(name).and_then(DnsPreset::https_host),
            servers,
            rules,
            final_server,
            fakeip,
            fakeip_catch_all: fakeip_enabled,
        })
    }

    pub fn bootstrap(mut self) -> Self {
        self.rules.clear();
        self.fakeip = None;
        self.fakeip_catch_all = false;
        let mut chain = Vec::new();
        let mut next = Some(self.final_server.clone());
        while let Some(tag) = next {
            let Some(index) = self.servers.iter().position(|s| s.tag() == tag) else {
                break;
            };
            let server = self.servers.swap_remove(index);
            next = server.resolver().map(str::to_owned);
            chain.push(server);
        }
        chain.reverse();
        self.servers = chain;
        self
    }

    pub fn final_server_entry(&self) -> Option<&DnsServer> {
        self.servers
            .iter()
            .find(|server| server.tag() == self.final_server)
    }

    pub(crate) fn scope(&mut self, role: &str) {
        let scoped = |tag: &str| format!("{role}-{tag}");
        for server in &mut self.servers {
            *server.tag_mut() = scoped(server.tag());
            if let Some(resolver) = server.resolver() {
                server.set_resolver(scoped(resolver));
            }
        }
        for rule in &mut self.rules {
            if rule.server != FAKEIP_SERVER_TAG {
                rule.server = scoped(&rule.server);
            }
        }
        self.final_server = scoped(&self.final_server);
    }
}

fn default_doh_path() -> String {
    "/dns-query".to_string()
}

fn default_fakeip_v4() -> String {
    "198.18.0.0/15".to_string()
}

fn default_fakeip_v6() -> String {
    "fc00::/18".to_string()
}

fn default_current_preset() -> String {
    DnsPreset::CloudflareDoh.name().to_string()
}

impl DnsConfig {
    pub(crate) fn prepare_for_routing(&mut self) {
        for preset in &mut self.custom_presets {
            if let Some(local) = local_server_tag(&preset.servers).map(str::to_owned) {
                for server in &mut preset.servers {
                    if server.hostname().is_some() && server.resolver().is_none() {
                        server.set_resolver(local.clone());
                    }
                }
            }
        }
        for i in 0..self.custom_presets.len() {
            let name = &self.custom_presets[i].name;
            if DnsPreset::from_name(name)
                .is_some_and(|preset| !DnsPreset::ORIGINAL.contains(&preset))
            {
                let replacement = unused_name(name, |s| self.has_preset(s));
                if &self.current_preset == name {
                    self.current_preset = replacement.clone();
                }
                self.custom_presets[i].name = replacement;
            }
        }
    }

    #[cfg(test)]
    pub fn active(&self) -> Option<ActiveDns> {
        ActiveDns::resolve(
            &self.current_preset,
            &self.custom_presets,
            self.fakeip_enabled,
            &self.fakeip_ranges,
        )
    }

    pub fn custom_preset(&self, name: &str) -> Option<&CustomDnsPreset> {
        self.custom_presets
            .iter()
            .find(|preset| preset.name == name)
    }

    pub fn has_preset(&self, name: &str) -> bool {
        DnsPreset::from_name(name).is_some() || self.custom_preset(name).is_some()
    }

    pub fn diagnostics(&self) -> Vec<ConfigDiagnostic> {
        let mut diagnostics = Vec::new();
        for (field, present) in [
            ("servers", self.legacy_servers.is_some()),
            ("rules", self.legacy_rules.is_some()),
            ("final_server", self.legacy_final_server.is_some()),
        ] {
            if present {
                diagnostics.push(ConfigDiagnostic::new(
                    format!("/{field}"),
                    format!(
                        "dns.{field} is no longer read; move it into a preset under dns.custom_presets and select it with dns.current_preset"
                    ),
                ));
            }
        }
        if !self.has_preset(&self.current_preset) {
            diagnostics.push(ConfigDiagnostic::new(
                "/current_preset",
                format!(
                    "dns.current_preset {:?} does not name a built-in or custom preset",
                    self.current_preset
                ),
            ));
        }
        diagnostics.extend(preset_diagnostics(&self.custom_presets, "custom_presets"));
        for (field, range) in [
            ("inet4_range", &self.fakeip_ranges.inet4_range),
            ("inet6_range", &self.fakeip_ranges.inet6_range),
        ] {
            if !is_ip_prefix(range) {
                diagnostics.push(ConfigDiagnostic::new(
                    format!("/fakeip_ranges/{field}"),
                    format!("dns.fakeip_ranges.{field} {range:?} is not an IP prefix"),
                ));
            }
        }
        diagnostics
    }

    pub(super) fn migrate_legacy_servers(&mut self) {
        let legacy_servers = self.legacy_servers.take();
        let legacy_rules = self.legacy_rules.take();
        let final_server = self.legacy_final_server.take();
        if legacy_servers.is_none() && legacy_rules.is_none() && final_server.is_none() {
            return;
        }
        let mut rules = legacy_rules.unwrap_or_default();
        let mut servers = Vec::new();
        let mut fakeip_ranges = None;
        let mut fakeip_tags = Vec::new();
        let legacy_servers = legacy_servers.unwrap_or_else(|| {
            DnsPreset::CloudflareDoh
                .canonical()
                .0
                .into_iter()
                .map(LegacyDnsServer::Server)
                .collect()
        });
        for server in legacy_servers {
            match server {
                LegacyDnsServer::Server(server) => servers.push(server),
                LegacyDnsServer::FakeIp(LegacyFakeIpServer::FakeIp {
                    tag,
                    inet4_range,
                    inet6_range,
                }) => {
                    fakeip_tags.push(tag);
                    fakeip_ranges.get_or_insert(FakeIpRanges {
                        inet4_range,
                        inet6_range,
                    });
                }
            }
        }
        if let Some(ranges) = fakeip_ranges {
            self.fakeip_ranges = ranges;
        }
        let mut final_server = final_server.unwrap_or_else(|| "remote".to_string());
        let taken_tags: Vec<String> = servers
            .iter()
            .map(|server| server.tag().to_string())
            .chain(fakeip_tags.iter().cloned())
            .collect();
        if let Some(server) = servers
            .iter_mut()
            .find(|server| server.tag() == FAKEIP_SERVER_TAG)
        {
            let tag = unused_name(FAKEIP_SERVER_TAG, |tag| {
                taken_tags.iter().any(|taken| taken == tag)
            });
            *server.tag_mut() = tag.clone();
            for reference in rules
                .iter_mut()
                .map(|rule| &mut rule.server)
                .chain([&mut final_server])
                .filter(|reference| *reference == FAKEIP_SERVER_TAG)
            {
                *reference = tag.clone();
            }
        }
        for rule in &mut rules {
            if fakeip_tags.contains(&rule.server) {
                rule.server = FAKEIP_SERVER_TAG.to_string();
            }
        }
        let built_in = DnsPreset::ORIGINAL
            .into_iter()
            .find(|preset| rules.is_empty() && preset.matches(&servers, &final_server));
        self.current_preset = match built_in {
            Some(preset) => preset.name().to_string(),
            None => {
                let name = unused_name("custom", |name| self.custom_preset(name).is_some());
                self.custom_presets.push(CustomDnsPreset {
                    name: name.clone(),
                    servers,
                    rules,
                    final_server,
                });
                name
            }
        };
    }
}

pub(crate) fn preset_diagnostics(presets: &[CustomDnsPreset], key: &str) -> Vec<ConfigDiagnostic> {
    let label = if key == "custom_presets" {
        "dns.custom_presets"
    } else {
        key
    };
    let mut diagnostics = Vec::new();
    let mut names = HashSet::new();
    for (idx, preset) in presets.iter().enumerate() {
        let pointer = format!("/{key}/{idx}");
        let name = preset.name.as_str();
        if name.trim().is_empty() {
            diagnostics.push(ConfigDiagnostic::new(
                format!("{pointer}/name"),
                format!("{label}: preset name must not be empty"),
            ));
        } else if DnsPreset::from_name(name).is_some() {
            diagnostics.push(ConfigDiagnostic::new(
                format!("{pointer}/name"),
                format!("{label}: {name:?} is the name of a built-in preset"),
            ));
        } else if !names.insert(name) {
            diagnostics.push(ConfigDiagnostic::new(
                format!("{pointer}/name"),
                format!("{label}: duplicate preset name {name:?}"),
            ));
        }
        let label = format!("{label}[{idx}]");
        diagnostics.extend(
            server_set_diagnostics(&preset.servers, &preset.rules, &preset.final_server)
                .into_iter()
                .map(|diagnostic| diagnostic.within(&pointer).labelled(&label)),
        );
    }
    diagnostics
}

fn server_set_diagnostics(
    servers: &[DnsServer],
    rules: &[DnsRule],
    final_server: &str,
) -> Vec<ConfigDiagnostic> {
    let mut diagnostics = Vec::new();
    let mut tags = HashSet::new();
    for (idx, server) in servers.iter().enumerate() {
        let tag = server.tag();
        let pointer = format!("/servers/{idx}/tag");
        if tag.trim().is_empty() {
            diagnostics.push(ConfigDiagnostic::new(
                pointer,
                "servers: server tag must not be empty",
            ));
        } else if tag == FAKEIP_SERVER_TAG {
            diagnostics.push(ConfigDiagnostic::new(
                pointer,
                format!("servers: tag {tag:?} is reserved for the fake-IP server"),
            ));
        } else if !tags.insert(tag) {
            diagnostics.push(ConfigDiagnostic::new(
                pointer,
                format!("servers: duplicate server tag {tag:?}"),
            ));
        }
    }
    for (idx, server) in servers.iter().enumerate() {
        let pointer = format!("/servers/{idx}/domain_resolver");
        if let Some(tag) = server.resolver() {
            if server.hostname().is_none() || !tags.contains(tag) {
                diagnostics.push(ConfigDiagnostic::new(pointer, "domain_resolver must reference a server in this preset and is only valid for a hostname"));
                continue;
            }
            let mut seen = HashSet::new();
            let mut next = Some(server);
            while let Some(entry) = next {
                if !seen.insert(entry.tag()) {
                    diagnostics.push(ConfigDiagnostic::new(pointer, "DNS resolver cycle"));
                    break;
                }
                next = entry
                    .resolver()
                    .and_then(|tag| servers.iter().find(|s| s.tag() == tag));
            }
        } else if let Some(hostname) = server.hostname() {
            diagnostics.push(ConfigDiagnostic::new(
                format!("/servers/{idx}/server"),
                format!("hostname {hostname:?} needs a domain_resolver tag"),
            ));
        }
    }
    if !tags.contains(final_server) {
        diagnostics.push(ConfigDiagnostic::new(
            "/final_server",
            format!("final_server {final_server:?} does not match any server tag"),
        ));
    }
    for (idx, rule) in rules.iter().enumerate() {
        if rule.server != FAKEIP_SERVER_TAG && !tags.contains(rule.server.as_str()) {
            diagnostics.push(ConfigDiagnostic::new(
                format!("/rules/{idx}/server"),
                format!(
                    "rules[{idx}].server {:?} does not match any server tag",
                    rule.server
                ),
            ));
        }
    }
    diagnostics
}

fn local_server_tag(servers: &[DnsServer]) -> Option<&str> {
    servers
        .iter()
        .find(|server| matches!(server, DnsServer::Local { .. }))
        .map(DnsServer::tag)
}

fn unused_name(base: &str, taken: impl Fn(&str) -> bool) -> String {
    let mut name = base.to_string();
    let mut suffix = 1;
    while taken(&name) {
        suffix += 1;
        name = format!("{base}-{suffix}");
    }
    name
}

pub(crate) fn is_ip_prefix(value: &str) -> bool {
    let Some((address, prefix_len)) = value.split_once('/') else {
        return false;
    };
    let (Ok(address), Ok(prefix_len)) = (address.parse::<IpAddr>(), prefix_len.parse::<u8>())
    else {
        return false;
    };
    let max_prefix_len = match address {
        IpAddr::V4(_) => 32,
        IpAddr::V6(_) => 128,
    };
    prefix_len <= max_prefix_len
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local() -> DnsServer {
        DnsServer::Local {
            tag: "local".into(),
        }
    }

    fn doh(tag: &str, server: &str) -> DnsServer {
        DnsServer::Https {
            domain_resolver: None,
            tag: tag.into(),
            server: server.into(),
            server_port: None,
            path: "/dns-query".into(),
        }
    }

    fn preset(name: &str, servers: Vec<DnsServer>, final_server: &str) -> CustomDnsPreset {
        CustomDnsPreset {
            name: name.into(),
            servers,
            rules: Vec::new(),
            final_server: final_server.into(),
        }
    }

    fn with_preset(preset: CustomDnsPreset) -> DnsConfig {
        DnsConfig {
            current_preset: preset.name.clone(),
            custom_presets: vec![preset],
            ..DnsConfig::default()
        }
    }

    fn pointers(dns: &DnsConfig) -> Vec<String> {
        dns.diagnostics()
            .into_iter()
            .map(|diagnostic| diagnostic.pointer)
            .collect()
    }

    #[test]
    fn active_resolves_built_in_presets_without_rules() {
        for (name, final_kind) in [
            ("cloudflare_doh", "DoH"),
            ("google_dot", "DoT"),
            ("quad9_doh", "DoH"),
            ("system_local", "local"),
        ] {
            let dns = DnsConfig {
                current_preset: name.into(),
                ..DnsConfig::default()
            };
            let active = dns.active().unwrap();
            assert_eq!(
                active.final_server_entry().unwrap().kind_label(),
                final_kind
            );
            assert!(active.rules.is_empty());
            assert!(active.fakeip.is_none());
        }
    }

    #[test]
    fn active_resolves_a_custom_preset_by_name() {
        let mut home = preset(
            "home",
            vec![local(), doh("adguard", "94.140.14.14")],
            "adguard",
        );
        home.rules.push(DnsRule {
            domain_suffix: vec!["lan".into()],
            server: "local".into(),
            ..DnsRule::default()
        });
        let active = with_preset(home.clone()).active().unwrap();
        assert_eq!(active.servers, home.servers);
        assert_eq!(active.rules, home.rules);
        assert_eq!(active.final_server, "adguard");

        let unknown = DnsConfig {
            current_preset: "missing".into(),
            ..DnsConfig::default()
        };
        assert!(unknown.active().is_none());
    }

    #[test]
    fn active_adds_the_fakeip_server_when_enabled_or_targeted_by_a_rule() {
        let mut dns = with_preset(preset("home", vec![local()], "local"));
        assert!(dns.active().unwrap().fakeip.is_none());

        dns.custom_presets[0].rules.push(DnsRule {
            domain_suffix: vec!["example.com".into()],
            server: FAKEIP_SERVER_TAG.into(),
            ..DnsRule::default()
        });
        let targeted = dns.active().unwrap();
        assert_eq!(targeted.fakeip.unwrap().tag, "fakeip");
        assert_eq!(targeted.rules.len(), 1);
        assert!(!targeted.fakeip_catch_all);

        dns.fakeip_enabled = true;
        let enabled = dns.active().unwrap();
        assert_eq!(enabled.fakeip.unwrap().ranges, FakeIpRanges::default());
        assert!(enabled.fakeip_catch_all);
    }

    #[test]
    fn preset_names_list_built_ins_before_custom_presets() {
        let dns = with_preset(preset("home", vec![local()], "local"));
        assert_eq!(
            crate::config::routing::RoutingConfig {
                dns_presets: dns.custom_presets,
                ..Default::default()
            }
            .preset_names(),
            [
                "cloudflare_doh",
                "google_dot",
                "quad9_doh",
                "system_local",
                "yandex_doh",
                "alidns_doh",
                "google_doh",
                "adguard_doh",
                "tencent_doh",
                "home"
            ]
        );
    }

    #[test]
    fn server_tag_and_kind_label_for_each_variant() {
        let servers = [
            DnsServer::Local { tag: "l".into() },
            DnsServer::Udp {
                domain_resolver: None,
                tag: "u".into(),
                server: "1.1.1.1".into(),
                server_port: None,
            },
            DnsServer::Tcp {
                domain_resolver: None,
                tag: "t".into(),
                server: "1.1.1.1".into(),
                server_port: Some(53),
            },
            DnsServer::Tls {
                domain_resolver: None,
                tag: "dot".into(),
                server: "1.1.1.1".into(),
                server_port: Some(853),
            },
            doh("doh", "1.1.1.1"),
            DnsServer::Quic {
                domain_resolver: None,
                tag: "doq".into(),
                server: "1.1.1.1".into(),
                server_port: None,
            },
        ];
        let labels: Vec<&'static str> = servers.iter().map(|s| s.kind_label()).collect();
        assert_eq!(labels, vec!["local", "UDP", "TCP", "DoT", "DoH", "DoQ"]);
        let tags: Vec<&str> = servers.iter().map(|s| s.tag()).collect();
        assert_eq!(tags, vec!["l", "u", "t", "dot", "doh", "doq"]);
    }

    #[test]
    fn server_serde_roundtrip_each_variant() {
        let servers = vec![
            DnsServer::Local { tag: "l".into() },
            DnsServer::Tls {
                domain_resolver: None,
                tag: "dot".into(),
                server: "8.8.8.8".into(),
                server_port: Some(853),
            },
            doh("doh", "1.1.1.1"),
        ];
        for s in servers {
            let json = serde_json::to_string(&s).unwrap();
            let back: DnsServer = serde_json::from_str(&json).unwrap();
            assert_eq!(s, back);
        }
    }

    #[test]
    fn dns_config_default_is_cloudflare_doh() {
        let cfg = DnsConfig::default();
        assert_eq!(cfg.current_preset, "cloudflare_doh");
        assert!(!cfg.fakeip_enabled);
        assert_eq!(cfg.diagnostics(), []);
    }

    #[test]
    fn diagnostics_rejects_legacy_fields_left_in_a_current_config() {
        let dns: DnsConfig = serde_json::from_value(serde_json::json!({
            "servers": [{ "type": "udp", "tag": "router", "server": "192.168.1.1" }],
            "rules": [],
            "final_server": "router"
        }))
        .unwrap();
        assert_eq!(pointers(&dns), ["/servers", "/rules", "/final_server"]);
        assert!(dns.diagnostics()[0].message.contains("dns.custom_presets"));
        assert_eq!(
            migrated(serde_json::json!({ "rules": [] })).diagnostics(),
            []
        );
    }

    #[test]
    fn diagnostics_rejects_an_unknown_current_preset() {
        let dns = DnsConfig {
            current_preset: "missing".into(),
            ..DnsConfig::default()
        };
        assert_eq!(pointers(&dns), ["/current_preset"]);
    }

    #[test]
    fn diagnostics_rejects_empty_duplicate_and_built_in_preset_names() {
        let dns = DnsConfig {
            custom_presets: vec![
                preset(" ", vec![local()], "local"),
                preset("home", vec![local()], "local"),
                preset("home", vec![local()], "local"),
                preset("google_dot", vec![local()], "local"),
            ],
            ..DnsConfig::default()
        };
        assert_eq!(
            pointers(&dns),
            [
                "/custom_presets/0/name",
                "/custom_presets/2/name",
                "/custom_presets/3/name",
            ]
        );
    }

    #[test]
    fn diagnostics_checks_each_preset_against_its_own_servers() {
        let mut home = preset(
            "home",
            vec![local(), doh("remote", "1.1.1.1"), doh("remote", "9.9.9.9")],
            "missing",
        );
        home.rules.push(DnsRule {
            server: "router".into(),
            ..DnsRule::default()
        });
        let dns = with_preset(home);
        assert_eq!(
            pointers(&dns),
            [
                "/custom_presets/0/servers/2/tag",
                "/custom_presets/0/final_server",
                "/custom_presets/0/rules/0/server",
            ]
        );
        let messages: Vec<String> = dns.diagnostics().into_iter().map(|d| d.message).collect();
        assert!(messages[2].starts_with("dns.custom_presets[0]: rules[0].server"));
    }

    #[test]
    fn diagnostics_reserve_the_fakeip_tag_for_rules() {
        let mut home = preset("home", vec![local(), doh("fakeip", "1.1.1.1")], "local");
        home.rules.push(DnsRule {
            server: FAKEIP_SERVER_TAG.into(),
            ..DnsRule::default()
        });
        assert_eq!(
            pointers(&with_preset(home)),
            ["/custom_presets/0/servers/1/tag"]
        );
    }

    #[test]
    fn a_legacy_hostname_gets_an_explicit_local_resolver() {
        let hostname_only =
            with_preset(preset("home", vec![doh("remote", "dns.google")], "remote"));
        let diagnostic = crate::test_helpers::single_diagnostic(hostname_only.diagnostics());
        assert_eq!(diagnostic.pointer, "/custom_presets/0/servers/0/server");
        assert!(diagnostic.message.contains("dns.google"));

        let ip_only = with_preset(preset("home", vec![doh("remote", "1.1.1.1")], "remote"));
        assert_eq!(ip_only.diagnostics(), []);
        let mut with_local = with_preset(preset(
            "home",
            vec![local(), doh("remote", "dns.google")],
            "remote",
        ));
        with_local.prepare_for_routing();
        assert_eq!(with_local.diagnostics(), []);
    }

    #[test]
    fn diagnostics_rejects_malformed_fakeip_ranges() {
        let dns = DnsConfig {
            fakeip_ranges: FakeIpRanges {
                inet4_range: "garbage".into(),
                inet6_range: "fc00::/129".into(),
            },
            ..DnsConfig::default()
        };
        assert_eq!(
            pointers(&dns),
            ["/fakeip_ranges/inet4_range", "/fakeip_ranges/inet6_range"]
        );
    }

    #[test]
    fn diagnostics_accepts_fakeip_ranges_that_sing_box_accepts() {
        for (inet4_range, inet6_range) in [
            ("198.18.0.1/15", "fc00::/18"),
            ("fc00::/18", "198.18.0.0/15"),
        ] {
            let dns = DnsConfig {
                fakeip_ranges: FakeIpRanges {
                    inet4_range: inet4_range.into(),
                    inet6_range: inet6_range.into(),
                },
                ..DnsConfig::default()
            };
            assert_eq!(dns.diagnostics(), [], "{inet4_range} / {inet6_range}");
        }
    }

    #[test]
    fn doh_path_default_applied_on_deserialize() {
        let json = r#"{"type":"https","tag":"doh","server":"1.1.1.1"}"#;
        let s: DnsServer = serde_json::from_str(json).unwrap();
        match s {
            DnsServer::Https { path, .. } => assert_eq!(path, "/dns-query"),
            _ => panic!("expected Https"),
        }
    }

    fn migrated(legacy_dns: serde_json::Value) -> DnsConfig {
        let mut dns: DnsConfig = serde_json::from_value(legacy_dns).unwrap();
        dns.migrate_legacy_servers();
        dns
    }

    #[test]
    fn migration_selects_the_built_in_preset_a_legacy_block_equals() {
        assert_eq!(
            migrated(serde_json::json!({})).current_preset,
            "cloudflare_doh"
        );
        let google = migrated(serde_json::json!({
            "servers": [
                { "type": "tls", "tag": "remote", "server": "8.8.8.8" },
                { "type": "local", "tag": "local" }
            ],
            "final_server": "remote"
        }));
        assert_eq!(google.current_preset, "google_dot");
        assert!(google.custom_presets.is_empty());
    }

    #[test]
    fn migration_keeps_a_hand_written_block_as_the_selected_custom_preset() {
        let rule = serde_json::json!({ "domain_suffix": ["lan"], "server": "local" });
        let cloudflare_with_rule = migrated(serde_json::json!({ "rules": [rule] }));
        assert_eq!(cloudflare_with_rule.current_preset, "custom");
        assert_eq!(cloudflare_with_rule.custom_presets[0].rules.len(), 1);

        let adguard = migrated(serde_json::json!({
            "servers": [
                { "type": "local", "tag": "local" },
                { "type": "https", "tag": "adguard", "server": "94.140.14.14" }
            ],
            "rules": [rule],
            "final_server": "adguard",
            "custom_presets": [{ "name": "custom", "servers": [{ "type": "local", "tag": "local" }], "final_server": "local" }]
        }));
        assert_eq!(adguard.current_preset, "custom-2");
        let preset = adguard.custom_preset("custom-2").unwrap();
        assert_eq!(preset.final_server, "adguard");
        assert_eq!(preset.servers.len(), 2);
        assert_eq!(preset.rules.len(), 1);
    }

    #[test]
    fn migration_moves_the_legacy_fakeip_ranges_to_the_global_setting() {
        let dns = migrated(serde_json::json!({
            "servers": [
                { "type": "local", "tag": "local" },
                { "type": "https", "tag": "remote", "server": "1.1.1.1" },
                { "type": "fake_ip", "tag": "fake", "inet4_range": "198.19.0.0/16" }
            ],
            "final_server": "remote",
            "fakeip_enabled": true
        }));
        assert_eq!(dns.current_preset, "cloudflare_doh");
        assert_eq!(dns.fakeip_ranges.inet4_range, "198.19.0.0/16");
        assert_eq!(dns.fakeip_ranges.inet6_range, "fc00::/18");
        assert!(dns.fakeip_enabled);
    }

    #[test]
    fn migration_points_rules_at_the_legacy_fakeip_server_to_the_reserved_tag() {
        let dns = migrated(serde_json::json!({
            "servers": [
                { "type": "local", "tag": "local" },
                { "type": "fake_ip", "tag": "fake" }
            ],
            "rules": [{ "domain_suffix": ["example.com"], "server": "fake" }],
            "final_server": "local",
            "fakeip_enabled": true
        }));
        assert_eq!(dns.current_preset, "custom");
        assert_eq!(dns.custom_presets[0].rules[0].server, FAKEIP_SERVER_TAG);
        assert_eq!(dns.diagnostics(), []);
    }

    #[test]
    fn migration_keeps_explicit_fakeip_rules_working_with_fakeip_off() {
        let dns = migrated(serde_json::json!({
            "servers": [
                { "type": "local", "tag": "local" },
                { "type": "fake_ip", "tag": "fake" }
            ],
            "rules": [{ "domain_suffix": ["example.com"], "server": "fake" }],
            "final_server": "local"
        }));
        let active = dns.active().unwrap();
        assert!(active.fakeip.is_some());
        assert_eq!(active.rules[0].server, FAKEIP_SERVER_TAG);
        assert!(!active.fakeip_catch_all);
    }

    #[test]
    fn migration_renames_a_regular_server_tagged_fakeip() {
        let dns = migrated(serde_json::json!({
            "servers": [
                { "type": "local", "tag": "local" },
                { "type": "https", "tag": "fakeip", "server": "1.1.1.1" },
                { "type": "https", "tag": "fakeip-2", "server": "9.9.9.9" }
            ],
            "rules": [{ "domain_suffix": ["lan"], "server": "fakeip" }],
            "final_server": "fakeip"
        }));
        let preset = dns.custom_preset("custom").unwrap();
        assert_eq!(preset.servers[1].tag(), "fakeip-3");
        assert_eq!(preset.rules[0].server, "fakeip-3");
        assert_eq!(preset.final_server, "fakeip-3");
        assert_eq!(dns.diagnostics(), []);
    }

    #[test]
    fn migration_is_idempotent() {
        let mut dns = migrated(serde_json::json!({
            "servers": [{ "type": "local", "tag": "local" }],
            "final_server": "local",
            "rules": [{ "domain": ["a"], "server": "local" }]
        }));
        let once = dns.clone();
        dns.migrate_legacy_servers();
        assert_eq!(dns, once);
    }
}
