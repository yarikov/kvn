# Arch Linux Build

Local PKGBUILD for building `kvn` from source on Arch Linux (`x86_64`) and Arch
Linux ARM (`aarch64`).

## Build & Install

Install `base-devel` before running `makepkg`. The repository includes the
[generated archive metadata](../../contrib/sing-box-meta.sh), so `makepkg -si`
can install the Rust build dependencies itself.

```bash
cd pkg/arch
makepkg -si
```

## Dependencies

Building requires Rust 1.98 or newer with Cargo. `makepkg` downloads the
official sing-box archive for the target architecture, checks its SHA-256
against [the manifest](../../cores.toml) and packages it alongside
kvn. The system sing-box package is independent.

Runtime:

- `dbus` (used by zbus)
- `gcc-libs`
- `libcap`

Optional:

- `wl-clipboard` — clipboard integration on Wayland
- `xclip` — clipboard integration on X11 (preferred)
- `xsel` — clipboard integration on X11 (alternative)
- `xdg-utils` — open the project support page from the TUI

## Clean

```bash
cd pkg/arch
makepkg -C
```
