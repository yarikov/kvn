# Manual installation from a release archive

Download the archive for your architecture and `checksums.txt` from
[GitHub Releases](https://github.com/yarikov/kvn/releases). Verify the archive
against `checksums.txt` and extract it. From the extracted directory, install
both binaries under `/opt/kvn`. This installation starts the daemon on demand.

```bash
sudo install -Dm755 kvn /opt/kvn/kvn
sudo cp -R cores /opt/kvn/
sudo install -Dm644 -t /opt/kvn LICENSE sing-box.LICENSE sing-box.SOURCE GPL-3.0.txt
sudo setcap cap_net_admin,cap_net_raw+ep "$(readlink -e /opt/kvn/cores/sing-box)"
/opt/kvn/kvn
```
