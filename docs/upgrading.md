# Upgrading kvn

## Update the package

1. Back up your configuration directory, normally `~/.config/kvn/` or
   `~/.config/kvn-tui/` before v0.40.0. Keep the copy outside both directories.
2. Update through your package manager, for example `yay -Syu`.
3. Follow any reboot notice. Otherwise open `kvn` to replace the running
   daemon. Expect a brief interruption while it reconnects the active profile.
4. Run `kvn doctor` to check the installation.

Without the TUI, restart the user service with
`systemctl --user restart kvn.service`. Connection commands refuse a
daemon from a different version until it restarts.

### When a reboot is required

Save your work. In **Reboot required**, press `Enter` to reboot, or
`Esc` / `q` to exit and keep the current VPN running. `Ctrl+C` stops the
daemon and the VPN. Restarting the daemon alone can leave new group
memberships inactive and cause repeated password prompts.

### Bundled sing-box

Each release requires one [specific sing-box version](../cores.toml).
Upgrade or roll back the whole package. For a [manual installation](release-archive.md),
replace the binaries together and reapply the file capabilities.

## DNS moves to routing modes

Press `Space r` for DNS and Fake-IP. The separate DNS page and `Space d`
shortcut have been removed. Each existing mode starts with your previous
preset for Proxy, Direct and Bootstrap. Custom presets, rules and Fake-IP
ranges move to `routing.json`. A custom preset that conflicts with a new
built-in name is renamed.

**Only RU, Only CN and Only IR** (`only_ru`, `only_cn`, `only_ir`) and
the active selection survive migration. Fresh installs and routing resets
offer Global and Bypass for selected countries. **Resetting routing
removes the old modes.**

In an Only mode, matching country traffic uses the VPN and other traffic
normally leaves directly. A missing required country list can temporarily
send that traffic directly too. Public Proxy DNS now normally uses the
tunnel. Check [DNS paths](privacy.md#dns) if you use custom DNS rules.
The first matching domain route selects the role before preset rules run.

kvn backs up both files in `~/.config/kvn/recovery/` and writes routing
first. To [recover](cli.md#recover) pre-migration DNS and routes together,
supply matching `--settings` and `--routing` backups. For backups made
after the move, DNS is part of `--routing`.

## v0.40.0

**If the package asks you to reboot, save your work and reboot once.**
You can keep the VPN connected during the upgrade. In **Reboot required**,
`Enter` reboots, `Esc` or `q` keeps the current VPN running, and `Ctrl+C`
disconnects it. Otherwise open the updated `kvn` before toggling the kill
switch so the daemon picks up the new group names.

On Omarchy, update the plugin first with `omarchy plugin update yarikov.omakvn`.
Version 1.3.0 understands both socket paths and service names.

### Files and services

The first daemon start moves data automatically. No manual service enable
or reload is needed for an existing packaged autostart link.

| Previous location | New location |
|---|---|
| `~/.config/kvn-tui/` | `~/.config/kvn/` for profiles, settings, routing and recovery copies |
| `logs/` and `geo/` under the old config directory | `$XDG_STATE_HOME/kvn/`, normally `~/.local/state/kvn/` |
| `$XDG_RUNTIME_DIR/kvn-tui.sock` | `$XDG_RUNTIME_DIR/kvn/daemon.sock` |
| `$XDG_RUNTIME_DIR/kvn-tui/` | `$XDG_RUNTIME_DIR/kvn/` for generated files |
| `kvn-tui.service` | `kvn.service` |

If a config file exists in both locations, the daemon stops. Run
`kvn doctor`, back up both copies and move one outside both directories
before starting kvn again. When a log or geo file exists in both places,
kvn keeps both and uses the copy in the state directory.

Keep backups separate from these paths. `sudo kvn clean --all` also
deletes remaining files in `~/.config/kvn-tui/`, `/run/user/$UID/kvn-tui/`
and the old socket.

The daemon renames `singbox-cache.db` to `sing-box-cache.db` in the state
directory. If both exist, it uses the new name and keeps both.

Before releasing 1.0.0, we will remove the `kvn-tui` command, service alias,
socket fallback, package and release archives. Update scripts and shortcuts
to use `kvn`.

### System integrations

The package now supplies sing-box. It removes the old capability hook
but leaves `/usr/bin/sing-box` and its capabilities alone. Check whether
other applications need that copy before removing it. Packaged kvn
ignores `SING_BOX_PATH`.

The package migrates the shared `kvn-tui` group to `kvn-sing-box` for
polkit and `kvn-killswitch` for the firewall. A single integration keeps
the group ID. When both are installed, the firewall keeps the ID and
the DNS group receives a copy of the members. Reboot to activate the new
group in your session, even if you also switch AUR packages that day.

The kill switch retains both its current state and boot setting.
If migration fails, run `kvn doctor`, resolve reported conflicts and retry
with the updated executable. Manual installations also need this step.

```bash
sudo kvn refresh --killswitch --polkit --if-outdated
```

For a Cargo build, substitute `./target/release/kvn` for `kvn`.
A polkit rule for the `network` group requires `sudo kvn setup --polkit`
instead. Reboot if prompted.

## v0.37.0

Settings move from `profiles.json` to `settings.json` automatically.
The original combined file remains in `recovery/profiles.json.before-migration-*`.

With the daemon stopped, pass that same backup to both `--profiles` and
`--settings` to restore both parts with the current CLI. For a downgrade
to 0.36 or earlier, restore the original combined file before opening the
older version. It cannot read the split format.

## v0.36.0

- Routing moves to `routing.json`. Modes from previously used regions
  stay available. Steam and Telegram overrides become rules in each
  mode. Fix any reported routing errors to complete this move.
- A routing reset discards custom modes and overrides, including pending
  Steam and Telegram changes. Back up the files first.
- The source package and binary become `kvn`. Update `RUST_LOG` filters
  from `kvn_tui` to `kvn`. If a provider rejects the new
  `User-Agent: kvn/<version>`, ask it to allow kvn.

## Earlier releases

Follow the steps that apply to your installation when skipping releases.

- **v0.35.0** — Switch from `kvn-tui-bin` with `yay -S kvn-bin` and accept
  replacement. Profiles and autostart stay in place. Point status scripts at
  `$XDG_RUNTIME_DIR/kvn/state.json`.
- **v0.34.0** — Check `kvn doctor` for outdated firewall rules. DNS servers
  move to presets, VLESS transport fields move into `transport` and WebSocket
  early data moves out of the path.
- **v0.29.0** — Replace `kvn-tui` in commands and bindings. Set
  `tun_interface` to `kvn0` or another name beginning with `kvn`.
- **v0.28.0** — Repeat setup for each installed integration with
  `sudo kvn setup --polkit` or `sudo kvn setup --killswitch`. Reboot after
  group changes. Switch HTTP subscriptions to HTTPS before setting
  `allow_insecure_http_subscriptions` to `false`.
- **v0.27.0 and v0.22.0** — Update to Omarchy 4 or newer and run
  `kvn setup --omarchy` without sudo to replace the command widget with the
  standalone plugin. Check your shortcut and Dock pin.
- **v0.20.0** — Stop the old daemon with `Ctrl+C`. Remove any Hyprland
  autostart entry for it and run `systemctl --user enable --now kvn.service`.

See [Key bindings](key-bindings.md) for current shortcuts. Use `Ctrl+h` /
`Ctrl+l` to switch panes and `Space r` for routing and DNS.

## Recovering from a failed upgrade

Run `kvn doctor` first. If you have an unfinished migration, open `kvn`
once after fixing the reported problem. Config reset and recovery wait
until the directory move is complete.

<details>
<summary>Config directory symlinks and duplicate files</summary>

If `~/.config/kvn-tui` points to your dotfiles, kvn renames the link and
copies logs and lists without removing the originals. Repair a broken link
or move an occupied destination out of the way after backing it up.
Absolute links between files that move together become relative.
External targets stay unchanged.

</details>

<details>
<summary>Interrupted kill switch migration</summary>

The new unit `kvn-killswitch.service` takes over from
`kvn-tui-killswitch.service`. kvn checks that the new firewall table is
active before retiring the old one. A partial migration blocks toggles.
Correct any group conflict and repeat the [refresh step](#system-integrations).

Upgraded systems can retain `/usr/lib/kvn-tui/killswitch-helper.sh` as
a link to the current helper. Cleanup removes both paths.
A reboot clears `/run/kvn-sing-box-reboot-required`.

</details>

For invalid JSON or a damaged file, see [Restore a backup](troubleshooting.md#restore-a-backup).
