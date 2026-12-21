# DNS

Open **Settings › Routing** with `Space r`. Select a mode, move to a DNS
row with `j` / `k` and choose a provider with `h` / `l`. Press `Enter`
to save or `Esc` to discard all changes.

kvn needs to find the VPN server before it can connect. Once connected,
it can send site lookups through the VPN or directly. Each mode remembers
your choices. You can use the same provider for all three roles.

| Row | What it resolves | Usual path |
|---|---|---|
| Proxy | Sites routed through the VPN and blocked domains | VPN |
| Direct | Sites routed directly | Regular connection |
| Bootstrap | VPN server name and any ECH key lookup | Regular connection |

Choose a Bootstrap provider reachable **before** the VPN connects. Direct
is hidden when neither domain rules nor `final` use it. kvn keeps its value.

## Where DNS queries go

In both examples, **Bootstrap** looks up `vpn.example.com` before the VPN
connects. If your profile uses an IP address, kvn skips this lookup.

### Global

All site lookups go through the VPN, including `ozon.ru`.

```mermaid
flowchart LR
    VPN["vpn.example.com"] --> B["Bootstrap"] -->|Outside VPN| G["Google DoH"]
    RU["ozon.ru"] --> P["Proxy"]
    GH["github.com"] --> P
    P -->|Through VPN| C["Cloudflare DoH"]
```

### Bypass RU

With the default Russian lists downloaded, `ozon.ru` matches the
domain list and uses **Direct**. `github.com` still uses **Proxy**.

```mermaid
flowchart LR
    VPN["vpn.example.com"] --> B["Bootstrap"] -->|Outside VPN| G["Google DoH"]
    RU["ozon.ru"] --> D["Direct"] -->|Outside VPN| Y["Yandex DoH"]
    GH["github.com"] --> P["Proxy"] -->|Through VPN| C["Cloudflare DoH"]
```

For domains outside the list, the DNS query goes through the VPN. If
Cloudflare returns an address on the Russian IP list, the connection to
that address goes directly. See [DNS privacy](privacy.md#dns) for exceptions.

## Choose a provider

All templates use Google DoH for Bootstrap and Cloudflare DoH for Proxy.
Direct uses Cloudflare DoH except in Bypass RU (Yandex DoH) and
Bypass CN (AliDNS DoH).

| Built-in preset | Service | Address |
|---|---|---|
| `cloudflare_doh` | Cloudflare | `1.1.1.1` |
| `quad9_doh` | Quad9 | `9.9.9.9` |
| `google_doh` | Google | `8.8.8.8` |
| `google_dot` | Google over TLS | `8.8.8.8:853` |
| `yandex_doh` | Yandex Basic | `77.88.8.8` |
| `alidns_doh` | AliDNS | `223.5.5.5` |
| `adguard_doh` | AdGuard with filtering | `94.140.14.14` |
| `tencent_doh` | Tencent DNSPod | `doh.pub` |
| `system_local` | System local | OS resolver, always direct |

DoH uses HTTPS at `/dns-query`. Tencent relies on Bootstrap to resolve
`doh.pub`, so it cannot serve as Bootstrap itself.

## Fake-IP

Turn on **Fake-IP** to give applications a synthetic address that
sing-box can map back to the requested name when they connect. This lets
domain rules work even when an application connects by the returned IP.

Fake-IP starts off. When enabled, it handles address queries left over
after explicit preset rules. A preset rule can also select `fakeip` for
specific names while the toggle is off.

## Mode fields

Press `e` on a DNS row to edit the mode in `routing.json`. For example,
to use Quad9 for Bootstrap, edit the mode's `dns` object.

```json
{
  "proxy": "cloudflare_doh",
  "direct": "cloudflare_doh",
  "server_resolver": "quad9_doh",
  "fakeip_enabled": false
}
```

All three preset names are required. The optional `fakeip_ranges` object
accepts `inet4_range` and `inet6_range` for the entire mode. Review the
[kill switch exceptions](privacy.md#kill-switch) before changing these.

## Custom presets

For example, to send office names to a LAN resolver and other names to
Cloudflare, add this object to the top-level `dns_presets` array in
`routing.json`. Create the array alongside `modes` if it is missing.

```json
{
  "name": "office",
  "servers": [
    { "type": "udp", "tag": "lan", "server": "192.168.1.1" },
    { "type": "https", "tag": "remote", "server": "1.1.1.1" }
  ],
  "rules": [
    { "domain_suffix": ["corp.example"], "server": "lan", "disable_cache": true }
  ],
  "final_server": "remote"
}
```

Save the file, then choose `office` for the role that handles those names.
A DNS rule selects a resolver. To send the connection itself directly,
add a [routing rule](routing.md#add-an-exception) too.

<details>
<summary>Server and rule fields</summary>

- Preset names must be unique. Server tags are local to the preset.
- Server types are `local`, `udp`, `tcp`, `tls`, `https` and `quic`.
  Network servers accept `server_port`. HTTPS also accepts `path`.
- For a server named by hostname, set `domain_resolver` to another server's
  tag. The chain must end at an IP address or a `local` server.
- Rules run in order. Match on `domain`, `domain_suffix`, `domain_keyword`,
  `domain_regex` or `rule_set` arrays. kvn skips rules that depend on an
  unavailable list.
- `final_server` handles remaining queries. Bootstrap uses just this server
  and its resolver chain, all directly.

</details>
