# System integration

This document describes every system or desktop change made by kvn, its
package, and its optional setup commands. Review it before running
commands with `sudo`.

## Package installation

The Arch package installs:

| Path | Mode | Purpose |
|------|------|---------|
| `/usr/bin/kvn` | `0755` | Application binary |
| `/usr/bin/kvn-tui` | symlink | Legacy command pointing to `kvn` |
| `/usr/lib/systemd/user/kvn.service` | `0644` | Per-user daemon service |
| `/usr/lib/systemd/user/kvn-tui.service` | symlink | Compatibility alias for `kvn.service` |
| `/var/lib/kvn/` | `0755` | Created by the install scriptlet; marks an earlier installation and holds the integration stamps |
| `/usr/lib/kvn/cores/sing-box` | symlink | Points to `<version>/sing-box` |
| `/usr/lib/kvn/cores/<version>/sing-box` | `0755` | Verified VPN executable |
| `/usr/lib/kvn/cores/<version>/libcronet.so` | `0644` | Library shipped with sing-box |
| `/usr/share/licenses/<package>/sing-box`, `sing-box-source` | `0644` | Upstream license notice and source link |
| `/usr/share/licenses/kvn/LICENSE` | `0644` | MIT license for the source package |
| `/usr/share/licenses/kvn-bin/LICENSE` | `0644` | MIT license for the binary package |
| `/usr/share/licenses/kvn-tui-bin/LICENSE` | `0644` | MIT license for the legacy binary package |

The install and upgrade scripts grant `cap_net_admin,cap_net_raw+ep` to the
bundled executable for TUN operation. The service stays disabled on a fresh
install. During an upgrade, pacman briefly holds the executable open for
writing, then the script sets its capabilities. If a connection starts during
this interval, kvn retries every 5 seconds for up to 15 seconds while the
binary is busy and up to 2 minutes while it lacks TUN permissions. This
applies to manual connections, reconnects after resume and auto-connect
at startup. Disconnecting stops the retries. If TUN setup still fails,
kvn suggests running `kvn doctor`.

Enable the daemon as your regular user:

```bash
systemctl --user enable --now kvn.service
```

Before removing the package, stop and disable the service:

```bash
systemctl --user disable --now kvn.service
```

Removing kvn removes its bundled executable and capabilities. An older
installation may have granted capabilities to `/usr/bin/sing-box`. If you
keep that separate package, check whether another client needs them before
revoking them with `sudo setcap -r /usr/bin/sing-box`.

## Polkit setup

```bash
sudo kvn setup --polkit
```

System integration setup and cleanup must be run through `sudo` from a
non-root user. Unprivileged invocations and commands run directly from a root
shell are rejected. Polkit and the kill switch may be handled together with
`--polkit --killswitch`.

The command:

- creates the dedicated system group `kvn-sing-box` and adds the invoking user if
  necessary;
- writes `/etc/polkit-1/rules.d/49-kvn-sing-box.rules` with mode `0644`;
- records the rule's SHA-256 in `/var/lib/kvn/integrations/polkit.sha256`
  (mode `0644`), because the polkit rules directory is not readable by
  regular users;
- leaves polkit to reload the changed rule automatically.

The rule grants every member of `kvn-sing-box` passwordless access to the following
actions only on interfaces whose names start with `kvn` (by default `kvn0`).
If systemd-resolved supplies no interface name, the rule grants no access
to these actions.

- `org.freedesktop.resolve1.set-dns-servers`
- `org.freedesktop.resolve1.set-domains`
- `org.freedesktop.resolve1.set-default-route`
- `org.freedesktop.resolve1.set-dns-over-tls`, which sing-box uses to turn
  off DNS-over-TLS on the tunnel interface during setup
- `org.freedesktop.resolve1.revert`, which sing-box uses when it stops to
  reset the tunnel interface's DNS settings

The group can also run `org.freedesktop.resolve1.flush-caches` without a
password. This clears the system-wide DNS cache after DNS or network changes.

Only trusted polkit callers such as systemd-resolved can supply an interface
name in an authorization check. For the five interface actions, `kvn doctor`
and auto-connect use the installed rule's SHA-256 stamp and the session's
active group membership. They check cache flushing directly with `pkcheck`
when polkit lists the action. For older or unrecorded rules they still
check each action without an interface name.

No NetworkManager actions are granted. This authorization is group-wide and is
not restricted to the kvn process. After being added to `kvn-sing-box`, reboot
to activate the `kvn-sing-box` group.

To remove the rule:

```bash
sudo kvn clean --polkit
```

Cleanup removes `kvn-sing-box` and its membership records. The kill switch keeps
its own group and permissions. If the daemon is running, it turns off
auto-connect immediately. Otherwise it does so on its next start.

If polkit denies access to DNS at startup, the daemon turns off auto-connect
before connecting. If the current rule is installed and the session is only
waiting for `kvn-sing-box` membership to take effect, the daemon skips that
connection attempt and keeps auto-connect enabled for the next boot.

## Kill switch setup

```bash
sudo kvn setup --killswitch
```

The command requires `nftables`, adds the invoking user to the dedicated
`kvn-killswitch` group when needed, and installs:

| Path | Owner / mode | Purpose |
|------|--------------|---------|
| `/etc/kvn/killswitch.nft` | `root`, `0644` | nftables ruleset |
| `/usr/lib/kvn/killswitch-helper.sh` | `root:root`, `0755` | Validating privileged helper |
| `/etc/systemd/system/kvn-killswitch.service` | `root`, `0644` | System kill-switch unit |
| `/etc/sudoers.d/kvn-killswitch` | `root:root`, `0440` | Restricted NOPASSWD rule |
| `/var/lib/kvn/integrations/killswitch-sudoers.sha256` | `root`, `0644` | SHA-256 of the installed sudoers rule |

The sudoers rule permits members of `kvn-killswitch` to invoke only the fixed helper
path without a password. The root-owned helper rejects unknown operations and
accepts only:

- `check` (read-only authorization/installation probe)
- `enable`
- `disable`

The nftables policy drops other input and output traffic while allowing
loopback, `kvn*`, private LAN ranges, DHCP, ICMP, and packets marked by
sing-box; input also admits replies on established connections, while output
does not, so direct connections opened before the kill switch stop. Forwarded
traffic is allowed only out through `kvn*` and back on established connections
from `kvn*`. kvn adds no temporary exceptions:
sing-box's connection to the VPN server and its DNS queries are marked.

Marked traffic includes the sing-box `direct` outbound. This is required for
Bypass/Only modes and means their direct destinations leave through the
physical network while the kill switch is active.

Toggling the kill switch with `Shift+K` runs `systemctl enable --now` or
`disable --now`; an enabled kill switch therefore loads again at boot.
Enabling fails with `reboot to activate the kvn-killswitch group` until the group
membership added by setup is active, and with a pointer to
`sudo kvn setup --killswitch` when the user is not in the group. When the
daemon starts, it sets `settings.kill_switch` to match whether the unit is
actually active, so a unit changed outside kvn is reflected in the TUI. Turning
it off from the keybinding is confirmed in a dialog first; the `Space c`
settings screen and `kvn disable --killswitch` apply without one.

### Remove the kill switch

Use the cleanup command, which stops the active unit before deleting any files:

```bash
sudo kvn clean --killswitch
```

If the active unit cannot be stopped, cleanup aborts before removing its files.
Cleanup removes `kvn-killswitch` and its membership records. The polkit rule
and `kvn-sing-box` remain intact. If the daemon is running, it turns off the kill
switch in kvn settings immediately. Otherwise it does so on its next start.

## Upgrading from kvn-tui

Arch reloads user managers after the package transaction. On its first start
the new daemon replaces the old package's `default.target.wants/kvn-tui.service`
link with one pointing directly to `/usr/lib/systemd/user/kvn.service`.
It leaves disabled autostart and custom links alone. No manual enable or reload
is needed. See [the upgrade guide](upgrading.md#v0400) for user data migration.

The package runs `kvn refresh` to migrate installed integrations. When only
one integration uses `kvn-tui`, kvn renames the group and keeps its members
and numeric ID. Polkit uses `kvn-sing-box` and the kill switch uses `kvn-killswitch`.

The sing-box DNS rule moves directly from `49-kvn-tui.rules` to
`49-kvn-sing-box.rules`. kvn installs the new rule before removing the old one.

When both use `kvn-tui`, kvn keeps the old ID for `kvn-killswitch` so running
processes retain access to the helper. It copies the members to `kvn-sing-box`
once. The old name disappears when kvn renames the group. Subsequent
refreshes leave the two membership lists independent.

During the split, kvn creates `/run/kvn-sing-box-reboot-required`. While this
marker exists and your session is waiting for membership in `kvn-sing-box`,
opening `kvn` shows **Reboot required**. Press `Enter` to run `systemctl reboot`.
If the request fails, the prompt stays open so you can retry. Press `Esc`
or `q` to exit without interrupting the running VPN. `Ctrl+C` stops the VPN
and daemon. The omakvn widget can still control a running daemon directly
while the prompt is open.

Restarting the daemon alone keeps the group list of the existing systemd
user manager. Connecting before the new group is active can trigger repeated
password prompts. Switching from `kvn-tui-bin` to `kvn-bin` in the same boot
repeats the package warning. A reboot or `sudo kvn clean --polkit` clears the marker.

A manual Cargo build does not run the package hooks. To migrate only the
integrations already installed, run the new binary from the repository root
after building it and reboot if prompted.

```bash
sudo ./target/release/kvn refresh --killswitch --polkit --if-outdated
```

With a manual installation in `/usr/local/bin`, use `sudo /usr/local/bin/kvn`
with the same arguments. Either `setup --polkit` or `setup --killswitch`
first migrates all legacy integrations that use the shared group. It then
installs or repairs the selected integration and adds the invoking user to
its group if needed.

If kvn reports a group conflict, resolve it and retry
`sudo kvn refresh --killswitch --polkit --if-outdated`.

The kill switch moves from `kvn-tui-killswitch.service` to
`kvn-killswitch.service`. Boot enablement and current activity transfer
independently. When protection is active, kvn starts the new unit and checks
the `inet kvn_killswitch` table before stopping the old unit and retiring
`inet kvn_tui_killswitch`. The package does not restart the VPN daemon.
If migration stops partway through, rerun the same refresh command. Until
it finishes, the new daemon checks both units and refuses to toggle a
partially migrated kill switch.

Upgrades keep `/usr/lib/kvn-tui/killswitch-helper.sh` as a compatibility
link to the new helper. On those installations the sudoers rule explicitly
allows both paths to the same helper. A running 0.39.0 daemon still checks for the old
group name **before** enabling protection. Open the updated `kvn` before
toggling the kill switch so the daemon picks up the new name. Cleanup removes
the link along with both generations of files.

## Outdated integrations

A package upgrade updates the installed system integrations itself, and so
does an installation that replaces an earlier one, such as the switch from
`kvn-tui-bin` to `kvn-bin`: the install script runs `kvn refresh --killswitch --polkit --if-outdated` as root, which
rewrites the polkit rule or the kill-switch files only when they are installed
and differ from the new release, records their stamps, and reloads an active
kill switch. These files belong to kvn, so changes made to them by hand are
overwritten, and a kill switch with any of its files present gets all of them
back; remove an integration with `kvn clean` instead. A polkit rule from before
kvn 0.28 grants the `network` group rather than `kvn-sing-box`, so replacing it
would take the access away; the upgrade leaves it alone, and `kvn doctor` keeps
suggesting `sudo kvn setup --polkit`. Integrations that are not installed stay
that way. After migration, refresh leaves group membership unchanged. The Omarchy integration lives
in each user's files and is not refreshed.

`kvn doctor` compares the installed kill-switch helper, ruleset, and unit with
the versions embedded in the current kvn binary, and compares the recorded
SHA-256 stamps with the embedded sudoers and polkit rules. Any difference is
reported as an error, for example when the upgrade could not update them;
rerun `sudo kvn setup --killswitch` or `sudo kvn setup --polkit` to update the
files. Installations made before stamps were introduced have no stamps and are
reported as outdated once. A polkit rule that grants the DNS actions without a
stamp is treated the same way. Cleanup removes the corresponding stamp.

## Omarchy setup

```bash
kvn setup --omarchy
```

Omarchy 4 or newer is required; the installer aborts on older releases, and
`kvn doctor` reports a warning when it finds an Omarchy 3 installation.

This command runs without sudo and changes only the current user's files.
Running it as root is rejected to prevent changes under `/root`. `--omarchy`
cannot be combined with `--polkit` or `--killswitch`; run user-level and
system-level commands separately. The optional keybinding toggles the omakvn
panel and falls back to launching the full TUI through `kvn.desktop`.
Running setup again updates an older managed keybinding and removes backups of
the old launcher. It also removes the old launcher once the bindings no longer
reference it. Update custom shortcuts that reference the old launcher separately.

### What the installer updates

- `~/.config/omarchy/plugins/yarikov.omakvn/` — a Git-managed checkout of the
  standalone [omakvn](https://github.com/yarikov/omakvn) Quickshell plugin.
  The widget connects to the daemon's Unix socket
  (`$XDG_RUNTIME_DIR/kvn/daemon.sock`, with `$XDG_RUNTIME_DIR/kvn-tui.sock` as a fallback) and exchanges NDJSON: snapshots in,
  semantic commands (`ConnectProfile`, `Disconnect`, `SetRoutingMode`,
  `SetKillSwitch`, `SetAutoConnect`) out. Running setup again updates the
  official Git checkout. If the path contains anything else, setup removes
  it before installing the official plugin. Each kvn release requires a
  minimum plugin version. When the installed plugin is older, the snapshot's
  `omakvn.state` is `outdated`. The TUI and `kvn doctor` prompt you to run
  `omarchy plugin update yarikov.omakvn`, or `kvn setup --omarchy` if the
  launcher files also need an update. Setup exits with an error
  if the shell plugin registry is unavailable or the install fails;
- `~/.config/omarchy/shell.json` — the `yarikov.omakvn` bar entry, inserted in
  the right section before `omarchy.bluetooth`, or before `omarchy.network`, or
  at its end. Setup replaces an older `kvn-tui` command module with this entry.
  `jq` must be installed;
- `~/.config/hypr/bindings.lua` and `~/.config/hypr/hyprland.lua` — optional
  launcher binding and removal of the legacy managed floating rule for
  `org.omarchy.kvn-tui`. Running `kvn setup --omarchy` again updates
  `-- kvn-tui keybinding` markers to `-- kvn keybinding` and keeps the
  selected shortcut. Setup and cleanup follow symlinks and edit their
  targets. Both commands warn and skip a config if
  they cannot read it or lack write access to the file or a directory needed
  for the edit. If the `~/.config/hypr` directory is itself an unresolvable
  symlink, both commands warn and skip editing and reloading Hyprland.
- `~/.local/share/applications/kvn.desktop` — Apps menu entry searchable by
  `kvn`, `kvn-tui`, `vpn`, `tui`, `terminal`, and `sing-box`. It opens or
  focuses the TUI using the window app ID `yarikov.kvn`. Setup backs up and
  removes the old `kvn-tui.desktop` entry and migrates its Dock pin in place.
- Omarchy 4.6 draws the kvn shield in the active theme's colors. Choose
  **Papercraft** or **Arcade** under **Appearance → Icons**. The kvn package
  installs the templates at `/usr/share/omarchy/icons/papercraft/kvn.svg.tpl`
  and `/usr/share/omarchy/icons/arcade/kvn.svg.tpl`.
  The kvn package installs the default SVG at
  `/usr/share/icons/hicolor/scalable/apps/kvn.svg` for **Original**, icon sets
  without a kvn template, and older Omarchy versions. For a manual installation,
  install `kvn.svg` from the release archive or `assets/icons/` in the source
  tree to `/usr/local/share/icons/hicolor/scalable/apps/kvn.svg`. For themed
  icons, copy `papercraft.svg.tpl` and `arcade.svg.tpl` to the corresponding
  directories under `~/.config/omarchy/icons/` as `kvn.svg.tpl`.

When `omarchy-shell` is running, the installer also triggers a plugin rescan
and an idempotent `omarchy bar put yarikov.omakvn` so the widget appears without a
re-login.

The selected shortcut is explicitly unbound before being assigned to kvn.
The suggested `Super + Ctrl + K` shortcut replaces the default Herdr binding.
Configuration changes are rolled back if setup fails or
Hyprland reports new configuration errors.

### Backups and removal

Changed configuration files receive timestamped backups such as:

```text
bindings.lua.bak.before-kvn.20260821143012
```

Setup keeps up to five backups per file, counting older
`.bak.before-kvn-tui` copies toward the same limit. After confirming the
active configuration no longer needs them, delete only the backups created by
kvn, including those left by earlier Omarchy 3 installations, with:

```bash
kvn clean --omarchy-backups
```

It does not touch the plugin, launcher, keybinding, or window rule.
Backup cleanup warns and leaves files in read-only directories.

To remove the whole integration, run without `sudo`:

```bash
kvn clean --omarchy
```

It removes the `yarikov.omakvn` plugin (through `omarchy plugin remove`, or
directly when no live Omarchy Shell answers and the directory is an omakvn
checkout), drops the kvn widget from `~/.config/omarchy/shell.json`, deletes the
`-- kvn keybinding` block from `~/.config/hypr/bindings.lua` and any managed
window rule from `~/.config/hypr/hyprland.lua`. Cleanup also recognizes the
old `-- kvn-tui` markers. It removes the legacy launcher, the Apps entries
and the legacy icon, then deletes the backups as `--omarchy-backups` does:

```text
~/.local/bin/omarchy-launch-kvn-tui
~/.local/share/applications/kvn.desktop
~/.local/share/applications/kvn-tui.desktop
~/.local/share/icons/hicolor/scalable/apps/kvn-tui.svg
```

A kvn shortcut added by hand outside those blocks is reported, not edited.

## Remove everything

To start over, or before uninstalling the package, remove everything kvn has
created with one command:

```bash
sudo kvn clean --all
```

It lists the files it is about to delete and asks for confirmation; `--yes`
skips the prompt. The command must be run through `sudo` from the account that
uses kvn, and it cannot be combined with the other `clean` options. In order,
it:

1. Stops that user's kvn daemon and its sing-box process. The
   `kvn.service` user unit stays enabled.
2. Removes the kill switch and then the polkit rule, exactly as
   `clean --killswitch` and `clean --polkit` do, including both integration
   groups and the `/var/lib/kvn` stamps.
3. Removes the Omarchy integration and its backups exactly as `clean --omarchy`
   does, running as that user so every edited file keeps its owner. The step,
   and its mention in the confirmation prompt, is skipped when no trace of the
   integration is found.
4. Permanently deletes the user's kvn files:

   ```text
   ~/.config/kvn/              profiles, settings, routing, recovery copies
   ~/.local/state/kvn/         logs, geo, first-run tour, support prompt, sing-box cache
   /run/user/$UID/kvn/         socket, lock, state.json, temporary configs and editor files
   ~/.config/kvn-tui/          remaining legacy files
   /run/user/$UID/kvn-tui/     legacy temporary files
   /run/user/$UID/kvn-tui.sock legacy daemon socket
   ```

Symbolic links are removed without following them. Because `sudo` resets the
environment, the default XDG locations above are used; a custom
`XDG_CONFIG_HOME` or `XDG_STATE_HOME` is not honored.

What is left is the package itself and the autostart link of the enabled
`kvn.service` user unit. If you keep the package, the daemon starts again at
your next login and creates a fresh initial configuration and its socket. To
uninstall, disable the service before removing the package:

```bash
systemctl --user disable --now kvn.service
sudo pacman -R kvn-bin   # or kvn, the package built from pkg/arch
```
