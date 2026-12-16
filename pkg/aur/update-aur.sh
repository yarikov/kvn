#!/bin/bash
set -euo pipefail

VERSION="${1:-}"
if [[ -z "$VERSION" ]]; then
    echo "Usage: $0 <version>"
    exit 1
fi

TMPDIR=$(mktemp -d)
trap 'rm -rf "$TMPDIR"' EXIT

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"

curl -fsSL "https://github.com/yarikov/kvn/releases/download/v${VERSION}/checksums.txt" -o "$TMPDIR/checksums.txt"

update_package() {
    local package="$1" asset="$2" pkgdesc_suffix="$3"

    # Generate PKGBUILD from template
    bash "$SCRIPT_DIR/render-pkgbuild.sh" "$package" "$asset" "$pkgdesc_suffix" \
        "$VERSION" "$TMPDIR/checksums.txt" > "$TMPDIR/PKGBUILD"

    # Clone AUR repo
    git clone "ssh://aur@aur.archlinux.org/${package}.git" "$TMPDIR/$package"
    cd "$TMPDIR/$package"

    cp "$TMPDIR/PKGBUILD" PKGBUILD

    # Copy .install file
    cp "${SCRIPT_DIR}/kvn.install" kvn.install

    # Generate .SRCINFO
    makepkg --printsrcinfo > .SRCINFO

    # Commit and push
    git rm --ignore-unmatch -- kvn-tui.install
    git add PKGBUILD .SRCINFO kvn.install
    if git diff --cached --quiet; then
        echo "No changes to commit for $package"
        return 0
    fi
    git commit -m "chore(release): update to v${VERSION}"
    git push origin HEAD:master
}

update_package kvn-bin kvn ""
update_package kvn-tui-bin kvn-tui " (transitional, replaced by kvn-bin)"
