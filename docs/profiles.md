# Profiles and subscriptions

A **profile** connects to one server. A **subscription** lets your provider
update a group of profiles from a URL.

## Connect to a server

1. Copy a [share link](../README.md#supported-protocols) or an HTTPS subscription URL.
2. Open `kvn`, focus **Profiles** and press `p`. For a subscription, wait for the server list to appear.
3. Select a server with `j` / `k` and press `Enter`.
4. Check the connection in the TUI or run `kvn status`.

Press `q` on the main screen to leave the VPN running. Open `kvn` again to
return. Press `s` to disconnect or `r` to reconnect.

To connect on login, enable [the user service and polkit](system-integration.md#polkit-setup),
reboot after setup and press `Shift+A`. kvn uses the last profile that connected successfully.

## Manage profiles

| Action | In Profiles |
|---|---|
| Copy a share link or subscription URL | Select its row and press `y` |
| Edit a profile or subscription | Press `e` to open [profiles.json](configuration.md#profilesjson) |
| Reorder an item | Press `Alt+j` or `Alt+k` |
| Remove an item | Press `d` and confirm |

Keep copied links private. They can contain credentials. Deleting a
subscription also removes its profiles. Disconnect first if you're
using one of them.

Standalone profiles come first. Move a server within its subscription or
move the subscription itself to reorder whole groups.

## Update a subscription

Select the subscription and press `u` to fetch its current list. Existing
servers keep their order and new servers appear at the end. A matching
standalone profile becomes part of the subscription.

If the provider changes the active profile's connection settings, kvn
reconnects. If the provider removes that profile, kvn disconnects.
A failed update leaves the previous list intact.

New imports update daily. Press `i` to cycle through daily, every three
days, weekly and off. The daemon handles scheduled updates even after you
close the TUI. With the kill switch enabled, downloads wait for a connection.

### Device identification

Some providers count devices using a hardware ID (HWID). kvn generates an
installation ID and sends it only when you opt in for a subscription.

Press `e` and set `"send_hwid": true` on that subscription. Save, close the
editor and press `u` to retry. The request will also include the OS, kernel
version, device type and locale.

If your provider assigned an ID, put it in the subscription's `hwid` field
to override the installation ID for that provider. Use 10–64 ASCII letters,
digits, hyphens or equals signs. Resetting the installation ID can count as
adding a new device.

## Test latency

Press `t` to test one profile or `T` to test all profiles. Each test sends
a request through the selected server to
`https://connectivitycheck.gstatic.com/generate_204` by default.

The timer runs from the start of the HTTP request or HTTPS handshake
until the response begins. A failed test can mean the probe site is
unreachable from that server.

Change the endpoint or disable tests under
[connectivity_probe](configuration.md#settingsjson). kvn runs these probes
only when you request them.

## Link compatibility

kvn preserves extra link parameters for export. Importing a link does not
guarantee that sing-box can use every option. For example, kvn refuses to
connect with unsupported VLESS Encryption or an incompatible Xray mask.

> [!WARNING]
> sing-box cannot verify certificate fingerprint pins from Hysteria 2
> (`pinSHA256`), TUIC or AnyTLS (`pcs`). kvn warns after connecting.
> If you rely on that pin, ask your provider for a compatible profile.

See [Subscription update failed](troubleshooting.md#subscription-update-failed)
for provider errors and timeouts.
