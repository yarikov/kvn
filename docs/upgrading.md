# Upgrading kvn

Upgrade `kvn` through your usual package manager:

```bash
yay -Syu
```

> [!IMPORTANT]
> If the package asks you to reboot, save your work first. In the
> **Reboot required** dialog, press `Enter` to reboot the system or
> `Esc` or `q` to exit and keep the current VPN running. `Ctrl+C` stops the
> VPN and daemon.
> This also applies when switching AUR packages from `kvn-tui-bin` to
> `kvn-bin`. Restarting the daemon alone leaves the new DNS group inactive
> and reconnecting can trigger repeated password prompts.

A running daemon keeps the previous version until it restarts. Opening `kvn`
restarts it and reconnects the current profile; without the TUI, restart it
yourself:

```bash
systemctl --user restart kvn.service
```

Until then, `kvn connect`, `kvn toggle` and the other one-shot commands refuse
to talk to the outdated daemon. Run `kvn doctor` if an upgrade needs
attention.

## Bundled sing-box

Each kvn release supports one sing-box version. Upgrade or roll back the
whole package. If the running daemon sees a different version on its next
connection attempt, restart it as described above. For manual installations,
replace the whole [release archive](../README.md#release-archive) and reapply
its capabilities.

## DNS moves to routing modes

Open **Settings › Routing** with `Space r` to change DNS and Fake-IP for
each mode. The separate DNS shortcut and status indicator are gone.
On upgrade, kvn assigns your previous preset to Proxy, Direct and Bootstrap
in every existing mode. Changing one choice leaves the other two intact.

Existing Only modes and the active selection are preserved. Fresh installs
and routing resets offer Global and each selected country's Bypass mode.
In Only, public Proxy DNS now normally goes through the VPN. When rules
overlap, the first matching domain route selects the DNS role before the
chosen preset's rules run. Review [DNS paths and exceptions](privacy.md#dns)
if you use Only or custom DNS rules.

kvn saves the original files in `~/.config/kvn/recovery/`. To restore
pre-migration DNS and routes together, pass both matching backups to
[`kvn config recover`](cli.md#config) with `--settings` and `--routing`.
After migration, DNS lives in `routing.json` and is restored with `--routing`.

## v0.40.0

After the package update, follow any reboot notice. On its first start the
daemon moves profiles, settings, routing and recovery copies from
`~/.config/kvn-tui/` to `~/.config/kvn/`. Logs and downloaded geo rule-sets
move to `$XDG_STATE_HOME/kvn/` (normally `~/.local/state/kvn/`). Temporary
files and `daemon.sock` now live under `$XDG_RUNTIME_DIR/kvn/`. Each connection
generates a fresh `$XDG_RUNTIME_DIR/kvn/sing-box.json`.

The daemon renames `$XDG_STATE_HOME/kvn/singbox-cache.db` to
`$XDG_STATE_HOME/kvn/sing-box-cache.db` to preserve the fake-IP map.
If both files exist, it leaves both in place and uses `sing-box-cache.db`.

If autostart was enabled through the old package, the daemon switches the
link to `kvn.service`. No manual migration, enable or reload is needed.
Clients can still reach a running daemon through `$XDG_RUNTIME_DIR/kvn-tui.sock`.
On Omarchy, omakvn 1.3.0 already supports both socket paths and service names.
Update an older plugin before upgrading kvn.

The old socket fallback, `kvn-tui.service` alias, command, package and release
archives remain supported for three months from the publication of 0.40.0.
They are scheduled for removal in 1.0.0.

An empty configuration directory or files with different names are safe.
The daemon keeps the original access restrictions when merging directories.
If a configuration file exists in both locations, the daemon stops before
loading profiles. Run `kvn doctor` to see the paths. Back up both copies,
move one outside the two directories and start kvn again. The daemon only
uses a recognized legacy `~/.config/kvn-tui/state.json` for crash recovery.
It leaves an existing `~/.config/kvn/state.json` alone.

If `~/.config/kvn-tui/profiles.json` is an absolute symlink to
`~/.config/kvn-tui/work.json`, the daemon makes the link relative before
moving both files. This applies to links at the top level of the configuration
directory whose targets move with them. External links stay unchanged.

If `~/.config/kvn-tui` is a symlink to your dotfiles, the daemon renames
the link to `~/.config/kvn` and copies logs and geo files without moving
the originals out of your dotfiles. A broken link or an occupied destination
for the link requires manual resolution.

The daemon merges `logs/` and `geo/` file by file, including across
filesystems. When a name is taken, it keeps both copies and uses the one
already in the state directory. A failed transfer leaves the source in place
and does not prevent other files from moving. Missing rule-sets are
downloaded again.

The package now supplies its own sing-box. Pacman removes the old capability
hook. The upgrade leaves the system copy and any capabilities previously set
on it alone. After restarting kvn, you can remove the system package if no
other application needs it. Packaged builds ignore `SING_BOX_PATH`.

The package moves existing members of `kvn-tui` to a separate group for
each installed integration. Polkit uses `kvn-sing-box` for DNS management and the
kill switch uses `kvn-killswitch`. If both are installed, the kill switch keeps
the old group ID. Reboot once to activate the new DNS group in your session.
If only one integration is installed, it keeps the old group ID.

The kill switch keeps its current state and its boot setting. You can leave
the VPN connected during the upgrade. If the new DNS group is pending,
opening `kvn` shows **Reboot required**. Press `Enter` to reboot the system
or `Esc` to close the dialog without restarting the daemon. `Ctrl+C` stops
the VPN and daemon.
Otherwise, open the updated TUI before toggling
the kill switch because the old daemon checks the previous group name.

For a manual Cargo installation, [refresh the installed integrations](system-integration.md#upgrading-from-kvn-tui)
with the new binary before opening `kvn`.

If the package reports a migration failure, run `kvn doctor` and follow
[the recovery instructions](system-integration.md#upgrading-from-kvn-tui).
The pre-0.28 polkit rule for `network` remains in place. To replace that
rule, run `sudo kvn setup --polkit` and reboot if prompted.

## v0.37.0

Settings move out of `profiles.json` into a new file,
`~/.config/kvn-tui/settings.json`. The first start after the upgrade moves
them: the old `profiles.json` is kept in `~/.config/kvn-tui/recovery/` as
`profiles.json.before-migration-*`, `settings.json` is written first, and only
then is `profiles.json` rewritten with profiles and subscriptions alone, so an
interrupted upgrade repeats the move instead of losing settings. Nothing needs
to be done by hand. See [Configuration](configuration.md).

kvn 0.36 and older cannot read the new `profiles.json`: started after the
upgrade, they report it as newer than they support. To go back, restore the
preserved copy with the daemon stopped:
`kvn config recover --profiles <file>` on the new version, or copy the file
over `profiles.json` before starting the old one.

`e` in the Profiles list now opens only `profiles.json`. Settings, custom DNS
presets among them, are edited with `e` on a Settings page (`Space`,
`Space c`, `Space d`, `Space i`), which opens `settings.json`.

`settings.json` must keep its `hwid`: a file without it is refused, and
`kvn config reset --hwid` creates a new one. A `profiles.json` without
`schema_version` is refused too.

`kvn config reset --profiles` now resets only profiles and subscriptions; the
new `--settings` resets the settings, and `kvn config recover --settings
<file>` restores them. A `profiles.json` from kvn 0.36 or older can be passed
to both `--profiles` and `--settings`. See [CLI](cli.md#config).

## v0.36.0

Rule-sets and routing modes move to a new file,
`~/.config/kvn-tui/routing.json`, which kvn creates the first time it starts.
See [Rule-sets and modes](configuration.md#rule-sets-and-modes).

The region is no longer a setting. `profiles.json` keeps the selected mode as
`geo_routing.mode` — the mode you used in your current region — and
`routing.json` gets the modes of every region you have used. **Settings ›
Routing** (`Space r`) has a Mode row, which lists every mode of the file, and
below it the rules of the mode it shows.

Steam and Telegram overrides become rules of every mode in that file, with the
same route and the same rule-set sources, so the files already downloaded are
kept and both services are routed as before. The `service_routes` setting
leaves `profiles.json`; an older kvn started afterwards routes Steam and
Telegram by the mode, like any other traffic. If `routing.json` cannot be read,
kvn reports it and moves the overrides the next time the daemon starts after
the file is fixed (`systemctl --user restart kvn.service`).

To keep only the modes of one country — for example, Global and the RU modes
after `routing.json` received the modes of every region you have used — reset
the file with the daemon stopped:

```bash
systemctl --user stop kvn.service \
  && kvn config reset --routing ru \
  && systemctl --user start kvn.service
```

The reset rebuilds `routing.json` as a fresh install creates it, so it
**removes the Steam and Telegram rules and rule-sets**, together with your own
modes, rules and rule-sets and the modes of other countries. Overrides that
have not moved into `routing.json` yet are dropped from `profiles.json` too, so
they do not come back. A selected mode of another country switches to Global.
The previous file is archived in `~/.config/kvn-tui/recovery/`, and
`kvn config recover --routing <file>` brings it back. To route Steam or Telegram
again afterwards, add their rule-sets and rules to `routing.json` (`Space r e`).
`kvn config reset` and `kvn config recover` now take `--profiles` and
`--routing`; see [CLI](cli.md#config).

`/usr/bin/kvn` is now the program itself and `/usr/bin/kvn-tui` a symlink to
it, so scripts that call either name keep working. The package built from
`pkg/arch` is now called `kvn`: on its first install pacman offers to remove
`kvn-tui`, which keeps your configuration and the daemon autostart. Log
targets are now named `kvn::…`, so a `RUST_LOG` filter written for `kvn_tui`
no longer matches; rename it to `kvn`.

Subscription requests now carry `User-Agent: kvn/<version>` instead of
`kvn-tui/<version>`. If your provider allows apps by their `User-Agent` and
answers `403` after the upgrade, ask it to allow `kvn`.

With the Omarchy integration, kvn now requires omakvn 1.1.0 or later. An
older plugin gets a toast in the TUI and a warning in `kvn doctor`; kvn does
not update the plugin itself, so update it after upgrading:

```bash
omarchy plugin update yarikov.omakvn
```

## v0.35.0

The AUR package is renamed from `kvn-tui-bin` to `kvn-bin`. `kvn-tui-bin` still
receives updates for a while, but will be retired; switch now:

```bash
yay -S kvn-bin
```

Confirm the removal of `kvn-tui-bin` when asked. The new package installs the
same files, so profiles, settings and the daemon autostart are kept.

The shortcuts that have shown a deprecation notice since v0.30.0–v0.32.0 are
removed:

| Removed | Use instead |
|---------|-------------|
| `h` / `l`, `←` / `→` to switch panes | `Ctrl+h` / `Ctrl+←`, `Ctrl+l` / `Ctrl+→` |
| `m`, `o`, `S` | `Space r` (Settings › Routing) |
| `D` | `Space d` (Settings › DNS) |
| `C` | `Space i` (Settings › Interface) |
| `a` | `Shift+A` |

The configuration moves to schema v7. kvn converts it automatically the first
time it loads it and keeps the previous file in `~/.config/kvn-tui/recovery/`:

- The DNS strategy setting is removed from `dns` and from Settings › DNS. kvn
  always answers IPv6 address lookups with no addresses, as `ipv4_only` did,
  because the tunnel carries IPv4 only.

An older kvn cannot read a v7 configuration.

The polkit rule also allows `org.freedesktop.resolve1.revert`, which sing-box
uses to reset the tunnel's DNS settings when it stops. From this release on,
the package upgrade updates an installed polkit rule and kill switch itself;
there is nothing to rerun.

The status file for bars moves to `$XDG_RUNTIME_DIR/kvn/state.json`; the
daemon removes the old `~/.config/kvn-tui/state.json` when it starts. Scripts
that read the file directly need the new path; `kvn --waybar-status` follows it
on its own. `kvn status` no longer writes `last error: <message>` to stderr.

## v0.34.0

The configuration moves to schema v6. kvn converts it automatically the first
time it loads it and keeps the previous file in `~/.config/kvn-tui/recovery/`:

- DNS servers become **presets**. Servers that match a built-in preset select
  it; anything else becomes a custom preset named `custom`. The former
  top-level `dns.servers`, `dns.rules` and `dns.final_server` fields are
  reported as errors from then on. See [DNS](configuration.md#dns).
- The DNS strategies `prefer_ipv6` and `ipv6_only` become `prefer_ipv4` and
  `ipv4_only`, because the tunnel carries IPv4 only.
- VLESS profiles keep their transport in a `transport` block, like VMess and
  Trojan. The former `transport_type` and `transport_service_name` fields are
  reported as errors from then on.
- WebSocket early data written in a profile's path (`/ws?ed=2048`) moves out
  of the path, so sing-box sends it as early data, as it does for newly
  imported links.

An older kvn cannot read a v6 configuration. The sing-box cache now lives in
`~/.local/state/kvn/singbox-cache.db`; a `cache.db` that earlier versions left
in the daemon's working directory (your home directory under the systemd unit)
is no longer used and can be deleted.

If the kill switch is installed, refresh it after upgrading:

```bash
sudo kvn setup --killswitch
```

The new rules stop direct connections that were open before the kill switch
came on, and keep kvn's IPv6 fake-IP addresses (`fc00::/18`) from leaving
outside the tunnel. Until you run the command, the installed rules keep the
previous exceptions and `kvn doctor` reports the kill switch as outdated. An
active kill switch is updated in place, without a moment of lost protection.

## v0.29.0

- The command is now `kvn`. The legacy `kvn-tui` name still works but prints a
  deprecation warning for every command except plain `kvn-tui`,
  `kvn-tui --daemon` and `kvn-tui --waybar-status`; update scripts and
  keybindings.
- `settings.tun_interface` must start with `kvn`. A configuration with any
  other name, including the `tun` prefix that v0.28.0 still accepted, is
  rejected: set it to `kvn0` or another `kvn` name.

## v0.28.0

Users upgrading from v0.27.1 or earlier must refresh existing polkit and
kill-switch installations and apply the steps described in the
[v0.28.0 migration guide](migrations/v0.28.0.md).

## v0.27.0 on Omarchy 4

Follow the [v0.27.0 migration guide](migrations/v0.27.0.md) to install the
standalone `yarikov.omakvn` bar plugin.

## v0.22.0 on Omarchy

Follow the [v0.22.0 migration guide](migrations/v0.22.0.md) to refresh the
Omarchy desktop integration. Omarchy 3 is no longer supported since v0.32.0.

## v0.20.0

Follow the [v0.20.0 migration guide](migrations/v0.20.0.md) to move daemon
startup from Hyprland autostart to the systemd user service.
