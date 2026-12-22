# System integration

The Arch package installs kvn and its VPN core. Optional setup commands
grant permissions or change your desktop. Run them from the account that
uses kvn.

| Feature | Setup | Remove |
|---|---|---|
| [Passwordless DNS](#polkit-setup) | `sudo kvn setup --polkit` | `sudo kvn clean --polkit` |
| [Kill switch](#kill-switch-setup) | `sudo kvn setup --killswitch` | `sudo kvn clean --killswitch` |
| [Omarchy](#omarchy-setup) | `kvn setup --omarchy` | `kvn clean --omarchy` |

For both system integrations, use `sudo kvn setup --polkit --killswitch`.
**Reboot once after setup** to activate new group memberships. Run
`kvn doctor` to check them.

## Package installation

The package installs `kvn.service`, a systemd user service that starts the
daemon on login when enabled. The [AUR installation instructions](../README.md#aur)
already include the command to enable it.

<details>
<summary>Files installed by the Arch package</summary>

| Path | Mode | Purpose |
|---|---|---|
| `/usr/bin/kvn` | `0755` | CLI, TUI and daemon |
| `/usr/lib/systemd/user/kvn.service` | `0644` | User service |
| `/usr/lib/kvn/cores/sing-box` | symlink | Selects the bundled version |
| `/usr/lib/kvn/cores/<version>/sing-box` | `0755` | VPN core with `cap_net_admin,cap_net_raw+ep` for TUN |
| `/usr/lib/kvn/cores/<version>/libcronet.so` | `0644` | Library for sing-box |
| `/usr/share/licenses/<package>/` | files `0644` | `LICENSE`, `sing-box` and `sing-box-source` |
| `/usr/share/icons/hicolor/scalable/apps/kvn.svg` | `0644` | Application icon |
| `/usr/share/kvn/icons/{papercraft,arcade}.svg.tpl` | `0644` | Icon templates updated by pacman |
| `/usr/share/omarchy/icons/{papercraft,arcade}/kvn.svg.tpl` | symlink | Themed icons on Omarchy only |
| `/var/lib/kvn/` | `0755` | Installation state and integration checksums |

On installation and upgrade, kvn checks for `/usr/bin/omarchy` and links
the templates into existing Papercraft and Arcade icon sets. It leaves
custom icons in place. Removing the package removes only its own links.

</details>

## Polkit setup

Install [polkit](../README.md#polkit-setup-optional) for auto-connect and
reconnect without password prompts. After setup and reboot, press `Shift+A`
to enable auto-connect.

Setup adds your account to `kvn-sing-box` and installs
`/etc/polkit-1/rules.d/49-kvn-sing-box.rules` (`0644`). The permissions
apply to **every process running as a group member**.

- On `kvn*` interfaces, members can change DNS servers, domains, the
  default DNS route and DNS-over-TLS, and revert those changes.
- Members can flush the **system-wide** DNS cache.
- The [rule](../contrib/49-kvn-sing-box.rules) grants no NetworkManager access.

The checksum lives in `/var/lib/kvn/integrations/polkit.sha256` (`0644`).
`sudo kvn clean --polkit` removes the rule, checksum and group for all
members. kvn turns off auto-connect immediately or at its next start.

## Kill switch setup

Install [nftables and the kill switch](../README.md#kill-switch-setup-optional),
then reboot. Press `Shift+K` to enable the firewall now and at boot.
It stays active after you close kvn or disconnect.

> [!IMPORTANT]
> To restore normal internet access when kvn cannot start, run
> `kvn disable --killswitch`. This disables protection immediately.
> See [what the firewall allows](privacy.md#kill-switch) before enabling it.

Setup adds your account to `kvn-killswitch`. Members can run the
root-owned helper without a password for `check`, `enable` and `disable`.
This changes firewall protection for the whole machine.

| Root-owned file | Mode | Purpose |
|---|---|---|
| `/etc/kvn/killswitch.nft` | `0644` | Firewall rules |
| `/usr/lib/kvn/killswitch-helper.sh` | `0755` | Validates and executes requests |
| `/etc/systemd/system/kvn-killswitch.service` | `0644` | System unit |
| `/etc/sudoers.d/kvn-killswitch` | `0440` | Passwordless access to the helper |
| `/var/lib/kvn/integrations/killswitch-sudoers.sha256` | `0644` | Sudoers checksum |

### Remove the kill switch

`sudo kvn clean --killswitch` stops the unit before deleting its files
and group. If the unit cannot stop, cleanup aborts. Polkit remains installed.

## Outdated integrations

Package upgrades [refresh installed integrations](cli.md#refresh).
Local edits to managed files are overwritten. Removing individual files
can cause them to be recreated on the next refresh. Use `kvn clean` to
uninstall an integration.

If `kvn doctor` still reports outdated files, repeat the relevant setup
command. For a failed migration, see [Upgrading](upgrading.md#recovering-from-a-failed-upgrade).

## Omarchy setup

Run `kvn setup --omarchy` as your user on Omarchy 4 or later. Setup
requires `jq`, a working Shell plugin registry and network access to GitHub.

> [!WARNING]
> Setup updates the official [omakvn](https://github.com/yarikov/omakvn)
> checkout and replaces other contents in its installation directory.
> Choosing a shortcut unbinds its previous action. The suggested
> `Super+Ctrl+K` replaces the default Herdr binding.

### What the installer updates

| Path under your home directory | Change |
|---|---|
| `.config/omarchy/plugins/yarikov.omakvn/` | Install or update the bar plugin |
| `.config/omarchy/shell.json` | Add the widget to the right section of the bar |
| `.config/hypr/bindings.lua` | Optionally bind a key to toggle the plugin panel or open the TUI |
| `.config/hypr/hyprland.lua` | Remove a managed floating window rule if present |
| `.local/share/applications/kvn.desktop` | Add an Apps entry that opens or focuses kvn |

Setup and cleanup follow Hyprland config symlinks and edit the targets.
They warn when a file cannot be edited. Setup rolls back configuration
changes on failure or new Hyprland configuration errors.

With Omarchy Shell running, setup requests a plugin rescan. On Omarchy 4.6,
select **Papercraft** or **Arcade** under **Appearance › Icons** for a
themed shield.

### Backups and removal

Setup keeps up to five timestamped backups per changed file, such as
`bindings.lua.bak.before-kvn.20260821143012`.

- After checking the widget and shortcut, run `kvn clean --omarchy-backups`
  to remove just the backups.
- Run `kvn clean --omarchy` to remove the plugin, widget, managed shortcut,
  window rule, Apps entry and backups. kvn reports hand-written bindings
  and leaves them in place.

## Remove everything

> [!WARNING]
> `sudo kvn clean --all` permanently deletes profiles, settings, routing
> rules and recovery copies. Back up anything you want to keep first.
> Removing system integrations affects other users too.

Run it from the account you want to clean. Review the removal list before
confirming. kvn stops that user's daemon and sing-box, removes the system
and desktop integrations, then deletes the user's data.

| Default location | Data removed |
|---|---|
| `~/.config/kvn/` | Profiles, settings, routing and backups |
| `~/.local/state/kvn/` | Logs, rule-sets, tour, prompt and cache |
| `/run/user/$UID/kvn/` | Socket, lock, state and temporary files |

Cleanup uses the default locations even if you set custom XDG directories.
It removes data symlinks without following them.

The package and service autostart setting remain. To uninstall after cleanup,
disable the user service and remove the installed package. Substitute `kvn`
for `kvn-bin` if you built the source package.

```bash
systemctl --user disable --now kvn.service
sudo pacman -R kvn-bin
```
