use anyhow::Context;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr};
use std::path::PathBuf;

use crate::config::profile::{
    ActiveDns, DnsRule, DnsServer, FINALMASK_PARAM, FakeIpServer, NaiveConfig, Profile,
    ProtocolConfig, RoutingFallback, Settings, SocksConfig, SocksVersion, read_stream_finalmask,
};
use crate::config::routing::RoutingConfig;
use crate::geo::{RuleSet, RuleSetKind};
use crate::route_plan::{Outbound, PlanEntry, PlanMatch, RouteAction, RoutePlan};
use crate::singbox::outbound::{
    build_anytls_outbound, build_http_outbound, build_hysteria2_outbound, build_naive_outbound,
    build_shadowsocks_outbound, build_shadowtls_outbounds, build_socks_outbound,
    build_ssh_outbound, build_trojan_outbound, build_tuic_outbound, build_vless_outbound,
    build_vmess_outbound, proxy_carries_udp,
};

const DNS_STRATEGY: &str = "ipv4_only";

#[derive(Debug, Clone, Default)]
pub struct GeoAvailability {
    pub rule_sets: HashMap<String, PathBuf>,
}

impl GeoAvailability {
    pub fn path(&self, rule_set: &RuleSet) -> Option<&PathBuf> {
        self.rule_sets.get(&*rule_set.tag)
    }

    pub fn lacks_rule_sets_of(&self, plan: &RoutePlan) -> bool {
        plan.required_rule_sets()
            .any(|rule_set| self.path(rule_set).is_none())
    }

    pub fn skipped_rule_sets(&self, plan: &RoutePlan) -> Vec<RuleSet> {
        let mut skipped: Vec<RuleSet> = Vec::new();
        for rule_set in plan.optional_rule_sets() {
            if self.path(rule_set).is_none() && !skipped.contains(rule_set) {
                skipped.push(rule_set.clone());
            }
        }
        skipped
    }

    pub fn routing_fallback(&self, plan: &RoutePlan) -> Option<RoutingFallback> {
        self.lacks_rule_sets_of(plan).then_some(plan.fallback)
    }

    #[cfg(test)]
    pub fn all() -> Self {
        let rule_sets = crate::geo::RULE_SETS
            .iter()
            .map(|rule_set| {
                (
                    rule_set.tag.to_string(),
                    PathBuf::from("/geo").join(rule_set.key()),
                )
            })
            .collect();
        Self { rule_sets }
    }
}

pub fn generate_test_config(
    profile: &Profile,
    socks_port: u16,
    input: RoutingInput<'_>,
) -> anyhow::Result<Value> {
    let mut outbounds = build_outbound(profile)?;
    let dns = build_dns(
        profile,
        input,
        &mut outbounds,
        &HashMap::new(),
        &[],
        Outbound::Proxy,
        true,
    )?;
    Ok(json!({
        "log": { "level": "warn" },
        "inbounds": [{
            "type": "socks",
            "tag": "socks-in",
            "listen": "127.0.0.1",
            "listen_port": socks_port
        }],
        "outbounds": outbounds,
        "dns":dns,
        "route": { "final": "proxy", "default_mark": 666, "auto_detect_interface": true, "default_domain_resolver":resolver(&dns["final"]) }
    }))
}

#[derive(Clone, Copy)]
pub struct RoutingInput<'a> {
    pub settings: &'a Settings,
    pub routing: &'a RoutingConfig,
}

pub fn generate_config(
    profile: &Profile,
    input: RoutingInput,
    geo: &GeoAvailability,
    clash_api_port: u16,
    runs_in_fallback: bool,
) -> anyhow::Result<Value> {
    let plan = RoutePlan::for_settings(input.settings, input.routing);
    if !runs_in_fallback && geo.lacks_rule_sets_of(&plan) {
        anyhow::bail!(
            "{} routing needs its region rule-sets, which are not downloaded",
            input
                .routing
                .mode_name(input.settings.geo_routing.mode(input.routing))
        );
    }
    build_config(profile, input, &plan, geo, clash_api_port)
}

fn build_config(
    profile: &Profile,
    input: RoutingInput,
    plan: &RoutePlan,
    geo: &GeoAvailability,
    clash_api_port: u16,
) -> anyhow::Result<Value> {
    let settings = input.settings;
    let mut proxy_outbounds = build_outbound(profile)?;
    let routed_rule_sets: RoutedRuleSets = plan
        .rule_sets()
        .filter(|rule_set| geo.path(rule_set).is_some())
        .map(|rule_set| (&*rule_set.tag, rule_set.kind))
        .collect();
    let routes = domain_routes(plan, geo);
    let dns = build_dns(
        profile,
        input,
        &mut proxy_outbounds,
        &routed_rule_sets,
        &routes,
        plan.final_outbound,
        false,
    )?;
    let mode = input.routing.active_mode(settings);
    let direct = if routes.iter().any(|(_, action)| *action == DIRECT)
        || plan.final_outbound == Outbound::Direct
    {
        let active = input
            .routing
            .preset(&mode.dns, &mode.dns.direct)
            .context("unknown direct DNS preset")?;
        resolver(&json!(format!("direct-{}", active.final_server)))
    } else {
        resolver(&dns["final"])
    };
    proxy_outbounds.push(json!({"type":"direct","tag":"direct","domain_resolver":direct}));
    let resolvers = RouteResolvers {
        default_domain: direct,
        destination: resolver(&dns["final"]),
    };
    let (route, rule_sets) = build_route(plan, resolvers, geo);
    let mut cache_file = json!({ "enabled": true });
    if let Some(path) = crate::paths::singbox_cache_path() {
        cache_file["path"] = json!(path.to_string_lossy());
    }
    if mode.dns.fakeip_enabled {
        cache_file["store_fakeip"] = json!(true);
    }

    let mut config = json!({
        "log": {
            "level": crate::config::profile::normalized_log_level(&settings.logs.level),
            "output": crate::paths::singbox_log_path().to_string_lossy(),
            "timestamp": true
        },
        "dns": dns,
        "inbounds": [
            {
                "type": "tun",
                "tag": "tun-in",
                "interface_name": settings.tun_interface.clone(),
                "address": ["10.222.0.1/30"],
                "mtu": 1420,
                "auto_route": true,
                "strict_route": true,
                "stack": "gvisor"
            }
        ],
        "outbounds": proxy_outbounds,
        "route": route,
        "experimental": {
            "cache_file": cache_file,
            "clash_api": {
                "external_controller": format!("127.0.0.1:{clash_api_port}")
            }
        }
    });

    if !rule_sets.is_empty() {
        config["route"]["rule_set"] = json!(rule_sets);
    }

    Ok(config)
}

type RoutedRuleSets<'a> = HashMap<&'a str, RuleSetKind>;

fn resolver(server: &Value) -> Value {
    json!({"server":server,"strategy":DNS_STRATEGY})
}

fn role_servers(upstreams: &DnsUpstreams, bootstrap: Option<&str>) -> Vec<Value> {
    upstreams
        .active
        .servers
        .iter()
        .map(|server| {
            let mut value = build_dns_server(
                server,
                server.resolver().or(bootstrap),
                upstreams.is_tunnelled(server),
            );
            if let Some(host) = upstreams.active.https_host
                && server.tag() == upstreams.active.final_server
            {
                value["tls"] = json!({"enabled":true,"server_name":host});
                value["headers"] = json!({"Host":host});
            }
            value
        })
        .collect()
}

fn site_rules(
    active: &ActiveDns,
    routed: &RoutedRuleSets,
    scope: Option<&Map<String, Value>>,
) -> Vec<Value> {
    let mut rules = Vec::new();
    for rule in active_dns_rules(active, routed) {
        rules.extend(dns_rule_values(rule, &active.final_server, routed));
    }
    rules.extend(fakeip_catch_all_rule(active));
    if let Some(scope) = scope {
        for rule in &mut rules {
            let fields = rule.as_object_mut().unwrap();
            let mut action = Map::new();
            for key in ["server", "action", "disable_cache"] {
                if let Some(value) = fields.remove(key) {
                    action.insert(key.into(), value);
                }
            }
            if fields.is_empty() {
                *fields = scope.clone();
            } else {
                *rule = json!({"type":"logical","mode":"and","rules":[scope,fields]});
            }
            rule.as_object_mut().unwrap().extend(action);
        }
        rules.push(with_server(
            Value::Object(scope.clone()),
            &active.final_server,
            false,
        ));
    }
    rules
}

pub(super) fn bootstrap_dns(
    profile: &Profile,
    input: RoutingInput<'_>,
) -> anyhow::Result<(Vec<Value>, String)> {
    let dns = &input.routing.active_mode(input.settings).dns;
    let mut bootstrap = input
        .routing
        .preset(dns, &dns.server_resolver)
        .context("Unknown Bootstrap DNS preset")?
        .bootstrap();
    bootstrap.scope("bootstrap");
    let bootstrap = DnsUpstreams::new(bootstrap, false, profile);
    let servers = role_servers(&bootstrap, None);
    Ok((servers, bootstrap.active.final_server))
}

fn build_dns(
    profile: &Profile,
    input: RoutingInput<'_>,
    outbounds: &mut [Value],
    routed: &RoutedRuleSets,
    routes: &[DomainRoute],
    final_outbound: Outbound,
    probe: bool,
) -> anyhow::Result<Value> {
    let mode = &input.routing.active_mode(input.settings).dns;
    let preset = |name: &str| {
        input
            .routing
            .preset(mode, name)
            .with_context(|| format!("Unknown DNS preset {name:?}"))
    };
    let (mut servers, bootstrap_tag) = bootstrap_dns(profile, input)?;
    for outbound in outbounds.iter_mut() {
        if outbound["server"]
            .as_str()
            .is_some_and(|s| s.parse::<IpAddr>().is_err())
        {
            outbound["domain_resolver"] = resolver(&json!(bootstrap_tag));
        }
    }
    let mut rules: Vec<Value> = ech_lookup_rule(&ech_dns_lookup_names(outbounds), &bootstrap_tag)
        .into_iter()
        .collect();
    let mut roles = HashMap::new();
    let mut fakeip = None;
    for (role, name) in [
        (Outbound::Proxy, &mode.proxy),
        (Outbound::Direct, &mode.direct),
    ] {
        if final_outbound != role && !routes.iter().any(|(_, action)| dns_role(*action) == role) {
            continue;
        }
        let mut active = preset(name)?;
        active.scope(role.tag());
        if probe {
            active.rules.clear();
            active.fakeip = None;
            active.fakeip_catch_all = false;
        }
        if let Some(server) = &active.fakeip {
            fakeip = Some(fakeip_server_value(server));
        }
        let upstreams = DnsUpstreams::new(active, role == Outbound::Proxy, profile);
        servers.extend(role_servers(&upstreams, Some(&bootstrap_tag)));
        roles.insert(role, upstreams.active);
    }
    servers.extend(fakeip);
    let count = routes
        .iter()
        .rposition(|(_, action)| dns_role(*action) != final_outbound)
        .map_or(0, |i| i + 1);
    for (scope, action) in routes.iter().take(count) {
        rules.extend(site_rules(&roles[&dns_role(*action)], routed, Some(scope)));
    }
    let active = &roles[&final_outbound];
    rules.extend(site_rules(active, routed, None));
    let mut block = json!({"servers":servers,"final":active.final_server,"strategy":DNS_STRATEGY});
    if !rules.is_empty() {
        block["rules"] = Value::Array(rules);
    }
    Ok(block)
}

fn ech_dns_lookup_names(outbounds: &[Value]) -> Vec<String> {
    outbounds
        .iter()
        .map(|outbound| &outbound["tls"])
        .filter(|tls| tls["ech"]["enabled"] == json!(true) && tls["ech"].get("config").is_none())
        .filter_map(|tls| tls["server_name"].as_str())
        .map(|name| name.trim_end_matches('.').to_ascii_lowercase())
        .filter(|name| !name.is_empty() && name.parse::<std::net::IpAddr>().is_err())
        .collect()
}

fn ech_lookup_rule(names: &[String], bootstrap_tag: &str) -> Option<Value> {
    (!names.is_empty()).then(|| {
        json!({
            "query_type": ["HTTPS"],
            "domain": names,
            "server": bootstrap_tag,
        })
    })
}

type DomainRoute = (Map<String, Value>, RouteAction);

const DIRECT: RouteAction = RouteAction::Outbound(Outbound::Direct);

fn dns_role(action: RouteAction) -> Outbound {
    match action {
        RouteAction::Outbound(outbound) => outbound,
        RouteAction::Reject => Outbound::Proxy,
    }
}

fn domain_routes(plan: &RoutePlan, geo: &GeoAvailability) -> Vec<DomainRoute> {
    route_matches(plan, |rule_set| geo.path(rule_set).is_some())
        .into_iter()
        .filter(|route_match| route_match.needs == Destination::Name)
        .map(|route_match| (route_match.condition(), route_match.action))
        .collect()
}

fn active_dns_rules<'a>(
    active: &'a ActiveDns,
    routed_rule_sets: &RoutedRuleSets,
) -> impl Iterator<Item = &'a DnsRule> {
    active.rules.iter().filter(|rule| {
        rule.rule_set
            .iter()
            .all(|tag| routed_rule_sets.contains_key(tag.as_str()))
    })
}

const ADDRESS_QUERY_TYPES: [&str; 2] = ["A", "AAAA"];

fn fakeip_catch_all_rule(active: &ActiveDns) -> Option<Value> {
    let fakeip = active.fakeip.as_ref().filter(|_| active.fakeip_catch_all)?;
    let fakeip_tag = fakeip.tag.as_str();
    Some(json!({
        "query_type": ADDRESS_QUERY_TYPES,
        "server": fakeip_tag,
    }))
}

struct DnsUpstreams {
    active: ActiveDns,
    through_proxy: bool,
    carries_udp: bool,
}

impl DnsUpstreams {
    fn new(active: ActiveDns, through_proxy: bool, profile: &Profile) -> Self {
        Self {
            active,
            through_proxy,
            carries_udp: proxy_carries_udp(&profile.config),
        }
    }

    fn udp_servers_kept_out_of_tunnel(&self) -> impl Iterator<Item = &DnsServer> {
        self.active.servers.iter().filter(|server| {
            !self.carries_udp && is_udp_server(server) && self.is_public_behind_proxy(server)
        })
    }

    fn is_tunnelled(&self, server: &DnsServer) -> bool {
        self.is_public_behind_proxy(server) && (self.carries_udp || !is_udp_server(server))
    }

    fn is_public_behind_proxy(&self, server: &DnsServer) -> bool {
        server
            .address()
            .is_some_and(|address| self.through_proxy && !is_local_address(address))
    }
}

const CERTIFICATE_FINGERPRINT_PIN_KEYS: [&str; 2] = ["pinSHA256", "pcs"];

pub fn certificate_pin_warning(profile: &Profile) -> Option<String> {
    let key = CERTIFICATE_FINGERPRINT_PIN_KEYS.into_iter().find(|key| {
        profile
            .share_link_params
            .get(*key)
            .and_then(serde_json::Value::as_str)
            .is_some_and(|pin| !pin.is_empty())
    })?;
    Some(format!(
        "{key} is not checked: sing-box pins certificate public keys, not the certificate fingerprint the link gives, so the server certificate is verified only as the profile's TLS settings allow (not at all with insecure)"
    ))
}

pub fn ech_dns_warning(
    profile: &Profile,
    settings: &Settings,
    routing: &RoutingConfig,
) -> Option<String> {
    let outbounds = build_outbound(profile).ok()?;
    let name = ech_dns_lookup_names(&outbounds).into_iter().next()?;
    let dns = &routing.active_mode(settings).dns;
    let active = routing.preset(dns, &dns.server_resolver)?;
    let final_server = active.final_server_entry()?;
    let encrypted = matches!(
        final_server,
        DnsServer::Tls { .. } | DnsServer::Https { .. } | DnsServer::Quic { .. }
    );
    (!encrypted).then(|| {
        format!(
            "ECH config for {name:?} is looked up over unencrypted DNS ({}) before connecting, so the server name ECH hides is visible on the network; choose a DoH, DoT or DoQ DNS preset, or use a link that carries the ECH config",
            final_server.kind_label()
        )
    })
}

pub fn dns_bypass_warning(
    profile: &Profile,
    settings: &Settings,
    routing: &RoutingConfig,
) -> Option<String> {
    let mode = routing.active_mode(settings);
    let dns = &mode.dns;
    let mut warnings = Vec::new();
    if [
        Some(&dns.proxy),
        routing
            .uses_direct_dns(mode, &mode.rules)
            .then_some(&dns.direct),
        Some(&dns.server_resolver),
    ]
    .into_iter()
    .flatten()
    .any(|name| name == "system_local")
    {
        warnings
            .push("System local resolves names outside the VPN using your system DNS".to_owned());
    }
    let active = routing.preset(dns, &dns.proxy)?;
    let upstreams = DnsUpstreams::new(active, true, profile);
    let servers: Vec<String> = upstreams
        .udp_servers_kept_out_of_tunnel()
        .map(|server| format!("{:?} ({})", server.tag(), server.kind_label()))
        .collect();
    if !servers.is_empty() {
        warnings.push(format!(
            "DNS server {} bypasses the VPN: the {} profile {:?} cannot carry UDP, so its queries are sent directly; use an https, tls or tcp DNS server to keep them in the tunnel",
            servers.join(", "),
            profile.protocol(),
            profile.name,
        ));
    }
    (!warnings.is_empty()).then(|| warnings.join(". "))
}

pub fn rule_order_dns_warning(
    settings: &Settings,
    routing: &RoutingConfig,
    states: &crate::geo::RuleSetStates,
) -> Option<String> {
    let dns = &routing.active_mode(settings).dns;
    let plan = RoutePlan::for_settings(settings, routing);
    if !dns.fakeip_enabled || plan.final_outbound != Outbound::Direct {
        return None;
    }
    let matches = route_matches(&plan, |rule_set| {
        crate::geo::rule_set_present(states, rule_set)
    });
    let first_address_rule = matches
        .iter()
        .position(|route_match| route_match.needs == Destination::Address)?;
    let tunnelled_names: Vec<String> = matches[first_address_rule..]
        .iter()
        .filter(|route_match| {
            route_match.needs == Destination::Name && route_match.action != DIRECT
        })
        .map(|route_match| route_match.values.join(", "))
        .collect();
    (!tunnelled_names.is_empty()).then(|| {
        format!(
            "{} is looked up past the VPN: it sits below {}, whose address check resolves names through direct DNS in this mode; move it above to keep its lookup in the tunnel",
            tunnelled_names.join(", "),
            matches[first_address_rule].values.join(", ")
        )
    })
}

fn is_udp_server(server: &DnsServer) -> bool {
    matches!(server, DnsServer::Udp { .. } | DnsServer::Quic { .. })
}

fn is_local_address(address: &str) -> bool {
    match address.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => {
            ip.is_loopback() || ip.is_private() || ip.is_link_local() || is_cgnat(ip)
        }
        Ok(IpAddr::V6(ip)) => {
            ip.is_loopback() || ip.is_unique_local() || ip.is_unicast_link_local()
        }
        Err(_) => false,
    }
}

fn is_cgnat(ip: Ipv4Addr) -> bool {
    let [first, second, ..] = ip.octets();
    first == 100 && (64..=127).contains(&second)
}

fn build_dns_server(server: &DnsServer, hostname_resolver: Option<&str>, tunnelled: bool) -> Value {
    let mut value = dns_server_value(server);
    if server.hostname().is_some()
        && let Some(resolver) = hostname_resolver
    {
        value["domain_resolver"] = json!(resolver);
    }
    if tunnelled {
        value["detour"] = json!("proxy");
    }
    value
}

fn fakeip_server_value(fakeip: &FakeIpServer) -> Value {
    json!({
        "tag": fakeip.tag,
        "type": "fakeip",
        "inet4_range": fakeip.ranges.inet4_range,
        "inet6_range": fakeip.ranges.inet6_range,
    })
}

fn dns_server_value(server: &DnsServer) -> Value {
    match server {
        DnsServer::Local { tag } => json!({ "tag": tag, "type": "local" }),
        DnsServer::Udp {
            tag,
            server,
            server_port,
            ..
        } => server_with_port("udp", tag, server, *server_port, None),
        DnsServer::Tcp {
            tag,
            server,
            server_port,
            ..
        } => server_with_port("tcp", tag, server, *server_port, None),
        DnsServer::Tls {
            tag,
            server,
            server_port,
            ..
        } => server_with_port("tls", tag, server, *server_port, None),
        DnsServer::Https {
            tag,
            server,
            server_port,
            path,
            ..
        } => server_with_port("https", tag, server, *server_port, Some(path.as_str())),
        DnsServer::Quic {
            tag,
            server,
            server_port,
            ..
        } => server_with_port("quic", tag, server, *server_port, None),
    }
}

fn server_with_port(
    ty: &str,
    tag: &str,
    server: &str,
    port: Option<u16>,
    doh_path: Option<&str>,
) -> Value {
    let mut obj = Map::new();
    obj.insert("tag".to_string(), json!(tag));
    obj.insert("type".to_string(), json!(ty));
    obj.insert("server".to_string(), json!(server));
    if let Some(p) = port {
        obj.insert("server_port".to_string(), json!(p));
    }
    if let Some(path) = doh_path {
        obj.insert("path".to_string(), json!(path));
    }
    Value::Object(obj)
}

fn dns_rule_values(
    rule: &DnsRule,
    pre_resolver: &str,
    routed_rule_sets: &RoutedRuleSets,
) -> Vec<Value> {
    let (ip_rule_sets, domain_rule_sets): (Vec<&String>, Vec<&String>) = rule
        .rule_set
        .iter()
        .partition(|tag| routed_rule_sets.get(tag.as_str()) == Some(&RuleSetKind::Geoip));
    if ip_rule_sets.is_empty() {
        let condition = any_domain_condition(rule, &domain_rule_sets, &[]);
        return vec![with_server(
            Value::Object(condition),
            &rule.server,
            rule.disable_cache,
        )];
    }
    let condition = any_domain_condition(rule, &domain_rule_sets, &ADDRESS_QUERY_TYPES);
    let mut evaluate = Value::Object(condition.clone());
    evaluate["action"] = json!("evaluate");
    let on_failure = json!({
        "type":"logical", "mode":"and", "action":"respond",
        "rules":[condition,{"match_response":true,"response_rcode":"NOERROR","invert":true}]
    });
    let route_on_match = json!({
        "type":"logical", "mode":"and", "action":"route",
        "rules":[condition,{"match_response":true,"rule_set":ip_rule_sets}]
    });
    vec![
        with_server(evaluate, pre_resolver, rule.disable_cache),
        on_failure,
        with_server(route_on_match, &rule.server, rule.disable_cache),
    ]
}

fn with_server(mut rule: Value, server: &str, disable_cache: bool) -> Value {
    rule["server"] = json!(server);
    if disable_cache {
        rule["disable_cache"] = json!(true);
    }
    rule
}

fn any_domain_condition(
    rule: &DnsRule,
    domain_rule_sets: &[&String],
    query_types: &[&str],
) -> Map<String, Value> {
    let rule_set_condition = (!domain_rule_sets.is_empty())
        .then(|| Map::from_iter([("rule_set".to_string(), json!(domain_rule_sets))]));
    let mut alternatives: Vec<Map<String, Value>> = Some(domain_name_condition(rule))
        .filter(|condition| !condition.is_empty())
        .into_iter()
        .chain(rule_set_condition)
        .map(|condition| with_query_types(condition, query_types))
        .collect();
    match alternatives.len() {
        0 => with_query_types(Map::new(), query_types),
        1 => alternatives.remove(0),
        _ => Map::from_iter([
            ("type".to_string(), json!("logical")),
            ("mode".to_string(), json!("or")),
            ("rules".to_string(), json!(alternatives)),
        ]),
    }
}

fn with_query_types(mut condition: Map<String, Value>, query_types: &[&str]) -> Map<String, Value> {
    if !query_types.is_empty() {
        condition.insert("query_type".to_string(), json!(query_types));
    }
    condition
}

fn domain_name_condition(rule: &DnsRule) -> Map<String, Value> {
    let mut obj = Map::new();
    if !rule.domain.is_empty() {
        obj.insert("domain".to_string(), json!(rule.domain));
    }
    if !rule.domain_suffix.is_empty() {
        obj.insert("domain_suffix".to_string(), json!(rule.domain_suffix));
    }
    if !rule.domain_keyword.is_empty() {
        obj.insert("domain_keyword".to_string(), json!(rule.domain_keyword));
    }
    if !rule.domain_regex.is_empty() {
        obj.insert("domain_regex".to_string(), json!(rule.domain_regex));
    }
    obj
}

struct RouteResolvers {
    default_domain: Value,
    destination: Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RouteField {
    RuleSet,
    DomainSuffix,
    IpCidr,
    PrivateNetworks,
}

impl RouteField {
    fn key(self) -> &'static str {
        match self {
            Self::RuleSet => "rule_set",
            Self::DomainSuffix => "domain_suffix",
            Self::IpCidr => "ip_cidr",
            Self::PrivateNetworks => "ip_is_private",
        }
    }

    fn mergeable(self) -> bool {
        !matches!(self, Self::RuleSet | Self::PrivateNetworks)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Destination {
    Any,
    Name,
    Address,
}

struct RouteMatch {
    field: RouteField,
    values: Vec<String>,
    needs: Destination,
    action: RouteAction,
}

impl RouteMatch {
    fn of(entry: &PlanEntry) -> Self {
        let (field, values, needs) = match &entry.matches {
            PlanMatch::RuleSet(rule_set) => (
                RouteField::RuleSet,
                vec![rule_set.tag.to_string()],
                match rule_set.kind {
                    RuleSetKind::Geosite => Destination::Name,
                    RuleSetKind::Geoip => Destination::Address,
                },
            ),
            PlanMatch::Domain(domain) => (
                RouteField::DomainSuffix,
                vec![domain.clone()],
                Destination::Name,
            ),
            PlanMatch::Ip(ip) => (
                RouteField::IpCidr,
                vec![ip_network(ip)],
                Destination::Address,
            ),
            PlanMatch::PrivateNetworks => {
                (RouteField::PrivateNetworks, Vec::new(), Destination::Any)
            }
        };
        Self {
            field,
            values,
            needs,
            action: entry.action,
        }
    }

    fn absorbs(&self, next: &Self) -> bool {
        self.field.mergeable() && self.field == next.field && self.action == next.action
    }

    fn condition(&self) -> Map<String, Value> {
        let value = match self.field {
            RouteField::PrivateNetworks => json!(true),
            _ => json!(self.values),
        };
        Map::from_iter([(self.field.key().to_string(), value)])
    }

    fn rule(&self) -> Value {
        let mut rule = self.condition();
        match self.action {
            RouteAction::Outbound(outbound) => {
                rule.insert("outbound".to_string(), json!(outbound.tag()))
            }
            RouteAction::Reject => rule.insert("action".to_string(), json!("reject")),
        };
        Value::Object(rule)
    }
}

fn ip_network(ip: &str) -> String {
    match ip.parse::<IpAddr>() {
        Ok(IpAddr::V4(_)) => format!("{ip}/32"),
        Ok(IpAddr::V6(_)) => format!("{ip}/128"),
        Err(_) => ip.to_string(),
    }
}

fn route_matches(plan: &RoutePlan, present: impl Fn(&RuleSet) -> bool) -> Vec<RouteMatch> {
    let mut matches: Vec<RouteMatch> = Vec::new();
    for entry in &plan.entries {
        if entry.rule_set().is_some_and(|rule_set| !present(rule_set)) {
            continue;
        }
        let next = RouteMatch::of(entry);
        match matches.last_mut() {
            Some(last) if last.absorbs(&next) => last.values.extend(next.values),
            _ => matches.push(next),
        }
    }
    matches
}

fn rule_set_definitions(plan: &RoutePlan, geo: &GeoAvailability) -> Vec<Value> {
    let mut definitions: Vec<Value> = Vec::new();
    for rule_set in plan.rule_sets() {
        let Some(path) = geo.path(rule_set) else {
            continue;
        };
        if definitions
            .iter()
            .any(|known| known["tag"] == *rule_set.tag)
        {
            continue;
        }
        definitions.push(json!({
            "tag": rule_set.tag,
            "type": "local",
            "format": "binary",
            "path": path,
        }));
    }
    definitions
}

fn build_route(
    plan: &RoutePlan,
    resolvers: RouteResolvers,
    geo: &GeoAvailability,
) -> (Value, Vec<Value>) {
    let mut rules = vec![
        json!({
            "ip_version": 6,
            "action": "reject"
        }),
        json!({
            "inbound": ["tun-in"],
            "port": 53,
            "action": "hijack-dns"
        }),
        json!({
            "ip_cidr": ["10.222.0.0/30"],
            "outbound": "direct"
        }),
    ];

    let mut sniffed = false;
    let mut resolved = false;
    for route_match in route_matches(plan, |rule_set| geo.path(rule_set).is_some()) {
        // NOTE: TUN connections carry only a destination IP, so name rules
        // match only after `sniff`; with fake-IP the destination is a name, so
        // address rules match only after `resolve`. A sniffed name takes
        // precedence over the fake-IP name in sing-box's domain matching, so
        // `sniff` runs only while the destination has no name; an SNI that
        // differs from the queried name (ECH, domain fronting) must not move a
        // connection to another rule. A later `resolve` replaces the addresses
        // an earlier one found (sing-box 1.14), so a name sent directly below
        // the tunnelled `resolve` is resolved again through the direct
        // resolver, or a content network would answer for the VPN's location.
        match route_match.needs {
            Destination::Name if !sniffed => {
                sniffed = true;
                rules.push(json!({
                    "domain_regex": ["."],
                    "invert": true,
                    "action": "sniff",
                }));
            }
            Destination::Address if !resolved => {
                resolved = true;
                rules.push(resolve_rule(Map::new(), &resolvers.destination));
            }
            _ => {}
        }
        if resolved
            && route_match.needs == Destination::Name
            && route_match.action == DIRECT
            && resolvers.default_domain != resolvers.destination
        {
            rules.push(resolve_rule(
                route_match.condition(),
                &resolvers.default_domain,
            ));
        }
        rules.push(route_match.rule());
    }

    let route = json!({
        "default_domain_resolver": resolvers.default_domain,
        "rules": rules,
        "auto_detect_interface": true,
        "default_mark": 666,
        "final": plan.final_outbound.tag()
    });

    (route, rule_set_definitions(plan, geo))
}

fn resolve_rule(mut condition: Map<String, Value>, resolver: &Value) -> Value {
    if let Value::Object(resolver) = resolver {
        condition.extend(resolver.clone());
    }
    condition.insert("action".to_string(), json!("resolve"));
    Value::Object(condition)
}

fn build_outbound(profile: &Profile) -> anyhow::Result<Vec<Value>> {
    let mut outbounds = match &profile.config {
        ProtocolConfig::Vless(cfg) => vec![build_vless_outbound(profile, cfg)?],
        ProtocolConfig::Vmess(cfg) => vec![build_vmess_outbound(profile, cfg)?],
        ProtocolConfig::Trojan(cfg) => vec![build_trojan_outbound(profile, cfg)?],
        ProtocolConfig::Shadowsocks(cfg) => vec![build_shadowsocks_outbound(profile, cfg)?],
        ProtocolConfig::Hysteria2(cfg) => vec![build_hysteria2_outbound(profile, cfg)?],
        ProtocolConfig::Tuic(cfg) => vec![build_tuic_outbound(profile, cfg)?],
        ProtocolConfig::Shadowtls(cfg) => build_shadowtls_outbounds(profile, cfg)?,
        ProtocolConfig::Anytls(cfg) => vec![build_anytls_outbound(profile, cfg)?],
        ProtocolConfig::Naive(cfg) => vec![build_naive_outbound(profile, cfg)?],
        ProtocolConfig::Socks(cfg) => vec![build_socks_outbound(profile, cfg)?],
        ProtocolConfig::Http(cfg) => vec![build_http_outbound(profile, cfg)?],
        ProtocolConfig::Ssh(cfg) => vec![build_ssh_outbound(profile, cfg)?],
    };
    apply_stream_finalmask(profile, &mut outbounds)?;
    refuse_unverifiable_certificate_name(profile, &outbounds)?;
    Ok(outbounds)
}

fn refuse_unverifiable_certificate_name(
    profile: &Profile,
    outbounds: &[Value],
) -> anyhow::Result<()> {
    let Some(vcn) = profile.share_link_params.get("vcn").and_then(Value::as_str) else {
        return Ok(());
    };
    let names: Vec<&str> = vcn
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .collect();
    for outbound in outbounds {
        let Some(tls) = outbound.get("tls") else {
            continue;
        };
        if tls.get("insecure") == Some(&Value::Bool(true)) || tls.get("reality").is_some() {
            continue;
        }
        let sni = tls
            .get("server_name")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
            .or_else(|| outbound.get("server").and_then(Value::as_str))
            .unwrap_or("");
        if let Some(name) = names
            .iter()
            .find(|name| certificate_name(name) != certificate_name(sni))
        {
            anyhow::bail!(
                "sing-box verifies the server certificate only against the SNI {sni:?}, but the link asks to verify it as {name:?} (vcn={vcn}), so the connection would fail certificate verification"
            );
        }
    }
    Ok(())
}

fn certificate_name(name: &str) -> String {
    name.strip_suffix('.').unwrap_or(name).to_ascii_lowercase()
}

fn apply_stream_finalmask(profile: &Profile, outbounds: &mut [Value]) -> anyhow::Result<()> {
    if matches!(profile.config, ProtocolConfig::Hysteria2(_)) {
        return Ok(());
    }
    let fm = match profile.share_link_params.get(FINALMASK_PARAM) {
        Some(Value::String(fm)) => fm.clone(),
        Some(fm @ Value::Object(_)) => fm.to_string(),
        _ => return Ok(()),
    };
    let protocol_over_quic = matches!(
        profile.config,
        ProtocolConfig::Tuic(_) | ProtocolConfig::Naive(NaiveConfig { quic: true, .. })
    );
    let relays_udp_natively = matches!(
        profile.config,
        ProtocolConfig::Shadowsocks(_)
            | ProtocolConfig::Socks(SocksConfig {
                version: SocksVersion::V5,
                ..
            })
    );
    let refuses_tls_fragment = matches!(profile.config, ProtocolConfig::Naive(_));
    for outbound in outbounds {
        let over_quic =
            protocol_over_quic || outbound.pointer("/transport/type") == Some(&json!("quic"));
        let mask = read_stream_finalmask(&fm, over_quic || relays_udp_natively)
            .map_err(|error| anyhow::anyhow!("{} link: {error:#}", profile.config.protocol()))?;
        if mask.fragments_tls_hello
            && !over_quic
            && !refuses_tls_fragment
            && let Some(tls) = outbound.get_mut("tls")
        {
            tls["fragment"] = json!(true);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::profile::{
        CustomDnsPreset, DnsConfig, DnsRule, Profile, ProtocolConfig, RealitySettings,
        ShadowtlsVersion, TransportConfig, TransportType, VlessConfig, VmessConfig,
    };
    use serde_json::json;

    const TEST_CLASH_PORT: u16 = 41390;

    fn test_profile() -> Profile {
        let mut p = Profile::new_vless(
            "Example".to_string(),
            "203.0.113.42".to_string(),
            59431,
            "671c62c7-6768-4b98-ac6b-572c9c707be0".to_string(),
        );
        if let ProtocolConfig::Vless(ref mut cfg) = p.config {
            cfg.security = Some(crate::config::profile::Security::Reality);
            cfg.tls.reality = Some(RealitySettings {
                public_key: "0IO3LodsrMnhOWh4ogwgdVqYg30CS5-snhFMwldOuAQ".to_string(),
                short_id: "f04debc34cbc48a4".to_string(),
                server_name: "google.com".to_string(),
                spider_x: "/".to_string(),
            });
            cfg.transport = Some(TransportConfig {
                kind: TransportType::Grpc,
                path: None,
                host: None,
                service_name: None,
                headers: Default::default(),
                early_data: None,
            });
            cfg.tls.utls_fingerprint = Some("chrome".to_string());
        }
        p
    }

    fn vless_cfg_mut(profile: &mut Profile) -> &mut VlessConfig {
        match &mut profile.config {
            ProtocolConfig::Vless(c) => c,
            _ => panic!("expected VLESS"),
        }
    }

    fn vless_cfg(profile: &Profile) -> &VlessConfig {
        match &profile.config {
            ProtocolConfig::Vless(c) => c,
            _ => panic!("expected VLESS"),
        }
    }

    #[test]
    fn generated_config_has_required_keys() {
        let profile = test_profile();
        let settings = Settings::default();
        let config = generate_config(
            &profile,
            RoutingInput {
                settings: &settings,
                routing: &RoutingConfig::default(),
            },
            &GeoAvailability::all(),
            TEST_CLASH_PORT,
            false,
        )
        .unwrap();

        assert!(config.get("log").is_some());
        assert!(config.get("dns").is_some());
        assert!(config.get("inbounds").is_some());
        assert!(config.get("outbounds").is_some());
        assert!(config.get("route").is_some());
        assert!(config.get("experimental").is_some());
    }

    #[test]
    fn generated_config_log_level_defaults_to_info() {
        let profile = test_profile();
        let settings = Settings::default();
        let config = generate_config(
            &profile,
            RoutingInput {
                settings: &settings,
                routing: &RoutingConfig::default(),
            },
            &GeoAvailability::all(),
            TEST_CLASH_PORT,
            false,
        )
        .unwrap();
        assert_eq!(config["log"]["level"].as_str(), Some("info"));
    }

    #[test]
    fn generated_config_log_level_follows_settings() {
        let profile = test_profile();
        let mut settings = Settings::default();
        settings.logs.level = "debug".to_string();
        let config = generate_config(
            &profile,
            RoutingInput {
                settings: &settings,
                routing: &RoutingConfig::default(),
            },
            &GeoAvailability::all(),
            TEST_CLASH_PORT,
            false,
        )
        .unwrap();
        assert_eq!(config["log"]["level"].as_str(), Some("debug"));
    }

    #[test]
    fn generated_config_log_level_falls_back_on_garbage() {
        let profile = test_profile();
        let mut settings = Settings::default();
        settings.logs.level = "verbose".to_string();
        let config = generate_config(
            &profile,
            RoutingInput {
                settings: &settings,
                routing: &RoutingConfig::default(),
            },
            &GeoAvailability::all(),
            TEST_CLASH_PORT,
            false,
        )
        .unwrap();
        assert_eq!(config["log"]["level"].as_str(), Some("info"));
    }

    #[test]
    fn generated_config_enables_clash_api() {
        let profile = test_profile();
        let settings = Settings::default();
        let config = generate_config(
            &profile,
            RoutingInput {
                settings: &settings,
                routing: &RoutingConfig::default(),
            },
            &GeoAvailability::all(),
            TEST_CLASH_PORT,
            false,
        )
        .unwrap();
        assert_eq!(
            config["experimental"]["clash_api"]["external_controller"],
            format!("127.0.0.1:{TEST_CLASH_PORT}"),
            "clash_api must be enabled so the TUI can poll traffic stats"
        );
    }

    #[test]
    fn generated_config_clash_api_port_follows_argument() {
        let profile = test_profile();
        let settings = Settings::default();
        for port in [31234u16, 45678u16] {
            let config = generate_config(
                &profile,
                RoutingInput {
                    settings: &settings,
                    routing: &RoutingConfig::default(),
                },
                &GeoAvailability::all(),
                port,
                false,
            )
            .unwrap();
            assert_eq!(
                config["experimental"]["clash_api"]["external_controller"],
                format!("127.0.0.1:{port}")
            );
        }
    }

    #[test]
    fn clash_api_client_targets_the_generated_external_controller() {
        let profile = test_profile();
        let settings = Settings::default();
        let config = generate_config(
            &profile,
            RoutingInput {
                settings: &settings,
                routing: &RoutingConfig::default(),
            },
            &GeoAvailability::all(),
            TEST_CLASH_PORT,
            false,
        )
        .unwrap();
        let controller = config["experimental"]["clash_api"]["external_controller"]
            .as_str()
            .unwrap();
        assert_eq!(
            crate::singbox::clash_api::connections_url(TEST_CLASH_PORT),
            format!("http://{controller}/connections")
        );
    }

    #[test]
    fn vless_outbound_with_reality() {
        let profile = test_profile();
        let outbound = build_vless_outbound(&profile, vless_cfg(&profile)).unwrap();

        assert_eq!(outbound["type"], "vless");
        assert_eq!(outbound["tag"], "proxy");
        assert_eq!(outbound["server"], "203.0.113.42");
        assert_eq!(outbound["server_port"], 59431);
        assert_eq!(outbound["uuid"], "671c62c7-6768-4b98-ac6b-572c9c707be0");

        let tls = &outbound["tls"];
        assert_eq!(tls["enabled"], true);
        assert_eq!(tls["server_name"], "google.com");
        assert!(tls.get("reality").is_some());
        assert_eq!(
            tls["reality"]["public_key"],
            "0IO3LodsrMnhOWh4ogwgdVqYg30CS5-snhFMwldOuAQ"
        );
        assert_eq!(tls["reality"]["short_id"], "f04debc34cbc48a4");
        assert_eq!(tls["utls"]["enabled"], true);
        assert_eq!(tls["utls"]["fingerprint"], "chrome");
    }

    #[test]
    fn vless_outbound_without_reality() {
        let profile = Profile::new_vless(
            "Simple".to_string(),
            "1.2.3.4".to_string(),
            443,
            "uuid".to_string(),
        );
        let outbound = build_vless_outbound(&profile, vless_cfg(&profile)).unwrap();

        let tls = &outbound["tls"];
        assert_eq!(tls["enabled"], true);
        assert_eq!(tls["server_name"], "1.2.3.4");
        assert!(
            tls.get("insecure")
                .is_none_or(|v| v.as_bool() == Some(false))
        );
        assert!(tls.get("reality").is_none());
    }

    #[test]
    fn vless_outbound_plain_tls_uses_custom_sni() {
        let mut profile = Profile::new_vless(
            "CDN".to_string(),
            "1.2.3.4".to_string(),
            443,
            "uuid".to_string(),
        );
        vless_cfg_mut(&mut profile).tls.server_name = Some("cdn.example.com".to_string());
        vless_cfg_mut(&mut profile).tls.alpn = vec!["h2".to_string()];
        vless_cfg_mut(&mut profile).tls.insecure = true;
        let outbound = build_vless_outbound(&profile, vless_cfg(&profile)).unwrap();
        let tls = &outbound["tls"];
        assert_eq!(tls["server_name"], "cdn.example.com");
        assert_eq!(tls["alpn"], serde_json::json!(["h2"]));
        assert_eq!(tls["insecure"], true);
    }

    #[test]
    fn vless_outbound_with_flow() {
        let mut profile = test_profile();
        vless_cfg_mut(&mut profile).flow = Some(crate::config::profile::Flow::XtlsRprxVision);
        let outbound = build_vless_outbound(&profile, vless_cfg(&profile)).unwrap();
        assert_eq!(outbound["flow"], "xtls-rprx-vision");
    }

    #[test]
    fn vless_outbound_with_grpc_transport() {
        let profile = test_profile();
        let outbound = build_vless_outbound(&profile, vless_cfg(&profile)).unwrap();

        assert!(outbound.get("transport").is_some());
        let transport = &outbound["transport"];
        assert_eq!(transport["type"], "grpc");
        assert_eq!(transport["idle_timeout"], "15s");
        assert_eq!(transport["ping_timeout"], "15s");
    }

    #[test]
    fn vless_outbound_with_grpc_service_name() {
        let mut profile = test_profile();
        vless_cfg_mut(&mut profile)
            .transport
            .as_mut()
            .unwrap()
            .service_name = Some("my-service".to_string());
        let outbound = build_vless_outbound(&profile, vless_cfg(&profile)).unwrap();
        assert_eq!(outbound["transport"]["service_name"], "my-service");
    }

    #[test]
    fn vless_outbound_without_transport() {
        let mut profile = test_profile();
        vless_cfg_mut(&mut profile).transport = None;
        let outbound = build_vless_outbound(&profile, vless_cfg(&profile)).unwrap();
        assert!(outbound.get("transport").is_none());
    }

    fn profile_with(config: ProtocolConfig, address: &str, port: u16) -> Profile {
        Profile {
            id: uuid::Uuid::nil(),
            name: "T".into(),
            address: address.into(),
            port,
            config,
            tags: Vec::new(),
            subscription_id: None,
            share_link_params: Default::default(),
        }
    }

    fn build_one(profile: &Profile) -> Value {
        let mut outs = build_outbound(profile).unwrap();
        assert_eq!(outs.len(), 1, "expected a single outbound");
        outs.remove(0)
    }

    #[test]
    fn vmess_outbound_basic_shape() {
        use crate::config::profile::{VmessConfig, VmessSecurity};
        let profile = profile_with(
            ProtocolConfig::Vmess(VmessConfig {
                uuid: "vm-uuid".into(),
                alter_id: 0,
                security: VmessSecurity::Aes128Gcm,
                ..Default::default()
            }),
            "1.1.1.1",
            443,
        );
        let outbound = build_one(&profile);
        assert_eq!(outbound["type"], "vmess");
        assert_eq!(outbound["uuid"], "vm-uuid");
        assert_eq!(outbound["security"], "aes-128-gcm");
        assert_eq!(outbound["alter_id"], 0);
        assert_eq!(outbound["packet_encoding"], "xudp");
        assert!(outbound.get("tls").is_some());
        assert_ne!(outbound["security"], "aes-128-cfb");
    }

    #[test]
    fn vmess_outbound_with_ws_transport() {
        use crate::config::profile::{TransportConfig, TransportType, VmessConfig};
        let profile = profile_with(
            ProtocolConfig::Vmess(VmessConfig {
                uuid: "u".into(),
                transport: Some(TransportConfig {
                    kind: TransportType::Ws,
                    path: Some("/ws".into()),
                    host: Some("example.com".into()),
                    service_name: None,
                    headers: Default::default(),
                    early_data: None,
                }),
                ..Default::default()
            }),
            "1.1.1.1",
            443,
        );
        let outbound = build_one(&profile);
        assert_eq!(
            outbound["transport"],
            json!({"type": "ws", "path": "/ws", "headers": {"Host": "example.com"}})
        );
    }

    fn vmess_with_transport(transport: TransportConfig) -> Profile {
        profile_with(
            ProtocolConfig::Vmess(VmessConfig {
                uuid: "u".into(),
                transport: Some(transport),
                ..Default::default()
            }),
            "1.1.1.1",
            443,
        )
    }

    #[test]
    fn ws_transport_keeps_an_explicit_host_header() {
        let profile = vmess_with_transport(TransportConfig {
            kind: TransportType::Ws,
            path: None,
            host: Some("link.example.com".into()),
            service_name: None,
            headers: [("host".to_string(), "edited.example.com".to_string())].into(),
            early_data: None,
        });
        let outbound = build_one(&profile);
        assert_eq!(
            outbound["transport"]["headers"],
            json!({"host": "edited.example.com"})
        );
    }

    #[test]
    fn httpupgrade_transport_emits_host_and_path_and_quic_emits_only_its_type() {
        let httpupgrade = vmess_with_transport(TransportConfig {
            kind: TransportType::HttpUpgrade,
            path: Some("/up".into()),
            host: Some("cdn.example.com".into()),
            service_name: None,
            headers: Default::default(),
            early_data: None,
        });
        let quic = vmess_with_transport(TransportConfig {
            kind: TransportType::Quic,
            path: Some("/ignored".into()),
            host: Some("ignored.example.com".into()),
            service_name: None,
            headers: Default::default(),
            early_data: None,
        });
        assert_eq!(
            build_one(&httpupgrade)["transport"],
            json!({"type": "httpupgrade", "host": "cdn.example.com", "path": "/up"})
        );
        assert_eq!(build_one(&quic)["transport"], json!({"type": "quic"}));
    }

    fn with_params(mut profile: Profile, pairs: &[(&str, &str)]) -> Profile {
        profile.share_link_params = pairs
            .iter()
            .map(|(key, value)| (key.to_string(), json!(value)))
            .collect();
        profile
    }

    fn transport(kind: TransportType, path: Option<&str>, host: Option<&str>) -> TransportConfig {
        TransportConfig {
            kind,
            path: path.map(Into::into),
            host: host.map(Into::into),
            service_name: None,
            headers: Default::default(),
            early_data: None,
        }
    }

    #[test]
    fn unknown_transport_emits_only_its_type_and_link_params_never_reach_sing_box() {
        let xhttp = with_params(
            vmess_with_transport(transport(
                TransportType::Other("xhttp".into()),
                Some("/x"),
                None,
            )),
            &[("mode", "auto")],
        );
        let ws = with_params(
            vmess_with_transport(transport(TransportType::Ws, Some("/ws"), None)),
            &[("mode", "auto")],
        );
        assert_eq!(build_one(&xhttp)["transport"], json!({"type": "xhttp"}));
        assert_eq!(
            build_one(&ws)["transport"],
            json!({"type": "ws", "path": "/ws"})
        );
    }

    #[test]
    fn tcp_http_header_is_refused_over_tls_and_sent_as_http_without_it() {
        let http = transport(TransportType::Http, Some("/"), Some("a.example.com"));
        let profile = with_params(
            vmess_with_transport(http.clone()),
            &[("headerType", "http")],
        );
        let error = build_outbound(&profile).unwrap_err().to_string();
        assert!(error.contains("HTTP/2"), "{error}");
        let mut plain = profile;
        if let ProtocolConfig::Vmess(cfg) = &mut plain.config {
            cfg.stream_security = Some(crate::config::profile::Security::None);
        }
        assert_eq!(
            build_one(&plain)["transport"],
            json!({"type": "http", "host": ["a.example.com"], "path": "/"})
        );
    }

    #[test]
    fn explicit_no_tls_drops_the_tls_block_and_unset_keeps_it() {
        use crate::config::profile::Security;
        let mut vless = test_profile();
        vless_cfg_mut(&mut vless).security = Some(Security::None);
        let mut vmess = vmess_with_transport(transport(TransportType::Ws, Some("/ws"), None));
        let legacy_vmess = vmess.clone();
        if let ProtocolConfig::Vmess(cfg) = &mut vmess.config {
            cfg.stream_security = Some(Security::None);
        }

        assert!(build_one(&vless).get("tls").is_none());
        assert!(build_one(&vmess).get("tls").is_none());
        assert_eq!(build_one(&legacy_vmess)["tls"]["enabled"], true);
    }

    #[test]
    fn quic_transport_refuses_options_sing_box_lacks() {
        let profile = with_params(
            vmess_with_transport(transport(TransportType::Quic, None, None)),
            &[("quicSecurity", "aes-128-gcm")],
        );
        let error = build_outbound(&profile).unwrap_err().to_string();
        assert!(error.contains("quicSecurity=aes-128-gcm"), "{error}");
    }

    #[test]
    fn vless_encryption_is_refused_and_none_is_accepted() {
        let encrypted = with_params(test_profile(), &[("encryption", "mlkem768x25519plus")]);
        let plain = with_params(test_profile(), &[("encryption", "none")]);
        let error = build_outbound(&encrypted).unwrap_err().to_string();
        assert!(error.contains("VLESS Encryption"), "{error}");
        assert!(build_outbound(&plain).is_ok());
    }

    #[test]
    fn http_transport_emits_hosts_as_a_list() {
        let profile = vmess_with_transport(TransportConfig {
            kind: TransportType::Http,
            path: Some("/h2".into()),
            host: Some("a.example.com, b.example.com".into()),
            service_name: Some("ignored".into()),
            headers: Default::default(),
            early_data: None,
        });
        let outbound = build_one(&profile);
        assert_eq!(
            outbound["transport"],
            json!({"type": "http", "host": ["a.example.com", "b.example.com"], "path": "/h2"})
        );
    }

    #[test]
    fn vmess_tls_emits_ech_when_enabled() {
        use crate::config::profile::{EchSettings, TlsCommon, VmessConfig};
        let profile = profile_with(
            ProtocolConfig::Vmess(VmessConfig {
                uuid: "u".into(),
                tls: TlsCommon {
                    ech: Some(EchSettings {
                        enabled: true,
                        config: vec!["base64-blob".into()],
                    }),
                    ..Default::default()
                },
                ..Default::default()
            }),
            "ech.example.com",
            443,
        );
        let outbound = build_one(&profile);
        let ech = &outbound["tls"]["ech"];
        assert_eq!(ech["enabled"], true);
        assert_eq!(ech["config"][0], "base64-blob");
    }

    #[test]
    fn trojan_outbound_shape() {
        use crate::config::profile::TrojanConfig;
        let profile = profile_with(
            ProtocolConfig::Trojan(TrojanConfig {
                password: "secret".into(),
                ..Default::default()
            }),
            "trojan.example",
            443,
        );
        let outbound = build_one(&profile);
        assert_eq!(outbound["type"], "trojan");
        assert_eq!(outbound["password"], "secret");
        assert_eq!(outbound["tls"]["enabled"], true);
        assert_eq!(outbound["tls"]["server_name"], "trojan.example");
    }

    #[test]
    fn shadowsocks_outbound_passes_the_link_plugin_to_sing_box() {
        use crate::config::profile::{ShadowsocksCipher, ShadowsocksConfig};
        let shadowsocks = || {
            profile_with(
                ProtocolConfig::Shadowsocks(ShadowsocksConfig {
                    method: ShadowsocksCipher::Aes128Gcm,
                    password: "p".into(),
                }),
                "ss.example",
                8388,
            )
        };
        let obfs = with_params(
            shadowsocks(),
            &[("plugin", "obfs-local;obfs=http;obfs-host=a.example")],
        );
        let v2ray = with_params(shadowsocks(), &[("plugin", "v2ray-plugin")]);

        let obfs = build_one(&obfs);
        let v2ray = build_one(&v2ray);

        assert_eq!(obfs["plugin"], "obfs-local");
        assert_eq!(obfs["plugin_opts"], "obfs=http;obfs-host=a.example");
        assert_eq!(v2ray["plugin"], "v2ray-plugin");
        assert!(v2ray.get("plugin_opts").is_none());
    }

    #[test]
    fn shadowsocks_outbound_uses_aead_cipher() {
        use crate::config::profile::{ShadowsocksCipher, ShadowsocksConfig};
        let profile = profile_with(
            ProtocolConfig::Shadowsocks(ShadowsocksConfig {
                method: ShadowsocksCipher::Blake3Aes256Gcm,
                password: "ss-pass".into(),
            }),
            "ss.example",
            8388,
        );
        let outbound = build_one(&profile);
        assert_eq!(outbound["type"], "shadowsocks");
        assert_eq!(outbound["method"], "2022-blake3-aes-256-gcm");
        assert_eq!(outbound["password"], "ss-pass");
        assert!(
            outbound.get("tls").is_none(),
            "Shadowsocks must not carry a tls block"
        );
    }

    fn hysteria2(params: &[(&str, &str)]) -> Profile {
        with_params(
            profile_with(
                ProtocolConfig::Hysteria2(crate::config::profile::Hysteria2Config {
                    password: "p".into(),
                    ..Default::default()
                }),
                "hy2.example",
                443,
            ),
            params,
        )
    }

    #[test]
    fn hysteria2_mport_becomes_server_port_ranges() {
        let outbound = build_one(&hysteria2(&[("mport", "1000-2000, 3000")]));
        assert!(outbound.get("server_port").is_none());
        assert_eq!(outbound["server_ports"], json!(["1000:2000", "3000:3000"]));
    }

    #[test]
    fn certificate_pin_warning_names_an_unchecked_pin_sha256() {
        assert!(
            certificate_pin_warning(&hysteria2(&[("pinSHA256", "AB:CD")]))
                .unwrap()
                .contains("pinSHA256 is not checked")
        );
        assert_eq!(certificate_pin_warning(&hysteria2(&[])), None);
    }

    #[test]
    fn certificate_pin_warning_names_an_unchecked_pcs() {
        assert!(
            certificate_pin_warning(&hysteria2(&[("pcs", "ab01")]))
                .unwrap()
                .starts_with("pcs is not checked")
        );
    }

    #[test]
    fn hysteria2_outbound_shape() {
        use crate::config::profile::{Hysteria2Config, Hysteria2Obfs, Hysteria2ObfsType};
        let profile = profile_with(
            ProtocolConfig::Hysteria2(Hysteria2Config {
                password: "hy2-pass".into(),
                up_mbps: Some(100),
                down_mbps: Some(200),
                obfs: Some(Hysteria2Obfs {
                    kind: Hysteria2ObfsType::Salamander,
                    password: "obfs-pass".into(),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            "hy2.example",
            443,
        );
        let outbound = build_one(&profile);
        assert_eq!(outbound["type"], "hysteria2");
        assert_eq!(outbound["password"], "hy2-pass");
        assert_eq!(outbound["up_mbps"], 100);
        assert_eq!(outbound["down_mbps"], 200);
        assert_eq!(outbound["obfs"]["type"], "salamander");
        assert_eq!(outbound["obfs"]["password"], "obfs-pass");
        assert!(outbound.get("obfs_password").is_none());
        assert_eq!(outbound["tls"]["alpn"][0], "h3");
    }

    #[test]
    fn hysteria2_outbound_emits_gecko_packet_sizes() {
        use crate::config::profile::{Hysteria2Config, Hysteria2Obfs, Hysteria2ObfsType};
        let profile = profile_with(
            ProtocolConfig::Hysteria2(Hysteria2Config {
                password: "hy2-pass".into(),
                obfs: Some(Hysteria2Obfs {
                    kind: Hysteria2ObfsType::Gecko,
                    password: "obfs-pass".into(),
                    min_packet_size: Some(512),
                    max_packet_size: Some(1200),
                }),
                ..Default::default()
            }),
            "hy2.example",
            443,
        );
        assert_eq!(
            build_one(&profile)["obfs"],
            json!({
                "type": "gecko",
                "password": "obfs-pass",
                "min_packet_size": 512,
                "max_packet_size": 1200,
            })
        );
    }

    #[test]
    fn hysteria2_outbound_refuses_obfuscation_the_link_could_not_model() {
        let error = build_outbound(&hysteria2(&[("obfs", "other"), ("obfs-password", "ob")]))
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("Hysteria 2 obfuscation (obfs=other)"),
            "{error}"
        );
    }

    #[test]
    fn hysteria2_outbound_emits_the_hop_interval_with_server_ports() {
        let mut profile = hysteria2(&[("mport", "20000-30000")]);
        if let ProtocolConfig::Hysteria2(cfg) = &mut profile.config {
            cfg.hop_interval_secs = Some(10);
            cfg.hop_interval_max_secs = Some(20);
        }
        let outbound = build_one(&profile);
        assert_eq!(outbound["hop_interval"], "10s");
        assert_eq!(outbound["hop_interval_max"], "20s");
    }

    #[test]
    fn hysteria2_outbound_checks_the_stored_fm() {
        let tuning = r#"{"quicParams":{"congestion":"bbr"}}"#;
        assert!(build_outbound(&hysteria2(&[("fm", tuning)])).is_ok());

        let noise = r#"{"udp":[{"type":"noise","settings":{}}]}"#;
        let error = build_outbound(&hysteria2(&[("fm", noise)]))
            .unwrap_err()
            .to_string();
        assert!(error.contains("UDP mask \"noise\""), "{error}");

        let salamander = r#"{"udp":[{"type":"salamander","settings":{"password":"pw"}}]}"#;
        let error = build_outbound(&hysteria2(&[("fm", salamander)]))
            .unwrap_err()
            .to_string();
        assert!(error.contains("re-import"), "{error}");
    }

    fn vcn_profile(query: &str) -> Profile {
        crate::config::profile::parse_share_link(&format!(
            "vless://00000000-0000-4000-8000-000000000001@a.example:443?type=tcp&{query}#V"
        ))
        .unwrap()
    }

    #[test]
    fn certificate_name_the_sni_covers_is_accepted() {
        for query in [
            "security=tls&sni=a.example&vcn=a.example",
            "security=tls&sni=a.example&vcn=A.Example,a.example",
            "security=tls&vcn=a.example",
            "security=tls&sni=&vcn=a.example",
            "security=tls&sni=a.example.&vcn=a.example",
            "security=tls&sni=a.example&vcn=a.example.",
            "security=tls&sni=a.example&vcn=",
            "security=tls&sni=a.example&allowInsecure=1&vcn=b.example",
            "security=reality&pbk=key&sni=a.example&vcn=b.example",
            "security=none&vcn=b.example",
        ] {
            assert!(build_outbound(&vcn_profile(query)).is_ok(), "{query}");
        }
    }

    #[test]
    fn certificate_name_the_sni_does_not_cover_is_refused() {
        for (query, name) in [
            ("security=tls&sni=a.example&vcn=b.example", "b.example"),
            (
                "security=tls&sni=a.example&vcn=a.example,b.example",
                "b.example",
            ),
            ("security=tls&sni=a.example&vcn=a.example..", "a.example.."),
        ] {
            let error = build_outbound(&vcn_profile(query)).unwrap_err().to_string();
            assert!(
                error.contains(&format!("verify it as \"{name}\"")),
                "{query}: {error}"
            );
        }
    }

    #[test]
    fn tls_block_disables_sni_and_keeps_the_name_for_verification() {
        let profile = crate::config::profile::parse_share_link(
            "trojan://pw@t.example:443?security=tls&sni=cover.example&disable_sni=1#T",
        )
        .unwrap();
        let tls = &build_one(&profile)["tls"];
        assert_eq!(tls["disable_sni"], true);
        assert_eq!(tls["server_name"], "cover.example");
    }

    #[test]
    fn websocket_transport_emits_early_data() {
        let profile = crate::config::profile::parse_share_link(
            "vless://00000000-0000-4000-8000-000000000001@v.example:443?type=ws&security=tls&path=%2Fws%3Fed%3D2048#S",
        )
        .unwrap();
        let transport = &build_one(&profile)["transport"];
        assert_eq!(transport["path"], "/ws");
        assert_eq!(transport["max_early_data"], 2048);
        assert_eq!(
            transport["early_data_header_name"],
            "Sec-WebSocket-Protocol"
        );
    }

    fn with_fm(link: &str, fm: serde_json::Value) -> Profile {
        let fm = urlencoding::encode(&fm.to_string()).into_owned();
        let separator = if link.contains('?') { '&' } else { '?' };
        crate::config::profile::parse_share_link(
            &link.replace("#", &format!("{separator}fm={fm}#")),
        )
        .unwrap()
    }

    fn tls_hello_fragment() -> serde_json::Value {
        json!({ "tcp": [{ "type": "fragment", "settings": { "packets": "tlshello", "length": "100-200" } }] })
    }

    #[test]
    fn stream_fm_fragments_the_tls_hello_when_the_outbound_has_tls() {
        let vless = "vless://00000000-0000-4000-8000-000000000001@v.example:443?type=tcp&security=tls&sni=v.example#V";
        let outbound = build_one(&with_fm(vless, tls_hello_fragment()));
        assert_eq!(outbound["tls"]["fragment"], true);

        let plain = vless.replace("security=tls", "security=none");
        assert!(
            build_one(&with_fm(&plain, tls_hello_fragment()))
                .get("tls")
                .is_none()
        );

        let vmess = base64::Engine::encode(
            &base64::engine::general_purpose::STANDARD,
            json!({
                "v": "2", "add": "m.example", "port": "443", "id": "00000000-0000-4000-8000-000000000001",
                "net": "tcp", "tls": "tls", "fm": tls_hello_fragment(),
            })
            .to_string(),
        );
        let profile =
            crate::config::profile::parse_share_link(&format!("vmess://{vmess}")).unwrap();
        assert_eq!(build_one(&profile)["tls"]["fragment"], true);
    }

    #[test]
    fn stream_fm_fragments_only_tcp_tls_that_sing_box_can_split() {
        let naive = with_fm(
            "naive+https://u:p@n.example:443?peer=n.example#N",
            tls_hello_fragment(),
        );
        let tuic = with_fm(
            "tuic://00000000-0000-4000-8000-000000000001:p@t.example:443?sni=t.example#T",
            tls_hello_fragment(),
        );
        for profile in [naive, tuic] {
            let outbound = build_one(&profile);
            assert!(outbound["tls"].get("fragment").is_none(), "{outbound}");
        }
    }

    #[test]
    fn stream_fm_refuses_udp_masks_where_udp_goes_straight_to_the_server() {
        let salamander =
            json!({ "udp": [{ "type": "salamander", "settings": { "password": "pw" } }] });
        for link in [
            "ss://YWVzLTI1Ni1nY206cHc@s.example:8388#S",
            "socks5://u:p@s.example:1080#K",
        ] {
            let error = build_outbound(&with_fm(link, salamander.clone()))
                .unwrap_err()
                .to_string();
            assert!(error.contains("UDP mask \"salamander\""), "{link}: {error}");
        }
        let fragment = with_fm(
            "ss://YWVzLTI1Ni1nY206cHc@s.example:8388#S",
            tls_hello_fragment(),
        );
        assert!(build_outbound(&fragment).is_ok());
        for link in [
            "socks4://u@s.example:1080#K",
            "socks4a://u@s.example:1080#K",
        ] {
            assert!(
                build_outbound(&with_fm(link, salamander.clone())).is_ok(),
                "{link}"
            );
        }
    }

    #[test]
    fn stream_fm_refuses_masks_sing_box_cannot_reproduce() {
        let vless =
            "vless://00000000-0000-4000-8000-000000000001@v.example:443?type=tcp&security=tls#V";
        let error = build_outbound(&with_fm(
            vless,
            json!({ "tcp": [{ "type": "header-custom" }] }),
        ))
        .unwrap_err()
        .to_string();
        assert!(error.contains("TCP mask \"header-custom\""), "{error}");

        let noise = json!({ "udp": [{ "type": "noise", "settings": {} }] });
        assert!(build_outbound(&with_fm(vless, noise.clone())).is_ok());
        let tuic = "tuic://00000000-0000-4000-8000-000000000001:p@t.example:443?sni=t.example#T";
        let error = build_outbound(&with_fm(tuic, noise))
            .unwrap_err()
            .to_string();
        assert!(error.contains("UDP mask \"noise\""), "{error}");
    }

    #[test]
    fn tuic_outbound_shape() {
        use crate::config::profile::{TuicConfig, TuicCongestion, TuicUdpRelayMode};
        let profile = profile_with(
            ProtocolConfig::Tuic(TuicConfig {
                uuid: "tuic-uuid".into(),
                password: "tuic-pass".into(),
                congestion_control: TuicCongestion::Bbr,
                udp_relay_mode: TuicUdpRelayMode::Native,
                zero_rtt_handshake: true,
                ..Default::default()
            }),
            "tuic.example",
            443,
        );
        let outbound = build_one(&profile);
        assert_eq!(outbound["type"], "tuic");
        assert_eq!(outbound["uuid"], "tuic-uuid");
        assert_eq!(outbound["password"], "tuic-pass");
        assert_eq!(outbound["congestion_control"], "bbr");
        assert_eq!(outbound["udp_relay_mode"], "native");
        assert_eq!(outbound["zero_rtt_handshake"], true);
        assert_eq!(outbound["tls"]["alpn"][0], "h3");
    }

    #[test]
    fn shadowtls_emits_wrapper_and_detour_pair() {
        use crate::config::profile::{ShadowsocksCipher, ShadowtlsConfig};
        let profile = profile_with(
            ProtocolConfig::Shadowtls(ShadowtlsConfig {
                version: ShadowtlsVersion::V3,
                password: "st-pass".into(),
                method: ShadowsocksCipher::Chacha20IetfPoly1305,
                ss_password: "inner-ss".into(),
                ..Default::default()
            }),
            "st.example",
            443,
        );
        let outs = build_outbound(&profile).unwrap();
        assert_eq!(outs.len(), 2, "ShadowTLS emits wrapper + detour");
        let wrap = outs.iter().find(|o| o["type"] == "shadowtls").unwrap();
        let inner = outs.iter().find(|o| o["type"] == "shadowsocks").unwrap();
        assert_eq!(wrap["version"], 3);
        assert_eq!(wrap["password"], "st-pass");
        assert_eq!(inner["tag"], "proxy");
        assert_eq!(inner["server"], "st.example");
        assert_eq!(inner["server_port"], 443);
        assert_eq!(inner["password"], "inner-ss");
        assert_eq!(inner["detour"], wrap["tag"]);
    }

    #[test]
    fn shadowtls_v1_omits_password() {
        use crate::config::profile::{ShadowsocksCipher, ShadowtlsConfig};
        let profile = profile_with(
            ProtocolConfig::Shadowtls(ShadowtlsConfig {
                version: ShadowtlsVersion::V1,
                password: "ignored".into(),
                method: ShadowsocksCipher::Chacha20IetfPoly1305,
                ss_password: "inner-ss".into(),
                ..Default::default()
            }),
            "st.example",
            443,
        );
        let outs = build_outbound(&profile).unwrap();
        let wrap = outs.iter().find(|o| o["type"] == "shadowtls").unwrap();
        assert_eq!(wrap["version"], 1);
        assert!(wrap.get("password").is_none(), "v1 must not emit password");
    }

    #[test]
    fn anytls_outbound_shape() {
        use crate::config::profile::AnytlsConfig;
        let profile = profile_with(
            ProtocolConfig::Anytls(AnytlsConfig {
                password: "anytls-pass".into(),
                idle_session_timeout: Some("30s".into()),
                ..Default::default()
            }),
            "anytls.example",
            443,
        );
        let outbound = build_one(&profile);
        assert_eq!(outbound["type"], "anytls");
        assert_eq!(outbound["password"], "anytls-pass");
        assert_eq!(outbound["idle_session_timeout"], "30s");
        assert_eq!(outbound["tls"]["enabled"], true);
    }

    #[test]
    fn naive_outbound_shape() {
        use crate::config::profile::NaiveConfig;
        let outbound = build_one(&profile_with(
            ProtocolConfig::Naive(NaiveConfig {
                username: Some("alice".into()),
                password: Some("pw".into()),
                quic: true,
                ..Default::default()
            }),
            "n.example",
            443,
        ));
        assert_eq!(
            outbound,
            json!({
                "type": "naive",
                "tag": "proxy",
                "server": "n.example",
                "server_port": 443,
                "username": "alice",
                "password": "pw",
                "quic": true,
                "tls": { "enabled": true, "server_name": "n.example" }
            })
        );
    }

    #[test]
    fn socks_outbound_with_auth() {
        use crate::config::profile::{SocksConfig, SocksVersion};
        let profile = profile_with(
            ProtocolConfig::Socks(SocksConfig {
                version: SocksVersion::V5,
                username: Some("u".into()),
                password: Some("p".into()),
            }),
            "socks.example",
            1080,
        );
        let outbound = build_one(&profile);
        assert_eq!(outbound["type"], "socks");
        assert_eq!(outbound["version"], "5");
        assert_eq!(outbound["username"], "u");
        assert_eq!(outbound["password"], "p");
        assert!(outbound.get("tls").is_none());
    }

    #[test]
    fn http_outbound_emits_tls_only_when_user_opts_in() {
        use crate::config::profile::{HttpConfig, TlsCommon};
        let plain = profile_with(
            ProtocolConfig::Http(HttpConfig::default()),
            "http.example",
            8080,
        );
        let plain_out = build_one(&plain);
        assert!(plain_out.get("tls").is_none(), "plain HTTP omits TLS");

        let secure = profile_with(
            ProtocolConfig::Http(HttpConfig {
                tls: TlsCommon {
                    server_name: Some("proxy.example".into()),
                    ..Default::default()
                },
                ..Default::default()
            }),
            "http.example",
            8443,
        );
        let secure_out = build_one(&secure);
        assert_eq!(secure_out["tls"]["enabled"], true);
        assert_eq!(secure_out["tls"]["server_name"], "proxy.example");
    }

    #[test]
    fn ssh_outbound_password_and_key() {
        use crate::config::profile::SshConfig;
        let profile = profile_with(
            ProtocolConfig::Ssh(SshConfig {
                user: "alice".into(),
                password: Some("p".into()),
                private_key_path: Some("/keys/id_ed25519".into()),
                host_key_algorithms: vec!["ssh-ed25519".into()],
                ..Default::default()
            }),
            "ssh.example",
            22,
        );
        let outbound = build_one(&profile);
        assert_eq!(outbound["type"], "ssh");
        assert_eq!(outbound["user"], "alice");
        assert_eq!(outbound["password"], "p");
        assert_eq!(outbound["private_key_path"], "/keys/id_ed25519");
        assert_eq!(outbound["host_key_algorithms"][0], "ssh-ed25519");
    }

    #[test]
    fn generated_config_includes_direct_outbound() {
        let profile = test_profile();
        let settings = Settings::default();
        let config = generate_config(
            &profile,
            RoutingInput {
                settings: &settings,
                routing: &RoutingConfig::default(),
            },
            &GeoAvailability::all(),
            TEST_CLASH_PORT,
            false,
        )
        .unwrap();
        let outbounds = config["outbounds"].as_array().unwrap();
        assert!(outbounds.iter().any(|o| o["type"] == "direct"));
        assert!(outbounds.iter().any(|o| o["tag"] == "proxy"));
    }

    fn default_resolver() -> RouteResolvers {
        RouteResolvers {
            default_domain: json!({ "server": "bootstrap", "strategy": DNS_STRATEGY }),
            destination: json!({ "server": "remote", "strategy": DNS_STRATEGY }),
        }
    }

    fn rule_set_rule(tag: &str, server: &str) -> DnsRule {
        DnsRule {
            rule_set: vec![tag.to_string()],
            server: server.to_string(),
            ..Default::default()
        }
    }

    fn udp(tag: &str, server: &str) -> DnsServer {
        DnsServer::Udp {
            domain_resolver: None,
            tag: tag.to_string(),
            server: server.to_string(),
            server_port: None,
        }
    }

    fn doh(tag: &str, server: &str) -> DnsServer {
        DnsServer::Https {
            domain_resolver: None,
            tag: tag.to_string(),
            server: server.to_string(),
            server_port: None,
            path: "/dns-query".to_string(),
        }
    }

    fn http_profile() -> Profile {
        Profile {
            config: ProtocolConfig::Http(Default::default()),
            ..test_profile()
        }
    }

    fn local() -> DnsServer {
        DnsServer::Local {
            tag: "local".to_string(),
        }
    }

    fn active(servers: Vec<DnsServer>, final_server: &str) -> ActiveDns {
        ActiveDns {
            https_host: None,
            servers,
            rules: Vec::new(),
            final_server: final_server.to_string(),
            fakeip: None,
            fakeip_catch_all: false,
        }
    }

    fn default_active() -> ActiveDns {
        DnsConfig::default().active().unwrap()
    }

    fn with_fakeip(mut dns: ActiveDns, rules: Vec<DnsRule>) -> ActiveDns {
        dns.rules = rules;
        dns.fakeip = Some(FakeIpServer {
            tag: "fakeip".to_string(),
            ranges: Default::default(),
        });
        dns.fakeip_catch_all = true;
        dns
    }

    fn direct(active: ActiveDns) -> DnsUpstreams {
        DnsUpstreams {
            active,
            through_proxy: false,
            carries_udp: true,
        }
    }

    fn through_proxy(active: ActiveDns) -> DnsUpstreams {
        DnsUpstreams {
            active,
            through_proxy: true,
            carries_udp: true,
        }
    }

    fn routed(tags: &[&'static str]) -> RoutedRuleSets<'static> {
        let routing = RoutingConfig::default();
        tags.iter()
            .map(|tag| (*tag, routing.rule_set(tag).unwrap().kind))
            .collect()
    }

    fn build(upstreams: &DnsUpstreams, routed_tags: &[&'static str]) -> Value {
        let active = &upstreams.active;
        let mut servers = role_servers(upstreams, Some("bootstrap"));
        servers.extend(active.fakeip.as_ref().map(fakeip_server_value));
        let rules = site_rules(active, &routed(routed_tags), None);
        let mut value =
            json!({"servers":servers,"final":active.final_server,"strategy":DNS_STRATEGY});
        if !rules.is_empty() {
            value["rules"] = Value::Array(rules);
        }
        value
    }

    fn routing_with_preset(preset: CustomDnsPreset) -> RoutingConfig {
        let mut routing = RoutingConfig::default();
        for mode in &mut routing.modes {
            mode.dns.proxy = preset.name.clone();
        }
        routing.dns_presets.push(preset);
        routing
    }

    fn custom_preset(
        servers: Vec<DnsServer>,
        rules: Vec<DnsRule>,
        final_server: &str,
    ) -> CustomDnsPreset {
        CustomDnsPreset {
            name: "home".to_string(),
            servers,
            rules,
            final_server: final_server.to_string(),
        }
    }

    #[test]
    fn route_has_default_mark_for_killswitch() {
        let (route, _) = build_route(
            &RoutePlan::for_mode("global", &RoutingConfig::default()),
            default_resolver(),
            &GeoAvailability::all(),
        );
        assert_eq!(
            route["default_mark"].as_u64(),
            Some(666),
            "default_mark must match the kill-switch nft rule (0x29a)"
        );
    }

    #[test]
    fn build_route_global_has_basic_rules() {
        let (route, rule_sets) = build_route(
            &RoutePlan::for_mode("global", &RoutingConfig::default()),
            default_resolver(),
            &GeoAvailability::all(),
        );
        assert!(rule_sets.is_empty());
        let rules = route["rules"].as_array().unwrap();
        assert_eq!(rules.len(), 3);
        assert_eq!(route["final"], "proxy");
        assert_eq!(
            route["default_domain_resolver"],
            default_resolver().default_domain
        );
    }

    #[test]
    fn build_route_only_ru_has_private_rule_and_final_direct() {
        let (route, _rule_sets) = build_route(
            &RoutePlan::for_mode("only_ru", &crate::test_helpers::migrated_routing()),
            default_resolver(),
            &GeoAvailability::all(),
        );
        let rules = route["rules"].as_array().unwrap();
        assert!(rules.len() >= 4);
        assert_eq!(route["final"], "direct");
    }

    #[test]
    fn build_route_bypass_cn_has_private_rule() {
        let (route, _rule_sets) = build_route(
            &RoutePlan::for_mode("bypass_cn", &RoutingConfig::default()),
            default_resolver(),
            &GeoAvailability::all(),
        );
        let rules = route["rules"].as_array().unwrap();
        assert!(rules.len() >= 4);
        assert_eq!(route["final"], "proxy");
    }

    #[test]
    fn build_route_only_cn_has_private_rule_and_final_direct() {
        let (route, _rule_sets) = build_route(
            &RoutePlan::for_mode("only_cn", &crate::test_helpers::migrated_routing()),
            default_resolver(),
            &GeoAvailability::all(),
        );
        let rules = route["rules"].as_array().unwrap();
        assert!(rules.len() >= 4);
        assert_eq!(route["final"], "direct");
    }

    #[test]
    fn default_dns_block_matches_legacy_layout() {
        let dns = build(&direct(default_active()), &[]);
        let servers = dns["servers"].as_array().unwrap();
        assert_eq!(servers.len(), 2);
        assert_eq!(servers[0]["tag"], "local");
        assert_eq!(servers[0]["type"], "local");
        assert_eq!(servers[1]["tag"], "remote");
        assert_eq!(servers[1]["type"], "https");
        assert_eq!(servers[1]["server"], "1.1.1.1");
        assert_eq!(servers[1]["path"], "/dns-query");
        assert!(servers[1].get("server_port").is_none());
        assert_eq!(dns["final"], "remote");
        assert_eq!(dns["strategy"], "ipv4_only");
        assert!(dns.get("rules").is_none());
        assert!(dns.get("fakeip").is_none());
    }

    #[test]
    fn build_dns_emits_dot_server_with_port() {
        let dns = active(
            vec![
                local(),
                DnsServer::Tls {
                    domain_resolver: None,
                    tag: "google-dot".to_string(),
                    server: "8.8.8.8".to_string(),
                    server_port: Some(853),
                },
            ],
            "google-dot",
        );
        let block = build(&direct(dns), &[]);
        let s = &block["servers"].as_array().unwrap()[1];
        assert_eq!(s["type"], "tls");
        assert_eq!(s["server"], "8.8.8.8");
        assert_eq!(s["server_port"], 853);
        assert_eq!(block["final"], "google-dot");
    }

    #[test]
    fn build_dns_emits_fakeip_server_and_auto_rule_when_enabled() {
        let lan_rule = DnsRule {
            domain_suffix: vec!["lan".to_string()],
            server: "local".to_string(),
            ..Default::default()
        };
        let dns = with_fakeip(active(vec![local()], "local"), vec![lan_rule]);
        let block = build(&direct(dns), &[]);
        assert!(block.get("fakeip").is_none());
        let fake_server = block["servers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["type"] == "fakeip")
            .unwrap();
        assert_eq!(fake_server["tag"], "fakeip");
        assert_eq!(fake_server["inet4_range"], "198.18.0.0/15");
        assert_eq!(fake_server["inet6_range"], "fc00::/18");

        let rules = block["rules"].as_array().unwrap();
        assert_eq!(
            rules.len(),
            2,
            "auto-rule must be appended after user rules when fakeip is on"
        );
        assert_eq!(rules[0]["server"], "local");
        assert_eq!(rules[1]["server"], "fakeip");
        assert_eq!(rules[1]["query_type"][0], "A");
        assert_eq!(rules[1]["query_type"][1], "AAAA");
        assert!(block.get("independent_cache").is_none());
    }

    #[test]
    fn a_scoped_fakeip_rule_precedes_the_enabled_catch_all() {
        let user_rule = DnsRule {
            domain_suffix: vec!["example.com".to_string()],
            server: "fakeip".to_string(),
            ..Default::default()
        };
        let dns = with_fakeip(active(vec![local()], "local"), vec![user_rule]);
        let block = build(&direct(dns), &[]);
        let rules = block["rules"].as_array().unwrap();
        assert_eq!(rules.len(), 2);
        assert_eq!(rules[1]["query_type"], json!(["A", "AAAA"]));
        assert_eq!(rules[0]["domain_suffix"][0], "example.com");
        assert_eq!(rules[0]["server"], "fakeip");
    }

    #[test]
    fn build_dns_keeps_explicit_fakeip_rules_without_the_catch_all() {
        let user_rule = DnsRule {
            domain_suffix: vec!["example.com".to_string()],
            server: "fakeip".to_string(),
            ..Default::default()
        };
        let mut dns = with_fakeip(active(vec![local()], "local"), vec![user_rule]);
        dns.fakeip_catch_all = false;
        let block = build(&direct(dns), &[]);
        let servers = block["servers"].as_array().unwrap();
        assert!(servers.iter().any(|server| server["type"] == "fakeip"));
        let rules = block["rules"].as_array().unwrap();
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0]["server"], "fakeip");
    }

    #[test]
    fn build_dns_drops_rules_whose_rule_set_is_not_routed() {
        let mut dns = default_active();
        dns.rules = vec![
            rule_set_rule("geosite-category-ru", "local"),
            DnsRule {
                domain_suffix: vec!["lan".to_string()],
                server: "local".to_string(),
                ..Default::default()
            },
        ];
        let upstreams = direct(dns);

        let block = build(&upstreams, &[]);
        let rules = block["rules"].as_array().unwrap();
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0]["domain_suffix"][0], "lan");

        let block = build(&upstreams, &["geosite-category-ru"]);
        assert_eq!(block["rules"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn build_dns_emits_fakeip_rule_when_the_user_fakeip_rule_is_not_routed() {
        let dns = with_fakeip(
            active(vec![local()], "local"),
            vec![rule_set_rule("geosite-category-ru", "fakeip")],
        );
        let block = build(&direct(dns), &[]);
        let rules = block["rules"].as_array().unwrap();
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0]["query_type"][0], "A");
        assert_eq!(rules[0]["server"], "fakeip");
    }

    #[test]
    fn build_dns_pre_resolves_an_ip_rule_set_rule_through_the_final_server() {
        let mut dns = active(vec![local(), doh("remote", "1.1.1.1")], "remote");
        dns.rules = vec![
            rule_set_rule("geoip-ru", "local"),
            DnsRule {
                domain: vec!["a.example".into()],
                domain_suffix: vec!["b.example".into()],
                rule_set: vec![
                    "geosite-category-ru".into(),
                    "geoip-ru".into(),
                    "geoip-cn".into(),
                ],
                server: "local".into(),
                disable_cache: true,
                ..Default::default()
            },
            DnsRule {
                rule_set: vec!["geosite-category-ru".into(), "geoip-ru".into()],
                server: "local".into(),
                ..Default::default()
            },
        ];
        let block = build(
            &through_proxy(dns),
            &["geoip-ru", "geoip-cn", "geosite-category-ru"],
        );

        let rules = block["rules"].as_array().unwrap();
        assert_eq!(rules.len(), 9);
        let conditions = [
            json!({"query_type":["A","AAAA"]}),
            json!({"type":"logical","mode":"or","rules":[
                {"domain":["a.example"],"domain_suffix":["b.example"],"query_type":["A","AAAA"]},
                {"rule_set":["geosite-category-ru"],"query_type":["A","AAAA"]}
            ]}),
            json!({"rule_set":["geosite-category-ru"],"query_type":["A","AAAA"]}),
        ];
        for (i, group) in rules.as_chunks::<3>().0.iter().enumerate() {
            let mut evaluate = conditions[i].clone();
            evaluate["action"] = json!("evaluate");
            assert_eq!(group[0], with_server(evaluate, "remote", i == 1));
            assert_eq!(
                group[1],
                json!({"type":"logical","mode":"and","action":"respond",
                "rules":[conditions[i],{"match_response":true,"response_rcode":"NOERROR","invert":true}]})
            );
            let sets = if i == 1 {
                vec!["geoip-ru", "geoip-cn"]
            } else {
                vec!["geoip-ru"]
            };
            assert_eq!(
                group[2],
                with_server(
                    json!({"type":"logical","mode":"and","action":"route",
                "rules":[conditions[i],{"match_response":true,"rule_set":sets}]}),
                    "local",
                    i == 1
                )
            );
        }
    }

    #[test]
    fn build_dns_keeps_the_automatic_fakeip_rule_next_to_an_ip_rule_set_rule() {
        let dns = with_fakeip(
            active(vec![local(), doh("remote", "1.1.1.1")], "remote"),
            vec![rule_set_rule("geoip-ru", "local")],
        );
        let block = build(&through_proxy(dns), &["geoip-ru"]);
        let rules = block["rules"].as_array().unwrap();
        assert_eq!(rules.len(), 4);
        assert_eq!(
            rules[3],
            json!({ "query_type": ["A", "AAAA"], "server": "fakeip" })
        );
    }

    #[test]
    fn build_dns_emits_rules_with_domain_suffix() {
        let mut dns = default_active();
        dns.rules = vec![DnsRule {
            domain_suffix: vec!["example.com".to_string()],
            server: "local".to_string(),
            ..Default::default()
        }];
        let block = build(&direct(dns), &[]);
        let rules = block["rules"].as_array().unwrap();
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0]["domain_suffix"][0], "example.com");
        assert_eq!(rules[0]["server"], "local");
        assert!(rules[0].get("disable_cache").is_none());
    }

    #[test]
    fn dns_upstreams_tunnel_only_public_servers() {
        let udp_proxy = through_proxy(default_active());
        let no_proxy = direct(default_active());
        let cases = [
            (&udp_proxy, doh("doh", "1.1.1.1"), true),
            (&udp_proxy, doh("doh", "dns.google"), true),
            (&udp_proxy, udp("udp", "8.8.8.8"), true),
            (&udp_proxy, udp("router", "192.168.1.1"), false),
            (&udp_proxy, udp("loopback", "127.0.0.1"), false),
            (&udp_proxy, udp("cgnat", "100.64.0.1"), false),
            (&udp_proxy, udp("link-local", "169.254.1.1"), false),
            (&udp_proxy, udp("ula", "fd00::1"), false),
            (&udp_proxy, udp("v6-link-local", "fe80::1"), false),
            (
                &udp_proxy,
                DnsServer::Local {
                    tag: "local".into(),
                },
                false,
            ),
            (&no_proxy, doh("doh", "1.1.1.1"), false),
        ];
        for (upstreams, server, tunnelled) in cases {
            assert_eq!(upstreams.is_tunnelled(&server), tunnelled, "{server:?}");
        }
    }

    #[test]
    fn dns_upstreams_send_public_udp_servers_directly_on_a_profile_without_udp() {
        let doq = DnsServer::Quic {
            domain_resolver: None,
            tag: "doq".into(),
            server: "94.140.14.14".into(),
            server_port: None,
        };
        let dns = active(vec![doh("remote", "1.1.1.1")], "remote");
        let upstreams = DnsUpstreams::new(dns, true, &http_profile());
        assert!(upstreams.is_tunnelled(&doh("remote", "1.1.1.1")));
        for server in [udp("plain", "8.8.8.8"), doq] {
            assert!(!upstreams.is_tunnelled(&server), "{server:?}");
        }
    }

    #[test]
    fn dns_bypass_warning_names_public_udp_servers_a_profile_cannot_tunnel() {
        let preset =
            |server| custom_preset(vec![doh("remote", "1.1.1.1"), server], vec![], "remote");
        let public = routing_with_preset(preset(udp("plain", "8.8.8.8")));
        let settings = Settings::default();
        let warning = dns_bypass_warning(&http_profile(), &settings, &public).unwrap();
        assert!(warning.contains("\"plain\" (UDP)"), "{warning}");
        assert!(warning.contains("http"), "{warning}");
        let lan = routing_with_preset(preset(udp("router", "192.168.1.1")));
        assert_eq!(dns_bypass_warning(&http_profile(), &settings, &lan), None);
        assert_eq!(
            dns_bypass_warning(&test_profile(), &settings, &public),
            None
        );
    }

    #[test]
    fn ech_dns_lookup_names_are_the_server_names_whose_ech_config_comes_from_dns() {
        let outbound = |ech: Value, server_name: &str| json!({ "tls": { "server_name": server_name, "ech": ech } });
        let outbounds = [
            outbound(json!({ "enabled": true }), "dns.example"),
            outbound(
                json!({ "enabled": true, "config": ["pem"] }),
                "static.example",
            ),
            outbound(json!({ "enabled": true }), "203.0.113.7"),
            outbound(json!({ "enabled": true }), "Mixed.Example."),
            json!({ "type": "direct" }),
        ];
        assert_eq!(
            ech_dns_lookup_names(&outbounds),
            ["dns.example", "mixed.example"]
        );
    }

    fn trojan_with_ech(config: Vec<String>) -> Profile {
        use crate::config::profile::{EchSettings, TlsCommon, TrojanConfig};
        profile_with(
            ProtocolConfig::Trojan(TrojanConfig {
                password: "pw".into(),
                tls: TlsCommon {
                    server_name: Some("ech.example".into()),
                    ech: Some(EchSettings {
                        enabled: true,
                        config,
                    }),
                    ..Default::default()
                },
                ..Default::default()
            }),
            "203.0.113.7",
            443,
        )
    }

    #[test]
    fn ech_dns_warning_names_an_unencrypted_lookup() {
        let doh = Settings::default();
        let mut routing = RoutingConfig::default();
        assert_eq!(
            ech_dns_warning(&trojan_with_ech(Vec::new()), &doh, &routing),
            None
        );
        routing.modes[0].dns.server_resolver = "system_local".into();
        assert_eq!(
            ech_dns_warning(&trojan_with_ech(vec!["pem".into()]), &doh, &routing),
            None
        );
        assert!(
            ech_dns_warning(&trojan_with_ech(Vec::new()), &doh, &routing)
                .unwrap()
                .contains("unencrypted DNS (local)")
        );
    }

    #[test]
    fn generated_config_looks_up_a_dns_ech_config_outside_the_tunnel() {
        let profile = trojan_with_ech(Vec::new());
        let config = generate_config(
            &profile,
            RoutingInput {
                settings: &Settings::default(),
                routing: &RoutingConfig::default(),
            },
            &GeoAvailability::all(),
            TEST_CLASH_PORT,
            false,
        )
        .unwrap();
        let rule = &config["dns"]["rules"][0];
        assert_eq!(rule["domain"], json!(["ech.example"]));
        assert_ne!(rule["server"], config["dns"]["final"]);
        let server = config["dns"]["servers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|server| server["tag"] == rule["server"])
            .unwrap();
        assert!(server.get("detour").is_none());
    }

    #[test]
    fn probes_resolve_only_the_vpn_and_its_ech_with_the_active_bootstrap_chain() {
        let mut settings = Settings::default();
        settings.geo_routing.set_mode("bypass_ru");
        let mut routing = RoutingConfig {
            dns_presets: serde_json::from_value(json!([{"name":"named","servers":[
            {"type":"tcp","tag":"base","server":"1.0.0.1"},
            {"type":"https","tag":"remote","server":"dns.example","domain_resolver":"base"},
            {"type":"local","tag":"unused"}
        ],"rules":[{"server":"unused","domain":["ech.example"]}],"final_server":"remote"}]))
            .unwrap(),
            ..RoutingConfig::default()
        };
        routing.modes[1].dns.server_resolver = "named".into();
        routing.modes[1].dns.fakeip_enabled = true;
        let input = RoutingInput {
            settings: &settings,
            routing: &routing,
        };
        let mut profile = trojan_with_ech(Vec::new());
        profile.address = "vpn.example".into();
        let config = generate_test_config(&profile, 1080, input).unwrap();
        let dns = &config["dns"];
        assert_eq!(
            config["outbounds"][0]["domain_resolver"]["server"],
            "bootstrap-remote"
        );
        assert_eq!(dns["servers"][1]["domain_resolver"], "bootstrap-base");
        assert_eq!(
            dns["rules"],
            json!([{"domain":["ech.example"],"query_type":["HTTPS"],"server":"bootstrap-remote"}])
        );
        assert_eq!(dns["final"], "proxy-remote");
        assert!(!dns.to_string().contains("unused"));
        assert!(!dns.to_string().contains("fakeip"));
        let ip = generate_test_config(&test_profile(), 1080, input).unwrap();
        assert!(ip["outbounds"][0].get("domain_resolver").is_none());
        assert!(ip["dns"].get("rules").is_none());
    }

    #[test]
    fn dns_roles_follow_overlapping_domains_and_use_distinct_tags() {
        let mut routing = RoutingConfig::default();
        user_rules(
            &mut routing,
            json!([{"domain":"vpn.example.com","route":"proxy"},{"domain":"example.com","route":"direct"}]),
        );
        let dns = &mut routing.modes[0].dns;
        dns.server_resolver = "quad9_doh".into();
        dns.direct = "yandex_doh".into();
        let config = generate_config(
            &test_profile(),
            RoutingInput {
                settings: &Settings::default(),
                routing: &routing,
            },
            &GeoAvailability::all(),
            TEST_CLASH_PORT,
            false,
        )
        .unwrap();
        assert_eq!(
            config["dns"]["rules"],
            json!([
                {"domain_suffix":["vpn.example.com"],"server":"proxy-remote"},
                {"domain_suffix":["example.com"],"server":"direct-remote"}
            ])
        );
        assert_eq!(config["dns"]["servers"][0]["server"], "9.9.9.9");
        assert_eq!(config["dns"]["final"], "proxy-remote");
        assert_eq!(
            config["route"]["default_domain_resolver"]["server"],
            "direct-remote"
        );
    }

    #[test]
    fn generated_config_resolves_bypassed_region_domains_directly() {
        let mut settings = Settings::default();
        settings.geo_routing.set_mode("bypass_ru");
        let config = generate_config(
            &test_profile(),
            RoutingInput {
                settings: &settings,
                routing: &RoutingConfig::default(),
            },
            &GeoAvailability::all(),
            TEST_CLASH_PORT,
            false,
        )
        .unwrap();
        assert_eq!(
            config["dns"]["rules"],
            json!([{ "rule_set": ["geosite-category-ru"], "server": "direct-remote" }])
        );
    }

    #[test]
    fn build_dns_tunnels_upstreams_and_resolves_hostnames_through_the_bootstrap() {
        let dns = active(
            vec![
                local(),
                doh("remote", "dns.google"),
                udp("router", "192.168.1.1"),
            ],
            "remote",
        );
        let block = build(&through_proxy(dns), &[]);
        let servers = block["servers"].as_array().unwrap();
        let tags: Vec<&str> = servers.iter().map(|s| s["tag"].as_str().unwrap()).collect();
        assert_eq!(tags, ["local", "remote", "router"]);
        assert_eq!(servers[1]["detour"], "proxy");
        assert_eq!(servers[1]["domain_resolver"], "bootstrap");
        assert!(servers[2].get("detour").is_none());
    }

    #[test]
    fn build_dns_server_resolves_hostnames_through_the_given_server() {
        let hostname = DnsServer::Https {
            domain_resolver: None,
            tag: "remote".to_string(),
            server: "dns.google".to_string(),
            server_port: None,
            path: "/dns-query".to_string(),
        };
        assert_eq!(
            build_dns_server(&hostname, Some("local"), false)["domain_resolver"],
            "local"
        );
        let ip = DnsServer::Https {
            domain_resolver: None,
            tag: "remote".to_string(),
            server: "1.1.1.1".to_string(),
            server_port: None,
            path: "/dns-query".to_string(),
        };
        assert!(
            build_dns_server(&ip, Some("local"), false)
                .get("domain_resolver")
                .is_none()
        );
    }

    #[test]
    fn generated_config_routes_dns_rules_only_with_their_rule_sets() {
        let mut settings = Settings::default();
        let routing = routing_with_preset(custom_preset(
            vec![local(), doh("remote", "1.1.1.1")],
            vec![rule_set_rule("geosite-category-ru", "local")],
            "remote",
        ));
        let mut rules_in = |mode: &str| {
            settings.geo_routing.set_mode(mode);
            let config = generate_config(
                &test_profile(),
                RoutingInput {
                    settings: &settings,
                    routing: &routing,
                },
                &GeoAvailability::all(),
                TEST_CLASH_PORT,
                false,
            )
            .unwrap();
            config["dns"].get("rules").is_some()
        };
        assert!(rules_in("bypass_ru"));
        assert!(!rules_in("global"));
    }

    #[test]
    fn generated_config_sets_store_fakeip_when_enabled() {
        let settings = Settings::default();
        let mut routing = RoutingConfig::default();
        routing.modes[0].dns.fakeip_enabled = true;
        let config = generate_config(
            &test_profile(),
            RoutingInput {
                settings: &settings,
                routing: &routing,
            },
            &GeoAvailability::all(),
            TEST_CLASH_PORT,
            false,
        )
        .unwrap();
        assert_eq!(
            config["experimental"]["cache_file"]["store_fakeip"], true,
            "store_fakeip must persist the v4/v6→domain map across restarts"
        );
    }

    #[test]
    fn generated_config_keeps_the_cache_file_in_the_kvn_state_directory() {
        let _guard = crate::test_helpers::ENV_LOCK.lock().unwrap();
        let state = tempfile::tempdir().unwrap();
        let _state = crate::test_helpers::EnvVarGuard::set("XDG_STATE_HOME", state.path());
        let config = generate_config(
            &test_profile(),
            RoutingInput {
                settings: &Settings::default(),
                routing: &RoutingConfig::default(),
            },
            &GeoAvailability::all(),
            TEST_CLASH_PORT,
            false,
        )
        .unwrap();
        assert_eq!(
            config["experimental"]["cache_file"]["path"],
            state
                .path()
                .join("kvn/sing-box-cache.db")
                .to_string_lossy()
                .as_ref()
        );
    }

    #[test]
    fn generated_config_omits_store_fakeip_when_disabled() {
        let profile = test_profile();
        let settings = Settings::default();
        let config = generate_config(
            &profile,
            RoutingInput {
                settings: &settings,
                routing: &RoutingConfig::default(),
            },
            &GeoAvailability::all(),
            TEST_CLASH_PORT,
            false,
        )
        .unwrap();
        assert!(
            config["experimental"]["cache_file"]
                .get("store_fakeip")
                .is_none()
        );
    }

    #[test]
    fn generated_config_uses_the_active_custom_preset() {
        let settings = Settings::default();
        let routing = routing_with_preset(custom_preset(
            vec![local(), doh("quad9", "9.9.9.9")],
            Vec::new(),
            "quad9",
        ));
        let config = generate_config(
            &test_profile(),
            RoutingInput {
                settings: &settings,
                routing: &routing,
            },
            &GeoAvailability::all(),
            TEST_CLASH_PORT,
            false,
        )
        .unwrap();
        assert_eq!(config["dns"]["final"], "proxy-quad9");
        let servers = config["dns"]["servers"].as_array().unwrap();
        assert_eq!(servers.last().unwrap()["detour"], "proxy");
        assert_eq!(servers[0]["server"], "1.1.1.1");
    }

    #[test]
    fn only_mode_tunnels_dns_for_matching_domains() {
        let mut settings = Settings::default();
        settings.geo_routing.set_mode("only_ru");
        let config = generate_config(
            &test_profile(),
            RoutingInput {
                settings: &settings,
                routing: &crate::test_helpers::migrated_routing(),
            },
            &GeoAvailability::all(),
            TEST_CLASH_PORT,
            false,
        )
        .unwrap();
        let servers = config["dns"]["servers"].as_array().unwrap();
        assert!(servers.iter().any(|server| server["detour"] == "proxy"));
        assert_eq!(config["dns"]["final"], "direct-remote");
        assert_eq!(config["dns"]["rules"][0]["server"], "proxy-remote");
    }

    #[test]
    fn build_route_bypass_ir_has_private_rule_and_final_proxy() {
        let (route, rule_sets) = build_route(
            &RoutePlan::for_mode("bypass_ir", &RoutingConfig::default()),
            default_resolver(),
            &GeoAvailability::all(),
        );
        let rules = route["rules"].as_array().unwrap();
        assert!(rules.len() >= 4);
        assert_eq!(route["final"], "proxy");
        let tags: Vec<&str> = rule_sets
            .iter()
            .map(|rs| rs["tag"].as_str().unwrap())
            .collect();
        assert!(tags.contains(&"geoip-ir"));
        assert!(tags.contains(&"geosite-category-ir"));
    }

    #[test]
    fn build_route_only_ir_has_private_rule_and_final_direct() {
        let (route, rule_sets) = build_route(
            &RoutePlan::for_mode("only_ir", &crate::test_helpers::migrated_routing()),
            default_resolver(),
            &GeoAvailability::all(),
        );
        let rules = route["rules"].as_array().unwrap();
        assert!(rules.len() >= 4);
        assert_eq!(route["final"], "direct");
        assert_eq!(rule_sets.len(), 2);
    }

    #[test]
    fn build_route_bypass_ru_has_private_rule_and_final_proxy() {
        let (route, rule_sets) = build_route(
            &RoutePlan::for_mode("bypass_ru", &RoutingConfig::default()),
            default_resolver(),
            &GeoAvailability::all(),
        );
        assert_eq!(route["final"], "proxy");
        assert_eq!(rule_sets.len(), 2);
    }

    #[test]
    fn generate_config_refuses_a_regional_mode_without_its_rule_sets() {
        for (mode, name) in [("bypass_ru", "Bypass RU"), ("only_ru", "Only RU")] {
            let mut settings = Settings::default();
            settings.geo_routing.set_mode(mode);
            let error = generate_config(
                &test_profile(),
                RoutingInput {
                    settings: &settings,
                    routing: &crate::test_helpers::migrated_routing(),
                },
                &GeoAvailability::default(),
                TEST_CLASH_PORT,
                false,
            )
            .unwrap_err();
            assert_eq!(
                error.to_string(),
                format!("{name} routing needs its region rule-sets, which are not downloaded")
            );
        }
    }

    #[test]
    fn a_regional_mode_without_its_files_falls_back_by_its_own_default() {
        let missing = GeoAvailability::default();
        assert_eq!(
            missing.routing_fallback(&RoutePlan::for_mode(
                "bypass_cn",
                &crate::test_helpers::migrated_routing()
            )),
            Some(RoutingFallback::Global)
        );
        assert_eq!(
            missing.routing_fallback(&RoutePlan::for_mode(
                "only_ir",
                &crate::test_helpers::migrated_routing()
            )),
            Some(RoutingFallback::Direct)
        );
        assert_eq!(
            missing.routing_fallback(&RoutePlan::for_mode(
                "global",
                &crate::test_helpers::migrated_routing()
            )),
            None
        );
        assert_eq!(
            missing.routing_fallback(&RoutePlan::for_mode(
                "only_global",
                &crate::test_helpers::migrated_routing()
            )),
            None
        );
        assert_eq!(
            GeoAvailability::all().routing_fallback(&RoutePlan::for_mode(
                "only_ir",
                &crate::test_helpers::migrated_routing()
            )),
            None
        );
    }

    #[test]
    fn skipped_rule_sets_are_the_missing_optional_ones_once() {
        let mut routing = RoutingConfig::default();
        let bypass = routing
            .modes
            .iter_mut()
            .find(|m| m.id == "bypass_ru")
            .unwrap();
        bypass.rules.extend(
            serde_json::from_value::<Vec<crate::config::routing::ModeRule>>(json!([
                { "rule_set": "geoip-cn", "route": "proxy" },
                { "rule_set": "geoip-ir", "route": "proxy" },
                { "rule_set": "geoip-cn", "route": "direct" },
            ]))
            .unwrap(),
        );
        let geo = GeoAvailability {
            rule_sets: HashMap::from([(
                "geoip-ir".to_string(),
                PathBuf::from("/geo/geoip-ir.srs"),
            )]),
        };

        let skipped = geo.skipped_rule_sets(&RoutePlan::for_mode("bypass_ru", &routing));

        let tags: Vec<&str> = skipped.iter().map(|rule_set| &*rule_set.tag).collect();
        assert_eq!(tags, ["geoip-cn"]);
    }

    #[test]
    fn only_a_missing_required_rule_set_falls_back() {
        let mut routing = RoutingConfig::default();
        let bypass_ru = routing
            .modes
            .iter_mut()
            .find(|mode| mode.id == "bypass_ru")
            .unwrap();
        bypass_ru.rules[1].required = false;
        let plan = RoutePlan::for_mode("bypass_ru", &routing);
        let only_geoip = GeoAvailability {
            rule_sets: HashMap::from([(
                "geoip-ru".to_string(),
                PathBuf::from("/geo/geoip-ru.srs"),
            )]),
        };

        assert_eq!(only_geoip.routing_fallback(&plan), None);
        assert_eq!(
            GeoAvailability::default().routing_fallback(&plan),
            Some(RoutingFallback::Global)
        );
    }

    #[test]
    fn fallback_config_runs_the_mode_without_its_missing_rule_sets() {
        let available = GeoAvailability {
            rule_sets: ["geoip-cn", "geoip-ru"]
                .into_iter()
                .map(|tag| (tag.to_string(), PathBuf::from(format!("/geo/{tag}.srs"))))
                .collect(),
        };
        for (mode, final_outbound, region_route) in [
            ("bypass_ru", "proxy", "direct"),
            ("only_ru", "direct", "proxy"),
        ] {
            let mut routing = crate::test_helpers::migrated_routing();
            let definition = routing.modes.iter_mut().find(|m| m.id == mode).unwrap();
            definition.rules.extend(
                serde_json::from_value::<Vec<crate::config::routing::ModeRule>>(json!([
                    { "domain": "corp.example", "route": "direct" },
                    { "rule_set": "geoip-cn", "route": "proxy" },
                ]))
                .unwrap(),
            );
            let mut settings = Settings::default();
            settings.geo_routing.set_mode(mode);

            let config = generate_config(
                &test_profile(),
                RoutingInput {
                    settings: &settings,
                    routing: &routing,
                },
                &available,
                TEST_CLASH_PORT,
                true,
            )
            .unwrap();

            let rules = config["route"]["rules"].as_array().unwrap();
            assert_eq!(config["route"]["final"], final_outbound);
            assert!(rules.contains(&json!({ "ip_is_private": true, "outbound": "direct" })));
            assert!(
                rules.contains(&json!({ "domain_suffix": ["corp.example"], "outbound": "direct" }))
            );
            assert!(rules.contains(&json!({ "rule_set": ["geoip-cn"], "outbound": "proxy" })));
            assert!(rules.contains(&json!({ "rule_set": ["geoip-ru"], "outbound": region_route })));
            assert!(
                !rules
                    .iter()
                    .any(|rule| rule["rule_set"] == json!(["geosite-category-ru"]))
            );
            assert_eq!(config["route"]["rule_set"].as_array().unwrap().len(), 2);
        }
    }

    #[test]
    fn rule_order_dns_warning_names_tunnelled_and_blocked_names_below_a_direct_resolve() {
        let mut routing = crate::test_helpers::migrated_routing();
        let only_ru = routing
            .modes
            .iter_mut()
            .find(|m| m.id == "only_ru")
            .unwrap();
        only_ru.rules.push(
            serde_json::from_value(json!({ "domain": "youtube.com", "route": "proxy" })).unwrap(),
        );
        let mut settings = Settings::default();
        settings.geo_routing.set_mode("only_ru");
        only_ru.dns.fakeip_enabled = true;
        let present: crate::geo::RuleSetStates =
            crate::test_helpers::region_rule_sets(crate::config::profile::GeoRegion::Ru)
                .into_iter()
                .map(|rule_set| {
                    (
                        rule_set.key(),
                        crate::geo::RuleSetState {
                            present: true,
                            ..Default::default()
                        },
                    )
                })
                .collect();
        let warning =
            |settings: &Settings, routing: &RoutingConfig, states: &crate::geo::RuleSetStates| {
                rule_order_dns_warning(settings, routing, states)
            };

        let expected = Some(
            "youtube.com is looked up past the VPN: it sits below geoip-ru, whose address check resolves names through direct DNS in this mode; move it above to keep its lookup in the tunnel",
        );
        assert_eq!(warning(&settings, &routing, &present).as_deref(), expected);
        let mut blocked = routing.clone();
        let only_ru = blocked
            .modes
            .iter_mut()
            .find(|m| m.id == "only_ru")
            .unwrap();
        only_ru.rules.last_mut().unwrap().route = crate::config::routing::RuleRoute::Block;
        assert_eq!(warning(&settings, &blocked, &present).as_deref(), expected);
        let missing = crate::geo::RuleSetStates::new();
        assert_eq!(warning(&settings, &routing, &missing), None);
        let mut without_fakeip = routing.clone();
        without_fakeip
            .modes
            .iter_mut()
            .find(|mode| mode.id == "only_ru")
            .unwrap()
            .dns
            .fakeip_enabled = false;
        assert_eq!(warning(&settings, &without_fakeip, &present), None);
        let mut bypass = settings.clone();
        bypass.geo_routing.set_mode("bypass_ru");
        let bypass_ru = routing
            .modes
            .iter_mut()
            .find(|m| m.id == "bypass_ru")
            .unwrap();
        bypass_ru.rules.push(
            serde_json::from_value(json!({ "domain": "youtube.com", "route": "proxy" })).unwrap(),
        );
        assert_eq!(warning(&bypass, &routing, &present), None);

        let only_ru = routing
            .modes
            .iter_mut()
            .find(|m| m.id == "only_ru")
            .unwrap();
        let moved = only_ru.rules.pop().unwrap();
        only_ru.rules.insert(1, moved);
        assert_eq!(warning(&settings, &routing, &present), None);
    }

    fn user_rules(routing: &mut RoutingConfig, rules: Value) {
        routing
            .modes
            .iter_mut()
            .find(|mode| mode.id == "global")
            .unwrap()
            .rules = serde_json::from_value(rules).unwrap();
    }

    fn user_route_rules(route: &Value) -> Vec<Value> {
        route["rules"].as_array().unwrap()[3..].to_vec()
    }

    #[test]
    fn build_route_keeps_the_region_rules_ahead_of_resolve() {
        let (route, _) = build_route(
            &RoutePlan::for_mode("bypass_ru", &RoutingConfig::default()),
            default_resolver(),
            &GeoAvailability::all(),
        );
        assert_eq!(
            user_route_rules(&route),
            [
                json!({ "ip_is_private": true, "outbound": "direct" }),
                json!({ "domain_regex": ["."], "invert": true, "action": "sniff" }),
                json!({ "rule_set": ["geosite-category-ru"], "outbound": "direct" }),
                json!({ "server": "remote", "strategy": DNS_STRATEGY, "action": "resolve" }),
                json!({ "rule_set": ["geoip-ru"], "outbound": "direct" }),
            ]
        );
    }

    #[test]
    fn build_route_follows_the_file_order_and_resolves_direct_names_directly() {
        let mut routing = RoutingConfig::default();
        user_rules(
            &mut routing,
            json!([
                { "rule_set": "geoip-ru", "route": "proxy" },
                { "rule_set": "geosite-category-ru", "route": "direct" },
                { "domain": "a.example", "route": "direct" },
                { "domain": "b.example", "route": "direct" },
                { "ip": "203.0.113.7", "route": "proxy" },
                { "ip": "2001:db8::/32", "route": "proxy" },
                { "ip": "private", "route": "direct" },
            ]),
        );

        let (route, _) = build_route(
            &RoutePlan::for_mode("global", &routing),
            default_resolver(),
            &GeoAvailability::all(),
        );

        let direct_resolve = |condition: Value| {
            let mut rule = condition;
            rule["server"] = json!("bootstrap");
            rule["strategy"] = json!(DNS_STRATEGY);
            rule["action"] = json!("resolve");
            rule
        };
        assert_eq!(
            user_route_rules(&route),
            [
                json!({ "server": "remote", "strategy": DNS_STRATEGY, "action": "resolve" }),
                json!({ "rule_set": ["geoip-ru"], "outbound": "proxy" }),
                json!({ "domain_regex": ["."], "invert": true, "action": "sniff" }),
                direct_resolve(json!({ "rule_set": ["geosite-category-ru"] })),
                json!({ "rule_set": ["geosite-category-ru"], "outbound": "direct" }),
                direct_resolve(json!({ "domain_suffix": ["a.example", "b.example"] })),
                json!({ "domain_suffix": ["a.example", "b.example"], "outbound": "direct" }),
                json!({ "ip_cidr": ["203.0.113.7/32", "2001:db8::/32"], "outbound": "proxy" }),
                json!({ "ip_is_private": true, "outbound": "direct" }),
            ]
        );
    }

    #[test]
    fn build_route_rejects_blocked_traffic_and_merges_adjacent_blocks() {
        let mut routing = RoutingConfig::default();
        user_rules(
            &mut routing,
            json!([
                { "ip": "203.0.113.7", "route": "block" },
                { "ip": "198.51.100.0/24", "route": "block" },
                { "ip": "192.0.2.0/24", "route": "proxy" },
                { "domain": "ads.example", "route": "block" },
            ]),
        );

        let (route, _) = build_route(
            &RoutePlan::for_mode("global", &routing),
            default_resolver(),
            &GeoAvailability::all(),
        );

        assert_eq!(
            user_route_rules(&route),
            [
                json!({ "server": "remote", "strategy": DNS_STRATEGY, "action": "resolve" }),
                json!({ "ip_cidr": ["203.0.113.7/32", "198.51.100.0/24"], "action": "reject" }),
                json!({ "ip_cidr": ["192.0.2.0/24"], "outbound": "proxy" }),
                json!({ "domain_regex": ["."], "invert": true, "action": "sniff" }),
                json!({ "domain_suffix": ["ads.example"], "action": "reject" }),
            ]
        );
    }

    #[test]
    fn build_route_skips_the_direct_resolve_when_dns_already_stays_direct() {
        let mut routing = RoutingConfig::default();
        user_rules(
            &mut routing,
            json!([
                { "ip": "203.0.113.0/24", "route": "proxy" },
                { "domain": "a.example", "route": "direct" },
                { "rule_set": "geoip-cn", "route": "direct" },
            ]),
        );
        let resolver = json!({ "server": "local", "strategy": DNS_STRATEGY });

        let (route, rule_sets) = build_route(
            &RoutePlan::for_mode("global", &routing),
            RouteResolvers {
                default_domain: resolver.clone(),
                destination: resolver,
            },
            &GeoAvailability::default(),
        );

        assert_eq!(
            user_route_rules(&route),
            [
                json!({ "server": "local", "strategy": DNS_STRATEGY, "action": "resolve" }),
                json!({ "ip_cidr": ["203.0.113.0/24"], "outbound": "proxy" }),
                json!({ "domain_regex": ["."], "invert": true, "action": "sniff" }),
                json!({ "domain_suffix": ["a.example"], "outbound": "direct" }),
            ]
        );
        assert!(rule_sets.is_empty());
    }

    #[test]
    fn dns_server_value_emits_local_shape() {
        let v = dns_server_value(&DnsServer::Local {
            tag: "loc".to_string(),
        });
        assert_eq!(v["tag"], "loc");
        assert_eq!(v["type"], "local");
    }

    #[test]
    fn dns_server_value_emits_udp_and_tcp_with_optional_port() {
        let udp = dns_server_value(&DnsServer::Udp {
            domain_resolver: None,
            tag: "u".to_string(),
            server: "1.1.1.1".to_string(),
            server_port: Some(53),
        });
        assert_eq!(udp["type"], "udp");
        assert_eq!(udp["server_port"], 53);
        let udp_no_port = dns_server_value(&DnsServer::Udp {
            domain_resolver: None,
            tag: "u".to_string(),
            server: "1.1.1.1".to_string(),
            server_port: None,
        });
        assert!(udp_no_port.get("server_port").is_none());

        let tcp = dns_server_value(&DnsServer::Tcp {
            domain_resolver: None,
            tag: "t".to_string(),
            server: "1.1.1.1".to_string(),
            server_port: None,
        });
        assert_eq!(tcp["type"], "tcp");
    }

    #[test]
    fn dns_server_value_emits_quic_shape() {
        let v = dns_server_value(&DnsServer::Quic {
            domain_resolver: None,
            tag: "q".to_string(),
            server: "9.9.9.9".to_string(),
            server_port: Some(853),
        });
        assert_eq!(v["type"], "quic");
        assert_eq!(v["server_port"], 853);
    }

    #[test]
    fn fakeip_server_value_emits_inet_ranges() {
        let v = fakeip_server_value(&FakeIpServer {
            tag: "fakeip".to_string(),
            ranges: Default::default(),
        });
        assert_eq!(v["type"], "fakeip");
        assert_eq!(v["inet4_range"], "198.18.0.0/15");
        assert_eq!(v["inet6_range"], "fc00::/18");
    }

    fn plain_rule(rule: &DnsRule) -> Value {
        dns_rule_values(rule, "final", &RoutedRuleSets::new()).remove(0)
    }

    #[test]
    fn plain_dns_rule_emits_only_populated_fields() {
        let rule = DnsRule {
            domain: vec!["a.example".to_string()],
            server: "remote".to_string(),
            ..DnsRule::default()
        };
        let v = plain_rule(&rule);
        assert!(v.get("domain").is_some());
        assert!(v.get("domain_suffix").is_none());
        assert!(v.get("domain_keyword").is_none());
        assert!(v.get("domain_regex").is_none());
        assert!(v.get("rule_set").is_none());
        assert_eq!(v["server"], "remote");
    }

    #[test]
    fn plain_dns_rule_matches_any_domain_field_or_rule_set() {
        let rule = DnsRule {
            domain_keyword: vec!["youtube".to_string()],
            domain_regex: vec!["^ads\\.".to_string()],
            rule_set: vec!["geosite-ads".to_string()],
            server: "remote".to_string(),
            disable_cache: true,
            ..DnsRule::default()
        };
        assert_eq!(
            plain_rule(&rule),
            json!({
                "type": "logical",
                "mode": "or",
                "rules": [
                    { "domain_keyword": ["youtube"], "domain_regex": ["^ads\\."] },
                    { "rule_set": ["geosite-ads"] },
                ],
                "server": "remote",
                "disable_cache": true,
            })
        );
    }

    #[test]
    fn plain_dns_rule_emits_disable_cache_when_set() {
        let rule = DnsRule {
            domain: vec!["x.test".to_string()],
            server: "remote".to_string(),
            disable_cache: true,
            ..DnsRule::default()
        };
        let v = plain_rule(&rule);
        assert_eq!(v["disable_cache"], true);
    }

    #[test]
    fn generate_test_config_has_socks_inbound_on_given_port() {
        let profile = test_profile();
        let cfg = generate_test_config(
            &profile,
            12345,
            RoutingInput {
                settings: &Settings::default(),
                routing: &RoutingConfig::default(),
            },
        )
        .unwrap();
        let inbounds = cfg["inbounds"].as_array().unwrap();
        assert_eq!(inbounds.len(), 1);
        assert_eq!(inbounds[0]["type"], "socks");
        assert_eq!(inbounds[0]["listen"], "127.0.0.1");
        assert_eq!(inbounds[0]["listen_port"], 12345);
    }

    #[test]
    fn generate_test_config_log_level_is_warn() {
        let profile = test_profile();
        let cfg = generate_test_config(
            &profile,
            9999,
            RoutingInput {
                settings: &Settings::default(),
                routing: &RoutingConfig::default(),
            },
        )
        .unwrap();
        assert_eq!(cfg["log"]["level"], "warn");
    }

    #[test]
    fn generate_test_config_includes_profile_outbound() {
        let profile = test_profile();
        let cfg = generate_test_config(
            &profile,
            9999,
            RoutingInput {
                settings: &Settings::default(),
                routing: &RoutingConfig::default(),
            },
        )
        .unwrap();
        let outbounds = cfg["outbounds"].as_array().unwrap();
        assert!(!outbounds.is_empty());
        assert!(outbounds.iter().any(|o| o["tag"] == "proxy"));
    }

    #[test]
    fn generate_test_config_resolves_the_server_separately_from_the_probe() {
        let profile = test_profile();
        let cfg = generate_test_config(
            &profile,
            9999,
            RoutingInput {
                settings: &Settings::default(),
                routing: &RoutingConfig::default(),
            },
        )
        .unwrap();
        assert_eq!(
            cfg["route"]["final"], "proxy",
            "route must send traffic to proxy outbound"
        );
        assert_eq!(
            cfg["route"]["default_mark"].as_u64(),
            Some(666),
            "default_mark must match killswitch nft rule (0x29a)"
        );
        assert_eq!(
            cfg["route"]["auto_detect_interface"].as_bool(),
            Some(true),
            "auto_detect_interface needed to bypass TUN via SO_BINDTODEVICE"
        );
        assert_eq!(cfg["dns"]["final"], "proxy-remote");
        assert_eq!(cfg["dns"]["servers"][0]["tag"], "bootstrap-remote");
    }
}
