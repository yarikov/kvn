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
- **Geo routing & DNS** — choose country-based routing modes, each with its own DNS settings
- **Kill switch** — block outbound traffic if the VPN connection drops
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

### Getting started

```bash
kvn
```

On first launch, kvn guides you through setup and your first VPN connection.
You’ll need a VPN share link or subscription URL from your provider.

Press `?` for help or see all [key bindings](docs/key-bindings.md).

### Polkit setup (optional)

> [!IMPORTANT]
> This setup and the kill switch setup below both add your user to the
> `kvn-sing-box` and `kvn-killswitch` groups, respectively. Reboot once
> afterwards to activate the new group memberships.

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

If you use Omarchy, set up the [omakvn](https://github.com/yarikov/omakvn)
bar plugin, Apps menu entry and Hyprland shortcut:

```bash
kvn setup --omarchy
```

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

## Diagnostics

```bash
kvn doctor
```

Runs a read-only check of sing-box, configuration, the daemon, clipboard, and optional integrations, with remediation hints for
detected problems.

---

## Configuration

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
