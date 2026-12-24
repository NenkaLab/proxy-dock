# Security Policy

## Supported versions

Security fixes go into the latest 4.x release only. Please update to the newest version on
[Releases](https://github.com/NenkaLab/route-dock/releases) before reporting.

| Version | Supported |
| --- | --- |
| Latest 4.x | Yes |
| 3.x and older 4.x | No: update to the latest |
| 2.x (the Python app, [`old`](https://github.com/NenkaLab/route-dock/tree/old) branch) | No |

## Reporting a vulnerability

**Please do not open a public issue, discussion or pull request for a security problem.**

Report it privately through GitHub:
**[Report a vulnerability](https://github.com/NenkaLab/route-dock/security/advisories/new)**
(the repository's **Security** tab → **Report a vulnerability**). Only you and the maintainers can see the report.

Please include:

- the RouteDock version and your operating system;
- what an attacker can do, and from where (this PC, the local network, the internet);
- steps to reproduce it, or a proof of concept;
- the relevant settings or logs, **with your server addresses, passwords and keys removed**.

## What happens next

RouteDock is maintained by one person in their own time, so replies are best effort. I will:

1. confirm that I received the report;
2. check it and tell you whether I can reproduce it;
3. work on a fix, and keep you posted in the report;
4. publish a release and a GitHub Security Advisory, crediting you unless you would rather not be named.

Please give me a reasonable time to release a fix before you talk about the problem in public.

## Scope

In scope: RouteDock itself, including `routedock`, `routedock-ui`, `routedock-ctl`, the web dashboard, the
subscription and PAC addresses it serves, its installers, and the settings it writes.

Out of scope, please report these upstream:

- problems in [sing-box](https://github.com/SagerNet/sing-box/security) or
  [Hysteria](https://github.com/apernet/hysteria/security) themselves (RouteDock bundles them);
- problems in GPUI or other dependencies, unless the way RouteDock uses them causes the problem.

Things that work as designed are not vulnerabilities, for example: a SOCKS4 card has no password (use it only on
this PC), a card listening on all addresses can be reached by other devices, and the Direct line shows your real IP
address. They are described in the README's Limitations.
