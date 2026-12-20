# Architecture

`kvn` does not implement any VPN protocol. It is a configuration and process
manager around [sing-box](https://sing-box.sagernet.org/): it stores
profiles and settings, turns the active profile into a sing-box configuration,
runs `sing-box` as a child process and shows its state in a terminal UI.

- [Processes](#processes)
- [The core: The Elm Architecture](#the-core-the-elm-architecture)
- [Daemon threads](#daemon-threads)
- [IPC protocol](#ipc-protocol)
- [Logs](#logs)
- [TUI client](#tui-client)
- [sing-box lifecycle](#sing-box-lifecycle)
- [Configuration and state](#configuration-and-state)
- [Privileges](#privileges)
- [Source layout](#source-layout)
- [Technology stack](#technology-stack)
- [Testing](#testing)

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

**The daemon** (`kvn --daemon`, started by the `kvn.service` user unit, or
on demand by `kvn`, `kvn connect` and `kvn toggle`, which fall back to spawning
it directly when the unit cannot be started) controls the running VPN: while it runs, every change goes through it. It owns
the canonical application state, `profiles.json` and `settings.json`, the sing-box process, geo rule-set downloads, suspend
and resume handling, and it turns the kill switch on and off. It runs headless, so the VPN does not
depend on a terminal being open.

At startup the daemon takes `$XDG_RUNTIME_DIR/kvn/daemon.lock` for its whole
lifetime, before it touches the socket, `state.json` or a sing-box left by a crashed daemon. A
second daemon waits up to 3 seconds for the previous one to exit and otherwise
quits without changing anything. The lock also protects the [directory migration](upgrading.md#v0400)
before the first read of the logging settings. The daemon then reconciles settings with the system: `settings.kill_switch` follows
whether the kill-switch unit is actually active, and auto-connect is turned off
before the first connect when polkit denies the DNS actions it needs. If the
current rule is installed and the DNS group awaits activation, the daemon
skips that attempt and keeps the saved auto-connect setting. On exit
it stops sing-box and flushes kill-switch exceptions an older kvn left behind.

**Clients** connect to the daemon's Unix socket and never touch sing-box
directly:

- the TUI (`kvn`) renders the state and forwards input;
- the one-shot CLI commands (`kvn status`, `connect`, `disconnect`,
  `reconnect`, `toggle`, `enable`/`disable`) send one command and exit;
- the [Omarchy bar plugin](https://github.com/yarikov/omakvn) shows the
  connection on the desktop bar and toggles it.

Some CLI commands also work without a daemon and then act on their own.
`kvn enable`/`disable --killswitch` call the kill-switch helper directly when
the daemon is unreachable, and `kvn disable --support-prompt` writes
`support-prompt.json` itself. `kvn config`, `setup` and `clean`
work on files and system integration directly; see the
[CLI reference](cli.md).

Closing the TUI with `q` sends `Detach` and exits the TUI process. The daemon
and the tunnel keep running, and running `kvn` again reattaches instantly.
`Ctrl+C` in the TUI sends `Quit`, which stops sing-box and the daemon. The
TUI exits when the daemon closes the IPC connection or the 15-second deadline
expires. Sending `Quit` and waiting for the connection to close share that
deadline.

**sing-box** is a child of the daemon. It creates the TUN interface, speaks
the VPN protocol and does DNS and routing. The daemon reads live traffic
statistics from its Clash API on a loopback port chosen for each start.

**The kill switch** lives outside the daemon: an nftables table loaded by the
`kvn-killswitch.service` system unit before the network comes up. It drops
traffic leaving outside the tunnel, but lets through packets sing-box marks
with fwmark `0x29a`, so its own connection to the VPN server gets through; the
full list of exceptions is in [What kvn protects](privacy.md#kill-switch). The
daemon only enables or disables the unit through `sudo killswitch-helper.sh`;
the table stays loaded when the daemon or sing-box stops or crashes, so traffic
is blocked rather than leaked.

## The core: The Elm Architecture

All business logic follows The Elm Architecture (TEA), in `src/app/`:

| Part | File | Role |
|------|------|------|
| `Model` | `app/model.rs` | All application state as plain data |
| `Msg` | `app/msg.rs` | Every event: IPC commands, ticks, process exits, download results, resume |
| `update` | `app/update.rs` + `app/update/` | `update(model, msg) -> Vec<Effect>`: changes the model, performs no I/O |
| `Effect` | `app/effect.rs` | A description of a side effect: `Connect`, `SaveConfig`, `DownloadRuleSets`, `BroadcastState`, … |

`update` never reads files, opens sockets, starts threads or runs processes.
It returns `Effect` values, and the daemon's main loop executes them. The few deliberate exceptions (small,
deterministic file reads that decide whether Omarchy-specific entries are
shown) are listed in [AGENTS.md](../AGENTS.md#side-effect-free-boundaries).

After each `update`, the main loop handles the effects in this order:

1. **`SaveConfig` first.** If the list contains it, the loop saves the new
   config before any other effect runs (`commit_config_change`,
   revision-checked as described in
   [Configuration and state](#configuration-and-state)). On success the saved
   config replaces the model's and `SaveConfig` is dropped from the list. On
   failure the previous config, the support prompt state and, if the update
   moved it, the first-run tour are restored. The edited config is preserved
   in a recovery file, the error is shown and logged, and every other effect
   except `BroadcastState` and `AppendAppLog` is dropped, so nothing acts on a
   config that was never saved.
2. **The rest in order.** `daemon::effect::execute_daemon_effect` dispatches
   each remaining effect to a submodule of `src/daemon/`. A `SaveConfig` that
   reaches it was not committed above, so all it does there is report the
   error.

Connecting to a profile, end to end:

1. The TUI sends `IpcCommand::Key(Enter)`. The IPC server thread puts it on
   the daemon's channel as `Msg::IpcCommand`.
2. The key handler only queues the connection (`queue_connect`): the model
   becomes `Connecting` with the chosen profile, and `Effect::BroadcastState`
   shows that to the clients.
3. On the next `Msg::Tick`, the tick handler sees the queued connection and
   returns `Effect::Connect`. Auto-connect at startup and reconnect after
   resume use the same path.
4. The daemon marks the connection as pending, so later ticks do not start
   it again, and runs it in a worker thread (generate config, check, spawn).
   While a kvn package upgrade leaves the binary busy or without its
   TUN capabilities, the worker sends `Msg::ConnectRetrying` and tries again
   every 5 seconds, for up to 15 seconds or 2 minutes respectively. The
   worker puts the process into the shared process slot (see
   [Daemon threads](#daemon-threads)) and sends back `Msg::Connected`, or
   sends `Msg::ConnectFailed`.
5. `update` records the result and returns more effects: save the last used
   profile, write `state.json`, broadcast the new state.
6. Every attached client receives a `StateSnapshot` and redraws.

Because `update` is a pure function, every state transition can be tested by
building a `Model`, sending a `Msg` and checking the model and the effects.

## Daemon threads

The daemon has one `mpsc` channel of `Msg`, consumed by the main loop that
runs `update` and executes effects. Only the main loop changes the `Model`.
Other threads report to it with messages:

- **Ticker**: `Msg::Tick` every 250 ms. It starts queued connections and
  drives timeouts, auto-update schedules, sing-box exit detection and, once a second while
  connected, a Clash API traffic sample.
- **IPC server**: accepts socket connections and turns each NDJSON command into
  `Msg::IpcCommand`, or `Msg::IpcRequest` when it carries a request id.
- **Suspend watcher**: listens for systemd-logind `PrepareForSleep` over D-Bus
  and sends `Msg::SystemResumed`, so the tunnel is reconnected after resume
  even with no TUI open.
- **Signal handler**: turns `SIGTERM`/`SIGINT` into a clean quit.
- **Effect workers**: short-lived threads for slow effects (connecting,
  downloads, subscription fetches, profile latency tests, kill-switch and
  polkit checks), each reporting back with a `Msg`.

The sing-box process is the one piece of state shared outside the channel. It
lives in `ProcessSlot`, the process handle plus the current connect attempt id,
behind a mutex:

- the main loop writes the current attempt id after every `update`, so a new
  connect or a disconnect immediately invalidates older attempts;
- a connect worker installs its process only if its attempt id still matches.
  Otherwise it kills the process it just started, so a cancelled connect can
  never replace a newer one. A second mutex lets only one worker start sing-box
  at a time;
- disconnect takes the handle out of the slot and stops the process;
- the ticker checks whether the process has exited, and when it has, it
  empties the slot and sends `Msg::SingBoxExited` with that attempt id.

## IPC protocol

Clients talk to the daemon in newline-delimited JSON over
`$XDG_RUNTIME_DIR/kvn/daemon.sock` (mode `0600`). Clients also try `$XDG_RUNTIME_DIR/kvn-tui.sock`
when the new socket is unreachable. The protocol is in `src/ipc.rs`.

- **Attach**: asks for the current `StateSnapshot`. The CLI does this too,
  for example in `kvn status`. Each `Attach` also makes the daemon read the
  installed omakvn manifest again, so a plugin that reconnects after
  `omarchy plugin update` sees its new state.
  An `Attach` with `"snapshot_encoding": "ascii"` opts that connection into
  ASCII snapshots. The daemon includes the same field in each snapshot and
  escapes non-ASCII characters. UTF-8 is the default.
- **Detach**: sent by a TUI when it exits with `q`.
- **Key**: the TUI forwards key presses. The daemon interprets them with the
  same `update` code the TUI would, so behavior does not depend on the client.
- **Semantic commands**: `ConnectProfile`, `Disconnect`, `Reconnect`,
  `SetRoutingMode`, `SetKillSwitch`, `SetAutoConnect` and others are for
  clients without a keyboard model: the CLI and the Omarchy plugin. They share
  the commit helpers with the key handlers, so both paths run the same logic.
  `SetRoutingMode` selects a mode of `routing.json` by `id`.
- **StateSnapshot**: after every state change the daemon pushes a full
  snapshot, including the complete config, to every attached client. There are
  no diffs to get out of sync. A client that cannot take a snapshot within
  200 ms, for example a TUI process stopped with `SIGSTOP`, is disconnected.
  `onboarding_complete` tells clients
  without a keyboard model whether the first-run tour is finished: the Omarchy
  plugin sends no commands until it is. `omakvn` reports the Omarchy plugin as
  `{ "state": "missing" | "installed" | "outdated", "required_version": … }`:
  `outdated` means the `version` in its `manifest.json` is older than (or
  missing from) what this kvn requires. The TUI then shows a toast once per
  attach and uses the same launcher check as `kvn doctor` to choose between
  `omarchy plugin update yarikov.omakvn` and `kvn setup --omarchy`.
- **Reattaching**: a TUI that loses its connection, because the daemon was
  restarted (`systemctl --user restart kvn.service`) or disconnected it,
  reattaches on its own and shows the current state. When the
  new daemon is a different version, for example after a package update, the
  TUI restarts itself from the daemon's executable in the same terminal, so the
  two match and the daemon and the VPN are left alone. When the daemon is gone
  for more than 2 seconds, the TUI exits with an error.
- **Correlated requests**: saving an edited config (`ApplyEditedConfig`,
  `ApplyEditedRouting`),
  wheel scrolling (`ScrollViewport`), pane focus (`SetMainPaneFocus`), CLI
  connection commands (`connect`, `disconnect`, `reconnect`, `toggle`) and
  `disable --support-prompt` carry a request id. Only the matching reply
  carries their result or error.

Before starting or contacting a daemon, the TUI checks for the
[upgrade reboot marker](system-integration.md#upgrading-from-kvn-tui) and
pending membership in `kvn-sing-box`. When both are present it renders a
local reboot prompt using the theme and icons from the current or legacy
settings file. `Esc` and `q` leave the daemon and configuration untouched.
`Ctrl+C` sends `Quit` directly to a running daemon through either socket and
waits for shutdown without starting a replacement.

Every snapshot carries the daemon's version and `IPC_VERSION`. When a package
upgrade leaves an older daemon running, the TUI sends it `Quit`, waits up to
15 seconds for it to exit, starts the new daemon (through the unit for the
packaged binary, directly for other builds), and reconnects the profile that
was connected. One-shot CLI commands do not restart it; they fail and ask the
user to restart the daemon.

## Logs

Logs do not go through IPC, and `StateSnapshot` carries no log lines. sing-box
writes its log file, and the daemon (and, for editor results, the TUI) appends
`[app]` messages to the app log. The daemon trims both files to the configured
line limits when it starts, and the sing-box log also at most once every 24
hours when connecting. When the log pane opens, the TUI loads up to 1,000
recent lines from the current daemon session using the file offsets in
`StateSnapshot`. Its `LogTailer` reads new lines every 250 ms while the pane
is visible. Hiding the pane releases the reader and the in-memory log buffer.

```mermaid
flowchart LR
    subgraph Logs["log files"]
        SingBoxLog["sing-box.log"]
        AppLog["app log"]
    end
    SingBox["sing-box"] -- writes --> SingBoxLog
    Daemon["daemon"] -- writes --> AppLog
    Daemon -. trims .-> Logs
    Logs --> Tailer["TUI LogTailer"] --> Pane["log pane"]
```

## TUI client

The TUI (`src/tui_client.rs`, `src/tui_client/`) keeps a local copy of the
`Model`, replaced by each snapshot, and renders it with ratatui
(`src/ui/`). It forwards most input to the daemon but handles locally what
needs the terminal or the desktop:

- clipboard import and copy (`wl-paste`/`wl-copy` on Wayland, `xclip`/`xsel`
  on X11), bracketed paste;
- editing `profiles.json`, `settings.json` and `routing.json` in `$EDITOR`,
  with validation and conflict resolution in the same session;
- reading the log files and the log pane: cursor, mouse clicks, wheel
  scrolling and text selection;
- the theme: one of the bundled palettes, or the active Omarchy theme, which
  a file watcher follows live. OSC 10/11 make the terminal's own foreground
  and background match the palette.

## sing-box lifecycle

Before connecting or testing a profile, `singbox::core` resolves the package
link to a versioned directory and runs `sing-box version`. The output must
match the version compiled into kvn from [the manifest](../cores.toml).
The same resolved path is used throughout the attempt, even if a package
upgrade switches the link. A removed executable makes the attempt fail.

To connect, kvn takes these steps.

1. `singbox::config::generate_config` builds the sing-box JSON from the
   profile and settings. It is pure: whether geo files exist is passed in.
2. The config is written atomically with mode `0600` to
   `$XDG_RUNTIME_DIR/kvn/sing-box.json`.
3. `sing-box check` validates the config. For a profile with a hostname,
   a temporary sing-box process then resolves it using only the selected
   Bootstrap chain. A failed lookup stops the attempt before TUN startup.
4. `sing-box run` is spawned. If it exits immediately, its stderr is shown to
   the user. If the Clash API port was taken in the meantime, the start is
   retried with a new port, up to three times.

The generated config carries the routing mode (a mode of `routing.json`, such
as Global, Bypass RU or Only RU), the mode's Proxy, Direct and Bootstrap DNS
settings and the fwmark that
lets sing-box's own packets pass the kill switch. What goes through the tunnel
in each mode is described in [What kvn protects](privacy.md). The settings
are described in the [configuration guide](configuration.md).

## Configuration and state

- **`profiles.json`** holds profiles and subscriptions, **`settings.json`**
  the settings, and **`routing.json`** the rule-sets, modes and DNS presets. Each carries
  its own `schema_version` and is saved, merged and validated on its own: a
  settings change never rewrites `profiles.json`, and a subscription update
  never rewrites `settings.json`. Loading runs the ordered schema migrations
  and saves the result, and a file from a newer kvn is refused instead of
  being damaged. In memory the daemon keeps both files as one `Config`, so the
  IPC snapshot carries `profiles` and `settings` as before.
- **Writes are atomic** (temporary file, fsync, rename) and checked against
  the revision the daemon last read. A file changed on disk in the meantime is
  merged three-way instead of overwritten, and real conflicts are reported.
- **Validation** collects every problem with its JSON pointer instead of
  stopping at the first one. The external editor also gets a generated JSON
  Schema, so a JSON language server can flag mistakes while typing.
- **Runtime and state files** (tour progress, support prompt schedule,
  sing-box cache, `state.json` for status bars, logs, geo rule-sets) live in
  the XDG directories. All three XDG directories use the `kvn` namespace. The full list is in the
  [configuration guide](configuration.md).

## Privileges

Neither the daemon nor the TUI runs as root.

- **sing-box** gets `cap_net_admin,cap_net_raw` as file capabilities from the
  package, which is enough to create the TUN interface.
- **DNS**: sing-box sets the tunnel's DNS through systemd-resolved. The
  optional polkit rule (`sudo kvn setup --polkit`) allows members of the
  `kvn-sing-box` group to run `set-dns-servers`, `set-domains`,
  `set-default-route`, `set-dns-over-tls` and `revert` without a password
  only on interfaces named `kvn*`. The group can also run `flush-caches`
  system-wide.
- **Kill switch**: an nftables ruleset loaded by a systemd unit, toggled
  through one helper script that the `kvn-killswitch` group may run with sudo
  (`sudo kvn setup --killswitch`).

`kvn doctor` checks all of this, including whether installed files differ
from the ones the current build ships. Every file each setup command installs
is listed in [System integration](system-integration.md).

## Source layout

| Path | Contents |
|------|----------|
| `src/main.rs`, `src/cli.rs`, `src/cli/` | Entry point, command-line parsing, one-shot commands, setup and clean |
| `src/app/` | TEA core: model, messages, `update`, effects, scroll logic |
| `src/daemon.rs`, `src/daemon/` | Main loop, effect execution, sing-box process slot, ticker |
| `src/ipc.rs` | Socket server and client, commands, `StateSnapshot` |
| `src/tui_client.rs`, `src/tui_client/` | Terminal session, input handling, clipboard, editor, theme watcher |
| `src/ui/` | ratatui layout, widgets, overlays, palettes, icons |
| `src/config.rs`, `src/config/` | `profiles.json` and `settings.json` I/O, profile and settings types, share links, schema, merge, subscriptions |
| `src/singbox/` | Config generation, process runner, Clash API client |
| `src/route_plan.rs` | What each routing mode routes and the rule-sets it needs |
| `src/geo.rs` | Rule-set catalog, region rule-sets, downloads and cache |
| `src/services/` | Log tailer, `state.json`, suspend watcher, kill switch |
| `src/onboarding.rs` | First-run tour |
| `src/doctor.rs`, `src/integration_files.rs` | Diagnostics and the embedded polkit and kill-switch files |
| `src/paths.rs`, `src/atomic_write.rs` | XDG paths and atomic writes |
| `contrib/` | systemd units, polkit rule, nftables ruleset, setup and clean scripts |
| `themes/`, `build.rs` | Bundled palettes, compiled into the binary at build time |

[AGENTS.md](../AGENTS.md#module-map) has the complete module map.

## Technology stack

`kvn` is built with Rust and requires version 1.98 or newer.

| Component | Library / Tool | Purpose |
|-----------|--------------|---------|
| Terminal UI | [ratatui](https://ratatui.rs/) + [crossterm](https://github.com/crossterm-rs/crossterm) | Rendering, keyboard and mouse input, terminal lifecycle |
| VPN backend | [sing-box](https://sing-box.sagernet.org/) ([pinned](../cores.toml)) | TUN, protocols, DNS, and traffic routing |
| Data formats | [serde](https://serde.rs/), `serde_json`, `toml` | Configuration, IPC messages, and bundled palettes |
| Config schema | [schemars](https://graham.cool/schemars/) | JSON Schema for editor completion and validation |
| Networking | [ureq](https://github.com/algesten/ureq) with rustls | Subscriptions, rule-sets, and Clash API statistics |
| Linux integration | [zbus](https://docs.rs/zbus/latest/zbus/), `notify`, `signal-hook` | Suspend/resume, theme watching, and Unix signals |
| CLI | [clap](https://docs.rs/clap/) | Commands, setup options, and diagnostics |
| Observability | [tracing](https://github.com/tokio-rs/tracing) | Filtered application and daemon logs |
| Core utilities | `anyhow`, `uuid`, `jiff`, `url`, `base64`, `dirs` | Errors, IDs, timestamps, share links, and XDG paths |
| Testing | [insta](https://insta.rs/) | Snapshot tests of rendered screens |

## Testing

State transitions are tested through `update`: build a `Model`, send a `Msg`,
check the model and the returned effects. Rendering is tested only with insta
snapshots. Configuration and protocol logic have unit tests; IPC, subscription
and geo downloads also use local socket and HTTP fixtures. Runtime
wrappers around processes, D-Bus and desktop services are kept thin and do not
require unit-test coverage. CI requires at least 90 % line and region coverage
overall. See [CONTRIBUTING.md](../CONTRIBUTING.md) for the commands.
