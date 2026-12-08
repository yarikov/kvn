# Arch Linux Build

Local PKGBUILD for building `kvn` from source on Arch Linux (`x86_64`) and Arch
Linux ARM (`aarch64`).

## Build & Install

Install `base-devel` before running `makepkg`.

```bash
cd pkg/arch
makepkg -si
```

## Dependencies

Building requires Rust 1.98 or newer with Cargo.

Runtime:

- `sing-box` 1.14 or newer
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
