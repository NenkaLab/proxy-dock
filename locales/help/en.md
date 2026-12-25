# Getting started

## What RouteDock is

RouteDock is a desktop app that runs several proxies, VPN servers and tunnels side by side. On the canvas you link **inbound** blocks (how traffic enters) to **outbound** blocks (how it leaves) with lines, and turn each card on or off. The engine is [sing-box](https://github.com/SagerNet/sing-box), which comes with the release.

## Basic ideas

- An **inbound** block accepts connections on this PC. Examples: a SOCKS5 port, an HTTP port, TUN.
- An **outbound** block is where the traffic leaves: Direct, another proxy, a tunnel, a subscription and so on.
- **Middle blocks** (Router, IF, Group, DNS, Pass-through) choose the way between inbounds and outbounds.
- A **card** is one path from an inbound block to an outbound block. Each card runs its own engine process, so one card dying does not affect the others.

## Make your first proxy

- On the **Canvas**, add an inbound block (for example SOCKS5) and an outbound block (for example Shadowsocks).
- Drag from the inbound's output pin to the outbound's input pin. Double-click a block to edit it.
- Start the card by right-clicking its inbound block → **Run**, with its switch on Home, or by clicking it in the tray menu. The card shows Starting / Running / Error (with the reason).
- **Check connection** in the editor tests the current, unsaved settings: it connects to an HTTPS site and checks that the inbound port can be opened.
- If you have a server link, paste it into the editor or add a block straight from the clipboard (see share links in the **Block types** tab).

## Use it in an app

- Right-click an inbound block → **Copy address/link for clients**, then enter it in the app's proxy settings.
  On a phone, **QR code for clients** shows the same address or link as a QR code to scan; a WireGuard server's devices have a **QR code** button for their config.
- The address is `127.0.0.1:port`. Enter it as SOCKS5 or HTTP in a browser or game launcher.
- For programs with no proxy setting (SSH, remote desktop and so on), a **port forward** inbound connects a fixed address and port for them.
- To catch every app at once, use a **TUN** inbound (needs administrator rights, see the **Block types** tab).

## Use it for the whole PC

Right-click an HTTP inbound → **Use as the PC proxy**, and it becomes the Windows system proxy while it runs. The original setting is backed up and restored when you turn it off, quit, or after a crash. If RouteDock is killed or crashes, a small guard puts it back at once, without waiting for the next start; a proxy setting you changed in the meantime is left as it is. You can also press **Restore previous** in the right-click menu of the canvas's PC block. macOS (networksetup) and Linux (GNOME, KDE) work too.

## Use it on phones and other PCs

- For Shadowsocks, Hysteria2 and WireGuard server inbounds, right-click → copy the link and put it in the app on the phone or other PC. For WireGuard you save or copy a `.conf` per device. For an OpenVPN server you save a `.ovpn` per device in the editor and open it in the OpenVPN app. A new OpenVPN card lets devices reach the internet but not your local network: turn off **Block private network destinations** in the card's local settings to allow it.
- Set the inbound address to `0.0.0.0` to let other PCs connect. Always turn on user authentication and check your firewall. An open proxy without authentication gets a warning in the log.
- To reach it from the internet, forward the port (UDP for WireGuard and Hysteria2) on your router to this PC.

## Home and the app-wide switch

- Home has a big **app-wide switch (kill switch)**. Off, every running card keeps its port open but refuses all connections and cuts the open ones. On again, traffic flows at once without a restart. Each card keeps its own on / off state, and the setting survives a restart.
- Below it you see live download and upload with totals and a 60-second graph, every card with its own on / off switch (and why one failed), the IF switches, the state of the Direct line VMs, your profiles and the active routines.
- The same switch is in the tray menu and the tray status window.

## Tray and closing

- X hides the window and the cards keep running in the tray. Quit from the tray menu, or turn on **Quit with the X button** (Settings > Display) to quit with X.
- **Left-click** the tray icon for the status window: the app-wide switch, running cards, current speed, connection counts and a 60-second graph. The Switches tab flips IF switches and the Groups tab changes the member of a group you pick yourself.
- The **right-click** menu has Open window, Log, the card list (click to run / stop), Stop all, IF switches, group members, Turn off PC proxy, Restart and Quit.
- Starting the app a second time shows the window that is already open. Start with `--background` for the tray only.

# Canvas

## Link and edit

- Add blocks with the **+** button of the toolbar, or by right-clicking an empty spot. Drag a block's output pin to another block's input pin to link them.
- Double-click a block to edit, use the wheel to zoom, and drag with the middle mouse button to pan. Drag over an empty spot to select several blocks.
- Right-click menu of a block: edit, rename, duplicate, delete, copy address/link for clients, use as the PC proxy, choose group member, IF switch, block colour and more.
- **Snippets**: select blocks, right-click one of them → **Save as snippet**. The empty canvas's menu → Snippets puts a copy where you clicked, any number of times (new names and ports, the links among them kept). Passwords and keys are not kept: type them again. They are stored in snippets.json beside the settings.
- **Prefabs**: right-click a group's header → **Make a prefab** (or select blocks and do the same). The canvas menu → Prefabs puts copies on the board. Unlike snippets they stay linked: change one copy, then **Prefab → Apply the changes to every copy**, and the prefab and the board's other copies change with it. Copies in other profiles follow when you switch to them. What you changed in a copy by hand stays, and **Put back as the prefab is** undoes it. Each copy keeps its own names, places, ports, whether it starts by itself, and links to blocks outside. The header tells whether a copy was changed. Passwords and keys are kept, encrypted, in prefabs.json beside the settings.
- **Sharing files**: a profile (`.rdprofile`), a snippet (`.rdsnippet`) or a prefab (`.rdprefab`) can be saved to a file: a profile's menu → **Save to a file…**, the canvas menu → **Save a snippet or prefab to a file**. A profile always needs a password. A snippet or prefab can go without one, and then its passwords and keys are left out but server addresses stay readable. Open one with **Open a RouteDock file…** or a double click (Windows, installed with setup): RouteDock shows what is in it before it is used.
- **Inspection mode** (toolbar, the empty canvas's menu, or right-click a block): the board is only looked at, and a dock at the bottom replaces the toolbar until you press its X or Esc. **Check a connection**: press the block to start from (A), then the one it should reach (B). It says whether A leads to B, by which blocks, or why nothing passes now (a switch, a rule without conditions), and lights the way. **Test rules**: choose a card, router or IF and type a site or address (and a port, program, client address). It names the rule that takes it, or the default way. Names are looked up with the card's own DNS, and GeoIP / GeoSite and rule lists are checked with the same files the card uses (downloaded if missing).
- **Schedules**: a card (start / stop at), an IF switch (turn on / off at) and a hand-picked group (members by time, e.g. `08:00 Work, 18:00 Home`) have a Schedule section in their editor: every day, weekdays or the weekend, by this PC's clock, while RouteDock runs.
- A block shows its state, an info line, port names and a latency badge. **Run**, **Start with the app** and **Restart automatically** are in its right-click menu.

## Working with lines

- Click an input pin to pick up its line. **Grab a line itself and drag** to move only that line to another pin. A pin may hold several lines.
- The end nearer to where you grabbed moves, so grabbing close to the output end lets you move it to another output.
- Drop it on an empty spot to cut the line. A plain click selects it.
- **Double-click a line** to add a bend point, and drag the point to lead the line around blocks. It snaps level with the point or pin next to it (hold **Alt** to place it freely). Select a point and press **Delete** to remove it; the line stays connected.
- Right-click an empty spot → **Line shape** draws the lines as curves, at right angles or straight. A line's own right-click menu gives just that line another shape.
- Lines get thicker with the traffic per second and dots flow along lines that carry traffic. A line to Block shows a pulse for each blocked connection.
- Right-click a connection line in the log → **Show its way on the canvas** to highlight the path that connection took.

## Group blocks

- Select several blocks and group them to give them a name and a colour. Collapsed, a group becomes one proxy block (expand button or double-click). The fold button in its header folds it again.
- Hold **Alt** and drop a block on a group's box to put it in the group, or outside the box to take it out. Without Alt a block only moves. **Take out of the group** in a block's right-click menu does it too. Its lines stay connected.
- Add ports with **Add input port / Add output port** in the group header. Grouping creates a port for each line that crosses the border. A port is a one-lane pass-through, so it costs nothing at run time.
- Right-click a group box or a collapsed group for rename, colour, collapse / expand, settings (port order, delete) and ungroup. Ungrouping keeps the lines that passed through the ports connected.
- Overlapping blocks: the selected one comes to the top. Selecting a block in a group brings the whole group up. Blocks a group's box covers show through it blurred and dimmed; click one to bring it forward.

## Colours and info

- Right-click → **Block colour** changes the colour of several blocks at once. Groups have a colour, and lines too (a different colour for each Router or IF output; pass-through and wireless lines blend the incoming colour).
- Pass-through lanes and group ports set the colour of their outgoing line with the colour dot inside the chip.
- The latency badge is measured for the selected block or for all of them.

## Canvas keys

| Key | Action |
|---|---|
| Ctrl+Z / Ctrl+Y (Ctrl+Shift+Z) | Undo / redo |
| F2 · Ctrl+D · Delete | Rename · duplicate · delete |
| ← → ↑ ↓ | Move the selected blocks |
| Ctrl+← → ↑ ↓ | The block before / after along the links, or above / below |
| Enter · Shift+F10 · Ctrl+G | Edit · open the menu · group |
| Ctrl+0 | Fit the view |
| Drag with the middle button | Pan |
| Grab a line and drag | Move only that line to another pin (cut it on an empty spot) |

# Block types

## Inbound blocks

| Type | Description |
|---|---|
| SOCKS5 | Optional username / password |
| SOCKS4 / 4a | No authentication, so use it on this PC only |
| HTTP | Optional authentication. Can be the PC's system proxy |
| HTTPS | An HTTP proxy over TLS. Give a certificate or one is generated (clients must skip verification) |
| SOCKS5 + HTTP | SOCKS5 and HTTP on one port (the app picks by the first byte). Optional authentication. Can be the PC's system proxy |
| Shadowsocks server | 2022 (blake3) and AEAD ciphers, password generator, share link |
| Hysteria2 server | Password, Salamander obfuscation, speed limit per client. When open to the network it also uses the official Hysteria2 core and RouteDock's auth server (blocking, per-IP limits) |
| WireGuard server | Server key, add devices (key and address automatic), save or copy a `.conf` per device. Set the tunnel network and the address devices connect to (automatic, one of this PC's network cards, or typed). Answers the devices' DNS itself (with the PC's DNS or the linked DNS block) |
| OpenVPN server | UDP or TCP. Add devices (each with its own certificate), save or copy a `.ovpn` per device for the OpenVPN app; a removed device can no longer connect. Set the tunnel network and the address devices connect to (automatic, one of this PC's network cards, or typed). Answers the devices' DNS itself (with the PC's DNS or the linked DNS block). The devices' IPv6 is refused, not leaked; choose **Allow** when the exit has IPv6 |
| Port forward | TCP / UDP / both, to an address:port you choose |
| DNS server | A DNS server for other devices or this PC (UDP and TCP, port 53 by default). Answers from the linked DNS block's servers, rules and records, otherwise from the PC's DNS |
| TUN | All apps' traffic. Stack mixed / system / gvisor, strict route, Fake-IP DNS, program rules |

## Inbound settings

- **Start with the app** and **Restart automatically** (if it stops or fails to start, it retries after 3 s, then less often, up to every minute).
- **Detect site names** (sniffing): reads the site name from the start of each connection (TLS, HTTP, QUIC), so domain rules and allowed domains also work for apps that connect by IP address. TUN cards always do this.
- **PAC file port** (HTTP, SOCKS5 + HTTP and SOCKS5 cards): while the card runs, `http://<card address>:<port>/proxy.pac` serves a proxy auto-config file. Set a browser, Windows or a phone to "automatic proxy" with that address; local addresses go direct. "Copy PAC file address" is on the card's menu.
- **Address · port**: `127.0.0.1` is this PC only, `0.0.0.0` lets other PCs in. **Check availability** tells you whether the port is free.
- **Local settings (overrides)**: allowed domains, block private network, idle timeout, log connections, log close details, DNS server, DNS through the outbound. Each shows the global value it follows; choose another one, or **Own value**, for this card only. The defaults come from **Settings > Cards and DNS**.
- **TUN** needs administrator rights: a UAC prompt on Windows, a password on macOS and Linux. **Strict route** also stops traffic that tries to go around the TUN, but it can break IPv6 on Windows, so turn it on only if needed. **Fake-IP DNS** hands apps placeholder addresses (198.18.x.x) and looks the real name up where the traffic leaves, so names do not leak.

## Outbound blocks

| Type | Description |
|---|---|
| Direct | Connect straight from this PC. Source address, network interface, IP version (automatic measures IPv4 and IPv6 per site and uses the faster first / IPv4 first / IPv6 first / IPv4 only / IPv6 only) |
| HTTP / HTTPS / SOCKS4 / SOCKS5 | An upstream proxy, with an optional account |
| Shadowsocks | 2022 and AEAD ciphers. Plugins obfs / v2ray-plugin (websocket) / ShadowTLS (v1, v2, v3) |
| Hysteria2 | SNI, certificate verification or pinning, Salamander, Brutal (your real line speed as up / down Mbps, 0 = automatic BBR), port hopping (for example 20000-30000, with an interval in seconds) |
| Hysteria (v1) | Auth string, obfuscation, up / down Mbps (both needed), UDP protocol only |
| WireGuard | Userspace tunnel. Private key, address, server public key, preshared key, allowed IPs, MTU, keepalive. Import a `.conf` |
| VLESS | Security none / TLS / REALITY (public key, short ID, SNI), flow `xtls-rprx-vision`, transport tcp / ws / grpc / httpupgrade / http / quic, uTLS fingerprint |
| VMess | Cipher, alterId (0 = current servers), TLS, the same transports |
| Trojan | Password, TLS, the same transports |
| AnyTLS | Password, TLS (SNI, verification, uTLS fingerprint) |
| TUIC | v5, congestion control bbr / cubic / new_reno, UDP relay native / quic |
| SSH | user with password or private key (pasted or a file path), key passphrase, server host key (empty = not checked). TCP only: UDP does not pass |
| Subscription | One subscription URL is one block. Pick a server yourself (select) or the fastest automatically (auto). Auto refresh, usage and expiry shown |
| Group | Several outbounds as one (see the **Routing and groups** tab) |
| Block | An exit that refuses connections (see the refusal methods below) |

## Outbound settings

- **Through**: this exit's own connection goes through another exit (a chain). You can also link it on the canvas.
- **Network interface**: leave through a specific network card (Tailscale, WireGuard, a VPN app, Wi-Fi...) without changing the PC's routes. Pick **Direct line** to go out through a VM (see the **Direct line** tab).
- **SNI**: **Detect from server** reads the server's certificate, fills in the SNI and shows its SHA-256 fingerprint. Useful when connecting by IP or to servers that check the name (such as the official Hysteria2).
- **Split TLS handshake** (TCP segments / TLS records / both) and **ECH** (Encrypted Client Hello): hide the site name in the TLS handshake from filters. ECH needs a server that supports it; with no config it is looked up in DNS. Not for REALITY; splitting is not for QUIC (Hysteria, TUIC).
- **Multiplex** (Shadowsocks, Trojan, VMess, VLESS without Vision): h2mux, smux or yamux carries many connections in a few, with padding and **TCP Brutal** (fixed upload / download speed for lossy lines). The server must have it on: a RouteDock Shadowsocks server card has "Accept multiplex". Clash `smux` is read.
- **Pin certificate fingerprint**: only a certificate with this fingerprint is accepted. For a server with a self-signed certificate, turn verification off and pin the fingerprint.
- **Check connection**: connects to an HTTPS site through this exit using the current, unsaved settings.

## Share links and subscriptions

- **Share links**: `ss://` (SIP002 and old base64, with plugin), `vless://`, `vmess://`, `trojan://`, `anytls://`, `tuic://`, `hysteria2://` and `hy2://` (with Salamander and port hopping), `hysteria://`, `socks://` and `socks5://`, `http://` and `https://`. Only addresses with a port and no path are read as proxies (a web page address is not).
- You can add a block from the clipboard, paste a link into the editor, and copy the link of a server inbound. WireGuard imports a `.conf` file (the first peer).
- **Subscription**: the address of a server list from your provider. RouteDock reads a list of share links (plain or base64) and Clash YAML (ss, vmess, vless+REALITY, trojan, anytls, hysteria2, hysteria, tuic, socks5, http, wireguard). Entries it does not support are skipped.
- **Fetch as**: when a provider sends a different list to different apps, choose RouteDock / Clash / v2rayN. If the list comes back empty, try Clash.
- The address and servers are stored encrypted, so it starts offline too. The usage and expiry the provider reports are shown on the block. The fastest-server mode measures the servers every few minutes and moves away from ones that stop working.

## Refusal methods

A Block block chooses **how to refuse**.

| Method | What it does |
|---|---|
| Connection: refuse / drop / close / hold open | TCP RST and UDP ICMP refusal / no answer / TCP FIN / tarpit (up to 15 minutes) |
| DNS (TUN and VPN server cards, domain and geosite conditions only) | No such name (NXDOMAIN) / null address (0.0.0.0, ::) |
| TLS | TLS alert (choose the kind) / an own self-signed certificate per name (certificate error) |
| HTTP | Status code (403, 404, 410, 451, 503) / empty page (200) |

## Features that need the sing-box engine

Editor fields that need the bundled sing-box engine say so: choosing a network interface, Salamander, Fake-IP DNS on TUN, choosing a DNS server (DoT, DoH, DoQ, HTTP/3), pinning a certificate fingerprint (sing-box 1.15 and later). A Hysteria2 server open to the network also uses the official Hysteria2 core. Both come with the release.

# Routing and groups

## Router

- Rules are checked from the top and the **first match wins**. With no match, traffic goes to the **Default** output. Each rule has its own output: an outbound block, Block, or another Router.
- **Conditions**: domain (with subdomains / exact / keyword), IP or range, GeoIP country (`kr, jp, us`), Geosite category (`google, netflix, category-ads-all`), destination port (`443, 8000-9000`), program name (`chrome.exe`), private network.
- Inside one rule, any one of the address conditions (domain, IP, GeoIP, Geosite, private network) is enough, while port and program must also match. Separate several values with commas.
- The editor shows the conditions a rule has: **Add a condition** offers the others (where it goes, program and port, where it comes from), with a program picker, and **Add rule** offers templates (ads and trackers → Block, local network → Direct, sites of one country and so on).
- **Client IP / range** (`192.168.0.10, 10.0.0.0/24`) sends each device on the LAN its own way, and **From cards** makes a rule count only for the cards named (one Router shared by several cards). Both must match too, like port and program.
- Program rules work for connections from this PC. RouteDock downloads the GeoIP and Geosite rule files itself and refreshes them every day; if it cannot, it keeps the previous copy.

## IF

- One condition splits traffic into **then / else**.
- In **manual switch** (Decides → A switch, by hand) mode there is no condition: switched on, everything goes to then; off, to else. This makes a handy kill switch. Flip it on the block, on Home, or from the tray menu and status window. Running cards do not restart: only the connections that now go another way are closed. (When just one side uses a Direct line VM, the card does restart.)

## Group

- **auto**: uses the fastest member. You set the test address, the interval (10 to 3600 s) and the tolerance (0 to 5000 ms). It only switches when another member is faster by more than the tolerance.
- **failover**: uses the first member that works. When it fails it moves to the next and stays there until that one fails too.
- **select**: uses the member you choose, which you change in the editor, in the block's right-click menu or in the tray. Running cards do not restart: only the connections through this group are closed, and new ones use the new member.
- Pick the members in the editor or link them on the canvas to the group's **members** output. A group with no members is an error. There is no load balancing.

## DNS block

- It sits right behind a card (card → DNS → router or exit). The cards passing through look names up with this block instead of their own DNS settings, and their traffic goes straight on. Behind a router or an exit it does nothing.
- **Servers**: plain (UDP), TCP, DoT (`tls://`), DoH (`https://`), DoQ (`quic://`), HTTP/3 (`h3://`), `local` (the PC's DNS). Per server you can pick the exit it is asked through (for example the company DNS through the company VPN), the default server, asking all at once (race, up to 5) and the address family.
- **Rules**: from the top, look at domain, suffix, keyword or Geosite and ask another server, or answer no such name (NXDOMAIN) or a null address (0.0.0.0).
- **Records**: fixed A, AAAA, CNAME and TXT answers, like a hosts file. `*.name` covers every name below it.
- TUN, WireGuard server and OpenVPN server cards answer the DNS queries of their apps and devices themselves. A DNS server inbound can be linked to this block too.

## Chains (via) and UDP

- Choose an exit's **Through** and its connection goes through another exit (for example through a company proxy to a Shadowsocks server). UDP works over a chain, and a double VPN (WireGuard inside WireGuard) works too.
- Hysteria and Hysteria2 use QUIC (UDP), so they **cannot go through another exit**.
- WireGuard and TUIC need UDP, so they cannot go through an HTTP, HTTPS or SOCKS4 proxy or Direct. What they can go through: Shadowsocks, Hysteria, Hysteria2, WireGuard, SOCKS5, VLESS, VMess, Trojan, TUIC and subscriptions.
- Direct ends a chain, and no chain goes through a group. The editor and the checks report combinations that do not fit as errors.

## Pass-through and wireless pairs

- A **pass-through** is a box that tidies up wiring. You set the number of inputs and outputs (lanes) and edit the inner wiring as **Straight** or **Routed** (wire lanes freely). Each lane has a name chip (double-click to rename); collapsed, it is a small block but its inner lines stay visible.
- A **wireless pair** links two distant blocks with no line. The input block and the output block carry the same pair number.
- Neither costs anything at run time; they only tidy the paths.

# Log, stats and network test

## Log

- Colours by level, filter by card and level, search (Ctrl+F), copy and clear. Long lines scroll sideways (bar at the bottom, ←→); **Wrap long lines** folds them beside the time and level instead, and the choice is kept.
- Selecting lines: click, Shift or Ctrl+click, drag, Shift+↑↓, Home / End, Ctrl+A. Ctrl+C or right-click [Copy] copies only the chosen lines, or all visible lines when nothing is chosen. Esc clears the selection.
- Connection start and end are logged (bytes and time at the end), and a blocked connection says why: outside the allow list, private network, blocked IP, own port, router rule, RouteDock off.
- Right-click a connection line → **Show its way on the canvas** to see its path on the canvas.

## Log files and the event log

- **Save to file** starts a new file every 2 MB and keeps 3 backups. **Hide addresses in saved logs** leaves the first part of public IPs and a short code instead of site names (the same site always gets the same code). The screen still shows everything.
- The **event log** is always on. It keeps only error, warning, settings and info lines in one file a day (`events-YYYY-MM-DD.log`) for 7 days: why a card stopped or restarted, automatic restarts and Direct line VM state changes.
- Opening the log folder, the saved log size and [Delete log files] are in **Settings > Logs and backup**, with the daily log backup.

## Statistics

- Six tiles: active TCP and UDP, total connections, download, upload, blocked / failed.
- A 60-second graph as total / per card / per exit. The scale shows speeds and hovering shows each line's value for that second.
- Right-click the graph: copy values (a table per second), update rate (1, 2, 5 s, pause), clear graph.

## Network test

The tabs at the top pick the **connection test** or the **speed test**.

- The **connection test** tries 56 default sites (32 countries and regions) and your own sites (up to 30), six at a time. It is the quickest way to see that a card or exit really gets out.
  - Rows are in waterfall order by default. Each bar is split into proxy (this PC's proxy connection), connect (through the exit to the site), TLS, waiting (from the request to the first byte) and response; hover a bar for each step's time.
  - **Latency** is a new connection to its first byte, **ping** is a request on a connection already open to its answer (the median of the pings per site), and **jitter** is how much the pings vary. ICMP ping does not cross a proxy, so a small HTTPS request stands for it.
  - A TUN, WireGuard or OpenVPN card is tested by its way out (its rules, exit and DNS), not by the tunnel itself. A port forward or DNS server card cannot be tested.
- The **speed test** measures ping, latency, download and upload through a running card or an exit.
  - Pick a server (automatic = the nearest, or one by region and country), or add your own with **Add server** (`{bytes}` in the download address becomes the size).
  - Choose the size each way (1 KB to 1 GB, 20 MB by default) and the connections at once. A small size shows the latency more than the speed; over 100 MB each connection sends it in parts of about 100 MB.
  - The download and the upload each get a chart across its whole width: points squeeze to the left as they come. Speeds stand at the side and seconds underneath; below, over the same seconds, are the ping and jitter while it ran. Hover a chart for that moment's time, speed, ping, jitter and how much had gone.
  - Pings keep going during the download and upload, so **ping under load** shows how much the delay grows when the line is full (bufferbloat).

## Latency

The latency badge on the canvas is measured for the selected block or for all exits. Subscriptions and auto groups measure their servers themselves and pick the faster one.

**Test speed (download and upload)** (an exit's right-click menu) opens the network test's speed tab and starts measuring that exit. The result shows in the tab and the block's badge shows `↓ 85 ↑ 20 Mbps`. One test runs at a time.

- **Subscription for other devices** (Settings → Remote access): phones and other PCs on the network add one address as a subscription and get the running server cards they can reach (Shadowsocks, Hysteria2, SOCKS5, HTTP), as share links or, with `/clash` at the end, a Clash file. Keep the address private: it carries the passwords.

- **Usage over time** (Statistics): besides the live minute, the graph shows the last hour, day or 30 days, and the totals for today and this month; they are kept across restarts (`usage.json`). A card can have a **monthly limit** (GB, in its editor): reaching it notifies you, or notifies and stops the card.

- **Connections** page (Alt+3): every running card's open connections, refreshed each second: where each goes, its rate, the card, client, program, exit and rule that matched, the amount and age. Filter by any word, close one connection or all shown.

- **Rule lists** (router condition "Rule list (URL or file)"): a web address or a file of a sing-box rule-set (.srs or .json), a Clash rule-provider, an AdGuard / Adblock list or a hosts file. RouteDock converts it to a rule-set; a web list is refreshed daily (the last copy keeps working offline), a file is read again at each start.

- **Canvas notes, search and minimap**: "Note" in the empty canvas's right-click menu puts free text on the board (move it by its top strip); Ctrl+F finds blocks by name or text and goes to each match with Enter; "Minimap" on the toolbar (in a narrow window, in its "More options" menu) shows the whole board in the corner, click it to go there.

- **A new card, step by step**: opens from the guide on an empty board, from the cards on Home, and from **New card, step by step...** in the canvas menu. Choose who uses it, where it goes out, and its name and port; RouteDock makes it, starts it and checks the connection. From the guide you can also explore the canvas yourself.

- **Profiles** (empty canvas right-click → Profiles): keep whole boards under names, such as Home and Work, and switch in one step; the board you leave is saved into its profile first and the new board's autostart cards start. `routedock-ctl profile <name>` switches too.

- **Routines** (its own page, Alt+5): steps done in order when something starts them. **When** (any one of them starts it) is a moment (a time on chosen weekdays, RouteDock starting, a card stopping with an error) or a state that lasts: a Wi-Fi, a wired network, a network adapter, a network's name, this PC's address range, the gateway's address, no network, the gateway or an address answering, a time of day (`22:00`–`06:00` goes over midnight), weekdays, a card running, a switch on, another routine active or none. Several can be put together as a group, and any condition can be turned round (**Not**). With no start it runs only by hand (**Run now**). **Only if** is checked when it is about to start. **What it does**: load a profile, turn a switch or RouteDock on or off, start or stop a card, pick a group's member, show a notification, run another routine, wait, choose with **If… otherwise…**, or stop there. **When it is over** (its state no longer holds) steps still to do are dropped, and it leaves everything as it is, puts back what it changed (not what you changed by hand meanwhile), or does other steps; turning a routine off or deleting it does nothing more. If two start at once, the first one's profile is loaded. TUN and virtual adapters do not count as networks.
- **An address answers** checks an IP or a name (a ping), `host:port`, or a URL: `https://` and `http://` (any answer except a server error), `tls://`, `dns://`, and others such as `ssh://`, `rdp://`, `smb://` (whether the port opens). It can go through one network adapter, and **Check now** tries it at once. It is asked every 30 seconds and right after the network changes, and two failures in a row count as not answering. Certificates are not verified, and UDP cannot be checked. While a TUN card runs, pick an adapter: through the TUN card a ping or port can seem to answer when nothing is there.

- **Import a whole config** (canvas menu → Import a Clash / sing-box config..., or `routedock-ctl import <file>`): a Clash / mihomo YAML or a sing-box JSON becomes blocks: its servers, its proxy groups as groups, its rules as one Router (DOMAIN, DOMAIN-SUFFIX, DOMAIN-KEYWORD, IP-CIDR, GEOIP, GEOSITE, DST-PORT, PROCESS-NAME, SRC-IP-CIDR, RULE-SET, MATCH) and a stopped Mixed card on its port. What has no block (AND/OR rules, providers) is listed in the log.

- **Server cards for other devices**: VLESS (TLS or REALITY, Vision flow), VMess, Trojan, TUIC and AnyTLS inbounds. A new card gets a UUID / password (and a REALITY key pair and short ID) at once; with TLS a self-signed certificate is made unless you give one. The card's QR, "Copy address" and the subscription for other devices hand out the matching share link.

- **Web dashboard** (Settings → Remote access): a page for a phone's browser on the same network, at a secret address (Copy or QR code). It shows the cards, IF switches, hand-picked groups and profiles and changes them (start / stop, on / off, member, profile, RouteDock's own switch). Anyone with the address can use it: keep it private. The address it listens on is a setting too: 0.0.0.0 for every network, 127.0.0.1 for this PC only, or one of this PC's addresses. The port is set in its own row: **Automatic** picks a free port no card uses and keeps it while it stays free; with Automatic off the port is kept for the dashboard, and saving refuses it while a card listens on it.
- **Dashboard: more controls, HTTPS and sign-in.** Its tabs: Home (cards with their speed and connections, switches, groups, profiles; the pencil edits a card's name, port and start with RouteDock), Actions (start / stop all, close all connections, connection and speed tests of running cards, speed test and exit IP of exit blocks, the results), Statistics (traffic as a graph, live or over the last hour, day or month, combined, per card or per exit; today's and this month's traffic, and each card's month against its limit; under **Connections** what is open now, with a filter and buttons to close one or all shown, only while sign-in is on), Log (the last 100 lines) and Settings (exit watch, subscription, routines on / off, save as profile, the page's open source licenses). **HTTPS** is Off, Self-signed (the names and days you set; browsers warn until you trust it), Certificate files (PEM certificate with its chain and key; **Read certificate** shows who issued it, its names and dates) or Let's Encrypt (a domain that points at this PC; checked over HTTP on port 80, or DNS with a Cloudflare API token kept encrypted; the test service, automatic renewal some days before it runs out, **Get certificate now**). TLS 1.3 comes first, 1.2 for older clients, HTTP/2 when the browser offers it, and HTTP/3 with a certificate browsers trust. With HTTPS on, browsers that can use it are sent there; only clients that cannot get plain HTTP. **Sign-in** asks for a password (kept only as a hash) or a key file RouteDock makes (uploaded on the sign-in page); a sign-in lasts until the tab closes, or, with **Remember this device**, keeps one cookie for the days set. **Sign out every device** ends them all. If the address got out, **New address** makes a new one at once: the old one stops working and everyone signs in again (the subscription has the same button). The page speaks the language of the device it is opened on; its Settings tab can pick another, kept in that browser.

**Check exit IP and DNS** (an exit's menu) shows the address sites see through that exit, with its country and network, and the DNS servers that look names up for it (with the bash.ws service). A warning appears when the DNS servers are in another country.

**Watch exits** (Settings > Cards and DNS) measures the exits of running cards every few minutes. When one fails twice in a row, a notification and a log line say so, and again when it answers.

# Settings and backup

## The settings page

Settings has a tab for each category: Cards and DNS / Display / System and startup / Remote access / Direct line / Logs and backup / App lock / About. How to use (this help) and the licences are under About. The settings of a feature that is turned on and off as a whole (web dashboard, sign-in, subscription, automatic backups) appear under its switch only while it is on. When you change something, a bar appears at the bottom: [Apply] or Ctrl+S saves, [Revert] undoes it. You can look at another page first: the changes wait until you apply or revert them.

The search box over the settings (Ctrl+F) finds a setting by any word of its name or description, in every tab. Each result says where it is; Enter or a click goes there and lights the row for a moment. A setting inside a feature that is off leads to that feature's switch: turn it on to see the setting. Up and Down move through the results, Escape closes them.

## Display

Language (8), **Technical terms** (networking words such as inbound, outbound and router as tools and documents write them, instead of plain words), theme (system / light / dark), theme colour (app default / system accent / preset / custom), text size, flow fins and **Quit with the X button**. The window's opacity, the UI and log fonts and the log font size are here too.

## System and startup

- **Start at login**: only the tray icon appears. Turn on **Open the window at login** to have the window too; **Hide startup notification** leaves out the notice that says what runs. (Up to 4.6 the window opened at login unless the notice was hidden.)
- **Run as administrator** (Windows): from the next start a single elevated copy opens through UAC. If you refuse UAC it keeps running without administrator rights and the log gets a warning.
- **Hotkeys**: keys that work in any program while RouteDock runs: turn RouteDock on or off, flip an IF switch, move a hand-picked group to its next member. Click the field and press the keys (Ctrl, Alt or Win with a key; F1–F24 alone). A key another program already holds is shown in red. On Linux they need X11.
- **Command line**: `routedock-ctl` (next to RouteDock) controls the running app from a terminal or script: `routedock-ctl status`, `start|stop|restart <card|all>`, `switch <name> on|off|toggle`, `group <name> <member>`, `on|off`. Names are matched in any case. Exit code 0 = done, 1 = not done, 3 = RouteDock is not running.
- **Desktop shortcuts** (Windows): right-click a card or a switch block on the canvas, or a routine, and choose **Make a desktop shortcut**. Opening it flips the switch, starts or stops the card, or runs the routine, and a notice says what happened; the block may be renamed. If RouteDock is not running, it starts in the tray first. While the app is locked, the screen darkens and asks for the lock (Windows Hello first, when it is set up): only that action is done and everything else stays locked. Esc or **Cancel** gives up. To skip the question, add `--key "E:\routedock.key"` (a key file that is one of the lock's ways) to the end of **Target** in the shortcut's properties: that action is then done at once, everything else stays locked. Anyone who can use this PC while the file is there can do it too, so keep the file on a USB stick. If the file is missing or wrong, or a two-step code is needed, it asks as usual. Its icon is green while the card or switch is on and red while it is off, as long as the shortcut stays on the desktop. A card's turns red when RouteDock quits.
- **Windows firewall** block external access: turns a rule on or off that blocks connections from other PCs into RouteDock, sing-box and Hysteria (UAC). The same PC (127.0.0.1) still works. When a rule that Windows made because its permission prompt was closed or refused shuts other devices out, the card, the log and this page say so, and **Allow** removes it (UAC).

## Cards and DNS

- **Allowed domains** (`*` = all, `*.example.com` = including subdomains), **block private network** (private IPs, localhost) and **idle timeout**. Also **log connections** and **log close details**.
- **DNS server** (several separated by commas) and **DNS through the outbound**.
- Each card can override them with its local settings in the editor.
- **Watch exits**, with the minutes between checks.

## Remote access

The **web dashboard** (port, the address it listens on, its address, HTTPS), **sign-in** and the **subscription for other devices**, each a card of its own. What each does is described under **Latency** above.

## Engine

The version of the bundled sing-box is under **About**. **Use the latest sing-box** (experimental, in **System and startup**) downloads the newest version in the background.

## Logs and backup

- **Logs**: save to file, the log folder, hide addresses in saved logs, the saved log size and deleting it, and **Back up now** with the time of the last log backup.
- **Manual backup**: saves all blocks, cards and settings, and your profiles, snippets and prefabs, to one `.rdconf` file, encrypted with a password you choose (at least 8 characters). Nobody can open it without the password, and a forgotten one cannot be recovered. **Restore from a backup**, or a double click on the file (Windows, installed with setup), asks for the password and shows what is in it: then **Replace** puts it in place of everything (Ctrl+Z brings the blocks back), and **Add** puts its blocks under yours, not started. Profiles, snippets and prefabs come along: **Replace** takes the file's where the name is the same (Ctrl+Z does not bring those back; the dialog names them), **Add** leaves yours and adds what differs, and neither removes your others. The `.json` backups of older versions open too. The engine paths set on this PC and the dashboard's signed-in devices stay as they are. Use only files from people you trust: your traffic goes where the file says.
- **Back up the settings automatically**: saves your settings by itself at the interval you set, in the folder you set; older backups can be deleted after the period you set.
- **Back up the logs every day**: packs each day's logs into one tar.xz; set how long to keep them (days, months, years) and older backups are deleted automatically.
- Automatic backups of the settings are **locked with DPAPI** by default (they open only for this Windows user account), so passwords do not leave in plain text. For a backup you want to use on another PC, turn on **Restorable on other PCs**. The file then holds the passwords as they are, so store it carefully.
- When you restore on another PC, the passwords are encrypted again on that PC.

## Updates (System and startup)

**Check for updates automatically** (once a day, sends only the app version) and a **Check now** button. A new version is downloaded for this PC, verified with SHA256SUMS and installed. This works only from an installed copy, and the installer closes a running RouteDock before changing files. If it runs as administrator, you are asked whether to quit it. While there is a newer version, the title bar has a filled download button: it shows what is new.

## Title bar

On Windows 11 RouteDock draws its own title bar (Windows 10 keeps the normal one). The **opacity** button opens a slider that makes the window see-through, and the **pin** button keeps the window always on top. With the app lock on there is also a button that locks at once. The window position is remembered. In a narrow window the list of pages folds away: open it with the **menu** button at the top left.

## Security features

- It stops the endless loop of a card connecting back to its own port.
- Authentication failures are recorded, an IP that keeps failing is blocked for a while, and connections per IP are limited.
- TCP connections with no data for the idle time are closed.
- Passwords, keys and subscription addresses are stored encrypted (Windows DPAPI, macOS keychain, Linux Secret Service, or a key file in the settings folder if there is nowhere else). The engine's config file exists only while it runs.

## App lock

Settings > **App lock** encrypts all the settings (cards, profiles, automatic backups, certificate keys) and asks for a way to unlock when RouteDock opens and before a setting changes. The cards keep running while it is locked; the tray panel hides its switches until it is unlocked (in the panel itself or in the window), and the command line and web dashboard can only read.

- **Ways to unlock**: a password (at least 8 characters), a PIN (6 to 12 digits, only on this PC and account), a **Key file** (any file of 16 bytes or more, or a new one made with **Make a key file...**; keep it on a USB stick, say), **Windows Hello** (face, fingerprint or the Windows PIN; shown where Hello is set up) or **This OS account** (no typing; for opening at sign-in). Any one of them opens it.
- **Touch ID** (Mac) and **Fingerprint** (Linux, through fprintd: a finger enrolled with `fprintd-enroll` and a Secret Service keyring) take the place of Windows Hello there. The system checks the finger, then RouteDock takes a key kept in the login Keychain / keyring, so it works only on this computer and account. The finger check is the app's own: it keeps out someone at your unlocked session, not a program already running as you (like the PIN).
- **Names**: give a way a name when adding it (**Name (optional)**) or later with its pencil button, so two of the same kind (two passwords, a work and a home security key) can be told apart. The lock screen shows the way it will use as a row with its icon, name and kind; click it to choose another. The recovery phrase comes last.
- **Pause the lock**: the title bar's lock button locks at once; **Pause the lock** in Settings > App lock stops the automatic locks (idle, screen lock, sleep, opening the window) **until you turn them back on**, or **for a time**: tick one or more lengths (5 min to 2 wk) and they add up, at most 30 days. Changing settings still asks, and the pause itself is confirmed like a settings change (by the admin with the admin lock on). Restarting RouteDock keeps the pause; restarting the computer or signing out ends it (until then the data key is kept under this OS account, bound to this boot). Locking by hand ends it too.
- **Tray and order**: the tray panel has its own unlock. Unlocking there opens only the tray (its switches, groups, menu and hotkeys); the window still asks. Unlocking the window opens the tray too, and any lock (by hand, idle, the screen locking) locks both. Settings changes are never confirmed from the tray. Press **Change order** above the list, then use the up and down arrows beside the ways to change their order; **Done** ends it: the first is the one the lock screen shows first. **Tray unlock** picks the way the panel shows first (the first in the list, unless another is chosen); the others are a click away there too.
- **Trusted network**: opens the data by itself while the PC is on a network that meets every condition given: gateway MAC, IP range, Wi-Fi name, DNS suffix. **Use this network** fills them from the network now. Like **This OS account** it only starts the cards; the window still asks. Anyone on that network can fake these conditions, so use it where a locked window is enough (an office PC that should not ask at every boot).
- **Two-step code**: **Set up** shows a QR code for an authenticator app (Google Authenticator, Microsoft Authenticator, 1Password, Aegis...); type its code to turn it on. After a way to unlock, the 6-digit code is asked too, at every unlock or only to confirm changes. A wrong code counts like a wrong password. The recovery phrase opens without it, in case the phone is lost.
- **Security keys** (Windows): a **Security key (FIDO2)** (a YubiKey 5, SoloKey, Titan... with `hmac-secret`; Windows asks for two touches when adding it, one at unlock) or a **YubiKey (challenge-response)** (slot 2 set to HMAC-SHA1 challenge-response in YubiKey Manager first; KeePassXC uses the same). The key answers a fixed question with a secret only it can make, so like a key file it opens the settings on another PC too. Keep another way: a lost key cannot be replaced. Not on macOS and Linux yet.
- **Phone passkey (this PC)**: for a phone whose passkeys give no secret (Samsung's, for one). The phone signs a fresh challenge and RouteDock checks the signature against the key saved when it was added; the slot's key stays in this OS account's store, like the PIN's. So it works only on this PC and account, and someone already signed in as you could get past it without the phone. A phone whose passkeys support PRF (Google Password Manager, iCloud Keychain) can be added as a **Security key (FIDO2)** instead, which is stronger.
- **Company key server (Tang)**: opens the data by itself while this PC can reach the company's [Tang](https://github.com/latchset/tang) server, the one Clevis uses to unlock disks. Type its address and press **Look up**: the thumbprint of the server's signing key appears, and it must match the one the administrator gives (otherwise a fake server could be trusted). The server never learns the key; it only answers a blinded question, and the slot's key also needs this OS account's store, so it works only on this PC and account. Like **Trusted network** it starts the cards and the window still asks. The lock asks the server every 15 seconds while the data is closed, and the log says when it opened.
- **Recovery phrase**: 12, 18 or 24 English words made when the lock is turned on. Write them down: they open the settings when every other way is lost, and you are asked to type two of them back. **Make a new phrase** makes the old one stop working.
- **When to lock**: when the window opens, after a time without input (10 minutes by default), with the computer (session lock or sleep), or now with **Lock now**. After a confirmation, further changes go through for 5 minutes.
- **Admin lock** (shared or company PCs): only the admin's ways can change settings; the other ways only open RouteDock.
- Wrong attempts make you wait longer and longer. **Wipe after failed attempts** can delete the settings after a number of them in a row.
- **Turn off the lock** asks for the admin's way again and decrypts everything.

# Direct line

## What it is for

Even when a VPN, TUN or another app holds the whole PC's network, setting a block's **Network interface** to **Direct line** sends only that block straight out through the network card. You do not have to touch the VPN's split-tunnel settings.

## How to use it

- In **Settings > Direct line**, add a VM with a name, choose its network card (wired / Wi-Fi), memory (200 to 2048 MB) and address (DHCP, or a fixed address, gateway and DNS), then press **Create**. A warning appears when you create it for the first time and when you change the network card; you must tick the box that accepts the responsibility before [Create] works.
- Then choose "Direct line (name)" as the network interface of an exit block. The editor shows a ⚠ warning that your real IP is exposed.
- You can have several VMs. Deleting one removes the VM and the virtual switch RouteDock made for it.
- **How the VMs run** (Windows): **Automatic** uses Hyper-V, and QEMU where Hyper-V does not work once you have downloaded it. **Fast (Hyper-V)** needs Windows Pro or up and virtualization. If it keeps failing, choose **Compatible (QEMU)**: it also works on Windows Home and without virtualization, but needs an additional download (the button is right there) and the free network driver Npcap, which you install yourself from npcap.com. It uses more memory and processor time.

## VM settings and state

- **On switch**: off stops the VM and the cards that use it. A card cannot use a VM that is off.
- **Keep the VM running**: off, the VM stops when the last card using it stops; on, it keeps running and VMs left on are started with the app.
- **Health watch**: Healthy / Unstable / Network card not connected / No address from the router / Gateway not answering / VM not answering, with uptime, recent failures and recovery count. **Check now** tests at once.
- **Auto recovery**: when the internet is not reachable it asks for the address again, and if that fails it restarts the VM (at most 3 times an hour, the cards keep running).
- **Maximum speed** (Windows): a speed limit on the VM's network card, applied at once.
- An admin helper gets permission once per run, creates the VM and links it to a 127.0.0.1 port. The SOCKS5 inside the VM has a random account that changes at each start, so no other program on the PC can use this path. The VM image is downloaded from the release the first time and checked with SHA256SUMS.

## By platform

| Platform | How it works |
|---|---|
| Windows | A tiny Linux VM on a Hyper-V (Pro / Enterprise / Education) bridge switch. Needs administrator permission for Hyper-V. Or the same VM in QEMU, joined to the card through Npcap, without administrator permission |
| Linux | No VM: a network namespace (macvlan, ipvlan for Wi-Fi). Needs `ip` (iproute2) and pkexec. Tried in a container only |
| macOS (Apple Silicon) | A Virtualization.framework VM. Not tried on a real Mac yet |

## Cautions

- This traffic shows your real IP address and the VPN's kill switch and DNS protection do not cover it. With a company or school VPN this may break their rules, and you are responsible for what follows from turning it on.
- A VM shows up on your router as a new device (its own MAC and IP). A provider that gives one address per line may not give it one. In QEMU it shares the network card's MAC and has only an IP of its own (IPv4).

# Troubleshooting

## Common problems

| Problem | What to check |
|---|---|
| A card does not start | Read the error reason on the card and use **Check availability** to see whether the port is already in use. With automatic restart off it fails once and stops. The event log keeps the reason |
| It connects but no site opens | Is the app-wide switch on Home off (the log says "Blocked (RouteDock off)")? Check allowed domains, block private network and the Router rules |
| Other PCs cannot connect | Is the address `0.0.0.0` and not `127.0.0.1`? Is the Windows firewall's block external access on? Does the card say "Windows Firewall blocks other devices" (right-click > Allow in Windows Firewall)? Is the router forwarding the port? |
| Server name or certificate error | Check the SNI in the editor and press **Detect from server**. For a self-signed server pin the fingerprint |
| A subscription loads no servers | Change Fetch as to Clash or v2rayN. Entries it does not support are skipped |
| A chain shows an error | Hysteria and Hysteria2 cannot go through another exit; WireGuard and TUIC cannot go through HTTP, SOCKS4 or Direct |
| TUN will not start | Did you allow administrator rights (UAC, a password on macOS and Linux)? Try a stack other than mixed. It has not been tried enough on real setups yet |
| IPv6 stops working with TUN | Turn off strict route |
| Only some apps misbehave | Change the TUN network stack |
| The port changed | If another program took a port the app had picked itself, it starts again on a new one |
| A Direct line VM is not ready | Is Hyper-V on (Pro or later), did you allow administrator rights? Look at the state and press **Check now** If Hyper-V does not work on this PC, choose **Compatible (QEMU)** under How the VMs run |
| The update will not install | It works only from an installed copy. If RouteDock runs as administrator, accept the quit prompt |

## Shortcuts

| Key | Action |
|---|---|
| Alt+1 to 8 | Home · Statistics · Connections · Canvas · Routines · Network test · Logs · Settings |
| Ctrl+S | Apply settings / save in the editor |
| Esc | Close confirm, consent, program picker, update windows and toasts; clear the log selection |
| Ctrl+F | Search on the Canvas, Connections, Logs and Settings pages |
| Ctrl+C | Copy the selected log lines |
| Ctrl+Z / Ctrl+Y | Canvas undo / redo |
| F2 · Ctrl+D · Delete | Rename · duplicate · delete |
| Ctrl+0 | Fit the canvas view |
| Tab / Shift+Tab | Next / previous control (focus ring only with the keyboard) |
| Space / Enter | Press the focused control |

## Command line and settings location

- `--background` starts in the tray with no window, `--foreground` opens the window, `--hidden` is `--background` without the start notice, `--logs` opens the log page and `--version` shows the version.
- Every option of each program (`RouteDock`, `routedock-ctl`, `routedock-ui`, `routedock-update`) is listed under Settings → About → **Command line**, where the text can be selected and copied. `--help` prints the same.
- Settings live in `%APPDATA%\RouteDock` (Windows), `~/Library/Application Support/RouteDock` (macOS) or `~/.config/RouteDock` (Linux). Set the environment variable `ROUTEDOCK_HOME` to use another folder (portable use). The settings of 2.x (the Python app) are read as they are. Settings of ProxyDock, the app's name up to 4.1.0, are copied at the first start.
- macOS and Linux have no firewall rule and no "Run as administrator" (TUN asks for the password when it starts). Both have not been tried enough on real machines yet.

## Feedback and contributing

- A bug or an idea: [open an issue](https://github.com/NenkaLab/route-dock/issues).
- A security problem: [report it privately](https://github.com/NenkaLab/route-dock/security/advisories/new), not in an issue. See the [security policy](https://github.com/NenkaLab/route-dock/blob/main/SECURITY.md).
- Hard to use with a screen reader, the keyboard or large text: [tell us](https://github.com/NenkaLab/route-dock/issues/new?template=accessibility.yml). See the [accessibility statement](https://github.com/NenkaLab/route-dock/blob/main/ACCESSIBILITY.md).
- To fix or translate something yourself: the [contributing guide](https://github.com/NenkaLab/route-dock/blob/main/CONTRIBUTING.md).
