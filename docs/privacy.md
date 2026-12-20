# What kvn protects

kvn hides your traffic from the local network and your internet provider by
sending it through a VPN server. This page explains which traffic goes through
the tunnel, which deliberately does not, and what the network can still see.

- [Routing modes](#routing-modes)
- [DNS](#dns)
- [Kill switch](#kill-switch)
- [IPv4 only](#ipv4-only)
- [What the network still sees](#what-the-network-still-sees)
- [Requests kvn makes itself](#requests-kvn-makes-itself)
- [Known limitations](#known-limitations)
- [Checking it yourself](#checking-it-yourself)

## Routing modes

The routing mode decides which traffic uses the tunnel. Change it in
**Settings › Routing** (`Space r`): the **Mode** row offers every mode of
`routing.json`. The first-run tour adds Bypass for the country you choose.
Only remains available in migrated or manually created modes.

| Mode | Through the VPN | Directly, past the VPN |
|------|-----------------|------------------------|
| Global | All IPv4 traffic | Only the local network your computer is directly connected to |
| Bypass (`bypass_ru`, …) | All IPv4 traffic except the region's sites | The region's sites and IP addresses, and your local network |
| Only (`only_ru`, …) | Only the region's sites | Everything else, including your local network |

A connection belongs to the region when its site name is on the region's list
or its address is in the region's address list. kvn reads the name from the
connection itself, so this works with fake-IP on or off; a site matched by
neither uses the tunnel in Bypass and goes directly in Only. An IP-based match can require
an additional lookup, described [below](#dns).

The region's lists are files kvn downloads. Bypass and Only never run without
them. Until they are on disk, a connection starts without the missing lists —
their traffic goes the way of everything else in the mode — and the status bar
shows the substitution; rules of your own keep working:

- Bypass becomes Global (`Bypass RU → Global`): all other traffic uses the
  tunnel, and the lists download through it, which works where the download
  site is blocked directly.
- Only becomes Direct (`Only RU → Direct`): nothing else uses the tunnel, and
  the lists download directly. Only is meant for use abroad with a server inside
  the region, so the tunnel would carry all your traffic into that country.

Either way the download also works with the kill switch on, and kvn reconnects
in the chosen mode once the lists are on disk. If the download fails, the
connection keeps the substitute until a scheduled geo update or a manual one
(`U`) brings the lists.

The local network your computer is directly connected to — for example
`192.168.1.0/24` with your router — is reached directly in every mode: the
system routes it before traffic reaches the tunnel. Other private addresses,
such as another network behind your router or a work network, are sent through
the VPN in Global mode, where they are usually unreachable; Bypass and Only
send every private address directly, through their `{ "ip": "private" }` rule.

Your own rules in `routing.json` — by domain, IP address or rule-set —
change what each mode sends where; the first rule that matches wins (see
[Rule-sets and modes](configuration.md#rule-sets-and-modes)). A `block` rule
refuses the connection, so nothing is sent to that site, though its name is
still looked up the way a tunnelled name is; a `disabled` rule routes
nothing, and DNS rules naming a rule-set only disabled rules use are left
out.

The tunnel carries IPv4 only; IPv6 is blocked in every mode, see
[IPv4 only](#ipv4-only).

Direct traffic leaves through your normal connection, so your provider sees
where it goes, exactly as it would without a VPN. Bypass and Only exist for
that purpose: Bypass keeps domestic sites fast and reachable, and Only reaches
services that refuse foreign IP addresses while everything else stays direct.

## DNS

Open **Settings › Routing** (`Space r`) to see the three DNS choices of
the selected mode. A provider sees each name it resolves and the source
address of the DNS connection. Choosing the same provider twice can let it
see both your public IP and the VPN exit address.

| Role | Names sent to it | Source IP normally visible to the resolver |
| --- | --- | --- |
| Proxy | Sites whose first matching domain rule uses the tunnel, blocked names, and unmatched names with `final: proxy` | VPN exit |
| Direct | Sites whose domain rule is direct and unmatched names with `final: direct` | Your public IP |
| Bootstrap | VPN hostname and any DNS request for ECH configuration | Your public IP |

For example, Bypass RU can send Russian domains to Yandex directly,
other domains to Cloudflare through the VPN and the VPN hostname to Quad9
directly. The default Bootstrap is Cloudflare. In Only RU, a matching
Russian domain uses Proxy and unmatched domains use Direct.

For a VPN hostname kvn checks that Bootstrap returns an IPv4 address before
starting the tunnel. A temporary sing-box process performs the check. The
running tunnel can ask the same resolver again when it dials the server.
An IP address skips the hostname check. ECH with embedded keys needs no
DNS key lookup. Otherwise sing-box can ask Bootstrap for the TLS name's
HTTPS record, even when the profile uses an IP. The same setup applies to
`t` and `T` profile tests. The probe goes through the tested proxy.
Tencent DoH also uses Bootstrap to resolve `doh.pub`. A custom DNS server
with a hostname uses its explicit resolver chain.

**Direct exceptions.** System local uses your system resolver outside the VPN
in every role. Local addresses, including private LAN resolvers, also use
a direct path. HTTP, SSH, ShadowTLS, NaiveProxy and SOCKS 4/4a cannot carry
UDP. With those profiles, kvn sends public UDP DNS and DoQ queries directly
to the selected servers and displays a warning. Other servers in the same
preset keep their paths. Choose DoH, DoT or TCP for a tunnelled resolver.

On profiles without UDP support, sing-box rejects other UDP traffic
bound for the tunnel. Browsers can fall back from HTTP/3 to TCP, while
UDP-only applications such as some games and voice calls can fail.
VLESS, VMess, Trojan, Shadowsocks, Hysteria 2, TUIC, AnyTLS and SOCKS5
profiles carry UDP.

The path is chosen before the query. A failed query is not redirected to a
different role or to the OS. An unreachable Bootstrap resolver can prevent
a profile from connecting. Encrypted DNS protects the question in transit.
With plain UDP or TCP, anyone on that path can read the name. The local
network can observe a direct connection to an encrypted resolver.

**Domain rules and IP rules.** A DNS query initially has a name. The first
matching domain rule chooses the role, otherwise the mode's `final` does.
Within that role the preset's rules run first. A custom DNS rule using an
IP rule-set asks its final server to check the address before sending a
matching query to the rule's server. Both can see the name.

Fake-IP returns a synthetic address for eligible lookups. When the program
connects, sing-box can recover the name. A direct domain match uses Direct
for the real address. A GeoIP or IP rule can require an earlier real address
from the resolver for `final`. A later direct domain match can therefore
send the same name to Direct as well. If only the IP matches, the route
can change after the original lookup. That lookup stays with the original
provider. Place domain rules above address rules to avoid such preliminary
queries, especially with `final: direct`.

## Kill switch

The [kill switch](../README.md#kill-switch-setup-optional) is a firewall rule
set that drops traffic leaving outside the tunnel. It protects you when kvn is
not carrying your traffic: before the tunnel is up, after it drops, or when the
daemon has stopped. Other programs then cannot reach the internet directly.

It does not override the routing decisions above. Traffic that kvn itself sends
directly — Bypass and Only destinations, the DNS
traffic described above, and the connection to the VPN server — is marked by
kvn and allowed through, because sending it directly is the purpose of those
settings.

Exactly what the kill switch lets through, besides the tunnel interface
(`kvn*`) and loopback:

- packets kvn marks (firewall mark `0x29a`), as described above;
- incoming replies on established and related connections, so the exceptions
  in this list work in both directions; a direct connection opened before the
  kill switch came on stops sending as soon as it does;
- the local network: `10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`,
  `fc00::/7` and `fe80::/10`, except `fc00::/18`, kvn's default IPv6 fake-IP
  range, so fake addresses programs still hold do not leave outside the tunnel
  (a custom `inet6_range` inside the local ranges is not covered);
- all ICMP and ICMPv6 (ping, path MTU discovery, IPv6 neighbor discovery);
- DHCP and DHCPv6, so the network connection itself keeps working.

Everything else leaving the computer is dropped — for example traffic to a
`169.254.0.0/16` link-local address, multicast and broadcast traffic such as
mDNS and SSDP, or a `100.64.0.0/10` address used by Tailscale. Traffic the
computer forwards for containers and virtual machines may leave only through
the tunnel, including connections they opened before the kill switch came on.

Latency tests (`t` / `T`) start a separate sing-box whose packets carry the
same mark, so they reach each tested VPN server directly even with the kill
switch on.

## IPv4 only

The tunnel carries IPv4 only. While kvn is connected:

- **IPv6 is blocked**, not sent around the tunnel. Programs that try an IPv6
  address get an immediate error and fall back to IPv4, so sites that offer
  both keep working; sites reachable only over IPv6 do not open.
- **The VPN server must be reachable over IPv4.** A profile whose address is
  an IPv6 address, or a name with only an IPv6 address, cannot connect.
- **Direct DNS servers must be reachable over IPv4.** This includes Bootstrap,
  Direct, local servers and any UDP exceptions. A public resolver reached
  through the tunnel can use IPv6 if the exit supports it.
- **Direct traffic is IPv4 too**: Bypass and Only destinations cannot be
  reached over IPv6.

kvn therefore answers IPv6 address lookups with no addresses, so programs do
not try IPv6 addresses they cannot use.

## What the network still sees

Even in Global mode, your provider can see:

- that you are connected to a VPN server, its address, and how much data
  flows;
- connections to Bootstrap DNS and, with plain DNS, the names requested;
- everything listed as direct for your routing mode.

The VPN server's operator sees the traffic that leaves the tunnel, as any VPN
provider does.

## Requests kvn makes itself

kvn's own downloads are ordinary traffic: while connected they go through the
tunnel (or directly, as your routing mode decides), and while disconnected
they go directly. With the kill switch on, kvn makes them only while the tunnel
is up.

- **Rule-sets** of the modes in `routing.json` are downloaded from their
  `url` — for the built-in ones `raw.githubusercontent.com` (SagerNet
  repositories) — on first use and on the `geo_routing.auto_update` schedule.
- **Subscriptions** are fetched from their URL with
  `User-Agent: kvn/<version>`. A subscription with `send_hwid` also sends
  an installation identifier, the kernel version, and the system locale; see
  [Subscriptions](configuration.md#subscriptions).
- **Latency tests** request `settings.connectivity_probe.url`
  (`https://connectivitycheck.gstatic.com/generate_204` by default) through
  each tested VPN server, only when you press `t` or `T`.

## Known limitations

- Plain `udp` DNS servers are not encrypted. Their questions are visible on
  the network they travel through.
- DNS in Settings › Routing applies to programs that use the system resolver. A browser
  with secure DNS enabled sends its own encrypted DNS requests: kvn routes them
  like any other traffic, but your DNS servers, rules and fake-IP do not apply
  to them.

## Checking it yourself

Plain `curl https://site` is not proof either way: a certificate error can
follow a connection that did leave the machine, and fake-IP hides which
address was used. Pin a real address and keep the real name instead.

First, with kvn disconnected **and the kill switch off** (it stays active
after a disconnect and would block this request), look up a real IPv6 address
of `ifconfig.co` and request it directly. If this control request fails, IPv6
connectivity without the VPN is not confirmed, and the check below proves
nothing. Looking the address up while kvn is connected may return a fake-IP
address or nothing at all.

```bash
dig +short AAAA ifconfig.co                               # kvn disconnected: pick <address>
curl -6 --resolve 'ifconfig.co:443:[<address>]' https://ifconfig.co   # should succeed
```

Then turn the kill switch back on if you use it, connect kvn, and repeat the
same request, watching your physical network interface `<interface>`:

```bash
sudo tcpdump -n -i <interface> host <address>            # in a second terminal
curl -6 --resolve 'ifconfig.co:443:[<address>]' https://ifconfig.co
```

While kvn is connected the request must fail and `tcpdump` must show no
packets to that address. With the kill switch on, the same must hold while kvn
reconnects (`r`) and after the `sing-box` process stops. Without the kill
switch, the system's normal network takes over as soon as sing-box stops, so
the request may then succeed: that is the gap the kill switch closes. The
same command with `-4` and a real IPv4 address of `ifconfig.co`, looked up
the same way while kvn and the kill switch are off (`dig +short A
ifconfig.co`), shows the VPN server's address while the tunnel works.
