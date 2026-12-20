# kvn

[![CI](https://github.com/yarikov/kvn/actions/workflows/ci.yml/badge.svg?branch=master)](https://github.com/yarikov/kvn/actions/workflows/ci.yml)
[![AUR version](https://img.shields.io/aur/version/kvn-bin?logo=arch-linux&label=AUR)](https://aur.archlinux.org/packages/kvn-bin)
[![GitHub Release](https://img.shields.io/github/v/release/yarikov/kvn?logo=github&label=release)](https://github.com/yarikov/kvn/releases/latest)
[![Rust Version](https://img.shields.io/badge/rust-1.98%2B-orange?logo=rust)](https://www.rust-lang.org)
[![License](https://img.shields.io/github/license/yarikov/kvn)](LICENSE)
[![Documentation](https://img.shields.io/badge/docs-read-blue)](docs/README.md)

Keyboard-first TUI for managing VPN connections. It provides a fast, minimal interface for configuring profiles, connecting via [sing-box](https://sing-box.sagernet.org/) and routing traffic.

![kvn screenshot](assets/screenshot.webp)

---

## Contents

- [Features](#features)
- [Supported Protocols](#supported-protocols)
- [Installation (Arch Linux)](#installation-arch-linux)
  - [AUR](#aur)
  - [Getting started](#getting-started)
  - [Polkit setup](#polkit-setup-optional)
  - [Kill switch setup](#kill-switch-setup-optional)
  - [Omarchy integration](#omarchy-integration-optional)
  - [Build from source](#build-from-source)
- [Diagnostics](#diagnostics)
- [Key Bindings](#key-bindings)
- [Configuration](#configuration)
- [Architecture](#architecture)
- [Platform Support](#platform-support)
- [Contributing](#contributing)
- [Author](#author)
- [License](#license)

---

## Features

- **Vim-style navigation** — `j`/`k` to move, `gg`/`G` to jump, `?` for help
- **Profiles & subscriptions** — manage profiles and keep subscriptions automatically up to date
- **Geo routing** — choose country-based routing modes
- **Kill switch** — block outbound traffic if the VPN connection drops
- **DNS per routing mode** — choose separate resolvers for VPN sites, direct sites and connection setup, with custom presets and optional Fake-IP
- **Auto-connect & resume** — restore the last connection on startup and after system resume
- **Persistent daemon** — keep the VPN and background services running after detaching the TUI
- **Live insights** — traffic rates, totals, active connections, and combined logs
- **Diagnostics** — check dependencies, configuration, daemon state, and integrations with `kvn doctor`
- **Themes** — choose from [22 bundled color palettes](docs/themes.md)

---

## Supported Protocols

`kvn` supports 12 sing-box outbound protocols. Profiles and subscriptions can be added from
the clipboard using supported share links.

| Protocol | Share-link scheme(s) | Key support |
|----------|----------------------|-------------|
| **VLESS** | `vless://` | REALITY, XTLS Vision, TLS with ECH; gRPC, WebSocket, HTTP, HTTPUpgrade, QUIC |
| **Hysteria 2** | `hysteria2://`, `hy2://` | QUIC, Salamander and Gecko obfuscation |
| **Trojan** | `trojan://` | TLS with ECH; gRPC, WebSocket, HTTP, HTTPUpgrade, QUIC |
| **Shadowsocks** | `ss://` | AEAD and AEAD-2022 ciphers; SIP002 and legacy Base64 |

<details>
<summary>More protocols</summary>

| Protocol | Share-link scheme(s) | Key support |
|----------|----------------------|-------------|
| **VMess** | `vmess://` | Base64 JSON and URI formats; TLS with ECH and shared transports |
| **TUIC** | `tuic://` | TUIC v5, congestion control, and UDP relay modes |
| **AnyTLS** | `anytls://` | TLS-based multiplexing |
| **NaiveProxy** | `naive+https://`, `naive+quic://`, `http2://` | Chromium network stack over HTTP/2 or QUIC; no UDP |
| **ShadowTLS** | `shadowtls://` | Versions 1–3 with an inner Shadowsocks connection |
| **SOCKS** | `socks://`, `socks5://`, `socks5h://`, `socks4://`, `socks4a://` | SOCKS4, SOCKS4a, SOCKS5, and optional authentication |
| **HTTP proxy** | `http://`, `https://` | HTTP CONNECT with optional TLS and authentication |
| **SSH** | `ssh://` | Password and private-key authentication |

</details>

---

## Installation (Arch Linux)

Optional setup commands modify system or desktop configuration. See
[system integration details](docs/system-integration.md) for installed files,
permissions, and removal instructions.

### AUR

```bash
yay -S kvn-bin \
  && systemctl --user enable --now kvn.service
```

Each kvn package includes the [exact sing-box release](cores.toml)
tested with it. Upgrading the system copy of sing-box leaves kvn unchanged.
See [Upgrading kvn](docs/upgrading.md#bundled-sing-box) for the transition
from earlier packages.

### Release archive

Verify the archive for your architecture against the release's `checksums.txt`
and extract it. From the extracted directory, install both binaries under
`/opt/kvn`. This installation starts the daemon on demand.

```bash
sudo install -Dm755 kvn /opt/kvn/kvn
sudo cp -R cores /opt/kvn/
sudo install -Dm644 -t /opt/kvn LICENSE sing-box.LICENSE sing-box.SOURCE GPL-3.0.txt
sudo setcap cap_net_admin,cap_net_raw+ep "$(readlink -e /opt/kvn/cores/sing-box)"
/opt/kvn/kvn
```

### Getting started

Run `kvn`:

```bash
kvn
```

On first launch, kvn guides you through setup and your first VPN connection.
You’ll need a VPN share link or subscription URL from your provider.

### Polkit setup (optional)

> [!IMPORTANT]
> Polkit setup adds your user to `kvn-sing-box` for DNS management. Kill switch
> setup adds you to `kvn-killswitch`. If you install both, one reboot after
> both commands activates both memberships.

Polkit lets kvn auto-connect and reconnect without authentication prompts. Set
it up:

```bash
sudo pacman -S --needed polkit \
  && sudo kvn setup --polkit
```

After setup and a reboot, toggle it with `Shift+A`. See
[Polkit setup](docs/system-integration.md#polkit-setup) for what it installs.

### Kill switch setup (optional)

> [!WARNING]
> If the daemon crashes or cannot start while the kill switch is enabled, run
> this command to restore network access:
>
> ```bash
> kvn disable --killswitch
> ```

The kill switch blocks internet traffic outside the VPN, including direct
connections opened before it was enabled. See
[what kvn protects](docs/privacy.md) for its routing and local-network
exceptions. Set it up:

```bash
sudo pacman -S --needed nftables \
  && sudo kvn setup --killswitch
```

After setup and a reboot, toggle it with `Shift+K`. See
[Kill switch setup](docs/system-integration.md#kill-switch-setup) for what it
installs and how to remove it.

### Omarchy integration (optional)

[Omarchy](https://omarchy.org/) is an Arch-based Linux distribution built around
Hyprland. If you do not use it, skip this section. Omarchy 4 or newer is
required.

Set up the standalone [omakvn](https://github.com/yarikov/omakvn) Quickshell bar
plugin together with the `kvn` Apps menu entry and optional Hyprland shortcut:

```bash
kvn setup --omarchy
```

The plugin shows live VPN status and provides profile selection and common VPN
controls directly from the bar.

The idempotent installer creates backups before editing user configuration.
Remove them after verification with:

```bash
kvn clean --omarchy-backups
```

This removes only the backups and leaves the active integration unchanged. See
[Omarchy setup](docs/system-integration.md#omarchy-setup) for every file it
changes and how to remove the integration.

### Build from source

Requires Rust 1.98+, `base-devel`, `dbus`, and a clipboard tool
(`wl-clipboard` on Wayland or `xclip` / `xsel` on X11).

```bash
yay -S base-devel rust dbus wl-clipboard \
  && git clone https://github.com/yarikov/kvn.git \
  && cd kvn
```

For a packaged installation with the binary in `/usr/bin` and the systemd user
service included:

```bash
cd pkg/arch \
  && makepkg -si
```

For development, fetch the verified sing-box binary and run the configuration
tests from the repository root. These tests need no TUN privileges.

```bash
bash contrib/fetch-sing-box.sh "$PWD/target/sing-box"
SING_BOX_PATH="$PWD/target/sing-box/sing-box" cargo test --locked
```

## Diagnostics

```bash
kvn doctor
```

Runs a read-only check of sing-box, configuration, the daemon, clipboard, and optional integrations, with remediation hints for
detected problems.

---

## Key Bindings

**Navigation**

| Key | Action |
|-----|--------|
| `Ctrl+h` / `Ctrl+←` | Focus left pane |
| `Ctrl+l` / `Ctrl+→` | Focus right pane |
| `j` / `↓` | Move or scroll down |
| `k` / `↑` | Move or scroll up |
| `gg` / `G` | Go to the first / last item |

**Profiles**

| Key | Action |
|-----|--------|
| `Enter` | Connect to selected profile |
| `e` | Open `profiles.json` in `$VISUAL` or `$EDITOR` |
| `y` | Yank selected profile or subscription |
| `p` | Paste profile or subscription from clipboard |
| `d` | Delete selected profile or subscription |
| `Alt+j/↓` | Move selected profile or subscription down |
| `Alt+k/↑` | Move selected profile or subscription up |
| `u` / `U` | Update selected subscription / geo |
| `i` / `I` | Cycle subscription / geo auto-update |
| `t` / `T` | Test selected / all profiles |

**Logs**

| Key | Action |
|-----|--------|
| `Shift+L` | Hide or show the log pane and save the choice in `settings.json` (requires at least 90 columns) |
| `Shift+V` | Start a record-wise visual selection |
| `y` | Copy the focused log record, or every record in the visual selection |
| `j` / `k` | Extend the visual selection by one complete log record |
| `gg` / `G` | Extend the visual selection to the start / end of the complete log buffer |
| `Esc` | Cancel the visual selection |

**Connection**

| Key | Action |
|-----|--------|
| `r` | Reconnect |
| `s` | Disconnect |
| `Shift+A` | Toggle auto-connect |
| `Shift+K` | Toggle kill switch |

**Settings**

| Key | Action |
|-----|--------|
| `Space` | Open or close settings |
| `Space e` | Open `settings.json` in `$VISUAL` or `$EDITOR` |
| `Space c` | Connection settings |
| `Space i` | Interface settings |
| `Space r` | Routing mode, DNS, Fake-IP and rules. Press `e` to edit the selected field |

**Dialogs**

| Key | Action |
|-----|--------|
| `h` / `l`, `←` / `→` | Change selected value |
| `Enter` | Confirm selection or changes |
| `y` / `n` | Confirm / cancel the action |
| `q` / `Esc` | Cancel dialog |

**General**

| Key | Action |
|-----|--------|
| `q` / `Esc` | Detach the TUI from the main screen; in a dialog, cancel it (`Esc` cancels an active log selection first) |
| `Ctrl+C` | Stop the daemon, disconnect the VPN, and exit completely |
| `?` | Open or close help |

On terminals supporting the Kitty keyboard protocol, letter shortcuts follow
their physical US key positions regardless of the active keyboard layout.

---

## Configuration

Configuration is stored in `~/.config/kvn/`: profiles and subscriptions in
`profiles.json`, settings in `settings.json`, rule-sets, modes and DNS in
`routing.json`. Press `e` in the Profiles list or on a Settings page to open
the matching file in the editor.

Ready-to-copy routing files are available for [Global](routing/global.json),
[Russia](routing/ru.json), [China](routing/cn.json) and [Iran](routing/ir.json).
Replacing the whole file replaces your own rules and DNS presets too.
Choose the active mode with `Space r`.

See the [configuration guide](docs/configuration.md) for the JSON structure,
advanced DNS and routing, validation, migrations, and runtime file locations.

---

## Architecture

`kvn` is built with Rust on top of sing-box, with a persistent daemon and a
TEA-style core. See the [architecture overview](docs/architecture.md) for how
the daemon, its clients and sing-box fit together, the IPC protocol, privileges,
and the source layout.

---

## Platform Support

Arch Linux and Omarchy are the officially supported platforms. The project may
compile and run on other Linux distributions, but their installation and system
integration are not tested or maintained by the project.

## Contributing

Contributions are welcome, including support for other distributions from users
who can test and help maintain it. Before opening a pull request, read
[CONTRIBUTING.md](CONTRIBUTING.md) for branch naming, Conventional Commit and
pull request title requirements, testing, and coverage expectations. Pull
request titles are used in generated release notes.

## Author

Created and maintained by [Dmitry Yarikov](https://github.com/yarikov) — <dmitry@yarikov.com>.

If `kvn` saves you time, you can [buy me a coffee](https://web.tribute.tg/d/QUv) ☕

## License

MIT
