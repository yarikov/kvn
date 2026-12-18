#!/usr/bin/env bash
set -euo pipefail

project_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
destination=${1:?Usage: fetch-sing-box.sh DESTINATION}
source "$project_dir/contrib/sing-box-meta.sh"
version=$_sing_box_version
arch=$(uname -m)
case $arch in
    x86_64) archive=$_x86_64_archive; sha256=$_x86_64_sha256 ;;
    aarch64) archive=$_aarch64_archive; sha256=$_aarch64_sha256 ;;
    *) echo "Unsupported sing-box architecture: $arch" >&2; exit 1 ;;
esac
release="https://github.com/SagerNet/sing-box"

work_dir=$(mktemp -d)
trap 'rm -rf -- "$work_dir"' EXIT
curl -fsSLo "$work_dir/$archive" "$release/releases/download/v$version/$archive"
printf '%s  %s\n' "$sha256" "$work_dir/$archive" | sha256sum --check

mkdir -p "$destination"
tar -xzf "$work_dir/$archive" -C "$destination" --strip-components=1
info=$("$destination/sing-box" version)
printf '%s\n' "$info"
[[ ${info%%$'\n'*} == "sing-box version $version" ]]
