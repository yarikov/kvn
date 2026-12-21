use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::LazyLock;

use anyhow::{Context, Result};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::json_pointer::escape_token;
use super::profile::{
    ConfigDiagnostic, GeoRegion, GeoRouting, into_result, schema_diagnostics_against,
};
use crate::geo::RuleSet;

use super::profile::{ActiveDns, CustomDnsPreset, DnsConfig, DnsPreset, FakeIpRanges, Settings};

pub const ROUTING_SCHEMA_VERSION: u32 = 2;

pub(crate) fn template(region: GeoRegion) -> &'static RoutingConfig {
    static TEMPLATES: LazyLock<HashMap<GeoRegion, RoutingConfig>> = LazyLock::new(|| {
        [
            (GeoRegion::Global, include_str!("../../routing/global.json")),
            (GeoRegion::Ru, include_str!("../../routing/ru.json")),
            (GeoRegion::Cn, include_str!("../../routing/cn.json")),
            (GeoRegion::Ir, include_str!("../../routing/ir.json")),
        ]
        .into_iter()
        .map(|(region, json)| {
            (
                region,
                serde_json::from_str(json).expect("valid bundled routing file"),
            )
        })
        .collect()
    });
    &TEMPLATES[&region]
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ModeDns {
    /// Preset for sites routed through the VPN.
    pub proxy: String,
    /// Preset for sites routed directly.
    pub direct: String,
    /// Direct resolver for the VPN server name and ECH.
    pub server_resolver: String,
    /// Return synthetic addresses for address queries after preset rules.
    #[serde(default)]
    pub fakeip_enabled: bool,
    /// Synthetic address ranges shared by both site resolvers.
    #[serde(default, skip_serializing_if = "FakeIpRanges::is_default")]
    pub fakeip_ranges: FakeIpRanges,
}

impl From<&DnsConfig> for ModeDns {
    fn from(dns: &DnsConfig) -> Self {
        Self {
            proxy: dns.current_preset.clone(),
            direct: dns.current_preset.clone(),
            server_resolver: dns.current_preset.clone(),
            fakeip_enabled: dns.fakeip_enabled,
            fakeip_ranges: dns.fakeip_ranges.clone(),
        }
    }
}

static SCHEMA: LazyLock<Value> = LazyLock::new(routing_json_schema);

const LEGACY_SERVICE_RULE_SETS: &[(&str, [RuleSet; 2])] = &[
    (
        "steam",
        [
            RuleSet::builtin(
                "geosite-steam",
                RuleSetKind::Geosite,
                "https://raw.githubusercontent.com/MetaCubeX/meta-rules-dat/sing/geo/geosite/steam.srs",
            ),
            RuleSet::builtin(
                "geoip-steam",
                RuleSetKind::Geoip,
                "https://raw.githubusercontent.com/MetaCubeX/meta-rules-dat/sing/asn/AS32590.srs",
            ),
        ],
    ),
    (
        "telegram",
        [
            RuleSet::builtin(
                "geosite-telegram",
                RuleSetKind::Geosite,
                "https://raw.githubusercontent.com/MetaCubeX/meta-rules-dat/sing/geo/geosite/telegram.srs",
            ),
            RuleSet::builtin(
                "geoip-telegram",
                RuleSetKind::Geoip,
                "https://raw.githubusercontent.com/MetaCubeX/meta-rules-dat/sing/geo/geoip/telegram.srs",
            ),
        ],
    ),
];

/// What a rule-set matches. kvn does not read the file, so the kind is
/// whatever the rule-set is declared as.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum RuleSetKind {
    /// IP networks, matched once the destination is resolved.
    Geoip,
    /// Domains, matched once the connection is sniffed.
    Geosite,
}

impl RuleSetKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Geoip => "geoip",
            Self::Geosite => "geosite",
        }
    }

    fn contents(self) -> &'static str {
        match self {
            Self::Geoip => "IP networks",
            Self::Geosite => "domains",
        }
    }
}

/// Where a rule-set is downloaded from and what it matches.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RuleSetSource {
    /// `geoip` for a rule-set of IP networks, `geosite` for one of domains.
    pub kind: RuleSetKind,
    /// `https://` address of the binary sing-box rule-set (`.srs`).
    pub url: String,
}

/// Where routed traffic leaves the machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Outbound {
    /// Through the VPN tunnel.
    Proxy,
    /// Straight to the network, outside the tunnel.
    Direct,
}

impl Outbound {
    pub fn tag(self) -> &'static str {
        match self {
            Self::Proxy => "proxy",
            Self::Direct => "direct",
        }
    }
}

/// What a rule does with the traffic it matches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum RuleRoute {
    /// Through the VPN tunnel.
    Proxy,
    /// Straight to the network, outside the tunnel.
    Direct,
    /// Refused: the connection is closed at once.
    Block,
    /// Switched off: the rule keeps its place and matches nothing.
    Disabled,
}

impl RuleRoute {
    pub fn tag(self) -> &'static str {
        match self {
            Self::Proxy => "proxy",
            Self::Direct => "direct",
            Self::Block => "block",
            Self::Disabled => "disabled",
        }
    }

    pub fn cycled(self, forward: bool) -> Self {
        match (self, forward) {
            (Self::Proxy, true) | (Self::Block, false) => Self::Direct,
            (Self::Direct, true) | (Self::Disabled, false) => Self::Block,
            (Self::Block, true) | (Self::Proxy, false) => Self::Disabled,
            (Self::Disabled, true) | (Self::Direct, false) => Self::Proxy,
        }
    }
}

impl From<Outbound> for RuleRoute {
    fn from(outbound: Outbound) -> Self {
        match outbound {
            Outbound::Proxy => Self::Proxy,
            Outbound::Direct => Self::Direct,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuleMatch {
    RuleSet(String),
    Domain(String),
    Ip(String),
    PrivateNetworks,
}

impl RuleMatch {
    const PRIVATE_NETWORKS: &str = "private";

    pub(crate) fn key(&self) -> &'static str {
        match self {
            Self::RuleSet(_) => "rule_set",
            Self::Domain(_) => "domain",
            Self::Ip(_) | Self::PrivateNetworks => "ip",
        }
    }

    pub(crate) fn value(&self) -> &str {
        match self {
            Self::RuleSet(value) | Self::Domain(value) | Self::Ip(value) => value,
            Self::PrivateNetworks => Self::PRIVATE_NETWORKS,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "ModeRuleFields", into = "ModeRuleFields")]
pub struct ModeRule {
    pub matches: RuleMatch,
    pub route: RuleRoute,
    pub required: bool,
}

impl ModeRule {
    pub fn rule_set(tag: &str, route: impl Into<RuleRoute>, required: bool) -> Self {
        Self {
            matches: RuleMatch::RuleSet(tag.to_string()),
            route: route.into(),
            required,
        }
    }

    #[cfg(test)]
    fn private_networks_direct() -> Self {
        Self {
            matches: RuleMatch::PrivateNetworks,
            route: RuleRoute::Direct,
            required: false,
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ModeRuleFields {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rule_set: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    domain: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ip: Option<String>,
    route: RuleRoute,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    required: bool,
}

impl TryFrom<ModeRuleFields> for ModeRule {
    type Error = String;

    fn try_from(fields: ModeRuleFields) -> Result<Self, Self::Error> {
        let matches = match (fields.rule_set, fields.domain, fields.ip) {
            (Some(tag), None, None) => RuleMatch::RuleSet(tag),
            (None, Some(domain), None) => RuleMatch::Domain(domain),
            (None, None, Some(ip)) if ip == RuleMatch::PRIVATE_NETWORKS => {
                RuleMatch::PrivateNetworks
            }
            (None, None, Some(ip)) => RuleMatch::Ip(ip),
            _ => return Err("a rule needs exactly one of rule_set, domain and ip".into()),
        };
        Ok(Self {
            matches,
            route: fields.route,
            required: fields.required,
        })
    }
}

impl From<ModeRule> for ModeRuleFields {
    fn from(rule: ModeRule) -> Self {
        let mut fields = Self {
            rule_set: None,
            domain: None,
            ip: None,
            route: rule.route,
            required: rule.required,
        };
        let value = Some(rule.matches.value().to_string());
        match rule.matches {
            RuleMatch::RuleSet(_) => fields.rule_set = value,
            RuleMatch::Domain(_) => fields.domain = value,
            RuleMatch::Ip(_) | RuleMatch::PrivateNetworks => fields.ip = value,
        }
        fields
    }
}

impl JsonSchema for ModeRule {
    fn schema_name() -> Cow<'static, str> {
        "ModeRule".into()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        let route = generator.subschema_for::<RuleRoute>();
        let branch = |key: &str, description: &str, required: bool| {
            let mut properties = serde_json::json!({
                key: { "type": "string", "minLength": 1, "description": description },
                "route": route.clone(),
            });
            if required {
                properties["required"] = serde_json::json!({
                    "type": "boolean",
                    "description": "Whether the mode needs the rule-set: while its file is missing, the mode runs without its required rules and sends their traffic to its final outbound."
                });
            }
            serde_json::json!({
                "type": "object",
                "properties": properties,
                "required": [key, "route"],
                "additionalProperties": false,
            })
        };
        schemars::json_schema!({
            "description": "Sends what one condition matches to `route` (`proxy` or `direct`), refuses it (`block`), or does nothing (`disabled`). Rules apply in order, first match wins.",
            "oneOf": [
                branch("rule_set", "Tag of a rule-set declared in `rule_sets`.", true),
                branch("domain", "A domain and its subdomains.", false),
                branch("ip", "An IP address, a CIDR network, or `private` for private networks (LAN, loopback).", false),
            ]
        })
    }
}

/// A routing mode: its rules, in order, and where the rest of the traffic goes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ModeDefinition {
    /// Identifier the settings select the mode by, such as `bypass_ru`.
    pub id: String,
    /// Name shown for the mode.
    pub name: String,
    /// Where traffic no rule matches goes: `proxy` or `direct`.
    #[serde(rename = "final")]
    pub final_outbound: Outbound,
    /// DNS providers and synthetic addresses for this mode.
    pub dns: ModeDns,
    /// Rules, in order; the first rule that matches decides.
    #[serde(default)]
    pub rules: Vec<ModeRule>,
}

/// Routing definitions, kept in `~/.config/kvn/routing.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(transform = pin_routing_schema_version)]
pub struct RoutingConfig {
    /// JSON Schema an editor checks this file against.
    #[serde(rename = "$schema", default, skip_serializing_if = "Option::is_none")]
    pub json_schema: Option<String>,
    /// Schema version of the file.
    pub schema_version: u32,
    /// Rule-sets by tag. The tag is the name sing-box and DNS rules use and
    /// names the downloaded file, `<tag>.srs`; lowercase letters, digits and
    /// inner hyphens only.
    #[serde(default)]
    pub rule_sets: BTreeMap<String, RuleSetSource>,
    /// Custom DNS presets shared by all modes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dns_presets: Vec<CustomDnsPreset>,
    /// Routing modes. The `global` mode is required and sends everything
    /// through the tunnel.
    #[serde(default)]
    pub modes: Vec<ModeDefinition>,
}

impl Default for RoutingConfig {
    fn default() -> Self {
        Self::with_region_modes(&GeoRegion::ALL)
    }
}

impl RoutingConfig {
    pub(crate) fn with_region_modes(regions: &[GeoRegion]) -> Self {
        let mut config = template(GeoRegion::Global).clone();
        for region in regions {
            config.add_region_modes(*region);
        }
        config
    }

    pub fn add_region_modes(&mut self, region: GeoRegion) -> bool {
        let mut extended = self.clone();
        let defaults = template(region);
        for mode in &defaults.modes {
            if extended.mode(&mode.id).is_none() {
                extended.modes.push(mode.clone());
            }
        }
        for (tag, source) in &defaults.rule_sets {
            extended
                .rule_sets
                .entry(tag.clone())
                .or_insert_with(|| source.clone());
        }
        if extended == *self || !extended.diagnostics().is_empty() {
            return false;
        }
        *self = extended;
        true
    }

    pub fn for_new_file(geo_routing: &GeoRouting) -> Self {
        let mut config = Self::with_region_modes(&geo_routing.used_regions());
        for (service, rule_sets) in LEGACY_SERVICE_RULE_SETS {
            if legacy_service_route(geo_routing.legacy_service_routes.as_ref(), service).is_some() {
                config.insert_all(rule_sets);
            }
        }
        config
    }

    pub(crate) fn previous_defaults(geo: &GeoRouting) -> Self {
        let mut config = Self::for_new_file(geo);
        let mut modes = Vec::new();
        for bypass in config.modes {
            modes.push(bypass.clone());
            if let Some(country) = bypass.id.strip_prefix("bypass_") {
                let mut only = bypass.clone();
                only.id = format!("only_{country}");
                only.name = format!("Only {}", country.to_uppercase());
                only.final_outbound = Outbound::Direct;
                for rule in &mut only.rules {
                    if matches!(rule.matches, RuleMatch::RuleSet(_)) {
                        rule.route = RuleRoute::Proxy;
                    }
                }
                modes.push(only);
            }
        }
        config.modes = modes;
        config
    }

    pub fn adopt_service_routes(&mut self, legacy_service_routes: &Value) -> bool {
        let mut changed = false;
        let mut rules = Vec::new();
        for (service, rule_sets) in LEGACY_SERVICE_RULE_SETS {
            let Some(route) = legacy_service_route(Some(legacy_service_routes), service) else {
                continue;
            };
            for rule_set in rule_sets {
                if !self.rule_sets.contains_key(&*rule_set.tag) {
                    self.insert_all(std::slice::from_ref(rule_set));
                    changed = true;
                }
                rules.push((
                    rule_set.kind,
                    ModeRule::rule_set(&rule_set.tag, route, false),
                ));
            }
        }
        rules.sort_by_key(|(kind, _)| *kind != RuleSetKind::Geosite);
        let rules: Vec<ModeRule> = rules.into_iter().map(|(_, rule)| rule).collect();
        for mode in &mut self.modes {
            let missing: Vec<ModeRule> = rules
                .iter()
                .filter(|rule| !mode.rules.iter().any(|own| own.matches == rule.matches))
                .cloned()
                .collect();
            changed |= !missing.is_empty();
            mode.rules.splice(0..0, missing);
        }
        changed
    }

    pub fn active_mode(&self, settings: &Settings) -> &ModeDefinition {
        self.mode(settings.geo_routing.mode(self))
            .expect("validated routing has a global mode")
    }

    pub fn uses_direct_dns(&self, mode: &ModeDefinition, rules: &[ModeRule]) -> bool {
        self.uses_site_dns(mode, rules, Outbound::Direct)
    }

    fn uses_site_dns(&self, mode: &ModeDefinition, rules: &[ModeRule], role: Outbound) -> bool {
        mode.final_outbound == role
            || rules.iter().any(|rule| {
                let applies = rule.route == RuleRoute::from(role)
                    || (role == Outbound::Proxy && rule.route == RuleRoute::Block);
                applies
                    && match &rule.matches {
                        RuleMatch::Domain(_) => true,
                        RuleMatch::RuleSet(tag) => self
                            .rule_sets
                            .get(tag)
                            .is_some_and(|s| s.kind == RuleSetKind::Geosite),
                        _ => false,
                    }
            })
    }

    pub fn active_dns(&self, settings: &Settings) -> [Option<ActiveDns>; 3] {
        let mode = self.active_mode(settings);
        let dns = &mode.dns;
        let proxy = self.uses_site_dns(mode, &mode.rules, Outbound::Proxy);
        let bootstrap = self
            .preset(dns, &dns.server_resolver)
            .map(ActiveDns::bootstrap);
        [
            proxy.then(|| self.preset(dns, &dns.proxy)).flatten(),
            self.uses_direct_dns(mode, &mode.rules)
                .then(|| self.preset(dns, &dns.direct))
                .flatten(),
            bootstrap,
        ]
    }

    pub fn preset(&self, dns: &ModeDns, name: &str) -> Option<ActiveDns> {
        ActiveDns::resolve(
            name,
            &self.dns_presets,
            dns.fakeip_enabled,
            &dns.fakeip_ranges,
        )
    }

    pub fn preset_names(&self) -> Vec<&str> {
        DnsPreset::ALL
            .into_iter()
            .map(|preset| -> &str { preset.name() })
            .chain(self.dns_presets.iter().map(|p| p.name.as_str()))
            .collect()
    }

    pub fn mode(&self, id: &str) -> Option<&ModeDefinition> {
        self.modes.iter().find(|mode| mode.id == id)
    }

    pub fn declares(&self, id: &str) -> bool {
        id == GLOBAL_MODE_ID || self.mode(id).is_some()
    }

    pub fn mode_ids(&self) -> Vec<&str> {
        self.modes.iter().map(|mode| mode.id.as_str()).collect()
    }

    pub fn mode_name(&self, id: &str) -> String {
        match self.mode(id) {
            Some(definition) => definition.name.clone(),
            None if id == GLOBAL_MODE_ID => "Global".to_string(),
            None => id.to_string(),
        }
    }

    fn insert_all(&mut self, rule_sets: &[RuleSet]) {
        for rule_set in rule_sets {
            self.rule_sets.insert(
                rule_set.tag.to_string(),
                RuleSetSource {
                    kind: rule_set.kind,
                    url: rule_set.url.to_string(),
                },
            );
        }
    }

    pub(crate) fn rule_set(&self, tag: &str) -> Option<RuleSet> {
        self.rule_sets.get(tag).map(|source| RuleSet {
            tag: Cow::Owned(tag.to_string()),
            kind: source.kind,
            url: Cow::Owned(source.url.clone()),
        })
    }

    pub fn diagnostics(&self) -> Vec<ConfigDiagnostic> {
        let mut diagnostics = Vec::new();
        let mut tags_by_url: HashMap<&str, &str> = HashMap::new();
        for (tag, source) in &self.rule_sets {
            let pointer = format!("/rule_sets/{}", escape_token(tag));
            if !is_valid_tag(tag) {
                diagnostics.push(problem(
                    pointer.clone(),
                    "tag must be lowercase letters, digits and inner hyphens",
                ));
            }
            let url_pointer = format!("{pointer}/url");
            if !is_https_url(&source.url) {
                diagnostics.push(problem(url_pointer.clone(), "must be an https:// address"));
            }
            if let Some(first) = tags_by_url.insert(&source.url, tag) {
                tags_by_url.insert(&source.url, first);
                diagnostics.push(problem(
                    url_pointer,
                    format!("rule set {first} already uses this address"),
                ));
            }
        }
        for builtin in crate::geo::RULE_SETS.iter() {
            if let Some(source) = self.rule_sets.get(&*builtin.tag)
                && source.kind != builtin.kind
            {
                diagnostics.push(problem(
                    format!("/rule_sets/{}/kind", escape_token(&builtin.tag)),
                    format!(
                        "must be {}: {} is a list of {}",
                        builtin.kind.as_str(),
                        builtin.tag,
                        builtin.kind.contents()
                    ),
                ));
            }
        }
        diagnostics.extend(
            super::profile::preset_diagnostics(&self.dns_presets, "dns_presets")
                .into_iter()
                .map(|d| problem(d.pointer, d.message)),
        );
        diagnostics.extend(self.mode_diagnostics());
        diagnostics
    }

    fn mode_diagnostics(&self) -> Vec<ConfigDiagnostic> {
        let mut diagnostics = Vec::new();
        let mut ids = HashSet::new();
        for (index, mode) in self.modes.iter().enumerate() {
            let pointer = format!("/modes/{index}");
            let dns = &mode.dns;
            for (field, name) in [
                ("proxy", &dns.proxy),
                ("direct", &dns.direct),
                ("server_resolver", &dns.server_resolver),
            ] {
                if DnsPreset::from_name(name).is_none()
                    && !self.dns_presets.iter().any(|p| p.name == *name)
                {
                    diagnostics.push(problem(
                        format!("{pointer}/dns/{field}"),
                        format!("unknown DNS preset {name:?}"),
                    ));
                }
            }
            if dns.server_resolver == DnsPreset::TencentDoh.name() {
                diagnostics.push(problem(
                    format!("{pointer}/dns/server_resolver"),
                    "doh.pub needs a separate bootstrap resolver",
                ));
            }
            for (key, value) in [
                ("inet4_range", &dns.fakeip_ranges.inet4_range),
                ("inet6_range", &dns.fakeip_ranges.inet6_range),
            ] {
                if !super::profile::is_ip_prefix(value) {
                    diagnostics.push(problem(
                        format!("{pointer}/dns/fakeip_ranges/{key}"),
                        "invalid IP prefix",
                    ));
                }
            }
            if !is_valid_mode_id(&mode.id) {
                diagnostics.push(problem(
                    format!("{pointer}/id"),
                    "must be lowercase letters, digits and inner hyphens or underscores",
                ));
            }
            if !ids.insert(mode.id.as_str()) {
                diagnostics.push(problem(
                    format!("{pointer}/id"),
                    format!("mode {} is declared twice", mode.id),
                ));
            }
            if mode.id == GLOBAL_MODE_ID && mode.final_outbound != Outbound::Proxy {
                diagnostics.push(problem(
                    format!("{pointer}/final"),
                    "must be proxy: the global mode sends everything through the tunnel",
                ));
            }
            for (rule_index, rule) in mode.rules.iter().enumerate() {
                if mode.id == GLOBAL_MODE_ID && rule.required {
                    diagnostics.push(problem(
                        format!("{pointer}/rules/{rule_index}/required"),
                        "must be false: the global mode runs whenever the selected mode is missing, so it must not wait for a download",
                    ));
                }
                let rule_pointer = format!("{pointer}/rules/{rule_index}/{}", rule.matches.key());
                match &rule.matches {
                    RuleMatch::RuleSet(tag) if !self.rule_sets.contains_key(tag) => {
                        diagnostics.push(problem(
                            rule_pointer,
                            format!("rule set {tag} is not declared in rule_sets"),
                        ));
                    }
                    RuleMatch::Domain(domain) if !is_plain_domain(domain) => {
                        diagnostics.push(problem(
                            rule_pointer,
                            "must be a domain such as example.com, without a scheme, path, wildcard or spaces; it matches the domain and its subdomains",
                        ));
                    }
                    RuleMatch::Ip(ip) if !is_ip_or_network(ip) => {
                        diagnostics.push(problem(
                            rule_pointer,
                            "must be an IP address, a CIDR network such as 10.0.0.0/8, or private",
                        ));
                    }
                    _ => {}
                }
            }
        }
        if self.mode(GLOBAL_MODE_ID).is_none() {
            diagnostics.push(problem(
                "/modes".to_string(),
                "the global mode is missing; it is required",
            ));
        }
        diagnostics
    }
}

pub const GLOBAL_MODE_ID: &str = "global";

fn is_plain_domain(domain: &str) -> bool {
    !domain.contains(|c: char| c == '*' || c == '/' || c.is_whitespace())
}

fn is_ip_or_network(value: &str) -> bool {
    value.parse::<std::net::IpAddr>().is_ok() || super::profile::is_ip_prefix(value)
}

fn is_valid_mode_id(id: &str) -> bool {
    !id.is_empty()
        && id.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && id.ends_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

fn problem(pointer: String, message: impl std::fmt::Display) -> ConfigDiagnostic {
    let message = format!("{pointer}: {message}");
    ConfigDiagnostic::new(pointer, message)
}

fn legacy_service_route(legacy_service_routes: Option<&Value>, service: &str) -> Option<Outbound> {
    match legacy_service_routes?.get(service)?.as_str()? {
        "proxy" => Some(Outbound::Proxy),
        "direct" => Some(Outbound::Direct),
        _ => None,
    }
}

fn is_valid_tag(tag: &str) -> bool {
    !tag.is_empty()
        && !tag.starts_with('-')
        && !tag.ends_with('-')
        && tag
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

fn is_https_url(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|url| url.scheme() == "https" && url.host().is_some())
}

fn pin_routing_schema_version(schema: &mut schemars::Schema) {
    if let Some(version) = schema
        .get_mut("properties")
        .and_then(|properties| properties.get_mut("schema_version"))
        .and_then(Value::as_object_mut)
    {
        version.insert("const".into(), ROUTING_SCHEMA_VERSION.into());
    }
}

pub fn routing_json_schema() -> Value {
    schemars::generate::SchemaSettings::draft07()
        .into_generator()
        .into_root_schema_for::<RoutingConfig>()
        .to_value()
}

pub fn load_routing_at(
    path: &Path,
    geo_routing: &GeoRouting,
    create_missing: bool,
) -> Result<RoutingConfig> {
    match fs::read_to_string(path) {
        Ok(contents) => {
            let config = parse_routing(&contents, path)?;
            if create_missing && super::schema_version_of(&contents, path)? == 1 {
                super::recovery::preserve_at(
                    path,
                    super::recovery::RecoveryKind::RoutingMigration,
                    contents.as_bytes(),
                )?;
                write_routing_at(path, &config, |bytes| {
                    crate::atomic_write::write_if_unchanged(path, bytes, Some(contents.as_bytes()))
                })?;
            }
            Ok(config)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let config = RoutingConfig::for_new_file(geo_routing);
            if create_missing {
                create_routing_at(path, &config)?;
            }
            Ok(config)
        }
        Err(error) => Err(error).with_context(|| format!("Failed to read {path:?}")),
    }
}

#[derive(Debug)]
pub(crate) enum RoutingProblem {
    Json(serde_json::Error),
    NewerSchema(u64),
    Invalid(Vec<ConfigDiagnostic>),
    Shape(serde_json::Error),
}

impl RoutingProblem {
    pub(crate) fn into_error(self, path: &Path) -> anyhow::Error {
        match self {
            Self::Json(error) | Self::Shape(error) => {
                anyhow::Error::new(error).context(format!("Failed to parse {path:?}"))
            }
            Self::NewerSchema(version) => anyhow::anyhow!(
                "{path:?} uses schema_version {version}, newer than this build supports (max {ROUTING_SCHEMA_VERSION}); upgrade kvn"
            ),
            Self::Invalid(diagnostics) => match into_result(diagnostics) {
                Err(error) => error.context(format!("Invalid {path:?}")),
                Ok(()) => anyhow::anyhow!("Invalid {path:?}"),
            },
        }
    }
}

pub(crate) fn check_routing(contents: &str) -> std::result::Result<RoutingConfig, RoutingProblem> {
    check_with_dns(contents, &DnsConfig::default())
}

pub(crate) fn check_with_dns(
    contents: &str,
    dns: &DnsConfig,
) -> std::result::Result<RoutingConfig, RoutingProblem> {
    let mut document: Value = serde_json::from_str(contents).map_err(RoutingProblem::Json)?;
    if document["schema_version"] == 1 {
        document["schema_version"] = ROUTING_SCHEMA_VERSION.into();
        if let Some(modes) = document["modes"].as_array_mut() {
            for mode in modes.iter_mut().filter_map(Value::as_object_mut) {
                mode.entry("dns")
                    .or_insert_with(|| serde_json::json!(ModeDns::from(dns)));
            }
        }
        if !dns.custom_presets.is_empty() && document.get("dns_presets").is_none() {
            document["dns_presets"] = serde_json::json!(dns.custom_presets);
        }
    }
    if let Some(version) = document.get("schema_version").and_then(Value::as_u64)
        && version > u64::from(ROUTING_SCHEMA_VERSION)
    {
        return Err(RoutingProblem::NewerSchema(version));
    }
    let mut diagnostics = schema_diagnostics_against(&SCHEMA, &document);
    let config: RoutingConfig = match serde_json::from_value(document) {
        Ok(config) => config,
        Err(error) if diagnostics.is_empty() => return Err(RoutingProblem::Shape(error)),
        Err(_) => return Err(RoutingProblem::Invalid(diagnostics)),
    };
    let reported: HashSet<String> = diagnostics
        .iter()
        .map(|diagnostic| diagnostic.pointer.clone())
        .collect();
    diagnostics.extend(
        config
            .diagnostics()
            .into_iter()
            .filter(|diagnostic| !reported.contains(&diagnostic.pointer)),
    );
    if diagnostics.is_empty() {
        Ok(config)
    } else {
        Err(RoutingProblem::Invalid(diagnostics))
    }
}

fn parse_routing(contents: &str, path: &Path) -> Result<RoutingConfig> {
    check_routing(contents).map_err(|problem| problem.into_error(path))
}

pub(crate) fn update_routing_at(
    path: &Path,
    change: impl FnOnce(&mut RoutingConfig) -> bool,
) -> Result<RoutingConfig> {
    let (contents, mut config) = read_routing(path)?;
    if change(&mut config) {
        into_result(config.diagnostics())
            .with_context(|| format!("Refusing to update {path:?}"))?;
        let json = serde_json::to_string_pretty(&config)?;
        crate::atomic_write::write_if_unchanged(path, json.as_bytes(), Some(contents.as_bytes()))
            .with_context(|| format!("Failed to update {path:?}"))?;
    }
    Ok(config)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum RoutingEditBase {
    Parsed(Box<RoutingConfig>),
    Raw(String),
}

#[derive(Debug, PartialEq)]
pub(crate) enum RoutingCommit {
    Saved(RoutingConfig),
    Conflict {
        current: Box<RoutingConfig>,
        paths: Vec<String>,
    },
}

#[cfg(test)]
pub(crate) fn commit_edit_at(
    path: &Path,
    base: &RoutingEditBase,
    edited: &RoutingConfig,
) -> Result<RoutingCommit> {
    commit_edit_with_mode(path, base, edited, None)
}

pub(crate) fn commit_edit_with_mode(
    path: &Path,
    base: &RoutingEditBase,
    edited: &RoutingConfig,
    selected_mode: Option<&str>,
) -> Result<RoutingCommit> {
    let contents = fs::read_to_string(path).with_context(|| format!("Failed to read {path:?}"))?;
    into_result(edited.diagnostics()).context("The edited routing.json is invalid")?;
    let saved = match base {
        RoutingEditBase::Parsed(base) => {
            let current = parse_routing(&contents, path)
                .context("routing.json changed while it was being edited and is now invalid")?;
            let edited = RoutingConfig {
                json_schema: base.json_schema.clone(),
                ..edited.clone()
            };
            match super::merge::merge_routing(base, &current, &edited) {
                Ok(merged) => merged,
                Err(super::merge::MergeError::Conflicts(paths)) => {
                    return Ok(RoutingCommit::Conflict {
                        current: Box::new(current),
                        paths,
                    });
                }
                Err(super::merge::MergeError::Invalid(message)) => anyhow::bail!(message),
            }
        }
        RoutingEditBase::Raw(original) => {
            anyhow::ensure!(
                contents == *original,
                "routing.json changed while it was being edited; open it again to edit the current file"
            );
            super::recovery::preserve_at(
                path,
                super::recovery::RecoveryKind::RoutingArchive,
                contents.as_bytes(),
            )?;
            edited.clone()
        }
    };
    if let Some(id) = selected_mode {
        anyhow::ensure!(
            saved.declares(id),
            "Mode {id} no longer exists in routing.json"
        );
    }
    let json = serde_json::to_string_pretty(&saved)?;
    crate::atomic_write::write_if_unchanged(path, json.as_bytes(), Some(contents.as_bytes()))
        .with_context(|| format!("Failed to update {path:?}"))?;
    Ok(RoutingCommit::Saved(saved))
}

fn read_routing(path: &Path) -> Result<(String, RoutingConfig)> {
    let contents = fs::read_to_string(path).with_context(|| format!("Failed to read {path:?}"))?;
    let config = parse_routing(&contents, path)?;
    Ok((contents, config))
}

pub(crate) fn load_routing_for_recovery(path: &Path) -> Result<RoutingConfig> {
    read_routing(path).map(|(_, config)| config)
}

pub(crate) fn replace_routing_at(path: &Path, config: &RoutingConfig) -> Result<()> {
    write_routing_at(path, config, |json| crate::atomic_write::write(path, json))
}

fn create_routing_at(path: &Path, config: &RoutingConfig) -> Result<()> {
    write_routing_at(path, config, |json| {
        crate::atomic_write::write_if_unchanged(path, json, None)
    })
}

fn write_routing_at(
    path: &Path,
    config: &RoutingConfig,
    write: impl FnOnce(&[u8]) -> Result<()>,
) -> Result<()> {
    let dir = path.parent().context("Invalid routing config path")?;
    fs::create_dir_all(dir).with_context(|| format!("Failed to create {dir:?}"))?;
    let json = serde_json::to_string_pretty(config)?;
    write(json.as_bytes()).with_context(|| format!("Failed to write {path:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn pointers(config: &RoutingConfig) -> Vec<String> {
        config
            .diagnostics()
            .into_iter()
            .map(|diagnostic| diagnostic.pointer)
            .collect()
    }

    fn custom(url: &str) -> RuleSetSource {
        RuleSetSource {
            kind: RuleSetKind::Geosite,
            url: url.to_string(),
        }
    }

    fn geo_routing(regions: &[GeoRegion], legacy: Option<Value>) -> GeoRouting {
        GeoRouting {
            legacy_current_region: regions.first().copied(),
            legacy_selected_region_modes: regions
                .iter()
                .map(|region| (*region, GLOBAL_MODE_ID.to_string()))
                .collect(),
            legacy_service_routes: legacy,
            ..GeoRouting::default()
        }
    }

    fn mode_ids(config: &RoutingConfig) -> Vec<&str> {
        config.modes.iter().map(|mode| mode.id.as_str()).collect()
    }

    #[test]
    fn a_new_file_declares_only_the_rule_sets_its_modes_use_and_passes_its_own_checks() {
        assert!(
            RoutingConfig::for_new_file(&GeoRouting::default())
                .rule_sets
                .is_empty()
        );

        let config = RoutingConfig::for_new_file(&geo_routing(&[GeoRegion::Ru], None));

        let tags: Vec<&str> = config.rule_sets.keys().map(String::as_str).collect();
        assert_eq!(tags, ["geoip-ru", "geosite-category-ru"]);
        assert_eq!(
            config.rule_set("geoip-ru"),
            crate::geo::RULE_SETS
                .iter()
                .find(|rule_set| rule_set.tag == "geoip-ru")
                .cloned()
        );
        assert!(config.diagnostics().is_empty());
        let document = serde_json::to_value(&config).unwrap();
        assert!(schema_diagnostics_against(&SCHEMA, &document).is_empty());
    }

    #[test]
    fn a_new_file_holds_global_and_the_modes_of_the_regions_in_use() {
        assert_eq!(
            mode_ids(&RoutingConfig::for_new_file(&GeoRouting::default())),
            ["global"]
        );

        let config =
            RoutingConfig::for_new_file(&geo_routing(&[GeoRegion::Cn, GeoRegion::Ru], None));

        assert_eq!(mode_ids(&config), ["global", "bypass_ru", "bypass_cn"]);
        assert!(config.diagnostics().is_empty());
    }

    #[test]
    fn bundled_configs_are_complete_install_and_reset_templates() {
        for (region, direct) in [
            (GeoRegion::Global, None),
            (GeoRegion::Ru, Some("yandex_doh")),
            (GeoRegion::Cn, Some("alidns_doh")),
            (GeoRegion::Ir, Some("cloudflare_doh")),
        ] {
            let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join(format!("routing/{}.json", region.as_str()));
            let json = fs::read_to_string(file).unwrap();
            let config = check_routing(&json).unwrap();
            assert_eq!(config, RoutingConfig::with_region_modes(&[region]));
            assert_eq!(&config.modes[0], &template(GeoRegion::Global).modes[0]);
            assert_eq!(config.modes.len(), 1 + usize::from(direct.is_some()));
            for mode in &config.modes {
                let mut expected = ModeDns::from(&DnsConfig::default());
                expected.server_resolver = "google_doh".into();
                if mode.id != GLOBAL_MODE_ID {
                    expected.direct = direct.unwrap().into();
                }
                assert_eq!(mode.dns, expected);
            }
        }
    }

    #[test]
    fn routing_schema_checks_servers_and_rules_in_the_shared_catalog() {
        let mut doc = serde_json::to_value(RoutingConfig::default()).unwrap();
        doc["dns_presets"] = json!([{"name":"office","servers":[
            {"type":"local","tag":"lan"},
            {"type":"udp","tag":"udp","server":"192.168.1.1","server_port":53},
            {"type":"tcp","tag":"tcp","server":"1.0.0.1"},
            {"type":"tls","tag":"tls","server":"8.8.8.8"},
            {"type":"https","tag":"https","server":"dns.example","domain_resolver":"udp","path":"/dns-query"},
            {"type":"quic","tag":"quic","server":"9.9.9.9"}
        ],"rules":[{"server":"lan","domain_suffix":["lan"],"disable_cache":true}],"final_server":"https"}]);
        doc["modes"][0]["dns"]["proxy"] = "office".into();
        check_routing(&doc.to_string()).unwrap();
        doc["dns_presets"][0]["servers"][0]["typo"] = true.into();
        doc["dns_presets"][0]["servers"][1]
            .as_object_mut()
            .unwrap()
            .remove("server");
        let errors = schema_diagnostics_against(&SCHEMA, &doc);
        assert!(
            errors
                .iter()
                .any(|d| d.pointer == "/dns_presets/0/servers/0/typo")
        );
        assert!(
            errors
                .iter()
                .any(|d| d.pointer == "/dns_presets/0/servers/1")
        );
    }

    #[test]
    fn dns_diagnostics_locate_cycles_missing_roles_and_unknown_references() {
        let mut routing = RoutingConfig {
            dns_presets: serde_json::from_value(json!([{"name":"home","servers":[
            {"type":"https","tag":"first","server":"first.example","domain_resolver":"second"},
            {"type":"https","tag":"second","server":"second.example","domain_resolver":"first"}
        ],"rules":[{"server":"missing"}],"final_server":"absent"}]))
            .unwrap(),
            ..RoutingConfig::default()
        };
        routing.modes[0].dns.proxy = "unknown".into();
        routing.modes[0].dns.server_resolver = "tencent_doh".into();
        let errors = pointers(&routing);
        for path in [
            "/dns_presets/0/servers/0/domain_resolver",
            "/dns_presets/0/rules/0/server",
            "/dns_presets/0/final_server",
            "/modes/0/dns/proxy",
            "/modes/0/dns/server_resolver",
        ] {
            assert!(errors.iter().any(|p| p == path), "{errors:?}");
        }
        for field in ["proxy", "direct", "server_resolver"] {
            let mut document = serde_json::to_value(RoutingConfig::default()).unwrap();
            document["modes"][0]["dns"]
                .as_object_mut()
                .unwrap()
                .remove(field);
            assert!(!schema_diagnostics_against(&SCHEMA, &document).is_empty());
        }
    }

    #[test]
    fn migrated_modes_route_their_region_as_before() {
        let config = crate::test_helpers::migrated_routing();

        let global = config.mode("global").unwrap();
        assert_eq!(global.name, "Global");
        assert_eq!(global.final_outbound, Outbound::Proxy);
        assert!(global.rules.is_empty());

        let only_ir = config.mode("only_ir").unwrap();
        assert_eq!(only_ir.name, "Only IR");
        assert_eq!(only_ir.final_outbound, Outbound::Direct);
        assert_eq!(
            only_ir.rules,
            [
                ModeRule::private_networks_direct(),
                ModeRule::rule_set("geosite-category-ir", Outbound::Proxy, true),
                ModeRule::rule_set("geoip-ir", Outbound::Proxy, true),
            ]
        );
        assert_eq!(
            config.mode("bypass_cn").unwrap().rules[1].route,
            RuleRoute::Direct
        );
    }

    #[test]
    fn a_new_file_keeps_the_enabled_service_overrides_as_rule_sets() {
        let legacy = json!({ "steam": "direct", "telegram": "disabled" });

        let config = RoutingConfig::for_new_file(&geo_routing(&[], Some(legacy)));

        let steam = [
            (
                "geosite-steam",
                RuleSetKind::Geosite,
                "https://raw.githubusercontent.com/MetaCubeX/meta-rules-dat/sing/geo/geosite/steam.srs",
            ),
            (
                "geoip-steam",
                RuleSetKind::Geoip,
                "https://raw.githubusercontent.com/MetaCubeX/meta-rules-dat/sing/asn/AS32590.srs",
            ),
        ];
        for (tag, kind, url) in steam {
            let rule_set = config.rule_set(tag).unwrap();
            assert_eq!((rule_set.kind, &*rule_set.url), (kind, url));
            assert_eq!(rule_set.key(), format!("{tag}.srs"));
        }
        assert!(config.rule_set("geosite-telegram").is_none());

        let both = RoutingConfig::for_new_file(&geo_routing(
            &[],
            Some(json!({ "steam": "proxy", "telegram": "direct" })),
        ));
        for tag in ["geosite-telegram", "geoip-telegram"] {
            assert!(both.rule_set(tag).is_some(), "{tag}");
        }
        assert!(both.diagnostics().is_empty());
    }

    #[test]
    fn service_routes_become_the_first_rules_of_every_mode() {
        let legacy = json!({ "steam": "direct", "telegram": "proxy" });
        let mut config = RoutingConfig::for_new_file(&geo_routing(&[GeoRegion::Ru], None));
        config.rule_sets.insert(
            "geoip-telegram".into(),
            RuleSetSource {
                kind: RuleSetKind::Geoip,
                url: "https://mirror.example/telegram.srs".into(),
            },
        );

        assert!(config.adopt_service_routes(&legacy));

        let expected: Vec<(&str, RuleRoute)> = vec![
            ("geosite-steam", RuleRoute::Direct),
            ("geosite-telegram", RuleRoute::Proxy),
            ("geoip-steam", RuleRoute::Direct),
            ("geoip-telegram", RuleRoute::Proxy),
        ];
        for mode in &config.modes {
            let leading: Vec<(&str, RuleRoute)> = mode.rules[..4]
                .iter()
                .map(|rule| match &rule.matches {
                    RuleMatch::RuleSet(tag) => (tag.as_str(), rule.route),
                    other => panic!("expected a rule-set rule, got {other:?}"),
                })
                .collect();
            assert_eq!(leading, expected, "{}", mode.id);
            assert!(mode.rules[..4].iter().all(|rule| !rule.required));
        }
        assert_eq!(
            config.mode("bypass_ru").unwrap().rules[4..6],
            [
                ModeRule::private_networks_direct(),
                ModeRule::rule_set("geosite-category-ru", Outbound::Direct, true),
            ]
        );
        assert_eq!(
            config.rule_sets["geoip-telegram"].url,
            "https://mirror.example/telegram.srs"
        );
        assert!(config.diagnostics().is_empty());
        assert!(!config.adopt_service_routes(&legacy));
    }

    #[test]
    fn disabled_service_routes_add_nothing() {
        let mut config = RoutingConfig::default();

        assert!(!config.adopt_service_routes(&json!({ "steam": "disabled" })));
        assert!(!config.adopt_service_routes(&json!({})));
    }

    #[test]
    fn diagnostics_point_at_the_offending_rule_set() {
        let mut config = RoutingConfig::default();
        config
            .rule_sets
            .insert("Ads/List".into(), custom("https://example.com/ads.srs"));
        config
            .rule_sets
            .insert("plain".into(), custom("http://example.com/plain.srs"));
        config
            .rule_sets
            .insert("zz-copy".into(), custom("https://example.com/ads.srs"));
        config.rule_sets.get_mut("geoip-ir").unwrap().kind = RuleSetKind::Geosite;

        assert_eq!(
            pointers(&config),
            [
                "/rule_sets/Ads~1List",
                "/rule_sets/plain/url",
                "/rule_sets/zz-copy/url",
                "/rule_sets/geoip-ir/kind",
            ]
        );
        let messages: Vec<String> = config
            .diagnostics()
            .into_iter()
            .map(|diagnostic| diagnostic.message)
            .collect();
        assert!(
            messages[2].contains("rule set Ads/List already uses"),
            "{messages:?}"
        );
        assert!(
            messages[3].contains("must be geoip: geoip-ir is a list of IP networks"),
            "{messages:?}"
        );
    }

    #[test]
    fn diagnostics_point_at_the_offending_mode() {
        let mut config = crate::test_helpers::migrated_routing();
        config.rule_sets.remove("geoip-cn");
        let global = config
            .modes
            .iter_mut()
            .find(|mode| mode.id == "global")
            .unwrap();
        global.final_outbound = Outbound::Direct;
        global.rules = serde_json::from_value(json!([
            { "ip": "10.0.0.0/8", "route": "direct" },
            { "ip": "2001:db8::1", "route": "direct" },
            { "ip": "10.0.0.300", "route": "direct" },
            { "domain": "corp.example", "route": "direct" },
            { "domain": "*.corp.example", "route": "direct" },
            { "domain": "https://corp.example", "route": "direct" },
            { "domain": "corp example", "route": "direct" },
        ]))
        .unwrap();
        let mut copy = config.mode("only_ir").unwrap().clone();
        copy.id = "Only IR".into();
        config.modes.push(copy.clone());
        copy.id = "only_ir".into();
        config.modes.push(copy);

        let cn = config
            .modes
            .iter()
            .position(|mode| mode.id == "bypass_cn")
            .unwrap();
        let only_cn = config
            .modes
            .iter()
            .position(|mode| mode.id == "only_cn")
            .unwrap();
        let last = config.modes.len() - 1;
        assert_eq!(
            pointers(&config),
            [
                "/modes/0/final".to_string(),
                "/modes/0/rules/2/ip".to_string(),
                "/modes/0/rules/4/domain".to_string(),
                "/modes/0/rules/5/domain".to_string(),
                "/modes/0/rules/6/domain".to_string(),
                format!("/modes/{cn}/rules/2/rule_set"),
                format!("/modes/{only_cn}/rules/2/rule_set"),
                format!("/modes/{}/id", last - 1),
                format!("/modes/{last}/id"),
            ]
        );

        config.modes.retain(|mode| mode.id != "global");
        assert!(pointers(&config).contains(&"/modes".to_string()));

        let mut config = crate::test_helpers::migrated_routing();
        config.modes[0]
            .rules
            .push(ModeRule::rule_set("geoip-ru", Outbound::Direct, true));
        assert_eq!(pointers(&config), ["/modes/0/rules/0/required"]);
    }

    #[test]
    fn tags_are_lowercase_words_joined_by_hyphens() {
        for tag in ["ads", "geoip-steam", "list-2"] {
            assert!(is_valid_tag(tag), "{tag}");
        }
        for tag in ["", "-ads", "ads-", "Ads", "ads_list", "ads.srs", "../ads"] {
            assert!(!is_valid_tag(tag), "{tag}");
        }
    }

    #[test]
    fn mode_ids_are_lowercase_words_joined_by_hyphens_or_underscores() {
        for id in ["global", "bypass_ru", "work-2"] {
            assert!(is_valid_mode_id(id), "{id}");
        }
        for id in ["", "_work", "work-", "Work", "work mode"] {
            assert!(!is_valid_mode_id(id), "{id}");
        }
    }

    #[test]
    fn a_missing_file_is_created_only_when_asked() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("kvn").join("routing.json");
        let in_use = geo_routing(&[GeoRegion::Ir], Some(json!({ "telegram": "proxy" })));

        let shown = load_routing_at(&path, &in_use, false).unwrap();
        assert!(!path.exists());

        let created = load_routing_at(&path, &in_use, true).unwrap();
        assert_eq!(created, shown);
        assert!(created.rule_set("geoip-telegram").is_some());
        assert!(created.mode("only_ir").is_none());
        assert_eq!(
            load_routing_at(&path, &GeoRouting::default(), true).unwrap(),
            created
        );
    }

    #[test]
    fn an_existing_file_is_read_as_written() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("routing.json");
        let mut config = RoutingConfig::default();
        config
            .rule_sets
            .insert("ads".into(), custom("https://example.com/ads.srs"));
        fs::write(&path, serde_json::to_string(&config).unwrap()).unwrap();

        assert_eq!(
            load_routing_at(&path, &geo_routing(&[GeoRegion::Ru], None), true).unwrap(),
            config
        );
    }

    #[test]
    fn an_invalid_file_is_refused_with_the_offending_pointer() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("routing.json");
        let mut document = serde_json::to_value(RoutingConfig::default()).unwrap();
        document["rule_sets"]["ads"] = json!({ "kind": "geosite", "uri": "https://x/ads.srs" });
        fs::write(&path, document.to_string()).unwrap();
        let schema_error = format!(
            "{:#}",
            load_routing_at(&path, &GeoRouting::default(), true).unwrap_err()
        );
        assert!(schema_error.contains("/rule_sets/ads"), "{schema_error}");

        document["rule_sets"]["ads"] = json!({ "kind": "geosite", "url": "http://x/ads.srs" });
        fs::write(&path, document.to_string()).unwrap();
        let check_error = format!(
            "{:#}",
            load_routing_at(&path, &GeoRouting::default(), true).unwrap_err()
        );
        assert!(
            check_error.contains("/rule_sets/ads/url: must be an https:// address"),
            "{check_error}"
        );

        document["schema_version"] = json!(ROUTING_SCHEMA_VERSION + 1);
        fs::write(&path, document.to_string()).unwrap();
        let version_error = format!(
            "{:#}",
            load_routing_at(&path, &GeoRouting::default(), true).unwrap_err()
        );
        assert!(version_error.contains("upgrade kvn"), "{version_error}");
    }

    #[test]
    fn region_modes_are_added_once_with_their_rule_sets() {
        let mut config = RoutingConfig::for_new_file(&GeoRouting::default());

        assert!(config.add_region_modes(GeoRegion::Cn));
        assert_eq!(mode_ids(&config), ["global", "bypass_cn"]);
        assert_eq!(
            config.rule_set("geoip-cn"),
            crate::geo::RULE_SETS
                .iter()
                .find(|rule_set| rule_set.tag == "geoip-cn")
                .cloned()
        );
        assert!(!config.add_region_modes(GeoRegion::Cn));
        assert!(!config.add_region_modes(GeoRegion::Global));
    }

    #[test]
    fn region_modes_that_would_break_the_file_are_not_added() {
        let mut config = RoutingConfig::for_new_file(&GeoRouting::default());
        config.rule_sets.remove("geoip-ir");
        config
            .rule_sets
            .insert("mirror".into(), custom(&crate::geo::RULE_SETS[4].url));
        let before = config.clone();

        assert!(!config.add_region_modes(GeoRegion::Ir));
        assert_eq!(config, before);
    }

    #[test]
    fn modes_are_listed_and_named_from_the_file() {
        let mut config = RoutingConfig::for_new_file(&GeoRouting::default());
        config.modes[0].name = "Everything".into();
        config.add_region_modes(GeoRegion::Ru);

        assert_eq!(config.mode_ids(), ["global", "bypass_ru"]);
        assert_eq!(config.mode_name("global"), "Everything");
        assert_eq!(config.mode_name("bypass_ru"), "Bypass RU");
        assert_eq!(config.mode_name("work"), "work");
        assert!(config.declares("bypass_ru"));
        assert!(!config.declares("work"));

        config.modes.clear();
        assert!(config.declares("global"));
        assert_eq!(config.mode_name("global"), "Global");
    }

    #[test]
    fn a_rule_names_exactly_one_condition_and_round_trips() {
        let rules = json!([
            { "rule_set": "geoip-ru", "route": "direct", "required": true },
            { "domain": "corp.example", "route": "direct" },
            { "ip": "private", "route": "direct" },
            { "ip": "10.0.0.0/8", "route": "proxy" },
        ]);
        let parsed: Vec<ModeRule> = serde_json::from_value(rules.clone()).unwrap();
        assert_eq!(parsed[2].matches, RuleMatch::PrivateNetworks);
        assert_eq!(parsed[3].matches, RuleMatch::Ip("10.0.0.0/8".into()));
        assert_eq!(serde_json::to_value(&parsed).unwrap(), rules);

        for rule in [
            json!({ "route": "direct" }),
            json!({ "domain": "a.example", "ip": "10.0.0.1", "route": "direct" }),
        ] {
            let error = serde_json::from_value::<ModeRule>(rule).unwrap_err();
            assert!(error.to_string().contains("exactly one of"), "{error}");
        }
    }

    #[test]
    fn the_schema_allows_required_only_on_rule_set_rules() {
        let mut document = serde_json::to_value(RoutingConfig::default()).unwrap();
        document["modes"][0]["rules"] = json!([
            { "domain": "corp.example", "route": "direct", "required": true }
        ]);
        let diagnostics = schema_diagnostics_against(&SCHEMA, &document);
        assert!(
            diagnostics
                .iter()
                .any(|diagnostic| diagnostic.pointer.starts_with("/modes/0/rules/0")),
            "{diagnostics:?}"
        );

        document["modes"][0]["rules"] = json!([
            { "domain": "corp.example", "route": "direct" },
            { "rule_set": "geoip-ru", "route": "direct", "required": false },
        ]);
        assert!(schema_diagnostics_against(&SCHEMA, &document).is_empty());
    }

    fn written(routing: &RoutingConfig) -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("routing.json");
        std::fs::write(&path, serde_json::to_string_pretty(routing).unwrap()).unwrap();
        (dir, path)
    }

    fn renamed(routing: &RoutingConfig, id: &str, name: &str) -> RoutingConfig {
        let mut routing = routing.clone();
        routing
            .modes
            .iter_mut()
            .find(|mode| mode.id == id)
            .unwrap()
            .name = name.into();
        routing
    }

    #[test]
    fn a_saved_edit_merges_with_the_file_and_drops_the_editor_schema() {
        let base = crate::test_helpers::migrated_routing();
        let (_dir, path) = written(&renamed(&base, "bypass_ru", "Russia"));
        let mut edited = renamed(&base, "bypass_cn", "China");
        edited.json_schema = Some("file:///run/user/1000/kvn/routing.schema.json".into());

        let commit = commit_edit_at(
            &path,
            &RoutingEditBase::Parsed(Box::new(base.clone())),
            &edited,
        )
        .unwrap();

        let on_disk = load_routing_at(&path, &GeoRouting::default(), false).unwrap();
        assert_eq!(commit, RoutingCommit::Saved(on_disk.clone()));
        assert_eq!(on_disk.mode_name("bypass_ru"), "Russia");
        assert_eq!(on_disk.mode_name("bypass_cn"), "China");
        assert_eq!(on_disk.json_schema, None);
    }

    #[test]
    fn an_edit_of_a_mode_changed_on_disk_returns_the_conflict_and_leaves_the_file() {
        let base = RoutingConfig::default();
        let current = renamed(&base, "bypass_ru", "Russia");
        let (_dir, path) = written(&current);
        let before = std::fs::read_to_string(&path).unwrap();

        let commit = commit_edit_at(
            &path,
            &RoutingEditBase::Parsed(Box::new(base.clone())),
            &renamed(&base, "bypass_ru", "RU"),
        )
        .unwrap();

        assert_eq!(
            commit,
            RoutingCommit::Conflict {
                current: Box::new(current),
                paths: vec!["modes[bypass_ru].name".into()],
            }
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
    }

    #[test]
    fn a_fixed_invalid_file_replaces_it_and_keeps_a_recovery_copy() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("routing.json");
        std::fs::write(&path, "{ broken").unwrap();
        let edited = RoutingConfig {
            json_schema: Some("./my.schema.json".into()),
            ..RoutingConfig::default()
        };

        let commit =
            commit_edit_at(&path, &RoutingEditBase::Raw("{ broken".into()), &edited).unwrap();

        assert_eq!(commit, RoutingCommit::Saved(edited.clone()));
        assert_eq!(
            load_routing_at(&path, &GeoRouting::default(), false).unwrap(),
            edited
        );
        let copies: Vec<_> = std::fs::read_dir(dir.path().join("recovery"))
            .unwrap()
            .map(|entry| std::fs::read_to_string(entry.unwrap().path()).unwrap())
            .collect();
        assert_eq!(copies, ["{ broken"]);
    }

    #[test]
    fn an_edit_that_fails_the_routing_checks_is_not_saved() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("routing.json");
        std::fs::write(&path, "{ broken").unwrap();
        let mut edited = RoutingConfig::default();
        edited.modes.retain(|mode| mode.id != "global");

        let error =
            commit_edit_at(&path, &RoutingEditBase::Raw("{ broken".into()), &edited).unwrap_err();

        assert!(format!("{error:#}").contains("global mode is missing"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ broken");
    }

    #[test]
    fn an_invalid_file_changed_while_editing_is_not_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("routing.json");
        std::fs::write(&path, "{ broken again").unwrap();

        let error = commit_edit_at(
            &path,
            &RoutingEditBase::Raw("{ broken".into()),
            &RoutingConfig::default(),
        )
        .unwrap_err();

        assert!(format!("{error:#}").contains("changed while it was being edited"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ broken again");
    }
}
