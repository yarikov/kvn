#!/usr/bin/env bash
set -euo pipefail

version=${1:?Usage: arch-container.sh KVN_VERSION ASSET_DIR}
assets=${2:?Missing asset directory}
arch=$(uname -m)
asset="kvn-$version-$arch-linux.tar.gz"
(cd "$assets" && sha256sum --check checksums.txt)
work=$(mktemp -d)
machine="kvn-check-$$"
root="$work/root"
cleanup() {
    sudo machinectl terminate "$machine" 2>/dev/null || true
    if [[ -n ${boot_pid:-} ]]; then
        wait "$boot_pid" || true
    fi
    docker rm -f "$machine" >/dev/null 2>&1 || true
    sudo rm -rf -- "$work"
}
trap cleanup EXIT

image=archlinux:base
if [[ $arch == aarch64 ]]; then
    archive=ArchLinuxARM-aarch64-latest.tar.gz
    key=68B3537F39A313B3E574D06777193F152BDBE6A6
    mkdir -m700 "$work/gpg"
    gpg --homedir "$work/gpg" --keyserver hkps://keyserver.ubuntu.com --recv-keys "$key"
    for file in "$archive" "$archive.sig"; do
        curl -fLsS --retry 3 "https://de3.mirror.archlinuxarm.org/os/$file" -o "$work/$file"
    done
    gpg --homedir "$work/gpg" --export "$key" > "$work/arm.gpg"
    gpgv --keyring "$work/arm.gpg" "$work/$archive.sig" "$work/$archive"
    image=$(docker import "$work/$archive")
fi
docker run --name "$machine" "$image" /bin/bash -ec '
    pacman_flags=()
    if [[ $(uname -m) == aarch64 ]]; then
        pacman-key --init
        pacman-key --populate archlinuxarm
        pacman_flags+=(--disable-sandbox-filesystem)
        echo "Server = https://de3.mirror.archlinuxarm.org/\$arch/\$repo" > /etc/pacman.d/mirrorlist
    fi
    pacman -Syu --noconfirm --needed "${pacman_flags[@]}" systemd dbus-broker-units iproute2 base-devel jq dnsmasq polkit
    truncate -s 0 /etc/machine-id
'
mkdir "$root"
docker export "$machine" | sudo tar -xpf - -C "$root"

mkdir -p "$work/guest/candidate"
cp "$assets/$asset" "$work/guest/candidate/"
bash pkg/aur/prepare-package.sh kvn-bin "$version" "$assets/checksums.txt" "$work/guest/candidate"
source contrib/sing-box-meta.sh
cp tests/release/arch-package.sh "$work/guest/"
sudo cp -R "$work/guest" "$root/var/tmp/kvn-release-check"

[[ -c /dev/net/tun ]] || sudo modprobe tun
sudo systemd-nspawn --quiet --directory="$root" --machine="$machine" --boot \
    --link-journal=no --resolv-conf=off --private-network --bind=/dev/net/tun --property="DeviceAllow=/dev/net/tun rwm" \
    --capability=CAP_NET_ADMIN,CAP_SYS_PTRACE --console=pipe &
boot_pid=$!
for (( attempt = 0; attempt < 60; attempt++ )); do
    kill -0 "$boot_pid"
    if sudo systemctl -M "$machine" is-active --quiet multi-user.target 2>/dev/null; then
        break
    fi
    sleep 1
done
sudo systemd-run -M "$machine" --wait --pipe /bin/bash /var/tmp/kvn-release-check/arch-package.sh "$_sing_box_version"
