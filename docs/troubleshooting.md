# Troubleshooting

Run `kvn doctor` as your regular user. It checks the bundled sing-box,
permissions, configuration, daemon, clipboard and integrations without
changing anything. Start with the first failed check.

[Connection](#cannot-connect) · [Kill switch](#no-internet-after-disconnecting) · [DNS](#dns-resolution-failed) · [Subscriptions](#subscription-update-failed) · [Configuration](#invalid-configuration) · [Logs](#find-logs)

## No internet after disconnecting

The kill switch stays active when you disconnect or stop kvn. Reconnect
to keep protection. If you need ordinary internet access, the following
command disables protection even when the daemon cannot start.

```bash
kvn disable --killswitch
```

This takes effect without confirmation. Run `kvn enable --killswitch`
to turn it back on.

## Cannot connect

1. Run `kvn status`. If the daemon is stopped, open `kvn`. If the version
   changed, follow [Upgrading](upgrading.md).
2. Check `kvn doctor` for a configuration error, missing TUN permissions
   or a sing-box version mismatch. The package needs its exact bundled
   version. Reinstall the matching package if the core is missing or damaged.
3. Try another profile. If only one fails, check the server address,
   credentials and [link compatibility](profiles.md#link-compatibility).
   The server needs IPv4 connectivity.
4. Check the [logs](#find-logs) for the first error from sing-box.

If kvn reports a missing `XDG_RUNTIME_DIR`, run it from your regular
desktop session. The packaged daemon runs as a user service.

## Authentication prompts on every connection

Check the polkit result in `kvn doctor`. If `kvn-sing-box` membership is
pending, reboot. Restarting the daemon alone can keep the same group list.
If the rule or membership is missing, follow [Polkit setup](system-integration.md#polkit-setup).

## Auto-connect does not work

Connect to a profile once, then enable auto-connect with `Shift+A`.
Check that the daemon starts at login with `systemctl --user is-enabled kvn.service`.

If DNS authorization fails at startup, kvn can turn auto-connect off.
Fix the polkit check and enable it again. A pending group change skips
the attempt until reboot and keeps the setting.

## DNS resolution failed

Open `Space r` and try a different **Bootstrap** provider if the VPN
hostname fails to resolve. It must work over your normal IPv4 connection.

If the VPN connects but sites fail, check **Proxy** for tunnelled sites
and **Direct** for bypassed sites. For profiles without UDP support, try
DoH or DoT. See [DNS paths](privacy.md#dns).

## Subscription update failed

Select the subscription and press `u` to retry. With the kill switch on,
connect first. A failed refresh leaves existing servers in place.

| Symptom | What to check |
|---|---|
| HTTP 403 | Ask the provider whether it allows `kvn/<version>` as a client |
| Missing or rejected HWID | Check [device identification](profiles.md#device-identification) with your provider |
| Expired or out of traffic | Check your account. kvn skips recognized provider notices in the server list. |
| Timeout | Check provider reachability. DNS or connection setup can time out after 15 seconds, the full request after 60 seconds. |
| HTTP URL rejected | Request an HTTPS subscription URL from your provider |

## Invalid configuration

Press `e` on the repair screen. Fix the reported line, save and close
the editor. kvn archives the broken file and checks again. If you dismissed
the prompt, press `Enter` to reopen it. If the screen offers to retry a
migration, fix the reported problem and press `Enter` to retry.

For a missing `hwid`, restore the original `settings.json` if possible.
If you need a new ID, stop the daemon and run `kvn config reset --hwid`.
Subscriptions using that ID may count this as a new device.

## Editor changes conflict

Press `e` to reopen the conflict. Keep the desired values from **YOUR EDIT**
and **CURRENT**, delete all `<<<<<<<`, `=======` and `>>>>>>>` markers,
then save and close the editor. If kvn lost the save confirmation, check the
current file before retrying.

If the editor opens and returns immediately, set `VISUAL` to a command
that waits for the file to close, such as `code --wait`.

## Restore a backup

Find the file in `~/.config/kvn/recovery/` or `$XDG_CONFIG_HOME/kvn/recovery/`.
kvn keeps the three newest copies per file and kind. Copy anything you
want to keep longer elsewhere.

| Copy type | Contents |
|---|---|
| `before-migration` | Configuration before a schema change |
| `invalid` | File replaced during repair, reset or recovery |
| `conflict` or `conflict-invalid` | Unfinished edits that may need corrections |

Stopping the daemon disconnects the VPN. For a packaged install, replace
the example path with your saved file and run the following as your user.

```bash
systemctl --user stop kvn.service \
  && kvn config recover --profiles /path/to/saved-profiles.json \
  && systemctl --user start kvn.service
```

Use `--settings` or `--routing` for the other files. If recovery fails,
fix the reported error before restarting. For an on-demand daemon, quit
with `Ctrl+C` and reopen `kvn` after recovery.

If no usable backup remains, [reset just the affected file](cli.md#config).

## Omarchy integration is missing

Finish the first-run tour. If `kvn doctor` reports an outdated plugin,
run `omarchy plugin update yarikov.omakvn`. For missing launcher files
or a missing plugin, repeat [Omarchy setup](system-integration.md#omarchy-setup).

## Find logs

Press `Shift+L` to show the log pane in terminals at least 90 columns wide.
Logging continues when the pane is hidden.

```bash
tail -n 50 "${XDG_STATE_HOME:-$HOME/.local/state}"/kvn/logs/{app,sing-box}.log
journalctl --user -u kvn.service -b
```

Review logs for private data before sharing them. Avoid posting raw
configuration files, share links or `kvn status --json` output.
