#!/bin/bash
set -euo pipefail

RULE_FILE="/etc/polkit-1/rules.d/49-kvn-sing-box.rules"
KILLSWITCH_SUDOERS="/etc/sudoers.d/kvn-killswitch"
GROUP_NAME="kvn-sing-box"
OLD_RULE=/etc/polkit-1/rules.d/49-kvn-tui.rules
STAMP_FILE="/var/lib/kvn/integrations/polkit.sha256"

cleanup_group_if_unused() {
    if grep -qs "^[[:space:]]*%${GROUP_NAME}[[:space:]]" "$KILLSWITCH_SUDOERS" /etc/sudoers.d/kvn-tui-killswitch; then
        echo "The '$GROUP_NAME' group was preserved because the kill switch still uses it."
        return
    fi
    if ! getent group "$GROUP_NAME" >/dev/null; then
        echo "The '$GROUP_NAME' group is not present."
        return
    fi
    if groupdel "$GROUP_NAME"; then
        echo "Removed unused '$GROUP_NAME' group and its membership records."
    else
        echo "Warning: could not remove unused '$GROUP_NAME' group; remove it manually." >&2
    fi
}

if [[ $EUID -ne 0 ]]; then
    echo "This cleanup must be run as root (e.g. sudo kvn clean --polkit)" >&2
    exit 1
fi

USER_NAME="${SUDO_USER:-}"
if [[ -z "$USER_NAME" || "$USER_NAME" == "root" ]] || ! id "$USER_NAME" >/dev/null 2>&1; then
    echo "Could not identify a non-root invoking user; run this command via sudo." >&2
    exit 1
fi

if [[ ! -e "$OLD_RULE" && ! -e "$RULE_FILE" && ! -e "$STAMP_FILE" ]]; then
    echo "kvn polkit rule is not installed."
    exit 0
fi
rm -f -- "$STAMP_FILE" /run/kvn-sing-box-reboot-required
rmdir /var/lib/kvn/integrations 2>/dev/null || true
if [[ -e "$OLD_RULE" ]]; then
    if [[ ! -e "$RULE_FILE" ]] && grep -Fq 'isInGroup("network")' "$OLD_RULE"; then
        GROUP_NAME=
    elif getent group kvn-tui >/dev/null && grep -Fq 'isInGroup("kvn-tui")' "$OLD_RULE"; then
        GROUP_NAME=kvn-tui
    fi
    rm -- "$OLD_RULE"
    echo "Removed $OLD_RULE"
fi
if [[ -e "$RULE_FILE" ]]; then
    rm -- "$RULE_FILE"
    echo "Removed $RULE_FILE"
fi

if [[ -n "$GROUP_NAME" ]]; then cleanup_group_if_unused; fi
