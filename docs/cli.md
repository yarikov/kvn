# Command-line interface

Running `kvn` without arguments opens the TUI and starts the daemon if needed.
If an upgrade requires a reboot to activate the new DNS group, the TUI shows
**Reboot required** before starting or replacing the daemon. Press `Enter` to
reboot the system, `Esc` or `q` to close the prompt, or `Ctrl+C` to stop the
VPN and daemon. The `--daemon` flag runs the persistent background process.
The other commands below run once and exit.

The package also installs the legacy `kvn-tui` name. It still works, but every
command run through it, except plain `kvn-tui`, `kvn-tui --daemon` and
`kvn-tui --waybar-status`, first prints a warning to stderr that the name will be
removed.

```bash
kvn --help              # list commands
kvn <command> --help    # options of one command
kvn --version
```

| Command | Purpose |
|---------|---------|
| [`kvn status`](#status) | Show the connection state |
| [`kvn connect`](#connect) | Connect to a profile |
| [`kvn disconnect`](#disconnect) | Disconnect or cancel a connection attempt |
| [`kvn reconnect`](#reconnect) | Restart the current connection |
| [`kvn toggle`](#toggle) | Connect the last profile, or disconnect |
| [`kvn enable` / `kvn disable`](#enable-and-disable) | Turn the kill switch on or off, or hide the support prompt |
| [`kvn doctor`](#doctor) | Check that kvn is ready to use |
| [`kvn config`](#config) | Reset or recover `profiles.json`, `settings.json` or `routing.json` |
| [`kvn setup`](#setup) | Install optional integrations |
| [`kvn refresh`](#refresh) | Update installed polkit and kill-switch files |
| [`kvn clean`](#clean) | Remove optional integrations or everything kvn created |
| [`kvn --waybar-status`](#--waybar-status) | Print status JSON for a Waybar module |
| [`kvn --daemon`](#--daemon) | Run the headless daemon |

## Connection control

These commands talk to the running daemon, the same one the TUI uses, so a
connection made from the command line is visible in the TUI and vice versa.
They fail when the daemon belongs to a different kvn version; restart it with
`systemctl --user restart kvn.service` or by opening the TUI.

`connect`, `reconnect`, and a `toggle` that connects return as soon as the
daemon has started the connection, before the tunnel is up; they print
`Connecting to <profile>…` (or `Reconnecting to <profile>…`). A zero exit status therefore does not mean the VPN
is connected, and `kvn connect Work && some-command` can run `some-command`
outside the tunnel. A script that needs the tunnel should wait for
[`kvn status`](#status) to report it:

```bash
kvn connect Work &&
  timeout 30 sh -c "until kvn status | grep -q '^Connected'; do sleep 1; done"
```

A connection that fails later is reported by `kvn status`, not by the command
that started it. While `routing.json` fails its checks, all three fail at once
with `Connection blocked: routing.json is invalid (fix it with Space r e): <problem>`; see
[Rule-sets and modes](configuration.md#rule-sets-and-modes).

### status

```bash
kvn status [--json]
```

Prints one line describing the connection:

```text
Connected to Work VPN (↑ 1.2 MiB/s · ↓ 3.4 MiB/s) [kill switch]
Connecting to Work VPN…
Disconnected
```

The transfer rates appear only while either of them is above zero, and
`[kill switch]` only while the kill switch is on. When the last action failed,
the line becomes `Disconnected — <message>` while kvn is disconnected. `--json`
prints the daemon's full state snapshot instead.
`status` never starts the daemon; it fails when the daemon is not running.

### connect

```bash
kvn connect <profile>
```

`<profile>` is matched in this order:

1. a profile UUID;
2. an exact profile name, ignoring case;
3. the start of exactly one profile name, ignoring case.

A query that matches several profiles, or none, is rejected with a message
naming the problem; use the UUID when two profiles share a name. The daemon is
started if it is not running.

### disconnect

```bash
kvn disconnect
```

Disconnects the active tunnel or cancels a connection in progress. It succeeds
without doing anything when the daemon is not running.

### reconnect

```bash
kvn reconnect
```

Restarts the active or in-progress connection with the same profile. It fails
when kvn is disconnected.

### toggle

```bash
kvn toggle
```

Disconnects (or cancels) when a connection is active or in progress; otherwise
connects to the last profile that connected successfully. The daemon is started
if it is not running. This is the command to bind to a key or a bar click.

When no profile has connected yet, it fails with
`no previous profile; run kvn connect <name> first`.

## enable and disable

```bash
kvn enable --killswitch
kvn disable --killswitch
kvn disable --support-prompt
```

`--killswitch` turns the kill switch on or off. When the daemon is running the
change goes through it and the setting is saved; otherwise only the kill-switch
unit is switched, and the daemon aligns `settings.kill_switch` with the unit on
its next start. Unlike
`Shift+K` in the TUI, disabling asks for no confirmation. The kill switch must
have been installed with [`sudo kvn setup --killswitch`](#setup) first; see
[Kill switch setup](system-integration.md#kill-switch-setup).

`--support-prompt` permanently hides the support prompt. It works whether or
not the daemon is running and cannot be combined with `--killswitch`.

## Diagnostics and upgrades

### doctor

```bash
kvn doctor
```

Runs a read-only check of sing-box, the configuration (`profiles.json`,
`settings.json`, `routing.json`, and a rule order that sends names past the VPN), the daemon, the clipboard, and the optional integrations, with a remediation hint for each
problem. It exits with a non-zero status when a
required check fails; warnings alone do not change the exit status.

The sing-box check shows the executable path and exact version. A mismatch
is a required failure and reports both expected and installed versions. The
capability check runs only after the version matches.

For [polkit DNS setup](system-integration.md#polkit-setup), the readiness
check uses the current rule's stamp and active `kvn-sing-box` membership for
`kvn*` interfaces. It checks system-wide cache flushing separately when
polkit lists that action.

The check reports any remaining `~/.config/kvn-tui/` directory and identifies
conflicting paths that prevent migration. It shows the reachable socket,
including `$XDG_RUNTIME_DIR/kvn-tui.sock` for an older daemon.

If old kill-switch files remain after an interrupted upgrade, `kvn doctor`
reports an incomplete migration. Retry with
`sudo kvn refresh --killswitch --polkit --if-outdated` before toggling the
kill switch.

When kvn is installed from the AUR package `kvn-tui-bin`, it warns that the
package is renamed to `kvn-bin` and gives the command to switch:
`yay -S kvn-bin`.

On Omarchy it also reports the version of the `yarikov.omakvn` bar plugin.
If the plugin is older than this kvn requires, the warning prompts you to run
`omarchy plugin update yarikov.omakvn`. If the launcher files also need an
update, it prompts you to run `kvn setup --omarchy`.

## config

```bash
kvn config reset
kvn config reset [--profiles] [--settings] [--hwid] [--routing <region>[,<region>…]] [--yes]
kvn config recover [--profiles <file>] [--settings <file>] [--routing <file>]
```

If the old configuration still needs to move, both commands stop before
writing. Open kvn once to complete [the migration](upgrading.md#v0400).

Both commands replace any of `~/.config/kvn/profiles.json`,
`~/.config/kvn/settings.json` and `~/.config/kvn/routing.json`, and
refuse to run while the daemon is running; stop it first with
`systemctl --user stop kvn.service`. A `profiles.json` from kvn 0.36 or
older is first split into `profiles.json` and `settings.json`, as the daemon
does on start, and the command says so; when that file is invalid, the command
prints why and that the settings it holds cannot be used. The previous file is archived under
`~/.config/kvn/recovery/` as `profiles.json.invalid-*`,
`settings.json.invalid-*` or `routing.json.invalid-*`, and the archive path is
printed. kvn keeps only the three newest archives of each file and deletes
older ones as new archives are created; copy an archive elsewhere if you need
to keep it.

- `reset` creates the chosen files as a fresh install does.
  - `--profiles` resets `profiles.json`: every profile and subscription.
    Settings stay.
  - `--settings` resets `settings.json`: theme, kill switch, routing
    mode, update schedules, and the HWID, so subscriptions that send it see a
    new device. DNS presets and per-mode choices stay in `routing.json`.
  - `--hwid` replaces only the HWID in `settings.json` with a new one and keeps
    every other setting; it is the fix kvn suggests when `settings.json` has
    no `hwid`. Subscriptions that send the HWID see a new device. On a
    `profiles.json` from kvn 0.36 or older without a HWID, it moves the
    settings to `settings.json` with the new HWID.
  - `--routing` resets `routing.json` to Global, Bypass for the listed
    countries — `ru`, `cn`, `ir`, or `global` for Global alone — and only the
    rule-sets those modes use, as a comma-separated list or a repeated flag. Custom DNS settings, modes, rules
    and rule-sets and the modes of other countries are removed, and a broken
    file is reset the same way. Steam and Telegram overrides from kvn 0.35 that
    have not moved into `routing.json` yet are dropped from `settings.json`.
    A country outside the list is an error.
  - Without a flag, `reset` asks which files to reset and, for
    `routing.json`, which countries to keep (a comma-separated list; an empty
    answer cancels). It needs a terminal for that; in a script, pass the flags.
  - Before it asks for confirmation, `reset` lists what goes, where the
    archives land and how to restore them. `--yes` skips the confirmation and
    requires `--profiles`, `--settings`, `--hwid` or `--routing`.
- `recover` installs a saved file — for example an archive or an editor copy
  that kvn preserved in the recovery directory — after checking that it loads
  and is valid: `--profiles <file>` as `profiles.json`, `--settings <file>` as
  `settings.json`, `--routing <file>` as `routing.json`, or several at once.
  A `profiles.json` saved by kvn 0.36 or older holds both parts: `--profiles`
  takes its profiles and subscriptions, `--settings` its settings, and the same
  file can be passed to both. Those copies are rotated the same way, three of
  each kind.

When the routing mode selected in `settings.json` is not in the resulting
`routing.json`, both commands switch it to Global, archive the previous
`settings.json` the same way, and say so; changing `routing.json` alone
therefore needs a `settings.json` that loads, and is refused otherwise.

## Integrations

What each integration installs and changes is described in
[System integration](system-integration.md).

### setup

```bash
kvn setup --omarchy
sudo kvn setup --polkit
sudo kvn setup --killswitch
sudo kvn setup --polkit --killswitch
```

| Option | Run as | Installs |
|--------|--------|----------|
| `--omarchy` | your user, without `sudo` | The Omarchy bar plugin, launcher, and optional keybinding ([details](system-integration.md#omarchy-setup)) |
| `--polkit` | `sudo` | Passwordless DNS management on `kvn*` interfaces and system-wide DNS cache flushing, needed for auto-connect ([details](system-integration.md#polkit-setup)) |
| `--killswitch` | `sudo` | The nftables kill switch ([details](system-integration.md#kill-switch-setup)) |

`--omarchy` changes only user files and is rejected under `sudo`, so it cannot
be combined with the other two. `--polkit` and `--killswitch` must be run
through `sudo` from the account that uses kvn.

`setup --omarchy` updates the official `yarikov.omakvn` checkout and replaces
other contents at the plugin's installation path.

### refresh

```bash
sudo kvn refresh --polkit
sudo kvn refresh --killswitch
sudo kvn refresh --killswitch --polkit --if-outdated
```

Rewrites the files of an installed integration with the versions in this kvn
release and reloads an active kill switch. The files belong to kvn: changes
made to them by hand are overwritten, and a kill switch with any of its files
present gets all of them back. A polkit rule installed before kvn 0.28, which
grants the `network` group, is left alone: rerun `sudo kvn setup --polkit` to
replace it. A missing integration stays uninstalled.

During the [system integration migration](system-integration.md#upgrading-from-kvn-tui),
`refresh` moves the members of `kvn-tui` to `kvn-sing-box` for polkit and
`kvn-killswitch` for the kill switch. Selecting either legacy integration
migrates both if they share the group. A migration failure stops the command so you can correct the
reported problem and retry. After migration, each integration refreshes
independently and the command reports all failures at the end.

| Option | Effect |
|--------|--------|
| `--polkit` | Refresh the polkit rule |
| `--killswitch` | Refresh the kill-switch ruleset, helper, unit, and sudoers rule |
| `--if-outdated` | Skip an integration whose files already match this release, and say nothing about one that is not installed |

The package runs `kvn refresh --killswitch --polkit --if-outdated` as root
after every upgrade and after an installation that replaces an earlier one,
such as the switch from `kvn-tui-bin` to `kvn-bin`, so installed integrations
follow the package without a manual step. Omarchy files belong to each user and
are not refreshed.

### clean

```bash
kvn clean --omarchy
kvn clean --omarchy-backups
sudo kvn clean --polkit
sudo kvn clean --killswitch
sudo kvn clean --polkit --killswitch
sudo kvn clean --all [--yes]
```

| Option | Run as | Removes |
|--------|--------|---------|
| `--omarchy` | your user | The whole Omarchy integration, backups included ([details](system-integration.md#backups-and-removal)) |
| `--omarchy-backups` | your user | Only the backups `setup --omarchy` created |
| `--polkit` | `sudo` | The polkit rule; auto-connect is turned off |
| `--killswitch` | `sudo` | The kill switch, after stopping it; the setting is turned off ([details](system-integration.md#remove-the-kill-switch)) |
| `--all` | `sudo` | Everything kvn created for you, profiles included ([details](system-integration.md#remove-everything)) |

Cleanup covers both the old and new system paths, including the compatibility
link for the kill-switch helper.

`--polkit` and `--killswitch` turn the matching setting off in the running
daemon, or on its next start when it is not running. `--all` stops the daemon,
lists what it is about to delete, and asks for confirmation; `--yes` skips the
prompt. `--all` and `--yes` cannot be combined with any other option.

## Integration flags

### --waybar-status

```bash
kvn --waybar-status
```

Prints one line of JSON for a Waybar `custom` module:

```json
{"text":"󰦝","tooltip":"Connected: Work VPN","class":"connected"}
```

`class` is `connected` or `disconnected`; the icons are Nerd Font glyphs. The
state is read from `$XDG_RUNTIME_DIR/kvn/state.json` without contacting the
daemon, so the command is cheap enough to poll; it never writes the file.

```jsonc
"custom/kvn": {
  "exec": "kvn --waybar-status",
  "return-type": "json",
  "interval": 5,
  "on-click": "kvn toggle"
}
```

### --daemon

```bash
kvn --daemon
```

Runs the headless daemon that owns sing-box, the configuration, and the
background services. It is normally started by `kvn.service`, or on demand
by `kvn`, `kvn connect`, and `kvn toggle`; run it by hand only in a custom
service, with `ExecStart` pointing at this command.

The package uses `/usr/lib/kvn/cores/sing-box`. An extracted release uses
`cores/sing-box` beside the kvn executable. Both ignore `SING_BOX_PATH` and
`PATH` when locating sing-box. A development Cargo build uses the installed
core by default and accepts an explicit executable path in `SING_BOX_PATH`.
All builds require the exact [pinned version](../cores.toml) for
connections and profile tests.
