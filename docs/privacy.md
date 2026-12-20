# What kvn protects

When connected, kvn routes IPv4 traffic according to the active mode.
**Direct destinations and some DNS queries can leave outside the tunnel,
even with the kill switch enabled.**

| Who | What they can see |
|---|---|
| Local network and internet provider | VPN server address, traffic volume, direct destinations and unencrypted direct DNS queries |
| VPN operator | Destinations reached through the tunnel and any unencrypted traffic leaving it |
| DNS resolver | Names it resolves and the source IP of each query |

## Routing modes

- **Global** sends internet traffic through the VPN. Your directly connected
  local network, such as your router's subnet, stays reachable directly.
  Other private networks go through the tunnel and may be unreachable.
- **Bypass** sends the selected country's domains and IP ranges, plus
  private networks, directly. Other internet traffic uses the VPN.

[Custom rules](routing.md#edit-rules) can change either policy. Missing
country lists can temporarily send more traffic through the tunnel.
A blocked connection can still generate a DNS query.

## DNS

For a site name, the first matching domain rule selects the DNS role.
Unmatched names use the mode's `final` route. The selected preset then
applies its own rules.

| Role | Source address the resolver normally sees |
|---|---|
| Proxy, including blocked names | VPN exit |
| Direct | Your public IP |
| Bootstrap, including the VPN hostname and ECH requests | Your public IP |

Using one provider for Proxy and Bootstrap can expose both addresses to it.
An IP-based VPN profile skips the server name lookup. ECH can still need a
direct key lookup unless the profile includes the keys.

### When DNS goes directly

- **System local** and local addresses use a direct path in every role.
- **HTTP, SSH, ShadowTLS, NaiveProxy and SOCKS 4/4a** cannot carry UDP.
  kvn warns and sends public UDP DNS and DNS over QUIC directly on those
  profiles. Choose a public DoH, DoT or TCP server for tunnelled lookups.
  Other UDP traffic destined for the tunnel is rejected.
- **Browser secure DNS** bypasses kvn's resolver choices and Fake-IP.
  The connection to the browser's resolver follows normal traffic rules.

A failed query stays with its selected role. Plain UDP and TCP DNS expose
names along their path. Encrypted DNS still exposes the resolver address
to the network carrying the connection.

### Why a name may be looked up twice

An IP rule can require a real address before sing-box knows which route
wins. With Fake-IP, the resolver for `final` can see the first lookup.
A later direct domain match can send the same name to Direct. A route
change after an IP match cannot undo the initial lookup.

Place domain rules above IP rules, especially with `"final": "direct"`.
Within a custom DNS preset, an IP rule-set can also send a name to both
`final_server` and the matching rule's server.

## Kill switch

The [kill switch](system-integration.md#kill-switch-setup) blocks ordinary
internet access outside the tunnel during startup, after disconnection and
even if the daemon stops. Enabling it also stops existing direct internet
connections from sending more traffic.

**Explicit direct routes still work.** sing-box marks its own packets
(`0x29a`), including VPN handshakes, direct DNS, Bypass destinations and
profile tests. The firewall allows these packets.

<details>
<summary>All firewall exceptions and limits</summary>

The [nftables rules](../contrib/killswitch.nft) allow loopback, `kvn*`
interfaces, marked output and the following traffic.

- Private IPv4 ranges `10.0.0.0/8`, `172.16.0.0/12` and `192.168.0.0/16`.
- IPv6 ranges `fc00::/7` and `fe80::/10`. Outside loopback and `kvn*`,
  outbound traffic to the default Fake-IP range `fc00::/18` is dropped
  before the mark and LAN checks. A custom range inside the LAN exceptions
  does not automatically get that protection.
- ICMP, ICMPv6, DHCP and DHCPv6.
- Incoming replies on established and related connections.

Ordinary outbound traffic to `169.254.0.0/16`, `100.64.0.0/10` and
multicast discovery services such as mDNS is blocked. Forwarded traffic
from containers and VMs may leave only through `kvn*`. The firewall allows
established and related replies back from those interfaces.

</details>

## IPv4 only

The tunnel carries IPv4. While connected, kvn blocks IPv6 internet traffic,
including for direct routes, and returns no IPv6 addresses to applications.
IPv6-only sites are unreachable.

Your VPN server and direct DNS servers must be reachable over IPv4.
A public resolver reached through the tunnel can use IPv6 if the exit supports it.

## Requests kvn makes itself

Subscription and rule-set downloads follow the active routes. While
disconnected they go directly unless the kill switch is on, in which
case they wait.

| Request | Destination and data |
|---|---|
| Rule-set update | Configured list URLs, by default SagerNet lists on `raw.githubusercontent.com` |
| Subscription update | Provider URL with `User-Agent: kvn/<version>` and optional [device headers](profiles.md#device-identification) |
| Manual latency test | Each tested VPN server directly, then the [probe endpoint](profiles.md#test-latency) through that server |

## Check for IPv6 traffic

<details>
<summary>Test with a known working IPv6 address and a packet capture</summary>

This test requires a direct connection first. Skip it if you cannot safely
disconnect and turn off the kill switch. The test service will see your IP.

1. With the VPN disconnected and kill switch off, run `dig +short AAAA ifconfig.co`.
   Use one returned address in place of `ADDRESS` below. The request must
   succeed for the comparison to be meaningful.

   ```bash
   curl -6 --resolve 'ifconfig.co:443:[ADDRESS]' https://ifconfig.co
   ```

2. Restore the kill switch if you use it, connect the VPN and monitor your
   physical interface in another terminal. Replace `INTERFACE` with its
   name and `ADDRESS` with the same IPv6 address, without brackets.

   ```bash
   sudo tcpdump -n -i INTERFACE host ADDRESS
   ```

3. Repeat the same pinned request. It should fail with no packets to that
   address on the physical interface. With the kill switch enabled, repeat
   during reconnect and after disconnect. Without it, normal routing resumes
   when sing-box stops.

</details>
