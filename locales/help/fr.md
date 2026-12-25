# Premiers pas

## Ce qu'est RouteDock

RouteDock est une application de bureau qui fait tourner plusieurs proxys, serveurs VPN et tunnels côte à côte. Sur le canevas, vous reliez par des lignes des blocs d'**entrée** (comment le trafic arrive) à des blocs de **sortie** (comment il repart) et vous activez ou désactivez chaque carte. Le moteur est [sing-box](https://github.com/SagerNet/sing-box), fourni avec la version.

## Notions de base

- Un bloc d'**entrée (inbound)** accepte des connexions sur ce PC. Exemples : un port SOCKS5, un port HTTP, TUN.
- Un bloc de **sortie (outbound)** est l'endroit par où le trafic repart : Direct, un autre proxy, un tunnel, un abonnement, etc.
- Les **blocs intermédiaires** (Router, IF, Groupe, DNS, Passage) choisissent le chemin entre entrées et sorties.
- Une **carte** est un chemin d'un bloc d'entrée à un bloc de sortie. Chaque carte lance son propre processus du moteur : si l'une tombe, les autres ne sont pas touchées.

## Créer votre premier proxy

- Sur le **Canevas**, ajoutez un bloc d'entrée (par exemple SOCKS5) et un bloc de sortie (par exemple Shadowsocks).
- Faites glisser de la broche de sortie de l'entrée vers la broche d'entrée de la sortie. Double-cliquez sur un bloc pour le modifier.
- Démarrez la carte par un clic droit sur son bloc d'entrée → **Lancer**, avec son interrupteur dans l'accueil ou en cliquant dessus dans le menu de la zone de notification. La carte affiche Démarrage / En cours / Erreur (avec la raison).
- **Vérifier la connexion** dans l'éditeur teste les réglages actuels, non enregistrés : il se connecte à un site HTTPS et vérifie que le port d'entrée peut s'ouvrir.
- Si vous avez un lien de serveur, collez-le dans l'éditeur ou ajoutez un bloc directement depuis le presse-papiers (voir les liens de partage dans l'onglet **Types de blocs**).

## L'utiliser dans une application

- Clic droit sur une entrée → **Copier l'adresse/le lien pour les clients**, puis saisissez-le dans les réglages de proxy de l'application.
  Pour un téléphone, **Code QR pour les clients** affiche la même adresse ou le même lien en code QR à scanner ; les appareils d'un serveur WireGuard ont un bouton **Code QR** pour leur configuration.
- L'adresse est `127.0.0.1:port`. Saisissez-la en SOCKS5 ou HTTP dans un navigateur ou un lanceur de jeux.
- Pour les programmes sans réglage de proxy (SSH, bureau à distance, etc.), une entrée **redirection de port** relie pour eux une adresse et un port fixes.
- Pour capter toutes les applications d'un coup, utilisez une entrée **TUN** (droits d'administrateur requis, voir l'onglet **Types de blocs**).

## L'utiliser pour tout le PC

Clic droit sur une entrée HTTP → **Utiliser comme proxy du PC** : tant qu'elle tourne, elle devient le proxy système de Windows. Le réglage d'origine est sauvegardé puis rétabli quand vous l'éteignez, quittez ou après un plantage. Si RouteDock est tué ou plante, un petit gardien le rétablit aussitôt, sans attendre le prochain démarrage ; un réglage de proxy que vous avez changé entre-temps est laissé tel quel. Vous pouvez aussi appuyer sur **Restaurer l'état précédent** dans le menu du clic droit du bloc PC du canevas. macOS (networksetup) et Linux (GNOME, KDE) fonctionnent aussi.

## L'utiliser sur téléphones et autres PC

- Pour les entrées de serveur Shadowsocks, Hysteria2 et WireGuard, clic droit → copiez le lien et mettez-le dans l'application du téléphone ou de l'autre PC. Avec WireGuard, vous enregistrez ou copiez un `.conf` par appareil. Pour un serveur OpenVPN, enregistrez dans l'éditeur un `.ovpn` par appareil et ouvrez-le dans l'application OpenVPN. Une nouvelle carte OpenVPN donne aux appareils l'accès à Internet mais pas à votre réseau local : pour l'autoriser, désactivez **Bloquer les destinations du réseau privé** dans les réglages locaux de la carte.
- Avec l'adresse `0.0.0.0`, d'autres PC peuvent se connecter. Activez toujours l'authentification et vérifiez votre pare-feu. Un proxy ouvert sans authentification provoque un avertissement dans le journal.
- Pour y accéder depuis Internet, redirigez le port (UDP pour WireGuard et Hysteria2) sur votre routeur vers ce PC.

## Accueil et interrupteur général

- L'accueil a un grand **interrupteur général (kill switch)**. Éteint, chaque carte en cours garde son port ouvert mais refuse toutes les connexions et coupe celles qui sont ouvertes. Rallumé, le trafic repasse aussitôt sans redémarrage. Chaque carte garde son propre état marche/arrêt, et le réglage survit à un redémarrage.
- En dessous, vous voyez le téléchargement et l'envoi en direct avec les totaux et un graphique de 60 secondes, chaque carte avec son interrupteur (et la raison d'un échec), les interrupteurs IF, l'état des machines virtuelles de Ligne directe, vos profils et les routines actives.
- Le même interrupteur se trouve dans le menu et la fenêtre d'état de la zone de notification.

## Zone de notification et fermeture

- Le X masque seulement la fenêtre et les cartes continuent de tourner dans la zone de notification. Quittez par le menu de la zone de notification, ou activez **Quitter avec le bouton X** (Paramètres > Affichage) pour quitter avec le X.
- Un **clic gauche** sur l'icône ouvre la fenêtre d'état : interrupteur général, cartes en cours, débit actuel, nombre de connexions et un graphique de 60 secondes. L'onglet Interrupteurs bascule les interrupteurs IF et l'onglet Groupes change le membre d'un groupe que vous choisissez vous-même.
- Le menu du **clic droit** contient Ouvrir la fenêtre, Journal, la liste des cartes (clic = démarrer/arrêter), Tout arrêter, interrupteurs IF, membres de groupe, Éteindre le proxy du PC, Redémarrer et Quitter.
- Lancer l'application une seconde fois affiche la fenêtre déjà ouverte. Avec `--background`, elle démarre uniquement dans la zone de notification.

# Canevas

## Relier et modifier

- Ajoutez des blocs avec le bouton **+** de la barre d'outils ou par un clic droit sur un endroit vide. Faites glisser la broche de sortie d'un bloc vers la broche d'entrée d'un autre pour les relier.
- Un double-clic modifie un bloc, la molette zoome, glisser avec le bouton du milieu déplace la vue. Glisser sur un endroit vide sélectionne plusieurs blocs.
- Menu du clic droit d'un bloc : modifier, renommer, dupliquer, supprimer, copier l'adresse/le lien pour les clients, utiliser comme proxy du PC, choisir le membre du groupe, interrupteur IF, couleur du bloc, etc.
- **Extraits** : sélectionnez des blocs, puis clic droit sur l’un d’eux → **Enregistrer comme extrait**. Le menu du canevas vide → Extraits en place une copie à l’endroit cliqué, autant de fois que voulu (nouveaux noms et ports, liens entre eux conservés). Les mots de passe et clés ne sont pas gardés : saisissez-les à nouveau. Stockés dans snippets.json à côté des réglages.
- **Préfabriqués** : clic droit sur l'en-tête d'un groupe → **Créer un préfabriqué** (ou sélectionnez des blocs et faites de même). Le menu du canevas → Préfabriqués place des copies sur le tableau. Contrairement aux extraits, elles restent liées : modifiez une copie, puis **Préfabriqué → Appliquer à toutes les copies**, et le préfabriqué et les autres copies du tableau changent aussi. Les copies d'autres profils suivent quand vous y passez. Ce que vous avez modifié vous-même dans une copie reste ; **Rétablir selon le préfabriqué** l'annule. Noms, positions, ports, démarrage automatique et liens vers l'extérieur sont propres à chaque copie. L'en-tête indique si une copie a été modifiée. Les mots de passe et clés sont chiffrés dans prefabs.json, à côté des réglages.
- **Partager par fichier** : un profil (`.rdprofile`), un extrait (`.rdsnippet`) ou un préfabriqué (`.rdprefab`) peut être enregistré dans un fichier : menu d'un profil → **Enregistrer dans un fichier…**, menu du canevas → **Enregistrer un extrait ou un préfabriqué**. Un profil exige toujours un mot de passe. Les extraits et préfabriqués peuvent s'en passer ; leurs mots de passe et clés sont alors omis, mais les adresses des serveurs restent lisibles. Ouvrez-les avec **Ouvrir un fichier RouteDock…** ou un double-clic (Windows, version installée) : RouteDock montre le contenu avant de l'utiliser.
- **Mode inspection** (barre d'outils, menu du canevas vide ou clic droit sur un bloc) : le canevas est seulement observé, et un dock en bas remplace la barre d'outils jusqu'à ce que vous appuyiez sur son X ou sur Échap. **Vérifier une liaison** : cliquez sur le bloc de départ (A), puis sur celui à atteindre (B). Il est indiqué si A mène à B, par quels blocs, ou pourquoi rien ne passe pour l'instant (un interrupteur, une règle sans condition), et le chemin est éclairé. **Tester les règles** : choisissez une carte, un routeur ou un IF et saisissez un site ou une adresse (et un port, un programme, une adresse de client). La règle qui le prend, ou le chemin par défaut, est indiquée. Les noms sont résolus avec le DNS de la carte ; GeoIP / GeoSite et les listes de règles sont vérifiés avec les mêmes fichiers que la carte (téléchargés s'ils manquent).
- **Planifications** : une carte (démarrer / arrêter à), un interrupteur IF (activer / désactiver à) et un groupe choisi à la main (membres selon l’heure, p. ex. `08:00 Work, 18:00 Home`) ont une section Planification dans leur éditeur : tous les jours, en semaine ou le week-end, selon l’horloge de ce PC, tant que RouteDock tourne.
- Un bloc affiche son état, une ligne d'info, des noms de ports et un badge de latence. **Lancer**, **Démarrer avec l'application** et **Redémarrer automatiquement** sont dans son menu du clic droit.

## Travailler avec les lignes

- Cliquez sur une broche d'entrée pour saisir sa ligne. **Saisissez la ligne elle-même et faites glisser** pour déplacer seulement cette ligne vers une autre broche. Une broche peut porter plusieurs lignes.
- L'extrémité la plus proche de l'endroit saisi se déplace ; en saisissant près de l'extrémité de sortie, vous pouvez la passer sur une autre sortie.
- Déposée sur un endroit vide, la ligne est coupée. Un simple clic la sélectionne.
- **Double-cliquez sur une ligne** pour ajouter un point de pliure, puis faites-le glisser pour contourner les blocs. Il s'aligne sur le point ou la broche voisine (librement avec **Alt**). Sélectionnez un point et appuyez sur **Suppr** pour le retirer ; la ligne reste reliée.
- Clic droit sur un endroit vide → **Forme des lignes** les dessine en courbes, à angles droits ou droites. Le menu du clic droit d'une ligne ne change que la forme de celle-ci.
- Les lignes s'épaississent avec le trafic par seconde et des points circulent sur celles qui portent du trafic. Une ligne vers Block affiche une impulsion pour chaque connexion bloquée.
- Clic droit sur une ligne de connexion dans le journal → **Afficher son chemin sur le canevas** met en évidence le chemin de cette connexion.

## Regrouper des blocs

- Sélectionnez plusieurs blocs et regroupez-les pour leur donner un nom et une couleur. Replié, un groupe devient un bloc unique (bouton de dépliage ou double-clic). Le bouton de repli de son en-tête le replie.
- Maintenez **Alt** et déposez un bloc dans la boîte d'un groupe pour l'y mettre, ou en dehors pour l'en retirer. Sans Alt, le bloc est seulement déplacé. **Retirer du groupe**, dans le menu du clic droit du bloc, le fait aussi. Ses lignes restent reliées.
- Ajoutez des ports avec **Ajouter un port d'entrée / Ajouter un port de sortie** dans l'en-tête du groupe. Le regroupement crée un port pour chaque ligne qui franchit la bordure. Un port est un passage à une voie, donc sans coût à l'exécution.
- Clic droit sur la boîte du groupe ou sur un groupe replié : renommer, couleur, replier/déplier, réglages (ordre des ports, suppression) et dissocier. Dissocier garde reliées les lignes qui passaient par les ports.
- Blocs qui se chevauchent : celui qui est sélectionné passe au premier plan. Sélectionner un bloc d'un groupe fait monter tout le groupe. Les blocs cachés par le cadre d’un groupe transparaissent, flous et assombris ; cliquez sur l’un d’eux pour le ramener devant.

## Couleurs et infos

- Clic droit → **Couleur du bloc** change la couleur de plusieurs blocs à la fois. Les groupes ont une couleur, les lignes aussi (une couleur différente pour chaque sortie de Router ou IF ; les lignes de passage et sans fil mélangent la couleur entrante).
- Les voies de passage et les ports de groupe fixent la couleur de leur ligne sortante avec le point de couleur dans la pastille.
- Le badge de latence est mesuré pour le bloc sélectionné ou pour tous.

## Raccourcis du canevas

| Touche | Action |
|---|---|
| Ctrl+Z / Ctrl+Y (Ctrl+Maj+Z) | Annuler / rétablir |
| F2 · Ctrl+D · Suppr | Renommer · dupliquer · supprimer |
| ← → ↑ ↓ | Déplacer les blocs sélectionnés |
| Ctrl+← → ↑ ↓ | Le bloc précédent / suivant le long des liens, ou au-dessus / en dessous |
| Entrée · Maj+F10 · Ctrl+G | Modifier · ouvrir le menu · grouper |
| Ctrl+0 | Ajuster la vue |
| Glisser avec le bouton du milieu | Déplacer la vue |
| Saisir une ligne et glisser | Déplacer seulement cette ligne vers une autre broche (la couper sur un endroit vide) |

# Types de blocs

## Blocs d'entrée

| Type | Description |
|---|---|
| SOCKS5 | Nom d'utilisateur / mot de passe facultatifs |
| SOCKS4 / 4a | Pas d'authentification, à n'utiliser que sur ce PC |
| HTTP | Authentification facultative. Peut être le proxy système du PC |
| HTTPS | Proxy HTTP sur TLS. Indiquez un certificat ou il est généré (les clients doivent ignorer la vérification) |
| SOCKS5 + HTTP | SOCKS5 et HTTP sur un seul port (reconnus au premier octet). Authentification facultative. Peut être le proxy système du PC |
| Serveur Shadowsocks | Chiffrements 2022 (blake3) et AEAD, générateur de mot de passe, lien de partage |
| Serveur Hysteria2 | Mot de passe, obfuscation Salamander, limite de débit par client. Ouvert au réseau, il utilise aussi le cœur officiel de Hysteria2 et le serveur d'authentification de RouteDock (blocage, limites par IP) |
| Serveur WireGuard | Clé du serveur, ajout d'appareils (clé et adresse automatiques), enregistrement ou copie d'un `.conf` par appareil. Définissez le réseau du tunnel et l'adresse à laquelle les appareils se connectent (automatique, une carte réseau de ce PC ou saisie). Répond lui-même au DNS des appareils (avec le DNS du PC ou le bloc DNS relié) |
| Serveur OpenVPN | UDP ou TCP. Ajout d'appareils (chacun avec son certificat), enregistrement ou copie d'un `.ovpn` par appareil pour l'application OpenVPN ; un appareil supprimé ne peut plus se connecter. Définissez le réseau du tunnel et l'adresse à laquelle les appareils se connectent (automatique, une carte réseau de ce PC ou saisie). Répond lui-même au DNS des appareils (avec le DNS du PC ou le bloc DNS relié). L'IPv6 des appareils est refusé et ne fuit pas ; choisissez **Autoriser** si la sortie a l'IPv6 |
| Redirection de port | TCP / UDP / les deux, vers une adresse:port de votre choix |
| Serveur DNS | Un serveur DNS pour d'autres appareils ou ce PC (UDP et TCP, port 53 par défaut). Répond avec les serveurs, règles et enregistrements du bloc DNS relié, sinon avec le DNS du PC |
| TUN | Trafic de toutes les applications. Pile mixed / system / gvisor, strict route, DNS Fake-IP, règles par programme |

## Réglages d'entrée

- **Démarrer avec l'application** et **Redémarrer automatiquement** (s'il s'arrête ou ne démarre pas, il réessaie après 3 s, puis moins souvent, jusqu'à une fois par minute).
- **Détecter le nom des sites** (sniffing) : lit le nom du site au début de chaque connexion (TLS, HTTP, QUIC) pour que les règles de domaine et les domaines autorisés s'appliquent aussi aux applications qui se connectent par adresse IP. Les cartes TUN le font toujours.
- **Port du fichier PAC** (cartes HTTP, SOCKS5 + HTTP et SOCKS5) : tant que la carte tourne, `http://<adresse de la carte>:<port>/proxy.pac` sert un fichier de configuration automatique du proxy. Réglez un navigateur, Windows ou un téléphone sur « proxy automatique » avec cette adresse ; les adresses locales vont en direct. « Copier l’adresse du fichier PAC » est dans le menu de la carte.
- **Adresse · port** : `127.0.0.1` = ce PC seulement, `0.0.0.0` = les autres PC aussi. **Vérifier la disponibilité** indique si le port est libre.
- **Réglages locaux (remplacements)** : domaines autorisés, bloquer le réseau privé, délai d'inactivité, journaliser les connexions, journaliser les détails de fermeture, serveur DNS, DNS via la sortie. Chacun affiche la valeur globale suivie ; choisissez-en une autre, ou **Valeur propre**, pour cette carte seule. Les valeurs par défaut viennent de **Réglages > Cartes et DNS**.
- **TUN** demande des droits d'administrateur : une invite UAC sous Windows, un mot de passe sous macOS et Linux. **Strict route** arrête aussi le trafic qui tente de contourner le TUN, mais peut casser IPv6 sous Windows ; ne l'activez que si nécessaire. **DNS Fake-IP** donne aux applications des adresses factices (198.18.x.x) et résout le vrai nom là où le trafic repart, pour que les noms ne fuient pas.

## Blocs de sortie

| Type | Description |
|---|---|
| Direct | Se connecter directement depuis ce PC. Adresse source, interface réseau, version d'IP (automatique mesure IPv4 et IPv6 par site et prend d'abord la plus rapide / IPv4 d'abord / IPv6 d'abord / IPv4 seulement / IPv6 seulement) |
| HTTP / HTTPS / SOCKS4 / SOCKS5 | Un proxy amont, avec compte facultatif |
| Shadowsocks | Chiffrements 2022 et AEAD. Plugins obfs / v2ray-plugin (websocket) / ShadowTLS (v1, v2, v3) |
| Hysteria2 | SNI, vérification ou épinglage du certificat, Salamander, Brutal (votre vrai débit de ligne en montant / descendant Mbit/s, 0 = BBR automatique), saut de ports (par exemple 20000-30000, avec un intervalle en secondes) |
| Hysteria (v1) | Chaîne d'authentification, obfuscation, montant / descendant Mbit/s (les deux requis), protocole UDP seulement |
| WireGuard | Tunnel en espace utilisateur. Clé privée, adresse, clé publique du serveur, clé prépartagée, allowed IPs, MTU, keepalive. Importer un `.conf` |
| VLESS | Sécurité none / TLS / REALITY (clé publique, short ID, SNI), flow `xtls-rprx-vision`, transport tcp / ws / grpc / httpupgrade / http / quic, empreinte uTLS |
| VMess | Chiffrement, alterId (0 = serveurs actuels), TLS, les mêmes transports |
| Trojan | Mot de passe, TLS, les mêmes transports |
| AnyTLS | Mot de passe, TLS (SNI, vérification, empreinte uTLS) |
| TUIC | v5, contrôle de congestion bbr / cubic / new_reno, relais UDP native / quic |
| SSH | utilisateur avec mot de passe ou clé privée (collée ou chemin de fichier), phrase de passe, clé d’hôte du serveur (vide = non vérifiée). TCP seulement : l’UDP ne passe pas |
| Abonnement | Une URL d'abonnement est un bloc. Choisissez le serveur vous-même (select) ou le plus rapide automatiquement (auto). Actualisation automatique, consommation et expiration affichées |
| Groupe | Plusieurs sorties comme une seule (voir l'onglet **Routage et groupes**) |
| Block | Une sortie qui refuse les connexions (voir les modes de refus plus bas) |

## Réglages de sortie

- **Via** : la propre connexion de cette sortie passe par une autre sortie (une chaîne). Vous pouvez aussi la relier sur le canevas.
- **Interface réseau** : sortir par une carte réseau précise (Tailscale, WireGuard, une application VPN, Wi-Fi...) sans changer les routes du PC. Choisissez **Ligne directe** pour sortir par une machine virtuelle (voir l'onglet **Ligne directe**).
- **SNI** : **Détecter depuis le serveur** lit le certificat du serveur, remplit le SNI et affiche son empreinte SHA-256. Utile en se connectant par IP ou à des serveurs qui vérifient le nom (comme le Hysteria2 officiel).
- **Fractionner la poignée de main TLS** (segments TCP / enregistrements TLS / les deux) et **ECH** (Encrypted Client Hello) : cachent aux filtres le nom du site dans la poignée de main TLS. ECH demande un serveur compatible ; sans configuration, elle est cherchée dans le DNS. Pas avec REALITY ; le fractionnement ne s'applique pas à QUIC (Hysteria, TUIC).
- **Multiplexage** (Shadowsocks, Trojan, VMess, VLESS sans Vision) : h2mux, smux ou yamux transporte de nombreuses connexions dans quelques-unes, avec remplissage et **TCP Brutal** (vitesse d’envoi / de réception fixe pour les lignes à pertes). Le serveur doit l’avoir activé : une carte serveur Shadowsocks de RouteDock a « Accepter le multiplexage ». Le `smux` de Clash est lu.
- **Épingler l'empreinte du certificat** : seul un certificat avec cette empreinte est accepté. Pour un serveur à certificat autosigné, désactivez la vérification et épinglez l'empreinte.
- **Vérifier la connexion** : se connecte à un site HTTPS via cette sortie avec les réglages actuels non enregistrés.

## Liens de partage et abonnements

- **Liens de partage** : `ss://` (SIP002 et ancien base64, avec plugin), `vless://`, `vmess://`, `trojan://`, `anytls://`, `tuic://`, `hysteria2://` et `hy2://` (avec Salamander et saut de ports), `hysteria://`, `socks://` et `socks5://`, `http://` et `https://`. Seules les adresses avec port et sans chemin sont lues comme proxy (pas l'adresse d'une page web).
- Vous pouvez ajouter un bloc depuis le presse-papiers, coller un lien dans l'éditeur et copier le lien d'une entrée de serveur. WireGuard importe un fichier `.conf` (le premier pair).
- **Abonnement** : l'adresse d'une liste de serveurs de votre fournisseur. RouteDock lit une liste de liens de partage (texte brut ou base64) et du YAML Clash (ss, vmess, vless+REALITY, trojan, anytls, hysteria2, hysteria, tuic, socks5, http, wireguard). Les entrées non prises en charge sont ignorées.
- **Récupérer comme** : quand un fournisseur envoie des listes différentes à des applications différentes, choisissez RouteDock / Clash / v2rayN. Si la liste revient vide, essayez Clash.
- L'adresse et les serveurs sont stockés chiffrés, donc cela démarre aussi hors ligne. La consommation et l'expiration indiquées par le fournisseur s'affichent sur le bloc. Le mode serveur le plus rapide mesure les serveurs toutes les quelques minutes et s'écarte de ceux qui cessent de fonctionner.

## Modes de refus

Un bloc Block choisit **comment refuser**.

| Mode | Effet |
|---|---|
| Connexion : refuser / abandonner / fermer / garder ouvert | Refus TCP RST et UDP ICMP / aucune réponse / TCP FIN / tarpit (jusqu'à 15 minutes) |
| DNS (cartes TUN et serveur VPN, conditions de domaine et geosite seulement) | Nom inexistant (NXDOMAIN) / adresse nulle (0.0.0.0, ::) |
| TLS | Alerte TLS (type au choix) / un certificat autosigné propre à chaque nom (erreur de certificat) |
| HTTP | Code d'état (403, 404, 410, 451, 503) / page vide (200) |

## Fonctions nécessitant le moteur sing-box

Les champs de l'éditeur qui nécessitent le moteur sing-box fourni l'indiquent : choisir une interface réseau, Salamander, DNS Fake-IP sur TUN, choisir un serveur DNS (DoT, DoH, DoQ, HTTP/3), épingler l'empreinte d'un certificat (sing-box 1.15 et suivants). Un serveur Hysteria2 ouvert au réseau utilise aussi le cœur officiel de Hysteria2. Les deux sont fournis avec la version.

# Routage et groupes

## Router

- Les règles sont vérifiées de haut en bas et **la première qui correspond l'emporte**. Sans correspondance, le trafic va vers la sortie **Par défaut**. Chaque règle a sa propre sortie : un bloc de sortie, Block ou un autre Router.
- **Conditions** : domaine (avec sous-domaines / exact / mot-clé), IP ou plage, pays GeoIP (`kr, jp, us`), catégorie Geosite (`google, netflix, category-ads-all`), port de destination (`443, 8000-9000`), nom de programme (`chrome.exe`), réseau privé.
- Dans une règle, une seule des conditions d'adresse (domaine, IP, GeoIP, Geosite, réseau privé) suffit ; le port et le programme doivent en plus correspondre. Séparez plusieurs valeurs par des virgules.
- L'éditeur montre les conditions de la règle : **Ajouter une condition** propose les autres (destination, programme et port, provenance), avec un sélecteur de programmes, et **Ajouter une règle** propose des modèles (publicités et traceurs → Block, réseau local → Direct, sites d'un pays, etc.).
- **IP / plage du client** (`192.168.0.10, 10.0.0.0/24`) envoie chaque appareil du réseau local par son propre chemin, et **Depuis les cartes** limite une règle aux cartes nommées (un Router partagé par plusieurs cartes). Les deux doivent aussi correspondre, comme le port et le programme.
- Les règles de programme valent pour les connexions de ce PC. RouteDock télécharge lui-même les fichiers de règles GeoIP et Geosite et les actualise chaque jour ; s'il n'y arrive pas, il garde la copie précédente.

## IF

- Une condition sépare le trafic en **then / else**.
- En mode **interrupteur manuel** (Ce qui décide → Un interrupteur, à la main), il n'y a pas de condition : allumé, tout va vers then ; éteint, vers else. C'est un kill switch pratique. Basculez-le sur le bloc, dans l'accueil ou depuis le menu et la fenêtre d'état de la zone de notification. Les cartes en cours ne redémarrent pas : seules les connexions qui prennent désormais un autre chemin sont fermées. (Si un seul côté utilise une machine virtuelle de Ligne directe, la carte redémarre.)

## Groupe

- **auto** : utilise le membre le plus rapide. Vous réglez l'adresse de test, l'intervalle (10 à 3600 s) et la tolérance (0 à 5000 ms). Il ne change que si un autre membre est plus rapide de plus que la tolérance.
- **failover** : utilise le premier membre qui fonctionne. Quand il échoue, il passe au suivant et y reste jusqu'à ce que celui-ci échoue aussi.
- **select** : utilise le membre que vous choisissez, que vous changez dans l'éditeur, dans le menu du clic droit du bloc ou dans la zone de notification. Les cartes en cours ne redémarrent pas : seules les connexions passant par ce groupe sont fermées, et les nouvelles utilisent le nouveau membre.
- Choisissez les membres dans l'éditeur ou reliez-les sur le canevas à la sortie **members** du groupe. Un groupe sans membre est une erreur. Il n'y a pas de répartition de charge.

## Bloc DNS

- Il se place juste derrière une carte (carte → DNS → router ou sortie). Les cartes qui passent résolvent les noms avec ce bloc au lieu de leurs propres réglages DNS, et leur trafic continue tout droit. Derrière un router ou une sortie, il ne fait rien.
- **Serveurs** : simple (UDP), TCP, DoT (`tls://`), DoH (`https://`), DoQ (`quic://`), HTTP/3 (`h3://`), `local` (le DNS du PC). Par serveur, vous pouvez choisir la sortie par laquelle il est interrogé (par exemple le DNS de l'entreprise via le VPN de l'entreprise), le serveur par défaut, l'interrogation simultanée de tous (race, jusqu'à 5) et la famille d'adresses.
- **Règles** : de haut en bas, elles regardent domaine, suffixe, mot-clé ou Geosite et interrogent un autre serveur, ou répondent nom inexistant (NXDOMAIN) ou adresse nulle (0.0.0.0).
- **Enregistrements** : réponses fixes A, AAAA, CNAME et TXT, comme un fichier hosts. `*.nom` couvre tous les noms en dessous.
- Les cartes TUN, serveur WireGuard et serveur OpenVPN répondent elles-mêmes aux requêtes DNS de leurs applications et appareils. Une entrée de serveur DNS peut aussi être reliée à ce bloc.

## Chaînes (via) et UDP

- Choisissez **Via** sur une sortie et sa connexion passe par une autre sortie (par exemple par un proxy d'entreprise vers un serveur Shadowsocks). UDP fonctionne sur une chaîne, et un double VPN (WireGuard dans WireGuard) aussi.
- Hysteria et Hysteria2 utilisent QUIC (UDP), donc ils **ne peuvent pas passer par une autre sortie**.
- WireGuard et TUIC ont besoin d'UDP, donc ils ne peuvent pas passer par un proxy HTTP, HTTPS ou SOCKS4 ni par Direct. Ce par quoi ils peuvent passer : Shadowsocks, Hysteria, Hysteria2, WireGuard, SOCKS5, VLESS, VMess, Trojan, TUIC et les abonnements.
- Direct termine une chaîne, et aucune chaîne ne passe par un groupe. L'éditeur et les vérifications signalent comme erreurs les combinaisons qui ne vont pas.

## Passage et paires sans fil

- Un **passage** est une boîte qui range le câblage. Vous réglez le nombre d'entrées et de sorties (voies) et modifiez le câblage interne en **Droit** ou **Routé** (câbler les voies librement). Chaque voie a une pastille de nom (double-clic pour renommer) ; replié, c'est un petit bloc, mais ses lignes internes restent visibles.
- Une **paire sans fil** relie deux blocs éloignés sans ligne. Le bloc d'entrée et le bloc de sortie portent le même numéro de paire.
- Aucun ne coûte rien à l'exécution ; ils ne font que ranger les chemins.

# Journal, statistiques et test réseau

## Journal

- Couleurs par niveau, filtre par carte et niveau, recherche (Ctrl+F), copier et effacer. Les longues lignes défilent sur le côté (barre en bas, ←→) ; **Couper les longues lignes** les replie à côté de l'heure et du niveau, et ce choix est conservé.
- Sélection de lignes : clic, Maj ou Ctrl+clic, glisser, Maj+↑↓, Début / Fin, Ctrl+A. Ctrl+C ou clic droit [Copier] copie seulement les lignes choisies, ou toutes les lignes visibles si rien n'est choisi. Échap annule la sélection.
- Le début et la fin des connexions sont journalisés (octets et durée à la fin), et une connexion bloquée indique pourquoi : hors de la liste autorisée, réseau privé, IP bloquée, port propre, règle du router, RouteDock éteint.
- Clic droit sur une ligne de connexion → **Afficher son chemin sur le canevas** pour voir son chemin sur le canevas.

## Fichiers de journal et journal d'événements

- **Enregistrer dans un fichier** démarre un nouveau fichier tous les 2 Mo et garde 3 sauvegardes. **Masquer les adresses dans les journaux enregistrés** ne laisse que le début des IP publiques et un court code à la place des noms de sites (un même site reçoit toujours le même code). L'écran montre toujours tout.
- Le **journal d'événements** est toujours actif. Il ne garde que les lignes d'erreur, d'avertissement, de réglage et d'information dans un fichier par jour (`events-AAAA-MM-JJ.log`) pendant 7 jours : pourquoi une carte s'est arrêtée ou a redémarré, redémarrages automatiques et changements d'état des machines virtuelles de Ligne directe.
- Ouvrir le dossier des journaux, la taille des journaux enregistrés et [Supprimer les fichiers de journal] sont, avec la sauvegarde quotidienne des journaux, dans **Réglages > Journaux et sauvegarde**.

## Statistiques

- Six tuiles : TCP et UDP actifs, connexions totales, téléchargement, envoi, bloquées / échouées.
- Un graphique de 60 secondes en total / par carte / par sortie. L'échelle montre les débits et, au survol, la valeur de chaque ligne pour cette seconde.
- Clic droit sur le graphique : copier les valeurs (un tableau par seconde), fréquence d'actualisation (1, 2, 5 s, pause), effacer le graphique.

## Test réseau

Les onglets du haut choisissent le **test de connexion** ou le **test de débit**.

- Le **test de connexion** teste 56 sites par défaut (32 pays et régions) et vos propres sites (jusqu'à 30), six à la fois. C'est le moyen le plus rapide de voir qu'une carte ou une sortie sort vraiment.
  - Les lignes suivent l'ordre de la cascade par défaut. Chaque barre se divise en proxy (la connexion au proxy de ce PC), connexion (par la sortie jusqu'au site), TLS, attente (de la requête au premier octet) et réponse ; survolez une barre pour voir le temps de chaque étape.
  - La **latence** est une nouvelle connexion jusqu'à son premier octet, le **ping** une requête sur une connexion déjà ouverte jusqu'à sa réponse (la médiane des pings de chaque site) et la **gigue** l'écart entre les pings. Le ping ICMP ne traverse pas un proxy, une petite requête HTTPS le remplace donc.
  - Pour une carte TUN, WireGuard ou OpenVPN, c'est le chemin vers l'extérieur qui est testé (règles, sortie, DNS), pas le tunnel lui-même. Une redirection de port ou une carte serveur DNS ne peut pas être testée.
- Le **test de débit** mesure ping, latence, réception et envoi par une carte en cours ou une sortie.
  - Choisissez un serveur (automatique = le plus proche, ou un par région et pays) ou ajoutez le vôtre avec **Ajouter un serveur** (`{bytes}` dans l'adresse de réception devient la taille).
  - Choisissez la quantité dans chaque sens (de 1 Ko à 1 Go, 20 Mo par défaut) et les connexions simultanées. Une petite quantité montre plus la latence que le débit ; au-delà de 100 Mo, chaque connexion l’envoie en parties d’environ 100 Mo.
  - Le téléchargement et l’envoi ont chacun leur graphique sur toute la largeur : les points se resserrent vers la gauche à mesure qu’ils arrivent. Les débits sont indiqués sur le côté et les secondes dessous ; plus bas, sur les mêmes secondes, figurent le ping et la gigue pendant le transfert. Survolez un graphique pour voir le temps, le débit, le ping, la gigue et la quantité passée à cet instant.
  - Les pings continuent pendant la réception et l'envoi : le **ping en charge** montre combien le délai augmente quand la ligne est pleine (bufferbloat).

## Latence

Le badge de latence du canevas est mesuré pour le bloc sélectionné ou pour toutes les sorties. Les abonnements et les groupes auto mesurent eux-mêmes leurs serveurs et prennent le plus rapide.

**Tester la vitesse (réception et envoi)** (menu clic droit d’une sortie) ouvre l'onglet de débit du test réseau et lance la mesure de cette sortie. Le résultat s'affiche dans l'onglet et le badge du bloc affiche `↓ 85 ↑ 20 Mbps`. Une seule mesure à la fois.

- **Abonnement pour les autres appareils** (Réglages → Accès à distance) : les téléphones et autres PC du réseau ajoutent une adresse comme abonnement et reçoivent les cartes serveur en cours qu’ils peuvent joindre (Shadowsocks, Hysteria2, SOCKS5, HTTP), en liens de partage ou, avec `/clash` à la fin, en fichier Clash. Gardez l’adresse privée : elle contient les mots de passe.

- **Consommation dans le temps** (Statistiques) : en plus de la minute en direct, le graphique montre la dernière heure, le dernier jour ou 30 jours, et les totaux du jour et du mois ; ils sont conservés entre les redémarrages (`usage.json`). Une carte peut avoir une **limite mensuelle** (Go, dans son éditeur) : l’atteindre notifie, ou notifie et arrête la carte.

- Page **Connexions** (Alt+3) : les connexions ouvertes de toutes les cartes en cours, actualisées chaque seconde : destination, débit, carte, client, programme, sortie et règle appliquée, volume et durée. Filtrez par n’importe quel mot, fermez une connexion ou toutes celles affichées.

- **Listes de règles** (condition de routeur « Liste de règles (URL ou fichier) ») : une adresse web ou un fichier contenant un rule-set sing-box (.srs ou .json), un rule-provider Clash, une liste AdGuard / Adblock ou un fichier hosts. RouteDock la convertit en rule-set ; une liste web est rafraîchie chaque jour (la dernière copie sert hors ligne), un fichier est relu à chaque démarrage.

- **Notes, recherche et mini-carte du canevas** : « Note », dans le menu du clic droit du canevas vide, pose du texte libre (déplacez-la par sa bande du haut) ; Ctrl+F trouve des blocs par nom ou texte, Entrée passe au suivant ; « Mini-carte », dans la barre d'outils (dans son menu « Plus d'options » si la fenêtre est étroite), montre tout le tableau dans un coin, un clic y mène.

- **Une nouvelle carte, pas à pas** : s’ouvre depuis le guide sur un tableau vide, depuis les cartes de l’accueil et par **Nouvelle carte, pas à pas...** dans le menu du canevas. Choisissez qui l’utilise, par où elle sort, puis son nom et son port ; RouteDock la crée, la démarre et vérifie la connexion. Depuis le guide, vous pouvez aussi explorer vous-même.

- **Profils** (clic droit sur le canevas vide → Profils) : gardez des tableaux entiers sous des noms comme Maison et Travail et basculez en une fois ; le tableau quitté est d’abord enregistré dans son profil et les cartes à démarrage auto du nouveau démarrent. `routedock-ctl profile <nom>` bascule aussi.

- **Routines** (page dédiée, Alt+5) : des étapes faites dans l’ordre quand quelque chose les lance. **Quand** (un seul déclencheur suffit) est un moment (une heure, les jours choisis, le démarrage de RouteDock, une carte qui s’arrête sur une erreur) ou un état qui dure : un Wi-Fi, un réseau filaire, une carte réseau, le nom d’un réseau, la plage d’adresses de ce PC, l’adresse de la passerelle, aucun réseau, la passerelle ou une adresse qui répond, une période de la journée (`22:00`–`06:00` passe minuit), des jours de la semaine, une carte en marche, un interrupteur activé, une autre routine active ou aucune. On peut en réunir plusieurs dans un groupe et inverser chaque condition (**Non**). Sans déclencheur, elle ne se lance qu’à la main (**Lancer maintenant**). **Seulement si** est vérifié au moment du départ. **Ce qu’elle fait** : charger un profil, activer ou désactiver un interrupteur ou RouteDock, démarrer ou arrêter une carte, choisir le membre d’un groupe, afficher une notification, lancer une autre routine, attendre, choisir avec **Si… sinon…**, ou s’arrêter là. **Quand c’est fini** (l’état n’est plus vrai), les étapes restantes sont abandonnées et elle laisse tout tel quel, remet ce qu’elle a changé (pas ce que vous avez changé à la main entre-temps) ou fait d’autres étapes ; désactiver ou supprimer une routine ne fait rien de plus. Si deux démarrent en même temps, le profil de la première est chargé. TUN et cartes virtuelles ne comptent pas comme réseaux.
- **Une adresse répond** vérifie une IP ou un nom (ping), `hôte:port` ou une URL : `https://` et `http://` (toute réponse sauf une erreur du serveur), `tls://`, `dns://`, et d’autres comme `ssh://`, `rdp://`, `smb://` (si le port s’ouvre). On peut passer par une carte réseau précise, et **Vérifier maintenant** l’essaie tout de suite. C’est vérifié toutes les 30 secondes et juste après un changement de réseau ; il faut deux échecs de suite pour compter comme sans réponse. Les certificats ne sont pas vérifiés, et UDP ne peut pas l’être. Quand une carte TUN est en marche, choisissez une carte réseau : à travers le TUN, un ping ou un port peut sembler répondre alors qu’il n’y a rien.

- **Importer une configuration entière** (menu du canevas → Importer une configuration Clash / sing-box..., ou `routedock-ctl import <fichier>`) : un YAML Clash / mihomo ou un JSON sing-box devient des blocs : ses serveurs, ses groupes de proxys en groupes, ses règles en un Router (DOMAIN, DOMAIN-SUFFIX, DOMAIN-KEYWORD, IP-CIDR, GEOIP, GEOSITE, DST-PORT, PROCESS-NAME, SRC-IP-CIDR, RULE-SET, MATCH) et une carte Mixed arrêtée sur son port. Ce qui n’a pas de bloc (règles AND/OR, fournisseurs) est noté dans le journal.

- **Cartes serveur pour d’autres appareils** : entrées VLESS (TLS ou REALITY, flow Vision), VMess, Trojan, TUIC et AnyTLS. Une nouvelle carte reçoit tout de suite un UUID / mot de passe (et, pour REALITY, une paire de clés et un Short ID) ; en TLS, un certificat auto-signé est créé si vous n’en donnez pas. Le QR de la carte, « Copier l’adresse » et l’abonnement pour d’autres appareils donnent le lien de partage correspondant.

- **Tableau de bord web** (Réglages → Accès à distance) : une page pour le navigateur d’un téléphone sur le même réseau, à une adresse secrète (Copier ou QR code). Elle montre et modifie les cartes, les interrupteurs IF, les groupes choisis à la main et les profils (démarrer / arrêter, activer / désactiver, membre, profil, interrupteur général de RouteDock). Quiconque a l’adresse peut l’utiliser : gardez-la privée. L’adresse d’écoute se règle aussi : 0.0.0.0 pour tous les réseaux, 127.0.0.1 pour ce PC seulement, ou une adresse de ce PC. Le port a sa propre ligne : **Automatique** choisit un port libre qu’aucune carte n’utilise et le garde tant qu’il reste libre ; sans Automatique, le port est réservé au tableau de bord et l’enregistrement est refusé tant qu’une carte écoute dessus.
- **Tableau de bord : plus de commandes, HTTPS et connexion.** Onglets : Accueil (cartes avec débit et connexions, interrupteurs, groupes, profils ; le crayon modifie le nom, le port et « Démarrer avec RouteDock » d'une carte), Actions (tout démarrer / arrêter, fermer toutes les connexions, tests de connexion et de vitesse des cartes en marche, test de vitesse et IP de sortie des blocs de sortie, résultats), Statistiques (le trafic en graphique, en direct ou sur la dernière heure, le dernier jour ou le dernier mois, au total, par carte ou par sortie ; le trafic d'aujourd'hui et de ce mois, et le mois de chaque carte face à sa limite ; sous **Connexions**, ce qui est ouvert en ce moment, avec un filtre et des boutons pour fermer une connexion ou toutes celles affichées, seulement si la page demande un mot de passe ou un fichier de clé), Journal (les 100 dernières lignes) et Réglages (surveillance des sorties, abonnement, routines activées / désactivées, enregistrer comme profil, les licences open source de la page). **HTTPS** : Désactivé, Auto-signé (noms et jours au choix ; les navigateurs avertissent tant que vous ne lui faites pas confiance), Fichiers de certificat (certificat PEM avec sa chaîne et clé ; **Lire le certificat** montre l'émetteur, les noms et les dates) ou Let's Encrypt (un domaine qui pointe vers ce PC ; vérification par HTTP sur le port 80 ou par DNS avec un jeton d'API Cloudflare conservé chiffré ; service de test, renouvellement automatique, **Obtenir le certificat maintenant**). TLS 1.3 d'abord, 1.2 pour les clients plus anciens, HTTP/2 si le navigateur le propose et HTTP/3 avec un certificat de confiance. Avec HTTPS, les navigateurs qui le peuvent y sont redirigés ; seuls les autres clients reçoivent HTTP. La **connexion** demande un mot de passe (conservé uniquement sous forme de hachage) ou un fichier de clé créé par RouteDock ; elle dure jusqu'à la fermeture de l'onglet ou, avec **Se souvenir de cet appareil**, un cookie pendant les jours choisis. **Déconnecter tous les appareils** les termine tous. Si l'adresse a fuité, **Nouvelle adresse** en crée une autre aussitôt : l'ancienne cesse de fonctionner et chacun se reconnecte (l'abonnement a le même bouton). La page parle la langue de l'appareil sur lequel elle s'ouvre ; son onglet Réglages permet d'en choisir une autre, conservée dans ce navigateur.

**Vérifier l’IP et le DNS de la sortie** (menu d’une sortie) affiche l’adresse vue par les sites via cette sortie, avec son pays et son réseau, et les serveurs DNS qui résolvent les noms pour elle (avec le service bash.ws). Un avertissement apparaît si les serveurs DNS sont dans un autre pays.

**Surveiller les sorties** (Réglages > Cartes et DNS) mesure toutes les quelques minutes les sorties des cartes actives. Quand l’une échoue deux fois de suite, une notification et une ligne du journal le signalent, et de nouveau quand elle répond.

# Réglages et sauvegarde

## La page des réglages

Les paramètres ont un onglet par catégorie : Cartes et DNS / Affichage / Système et démarrage / Accès à distance / Ligne directe / Journaux et sauvegarde / Verrouillage de l'application / À propos. Le mode d'emploi (cette aide) et les licences sont sous À propos. Les réglages d'une fonction qu'on active et désactive en entier (tableau de bord web, connexion, abonnement, sauvegardes automatiques) n'apparaissent sous son interrupteur que lorsqu'elle est activée. Quand vous changez quelque chose, une barre apparaît en bas : [Appliquer] ou Ctrl+S enregistre, [Annuler] rétablit. Vous pouvez d'abord regarder une autre page : les changements attendent que vous les appliquiez ou les annuliez.

Le champ de recherche au-dessus des paramètres (Ctrl+F) trouve un réglage dans tous les onglets par n'importe quel mot de son nom ou de sa description. Chaque résultat indique où il se trouve ; Entrée ou un clic y mène et met la ligne en évidence un instant. Si le réglage se trouve dans une fonction désactivée, le résultat mène à l'interrupteur de cette fonction : activez-la pour voir le réglage. Les flèches haut et bas parcourent les résultats, Échap ferme la liste.

## Affichage

Langue (8), **Termes techniques** (les mots réseau comme inbound, outbound et routeur tels que les outils et la documentation les écrivent, au lieu de mots simples), thème (système / clair / sombre), couleur du thème (défaut de l'application / accent du système / préréglage / personnalisée), taille du texte, ailerons de flux et **Quitter avec le bouton X**. L'opacité de la fenêtre, les polices de l'interface et du journal et la taille du texte du journal sont aussi ici.

## Système et démarrage

- **Démarrer à l'ouverture de session** : seule l'icône de notification apparaît. Activez **Ouvrir la fenêtre à l'ouverture de session** pour avoir aussi la fenêtre ; **Masquer la notification de démarrage** supprime l'avis qui dit ce qui tourne. (Jusqu'à la 4.6, la fenêtre s'ouvrait à l'ouverture de session sauf si l'avis était masqué.)
- **Exécuter en tant qu'administrateur** (Windows) : dès le prochain démarrage, une seule copie élevée s'ouvre via UAC. Si vous refusez UAC, il continue sans droits d'administrateur et le journal reçoit un avertissement.
- **Raccourcis** : fonctionnent dans tout programme tant que RouteDock tourne : allumer ou éteindre RouteDock, basculer un interrupteur IF, passer un groupe choisi à la main à son membre suivant. Cliquez sur le champ et appuyez sur les touches (Ctrl, Alt ou Win avec une touche ; F1–F24 seules). Une touche déjà prise par un autre programme s’affiche en rouge. Sous Linux, X11 seulement.
- **Ligne de commande** : `routedock-ctl` (à côté de RouteDock) pilote l’application en cours depuis un terminal ou un script : `routedock-ctl status`, `start|stop|restart <card|all>`, `switch <name> on|off|toggle`, `group <name> <member>`, `on|off`. Les noms ignorent la casse. Code de sortie 0 = fait, 1 = non fait, 3 = RouteDock ne tourne pas.
- **Raccourcis sur le bureau** (Windows) : clic droit sur une carte ou un bloc interrupteur du canevas, ou sur une routine, puis **Créer un raccourci sur le bureau**. L'ouvrir bascule l'interrupteur, démarre ou arrête la carte, ou lance la routine, et une notification indique le résultat ; le bloc peut être renommé. Si RouteDock n'est pas lancé, il démarre d'abord dans la zone de notification. Quand l'application est verrouillée, l'écran s'assombrit et demande le déverrouillage (d'abord Windows Hello, s'il est configuré) : seule cette action est faite, tout le reste reste verrouillé. Échap ou **Annuler** abandonne. Pour ne pas être interrogé, ajoutez `--key "E:\routedock.key"` (un fichier clé enregistré comme moyen de déverrouillage) à la fin de **Cible** dans les propriétés du raccourci : cette action est faite aussitôt, tout le reste reste verrouillé. Tant que le fichier est là, toute personne utilisant ce PC peut le faire, gardez-le donc plutôt sur une clé USB. S'il manque, s'il est faux ou si un code en deux étapes est nécessaire, la question est posée comme d'habitude. Son icône est bleue tant que la carte ou l'interrupteur est activé et rouge tant qu'il est désactivé, si le raccourci reste sur le bureau. Celle d'une carte devient rouge quand RouteDock se ferme.
- **Pare-feu Windows**, bloquer l'accès externe : active ou désactive une règle qui bloque les connexions d'autres PC vers RouteDock, sing-box et Hysteria (UAC). Le même PC (127.0.0.1) fonctionne toujours. Si une règle créée par Windows quand sa demande d'autorisation a été fermée ou refusée empêche les autres appareils d'entrer, la carte, le journal et cette page l'indiquent, et **Autoriser** la supprime (UAC).

## Cartes et DNS

- **Domaines autorisés** (`*` = tous, `*.example.com` = sous-domaines inclus), **bloquer le réseau privé** (IP privées, localhost) et **délai d'inactivité**. Aussi : **journaliser les connexions** et **journaliser les détails de fermeture**.
- **Serveur DNS** (plusieurs séparés par des virgules) et **DNS via la sortie**.
- Chaque carte peut les remplacer par ses réglages locaux dans l'éditeur.
- **Surveiller les sorties**, avec les minutes entre les vérifications.

## Accès à distance

Le **tableau de bord web** (port, adresse d'écoute, son adresse, HTTPS), la **connexion** et l'**abonnement pour les autres appareils**, chacun sur sa carte. Ce que fait chacun est décrit plus haut sous **Latence**.

## Moteur

La version du sing-box fourni est indiquée sous **À propos**. **Utiliser le dernier sing-box** (expérimental, sous **Système et démarrage**) télécharge la version la plus récente en arrière-plan.

## Journaux et sauvegarde

- **Journaux** : enregistrer dans un fichier, le dossier des journaux, masquer les adresses dans les journaux enregistrés, la taille des journaux enregistrés et leur suppression, et **Sauvegarder maintenant** avec l'heure de la dernière sauvegarde des journaux.
- **Sauvegarde manuelle** : enregistre tous les blocs, cartes et réglages, ainsi que vos profils, extraits et préfabriqués, dans un fichier `.rdconf`, chiffré avec un mot de passe de votre choix (8 caractères au moins). Sans lui, personne ne peut l'ouvrir, et un mot de passe oublié est irrécupérable. **Restaurer depuis une sauvegarde**, ou un double-clic sur le fichier (Windows, version installée), demande le mot de passe et montre le contenu : **Remplacer** met tout ce qu'il contient à la place du vôtre (Ctrl+Z ramène les blocs), **Ajouter** place ses blocs sous les vôtres, non démarrés. Les profils, extraits et préfabriqués viennent avec : **Remplacer** prend ceux du fichier quand le nom est le même (Ctrl+Z ne les ramène pas ; la fenêtre les nomme avant), **Ajouter** garde les vôtres et ajoute ce qui diffère, et aucun des deux ne supprime les autres. Les sauvegardes `.json` des versions précédentes s'ouvrent aussi. Les chemins des moteurs définis sur ce PC et les appareils connectés au tableau de bord ne changent pas. N'utilisez que des fichiers de personnes de confiance : votre trafic va là où le fichier l'indique.
- **Sauvegarder les paramètres automatiquement** : enregistre vos réglages d'elle-même à l'intervalle et dans le dossier définis ; les sauvegardes plus anciennes que la durée définie peuvent être supprimées. Même sauvegarde automatique désactivée, **Sauvegarder maintenant** enregistre une fois.
- **Sauvegarder les journaux chaque jour** : regroupe les journaux de chaque jour dans un tar.xz ; définissez combien de temps les garder (jours, mois, années) et les sauvegardes plus anciennes sont supprimées automatiquement.
- Les sauvegardes automatiques des paramètres sont **verrouillées avec DPAPI** par défaut (elles ne s'ouvrent que pour ce compte utilisateur Windows), de sorte que les mots de passe ne sortent pas en clair. Pour une sauvegarde à utiliser sur un autre PC, activez l'interrupteur **Restaurable sur d'autres PC**. Le fichier contient alors les mots de passe tels quels, conservez-le donc avec soin.
- Si vous restaurez sur un autre PC, les mots de passe sont rechiffrés sur ce PC.

## Mises à jour (Système et démarrage)

**Rechercher les mises à jour automatiquement** (une fois par jour, n'envoie que la version de l'application) et un bouton **Vérifier maintenant**. Une nouvelle version est téléchargée pour ce PC, vérifiée avec SHA256SUMS et installée. Cela ne marche que depuis une copie installée, et l'installateur ferme un RouteDock en cours avant de modifier les fichiers. S'il tourne en administrateur, on vous demande s'il faut le quitter. Tant qu'une version plus récente existe, la barre de titre affiche un bouton de téléchargement plein : il montre les nouveautés.

## Barre de titre

Sous Windows 11, RouteDock dessine sa propre barre de titre (Windows 10 garde la normale). Le bouton **Opacité** ouvre un curseur qui rend la fenêtre translucide, et le bouton **épingle** garde la fenêtre toujours au premier plan. Avec le verrouillage de l'application, il y a aussi un bouton qui verrouille aussitôt. La position de la fenêtre est mémorisée. Dans une fenêtre étroite, la liste des pages se replie : ouvrez-la avec le bouton **menu** en haut à gauche.

## Fonctions de sécurité

- Elle empêche la boucle sans fin d'une carte qui se reconnecte à son propre port.
- Les échecs d'authentification sont enregistrés, une IP qui échoue sans cesse est bloquée un moment, et les connexions par IP sont limitées.
- Les connexions TCP sans données pendant le délai d'inactivité sont fermées.
- Les mots de passe, clés et adresses d'abonnement sont stockés chiffrés (DPAPI de Windows, trousseau macOS, Secret Service de Linux, ou un fichier de clé dans le dossier des réglages s'il n'y a pas d'autre endroit). Le fichier de configuration du moteur n'existe que pendant son exécution.

## Verrouillage de l'application

Paramètres > **Verrouillage de l'application** chiffre tous les paramètres (cartes, profils, sauvegardes automatiques, clés des certificats) et demande une méthode de déverrouillage à l'ouverture de RouteDock et avant toute modification. Les cartes continuent de fonctionner pendant le verrouillage ; le panneau de la barre d'état cache ses interrupteurs jusqu'à son déverrouillage (dans le panneau lui-même ou dans la fenêtre), et la ligne de commande et le tableau de bord web ne peuvent que lire.

- **Méthodes de déverrouillage** : un mot de passe (au moins 8 caractères), un code PIN (6 à 12 chiffres, sur ce PC et ce compte uniquement), un **Fichier clé** (n'importe quel fichier de 16 octets ou plus, ou un nouveau créé avec **Créer un fichier clé...** ; à garder sur une clé USB, par exemple), **Windows Hello** (visage, empreinte ou code PIN Windows ; affiché là où Hello est configuré) ou **Ce compte système** (sans saisie ; pour ouvrir à la connexion). N'importe laquelle ouvre.
- **Touch ID** (Mac) et **Empreinte digitale** (Linux, via fprintd : un doigt enregistré avec `fprintd-enroll` et un trousseau Secret Service) y remplacent Windows Hello. Le système vérifie le doigt, puis RouteDock prend une clé gardée dans le trousseau de session, donc cela ne marche que sur cet ordinateur et ce compte. La vérification du doigt est faite par l'application : elle arrête quelqu'un devant votre session déverrouillée, pas un programme qui tourne déjà sous votre compte (comme le PIN).
- **Noms** : donnez un nom à un moyen en l'ajoutant (**Nom (facultatif)**) ou plus tard avec son bouton crayon, pour distinguer deux du même type (deux mots de passe, une clé de sécurité du travail et de la maison). L'écran de verrouillage montre le moyen utilisé sur une ligne avec son icône, son nom et son type ; cliquez dessus pour en choisir un autre. La phrase de récupération vient en dernier.
- **Mettre le verrouillage en pause** : le bouton de verrouillage de la barre de titre verrouille aussitôt ; **Mettre le verrouillage en pause** dans Paramètres > Verrouillage de l'application arrête les verrouillages automatiques (inactivité, verrouillage de l'écran, veille, ouverture de la fenêtre) **jusqu'à ce que je le réactive** ou **pour une durée** : cochez une ou plusieurs durées (5 min à 2 sem.), elles s'additionnent, 30 jours au plus. Les changements de réglages sont toujours confirmés, et la pause elle-même se confirme comme un changement de réglage (par l'administrateur si le verrouillage administrateur est actif). Redémarrer RouteDock garde la pause ; redémarrer l'ordinateur ou se déconnecter y met fin (jusque-là, la clé des données est gardée sous ce compte, liée à ce démarrage). Verrouiller à la main y met fin aussi.
- **Barre d'état et ordre** : le panneau de la barre d'état se déverrouille seul. Y déverrouiller n'ouvre que la barre d'état (interrupteurs, groupes, menu et raccourcis) ; la fenêtre demande toujours. Déverrouiller la fenêtre ouvre aussi la barre d'état, et tout verrouillage (à la main, inactivité, écran verrouillé) verrouille les deux. Les changements de paramètres ne sont jamais confirmés depuis la barre d'état. Appuyez sur **Modifier l'ordre** au-dessus de la liste, puis utilisez les flèches à côté des moyens pour changer leur ordre ; **Terminé** y met fin : le premier est celui que l'écran de verrouillage montre d'abord. **Déverrouillage dans la zone de notification** choisit le moyen que le panneau montre d'abord (le premier de la liste, sauf choix contraire) ; les autres y sont aussi à un clic.
- **Réseau de confiance** : ouvre les données tout seul tant que le PC est sur un réseau qui remplit toutes les conditions indiquées : MAC de la passerelle, plage IP, nom du Wi-Fi, suffixe DNS. **Utiliser ce réseau** les remplit à partir du réseau actuel. Comme **Ce compte système**, il ne fait que démarrer les cartes ; la fenêtre reste verrouillée. N'importe qui sur ce réseau peut imiter ces conditions : à utiliser là où une fenêtre verrouillée suffit (un PC de bureau qui ne doit pas demander à chaque démarrage).
- **Code en deux étapes** : **Configurer** affiche un QR code pour une application d'authentification (Google Authenticator, Microsoft Authenticator, 1Password, Aegis...) ; saisissez son code pour l'activer. Après un moyen de déverrouillage, le code à 6 chiffres est aussi demandé, à chaque déverrouillage ou seulement pour confirmer les changements. Un code erroné compte comme un mot de passe erroné. La phrase de récupération ouvre sans lui, au cas où le téléphone serait perdu.
- **Clés de sécurité** (Windows) : une **Clé de sécurité (FIDO2)** (une YubiKey 5, SoloKey, Titan... avec `hmac-secret` ; Windows demande deux touches à l'ajout, une au déverrouillage) ou une **YubiKey (défi-réponse)** (emplacement 2 réglé d'abord en défi-réponse HMAC-SHA1 dans YubiKey Manager ; comme KeePassXC). La clé répond à une question fixe par un secret qu'elle seule peut produire : comme un fichier clé, elle ouvre donc les paramètres sur un autre PC aussi. Gardez un autre moyen : une clé perdue ne se remplace pas. Pas encore sur macOS ni Linux.
- **Clé d'accès du téléphone (ce PC)** : pour un téléphone dont les clés d'accès ne fournissent pas de secret (celles de Samsung, par exemple). Le téléphone signe à chaque fois un nouveau défi et RouteDock vérifie la signature avec la clé enregistrée à l'ajout ; la clé de l'emplacement reste dans le magasin de ce compte du système, comme celle du code PIN. Elle ne marche donc que sur ce PC et ce compte, et quelqu'un déjà connecté sous votre nom pourrait passer sans le téléphone. Des clés d'accès avec PRF (Gestionnaire de mots de passe de Google, trousseau iCloud) s'ajoutent plutôt comme **Clé de sécurité (FIDO2)**, plus forte.
- **Serveur de clés de l'entreprise (Tang)** : ouvre les données tout seul tant que ce PC peut joindre le serveur [Tang](https://github.com/latchset/tang) de l'entreprise (celui que Clevis utilise pour déverrouiller les disques). Saisissez son adresse et appuyez sur **Rechercher** : l'empreinte de la clé de signature du serveur s'affiche, et elle doit correspondre à celle que donne l'administrateur (sinon un faux serveur pourrait être approuvé). Le serveur n'apprend jamais la clé ; il répond seulement à une question masquée, et la clé de l'emplacement exige aussi le magasin de ce compte du système, donc elle ne marche que sur ce PC et ce compte. Comme **Réseau de confiance**, elle démarre seulement les cartes ; la fenêtre demande toujours. Le verrou interroge le serveur toutes les 15 secondes tant que les données sont fermées, et le journal indique l'ouverture.
- **Phrase de récupération** : 12, 18 ou 24 mots anglais créés à l'activation. Notez-les : ils ouvrent les paramètres quand toutes les autres méthodes sont perdues, et deux d'entre eux sont redemandés pour vérifier. **Créer une nouvelle phrase** rend l'ancienne inutilisable.
- **Quand verrouiller** : à l'ouverture de la fenêtre, après un temps sans saisie (10 minutes par défaut), avec l'ordinateur (verrouillage de session ou veille), ou tout de suite avec **Verrouiller maintenant**. Après une confirmation, les modifications suivantes passent pendant 5 minutes.
- **Verrou administrateur** (PC partagés ou d'entreprise) : seules les méthodes de l'administrateur modifient les paramètres ; les autres ouvrent seulement RouteDock.
- Les essais erronés allongent l'attente. **Effacer après des échecs** peut supprimer les paramètres après un certain nombre d'échecs d'affilée.
- **Désactiver le verrou** redemande la méthode de l'administrateur et déchiffre tout.

# Ligne directe

## À quoi elle sert

Même quand un VPN, TUN ou une autre application tient tout le réseau du PC, régler l'**Interface réseau** d'un bloc sur **Ligne directe** envoie seulement ce bloc directement par la carte réseau. Vous n'avez pas à toucher aux réglages de tunnel fractionné du VPN.

## Comment l'utiliser

- Dans **Réglages > Ligne directe**, ajoutez une machine virtuelle avec un nom, choisissez sa carte réseau (filaire / Wi-Fi), sa mémoire (200 à 2048 Mo) et son adresse (DHCP, ou adresse fixe, passerelle et DNS), puis appuyez sur **Créer**. Un avertissement apparaît à la première création et quand vous changez la carte réseau ; vous devez cocher la case qui accepte la responsabilité pour que [Créer] fonctionne.
- Choisissez ensuite « Ligne directe (nom) » comme interface réseau d'un bloc de sortie. L'éditeur affiche un avertissement ⚠ indiquant que votre vraie IP est exposée.
- Vous pouvez avoir plusieurs machines virtuelles. En supprimer une retire la machine virtuelle et le commutateur virtuel que RouteDock a créé pour elle.
- **Mode d'exécution des VM** (Windows) : **Automatique** utilise Hyper-V et, là où il ne marche pas, QEMU une fois que vous l'avez téléchargé. **Rapide (Hyper-V)** demande Windows Professionnel ou supérieur et la virtualisation. S'il échoue souvent, choisissez **Compatible (QEMU)** : il marche aussi sous Windows Famille et sans virtualisation, mais demande un téléchargement supplémentaire (le bouton est juste en dessous) et le pilote réseau gratuit Npcap, à installer vous-même depuis npcap.com. Il utilise plus de mémoire et de processeur.

## Réglages et état de la machine virtuelle

- **Interrupteur de marche** : éteint, il arrête la machine virtuelle et les cartes qui l'utilisent. Une carte ne peut pas utiliser une machine virtuelle éteinte.
- **Garder la machine virtuelle en marche** : désactivé, la machine s'arrête quand s'arrête la dernière carte qui l'utilise ; activé, elle continue et les machines laissées allumées démarrent avec l'application.
- **Surveillance de l'état** : Saine / Instable / Carte réseau non connectée / Pas d'adresse du routeur / La passerelle ne répond pas / La machine virtuelle ne répond pas, avec durée de fonctionnement, échecs récents et nombre de récupérations. **Vérifier maintenant** teste aussitôt.
- **Récupération automatique** : si Internet est injoignable, elle redemande l'adresse puis, en cas d'échec, redémarre la machine virtuelle (3 fois par heure au plus, les cartes continuent de tourner).
- **Débit maximal** (Windows) : une limite de débit sur la carte réseau de la machine virtuelle, appliquée aussitôt.
- Un assistant administrateur obtient l'autorisation une fois par exécution, crée la machine virtuelle et la relie à un port 127.0.0.1. Le SOCKS5 dans la machine a un compte aléatoire qui change à chaque démarrage, si bien qu'aucun autre programme du PC ne peut emprunter ce chemin. L'image de la machine est téléchargée depuis la version la première fois et vérifiée avec SHA256SUMS.

## Par plateforme

| Plateforme | Fonctionnement |
|---|---|
| Windows | Une minuscule machine virtuelle Linux sur un commutateur en pont Hyper-V (Pro / Enterprise / Education). Nécessite l'autorisation d'administrateur pour Hyper-V. Ou la même machine dans QEMU, reliée à la carte par Npcap, sans autorisation d'administrateur |
| Linux | Pas de machine virtuelle : un espace de noms réseau (macvlan, ipvlan pour le Wi-Fi). Nécessite `ip` (iproute2) et pkexec. Essayé seulement dans un conteneur |
| macOS (Apple Silicon) | Une machine virtuelle Virtualization.framework. Pas encore essayée sur un vrai Mac |

## Précautions

- Ce trafic montre votre vraie adresse IP, et le kill switch et la protection DNS du VPN ne le couvrent pas. Avec un VPN d'entreprise ou d'école, cela peut enfreindre leurs règles, et vous êtes responsable de ce qui résulte de son activation.
- Une machine virtuelle apparaît sur votre routeur comme un nouvel appareil (sa propre MAC et sa propre IP). Un fournisseur qui ne donne qu'une adresse par ligne peut ne pas lui en donner. Dans QEMU, elle partage la MAC de la carte réseau et n'a que sa propre IP (IPv4).

# Dépannage

## Problèmes courants

| Problème | Que vérifier |
|---|---|
| Une carte ne démarre pas | Lisez la raison de l'erreur sur la carte et utilisez **Vérifier la disponibilité** pour voir si le port est déjà utilisé. Avec le redémarrage automatique désactivé, elle échoue une fois et s'arrête. Le journal d'événements garde la raison |
| Ça se connecte mais aucun site ne s'ouvre | L'interrupteur général de l'accueil est-il éteint (le journal dit « Bloqué (RouteDock éteint) ») ? Vérifiez les domaines autorisés, bloquer le réseau privé et les règles du Router |
| Les autres PC ne peuvent pas se connecter | L'adresse est-elle `0.0.0.0` et non `127.0.0.1` ? « Bloquer l'accès externe » du pare-feu Windows est-il activé ? La carte indique-t-elle « Le pare-feu Windows bloque les autres appareils » (clic droit > Autoriser dans le pare-feu Windows) ? Le routeur redirige-t-il le port ? |
| Erreur de nom de serveur ou de certificat | Vérifiez le SNI dans l'éditeur et appuyez sur **Détecter depuis le serveur**. Pour un serveur autosigné, épinglez l'empreinte |
| Un abonnement ne charge aucun serveur | Changez Récupérer comme en Clash ou v2rayN. Les entrées non prises en charge sont ignorées |
| Une chaîne affiche une erreur | Hysteria et Hysteria2 ne peuvent pas passer par une autre sortie ; WireGuard et TUIC ne peuvent pas passer par HTTP, SOCKS4 ou Direct |
| TUN ne démarre pas | Avez-vous autorisé les droits d'administrateur (UAC, mot de passe sous macOS et Linux) ? Essayez une pile autre que mixed. Pas encore assez essayé en conditions réelles |
| IPv6 ne marche plus avec TUN | Désactivez strict route |
| Seules certaines applications se comportent mal | Changez la pile réseau de TUN |
| Le port a changé | Si un autre programme a pris un port que l'application avait choisi elle-même, elle redémarre sur un nouveau |
| Une machine virtuelle de Ligne directe n'est pas prête | Hyper-V est-il activé (Pro ou supérieur), avez-vous autorisé les droits d'administrateur ? Regardez l'état et appuyez sur **Vérifier maintenant** Si Hyper-V ne marche pas sur ce PC, choisissez **Compatible (QEMU)** dans Mode d'exécution des VM |
| La mise à jour ne s'installe pas | Cela ne marche que depuis une copie installée. Si RouteDock tourne en administrateur, acceptez l'invite de fermeture |

## Raccourcis

| Touche | Action |
|---|---|
| Alt+1 à 8 | Accueil · Statistiques · Connexions · Canevas · Routines · Test réseau · Journal · Paramètres |
| Ctrl+S | Appliquer les réglages / enregistrer dans l'éditeur |
| Échap | Fermer les fenêtres de confirmation, de consentement, de sélection de programme, de mise à jour et les messages ; annuler la sélection du journal |
| Ctrl+F | Rechercher dans les pages Canevas, Connexions, Journal et Paramètres |
| Ctrl+C | Copier les lignes de journal sélectionnées |
| Ctrl+Z / Ctrl+Y | Annuler / rétablir sur le canevas |
| F2 · Ctrl+D · Suppr | Renommer · dupliquer · supprimer |
| Ctrl+0 | Ajuster la vue du canevas |
| Tab / Maj+Tab | Contrôle suivant / précédent (anneau de focus seulement au clavier) |
| Espace / Entrée | Actionner le contrôle ayant le focus |

## Ligne de commande et emplacement des réglages

- `--background` démarre dans la zone de notification sans fenêtre, `--foreground` ouvre la fenêtre, `--hidden` équivaut à `--background` sans l'avis de démarrage, `--logs` ouvre la page du journal et `--version` affiche la version.
- Toutes les options de chaque programme (`RouteDock`, `routedock-ctl`, `routedock-ui`, `routedock-update`) sont dans Paramètres → À propos → **Ligne de commande**, où le texte peut être sélectionné et copié. `--help` affiche la même chose.
- Les réglages se trouvent dans `%APPDATA%\RouteDock` (Windows), `~/Library/Application Support/RouteDock` (macOS) ou `~/.config/RouteDock` (Linux). Définissez la variable d'environnement `ROUTEDOCK_HOME` pour utiliser un autre dossier (usage portable). Les réglages de la 2.x (l'application Python) sont lus tels quels. Les réglages de ProxyDock, le nom de l'application jusqu'à la 4.1.0, sont copiés au premier démarrage.
- macOS et Linux n'ont ni règle de pare-feu ni « Exécuter en tant qu'administrateur » (TUN demande le mot de passe au démarrage). Ni l'un ni l'autre n'ont encore été assez essayés sur de vraies machines.

## Retours et contributions

- Un bug ou une idée : [ouvrez une issue](https://github.com/NenkaLab/route-dock/issues).
- Un problème de sécurité : [signalez-le en privé](https://github.com/NenkaLab/route-dock/security/advisories/new), pas dans une issue. Voir la [politique de sécurité](https://github.com/NenkaLab/route-dock/blob/main/SECURITY.md).
- Difficile à utiliser avec un lecteur d'écran, le clavier ou un grand texte : [dites-le-nous](https://github.com/NenkaLab/route-dock/issues/new?template=accessibility.yml). Voir la [déclaration d'accessibilité](https://github.com/NenkaLab/route-dock/blob/main/ACCESSIBILITY.md).
- Pour corriger ou traduire vous-même : le [guide de contribution](https://github.com/NenkaLab/route-dock/blob/main/CONTRIBUTING.md).
