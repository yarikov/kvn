#!/usr/bin/env bash
set -Eeuo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")"
[[ $(systemd-detect-virt --container) == systemd-nspawn ]]
[[ $PWD == /var/tmp/kvn-release-check ]]
version=${1:?Missing expected sing-box version}
user=kvn-smoke
kvn_home="/home/$user"
core=/usr/lib/kvn/cores/$version/sing-box
profile_id=9415ed78-ef6c-416b-94bc-830c0f13e729

diagnose_failure() {
    local result=$?
    if (( result != 0 )); then
        resolvectl status >&2 || true
        if [[ -n ${runtime:-} && -f $runtime/resolvectl.log ]]; then
            cat "$runtime/resolvectl.log" >&2
        fi
        journalctl -b --no-pager -n 100 _SYSTEMD_USER_UNIT=kvn.service \
            + _SYSTEMD_UNIT=systemd-resolved.service + _SYSTEMD_UNIT=polkit.service >&2 || true
        tail -n 40 "$kvn_home"/.local/state/kvn/logs/*.log >&2 || true
        tail -n 40 proxy.log >&2 || true
    fi
}
trap diagnose_failure EXIT
trap 'printf "Failed at line %s: %s\n" "$LINENO" "$BASH_COMMAND" >&2' ERR

ip link add uplink type veth peer name kvn-probe
ip link set kvn-probe up
ip link set uplink up
ip address add 198.51.100.2/24 dev uplink
ip route add default via 198.51.100.1
useradd -m "$user"
uid=$(id -u "$user")
runtime="/run/user/$uid"
as_user() {
    runuser -u "$user" -- env "XDG_RUNTIME_DIR=$runtime" \
        "DBUS_SESSION_BUS_ADDRESS=unix:path=$runtime/bus" "$@"
}

chown -R "$user:$user" candidate
(cd candidate && as_user makepkg --noconfirm)
package=$(cd candidate && as_user makepkg --packagelist)
pacman -U --noconfirm "$package"
[[ ! -e /usr/share/omarchy ]]
[[ ! -e /usr/bin/sing-box ]]
getcap "$core" | grep -Fx "$core cap_net_admin,cap_net_raw=ep"

systemctl start systemd-resolved.service polkit.service
ln -sfn /run/systemd/resolve/stub-resolv.conf /etc/resolv.conf
SUDO_USER=$user kvn setup --polkit
loginctl enable-linger "$user"
systemctl restart "user@$uid.service"
as_user systemd-run --user --pipe --wait --quiet id -Gn | grep -w kvn-sing-box

install -d -o "$user" -g "$user" "$kvn_home/.config/kvn"
cat > "$kvn_home/.config/kvn/profiles.json" <<EOF
{
  "schema_version": 9,
  "profiles": [{
    "id": "$profile_id", "name": "Release check", "address": "127.0.0.1", "port": 1080,
    "protocol": "socks", "version": "5"
  }],
  "last_connected_profile": "$profile_id"
}
EOF
cat > "$kvn_home/.config/kvn/settings.json" <<'EOF'
{
  "schema_version": 1,
  "hwid": "lnx-0123456789abcdef0123456789abcdef",
  "auto_connect": true,
  "connectivity_probe": {"enabled": false},
  "dns": {
    "current_preset": "Release check",
    "custom_presets": [{
      "name": "Release check",
      "servers": [{"tag": "fixture", "type": "tcp", "server": "192.0.2.53", "server_port": 5353}],
      "final_server": "fixture"
    }]
  }
}
EOF
chown "$user:$user" "$kvn_home"/.config/kvn/*.json

ip address add 192.0.2.53/32 dev lo
dnsmasq --no-resolv --no-hosts --bind-interfaces --listen-address=192.0.2.53 \
    --port=5353 --address=/kvn-release.example/192.0.2.42
cat > proxy.json <<'EOF'
{
  "inbounds": [{"type": "socks", "listen": "127.0.0.1", "listen_port": 1080}],
  "outbounds": [{"type": "direct", "tag": "direct"}]
}
EOF
fixture_core=(candidate/src/kvn-*/cores/"$version"/sing-box)
cmp "$core" "${fixture_core[0]}"
cmp "${core%/*}/libcronet.so" "${fixture_core[0]%/*}/libcronet.so"
"${fixture_core[0]}" run -c proxy.json > proxy.log 2>&1 &

uplink=$(ip -j route show default | jq -er '.[0].dev')
check_dns_scope() {
    local verb=$1
    shift
    as_user resolvectl --no-ask-password "$verb" kvn-probe "$@"
    if as_user resolvectl --no-ask-password "$verb" "$uplink" "$@"; then
        echo "Unexpected passwordless access to resolvectl $verb on $uplink" >&2
        exit 1
    fi
}
check_dns_scope dns 192.0.2.254
check_dns_scope domain baseline.example
check_dns_scope default-route yes
check_dns_scope dnsovertls no
check_dns_scope revert
if as_user bash -c 'pkcheck --action-id org.freedesktop.resolve1.set-domains --process $$'; then
    echo "Unexpected passwordless DNS access without an interface" >&2
    exit 1
fi

resolvectl dns "$uplink" 192.0.2.254
resolvectl domain "$uplink" baseline.example
resolvectl default-route "$uplink" yes
resolvectl dnsovertls "$uplink" no
snapshot_dns() {
    resolvectl dns
    resolvectl domain
    resolvectl default-route
    resolvectl dnsovertls
}
dns_before=$(snapshot_dns)

await_connection() {
    local state=$1 snapshot
    for (( attempt = 0; attempt < 60; attempt++ )); do
        if snapshot=$(as_user /usr/bin/kvn status --json 2>/dev/null); then
            if jq -e --arg state "$state" '.connection == $state and (.status_is_error | not)' \
                <<< "$snapshot" >/dev/null; then
                printf '%s\n' "$snapshot"
                return
            fi
            if jq -e '.connection == "Idle" and .status_is_error' <<< "$snapshot" >/dev/null; then
                break
            fi
        fi
        sleep 1
    done
    printf 'Expected %s. Last snapshot:\n' "$state" >&2
    jq '{connection, status, status_is_error, singbox_pid}' <<< "${snapshot:-null}" >&2 || true
    return 1
}

await_tunnel_dns() {
    for (( attempt = 0; attempt < 50; attempt++ )); do
        if resolvectl dns kvn0 2>/dev/null | grep -Eq ': [^[:space:]]' &&
            resolvectl domain kvn0 2>/dev/null | grep -Fq '~.'; then
            return 0
        fi
        sleep 0.2
    done
    echo "Timed out waiting for sing-box to configure DNS on kvn0" >&2
    return 1
}

install -d /run/kvn-check
cat > /run/kvn-check/resolvectl <<'EOF'
#!/usr/bin/env bash
exec 2>> "$XDG_RUNTIME_DIR/resolvectl.log"
printf 'resolvectl %s\n' "$*" >&2
exec /usr/bin/resolvectl "$@"
EOF
chmod 755 /run/kvn-check/resolvectl
as_user systemctl --user set-environment PATH=/run/kvn-check:/usr/bin SING_BOX_PATH=/does-not-exist
as_user systemctl --user start kvn.service
initial_pid=$(await_connection Connected | jq -er .singbox_pid)
group_id=$(getent group kvn-sing-box | cut -d: -f3)
grep '^Groups:' "/proc/$initial_pid/status" | grep -w "$group_id"
await_tunnel_dns

rule=/etc/polkit-1/rules.d/49-kvn-sing-box.rules
cp "$rule" expected.rules
sed -i 's/resolve1.flush-caches/resolve1.missing-action/' "$rule"
pacman -U --noconfirm "$package"
cmp expected.rules "$rule"
[[ $(await_connection Connected | jq -er .singbox_pid) == "$initial_pid" ]]
as_user systemctl --user restart kvn.service
singbox_pid=$(await_connection Connected | jq -er .singbox_pid)
await_tunnel_dns
[[ $singbox_pid != "$initial_pid" ]]
[[ $(cat "/proc/$singbox_pid/comm") == sing-box ]]
[[ $(readlink "/proc/$singbox_pid/exe") == "$core" ]]
[[ $(awk '/^Uid:/ { print $2 }' "/proc/$singbox_pid/status") == "$uid" ]]
as_user "$core" check -c "$runtime/kvn/sing-box.json"
as_user env SING_BOX_PATH=/does-not-exist /usr/bin/kvn doctor | tee doctor.log
grep -F "polkit DNS setup is ready for kvn tunnels" doctor.log
as_user resolvectl flush-caches
grep -F "sing-box at $core (version $version)" doctor.log
ip link show kvn0

as_user resolvectl query --cache=no -4 -i kvn0 kvn-release.example | grep -F '192.0.2.42'
grep -F 'connection to 192.0.2.53:5353' proxy.log

as_user /usr/bin/kvn disconnect
await_connection Idle > /dev/null
for (( attempt = 0; attempt < 30; attempt++ )); do
    if ! ip link show kvn0 >/dev/null 2>&1 && [[ $(snapshot_dns) == "$dns_before" ]]; then
        break
    fi
    sleep 1
done
[[ ! -e /sys/class/net/kvn0 ]]
diff -u <(printf '%s\n' "$dns_before") <(snapshot_dns)
