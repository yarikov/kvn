set -euo pipefail

source /dev/stdin <<< "$installer"
setcap() { return 0; }
pgrep() { return 0; }
kvn() {
    [[ "$*" == "refresh --killswitch --polkit --if-outdated" && "$KVN_PACKAGE_REFRESH" == 1 ]] || return 1
    case "$refresh" in
        migrate) touch run/kvn-sing-box-reboot-required ;;
        fail) return 1 ;;
        current) ;;
    esac
}

unset NO_COLOR
export TERM=xterm-256color
mkdir -p run usr/share/licenses/kvn-tui-bin
refresh=current
notice=$(post_install)
[[ "$notice" == *"systemctl --user enable --now kvn.service"*"reboot once after setup"* && "$notice" != *"reboot to finish the kvn upgrade"* ]]

for hook in post_install post_upgrade; do
    refresh=migrate
    notice=$("$hook")
    [[ "$notice" == *$'\nACTION REQUIRED: reboot to finish the kvn upgrade\n'* && "$notice" != *"systemctl --user restart"* ]]
    refresh=current
    notice=$(post_install)
    [[ "$notice" == *"repeated password prompts"* && "$notice" != *"systemctl --user restart"* ]]
    rm run/kvn-sing-box-reboot-required
done

touch usr/share/licenses/kvn-tui-bin/LICENSE
refresh=migrate
notice=$(post_upgrade)
[[ "$notice" == *"yay -S kvn-bin"*"ACTION REQUIRED: reboot to finish the kvn upgrade"* ]]
rm run/kvn-sing-box-reboot-required
refresh=current
notice=$(post_upgrade)
[[ "$notice" == *"systemctl --user restart kvn.service"* && "$notice" != *"reboot to finish the kvn upgrade"* ]]
refresh=fail
notice=$(post_upgrade)
[[ "$notice" == *"kvn doctor"* && "$notice" != *"systemctl --user restart"* ]]

notice_uses_color() { return 0; }
notice=$(print_action_required 'reboot to finish the kvn upgrade')
[[ "$notice" == $'\033[1;31mACTION REQUIRED\033[0m: reboot to finish the kvn upgrade' ]]
