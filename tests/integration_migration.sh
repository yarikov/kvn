set -euo pipefail

old=kvn-tui-killswitch.service
new=kvn-killswitch.service
mkdir -p run etc/{sudoers.d,systemd/system,polkit-1/rules.d,kvn-tui} usr/lib/kvn-tui
touch "etc/systemd/system/$old" etc/kvn-tui/killswitch.nft etc/sudoers.d/kvn-tui-killswitch
echo 'subject.isInGroup("kvn-tui")' > etc/polkit-1/rules.d/49-kvn-tui.rules

getent() {
    if [[ "$1" == passwd ]]; then
        echo 'bob:x:1001:456::/:/bin/bash'
        return
    fi
    [[ -e "$2.group" ]] || return 2
    cat "$2.group"
}

groupmod() {
    [[ "$1" == -n && ! -f fail-rename ]] || return 1
    sed "s/^$3:/$2:/" "$3.group" > "$2.group"
    rm "$3.group"
}

groupadd() {
    [[ "$1" == --system && "$2" == --users && ! -e "$4.group" ]] || return 1
    echo "$4:x:789:$3" > "$4.group"
}

systemctl() {
    local unit=${!#}
    case "$1" in
        show) if [[ -e "$unit.active" ]]; then echo active; else echo inactive; fi ;;
        is-enabled) if [[ -e "$unit.enabled" ]]; then echo enabled; else echo disabled; return 1; fi ;;
        is-active) [[ -e "$unit.active" ]] || return 3 ;;
        enable) touch "$unit.enabled" ;;
        disable) rm -f "$unit.enabled" ;;
        start) touch "$unit.active" ;;
        stop)
            if [[ "$unit" == kvn-tui-killswitch.service ]]; then
                [[ -e kvn-killswitch.service.active && ! -e fail-stop ]] || return 1
            fi
            rm -f "$unit.active"
            ;;
        reload|daemon-reload) ;;
        *) return 1 ;;
    esac
}

nft() {
    case "$*" in
        "-c -f "*) return 0 ;;
        "list table inet kvn_killswitch") [[ -e kvn-killswitch.service.active && ! -e fail-table ]] ;;
        "list table inet kvn_tui_killswitch") [[ -e kvn-tui-killswitch.service.active ]] ;;
        *) return 1 ;;
    esac
}

visudo() { return 0; }
export -f getent groupmod groupadd systemctl nft visudo

migrate() {
    bash -c "$migration" migrate "$polkit" "$switch" "$setup_polkit" "$setup_switch" "$rule" "$helper" "$ruleset" "$unit_file" "$sudoers" refresh
}

polkit=1
switch=1
echo 'kvn-tui:x:456:alice' > kvn-tui.group
if [[ "$scenario" == polkit-only ]]; then
    switch=0
    echo 'other core' > etc/polkit-1/rules.d/49-kvn-xray.rules
    rm "etc/systemd/system/$old" etc/kvn-tui/killswitch.nft etc/sudoers.d/kvn-tui-killswitch usr/lib/kvn-tui/killswitch-helper.sh
elif [[ "$scenario" == switch-only ]]; then
    polkit=0
    rm etc/polkit-1/rules.d/49-kvn-tui.rules
fi
if [[ "$scenario" == conflict ]]; then
    echo 'kvn-sing-box:x:789:carol' > kvn-sing-box.group
    if migrate; then exit 1; fi
    grep -qx 'kvn-sing-box:x:789:carol' kvn-sing-box.group
    [[ -e kvn-tui.group && ! -e etc/sudoers.d/kvn-killswitch ]]
    rm kvn-sing-box.group
fi
if [[ "$active" == 1 ]]; then touch "$old.active"; fi
if [[ "$enabled" == 1 ]]; then touch "$old.enabled"; fi
if [[ "$scenario" == fail-* ]]; then
    touch "$scenario"
    if migrate; then exit 1; fi
    [[ -e "$old.active" && -e "etc/systemd/system/$old" ]]
    if [[ "$scenario" == fail-stop ]]; then
        [[ -e "$new.active" && -e kvn-sing-box.group ]]
    else
        [[ ! -e run/kvn-sing-box-reboot-required ]]
        [[ ! -e "$new.active" && ! -e "$new.enabled" && -e kvn-tui.group ]]
        [[ -e etc/polkit-1/rules.d/49-kvn-tui.rules && -e etc/sudoers.d/kvn-tui-killswitch ]]
    fi
    rm "$scenario"
fi
migrate
[[ ! -e kvn-tui.group && ! -e etc/polkit-1/rules.d/49-kvn-tui.rules ]]
if (( polkit && switch )); then
    [[ -e run/kvn-sing-box-reboot-required ]]
else
    [[ ! -e run/kvn-sing-box-reboot-required ]]
fi
case "$scenario" in
    polkit-only)
        grep -qx 'other core' etc/polkit-1/rules.d/49-kvn-xray.rules
        grep -qx 'kvn-sing-box:x:456:alice' kvn-sing-box.group
        [[ ! -e kvn-killswitch.group && ! -e etc/sudoers.d/kvn-killswitch ]]
        exit 0 ;;
    switch-only)
        [[ ! -e kvn-sing-box.group && ! -e etc/polkit-1/rules.d/49-kvn-sing-box.rules ]]
        grep -qx 'kvn-killswitch:x:456:alice' kvn-killswitch.group ;;
    *)
        grep -qx 'kvn-killswitch:x:456:alice' kvn-killswitch.group
        grep -qx 'kvn-sing-box:x:789:alice,bob' kvn-sing-box.group ;;
esac
[[ ! -e "$old.active" && ! -e "$old.enabled" && ! -e "etc/systemd/system/$old" ]]
[[ ! -e etc/kvn-tui/killswitch.nft && ! -e etc/sudoers.d/kvn-tui-killswitch ]]
[[ usr/lib/kvn-tui/killswitch-helper.sh -ef usr/lib/kvn/killswitch-helper.sh ]]
if [[ "$active" == 1 ]]; then [[ -e "$new.active" ]]; else [[ ! -e "$new.active" ]]; fi
if [[ "$enabled" == 1 ]]; then [[ -e "$new.enabled" ]]; else [[ ! -e "$new.enabled" ]]; fi
