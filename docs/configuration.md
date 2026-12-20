# Configuration

kvn creates three JSON files in `~/.config/kvn/`, or `$XDG_CONFIG_HOME/kvn/`
when set. Use the TUI to open the right file at the selected item.

| File | From the main screen | Contains |
|---|---|---|
| [profiles.json](#profilesjson) | `e` in Profiles | Servers, subscriptions and the last connection |
| [settings.json](#settingsjson) | `Space e` | Connection, interface and logging settings |
| [routing.json](#routingjson) | `Space r e` | Routing modes, rules and DNS |

## Edit a file

1. Open a file with the shortcut above. kvn uses `$VISUAL` or `$EDITOR`.
2. Edit the private copy. Keep `schema_version` and any generated IDs.
3. Save and close the editor. kvn checks the changes before applying them.

Editors with JSON language support can suggest fields and flag errors using
the temporary `$schema` reference. kvn removes that reference on save.

If validation fails, press `e` to return to the first error or `Esc` to
cancel. Independent changes merge automatically. See [Troubleshooting](troubleshooting.md#editor-changes-conflict)
if the same value changed twice.

## profiles.json

A file with one standalone profile might look like this. Replace the
example address and credentials with values from your provider.

```json
{
  "schema_version": 9,
  "profiles": [
    {
      "name": "Work",
      "protocol": "vless",
      "address": "vpn.example.com",
      "port": 443,
      "uuid": "83c71b15-77bc-44de-877c-c71601764172",
      "security": "tls"
    }
  ],
  "subscriptions": []
}
```

The profile's `id` identifies it inside kvn. The VLESS `uuid` authenticates
it to the server. kvn generates missing profile and subscription IDs.
`last_connected_profile` stores the last successful profile ID for auto-connect.

| Profile field | Meaning |
|---|---|
| `name`, `address`, `port` | Display name, server address and port (1–65535) |
| `protocol` | [Protocol](../README.md#supported-protocols) that determines the remaining fields |
| `subscription_id` | ID of the subscription that owns this profile, if any |
| `tags` | Optional list of labels |
| `share_link_params` | Extra parameters kept for export |

Protocol fields sit next to `protocol`. VLESS `security` and VMess
`stream_security` accept `tls`, `reality` or `none`. The last option
disables TLS. ECH and REALITY cannot both be enabled.

### Subscriptions

| Field | Meaning |
|---|---|
| `name`, `url` | Display name and subscription URL |
| `auto_update` | [Schedule](#update-schedules), off if omitted |
| `send_hwid` | Send [device identification](profiles.md#device-identification), off by default |
| `hwid` | Optional override for this subscription when `send_hwid` is enabled |
| `last_updated`, `next_auto_update`, `retry_state` | Update history and retry timing managed by kvn |

## settings.json

Edit the generated file in place. **Keep its `hwid`** even if you don't
send it to a provider. kvn requires it to preserve the installation's identity.

| Field | Fresh install | Purpose |
|---|---|---|
| `schema_version` | `2` | Managed by kvn |
| `tun_interface` | `kvn0` | Interface name starting with `kvn`, up to 15 ASCII letters, digits, hyphens or underscores |
| `auto_connect` | `false` | Connect the last successful profile at daemon startup |
| `kill_switch` | `false` | Mirrors the system unit at startup |
| `geo_routing.mode` | `global` | Active mode ID from `routing.json` |
| `geo_routing.auto_update` | `every_7d` | Rule-set update schedule |
| `hwid` | `lnx-` plus a UUID | Installation ID |
| `allow_insecure_http_subscriptions` | `false` | Permit unencrypted HTTP subscription URLs |
| `connectivity_probe.enabled` | `true` | Allow manual [latency tests](profiles.md#test-latency) |
| `connectivity_probe.url` | `https://connectivitycheck.gstatic.com/generate_204` | HTTP or HTTPS test endpoint |

An enabled probe needs a URL with a host, no credentials or fragment and
a maximum length of 2,048 bytes.

### Interface

| Field | Default | Values |
|---|---|---|
| `theme` | `tokyo-night`, or `omarchy` on Omarchy | A [palette slug](themes.md) or `omarchy` to follow the desktop |
| `icons` | `unicode`, or `nerd` on Omarchy | Unicode symbols or Nerd Font glyphs |

### Logging

| Field | Default | Values |
|---|---|---|
| `logs.level` | `info` | `trace`, `debug`, `info`, `warn`, `error` |
| `logs.show_pane` | `true` | Show logs in terminals at least 90 columns wide |
| `logs.line_retention.app` | `1000` | Lines kept in `app.log` |
| `logs.line_retention.singbox` | `100000` | Lines kept in `sing-box.log` |

Both limits must be at least 1,000 lines. A valid `RUST_LOG` overrides
`logs.level` for kvn alone. sing-box continues to use `logs.level`.

### Update schedules

Both subscriptions and rule-sets accept `off`, `every_1d`, `every_3d`
and `every_7d`. Imported subscriptions start daily and fresh rule-sets
start weekly. Omitting a schedule in JSON turns it off.

## routing.json

Start with the [Global template](../routing/global.json) for a complete
example. The active mode is selected in `settings.json`.

| Field | Contents |
|---|---|
| `schema_version` | `2` |
| `rule_sets` | Named sources of domain and IP lists |
| `modes` | Ordered [modes and rules](routing.md#rule-sets-and-modes), each with its own [DNS](dns.md#mode-fields) |
| `dns_presets` | Optional [custom presets](dns.md#custom-presets) shared by all modes |

## Validation and schema versions

Each file has its own required `schema_version`. kvn migrates supported
older files and rejects newer versions it cannot read. See [Upgrading](upgrading.md)
for changes between versions.

Invalid files stay on disk. New connections and reconnects are blocked
until you [repair the configuration](troubleshooting.md#invalid-configuration).
You can still disconnect an active tunnel.

## Runtime files

Paths below are relative to the indicated directory. `$XDG_STATE_HOME`
defaults to `~/.local/state`. kvn requires `$XDG_RUNTIME_DIR` and creates
its own private directory there (mode `0700`).

| Directory | Files | Purpose |
|---|---|---|
| `$XDG_CONFIG_HOME/kvn/` | `recovery/` | [Backups and unfinished edits](troubleshooting.md#restore-a-backup) |
| `$XDG_STATE_HOME/kvn/` | `geo/` | Downloaded lists and metadata |
| | `logs/app.log`, `logs/sing-box.log` | Application and tunnel logs |
| | `onboarding.json`, `support-prompt.json` | Tour progress and prompt schedule |
| | `sing-box-cache.db` | Fake-IP map |
| `$XDG_RUNTIME_DIR/kvn/` | `daemon.sock`, `daemon.lock` | IPC socket and daemon lock |
| | `state.json` | Status bars and crash recovery |
| | `sing-box.json`, `test-<uuid>.json` | Generated tunnel and test configs |
| | `<file>-edit-<pid>.json`, `<file>.schema.json` | Private copies and schemas for `profiles`, `settings` and `routing` |

Profile files, generated configs and recovery copies can contain credentials.
Keep them private.
