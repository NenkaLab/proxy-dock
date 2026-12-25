# RouteDock

[English](../README.md) · [한국어](README.ko.md) · [日本語](README.ja.md) · [简体中文](README.zh-CN.md) · [繁體中文](README.zh-TW.md) · [Deutsch](README.de.md) · **Français** · [Español](README.es.md)

Une application de bureau qui fait tourner plusieurs proxys, serveurs VPN et tunnels côte à côte. Sur un canevas, on relie des blocs
**entrants** (comment le trafic arrive, p. ex. un port SOCKS5 local) à des blocs **sortants** (comment il sort,
p. ex. un serveur Shadowsocks), et chaque carte s'allume ou s'éteint.

<sub>Conçu pour mon propre usage et partagé tel quel.</sub>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="images/canvas-dark.png">
    <img src="images/canvas-light.png" width="98%" alt="Canevas">
  </picture>
</p>
<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="images/proxies-dark.png">
    <img src="images/proxies-light.png" width="49%" alt="Proxies">
  </picture>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="images/router-dark.png">
    <img src="images/router-light.png" width="49%" alt="Router">
  </picture>
</p>

Guide : [le wiki](https://github.com/NenkaLab/route-dock/wiki) (anglais, coréen, japonais, chinois).

## Fonctions

- **Relier des blocs sur un canevas** : entrées (SOCKS5, HTTP, Mixed, serveur Shadowsocks / Hysteria2 / WireGuard / OpenVPN / VLESS / VMess / Trojan / TUIC / AnyTLS, TUN, ...)
  vers sorties (Direct, proxy amont, Shadowsocks, Hysteria2, Hysteria, WireGuard, VLESS, VMess, Trojan, AnyTLS, TUIC, SSH, abonnements)
- **Routage** : répartir le trafic par domaine, IP, programme, pays, liste de règles, IP du client ou carte d'entrée, et essayer une adresse dans le testeur de règles ; un interrupteur IF sert de kill switch ; les
  groupes prennent le serveur le plus rapide ou basculent en cas de panne
- **Chaînes** : faire passer une sortie par une autre, ou par Tailscale, une appli VPN ou le Wi-Fi
- **Proxy système** : utiliser une carte comme proxy système Windows tant qu'elle tourne
- **Outils du quotidien** : liens de partage, tests de connexion, journaux et statistiques en direct, connexions actives, consommation dans le temps avec limites mensuelles, vitesse (temps de réponse, téléchargement et envoi) / IP / DNS d’une sortie, notes, recherche et minicarte sur le canevas, 8 langues,
  zone de notification, une fenêtre qui peut rester au premier plan ou être transparente
- **Automatisation** : horaires pour les cartes, interrupteurs et groupes ; des routines sur leur propre page (quand un réseau filaire, un Wi-Fi, une plage d'adresses, une passerelle, l'heure ou une autre routine le disent, en groupes ET / OU : charger un profil, activer ou désactiver interrupteurs, cartes ou RouteDock, choisir un membre de groupe, notifier ; et défaire quand ce n'est plus le cas) ; raccourcis clavier globaux ; une ligne de commande (`routedock-ctl`)
- **Autres appareils** : liens de partage et codes QR, une adresse d'abonnement, un fichier PAC et un tableau de bord web pour piloter les cartes depuis un téléphone (adresse d'écoute au choix, port fixe ou automatique)
- **Importer et réutiliser** : une configuration Clash ou sing-box entière devient des blocs ; enregistrer des blocs
  comme extrait et les réinsérer
- **Sauvegardes** : les réglages et les journaux sauvegardés selon un calendrier (les journaux en un tar.xz par jour),
  conservés autant de jours, de mois ou d'années que vous le choisissez
- **Ligne directe** : les blocs choisis sortent directement par une carte réseau, en passant outre un VPN, un TUN ou
  toute app qui prend en charge le réseau de tout le PC, sans son split tunneling (Windows : une petite VM Hyper-V ou QEMU ;
  Linux : un espace de noms réseau ; macOS : une petite VM, pas encore essayée), avec un gardien qui rétablit une VM
  qui a perdu internet et une limite de débit par VM
- **Page d'accueil** : un interrupteur pour toute l'app (désactivé, il refuse toute connexion, un kill switch ; chaque
  carte garde son propre état), l'état des cartes, le trafic en direct et les VM de ligne directe

Les cartes tournent sur [sing-box](https://github.com/SagerNet/sing-box), fourni avec la version publiée.

## Lancer

Téléchargez-la sur [Releases](https://github.com/NenkaLab/route-dock/releases) :

- **Windows 10 / 11** : `RouteDock-<version>-windows-x64-setup.exe` l'installe pour votre compte (sans droits
  administrateur) ; le `.zip` contient la même application sous forme de dossier.
- **macOS** (Apple Silicon) : ouvrez le `.dmg` et faites glisser RouteDock dans Applications. Elle n'est pas notariée
  par Apple, donc macOS bloque le premier lancement : Réglages Système → Confidentialité et sécurité → **Ouvrir quand
  même** (clic droit → Ouvrir ne suffit plus depuis macOS 15), ou retirez la marque de téléchargement dans Terminal :
  ```
  xattr -dr com.apple.quarantine /Applications/RouteDock.app
  ```
- **Linux** (x64) : l'`.AppImage` se lance telle quelle (d'abord `chmod +x`) ; le `.tar.gz` contient la même
  application sous forme de dossier.

Les réglages sont dans `%APPDATA%\RouteDock` (Windows), `~/Library/Application Support/RouteDock` (macOS) ou
`~/.config/RouteDock` (Linux) ; la version 4 reprend les réglages de la 2.x et de la 3.x. La page **Mode d'emploi** de l'application
explique le reste. RouteDock est écrit en Rust depuis la version 3 ; la 2.x (l'application Python) est sur la branche [`old`](https://github.com/NenkaLab/route-dock/tree/old).

RouteDock s'appelait **ProxyDock** jusqu'à la 4.1.0. Le premier démarrage copie les réglages de ProxyDock et conserve l'ancien dossier.

## Compiler

Lancer depuis les sources, tests, compilation, installateurs et versions : [Build.md](Build.md) (en anglais).
Vérifications avant une version : [TESTING.md](../TESTING.md) (en coréen).

## Limites

- macOS et Linux sont compilés et testés automatiquement, mais pas encore essayés sur de vraies machines.
- macOS / Linux : pas de règle qui bloque les autres PC (utilisez le pare-feu du système), pas d'« Exécuter en tant
  qu'administrateur » au démarrage (une carte TUN demande le mot de passe en démarrant), le profil colorimétrique de
  l'écran n'est pas lu (sRGB supposé) et les
  boutons précédent / suivant de la souris ne reviennent pas en arrière.
- Linux : le proxy système (bloc PC) n'est réglé que sous GNOME et KDE ; les notifications ont besoin de `notify-send`.
- TUN n'a pas encore été essayé en conditions réelles.
- SOCKS4 n'a pas de mot de passe : ne l'utilisez que sur ce PC.
- Les cartes serveur VLESS, VMess, Trojan, TUIC et AnyTLS n'ont pas de transport WebSocket ni gRPC.
- Les raccourcis globaux sous Linux ne marchent qu'avec X11, pas avec Wayland.
- Sous Linux, les routines lisent le nom du Wi-Fi avec `iw`, `iwgetid` ou NetworkManager (`nmcli`) ; sans eux, filaire / Wi-Fi, plages d'adresses et passerelles fonctionnent toujours. Sous macOS 14 et plus, le nom du Wi-Fi peut être masqué sans accès à la localisation ; utilisez plutôt la passerelle.
- Ligne directe : sous Windows elle demande Hyper-V (Pro, Entreprise ou Éducation) et les droits d'administrateur,
  ou QEMU (un téléchargement supplémentaire dans les paramètres, avec Npcap installé par vous ; aussi sous Famille) ;
  chaque VM apparaît sur votre routeur comme un nouvel appareil (ses propres adresses MAC et IP), et un fournisseur
  qui ne donne qu'une adresse par ligne risque de ne pas lui en donner. Son trafic montre votre vraie adresse IP et
  aucun VPN ne le protège : vous êtes responsable de son usage (l'app demande votre accord avant de créer une VM).
- Ligne directe sous Linux : essayée en conteneur seulement (un espace de noms réseau avec macvlan ; le Wi-Fi utilise
  ipvlan, où le DHCP peut ne pas marcher : utilisez une adresse fixe). Demande `ip` (iproute2) et root via pkexec.
- Ligne directe sous macOS (Apple Silicon) : écrite et vérifiée au typage, mais **encore jamais essayée sur un Mac**
  (Virtualization.framework avec une interface vmnet pontée ; l'assistant doit tourner en root).

## Contribuer

Si vous avez corrigé ou amélioré quelque chose – un bug, une plateforme pas encore essayée (macOS, Linux), une
traduction –, envoyez une pull request. À la main ou avec un outil d'IA, peu importe, mais vérifiez avant d'envoyer :
compilez, lancez les tests (`cargo test --workspace` dans `native/`) et essayez le changement dans l'app, sur une
vraie machine quand cela compte. Indiquez dans la pull request ce que vous avez vérifié et comment.

Plus de détails dans [CONTRIBUTING.md](../CONTRIBUTING.md) ; problèmes de sécurité : [SECURITY.md](../SECURITY.md) ; accessibilité : [ACCESSIBILITY.md](../ACCESSIBILITY.md) (en anglais).

## Licence

[GPL-3.0](../LICENSE). Les composants inclus (sing-box GPL-3.0, Hysteria MIT, GPUI Apache-2.0, crates Rust, polices OFL-1.1, ...)
et leurs licences sont dans [`licenses/`](../licenses/).

Copyright (C) 2026 NenkaLab
