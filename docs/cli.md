# Command-line interface

Run `kvn` to open the TUI and start the daemon if needed.
Use `kvn --help` for the command list, `kvn <command> --help` for
options and `kvn --version` for the installed version.

[Connection](#connection-control) · [Kill switch](#enable-and-disable) · [Diagnostics](#doctor) · [Configuration](#config) · [Integrations](#integrations) · [Waybar](#--waybar-status) · [Daemon](#--daemon)

## Connection control

The CLI and TUI control the same daemon. If their versions differ, follow
[Upgrading](upgrading.md) before running connection commands.

| Command | Effect |
|---|---|
| `kvn status` | Show the current state. Fails if the daemon is stopped. |
| `kvn status --json` | Print the full daemon snapshot, including private profile data |
| `kvn connect "Work VPN"` | Start the daemon if needed and connect to a profile |
| `kvn disconnect` | Disconnect or cancel a pending connection. Succeeds if already stopped. |
| `kvn reconnect` | Restart the current or pending connection. Fails if disconnected. |
| `kvn toggle` | Disconnect or cancel, otherwise start the daemon if needed and connect the last successful profile |

`connect` accepts a profile UUID, an exact name or a unique name prefix,
in that order. Names ignore case. Use the UUID to distinguish duplicate
names. Connect once before using `toggle`.

### Wait for a connection

**A successful exit from `connect` means the daemon accepted the request.**
The tunnel can still be starting or fail later. The same applies to
`reconnect` and a `toggle` that connects.

In a script, wait for `kvn status` before continuing.

```bash
kvn connect "Work VPN" &&
  timeout 30 sh -c "until kvn status | grep -q '^Connected to '; do sleep 1; done"
```

The wait exits unsuccessfully after 30 seconds. Check the last status
for an error. A connected state still respects [direct routes](routing.md).

```text
Connecting to Work VPN…
Connected to Work VPN (↑ 1.2 MiB/s · ↓ 3.4 MiB/s) [kill switch]
Disconnected
```

Rates appear during traffic. The kill switch label appears when enabled.
A failed attempt can add an error message to `Disconnected`.

## Enable and disable

| Command | Effect |
|---|---|
| `kvn enable --killswitch` | Enable the installed firewall now and at boot |
| `kvn disable --killswitch` | Restore normal network access without confirmation |
| `kvn disable --support-prompt` | Permanently hide the support prompt |

All three commands work with the daemon stopped. The kill switch requires
[setup](system-integration.md#kill-switch-setup). On startup the daemon
reads the system unit's actual state. Use `--support-prompt` separately.

## Doctor

`kvn doctor` checks the core version and permissions, config files, routing,
daemon, clipboard and optional integrations. It makes no changes. Required
failures produce a nonzero exit status. Warnings alone leave it at zero.

See [Troubleshooting](troubleshooting.md) for fixes.

## Config

Stop the daemon first with `systemctl --user stop kvn.service` or `Ctrl+C`
in the TUI. **This disconnects the VPN.** Both commands archive replaced
files in [recovery/](troubleshooting.md#restore-a-backup).

### Reset

```text
kvn config reset [--profiles] [--settings] [--hwid] [--routing <region>[,<region>…]] [--yes]
```

With no options, `kvn config reset` asks what to replace in an interactive
terminal. For scripts, name the targets. `--yes` skips confirmation and
requires at least one target.

| Target | What changes |
|---|---|
| `--profiles` | Removes all profiles, subscriptions and the last connection |
| `--settings` | Resets app settings including the installation HWID. DNS presets stay in `routing.json`. |
| `--hwid` | Generates a new installation ID and keeps other settings |
| `--routing ru,cn` | Rebuilds routing with Global and the listed Bypass modes. Removes custom rules, lists, DNS and other modes. |

Choose one or more of `ru`, `cn` and `ir`, or use `global` for Global alone.
You can repeat `--routing`.
A new HWID can count as a new device for subscriptions that send it.

### Recover

```text
kvn config recover [--profiles <file>] [--settings <file>] [--routing <file>]
```

Supply at least one saved file. kvn validates each file before installing
it. You can [restore several files together](troubleshooting.md#restore-a-backup).

Both reset and recovery switch to Global if the selected mode no longer
exists. This can also archive and update `settings.json`. Changing routing
alone requires valid settings.

Restart the service with `systemctl --user start kvn.service` or open `kvn`.

## Integrations

Run desktop commands as your user. For system changes, use `sudo` from
that account. You can combine `--polkit` and `--killswitch` in one command.

### Setup

| Command | Installs |
|---|---|
| `kvn setup --omarchy` | [Bar plugin, launcher and optional shortcut](system-integration.md#omarchy-setup) |
| `sudo kvn setup --polkit` | [Passwordless DNS management](system-integration.md#polkit-setup) |
| `sudo kvn setup --killswitch` | [Firewall rules, helper and unit](system-integration.md#kill-switch-setup) |

### Refresh

```bash
sudo kvn refresh --polkit --killswitch --if-outdated
```

Select one or both system integrations. Refresh overwrites managed files
and reloads an active kill switch. Missing integrations stay uninstalled.
`--if-outdated` skips matching installations. Package upgrades run this
automatically. Omarchy files are maintained separately.

### Clean

| Command | Removes |
|---|---|
| `kvn clean --omarchy-backups` | Installer backups only |
| `kvn clean --omarchy` | Omarchy integration and its backups |
| `sudo kvn clean --polkit` | Polkit rule and group, turning off auto-connect |
| `sudo kvn clean --killswitch` | Kill switch and group after stopping the unit |
| `sudo kvn clean --all` | [All integrations and user data](system-integration.md#remove-everything), including profiles and backups |

Use `--all` alone or with `--yes` to skip the deletion prompt.

## --waybar-status

`kvn --waybar-status` reads `$XDG_RUNTIME_DIR/kvn/state.json` without
contacting the daemon. It prints one line of JSON with `text` (a Nerd Font
icon), `tooltip` and `class` (`connected` or `disconnected`).

Add the following module to your Waybar configuration.

```json
{
  "custom/kvn": {
    "exec": "kvn --waybar-status",
    "return-type": "json",
    "interval": 5,
    "on-click": "kvn toggle"
  }
}
```

## --daemon

`kvn --daemon` runs the background process that manages sing-box.
The package uses this command in [kvn.service](../contrib/kvn.service).
For custom services, use the absolute path to the executable.

See [Architecture](architecture.md#sing-box-lifecycle) for core selection
and version checks.
