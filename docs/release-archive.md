# Manual installation from a release archive

Use this method to run kvn on demand from `/opt/kvn`. For a packaged
user service, follow [Installation](../README.md#installation-arch-linux).

1. Download `checksums.txt` and the archive for your architecture
   (`x86_64` or `aarch64`) from the same [GitHub release](https://github.com/yarikov/kvn/releases).
2. In the download directory, run `sha256sum --check --ignore-missing checksums.txt`.
   Check that **your archive** is listed with `OK` before extracting it.
3. Extract the archive and open the extracted directory. Install kvn,
   the matching core and the license files together.

```bash
sudo install -Dm755 kvn /opt/kvn/kvn
sudo cp -R cores /opt/kvn/
sudo install -Dm644 -t /opt/kvn LICENSE sing-box.LICENSE sing-box.SOURCE GPL-3.0.txt
sudo setcap cap_net_admin,cap_net_raw+ep "$(readlink -e /opt/kvn/cores/sing-box)"
```

Run as your regular user.

```bash
/opt/kvn/kvn doctor
/opt/kvn/kvn
```

To upgrade, stop the running daemon with `Ctrl+C` in the TUI, then repeat
the steps with the new archive. This briefly disconnects the VPN.
