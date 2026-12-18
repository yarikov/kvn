#!/usr/bin/env bash
set -euo pipefail

kvn_version=${1:?Usage: package-release.sh VERSION CORE_DIR [OUTPUT_DIR]}
core_dir=${2:?Missing verified core directory}
output=${3:-.}
arch=$(uname -m)
name="kvn-$kvn_version-$arch-linux"
stage=$(mktemp -d)
trap 'rm -rf -- "$stage"' EXIT

source contrib/sing-box-meta.sh
version=$_sing_box_version
[[ $(target/release/kvn --version) == "kvn $kvn_version" ]]
package="$stage/$name"
mkdir -p "$package/cores/$version"
cp target/release/kvn contrib/kvn.service LICENSE "$package/"
ln -s kvn "$package/kvn-tui"
ln -s kvn.service "$package/kvn-tui.service"
cp assets/icons/{kvn.svg,papercraft.svg.tpl,arcade.svg.tpl} "$package/"
cp "$core_dir"/{sing-box,libcronet.so} "$package/cores/$version/"
ln -s "$version/sing-box" "$package/cores/sing-box"
cp "$core_dir/LICENSE" "$package/sing-box.LICENSE"
gpl_license=/usr/share/common-licenses/GPL-3
if [[ ! -r $gpl_license ]]; then
    gpl_license=/usr/share/licenses/spdx/GPL-3.0-or-later.txt
fi
cp "$gpl_license" "$package/GPL-3.0.txt"
printf 'sing-box %s\nhttps://github.com/SagerNet/sing-box/tree/v%s\n' \
    "$version" "$version" > "$package/sing-box.SOURCE"

mkdir -p "$output"
tar -czf "$output/$name.tar.gz" -C "$stage" "$name"
if [[ $arch == x86_64 ]]; then
    cp "$output/$name.tar.gz" "$output/kvn-tui-$kvn_version-$arch-linux.tar.gz"
fi
