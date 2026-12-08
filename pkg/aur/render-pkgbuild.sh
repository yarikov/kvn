#!/bin/bash
set -euo pipefail

package="$1"
asset="$2"
pkgdesc_suffix="$3"
version="$4"
checksums="$5"

checksum_for() {
    local tarball="${asset}-${version}-$1-linux.tar.gz"
    local checksum
    checksum=$(awk -v tarball="$tarball" '$2 == tarball { print $1 }' "$checksums")
    if [[ ! "$checksum" =~ ^[[:xdigit:]]{64}$ ]]; then
        printf 'Expected one SHA-256 checksum for %s in %s\n' "$tarball" "$checksums" >&2
        return 1
    fi
    printf '%s\n' "$checksum"
}

sha256_x86_64=$(checksum_for x86_64)
if [[ "$asset" == kvn-tui ]]; then
    architecture_edits=(-e "/^arch=/s/ 'aarch64'//" -e '/^source_aarch64=/d' -e '/^sha256sums_aarch64=/d')
else
    sha256_aarch64=$(checksum_for aarch64)
    architecture_edits=(-e "s/{{SHA256_AARCH64}}/${sha256_aarch64}/g")
fi

sed -e "s/{{PKGNAME}}/${package}/g" \
    -e "s/{{ASSET}}/${asset}/g" \
    -e "s/{{PKGDESC_SUFFIX}}/${pkgdesc_suffix}/g" \
    -e "s/{{VERSION}}/${version}/g" \
    -e "s/{{SHA256_X86_64}}/${sha256_x86_64}/g" \
    "${architecture_edits[@]}" \
    "$(dirname "${BASH_SOURCE[0]}")/PKGBUILD.bin"
