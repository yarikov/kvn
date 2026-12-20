# Configuration

`kvn` keeps its configuration in three files:

```text
~/.config/kvn/profiles.json   # profiles and subscriptions
~/.config/kvn/settings.json   # application settings
~/.config/kvn/routing.json    # rule-sets, routing modes and DNS
```

This is the default location; `XDG_CONFIG_HOME` is respected when set.
Subscription updates, imports and profile edits write `profiles.json`.
The active mode and update schedule live in `settings.json`. Mode definitions,
DNS and rules live in [routing.json](#rule-sets-and-modes).

Press `e` in the Profiles list to edit a private copy of `profiles.json`, or on
a Settings page (`Space`, `Space c`, `Space i`) to edit a copy of
`settings.json` at the selected setting, with `$VISUAL` or `$EDITOR`.
VS Code, VSCodium, Cursor, Zed and Sublime Text get `--wait` unless the
command already has `--wait` or `-w`, so kvn waits until the editor is closed.
When the command is Omarchy's `omarchy-launch-editor`, kvn runs the editor
chosen with `omarchy default editor` itself, so the copy opens at the selected
profile or subscription. An editor kvn cannot wait for is reported instead of
being opened detached; set `$VISUAL` to a command that waits.
After the editor exits, kvn validates the copy and waits for the daemon to
confirm saving it. For JSON or validation errors, a temporary screen shows the
current problems, replacing any previous error. A JSON syntax error is reported
alone; every other problem — a missing field, a wrong type, an unknown key, an
invalid value — is listed with its line number, in file order.
Press `e` to reopen the same file at the first reported line, or press `q`
or Esc to cancel editing. Press `q` or Esc again to close the TUI. Scroll long
messages with `j`/`k`, Up/Down, or `g`/`G` (start/end). The action
keys remain visible while scrolling.

The copy starts with a `"$schema"` reference to
`$XDG_RUNTIME_DIR/kvn/profiles.schema.json` (or `settings.schema.json`), which
kvn writes each time the editor opens. Editors with a JSON language server (VS
Code, Zed, Helix, Neovim with `jsonls`) use it to complete fields and values
and to flag mistakes while you type. The reference is not saved into the file.
A problem is reported in the file that holds the wrong value: an invalid
`hwid` in `settings.json` is reported there, even when a subscription in
`profiles.json` is the one that sends it. Leave
`schema_version` as it is: kvn manages it, and an edit that removes or changes
it is rejected.

Independent changes made while the editor was open are merged automatically.
If the same values changed on both sides, kvn shows the conflicting fields and
asks whether to continue editing or cancel. Press `e` to reopen the file with
`<<<<<<< YOUR EDIT`, `=======`, and `>>>>>>> CURRENT` markers. Keep the desired
values, remove all markers, then save and exit the editor again. Conflicts
involving deletion or array order show the whole enclosing object or array.
If markers remain, kvn offers to continue editing or cancel. Each save checks
for further changes.

Cancellation is shown as an informational message. Cancellation or a failure
preserves the unfinished copy in the recovery directory only if its contents
differ from the original snapshot. The snapshot ends with a newline, so saving
unchanged content with Vim or Neovim does not create a recovery copy on failure.
A generated conflict document already
contains unsaved edits and is preserved even if it has not been edited further.
The message includes the recovery path when a copy was saved.
If the daemon's reply is lost, saving may have
succeeded: check the current configuration before retrying. Saves performed by
kvn use an atomic temporary file and rename, so an interrupted write cannot
replace a valid configuration with a partial file.

## Repair invalid configuration

When kvn finds an invalid config at startup, the TUI shows the first affected
file in this order: `settings.json`, `routing.json`, `profiles.json`. Press
`e` to edit a private copy at the first reported line. After a successful
save, kvn archives the original in `~/.config/kvn/recovery/` and checks
again. Backspace, `q`, or Esc dismisses the repair screen. Press Enter to
reopen it. To close the TUI, press `q` or Esc twice.

Connection and reconnection attempts are blocked until all three files load
and any legacy Steam or Telegram routing rules have been migrated. An active
tunnel can still be disconnected normally. If the migration fails, the
repair screen shows the cause and Enter retries the migration.

## File structure

The current schema version is 9 for `profiles.json` and 2 for both
`settings.json` and `routing.json`. The two minimal examples below cover
profiles and settings. See [Global](../routing/global.json) for routing.

```json
{
  "schema_version": 9,
  "profiles": [],
  "subscriptions": []
}
```

```json
{
  "schema_version": 2
}
```

`profiles.json` also keeps `last_connected_profile`, the profile `auto_connect`
starts with; kvn maintains it.

VLESS `security` and VMess `stream_security` take `tls`, `reality` or `none`;
`none` connects without TLS, and a profile without the field keeps using TLS.

Each profile has common fields such as `id`, `name`, `address`, `port`, and
`tags`. `share_link_params` keeps the share-link parameters kvn does not map,
so exporting the profile reproduces its link; kvn passes none of them to
sing-box except the Shadowsocks `plugin` and the Hysteria 2 port range `mport`,
and refuses to connect when one of them names a feature sing-box lacks (for
example VLESS Encryption, a Hysteria 2 `obfs` that is not `salamander` or a
valid `gecko`, or a `vcn` certificate name other than the SNI: sing-box
verifies the server certificate only against the SNI, so kvn connects with
`vcn` only when every name it lists is the SNI, or when the certificate is not
verified at all — `insecure`, or REALITY). A Hysteria 2 link's `fm` (Xray's `finalMask`, sent by Remnawave)
is read when imported: its obfuscation, port hopping and Brutal speeds become
profile fields (`obfs`, `mport`, `hop_interval_secs` / `hop_interval_max_secs`,
`up_mbps` / `down_mbps`), and only client-side QUIC tuning stays in `fm`, unused
by sing-box. An `fm` with a mask sing-box cannot reproduce is kept as it is, and
connecting fails with the mask's name. On other links `fm` stays as it is: a
`fragment` mask that splits the TLS hello (`packets: "tlshello"`) turns on
sing-box's TLS `fragment` on TLS over TCP, NaiveProxy excepted, and sing-box
picks its own split points and delays; other
fragments and settings that do not change what the server receives are kept
but unused; `header-custom`, `sudoku` and `xmc`, and a UDP mask on a link that
runs over UDP or relays UDP straight to the server (Shadowsocks, SOCKS5), make
connecting fail with the mask's name. A certificate fingerprint pin — Hysteria 2
`pinSHA256`, or `pcs` on TUIC and AnyTLS links from S-UI — cannot be checked by
sing-box, which pins public keys rather than certificate fingerprints; kvn shows
a warning after connecting with such a profile. Protocol-specific fields are stored at the same level and selected by
the `protocol` discriminator. See the
[supported protocols](../README.md#supported-protocols) for available profile
types and share-link schemes.

## Subscriptions

| Field | Description |
|-------|-------------|
| `id` | UUID; generated when absent |
| `name` | Display name |
| `url` | Subscription URL; `http://` is rejected unless `allow_insecure_http_subscriptions` is on |
| `auto_update` | Update schedule (see below); `off` when absent |
| `last_updated` | Time of the last successful update; maintained by kvn |
| `next_auto_update` | Date of the next scheduled update; maintained by kvn |
| `retry_state` | Retry bookkeeping after a failed update; maintained by kvn |
| `send_hwid` | Send device identification headers with this subscription's requests; `false` when absent |
| `hwid` | Identifier sent instead of `hwid` from `settings.json`; used only with `send_hwid` |

Valid update schedules are `off`, `every_1d`, `every_3d`, and `every_7d`. An
imported subscription starts at `every_1d`; existing subscriptions keep whatever
they store, and `i` changes the schedule at any time. The legacy values
`every_1h` and `every_12h` behave as `every_1d`, and the schema migration
rewrites them.

kvn keeps the `profiles` array in the order the Profiles list shows it:
standalone profiles first, then the profiles of each subscription in the order
of the `subscriptions` array. A file in another order is rewritten in that
order when kvn loads or saves it, so the Omarchy bar widget, which lists
`profiles` as stored, shows the same order. `Alt+j` / `Alt+k` (or `Alt+↓` /
`Alt+↑`) move the selected profile within its group, or the selected
subscription among subscriptions. An update keeps the order of the servers a
subscription already had and adds new servers at its end.

Every subscription request carries `User-Agent: kvn/<version>`. With
`send_hwid: true` it also carries `X-Hwid` (the subscription's `hwid`, or
`hwid` from `settings.json`), `X-Device-Os: Linux`, `X-Ver-Os` (the kernel version),
`X-Device-Model: Desktop`, and `X-Device-Locale` (for example `ru-RU`). Some
providers require these headers to count devices; leave `send_hwid` off
otherwise. The HWID must be 10 to 64 Latin letters, digits, `-` and `=` — the
format Remnawave accepts, which 3x-ui accepts too — and kvn refuses to save a
configuration with any other HWID; the generated `lnx-` HWID fits. A
configuration saved earlier with another HWID still loads and opens with `e`,
but kvn cannot save it until that HWID is fixed. When a panel
still rejects the HWID kvn sent, kvn reports that the server did not accept it:
check the subscription's `hwid` with the provider rather than turning
`send_hwid` off.

kvn does not change its `User-Agent`. A panel picks the subscription format by
it, and some providers let only the apps they recommend download the
subscription: Remnawave, for example, answers `403` when its response rules
block the client or no rule matches it. kvn then reports that the server
refuses this client; ask the provider to allow kvn.

A subscription download gives up when resolving the server's address or
connecting to it takes longer than 15 seconds, or when the whole answer has not
arrived within 60 seconds. The update then fails like any other: the
subscription keeps its current servers, and a scheduled update is retried later.

When a subscription has expired, been disabled or run out of traffic, some
panels still answer with a list that holds only a notice dressed as a server.
kvn does not import those entries. If the answer has nothing else, the update
fails with the notice's text and the subscription keeps its current servers;
otherwise the notice is skipped and logged. kvn recognises:

- Remnawave's notice: a VLESS link to `0.0.0.0:1` with the all-zero UUID;
- 3x-ui's info node: a SOCKS5 `socks://127.0.0.1:1080` without credentials
  that is the only line of the answer, and only when the `subscription-userinfo` header says the subscription has
  expired (`expire` in the past and not `0`) or used up its traffic
  (`upload + download` reaching a non-zero `total`). A local SOCKS proxy in any
  other answer is imported as usual.

## Settings

These fields live in `settings.json`, next to its `schema_version`.

kvn writes `settings.json` with a new `hwid` on the first launch, and again
when the file is missing next to an existing `profiles.json`. A `settings.json`
without `hwid` is refused rather than given a new one, because a provider that
counts devices would see another device: stop the daemon and run
`kvn config reset --hwid` to create a new HWID while keeping the other
settings. A `profiles.json` from kvn 0.26 or older, written before the HWID
existed, gets one when its settings move to `settings.json`.

| Field | Default | Description |
|-------|---------|-------------|
| `tun_interface` | `kvn0` | Name of the sing-box TUN interface; must start with `kvn` |
| `geo_routing` | `mode` `global`; `auto_update` every 7 days on a new installation, `off` when the field or section is absent (`I` changes it at any time) | Selected routing mode and rule-set updates |
| `auto_connect` | `false` | Connect to `last_connected_profile` from `profiles.json` at startup |
| `kill_switch` | `false` | Persisted kill-switch state |
| `theme` | `omarchy` on a first launch under Omarchy, `tokyo-night` otherwise | Bundled palette slug or `omarchy` |
| `icons` | `nerd` on Omarchy, `unicode` elsewhere | `nerd` for Nerd Font glyphs, or `unicode` for terminals without a Nerd Font |
| `hwid` | generated on first launch (`lnx-` + UUID) | Installation identifier sent only by subscriptions with `send_hwid`; required |
| `allow_insecure_http_subscriptions` | `false` (`true` after migration from v4) | Temporarily allow deprecated HTTP subscription URLs for backward compatibility |
| `connectivity_probe.enabled` | `true` | Enable the HTTP(S) endpoint used only by manual `t` / `T` latency tests |
| `connectivity_probe.url` | `https://connectivitycheck.gstatic.com/generate_204` | Probe endpoint; required and validated only when the probe is enabled |
| `logs.level` | `info` | `trace`, `debug`, `info`, `warn`, or `error` |
| `logs.show_pane` | `true` | Show the log pane in terminals at least 90 columns wide |
| `logs.line_retention.app` | `1000` | Physical lines retained in `app.log` |
| `logs.line_retention.singbox` | `100000` | Physical lines retained in `sing-box.log` |

The latency value is an end-to-end probe rather than a raw network RTT. For an
HTTPS endpoint it includes the TLS handshake, request, and time to the first
response byte through the tested VPN profile. The probe runs only when `t` or
`T` is pressed and does not affect normal VPN connection health.

```json
"connectivity_probe": {
  "enabled": true,
  "url": "https://connectivitycheck.gstatic.com/generate_204"
}
```

A field missing from `connectivity_probe` takes its default, so
`"connectivity_probe": {"enabled": false}` is enough to disable active probing.
While disabled, `url` may retain any value; it is ignored until probing is
enabled again.

New configurations reject HTTP subscription URLs by default. Configurations
migrated from schema v4 enable them to preserve compatibility with self-hosted
servers and emit a warning on every HTTP update. Set
`allow_insecure_http_subscriptions` to `false` after enabling HTTPS to reject
HTTP before any network request is made.

```json
"logs": {
  "level": "info",
  "show_pane": true,
  "line_retention": {
    "app": 1000,
    "singbox": 100000
  }
}
```

`RUST_LOG`, when set to a valid filter, overrides `logs.level` for application
logging. sing-box still uses `logs.level`.

## DNS

Open **Settings › Routing** (`Space r`). Use `j` and `k` to select a row,
`h` and `l` to change it, and `e` to edit that field in `routing.json`.
Each mode keeps its own choices. Switching modes while editing keeps each
draft. Press `Enter` to apply the mode, DNS and rules together. Press
`q`, `Esc` or `Backspace` to discard the drafts.

| Row | Mode field | What it handles |
| --- | --- | --- |
| Proxy | `dns.proxy` | Site names routed through the VPN, including lookups for blocked names |
| Direct | `dns.direct` | Site names routed directly |
| Bootstrap | `dns.server_resolver` | VPN hostname and any DNS lookup for ECH, directly |
| Fake-IP | `dns.fakeip_enabled` | Synthetic addresses after explicit preset rules |

Direct is hidden when no domain rule or `final` uses it. Its value is kept.
The three preset names are required and independent, even when identical.
This example sets a separate Bootstrap resolver for Global.

```json
{
  "dns": {
    "proxy": "cloudflare_doh",
    "direct": "cloudflare_doh",
    "server_resolver": "quad9_doh",
    "fakeip_enabled": false
  }
}
```

**New installations** use Cloudflare DoH for every role in Global. Bypass
uses Cloudflare DoH for Proxy and Bootstrap. Direct starts with Yandex DoH
in RU, AliDNS DoH in CN and Cloudflare DoH in IR. Fake-IP starts off.

**Upgrading** preserves the old selection in all three roles of every existing
mode, including Only and custom modes. kvn moves custom presets once, preserves
their rules, cache flags and Fake-IP ranges, and renames a preset that would
collide with a new built-in name. It checks both files, backs them up in
`~/.config/kvn/recovery/`, writes `routing.json` first and then removes DNS
from `settings.json`. On retry an already migrated routing file takes priority.
In Only, public Proxy DNS now uses the tunnel. A domain route selects the role
before that preset's rules run. Review [request paths](privacy.md#dns) if you
previously used a DNS rule to override a route.

### Choosing providers

The following examples use DoH. Quad9 illustrates an independent Bootstrap
choice. Choose a provider reachable from your network and VPN exit.

| Mode | Proxy | Direct | Bootstrap |
| --- | --- | --- | --- |
| Global | Cloudflare | Hidden | Quad9 |
| Bypass RU or custom All except RU | Cloudflare | Yandex | Quad9 |
| Only RU with a Russian exit | Yandex | Cloudflare | Quad9 |
| Bypass CN | Cloudflare | AliDNS | Quad9 |
| Only CN with a Chinese exit | AliDNS | Cloudflare | Quad9 |
| Only IR with an Iranian exit | Cloudflare if reachable through that exit | Cloudflare | Quad9 |

To create Only manually, copy a Bypass mode, give it a unique `id` and
`name`, change its country rules to `proxy` and set `final` to `direct`.
Keep the private network rule as appropriate. To customize All except RU,
duplicate Bypass RU with a new id and add your exceptions above its country
rules. Editing its DNS leaves the rules intact.

| Built-in id | Service | Address |
| --- | --- | --- |
| `cloudflare_doh` | Cloudflare DoH | `1.1.1.1` |
| `quad9_doh` | Quad9 DoH | `9.9.9.9` |
| `google_dot` | Google DoT | `8.8.8.8:853` |
| `google_doh` | [Google DoH](https://developers.google.com/speed/public-dns/docs/doh) | `8.8.8.8` |
| `yandex_doh` | [Yandex Basic](https://dns.yandex.com/) | `77.88.8.8` |
| `alidns_doh` | [AliDNS](https://www.alidns.com/) | `223.5.5.5` |
| `adguard_doh` | [AdGuard with ad and tracker filtering](https://adguard-dns.io/en/public-dns.html) | `94.140.14.14` |
| `tencent_doh` | [Tencent DNSPod](https://cloud.tencent.com/document/product/302/110786) | `doh.pub` |
| `system_local` | System local | OS resolver, always direct |

DoH uses `/dns-query` over HTTPS with certificate checks enabled. Tencent
uses the mode's Bootstrap resolver for `doh.pub` and cannot itself serve as
Bootstrap. The other built-in network resolvers start from an IP address.

### Custom presets

Add `dns_presets` alongside `modes` in `routing.json`. Select a preset by its
unique name. A server tag is local to its preset.

```json
{
  "dns_presets": [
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
  ]
}
```

Server types are `local`, `udp`, `tcp`, `tls`, `https` and `quic`. Network
servers accept `server_port`, and HTTPS accepts `path`. A hostname needs a
`domain_resolver` naming another server in the preset. The chain must end at
an IP or an explicit `local` server. Cycles are rejected. Bootstrap uses only
`final_server` and its resolver chain, all directly.

The first matching domain route selects the site role, otherwise `final`
does. Its preset rules run in order. Match arrays include `domain`,
`domain_suffix`, `domain_keyword`, `domain_regex` and `rule_set`. A rule
requiring an unavailable rule-set is skipped. An IP rule-set first checks
an answer from the preset's final server. A rule can explicitly select
`fakeip` even with the general toggle off. When enabled, the general Fake-IP
rule handles remaining A and AAAA queries before `final_server`. Optional
`dns.fakeip_ranges` sets `inet4_range` and `inet6_range` for the whole mode.

## Geo routing

Open **Settings › Routing** (`Space r`) and pick the **Mode**: the row offers
every mode of [`routing.json`](#rule-sets-and-modes), in the file's order. The
region you choose in the first-run tour (`ru`, `cn`, `ir` or `global`) adds
its Bypass mode alongside Global. Choosing `global` adds none. Existing Only modes are preserved.
Bypass and Only need the country's rule-sets: without them a connection runs
Bypass as Global and Only as Direct, downloads the files and reconnects in the
chosen mode (see [Routing modes](privacy.md#routing-modes)).

Below DNS the page lists the rules of the mode the row shows, as
`routing.json` has them — the key (`rule_set`, `domain` or `ip`), its value and
the route, top first, since the first rule that matches decides — and last the
mode's `final`, where everything else goes. The list follows the row before you
apply it. Move through the rules with `j`/`k`, `gg`/`G` or the mouse wheel; a
list longer than the window scrolls, with a scrollbar on the right. `h`/`l`
change the mode only on the Mode row, and `e` opens `routing.json` at the
selected rule, DNS field or mode.

`h` / `l` (or `←` / `→`) on a rule change its route, shown between `‹ ›` like
the Mode row, in the cycle `proxy` → `direct` → `block` → `disabled`; a
disabled rule is dimmed. The route of `final` has no `‹ ›`: change it in the
editor. `Alt+j` / `Alt+k` (or `Alt+↓` / `Alt+↑`) move the selected rule down
or up within its mode; on the Mode row and on the first rule upwards they do
nothing, and on `final`, which always stays last, or on the last rule
downwards they show an error. `d` deletes the selected rule from its mode and
selects the next row; the rule-set stays declared in `rule_sets` for other
modes. `final` cannot be deleted, so `d` on it or on the Mode row shows an
error; a mode may keep `final` alone. A deleted rule comes back only by
discarding the draft or in the editor.

Route changes, moves and deletions are a draft, marked `*` next to the rules
heading, kept for each mode until `Enter` writes them all to `routing.json`
and saves the selected mode in `settings.json`. `q`, `Esc` and `Backspace` discard it. The saved
file applies at once, and a changed active mode reconnects. When the rules of
an edited mode were changed in the file in the meantime, kvn opens the editor
with the `YOUR EDIT` / `CURRENT` conflict markers, as when saving from the
editor (see [Rule-sets and modes](#rule-sets-and-modes)); the draft stays until
the file is saved. `e` with a draft opens the file with it. Rules cannot be
changed while `routing.json` is invalid, and a reload that finds it invalid
discards the draft.

The following snippet belongs in `settings.json`:

```json
{
  "geo_routing": {
    "mode": "bypass_ru",
    "auto_update": "every_1d"
  }
}
```

`mode` is the `id` of a mode in `routing.json`; one the file does not declare
runs as `global`. Geo update schedules are `off`, `every_1d`, `every_3d`, and
`every_7d`. The legacy value `every_12h` behaves as `every_1d`, and the schema
migration rewrites it.

Each country region uses two rule-sets: a `geosite-*` list of domains and a
`geoip-*` list of IP networks.

A downloaded file is kept only when it is a sing-box rule-set: a captive
portal or error page is rejected and the previous file stays. A damaged
rule-set file counts as missing and is downloaded again on the next update,
even when the server reports it unchanged.

### Rule-sets and modes

The install and reset templates are complete files. Copy one to
`~/.config/kvn/routing.json` and select the active mode in **Settings › Routing**.

- [Global](../routing/global.json)
- [Global and Bypass RU](../routing/ru.json)
- [Global and Bypass CN](../routing/cn.json)
- [Global and Bypass IR](../routing/ir.json)

**Replacing the entire file removes your custom modes, rules and DNS presets.**
To keep them, merge only the missing entries. Adding a region in the first-run
tour preserves existing modes and rule-set sources. Each mode needs its own
[DNS block](#dns).

`rule_sets`:

- The key is the rule-set's tag: the name rules and DNS rules use in
  `rule_set`, and the name of the downloaded file, `<tag>.srs` in the geo
  directory. Tags use lowercase letters, digits and inner hyphens.
- `kind` is `geoip` for a list of IP networks or `geosite` for a list of
  domains. kvn does not read the file to find out, so declare it correctly; the
  built-in rule-sets keep their `kind`.
- `url` is an `https://` address of a binary sing-box rule-set (`.srs`). Two
  rule-sets cannot share one address. Changing it discards the downloaded file:
  the next update downloads it from the new address.

`modes`:

- `id` is what the settings select (`global`, `bypass_<region>`,
  `only_<region>`); lowercase letters, digits and inner hyphens or
  underscores. `name` is shown for the mode.
- `final` is where traffic no rule matches goes: `proxy` (through the tunnel) or
  `direct`.
- `rules` apply in the order of the file, and the first rule that matches a
  connection decides its `route`: `proxy` (through the tunnel), `direct`,
  `block` (the connection is refused at once; its name is still looked up
  like a `proxy` one) or `disabled` (the rule keeps its place and matches
  nothing; a rule-set only disabled rules use is not downloaded, and DNS
  rules that name it are left out, as for a rule-set the mode does not use). `final`
  takes only `proxy` or `direct`. Each rule names one condition:
  - `rule_set` — the tag of a rule-set declared in `rule_sets`; every rule-set
    a mode uses is downloaded and kept up to date;
  - `domain` — a domain and all its subdomains: `example.com` matches
    `example.com` and `www.example.com`, not `badexample.com`;
  - `ip` — an IP address, a CIDR network such as `10.0.0.0/8`, or `private`
    for private networks (LAN, loopback). The bundled Bypass modes
    start with `{ "ip": "private", "route": "direct" }`; move it or remove it
    to route a local network through the tunnel. `private` matches a connection
    made to a private address, not a name that resolves to one.
- Only `rule_set` rules can be `required`: the mode cannot run without such a
  rule-set. While the file of one is missing, the mode runs without that
  rule-set — what it would match goes to the mode's `final` outbound, so
  Bypass sends the region through the tunnel and Only keeps it out — and kvn
  reconnects once the file is downloaded. Your other rules, and the required
  rule-sets that are already on disk, keep working in the meantime. A rule-set
  that is not required is simply left out until its file is there.
- The `global` mode is required, its `final` is `proxy` and none of its rules
  is `required`: a selected mode that is missing from the file runs as Global,
  which must never wait for a download. A mode missing from the file cannot be
  selected.
- The Mode setting lists the modes in the order of the file. Every rule-set a
  mode in the file uses is downloaded, so switching between them needs no
  download.

When Fake-IP requires a real address for an IP rule, sing-box uses the
resolver for the mode's `final`. A later direct domain match can trigger a
second lookup via Direct. Put proxy domain rules above IP rules in a mode
with `final: direct` to avoid an initial direct query.

A rule-set that is not required and has no file yet is named in the status
line when a connection comes up (`Not routed until downloaded: …`); kvn
downloads it and reconnects once it is there. After a failed download it waits
for the next retry instead of trying again on every connection.

Steam and Telegram overrides from earlier releases move into rules at daemon
startup or after a successful repair. Every mode gets the missing
`geosite-steam` / `geoip-steam` and `geosite-telegram` / `geoip-telegram`
rules for the services with overrides, using the configured route. The
rule-sets keep their sources and downloaded files. kvn clears the old
`service_routes` setting in `settings.json` after saving the routing rules.

kvn reads `routing.json` when the daemon starts, when the configuration is
reloaded, and before connecting. If it finds an error, kvn reports it and
blocks connection attempts until the file is fixed. A file
that breaks while the VPN is connected leaves that connection running; only new
connections and reconnects are refused.

Press `e` in **Settings › Routing** (`Space r e`) to edit `routing.json` the
same way as `profiles.json` and `settings.json`: kvn opens a copy of the file in `$VISUAL` or
`$EDITOR` at the selected mode, DNS field or rule,
checks it when the editor exits, lists every problem with its line, and offers
to reopen it. The copy carries a
`"$schema"` reference to `$XDG_RUNTIME_DIR/kvn/routing.schema.json`, which is
not saved into the file. Changes made to `routing.json` while the editor was
open are merged by mode `id` and rule-set tag; the rules of one mode changed on
both sides are a conflict, reopened with the same `YOUR EDIT` / `CURRENT`
markers. The saved file applies at once: new rule-sets download, and a changed
active mode reconnects. kvn writes the file in its own format, so the order of
keys and the layout of a hand-written file are not kept; closing the editor
without a change leaves the file as it is.

When `routing.json` fails its checks, `e` opens the file itself, at the first
problem. Fixing it lifts the block on connecting; kvn saves it only if nobody
changed the file in the meantime, and keeps the broken version in
`~/.config/kvn/recovery/`.

To start over, `kvn config reset --routing ru` (any list of `ru`, `cn`, `ir`,
`global`) rebuilds `routing.json` the way a fresh install creates it: Global,
Bypass for each listed country, and the rule-sets those modes use. Custom modes, DNS presets,
rules and rule-sets go, and so do the modes of other countries and Steam and
Telegram overrides not moved into the file yet; a broken file is replaced the
same way. A selected mode the new file lacks switches to Global. The previous
file is archived in `~/.config/kvn/recovery/` and comes back with
`kvn config recover --routing <file>`; see [CLI](cli.md#config).

## Themes and logging

Open **Settings › Interface** (`Space i`) and change **Theme** to choose one of
the 22 palettes bundled from [`themes/`](../themes/).
See the [theme gallery](themes.md) for a full UI preview of every bundled palette.
The special `omarchy` value follows the active Omarchy theme. Fresh non-Omarchy
installations use `tokyo-night`.

The **Icons** row on the same screen switches between Nerd Font glyphs and
plain Unicode symbols. A new installation, or a `settings.json` without the
`icons` field, uses `nerd` on Omarchy, which ships a
Nerd Font, and `unicode` elsewhere.

Press `Shift+L` on the main screen to toggle the log pane. kvn saves the
choice in `logs.show_pane` immediately. In terminals narrower than 90 columns,
kvn hides the pane automatically and leaves the saved choice unchanged.
Logging continues on disk while the pane is hidden. The TUI stops reading
both log files and releases its log buffer. When the pane reopens, it loads
up to 1,000 recent lines from the current daemon session.

`logs.level` controls both application and generated sing-box logging. Accepted
values are `trace`, `debug`, `info`, `warn`, and `error`. A valid `RUST_LOG`
filter takes precedence for application logging only; it does not change
sing-box logging.

`logs.line_retention.app` and `logs.line_retention.singbox` are line limits for
the two on-disk log files. Both values must be at least `1000`. Both files are
checked when the daemon starts; `sing-box.log` is additionally checked at a
safe reconnect point no more than once every 24 hours. Active sing-box logging
is never truncated in place.

## Validation and schema versions

Configuration is parsed and validated before use, and every problem is
reported at once. Validation checks:

- unique profile and subscription IDs, required profile values, and that each
  profile's `subscription_id` names an existing subscription;
- the HWID of every subscription with `send_hwid`;
- DNS presets, server tags and references, fake-IP range syntax, and leftover
  pre-preset DNS fields;
- the TUN interface, theme slug, log level, and minimum log limits;
- `connectivity_probe.url` while the probe is enabled: an `http` or `https`
  URL with a host, without credentials or a fragment, at most 2048 bytes.

The TUN interface must contain only ASCII letters, digits, `-`, or `_`, and be
at most 15 characters.

Each file is checked on its own. A file that fails is reported in the status
line with the line of every problem and left untouched; kvn runs with the
defaults for that file and saves nothing into it until it is fixed, while the
other file keeps working. A `profiles.json` that cannot be read at all also
blocks settings while `settings.json` does not exist yet, because an older
`profiles.json` may still hold them.

All three files need `schema_version`; a file without it is reported as invalid and
left untouched. A configuration with an older `schema_version` is migrated automatically when
kvn loads it, after a copy is saved to `~/.config/kvn/recovery/`. A
`profiles.json` written by kvn 0.36 or older still holds the settings: kvn
writes them to `settings.json` first and only then rewrites `profiles.json`
without them, so a crash in between repeats the move from the old file on the
next start instead of losing settings. A `settings.json` that kvn replaces in
that move is kept in `recovery/` when it differs. A file with a newer
`schema_version` is refused: older `kvn` releases cannot read it, and kvn 0.36
or older reports the split `profiles.json` as newer than it supports instead
of starting with empty settings.

## Runtime files

`XDG_STATE_HOME` defaults to `~/.local/state`. The daemon [moves existing files](upgrading.md#v0400)
on first start. Clients also recognize the old `$XDG_RUNTIME_DIR/kvn-tui.sock`
while an older daemon is running.

| Resource | Location |
|----------|----------|
| Profiles and subscriptions | `~/.config/kvn/profiles.json` |
| Settings | `~/.config/kvn/settings.json` |
| Rule-sets | `~/.config/kvn/routing.json` |
| Geo rule-sets | `$XDG_STATE_HOME/kvn/geo/` |
| Application log | `$XDG_STATE_HOME/kvn/logs/app.log` |
| sing-box log | `$XDG_STATE_HOME/kvn/logs/sing-box.log` |
| Recovery copies | `~/.config/kvn/recovery/profiles.json.<kind>-*`, three per kind: `before-migration` (schema migration), `invalid` (archived by `kvn config reset`/`recover`), `conflict` and `conflict-invalid` (editor copies kvn preserved); `settings.json.<kind>-*` with `before-migration` (DNS migration), `invalid` (archived by `kvn config reset`/`recover`, or replaced when settings move out of an older `profiles.json`), `conflict` and `conflict-invalid`; `routing.json.before-migration-*` (DNS migration), `routing.json.invalid-*` (a broken `routing.json` replaced from the editor, or the file archived by `kvn config reset`/`recover`) and `routing.json.conflict-invalid-*` (unfinished `routing.json` edits), three each |
| First-run tour progress | `$XDG_STATE_HOME/kvn/onboarding.json` |
| Support prompt schedule | `$XDG_STATE_HOME/kvn/support-prompt.json` |
| sing-box cache (fake-IP map) | `$XDG_STATE_HOME/kvn/sing-box-cache.db` |
| IPC socket | `$XDG_RUNTIME_DIR/kvn/daemon.sock` |
| Generated sing-box config | `$XDG_RUNTIME_DIR/kvn/sing-box.json` |
| Latency-test configs | `$XDG_RUNTIME_DIR/kvn/test-<uuid>.json` |
| Private editor copy | `$XDG_RUNTIME_DIR/kvn/profiles-edit-<pid>.json` |
| Private settings editor copy | `$XDG_RUNTIME_DIR/kvn/settings-edit-<pid>.json` |
| Private routing editor copy | `$XDG_RUNTIME_DIR/kvn/routing-edit-<pid>.json` |
| Daemon instance lock | `$XDG_RUNTIME_DIR/kvn/daemon.lock` |
| Waybar and recovery state | `$XDG_RUNTIME_DIR/kvn/state.json` |
| Editor JSON Schema | `$XDG_RUNTIME_DIR/kvn/profiles.schema.json` |
| Settings editor JSON Schema | `$XDG_RUNTIME_DIR/kvn/settings.schema.json` |
| Routing editor JSON Schema | `$XDG_RUNTIME_DIR/kvn/routing.schema.json` |

The application-owned runtime directory is created with mode `0700`; generated
sing-box configs and the IPC socket use mode `0600`. No secret-bearing config is
written directly into the shared `/tmp` namespace. `XDG_RUNTIME_DIR` is required;
kvn fails with a clear error outside a desktop user session instead of
falling back to a shared or persistent location.
