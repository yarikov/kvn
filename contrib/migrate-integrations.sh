#!/bin/bash
set -euo pipefail

if (( EUID != 0 )); then
    echo "Migrating system integrations requires root privileges." >&2
    exit 1
fi

OLD_UNIT=kvn-tui-killswitch.service
UNIT=kvn-killswitch.service
OLD_HELPER=/usr/lib/kvn-tui/killswitch-helper.sh
HELPER=../kvn/killswitch-helper.sh
OLD_RULE=/etc/polkit-1/rules.d/49-kvn-tui.rules
OLD_SUDOERS=/etc/sudoers.d/kvn-tui-killswitch
OLD_RULESET=/etc/kvn-tui/killswitch.nft
OLD_UNIT_FILE=/etc/systemd/system/$OLD_UNIT
MIGRATE_POLKIT=$1
MIGRATE_SWITCH=$2
SETUP_POLKIT=$3
SETUP_SWITCH=$4

unit_active() {
    local state
    state=$(systemctl show --property=ActiveState --value "$1")
    case "$state" in
        active) echo 1 ;;
        inactive|failed) echo 0 ;;
        *) echo "Cannot migrate $1 in state '$state'." >&2; return 1 ;;
    esac
}

unit_enabled() {
    local state
    if [[ ! -e /etc/systemd/system/$1 ]]; then
        echo disabled
        return
    fi
    state=$(systemctl is-enabled "$1") || [[ "$state" == disabled || "$state" == not-found ]]
    case "$state" in
        enabled|enabled-runtime) echo "$state" ;;
        disabled|not-found) echo disabled ;;
        *) echo "Cannot migrate $1 in state '$state'." >&2; return 1 ;;
    esac
}

group_members() {
    local entry gid members
    entry=$(getent group "$1") || return 1
    IFS=: read -r _ _ gid members <<< "$entry"
    [[ "$gid" =~ ^[0-9]+$ ]] || return 1
    {
        tr ',' '\n' <<< "$members"
        getent passwd | awk -F: -v gid="$gid" '$4 == gid {print $1}'
    } | sed '/^$/d' | sort -u | paste -sd,
}

copy_members() {
    local source=$1 target=$2 members existing
    members=$(group_members "$source")
    if getent group "$target" >/dev/null; then
        existing=$(group_members "$target")
        if [[ "$members" != "$existing" ]]; then
            echo "Conflicting membership in $source and $target. Resolve it before refreshing." >&2
            exit 1
        fi
    elif [[ -n "$members" ]]; then
        groupadd --system --users "$members" "$target"
    else
        groupadd --system "$target"
    fi
}

require_group() {
    if getent group "$1" >/dev/null; then return; fi
    if [[ "$mode" != setup ]]; then
        echo "Missing integration group $1. Run sudo kvn setup for the installed integrations." >&2
        exit 1
    fi
    groupadd --system "$1"
}

mode=${10}
rename_to=
if getent group kvn-tui >/dev/null; then
    rename_to=kvn-sing-box
    if (( MIGRATE_SWITCH )); then rename_to=kvn-killswitch; fi
    if getent group "$rename_to" >/dev/null; then
        echo "Both kvn-tui and $rename_to exist. Resolve the group conflict before refreshing." >&2
        exit 1
    fi
    if (( MIGRATE_POLKIT && MIGRATE_SWITCH )); then
        copy_members kvn-tui kvn-sing-box
    fi
else
    if (( MIGRATE_POLKIT )); then require_group kvn-sing-box; fi
    if (( MIGRATE_SWITCH )); then require_group kvn-killswitch; fi
fi

if (( MIGRATE_SWITCH )); then
    active=0
    if [[ -e "$OLD_UNIT_FILE" ]]; then active=$(unit_active "$OLD_UNIT"); fi
    enabled=$(unit_enabled "$OLD_UNIT")
    KVN_SETUP_REFRESH=1 bash -c "$SETUP_SWITCH" setup-killswitch.sh "$6" "$7" "$8" "$9"
fi
if (( MIGRATE_POLKIT )); then
    KVN_SETUP_REFRESH=1 bash -c "$SETUP_POLKIT" setup-polkit.sh "$5"
fi

started=0
enabled_new=0
rollback() {
    if (( started )); then systemctl stop "$UNIT" || true; fi
    if (( enabled_new )); then systemctl disable "${enable_args[@]}" "$UNIT" || true; fi
    if (( MIGRATE_SWITCH )); then rm -f -- "$OLD_HELPER.next"; fi
}
trap rollback EXIT

if (( MIGRATE_SWITCH )); then
    enable_args=()
    if [[ "$enabled" == enabled-runtime ]]; then enable_args+=(--runtime); fi
    current_enabled=$(unit_enabled "$UNIT")
    if [[ "$enabled" != disabled && "$current_enabled" == disabled ]]; then
        systemctl enable "${enable_args[@]}" "$UNIT"
        enabled_new=1
    fi
    if (( active )); then
        current_active=$(unit_active "$UNIT")
        if (( !current_active )); then
            systemctl start "$UNIT"
            started=1
        fi
        [[ $(unit_active "$UNIT") == 1 ]]
        nft list table inet kvn_killswitch >/dev/null
    fi
    if [[ -e "$OLD_HELPER" || -L "$OLD_HELPER" ]]; then
        ln -sfnT -- "$HELPER" "$OLD_HELPER.next"
    fi
fi

if [[ -n "$rename_to" ]]; then
    groupmod -n "$rename_to" kvn-tui
fi
trap - EXIT

if [[ "$rename_to" == kvn-killswitch ]] && (( MIGRATE_POLKIT )); then
    touch /run/kvn-sing-box-reboot-required || echo "Reboot before opening kvn to activate kvn-sing-box." >&2
fi
if (( MIGRATE_POLKIT )); then
    rm -f -- "$OLD_RULE"
fi
if (( MIGRATE_SWITCH )); then
    if [[ -L "$OLD_HELPER.next" ]]; then
        mv -Tf -- "$OLD_HELPER.next" "$OLD_HELPER"
    fi
    rm -f -- "$OLD_SUDOERS"
    if [[ "$enabled" != disabled ]]; then
        systemctl disable "${enable_args[@]}" "$OLD_UNIT"
    fi
    if (( active )); then
        systemctl stop "$OLD_UNIT"
    fi
    if nft list table inet kvn_tui_killswitch >/dev/null 2>&1; then
        nft list table inet kvn_killswitch >/dev/null
        nft delete table inet kvn_tui_killswitch
    fi
    rm -f -- "$OLD_RULESET" "$OLD_UNIT_FILE"
    rmdir /etc/kvn-tui 2>/dev/null || true
    systemctl daemon-reload
fi

if [[ -e /run/kvn-sing-box-reboot-required && ${KVN_PACKAGE_REFRESH:-0} != 1 ]]; then
    echo "Reboot before opening kvn to activate kvn-sing-box and avoid repeated DNS password prompts."
fi
