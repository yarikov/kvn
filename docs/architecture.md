# Architecture

kvn manages the VPN connection. [sing-box](https://sing-box.sagernet.org/)
implements the protocols, creates the TUN interface and handles DNS and
routing. Closing the terminal leaves the VPN running because the daemon
owns the sing-box process.

## Processes

```mermaid
---
config:
  flowchart:
    wrappingWidth: 400
---
flowchart TB
    TUI["kvn (TUI)"]
    CLI["kvn (CLI)"]
    Plugin["Omarchy plugin (omakvn)"]
    Daemon["kvn --daemon<br>kvn.service (systemd user unit)"]
    SingBox["sing-box run<br>TUN, protocols, DNS, routing<br>cap_net_admin,cap_net_raw<br>marks its packets 0x29a"]
    Helper["killswitch-helper.sh<br>runs as root through sudo"]
    Unit["kvn-killswitch.service (systemd system unit)"]
    Table["nftables table inet kvn_killswitch<br>drops egress outside the tunnel<br>passes packets marked 0x29a"]

    Socket(["$XDG_RUNTIME_DIR/kvn/daemon.sock"])

    TUI & CLI & Plugin -- NDJSON --> Socket --> Daemon
    Daemon -- "spawn / stop<br>Clash API (loopback)" --> SingBox
    Daemon -- "enable / disable" --> Helper
    Helper -- "systemctl enable / disable" --> Unit
    Unit -- "nft -f / delete table" --> Table
    SingBox -- "marked packets" --> Table
```

The `kvn.service` user unit can start the daemon at login. Opening the
TUI, connecting a profile or running `kvn toggle` can also start it on demand.

The daemon holds `daemon.lock` for its lifetime. It takes the lock before
loading configuration or recovering a sing-box process left by a crash.
At startup it checks the actual kill switch state and verifies DNS
permissions before auto-connect.

The TUI handles local operations such as clipboard access, external editing
and log selection. It renders state received from the daemon. `q` detaches
the client. `Ctrl+C` asks the daemon to stop sing-box and exit.

## How a connection starts

The core follows The Elm Architecture. The daemon's main loop owns the
`Model`. Given a message (`Msg`), `update` changes the model and returns
a list of actions (`Effect`). The daemon executes those actions. Background
workers report results as new messages.

1. Pressing `Enter` in Profiles sends a key command to the daemon.
   The handler queues the selected profile and broadcasts the connecting state.
2. The next tick emits `Effect::Connect`. A worker prepares and starts
   sing-box while the main loop keeps processing input.
3. The worker reports `Connected` or `ConnectFailed`. On success, the daemon
   records the last profile and writes `state.json` for status bars and
   crash recovery.
4. Attached clients receive an updated snapshot. Once connected, the daemon
   samples traffic through the loopback Clash API.

Ticks arrive every 250 ms and also drive timeouts, scheduled downloads
and process exit checks. A D-Bus watcher listens for logind resume events
so the daemon can reconnect while the TUI is closed.

## sing-box lifecycle

Every connection and profile test checks the executable against
[cores.toml](../cores.toml). The resolved path stays fixed for that attempt.

| Build | Core location |
|---|---|
| Arch package | `/usr/lib/kvn/cores/sing-box` |
| Release archive | `cores/sing-box` beside the kvn executable |
| Development build | `SING_BOX_PATH` if set, otherwise the packaged path |

The daemon generates a configuration from the profile, active routing
mode and available rule-sets. It writes `sing-box.json` privately, runs
`sing-box check` and checks VPN hostnames through Bootstrap before
starting `sing-box run`. If another process took the chosen Clash API
port, the worker can retry with a new one.

Connection attempts carry IDs. Cancelling or replacing an attempt
invalidates its ID so a late worker cannot take over the tunnel.
Starts are serialized. The previous child receives `SIGTERM` and has
12 seconds to release the TUN interface before `SIGKILL`.

## IPC protocol

Clients exchange newline-delimited JSON over
`$XDG_RUNTIME_DIR/kvn/daemon.sock` (mode `0600`). A client starts with
`{"cmd":"Attach"}` and receives a full `StateSnapshot`. Snapshots include
the daemon version, IPC version, connection state and private configuration.

- The TUI sends keyboard commands. The CLI and [omakvn](https://github.com/yarikov/omakvn)
  use commands such as `ConnectProfile`, `Disconnect` and `SetRoutingMode`.
  Both paths share the same state transitions.
- Attached clients receive complete snapshots on changes. For a request
  with a UUID in `request_id`, use the matching `response_to` to identify
  the reply among broadcasts.
- UTF-8 is the default. Set `"snapshot_encoding": "ascii"` on `Attach`
  for escaped non-ASCII characters.
- The daemon disconnects slow readers after a 200 ms write timeout.
  The TUI tries to reattach and can relaunch from a replacement daemon's
  executable if their versions differ.

See [message definitions](../src/app/msg.rs) and [socket handling](../src/ipc.rs)
for the wire format.

## Configuration and state

The daemon validates and saves [each file](configuration.md) independently.
Saves check the revision read from disk, merge independent edits and
report conflicts. Atomic writes sync a temporary file, rename it and sync
the parent directory.

If saving a requested edit fails, kvn rolls back the unsaved change.
If the system already changed, for example after applying the firewall,
the model keeps the actual state and reports the save failure.

## Privileges

The daemon and TUI run as the user. The packaged sing-box has file
capabilities for TUN. Optional polkit permissions cover DNS. A restricted
sudo helper controls the system firewall unit, which stays active
independently of both processes.

See [System integration](system-integration.md) for permissions and
[What kvn protects](privacy.md) for firewall exceptions.

## Source layout

| Area | Start here |
|---|---|
| Entry point and commands | [main.rs](../src/main.rs), [cli.rs](../src/cli.rs) |
| State and transitions | [app/](../src/app/), [update.rs](../src/app/update.rs) |
| Runtime and workers | [daemon.rs](../src/daemon.rs), [daemon/](../src/daemon/), [services/](../src/services/) |
| Terminal input and rendering | [tui_client/](../src/tui_client/), [ui/](../src/ui/) |
| Persistence | [config/](../src/config/), [paths.rs](../src/paths.rs) |
| Core and routing | [singbox/](../src/singbox/), [route_plan.rs](../src/route_plan.rs), [geo.rs](../src/geo.rs) |
| System integration | [contrib/](../contrib/), [doctor.rs](../src/doctor.rs) |

For development and testing, see [Contributing](../CONTRIBUTING.md).
