#!/bin/bash
set -euo pipefail

UNIT="kvn-killswitch.service"
RULESET="/etc/kvn/killswitch.nft"
HELPER="/usr/lib/kvn/killswitch-helper.sh"
UNIT_FILE="/etc/systemd/system/$UNIT"
SUDOERS="/etc/sudoers.d/kvn-killswitch"
POLKIT_RULE="/etc/polkit-1/rules.d/49-kvn-sing-box.rules"
GROUP_NAME="kvn-killswitch"
OLD_UNIT=kvn-tui-killswitch.service
OLD_HELPER=/usr/lib/kvn-tui/killswitch-helper.sh
OLD_RULESET=/etc/kvn-tui/killswitch.nft
OLD_SUDOERS=/etc/sudoers.d/kvn-tui-killswitch
OLD_UNIT_FILE=/etc/systemd/system/$OLD_UNIT
STAMP_FILE="/var/lib/kvn/integrations/killswitch-sudoers.sha256"

cleanup_group_if_unused() {
    if grep -Fqs "isInGroup(\"$GROUP_NAME\")" "$POLKIT_RULE" /etc/polkit-1/rules.d/49-kvn-tui.rules; then
        echo "The '$GROUP_NAME' group was preserved because the polkit rule still uses it."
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
    echo "This cleanup must be run as root (e.g. sudo kvn clean --killswitch)" >&2
    exit 1
fi

USER_NAME="${SUDO_USER:-}"
if [[ -z "$USER_NAME" || "$USER_NAME" == "root" ]] || ! id "$USER_NAME" >/dev/null 2>&1; then
    echo "Could not identify a non-root invoking user; run this command via sudo." >&2
    exit 1
fi

remove_unit() {
    local unit=$1 status
    if systemctl is-active --quiet "$unit"; then
        systemctl disable --now "$unit"
        if systemctl is-active --quiet "$unit"; then
            echo "Failed to stop $unit; refusing to remove its files." >&2
            exit 1
        fi
    else
        status=$?
        if (( status != 3 && status != 4 )); then exit "$status"; fi
        if [[ -e /etc/systemd/system/$unit ]]; then
            systemctl disable "$unit"
        fi
    fi
}

has_installation=0
if [[ -e "$UNIT_FILE" || -e "$RULESET" || -e "$SUDOERS" || -e "$HELPER" || -e "$STAMP_FILE" ]]; then
    has_installation=1
fi
if [[ -e "$OLD_UNIT_FILE" || -e "$OLD_RULESET" || -e "$OLD_SUDOERS" || -e "$OLD_HELPER" ]]; then
    if [[ -e "$OLD_SUDOERS" ]] && getent group kvn-tui >/dev/null; then GROUP_NAME=kvn-tui; fi
    has_installation=1
    remove_unit "$OLD_UNIT"
fi
remove_unit "$UNIT"

# Remove a table left behind after a prior interrupted service stop.
nft delete table inet kvn_tui_killswitch >/dev/null 2>&1 || true
nft delete table inet kvn_killswitch >/dev/null 2>&1 || true

rm -f -- "$OLD_SUDOERS" "$OLD_HELPER" "$OLD_HELPER.next" "$OLD_UNIT_FILE" "$OLD_RULESET"
rmdir /usr/lib/kvn-tui /etc/kvn-tui 2>/dev/null || true
rm -f -- "$SUDOERS" "$HELPER" "$UNIT_FILE" "$RULESET" "$STAMP_FILE"
rmdir /usr/lib/kvn 2>/dev/null || true
rmdir /etc/kvn 2>/dev/null || true
rmdir /var/lib/kvn/integrations 2>/dev/null || true
systemctl daemon-reload
systemctl reset-failed "$UNIT" >/dev/null 2>&1 || true

echo "Removed kvn kill-switch system integration."
if (( has_installation )); then cleanup_group_if_unused; fi
