# Routing

Press `Space r` to open **Settings › Routing**. On the **Mode** row, use
`h` / `l` to choose a mode and press `Enter` to apply it.

| Mode | Through the VPN | Direct |
|---|---|---|
| Global | Internet traffic | Directly connected local network |
| Bypass RU | Other internet traffic | Russian sites and IP ranges, private networks |
| Bypass CN | Other internet traffic | Chinese sites and IP ranges, private networks |
| Bypass IR | Other internet traffic | Iranian sites and IP ranges, private networks |

These are the bundled defaults. First-run setup adds the Bypass mode for
your chosen country alongside Global. Choose Global during setup to skip
country lists. Each mode has its own [DNS settings](dns.md).

**Direct traffic uses your regular connection even with the kill switch on.**
See [What kvn protects](privacy.md#routing-modes) for local network and IPv6 limits.

## Edit rules

kvn checks rules from top to bottom. **The first match wins.** The last
row, `final`, handles everything else.

| Action | Result |
|---|---|
| `proxy` | Send through the VPN |
| `direct` | Send through your regular connection |
| `block` | Reject the connection. A DNS lookup can still occur. |
| `disabled` | Skip the rule and keep its place in the list |

Use `j` / `k` to select a rule, `h` / `l` to change its action and
`Alt+j` / `Alt+k` to move it. Press `d` to delete it from this mode.
To add a rule or change `final`, press `e` to edit `routing.json`.

A `*` marks unsaved rule changes. You can switch modes while editing.
`Enter` saves changes across all modes and activates the selected one.
`Esc` discards the drafts. Saving changes to the active route can reconnect
the VPN.

## Add an exception

Suppose a site should always use the VPN, even if it matches a country
list. Press `Space r e` and put the following object **first** in that
mode's `rules` array. Add a comma before the next rule.

```json
{ "domain": "example.com", "route": "proxy" }
```

This covers `example.com` and its subdomains. Save and close the editor
to apply the change. Put domain exceptions above IP rules to avoid
[extra DNS lookups](privacy.md#dns).

Each rule takes one condition.

| Condition | Example | Matches |
|---|---|---|
| `domain` | `"example.com"` | The domain and its subdomains |
| `ip` | `"192.0.2.0/24"` | An IP address or CIDR range |
| `ip` | `"private"` | Connections to private addresses, including loopback |
| `rule_set` | `"geoip-ru"` | A list declared in `rule_sets` |

The private address rule applies to connections made by IP. A name that
resolves to a private address can follow a different rule.

## Rule-set updates

Bypass uses domain lists (`geosite`) and IP networks (`geoip`). kvn
downloads the lists used by enabled rules across all modes. Press `U`
from Profiles to update them now or `I` to change the weekly schedule.

If lists are missing, kvn skips those rules. Other rules still apply and
unmatched traffic follows `final`. With both country lists missing, the
default Bypass mode sends internet traffic through the VPN and the status
bar shows a fallback such as `Bypass RU → Global`.

kvn reconnects when the missing lists for the active route arrive. If a
download fails, press `U` to retry or wait for the next scheduled update.

## Rule-sets and modes

Use a [template](../routing/) as a starting point for `routing.json`.
To add a country, merge its missing `rule_sets` entries and Bypass mode
into the existing file. **Replacing the file discards custom rules, modes
and DNS presets.**

[Global](../routing/global.json) · [RU (SagerNet, default)](../routing/ru.json) · [RU (runetfreedom)](../routing/ru-runetfreedom.json) · [CN](../routing/cn.json) · [IR](../routing/ir.json)

### Custom modes

- Declare each list under a unique lowercase tag with digits and internal
  hyphens allowed. Set `kind` to `geoip` or `geosite` and `url` to a unique
  HTTPS URL for a binary sing-box rule-set. Changing the URL invalidates the cache.
- A `rule_set` rule can have `"required": true`. A missing required list
  triggers fallback status. Missing optional lists appear as **Not routed
  until downloaded**.
- To create a mode, duplicate a mode in `modes`, including its
  [dns block](dns.md#mode-fields). Give it a new `name` and a unique `id`
  using lowercase letters, digits and internal hyphens or underscores.
  Set `final` to `proxy` or `direct` and edit its `rules`.
- Keep the `global` mode with `"final": "proxy"` and no required lists.
  kvn uses it if the selected mode is missing.

The order of `modes` sets the order in the TUI. The active ID lives in
[settings.json](configuration.md#settingsjson).
