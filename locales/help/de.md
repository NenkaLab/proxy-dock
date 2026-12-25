# Erste Schritte

## Was RouteDock ist

RouteDock ist eine Desktop-App, die mehrere Proxys, VPN-Server und Tunnel nebeneinander laufen lässt. Auf der Leinwand verbindest du **Eingangs-Blöcke** (wie der Verkehr hereinkommt) per Linie mit **Ausgangs-Blöcken** (wie er hinausgeht) und schaltest jede Karte ein oder aus. Die Engine ist [sing-box](https://github.com/SagerNet/sing-box) und liegt dem Release bei.

## Grundbegriffe

- Ein **Eingang (Inbound)** nimmt Verbindungen auf diesem PC an. Beispiele: ein SOCKS5-Port, ein HTTP-Port, TUN.
- Ein **Ausgang (Outbound)** ist der Weg, auf dem der Verkehr hinausgeht: Direct, ein anderer Proxy, ein Tunnel, ein Abo usw.
- **Mittlere Blöcke** (Router, IF, Gruppe, DNS, Durchleitung) wählen den Weg zwischen Eingang und Ausgang.
- Eine **Karte** ist ein Pfad von einem Eingang zu einem Ausgang. Jede Karte hat einen eigenen Engine-Prozess; fällt eine aus, bleiben die anderen unberührt.

## Den ersten Proxy anlegen

- Füge auf der **Leinwand** einen Eingang (z. B. SOCKS5) und einen Ausgang (z. B. Shadowsocks) hinzu.
- Ziehe vom Ausgangs-Pin des Eingangs zum Eingangs-Pin des Ausgangs. Doppelklick auf einen Block öffnet den Editor.
- Starte die Karte per Rechtsklick auf ihren Eingangs-Block → **Starten**, mit ihrem Schalter auf der Startseite oder per Klick im Tray-Menü. Die Karte zeigt Startet / Läuft / Fehler (mit Grund).
- **Verbindung prüfen** im Editor testet die aktuellen, nicht gespeicherten Einstellungen: Es verbindet sich mit einer HTTPS-Seite und prüft, ob sich der Eingangs-Port öffnen lässt.
- Hast du einen Server-Link, füge ihn im Editor ein oder lege einen Block direkt aus der Zwischenablage an (siehe Teilen-Links im Tab **Blocktypen**).

## In einer App verwenden

- Rechtsklick auf einen Eingang → **Adresse/Link für Clients kopieren** und in die Proxy-Einstellung der App eintragen.
  Für ein Handy zeigt **QR-Code für Clients** dieselbe Adresse oder denselben Link als QR-Code zum Scannen; die Geräte eines WireGuard-Servers haben einen **QR-Code**-Knopf für ihre Konfiguration.
- Die Adresse lautet `127.0.0.1:Port`. Trage sie in Browser oder Spiele-Launcher als SOCKS5 oder HTTP ein.
- Für Programme ohne Proxy-Einstellung (SSH, Remotedesktop usw.) verbindet ein **Portweiterleitungs**-Eingang eine feste Adresse und einen Port für sie.
- Um alle Apps auf einmal zu erfassen, nimm einen **TUN**-Eingang (braucht Administratorrechte, siehe Tab **Blocktypen**).

## Für den ganzen PC verwenden

Rechtsklick auf einen HTTP-Eingang → **Als PC-Proxy verwenden**: Solange er läuft, ist er der Windows-Systemproxy. Die ursprüngliche Einstellung wird gesichert und beim Ausschalten, Beenden oder nach einem Absturz wiederhergestellt. Wird RouteDock zwangsweise beendet oder stürzt es ab, stellt ein kleiner Wächter sie sofort wieder her, ohne auf den nächsten Start zu warten; eine Proxy-Einstellung, die du inzwischen geändert hast, bleibt, wie sie ist. Du kannst auch im Rechtsklick-Menü des PC-Blocks auf der Leinwand **Vorherige wiederherstellen** drücken. macOS (networksetup) und Linux (GNOME, KDE) funktionieren ebenfalls.

## Auf Handys und anderen PCs verwenden

- Bei Eingängen als Shadowsocks-, Hysteria2- oder WireGuard-Server: Rechtsklick → Link kopieren und in der App auf dem Handy oder PC eintragen. Bei WireGuard speicherst oder kopierst du je Gerät eine `.conf`. Bei einem OpenVPN-Server speicherst du im Editor je Gerät eine `.ovpn` und öffnest sie in der OpenVPN-App. Eine neue OpenVPN-Karte lässt Geräte ins Internet, aber nicht in dein lokales Netz: Zum Erlauben **Ziele in privaten Netzen blockieren** in den lokalen Einstellungen der Karte ausschalten.
- Mit der Adresse `0.0.0.0` können andere PCs zugreifen. Schalte immer die Benutzer-Authentifizierung ein und prüfe die Firewall. Ein offener Proxy ohne Authentifizierung erzeugt eine Warnung im Protokoll.
- Für Zugriff aus dem Internet leitest du den Port (UDP bei WireGuard und Hysteria2) im Router auf diesen PC weiter.

## Startseite und App-Hauptschalter

- Die Startseite hat einen großen **App-Hauptschalter (Kill-Switch)**. Aus: Jede laufende Karte lässt den Port offen, lehnt aber alle Verbindungen ab und trennt offene. Wieder an: Der Verkehr fließt sofort ohne Neustart. Jede Karte behält ihren eigenen Ein/Aus-Zustand, und die Einstellung bleibt nach einem Neustart erhalten.
- Darunter siehst du Download und Upload live mit Summen und einem 60-Sekunden-Diagramm, jede Karte mit eigenem Schalter (und warum eine fehlschlug), die IF-Schalter, den Zustand der Direktleitung-VMs, deine Profile und die aktiven Routinen.
- Derselbe Schalter ist im Tray-Menü und im Tray-Statusfenster.

## Tray und Schließen

- X blendet nur das Fenster aus, die Karten laufen im Tray weiter. Beenden geht über das Tray-Menü. Soll X beenden, schalte **Mit X-Schaltfläche beenden** ein (Einstellungen > Anzeige).
- **Linksklick** auf das Tray-Symbol öffnet das Statusfenster: App-Hauptschalter, laufende Karten, aktuelle Geschwindigkeit, Verbindungszahlen und ein 60-Sekunden-Diagramm. Im Tab Schalter bedienst du IF-Schalter, im Tab Gruppen änderst du das Mitglied einer selbst gewählten Gruppe.
- Das **Rechtsklick**-Menü enthält Fenster öffnen, Protokoll, die Kartenliste (Klick = starten/stoppen), Alle stoppen, IF-Schalter, Gruppenmitglieder, PC-Proxy ausschalten, Neustart und Beenden.
- Wird die App ein zweites Mal gestartet, erscheint das bereits offene Fenster. Mit `--background` startet sie nur im Tray.

# Leinwand

## Verbinden und bearbeiten

- Füge Blöcke mit der Schaltfläche **+** in der Werkzeugleiste oder per Rechtsklick auf eine leere Stelle hinzu. Ziehe den Ausgangs-Pin eines Blocks auf den Eingangs-Pin eines anderen, um sie zu verbinden.
- Doppelklick bearbeitet einen Block, das Mausrad zoomt, Ziehen mit der mittleren Maustaste verschiebt die Ansicht. Ziehen über eine leere Stelle wählt mehrere Blöcke aus.
- Rechtsklick-Menü eines Blocks: Bearbeiten, Umbenennen, Duplizieren, Löschen, Adresse/Link für Clients kopieren, Als PC-Proxy verwenden, Gruppenmitglied wählen, IF-Schalter, Blockfarbe u. a.
- **Bausteine**: Blöcke auswählen, dann Rechtsklick auf einen davon → **Als Baustein speichern**. Das Menü der leeren Fläche → Bausteine fügt eine Kopie an der Klickstelle ein, beliebig oft (neue Namen und Ports, die Verbindungen untereinander bleiben). Passwörter und Schlüssel werden nicht gespeichert: neu eingeben. Gespeichert in snippets.json neben den Einstellungen.
- **Prefabs**: Rechtsklick auf den Kopf einer Gruppe → **Prefab erstellen** (oder Blöcke auswählen und dasselbe tun). Das Menü der Arbeitsfläche → Prefabs legt Kopien aufs Brett. Anders als Bausteine bleiben sie verbunden: Ändere eine Kopie und wähle **Prefab → Änderungen auf alle Kopien anwenden**, dann ändern sich das Prefab und die anderen Kopien auf dem Brett mit. Kopien in anderen Profilen folgen, sobald du dorthin wechselst. Was du in einer Kopie selbst geändert hast, bleibt; **Auf das Prefab zurücksetzen** nimmt es zurück. Namen, Positionen, Ports, automatischer Start und Verbindungen nach außen gehören jeder Kopie selbst. Der Kopf zeigt, ob eine Kopie geändert wurde. Passwörter und Schlüssel liegen verschlüsselt in prefabs.json neben den Einstellungen.
- **Als Datei teilen**: Ein Profil (`.rdprofile`), ein Baustein (`.rdsnippet`) oder ein Prefab (`.rdprefab`) lässt sich als Datei speichern: Menü eines Profils → **In Datei speichern…**, Menü der Arbeitsfläche → **Baustein oder Prefab in Datei speichern**. Ein Profil braucht immer ein Passwort. Bausteine und Prefabs gehen auch ohne; dann fehlen ihre Passwörter und Schlüssel, die Serveradressen bleiben aber lesbar. Öffne sie mit **RouteDock-Datei öffnen…** oder per Doppelklick (Windows, mit Setup installiert): RouteDock zeigt den Inhalt, bevor er verwendet wird.
- **Prüfmodus** (Werkzeugleiste, Menü der leeren Fläche oder Rechtsklick auf einen Block): Die Fläche wird nur betrachtet, und unten steht statt der Werkzeugleiste ein Dock, bis du sein X oder Esc drückst. **Verbindung prüfen**: erst den Startblock (A), dann den Zielblock (B) anklicken. Es sagt, ob A zu B führt, über welche Blöcke, oder warum derzeit nichts durchgeht (ein Schalter, eine Regel ohne Bedingung), und hebt den Weg hervor. **Regeln testen**: Karte, Router oder IF wählen und Seite oder Adresse eingeben (auch Port, Programm, Client-Adresse). Es nennt die Regel, die es nimmt, oder den Standardweg. Namen werden mit dem DNS der Karte aufgelöst, GeoIP / GeoSite und Regellisten mit denselben Dateien geprüft wie bei der Karte (fehlende werden heruntergeladen).
- **Zeitpläne**: Eine Karte (Starten / Stoppen um), ein IF-Schalter (Ein- / Ausschalten um) und eine von Hand gewählte Gruppe (Mitglieder nach Uhrzeit, z. B. `08:00 Work, 18:00 Home`) haben im Editor einen Abschnitt Zeitplan: jeden Tag, werktags oder am Wochenende, nach der Uhr dieses PCs, solange RouteDock läuft.
- Ein Block zeigt seinen Zustand, eine Infozeile, Portnamen und ein Latenz-Abzeichen. **Starten**, **Mit der App starten** und **Automatisch neu starten** stehen in seinem Rechtsklick-Menü.

## Mit Linien arbeiten

- Ein Klick auf einen Eingangs-Pin nimmt dessen Linie auf. **Fasse die Linie selbst und ziehe**, um nur diese Linie an einen anderen Pin zu verschieben. Ein Pin darf mehrere Linien haben.
- Das Ende, das näher an der gegriffenen Stelle liegt, bewegt sich. Greifst du nah am Ausgangsende, lässt sie sich an einen anderen Ausgang legen.
- Auf einer leeren Stelle losgelassen, wird die Linie getrennt. Ein einfacher Klick wählt sie aus.
- Ein **Doppelklick auf eine Linie** fügt einen Knickpunkt hinzu; ziehe ihn, um die Linie um Blöcke herumzuführen. Er rastet auf der Höhe des benachbarten Punkts oder Pins ein (mit **Alt** frei). Wähle einen Punkt und drücke **Entf**, um ihn zu entfernen; die Linie bleibt verbunden.
- Rechtsklick auf eine leere Stelle → **Linienform** zeichnet die Linien als Kurven, im rechten Winkel oder gerade. Das Rechtsklickmenü einer Linie gibt nur dieser eine andere Form.
- Linien werden mit dem Verkehr pro Sekunde dicker, und Punkte fließen entlang von Linien mit Verkehr. Eine Linie zu Block zeigt für jede blockierte Verbindung einen Impuls.
- Rechtsklick auf eine Verbindungszeile im Protokoll → **Weg auf der Arbeitsfläche zeigen** hebt den Weg dieser Verbindung hervor.

## Blöcke gruppieren

- Wähle mehrere Blöcke und gruppiere sie, um ihnen Namen und Farbe zu geben. Eingeklappt wird die Gruppe zu einem Stellvertreter-Block (Ausklapp-Knopf oder Doppelklick). Der Einklapp-Knopf in der Kopfzeile klappt sie wieder ein.
- Lege einen Block mit gedrückter **Alt**-Taste im Gruppenkasten ab, um ihn in die Gruppe aufzunehmen, oder außerhalb, um ihn herauszunehmen. Ohne Alt wird er nur verschoben. Das geht auch mit **Aus der Gruppe nehmen** im Rechtsklickmenü des Blocks. Seine Linien bleiben verbunden.
- Füge Ports mit **Eingangsport hinzufügen / Ausgangsport hinzufügen** in der Gruppenkopfzeile hinzu. Beim Gruppieren entsteht für jede Linie, die die Grenze kreuzt, ein Port. Ein Port ist eine Durchleitung mit einer Spur und kostet zur Laufzeit nichts.
- Rechtsklick auf den Gruppenkasten oder eine eingeklappte Gruppe: Umbenennen, Farbe, Ein-/Ausklappen, Einstellungen (Portreihenfolge, Löschen) und Gruppierung auflösen. Beim Auflösen bleiben Linien, die durch Ports liefen, verbunden.
- Überlappende Blöcke: Der gewählte kommt nach oben. Wählst du einen Block in einer Gruppe, kommt die ganze Gruppe nach oben. Blöcke, die der Rahmen einer Gruppe verdeckt, scheinen unscharf und abgedunkelt durch; ein Klick holt sie nach vorn.

## Farben und Infos

- Rechtsklick → **Blockfarbe** ändert die Farbe mehrerer Blöcke auf einmal. Gruppen haben eine Farbe, Linien ebenfalls (je Router- oder IF-Ausgang eine andere; Durchleitungs- und Funk-Linien mischen die ankommende Farbe).
- Durchleitungs-Spuren und Gruppenports legen die Farbe ihrer ausgehenden Linie über den Farbpunkt im Chip fest.
- Das Latenz-Abzeichen wird für den gewählten Block oder für alle gemessen.

## Tastenkürzel der Leinwand

| Taste | Aktion |
|---|---|
| Strg+Z / Strg+Y (Strg+Umschalt+Z) | Rückgängig / Wiederholen |
| F2 · Strg+D · Entf | Umbenennen · Duplizieren · Löschen |
| ← → ↑ ↓ | Die gewählten Blöcke verschieben |
| Strg+← → ↑ ↓ | Der Block davor / danach entlang der Verbindungen oder darüber / darunter |
| Enter · Umschalt+F10 · Strg+G | Bearbeiten · Menü öffnen · gruppieren |
| Strg+0 | Ansicht einpassen |
| Ziehen mit der mittleren Maustaste | Ansicht verschieben |
| Linie greifen und ziehen | Nur diese Linie an einen anderen Pin legen (auf leerer Stelle trennen) |

# Blocktypen

## Eingangs-Blöcke

| Typ | Beschreibung |
|---|---|
| SOCKS5 | Optional Benutzername / Passwort |
| SOCKS4 / 4a | Keine Authentifizierung, daher nur auf diesem PC verwenden |
| HTTP | Optionale Authentifizierung. Kann der System-Proxy des PCs sein |
| HTTPS | HTTP-Proxy über TLS. Zertifikat angeben oder automatisch erzeugen (Clients müssen die Prüfung überspringen) |
| SOCKS5 + HTTP | SOCKS5 und HTTP auf einem Port (Erkennung am ersten Byte). Optionale Authentifizierung. Kann der System-Proxy des PCs sein |
| Shadowsocks-Server | 2022 (blake3) und AEAD-Chiffren, Passwort-Generator, Teilen-Link |
| Hysteria2-Server | Passwort, Salamander-Verschleierung, Tempolimit je Client. Bei Öffnung nach außen nutzt er zusätzlich den offiziellen Hysteria2-Core und RouteDocks Auth-Server (Sperren, Limits je IP) |
| WireGuard-Server | Serverschlüssel, Geräte hinzufügen (Schlüssel und Adresse automatisch), je Gerät `.conf` speichern oder kopieren. Tunnelnetz und die Adresse, unter der Geräte verbinden (automatisch, eine Netzwerkkarte dieses PCs oder selbst eingegeben), festlegen. Beantwortet das DNS der Geräte selbst (mit dem DNS des PCs oder dem verbundenen DNS-Block) |
| OpenVPN-Server | UDP oder TCP. Geräte hinzufügen (jedes mit eigenem Zertifikat), je Gerät eine `.ovpn` für die OpenVPN-App speichern oder kopieren; ein entferntes Gerät kann sich nicht mehr verbinden. Tunnelnetz und die Adresse, unter der Geräte verbinden (automatisch, eine Netzwerkkarte dieses PCs oder selbst eingegeben), festlegen. Beantwortet das DNS der Geräte selbst (mit dem DNS des PCs oder dem verbundenen DNS-Block). Das IPv6 der Geräte wird abgelehnt und läuft nicht am VPN vorbei; mit **Erlauben** geht es durch, wenn der Ausgang IPv6 hat |
| Portweiterleitung | TCP / UDP / beides, an eine gewählte Adresse:Port |
| DNS-Server | Ein DNS-Server für andere Geräte oder diesen PC (UDP und TCP, standardmäßig Port 53). Antwortet aus Servern, Regeln und Einträgen des verbundenen DNS-Blocks, sonst aus dem DNS des PCs |
| TUN | Verkehr aller Apps. Stack mixed / system / gvisor, Strict Route, Fake-IP-DNS, Programmregeln |

## Eingangs-Einstellungen

- **Mit der App starten** und **Automatisch neu starten** (stoppt er oder startet nicht, versucht er es nach 3 s erneut, dann seltener, bis zu jeder Minute).
- **Seitennamen erkennen** (Sniffing): liest den Seitennamen am Anfang jeder Verbindung (TLS, HTTP, QUIC), damit Domainregeln und erlaubte Domains auch für Apps gelten, die sich per IP-Adresse verbinden. TUN-Karten tun das immer.
- **PAC-Datei-Port** (HTTP-, SOCKS5 + HTTP- und SOCKS5-Karten): Solange die Karte läuft, liefert `http://<Kartenadresse>:<Port>/proxy.pac` eine Proxy-Autokonfiguration. Browser, Windows oder Handy auf „automatischer Proxy“ mit dieser Adresse stellen; lokale Adressen gehen direkt. „PAC-Dateiadresse kopieren“ steht im Kartenmenü.
- **Adresse · Port**: `127.0.0.1` = nur dieser PC, `0.0.0.0` = auch andere PCs. **Verfügbarkeit prüfen** zeigt, ob der Port frei ist.
- **Lokale Einstellungen (Überschreibungen)**: erlaubte Domains, privates Netz blockieren, Leerlauf-Zeitlimit, Verbindungen protokollieren, Details zum Verbindungsende protokollieren, DNS-Server, DNS über den Ausgang. Jeder Eintrag zeigt den globalen Wert, dem er folgt; wähle einen anderen oder **Eigener Wert** nur für diese Karte. Die Vorgaben stammen aus **Einstellungen > Karten und DNS**.
- **TUN** braucht Administratorrechte: eine UAC-Abfrage unter Windows, ein Passwort unter macOS und Linux. **Strict Route** stoppt auch Verkehr, der das TUN umgehen will, kann aber unter Windows IPv6 stören; schalte es nur bei Bedarf ein. **Fake-IP-DNS** gibt Apps Platzhalteradressen (198.18.x.x) und löst den echten Namen dort auf, wo der Verkehr hinausgeht, damit keine Namen durchsickern.

## Ausgangs-Blöcke

| Typ | Beschreibung |
|---|---|
| Direct | Direkt von diesem PC verbinden. Quelladresse, Netzwerkschnittstelle, IP-Version (automatisch misst je Seite IPv4 und IPv6 und nimmt die schnellere zuerst / IPv4 zuerst / IPv6 zuerst / nur IPv4 / nur IPv6) |
| HTTP / HTTPS / SOCKS4 / SOCKS5 | Ein vorgelagerter Proxy mit optionalem Konto |
| Shadowsocks | 2022 und AEAD-Chiffren. Plugins obfs / v2ray-plugin (Websocket) / ShadowTLS (v1, v2, v3) |
| Hysteria2 | SNI, Zertifikatsprüfung oder Pinning, Salamander, Brutal (deine echte Leitungsgeschwindigkeit als Up/Down in Mbit/s, 0 = automatisch BBR), Port-Hopping (z. B. 20000-30000, mit Intervall in Sekunden) |
| Hysteria (v1) | Auth-String, Verschleierung, Up/Down in Mbit/s (beides nötig), nur UDP-Protokoll |
| WireGuard | Userspace-Tunnel. Privater Schlüssel, Adresse, öffentlicher Serverschlüssel, Preshared Key, Allowed IPs, MTU, Keepalive. `.conf` importieren |
| VLESS | Sicherheit none / TLS / REALITY (öffentlicher Schlüssel, Short ID, SNI), Flow `xtls-rprx-vision`, Transport tcp / ws / grpc / httpupgrade / http / quic, uTLS-Fingerabdruck |
| VMess | Chiffre, alterId (0 = aktuelle Server), TLS, dieselben Transporte |
| Trojan | Passwort, TLS, dieselben Transporte |
| AnyTLS | Passwort, TLS (SNI, Prüfung, uTLS-Fingerabdruck) |
| TUIC | v5, Überlastkontrolle bbr / cubic / new_reno, UDP-Relay native / quic |
| SSH | Benutzer mit Passwort oder privatem Schlüssel (eingefügt oder Dateipfad), Schlüssel-Passphrase, Host-Schlüssel des Servers (leer = nicht geprüft). Nur TCP: UDP geht nicht durch |
| Abo | Eine Abo-URL ist ein Block. Server selbst wählen (select) oder den schnellsten automatisch (auto). Automatische Aktualisierung, Verbrauch und Ablauf werden angezeigt |
| Gruppe | Mehrere Ausgänge als einer (siehe Tab **Routing und Gruppen**) |
| Block | Ein Ausgang, der Verbindungen ablehnt (siehe die Ablehnungsarten unten) |

## Ausgangs-Einstellungen

- **Über**: Die eigene Verbindung dieses Ausgangs läuft über einen anderen Ausgang (eine Kette). Du kannst sie auch auf der Leinwand verbinden.
- **Netzwerkschnittstelle**: Über eine bestimmte Netzwerkkarte hinausgehen (Tailscale, WireGuard, VPN-App, WLAN ...), ohne die Routen des PCs zu ändern. Mit **Direktleitung** geht es über eine VM hinaus (siehe Tab **Direktleitung**).
- **SNI**: **Vom Server erkennen** liest das Zertifikat des Servers, trägt die SNI ein und zeigt den SHA-256-Fingerabdruck. Nützlich bei Verbindung per IP oder zu Servern, die den Namen prüfen (etwa der offizielle Hysteria2).
- **TLS-Handshake aufteilen** (TCP-Segmente / TLS-Records / beides) und **ECH** (Encrypted Client Hello): verbergen den Seitennamen im TLS-Handshake vor Filtern. ECH braucht einen Server, der es unterstützt; ohne Konfiguration wird sie im DNS gesucht. Nicht mit REALITY; Aufteilen nicht bei QUIC (Hysteria, TUIC).
- **Multiplex** (Shadowsocks, Trojan, VMess, VLESS ohne Vision): h2mux, smux oder yamux trägt viele Verbindungen in wenigen, mit Padding und **TCP Brutal** (feste Upload-/Download-Geschwindigkeit für verlustreiche Leitungen). Der Server muss es eingeschaltet haben: eine RouteDock-Shadowsocks-Serverkarte hat „Multiplex annehmen“. Clash-`smux` wird gelesen.
- **Zertifikat-Fingerabdruck anheften**: Nur ein Zertifikat mit diesem Fingerabdruck wird akzeptiert. Bei einem Server mit selbstsigniertem Zertifikat schaltest du die Prüfung aus und heftest den Fingerabdruck an.
- **Verbindung prüfen**: Verbindet sich mit den aktuellen, nicht gespeicherten Einstellungen über diesen Ausgang mit einer HTTPS-Seite.

## Teilen-Links und Abos

- **Teilen-Links**: `ss://` (SIP002 und altes Base64, mit Plugin), `vless://`, `vmess://`, `trojan://`, `anytls://`, `tuic://`, `hysteria2://` und `hy2://` (mit Salamander und Port-Hopping), `hysteria://`, `socks://` und `socks5://`, `http://` und `https://`. Nur Adressen mit Port und ohne Pfad werden als Proxy gelesen (eine Webseiten-Adresse nicht).
- Du kannst einen Block aus der Zwischenablage anlegen, einen Link im Editor einfügen und den Link eines Server-Eingangs kopieren. WireGuard importiert eine `.conf`-Datei (den ersten Peer).
- **Abo**: die Adresse einer Serverliste deines Anbieters. RouteDock liest eine Liste von Teilen-Links (Klartext oder Base64) und Clash-YAML (ss, vmess, vless+REALITY, trojan, anytls, hysteria2, hysteria, tuic, socks5, http, wireguard). Nicht unterstützte Einträge werden übersprungen.
- **Abrufen als**: Schickt ein Anbieter verschiedenen Apps verschiedene Listen, wähle RouteDock / Clash / v2rayN. Kommt die Liste leer zurück, probiere Clash.
- Adresse und Server werden verschlüsselt gespeichert, daher startet es auch offline. Verbrauch und Ablauf, die der Anbieter meldet, stehen am Block. Der Modus „schnellster Server“ misst die Server alle paar Minuten und meidet ausgefallene.

## Ablehnungsarten

Ein Block-Block wählt, **wie abgelehnt wird**.

| Art | Wirkung |
|---|---|
| Verbindung: ablehnen / verwerfen / schließen / offen halten | TCP-RST und UDP-ICMP-Ablehnung / keine Antwort / TCP-FIN / Tarpit (bis zu 15 Minuten) |
| DNS (TUN- und VPN-Server-Karten, nur Domain- und Geosite-Bedingungen) | Name existiert nicht (NXDOMAIN) / Nulladresse (0.0.0.0, ::) |
| TLS | TLS-Alert (Art wählbar) / ein eigenes selbstsigniertes Zertifikat je Name (Zertifikatsfehler) |
| HTTP | Statuscode (403, 404, 410, 451, 503) / leere Seite (200) |

## Funktionen, die die sing-box-Engine brauchen

Editor-Felder, die die mitgelieferte sing-box-Engine brauchen, sagen es dazu: Netzwerkschnittstelle wählen, Salamander, Fake-IP-DNS bei TUN, DNS-Server wählen (DoT, DoH, DoQ, HTTP/3), Zertifikat-Fingerabdruck anheften (ab sing-box 1.15). Ein nach außen offener Hysteria2-Server nutzt zusätzlich den offiziellen Hysteria2-Core. Beides liegt dem Release bei.

# Routing und Gruppen

## Router

- Regeln werden von oben geprüft, und **die erste Übereinstimmung gilt**. Ohne Treffer geht der Verkehr zum **Standard**-Ausgang. Jede Regel hat ihren eigenen Ausgang: einen Ausgangs-Block, Block oder einen anderen Router.
- **Bedingungen**: Domain (mit Subdomains / exakt / Stichwort), IP oder Bereich, GeoIP-Land (`kr, jp, us`), Geosite-Kategorie (`google, netflix, category-ads-all`), Zielport (`443, 8000-9000`), Programmname (`chrome.exe`), privates Netz.
- In einer Regel genügt eine der Adressbedingungen (Domain, IP, GeoIP, Geosite, privates Netz); Port und Programm müssen zusätzlich passen. Mehrere Werte trennst du mit Kommas.
- Der Editor zeigt nur die Bedingungen, die eine Regel hat: **Bedingung hinzufügen** bietet die übrigen an (wohin, Programm und Port, woher), mit Programmauswahl, und **Regel hinzufügen** bietet Vorlagen (Werbung und Tracker → Block, lokales Netz → Direct, Seiten eines Landes und so weiter).
- **Client-IP / Bereich** (`192.168.0.10, 10.0.0.0/24`) schickt jedes Gerät im LAN seinen eigenen Weg, und **Von Karten** lässt eine Regel nur für die genannten Karten gelten (ein Router für mehrere Karten). Beide müssen wie Port und Programm zusätzlich passen.
- Programmregeln gelten für Verbindungen von diesem PC. RouteDock lädt die GeoIP- und Geosite-Regeldateien selbst herunter und aktualisiert sie täglich; klappt das nicht, bleibt die vorherige Kopie.

## IF

- Eine Bedingung teilt den Verkehr in **then / else**.
- Im Modus **manueller Schalter** (Entscheidet → Ein Schalter, von Hand) gibt es keine Bedingung: Eingeschaltet geht alles nach then, ausgeschaltet nach else. Das ergibt einen praktischen Kill-Switch. Du schaltest ihn am Block, auf der Startseite oder im Tray-Menü und Statusfenster. Laufende Karten starten nicht neu: Nur die Verbindungen, die jetzt einen anderen Weg nehmen, werden getrennt. (Nutzt nur eine Seite eine Direktleitung-VM, startet die Karte doch neu.)

## Gruppe

- **auto**: nutzt das schnellste Mitglied. Du legst Testadresse, Intervall (10 bis 3600 s) und Toleranz (0 bis 5000 ms) fest. Es wechselt nur, wenn ein anderes Mitglied um mehr als die Toleranz schneller ist.
- **failover**: nutzt das erste funktionierende Mitglied. Fällt es aus, geht es zum nächsten und bleibt dort, bis auch dieses ausfällt.
- **select**: nutzt das Mitglied, das du wählst. Du wechselst es im Editor, im Rechtsklick-Menü des Blocks oder im Tray. Laufende Karten starten nicht neu: Nur die Verbindungen über diese Gruppe werden getrennt, neue nutzen das neue Mitglied.
- Wähle die Mitglieder im Editor oder verbinde sie auf der Leinwand mit dem Ausgang **members** der Gruppe. Eine Gruppe ohne Mitglieder ist ein Fehler. Es gibt keine Lastverteilung.

## DNS-Block

- Er sitzt direkt hinter einer Karte (Karte → DNS → Router oder Ausgang). Die durchlaufenden Karten lösen Namen mit diesem Block statt mit ihren eigenen DNS-Einstellungen auf, und ihr Verkehr läuft einfach weiter. Hinter einem Router oder Ausgang bewirkt er nichts.
- **Server**: einfach (UDP), TCP, DoT (`tls://`), DoH (`https://`), DoQ (`quic://`), HTTP/3 (`h3://`), `local` (DNS des PCs). Je Server wählst du den Ausgang, über den gefragt wird (z. B. Firmen-DNS über das Firmen-VPN), den Standardserver, gleichzeitiges Fragen aller (Race, bis zu 5) und die Adressfamilie.
- **Regeln**: von oben nach Domain, Suffix, Stichwort oder Geosite schauen und einen anderen Server fragen oder mit „Name existiert nicht“ (NXDOMAIN) oder einer Nulladresse (0.0.0.0) antworten.
- **Einträge**: feste A-, AAAA-, CNAME- und TXT-Antworten wie in einer hosts-Datei. `*.name` gilt für alle Namen darunter.
- TUN-, WireGuard-Server- und OpenVPN-Server-Karten beantworten die DNS-Anfragen ihrer Apps und Geräte selbst. Ein DNS-Server-Eingang lässt sich ebenfalls mit diesem Block verbinden.

## Ketten (Über) und UDP

- Wähle bei einem Ausgang **Über**, und seine Verbindung läuft über einen anderen Ausgang (z. B. über einen Firmen-Proxy zu einem Shadowsocks-Server). UDP funktioniert über eine Kette, ebenso ein Doppel-VPN (WireGuard in WireGuard).
- Hysteria und Hysteria2 nutzen QUIC (UDP) und **können nicht über einen anderen Ausgang laufen**.
- WireGuard und TUIC brauchen UDP und können daher nicht über einen HTTP-, HTTPS- oder SOCKS4-Proxy oder Direct laufen. Darüber laufen können sie über: Shadowsocks, Hysteria, Hysteria2, WireGuard, SOCKS5, VLESS, VMess, Trojan, TUIC und Abos.
- Direct beendet eine Kette, und keine Kette läuft über eine Gruppe. Der Editor und die Prüfungen melden unpassende Kombinationen als Fehler.

## Durchleitung und Funk-Paare

- Eine **Durchleitung** ist ein Kasten, der Verdrahtung aufräumt. Du legst die Zahl der Eingänge und Ausgänge (Spuren) fest und bearbeitest die innere Verdrahtung als **Gerade** oder **Geroutet** (Spuren frei verdrahten). Jede Spur hat einen Namens-Chip (Doppelklick zum Umbenennen); eingeklappt ist sie ein kleiner Block, aber die inneren Linien bleiben sichtbar.
- Ein **Funk-Paar** verbindet zwei entfernte Blöcke ohne Linie. Eingangs- und Ausgangsblock tragen dieselbe Paarnummer.
- Beides kostet zur Laufzeit nichts; es räumt nur die Wege auf.

# Protokoll, Statistik und Netzwerktest

## Protokoll

- Farben nach Stufe, Filter nach Karte und Stufe, Suche (Strg+F), Kopieren und Leeren. Lange Zeilen lassen sich seitlich scrollen (Leiste unten, ←→); **Lange Zeilen umbrechen** bricht sie stattdessen neben Zeit und Stufe um, und die Wahl bleibt erhalten.
- Zeilen auswählen: Klick, Umschalt- oder Strg+Klick, Ziehen, Umschalt+↑↓, Pos1 / Ende, Strg+A. Strg+C oder Rechtsklick [Kopieren] kopiert nur die gewählten Zeilen, bei keiner Auswahl alle sichtbaren. Esc hebt die Auswahl auf.
- Verbindungsanfang und -ende werden protokolliert (am Ende Bytes und Zeit), und eine blockierte Verbindung nennt den Grund: außerhalb der Erlaubnisliste, privates Netz, gesperrte IP, eigener Port, Routerregel, RouteDock aus.
- Rechtsklick auf eine Verbindungszeile → **Weg auf der Arbeitsfläche zeigen**, um ihren Weg auf der Leinwand zu sehen.

## Protokolldateien und Ereignisprotokoll

- **In Datei speichern** beginnt alle 2 MB eine neue Datei und behält 3 Sicherungen. **Adressen in gespeicherten Protokollen verbergen** lässt vom Anfang öffentlicher IPs und statt Seitennamen einen kurzen Code übrig (dieselbe Seite bekommt immer denselben Code). Der Bildschirm zeigt weiterhin alles.
- Das **Ereignisprotokoll** ist immer an. Es hält nur Fehler-, Warn-, Einstellungs- und Infozeilen in einer Datei pro Tag (`events-JJJJ-MM-TT.log`) 7 Tage lang: warum eine Karte stoppte oder neu startete, automatische Neustarts und Zustandsänderungen der Direktleitung-VMs.
- Protokollordner öffnen, die Größe gespeicherter Protokolle und [Protokolldateien löschen] findest du zusammen mit der täglichen Protokollsicherung unter **Einstellungen > Logs und Sicherung**.

## Statistik

- Sechs Kacheln: aktive TCP und UDP, Verbindungen gesamt, Download, Upload, blockiert / fehlgeschlagen.
- Ein 60-Sekunden-Diagramm als Summe / je Karte / je Ausgang. Die Skala zeigt Geschwindigkeiten, und beim Darüberfahren siehst du den Wert jeder Linie für diese Sekunde.
- Rechtsklick auf das Diagramm: Werte kopieren (Tabelle pro Sekunde), Aktualisierungsrate (1, 2, 5 s, Pause), Diagramm leeren.

## Netzwerktest

Die Reiter oben wählen den **Verbindungstest** oder den **Geschwindigkeitstest**.

- Der **Verbindungstest** prüft 56 Standardseiten (32 Länder und Regionen) und deine eigenen Seiten (bis zu 30), sechs gleichzeitig. Es ist der schnellste Weg zu sehen, dass eine Karte oder ein Ausgang wirklich hinauskommt.
  - Die Zeilen stehen standardmäßig in Wasserfall-Reihenfolge. Jeder Balken teilt sich in Proxy (die Proxyverbindung dieses PCs), Verbinden (über den Ausgang zur Seite), TLS, Warten (von der Anfrage bis zum ersten Byte) und Antwort; mit der Maus über dem Balken siehst du die Zeit jedes Schritts.
  - **Latenz** ist eine neue Verbindung bis zu ihrem ersten Byte, **Ping** eine Anfrage auf einer schon offenen Verbindung bis zur Antwort (der Median der Pings je Seite) und **Jitter**, wie stark die Pings schwanken. ICMP-Ping geht nicht durch einen Proxy, daher steht eine kleine HTTPS-Anfrage dafür.
  - Bei einer TUN-, WireGuard- oder OpenVPN-Karte wird der Weg nach draußen geprüft (Regeln, Ausgang, DNS), nicht der Tunnel selbst. Eine Portweiterleitung oder DNS-Server-Karte lässt sich nicht testen.
- Der **Geschwindigkeitstest** misst Ping, Latenz, Download und Upload über eine laufende Karte oder einen Ausgang.
  - Wähle einen Server (automatisch = der nächste, oder einer nach Region und Land) oder füge mit **Server hinzufügen** einen eigenen hinzu (`{bytes}` in der Download-Adresse wird zur Größe).
  - Wähle die Menge je Richtung (1 KB bis 1 GB, standardmäßig 20 MB) und die gleichzeitigen Verbindungen. Eine kleine Menge zeigt eher die Latenz als die Geschwindigkeit; über 100 MB sendet jede Verbindung sie in Teilen von etwa 100 MB.
  - Download und Upload haben je ein eigenes Diagramm über die ganze Breite: neue Punkte schieben die alten nach links zusammen. An der Seite stehen die Geschwindigkeiten, darunter die Sekunden; darunter folgen über denselben Sekunden Ping und Jitter während der Übertragung. Mit der Maus über einem Diagramm siehst du Zeit, Geschwindigkeit, Ping, Jitter und übertragene Menge an dieser Stelle.
  - Während Download und Upload laufen die Pings weiter, so zeigt **Ping unter Last**, wie stark die Verzögerung bei voller Leitung wächst (Bufferbloat).

## Latenz

Das Latenz-Abzeichen auf der Leinwand wird für den gewählten Block oder für alle Ausgänge gemessen. Abos und auto-Gruppen messen ihre Server selbst und wählen den schnelleren.

**Geschwindigkeit testen (Download und Upload)** (Rechtsklickmenü eines Ausgangs) öffnet den Geschwindigkeits-Reiter des Netzwerktests und startet die Messung dieses Ausgangs. Das Ergebnis erscheint im Reiter, das Abzeichen des Blocks zeigt `↓ 85 ↑ 20 Mbps`. Es läuft immer nur eine Messung.

- **Abonnement für andere Geräte** (Einstellungen → Fernzugriff): Handys und andere PCs im Netz fügen eine Adresse als Abonnement hinzu und erhalten die laufenden Serverkarten, die sie erreichen (Shadowsocks, Hysteria2, SOCKS5, HTTP), als Freigabelinks oder mit `/clash` am Ende als Clash-Datei. Die Adresse geheim halten: sie enthält die Passwörter.

- **Verbrauch über die Zeit** (Statistik): neben der Live-Minute zeigt der Graph die letzte Stunde, den letzten Tag oder 30 Tage sowie die Summen für heute und diesen Monat; sie bleiben über Neustarts erhalten (`usage.json`). Eine Karte kann ein **Monatslimit** (GB, im Editor) haben: beim Erreichen wird benachrichtigt oder benachrichtigt und die Karte gestoppt.

- Seite **Verbindungen** (Alt+3): die offenen Verbindungen aller laufenden Karten, jede Sekunde neu: Ziel, Rate, Karte, Client, Programm, Ausgang und passende Regel, Menge und Dauer. Nach beliebigen Wörtern filtern, eine Verbindung oder alle angezeigten trennen.

- **Regellisten** (Router-Bedingung „Regelliste (URL oder Datei)“): eine Webadresse oder Datei mit einem sing-box-Regelsatz (.srs oder .json), einem Clash-rule-provider, einer AdGuard-/Adblock-Liste oder einer hosts-Datei. RouteDock wandelt sie in einen Regelsatz um; eine Webliste wird täglich erneuert (offline gilt die letzte Kopie), eine Datei bei jedem Start neu gelesen.

- **Canvas-Notizen, Suche und Minikarte**: „Notiz“ im Rechtsklick-Menü der leeren Fläche legt freien Text aufs Brett (an der oberen Leiste verschieben); Strg+F findet Blöcke nach Name oder Text, Enter springt zum nächsten Treffer; „Minikarte“ in der Werkzeugleiste (im schmalen Fenster in ihrem Menü „Weitere Optionen“) zeigt das ganze Brett in der Ecke, ein Klick springt dorthin.

- **Neue Karte, Schritt für Schritt**: öffnet sich über die Einführung bei leerer Fläche, bei den Karten auf der Startseite und über **Neue Karte, Schritt für Schritt...** im Menü der Fläche. Wähle, wer sie nutzt, wohin sie geht, dazu Name und Port; RouteDock legt sie an, startet sie und prüft die Verbindung. In der Einführung kannst du dich auch selbst umsehen.

- **Profile** (Rechtsklick auf die leere Fläche → Profile): ganze Bretter unter Namen wie Zuhause und Arbeit ablegen und in einem Schritt wechseln; das verlassene Brett wird zuerst in sein Profil gespeichert, die Autostart-Karten des neuen starten. Auch `routedock-ctl profile <Name>` wechselt.

- **Routinen** (eigene Seite, Alt+5): Schritte, die der Reihe nach ausgeführt werden, wenn etwas sie startet. **Wann** (jeder einzelne Auslöser genügt) ist ein Zeitpunkt (eine Uhrzeit an gewählten Wochentagen, der Start von RouteDock, eine Karte stoppt mit einem Fehler) oder ein Zustand, der andauert: ein WLAN, ein Kabelnetzwerk, ein Netzwerkadapter, der Name eines Netzwerks, der Adressbereich dieses PCs, die Adresse des Gateways, kein Netzwerk, das Gateway oder eine Adresse antwortet, eine Tageszeit (`22:00`–`06:00` geht über Mitternacht), Wochentage, eine Karte läuft, ein Schalter ist an, eine andere Routine ist aktiv oder keine. Mehrere lassen sich zu einer Gruppe verbinden, und jede Bedingung lässt sich umkehren (**Nicht**). Ohne Auslöser läuft sie nur von Hand (**Jetzt ausführen**). **Nur wenn** wird beim Start geprüft. **Was sie tut**: ein Profil laden, einen Schalter oder RouteDock ein- oder ausschalten, eine Karte starten oder stoppen, ein Gruppenmitglied wählen, eine Benachrichtigung zeigen, eine andere Routine ausführen, warten, mit **Wenn… sonst…** verzweigen oder dort aufhören. **Wenn es vorbei ist** (der Zustand gilt nicht mehr), entfallen die restlichen Schritte, und sie lässt alles so, nimmt ihre Änderungen zurück (nicht, was du inzwischen von Hand geändert hast) oder führt andere Schritte aus; eine Routine auszuschalten oder zu löschen tut nichts weiter. Starten zwei zugleich, wird das Profil der ersten geladen. TUN und virtuelle Adapter zählen nicht als Netzwerke.
- **Eine Adresse antwortet** prüft eine IP oder einen Namen (Ping), `host:port` oder eine URL: `https://` und `http://` (jede Antwort außer einem Serverfehler), `tls://`, `dns://` und andere wie `ssh://`, `rdp://`, `smb://` (ob der Port sich öffnet). Es kann über einen bestimmten Netzwerkadapter gehen, und **Jetzt prüfen** probiert es sofort. Geprüft wird alle 30 Sekunden und gleich nach einem Netzwerkwechsel; erst zwei Fehlschläge in Folge zählen. Zertifikate werden nicht geprüft, UDP lässt sich nicht prüfen. Läuft eine TUN-Karte, wähle einen Adapter: Durch die TUN-Karte kann ein Ping oder Port zu antworten scheinen, obwohl dort nichts ist.

- **Ganze Konfiguration importieren** (Canvas-Menü → Clash- / sing-box-Konfiguration importieren... oder `routedock-ctl import <Datei>`): Eine Clash-/mihomo-YAML oder sing-box-JSON wird zu Blöcken: Server, Proxy-Gruppen als Gruppen, Regeln als ein Router (DOMAIN, DOMAIN-SUFFIX, DOMAIN-KEYWORD, IP-CIDR, GEOIP, GEOSITE, DST-PORT, PROCESS-NAME, SRC-IP-CIDR, RULE-SET, MATCH) und eine gestoppte Mixed-Karte auf ihrem Port. Was keinen Block hat (AND/OR-Regeln, Provider), steht im Protokoll.

- **Server-Karten für andere Geräte**: VLESS (TLS oder REALITY, Vision-Flow), VMess, Trojan, TUIC und AnyTLS als Eingänge. Eine neue Karte erhält sofort UUID / Passwort (bei REALITY auch Schlüsselpaar und Short ID); bei TLS wird ein selbstsigniertes Zertifikat erzeugt, wenn keines angegeben ist. QR-Code, „Adresse kopieren“ und das Abo für andere Geräte liefern den passenden Freigabelink.

- **Web-Dashboard** (Einstellungen → Fernzugriff): eine Seite für den Browser eines Handys im selben Netz unter einer geheimen Adresse (Kopieren oder QR-Code). Sie zeigt Karten, IF-Schalter, handgewählte Gruppen und Profile und ändert sie (Start / Stopp, an / aus, Mitglied, Profil, RouteDocks eigener Schalter). Wer die Adresse kennt, kann sie nutzen: geheim halten. Auch die Adresse, auf der es lauscht, ist einstellbar: 0.0.0.0 für alle Netzwerke, 127.0.0.1 nur für diesen PC oder eine Adresse dieses PCs. Der Port hat eine eigene Zeile: **Automatisch** wählt einen freien Port, den keine Karte nutzt, und behält ihn, solange er frei ist; ohne Automatisch ist der Port für das Dashboard reserviert, und Speichern wird abgelehnt, solange eine Karte darauf lauscht.
- **Dashboard: mehr Steuerung, HTTPS und Anmeldung.** Tabs: Start (Karten mit Geschwindigkeit und Verbindungen, Schalter, Gruppen, Profile; der Stift bearbeitet Name, Port und „Mit RouteDock starten“ einer Karte), Aktionen (alle starten / stoppen, alle Verbindungen schließen, Verbindungs- und Geschwindigkeitstests laufender Karten, Geschwindigkeitstest und Ausgangs-IP von Ausgangsblöcken, Ergebnisse), Statistik (der Datenverkehr als Grafik, live oder für die letzte Stunde, den letzten Tag oder Monat, zusammen, je Karte oder je Ausgang; der Verbrauch von heute und diesem Monat und der Monat jeder Karte mit ihrem Limit; unter **Verbindungen**, was gerade offen ist, mit Filter und Knöpfen zum Trennen einzelner oder aller angezeigten, nur bei eingeschalteter Anmeldung), Protokoll (die letzten 100 Zeilen) und Einstellungen (Ausgangsüberwachung, Abonnement, Routinen an / aus, als Profil speichern, die Open-Source-Lizenzen der Seite). **HTTPS**: Aus, Selbstsigniert (Namen und Tage nach Wahl; Browser warnen, bis Sie ihm vertrauen), Zertifikatsdateien (PEM-Zertifikat mit Kette und Schlüssel; **Zertifikat lesen** zeigt Aussteller, Namen und Daten) oder Let's Encrypt (eine Domain, die auf diesen PC zeigt; Prüfung per HTTP auf Port 80 oder per DNS mit einem verschlüsselt gespeicherten Cloudflare-API-Token; Testdienst, automatische Erneuerung, **Zertifikat jetzt holen**). Zuerst TLS 1.3, für ältere Clients 1.2, HTTP/2 wenn angeboten, HTTP/3 mit vertrauenswürdigem Zertifikat. Mit HTTPS werden Browser, die es können, dorthin geschickt; nur andere Clients bekommen HTTP. **Anmeldung** verlangt ein Passwort (nur als Hash gespeichert) oder eine von RouteDock erstellte Schlüsseldatei; sie gilt bis zum Schließen des Tabs oder mit **Dieses Gerät merken** per Cookie für die eingestellten Tage. **Alle Geräte abmelden** beendet alle. Ist die Adresse durchgesickert, erstellt **Neue Adresse** sofort eine neue: die alte funktioniert nicht mehr und alle melden sich neu an (das Abonnement hat denselben Knopf). Die Seite spricht die Sprache des Geräts, auf dem sie geöffnet wird; im Tab Einstellungen der Seite lässt sich eine andere wählen (in diesem Browser gespeichert).

**Ausgangs-IP und DNS prüfen** (Menü eines Ausgangs) zeigt die Adresse, die Seiten über diesen Ausgang sehen, mit Land und Netz, und die DNS-Server, die dafür Namen nachschlagen (über den Dienst bash.ws). Liegen die DNS-Server in einem anderen Land, erscheint eine Warnung.

**Ausgänge überwachen** (Einstellungen > Karten und DNS) misst alle paar Minuten die Ausgänge laufender Karten. Scheitert einer zweimal hintereinander, melden das eine Benachrichtigung und eine Logzeile, ebenso wenn er wieder antwortet.

# Einstellungen und Backup

## Die Einstellungsseite

Die Einstellungen haben einen Tab je Kategorie: Karten und DNS / Anzeige / System und Start / Fernzugriff / Direktleitung / Logs und Sicherung / App-Sperre / Über. Die Anleitung (diese Hilfe) und die Lizenzen stehen unter Über. Bei einer Funktion, die als Ganzes ein- und ausgeschaltet wird (Web-Dashboard, Anmeldung, Abonnement, automatische Sicherungen), erscheinen die Einstellungen nur unter ihrem Schalter, solange sie an ist. Änderst du etwas, erscheint unten eine Leiste: [Übernehmen] oder Strg+S speichert, [Zurücksetzen] macht rückgängig. Du kannst vorher eine andere Seite ansehen: Die Änderungen warten, bis du sie übernimmst oder zurücksetzt.

Das Suchfeld über den Einstellungen (Strg+F) findet eine Einstellung in allen Tabs über ein beliebiges Wort aus Name oder Beschreibung. Jeder Treffer nennt seinen Ort; Enter oder ein Klick springt dorthin und hebt die Zeile kurz hervor. Liegt die Einstellung in einer ausgeschalteten Funktion, führt der Treffer zu deren Schalter: Schalte sie ein, um die Einstellung zu sehen. Pfeil hoch/runter wählt, Esc schließt die Liste.

## Anzeige

Sprache (8), **Fachbegriffe** (Netzwerkwörter wie Inbound, Outbound und Router so, wie Werkzeuge und Dokumentationen sie schreiben, statt einfacher Wörter), Design (System / hell / dunkel), Designfarbe (App-Standard / Systemakzent / Vorgabe / eigene), Textgröße, Flussflossen und **Mit X-Schaltfläche beenden**. Die Deckkraft des Fensters, die UI- und Protokollschrift und die Protokoll-Textgröße findest du ebenfalls hier.

## System und Start

- **Bei Anmeldung starten**: Es erscheint nur das Symbol im Tray. Mit **Fenster bei der Anmeldung öffnen** kommt auch das Fenster; **Startbenachrichtigung ausblenden** lässt die Meldung weg, was läuft. (Bis 4.6 öffnete sich das Fenster bei der Anmeldung, wenn die Meldung nicht ausgeblendet war.)
- **Als Administrator ausführen** (Windows): Ab dem nächsten Start öffnet sich über UAC genau eine erhöhte Kopie. Lehnst du UAC ab, läuft es ohne Administratorrechte weiter, und das Protokoll bekommt eine Warnung.
- **Tastenkürzel**: wirken in jedem Programm, solange RouteDock läuft: RouteDock ein- oder ausschalten, einen IF-Schalter umlegen, eine von Hand gewählte Gruppe zum nächsten Mitglied wechseln. Feld anklicken und Tasten drücken (Strg, Alt oder Win mit einer Taste; F1–F24 auch allein). Eine Taste, die ein anderes Programm schon belegt, wird rot gemeldet. Unter Linux nur mit X11.
- **Befehlszeile**: `routedock-ctl` (neben RouteDock) steuert die laufende App aus einem Terminal oder Skript: `routedock-ctl status`, `start|stop|restart <card|all>`, `switch <name> on|off|toggle`, `group <name> <member>`, `on|off`. Namen ohne Rücksicht auf Groß-/Kleinschreibung. Exit-Code 0 = erledigt, 1 = nicht erledigt, 3 = RouteDock läuft nicht.
- **Desktopverknüpfungen** (Windows): Rechtsklick auf eine Karte oder einen Schalterblock auf der Leinwand oder auf eine Routine, dann **Desktopverknüpfung erstellen**. Beim Öffnen wird der Schalter umgelegt, die Karte gestartet oder gestoppt oder die Routine ausgeführt, und eine Meldung nennt das Ergebnis; der Block darf umbenannt werden. Läuft RouteDock nicht, startet es zuerst im Infobereich. Ist die App gesperrt, wird der Bildschirm dunkel und fragt nach der Sperre (zuerst Windows Hello, wenn eingerichtet): Nur diese Aktion wird ausgeführt, alles andere bleibt gesperrt. Esc oder **Abbrechen** bricht ab. Ohne Nachfrage geht es, wenn am Ende von **Ziel** in den Eigenschaften der Verknüpfung `--key "E:\routedock.key"` steht (eine Schlüsseldatei, die zu den Entsperrmethoden gehört): Diese Aktion wird sofort ausgeführt, alles andere bleibt gesperrt. Solange die Datei da ist, kann das jeder an diesem PC, also am besten auf einem USB-Stick aufbewahren. Fehlt die Datei, ist sie falsch oder wird ein Zwei-Schritt-Code gebraucht, wird wie sonst gefragt. Das Symbol ist blau, solange die Karte oder der Schalter an ist, und rot, solange sie oder er aus ist. Das gilt, solange die Verknüpfung auf dem Desktop liegt. Beim Beenden von RouteDock wird das Symbol einer Karte rot.
- **Windows-Firewall**, Zugriff von außen blockieren: Schaltet eine Regel ein oder aus, die Verbindungen anderer PCs zu RouteDock, sing-box und Hysteria blockiert (UAC). Derselbe PC (127.0.0.1) funktioniert weiter. Sperrt eine Regel andere Geräte aus, die Windows beim Schließen oder Ablehnen seiner Nachfrage angelegt hat, steht das auf der Karte, im Protokoll und auf dieser Seite; **Erlauben** entfernt sie (UAC).

## Karten und DNS

- **Erlaubte Domains** (`*` = alle, `*.example.com` = inklusive Subdomains), **privates Netz blockieren** (private IPs, localhost) und **Leerlauf-Zeitlimit**. Außerdem **Verbindungen protokollieren** und **Details zum Verbindungsende protokollieren**.
- **DNS-Server** (mehrere durch Komma getrennt) und **DNS über den Ausgang**.
- Jede Karte kann sie mit ihren lokalen Einstellungen im Editor überschreiben.
- **Ausgänge überwachen**, mit den Minuten zwischen den Prüfungen.

## Fernzugriff

**Web-Dashboard** (Port, Adresse, auf der es lauscht, seine Adresse, HTTPS), **Anmeldung** und **Abonnement für andere Geräte**, jeweils eine eigene Karte. Was sie tun, steht oben unter **Latenz**.

## Engine

Die Version des mitgelieferten sing-box steht unter **Über**. **Neuestes sing-box verwenden** (experimentell, unter **System und Start**) lädt die neueste Version im Hintergrund herunter.

## Logs und Sicherung

- **Protokolle**: in Datei speichern, der Protokollordner, Adressen in gespeicherten Protokollen verbergen, die Größe gespeicherter Protokolle und deren Löschen sowie **Jetzt sichern** mit dem Zeitpunkt der letzten Protokollsicherung.
- **Manuelles Backup**: Speichert alle Blöcke, Karten und Einstellungen sowie deine Profile, Bausteine und Prefabs in einer `.rdconf`-Datei, verschlüsselt mit einem Passwort deiner Wahl (mindestens 8 Zeichen). Ohne das Passwort kann niemand sie öffnen, und ein vergessenes lässt sich nicht wiederherstellen. **Aus einer Sicherung wiederherstellen** oder ein Doppelklick auf die Datei (Windows, mit Setup installiert) fragt nach dem Passwort und zeigt, was darin ist: **Ersetzen** übernimmt alles aus der Datei (Strg+Z holt die Blöcke zurück), **Hinzufügen** legt ihre Blöcke unter deine, nicht gestartet. Profile, Bausteine und Prefabs kommen mit: **Ersetzen** übernimmt bei gleichem Namen die der Datei (Strg+Z holt sie nicht zurück; der Dialog nennt sie vorher), **Hinzufügen** lässt deine und ergänzt, was abweicht. Alles Übrige bleibt erhalten. Auch die `.json`-Sicherungen älterer Versionen lassen sich öffnen. Die auf diesem PC eingestellten Engine-Pfade und die am Dashboard angemeldeten Geräte bleiben unverändert. Verwende nur Dateien von Personen, denen du vertraust: Dein Datenverkehr geht dorthin, wohin die Datei ihn schickt.
- **Einstellungen automatisch sichern**: speichert deine Einstellungen selbst im festgelegten Intervall im festgelegten Ordner; ältere Sicherungen als der festgelegte Zeitraum können gelöscht werden. Auch bei ausgeschalteter automatischer Sicherung speichert **Jetzt sichern** einmal.
- **Logs täglich sichern**: packt die Protokolle jedes Tages in ein tar.xz; lege fest, wie lange sie aufbewahrt werden (Tage, Monate, Jahre), und ältere Sicherungen werden automatisch gelöscht.
- Automatische Sicherungen der Einstellungen sind standardmäßig **mit DPAPI gesperrt** (sie öffnen sich nur für dieses Windows-Benutzerkonto), sodass Passwörter nicht im Klartext hinausgehen. Für ein Backup, das du auf einem anderen PC nutzen willst, schalte den Schalter **Auf anderen PCs wiederherstellbar** ein. Die Datei enthält dann die Passwörter unverändert, bewahre sie also sorgfältig auf.
- Stellst du auf einem anderen PC wieder her, werden die Passwörter auf diesem PC neu verschlüsselt.

## Updates (System und Start)

**Automatisch nach Updates suchen** (einmal täglich, sendet nur die App-Version) und die Schaltfläche **Jetzt prüfen**. Eine neue Version wird für diesen PC heruntergeladen, mit SHA256SUMS geprüft und installiert. Das geht nur von einer installierten Kopie, und das Installationsprogramm schließt ein laufendes RouteDock, bevor es Dateien ändert. Läuft es als Administrator, wirst du gefragt, ob es beendet werden soll. Solange es eine neuere Version gibt, steht in der Titelleiste eine gefüllte Download-Schaltfläche: Sie zeigt, was neu ist.

## Titelleiste

Unter Windows 11 zeichnet RouteDock eine eigene Titelleiste (Windows 10 behält die normale). Die Schaltfläche **Deckkraft** öffnet einen Regler, der das Fenster durchsichtig macht; die **Pin**-Schaltfläche hält das Fenster immer im Vordergrund. Mit eingeschalteter App-Sperre gibt es auch eine Schaltfläche, die sofort sperrt. Die Fensterposition wird gemerkt. In einem schmalen Fenster ist die Seitenliste eingeklappt: Öffne sie mit der **Menü**-Schaltfläche oben links.

## Sicherheitsfunktionen

- Sie verhindert die Endlosschleife, in der eine Karte sich mit ihrem eigenen Port verbindet.
- Authentifizierungsfehler werden aufgezeichnet, eine IP, die immer wieder scheitert, wird eine Weile gesperrt, und Verbindungen je IP sind begrenzt.
- TCP-Verbindungen ohne Daten während der Leerlaufzeit werden geschlossen.
- Passwörter, Schlüssel und Abo-Adressen werden verschlüsselt gespeichert (Windows DPAPI, macOS-Schlüsselbund, Linux Secret Service oder eine Schlüsseldatei im Einstellungsordner, falls es sonst keinen Ort gibt). Die Konfigurationsdatei der Engine existiert nur, solange sie läuft.

## App-Sperre

Einstellungen > **App-Sperre** verschlüsselt alle Einstellungen (Karten, Profile, automatische Sicherungen, Zertifikatsschlüssel) und fragt beim Öffnen von RouteDock und vor jeder Änderung nach einer Entsperrmethode. Die Karten laufen während der Sperre weiter; das Tray-Panel verbirgt seine Schalter, bis es entsperrt ist (im Panel selbst oder im Fenster), Befehlszeile und Web-Dashboard können nur lesen.

- **Entsperrmethoden**: ein Passwort (mindestens 8 Zeichen), eine PIN (6 bis 12 Ziffern, nur auf diesem PC und Konto), eine **Schlüsseldatei** (eine beliebige Datei ab 16 Byte oder eine neue über **Schlüsseldatei erstellen...**; etwa auf einem USB-Stick aufbewahren), **Windows Hello** (Gesicht, Fingerabdruck oder die Windows-PIN; nur sichtbar, wo Hello eingerichtet ist) oder **Dieses Betriebssystemkonto** (ohne Eingabe; zum Öffnen bei der Anmeldung). Jede davon öffnet.
- **Touch ID** (Mac) und **Fingerabdruck** (Linux, über fprintd: ein mit `fprintd-enroll` eingelernter Finger und ein Secret-Service-Schlüsselbund) ersetzen dort Windows Hello. Das System prüft den Finger, dann nimmt RouteDock einen Schlüssel aus dem Anmelde-Schlüsselbund, daher funktioniert es nur auf diesem Computer und Konto. Die Fingerprüfung macht die App selbst: Sie hält jemanden an Ihrer entsperrten Sitzung fern, aber kein Programm, das schon als Sie läuft (wie die PIN).
- **Namen**: Einer Art beim Hinzufügen (**Name (optional)**) oder später mit dem Stift-Knopf einen Namen geben, damit zwei gleicher Art (zwei Passwörter, ein Sicherheitsschlüssel für Arbeit und Zuhause) unterscheidbar sind. Der Sperrbildschirm zeigt die gewählte Art als Zeile mit Symbol, Name und Art; ein Klick darauf wählt eine andere. Die Wiederherstellungsphrase steht zuletzt.
- **Sperre pausieren**: Die Sperrtaste in der Titelleiste sperrt sofort; **Sperre pausieren** unter Einstellungen > App-Sperre stoppt die automatischen Sperren (Inaktivität, Bildschirmsperre, Ruhezustand, Öffnen des Fensters) **bis ich sie wieder einschalte** oder **für eine Zeit**: eine oder mehrere Zeitspannen (5 Min. bis 2 Wo.) ankreuzen, sie werden addiert, höchstens 30 Tage. Änderungen an Einstellungen werden weiterhin bestätigt, und die Pause selbst wird wie eine Einstellungsänderung bestätigt (mit Admin-Sperre vom Admin). Ein Neustart von RouteDock behält die Pause; ein Neustart des Computers oder Abmelden beendet sie (bis dahin liegt der Datenschlüssel, an diesen Start gebunden, unter diesem OS-Konto). Auch Sperren von Hand beendet sie.
- **Tray und Reihenfolge**: Das Tray-Panel hat eine eigene Entsperrung. Dort entsperren öffnet nur das Tray (Schalter, Gruppen, Menü und Tastenkürzel); das Fenster fragt weiterhin. Das Fenster zu entsperren öffnet auch das Tray, und jede Sperre (von Hand, bei Inaktivität, bei Bildschirmsperre) sperrt beide. Änderungen an Einstellungen werden nie im Tray bestätigt. Über der Liste **Reihenfolge ändern** drücken, dann mit den Pfeilen neben den Arten die Reihenfolge ändern; **Fertig** beendet es: Die erste zeigt der Sperrbildschirm zuerst. **Entsperren in der Taskleiste** wählt die Art, die das Panel zuerst zeigt (die erste der Liste, wenn keine andere gewählt ist); die anderen sind dort ebenfalls einen Klick entfernt.
- **Vertrauenswürdiges Netzwerk**: öffnet die Daten von selbst, solange der PC in einem Netzwerk ist, das jede angegebene Bedingung erfüllt: Gateway-MAC, IP-Bereich, WLAN-Name, DNS-Suffix. **Dieses Netzwerk verwenden** füllt sie aus dem aktuellen Netzwerk. Wie **Dieses Betriebssystemkonto** startet es nur die Karten; das Fenster fragt trotzdem. Jeder in diesem Netzwerk kann die Bedingungen fälschen, also nur dort verwenden, wo ein gesperrtes Fenster genügt (etwa ein Büro-PC, der nicht bei jedem Start fragen soll).
- **Zwei-Schritt-Code**: **Einrichten** zeigt einen QR-Code für eine Authenticator-App (Google Authenticator, Microsoft Authenticator, 1Password, Aegis...); mit ihrem Code wird er eingeschaltet. Nach einer Entsperrmethode wird zusätzlich der 6-stellige Code abgefragt, bei jedem Entsperren oder nur zum Bestätigen von Änderungen. Ein falscher Code zählt wie ein falsches Passwort. Die Wiederherstellungsphrase öffnet ohne ihn, falls das Handy verloren geht.
- **Sicherheitsschlüssel** (Windows): ein **Sicherheitsschlüssel (FIDO2)** (ein YubiKey 5, SoloKey, Titan... mit `hmac-secret`; Windows verlangt beim Hinzufügen zwei Berührungen, beim Entsperren eine) oder ein **YubiKey (Challenge-Response)** (vorher Slot 2 im YubiKey Manager auf HMAC-SHA1-Challenge-Response stellen; wie bei KeePassXC). Der Schlüssel beantwortet eine feste Frage mit einem Geheimnis, das nur er erzeugen kann, und öffnet die Einstellungen daher wie eine Schlüsseldatei auch auf einem anderen PC. Eine weitere Methode behalten: ein verlorener Schlüssel lässt sich nicht ersetzen. Unter macOS und Linux noch nicht verfügbar.
- **Handy-Passkey (dieser PC)**: für ein Handy, dessen Passkeys kein Geheimnis liefern (etwa die von Samsung). Das Handy signiert jedes Mal eine neue Abfrage, und RouteDock prüft die Signatur mit dem beim Hinzufügen gespeicherten Schlüssel; der Schlüssel des Slots liegt wie der der PIN im Speicher dieses OS-Kontos. Er funktioniert daher nur auf diesem PC und Konto, und wer bereits als Sie angemeldet ist, kommt ohne das Handy daran vorbei. Passkeys mit PRF (Google Passwortmanager, iCloud-Schlüsselbund) lieber als stärkeren **Sicherheitsschlüssel (FIDO2)** hinzufügen.
- **Firmen-Schlüsselserver (Tang)**: öffnet die Daten selbst, solange dieser PC den [Tang](https://github.com/latchset/tang)-Server der Firma erreicht (den, mit dem Clevis Datenträger entsperrt). Adresse eingeben und **Nachschlagen** drücken: Der Fingerabdruck des Signaturschlüssels des Servers erscheint und muss mit dem des Administrators übereinstimmen (sonst könnte einem gefälschten Server vertraut werden). Der Server erfährt den Schlüssel nie, er beantwortet nur eine verblendete Frage; der Schlüssel des Slots braucht außerdem den Speicher dieses OS-Kontos, er funktioniert also nur auf diesem PC und Konto. Wie **Vertrauenswürdiges Netzwerk** startet er nur die Karten; das Fenster fragt weiterhin. Solange die Daten geschlossen sind, wird der Server alle 15 Sekunden gefragt, und das Protokoll vermerkt das Öffnen.
- **Wiederherstellungsphrase**: 12, 18 oder 24 englische Wörter, beim Einschalten erstellt. Aufschreiben: Sie öffnet die Einstellungen, wenn alle anderen Methoden verloren sind; zwei der Wörter werden zur Kontrolle abgefragt. **Neue Phrase erstellen** macht die alte ungültig.
- **Wann sperren**: beim Öffnen des Fensters, nach einer Zeit ohne Eingabe (standardmäßig 10 Minuten), mit dem Computer (Sitzungssperre oder Ruhezustand) oder sofort mit **Jetzt sperren**. Nach einer Bestätigung gehen weitere Änderungen 5 Minuten lang durch.
- **Admin-Sperre** (gemeinsam genutzte oder Firmen-PCs): Nur die Methoden des Admins können Einstellungen ändern; die anderen öffnen RouteDock nur.
- Fehlversuche verlängern die Wartezeit immer weiter. **Nach Fehlversuchen löschen** kann die Einstellungen nach so vielen Fehlversuchen in Folge löschen.
- **Sperre ausschalten** fragt erneut nach der Methode des Admins und entschlüsselt alles.

# Direktleitung

## Wofür sie gedacht ist

Selbst wenn ein VPN, TUN oder eine andere App das gesamte Netz des PCs hält, schickt die **Netzwerkschnittstelle** **Direktleitung** an einem Block nur diesen Block direkt über die Netzwerkkarte hinaus. Du musst die Split-Tunnel-Einstellungen des VPNs nicht anfassen.

## So benutzt du sie

- Füge unter **Einstellungen > Direktleitung** eine VM mit Namen hinzu, wähle ihre Netzwerkkarte (kabelgebunden / WLAN), Speicher (200 bis 2048 MB) und Adresse (DHCP oder feste Adresse, Gateway und DNS) und drücke **Erstellen**. Beim ersten Erstellen und beim Wechsel der Netzwerkkarte erscheint eine Warnung; du musst das Kästchen zur Übernahme der Verantwortung ankreuzen, bevor [Erstellen] funktioniert.
- Wähle dann „Direktleitung (Name)“ als Netzwerkschnittstelle eines Ausgangs-Blocks. Der Editor zeigt eine ⚠-Warnung, dass deine echte IP offenliegt.
- Du kannst mehrere VMs haben. Beim Löschen verschwinden die VM und der virtuelle Switch, den RouteDock dafür angelegt hat.
- **So laufen die VMs** (Windows): **Automatisch** nutzt Hyper-V und, wo das nicht funktioniert, QEMU, sobald du es heruntergeladen hast. **Schnell (Hyper-V)** braucht Windows Pro oder höher und Virtualisierung. Schlägt es immer wieder fehl, wähle **Kompatibel (QEMU)**: Das läuft auch unter Windows Home und ohne Virtualisierung, braucht aber einen zusätzlichen Download (der Knopf ist gleich darunter) und den kostenlosen Netzwerktreiber Npcap, den du selbst von npcap.com installierst. Es verbraucht mehr Arbeitsspeicher und Prozessorzeit.

## VM-Einstellungen und Zustand

- **Ein-Schalter**: Aus stoppt die VM und die Karten, die sie nutzen. Eine Karte kann keine ausgeschaltete VM nutzen.
- **VM weiterlaufen lassen**: Aus, stoppt die VM, wenn die letzte Karte, die sie nutzt, stoppt; an, läuft sie weiter, und beim App-Start werden eingeschaltete VMs gestartet.
- **Zustandsüberwachung**: Gesund / Instabil / Netzwerkkarte nicht verbunden / Keine Adresse vom Router / Gateway antwortet nicht / VM antwortet nicht, mit Laufzeit, letzten Fehlern und Zahl der Wiederherstellungen. **Jetzt prüfen** testet sofort.
- **Automatische Wiederherstellung**: Ist das Internet nicht erreichbar, fordert sie die Adresse erneut an, und scheitert das, startet sie die VM neu (höchstens 3-mal pro Stunde, die Karten laufen weiter).
- **Höchstgeschwindigkeit** (Windows): ein Tempolimit auf der Netzwerkkarte der VM, sofort wirksam.
- Ein Admin-Helfer holt sich einmal pro Lauf die Berechtigung, erstellt die VM und verbindet sie mit einem 127.0.0.1-Port. Das SOCKS5 in der VM hat ein zufälliges Konto, das sich bei jedem Start ändert, sodass kein anderes Programm auf dem PC diesen Weg nutzen kann. Das VM-Image wird beim ersten Mal aus dem Release geladen und mit SHA256SUMS geprüft.

## Nach Plattform

| Plattform | Funktionsweise |
|---|---|
| Windows | Eine winzige Linux-VM an einem Hyper-V-Bridge-Switch (Pro / Enterprise / Education). Braucht Administratorrechte für Hyper-V. Oder dieselbe VM in QEMU, über Npcap mit der Karte verbunden, ohne Administratorrechte |
| Linux | Keine VM: ein Netzwerk-Namespace (macvlan, bei WLAN ipvlan). Braucht `ip` (iproute2) und pkexec. Nur in einem Container getestet |
| macOS (Apple Silicon) | Eine Virtualization.framework-VM. Noch nicht auf einem echten Mac getestet |

## Hinweise

- Dieser Verkehr zeigt deine echte IP-Adresse, und Kill-Switch und DNS-Schutz des VPNs greifen nicht. Bei einem Firmen- oder Schul-VPN kann das gegen deren Regeln verstoßen; du bist für die Folgen des Einschaltens verantwortlich.
- Eine VM erscheint im Router als neues Gerät (eigene MAC und IP). Ein Anbieter, der pro Anschluss nur eine Adresse vergibt, vergibt ihr womöglich keine. In QEMU teilt sie sich die MAC mit der Netzwerkkarte und hat nur eine eigene IP (IPv4).

# Fehlerbehebung

## Häufige Probleme

| Problem | Was zu prüfen ist |
|---|---|
| Eine Karte startet nicht | Lies den Fehlergrund an der Karte und prüfe mit **Verfügbarkeit prüfen**, ob der Port schon belegt ist. Bei ausgeschaltetem automatischem Neustart scheitert sie einmal und stoppt. Das Ereignisprotokoll hält den Grund fest |
| Es verbindet, aber keine Seite öffnet sich | Ist der App-Hauptschalter auf der Startseite aus (das Protokoll sagt „Blockiert (RouteDock aus)“)? Prüfe erlaubte Domains, privates Netz blockieren und die Router-Regeln |
| Andere PCs können nicht verbinden | Lautet die Adresse `0.0.0.0` und nicht `127.0.0.1`? Ist in der Windows-Firewall „Zugriff von außen blockieren“ an? Steht auf der Karte „Windows-Firewall blockiert andere Geräte“ (Rechtsklick > In der Windows-Firewall erlauben)? Leitet der Router den Port weiter? |
| Fehler bei Servername oder Zertifikat | Prüfe die SNI im Editor und drücke **Vom Server erkennen**. Bei einem selbstsignierten Server heftest du den Fingerabdruck an |
| Ein Abo lädt keine Server | Stelle „Abrufen als“ auf Clash oder v2rayN. Nicht unterstützte Einträge werden übersprungen |
| Eine Kette zeigt einen Fehler | Hysteria und Hysteria2 können nicht über einen anderen Ausgang laufen; WireGuard und TUIC nicht über HTTP, SOCKS4 oder Direct |
| TUN startet nicht | Hast du Administratorrechte erlaubt (UAC, unter macOS und Linux ein Passwort)? Probiere einen anderen Stack als mixed. Es ist auf echten Systemen noch nicht genug getestet |
| IPv6 geht mit TUN nicht mehr | Schalte Strict Route aus |
| Nur manche Apps verhalten sich falsch | Ändere den TUN-Netzwerkstack |
| Der Port hat sich geändert | Nimmt ein anderes Programm einen Port, den die App selbst gewählt hatte, startet sie auf einem neuen |
| Eine Direktleitung-VM ist nicht bereit | Ist Hyper-V an (Pro oder höher), hast du Administratorrechte erlaubt? Sieh dir den Zustand an und drücke **Jetzt prüfen** Funktioniert Hyper-V auf diesem PC nicht, wähle unter „So laufen die VMs“ **Kompatibel (QEMU)** |
| Das Update lässt sich nicht installieren | Es geht nur von einer installierten Kopie. Läuft RouteDock als Administrator, bestätige die Beenden-Abfrage |

## Tastenkürzel

| Taste | Aktion |
|---|---|
| Alt+1 bis 8 | Start · Statistik · Verbindungen · Fläche · Routinen · Netzwerktest · Protokoll · Einstellungen |
| Strg+S | Einstellungen übernehmen / im Editor speichern |
| Esc | Bestätigungs-, Einwilligungs-, Programmauswahl- und Update-Fenster sowie Toasts schließen; Protokollauswahl aufheben |
| Strg+F | Auf den Seiten Fläche, Verbindungen, Protokoll und Einstellungen suchen |
| Strg+C | Gewählte Protokollzeilen kopieren |
| Strg+Z / Strg+Y | Leinwand rückgängig / wiederholen |
| F2 · Strg+D · Entf | Umbenennen · Duplizieren · Löschen |
| Strg+0 | Leinwandansicht einpassen |
| Tab / Umschalt+Tab | Nächstes / vorheriges Steuerelement (Fokusring nur mit der Tastatur) |
| Leertaste / Eingabe | Das fokussierte Steuerelement betätigen |

## Befehlszeile und Ort der Einstellungen

- `--background` startet im Tray ohne Fenster, `--foreground` öffnet das Fenster, `--hidden` ist `--background` ohne Startmeldung, `--logs` öffnet die Protokollseite und `--version` zeigt die Version.
- Alle Optionen jedes Programms (`RouteDock`, `routedock-ctl`, `routedock-ui`, `routedock-update`) stehen unter Einstellungen → Über → **Befehlszeile**, wo sich der Text markieren und kopieren lässt. `--help` gibt dasselbe aus.
- Die Einstellungen liegen in `%APPDATA%\RouteDock` (Windows), `~/Library/Application Support/RouteDock` (macOS) oder `~/.config/RouteDock` (Linux). Mit der Umgebungsvariable `ROUTEDOCK_HOME` nutzt du einen anderen Ordner (portabel). Die Einstellungen von 2.x (der Python-App) werden unverändert gelesen. Die Einstellungen von ProxyDock (so hieß die App bis 4.1.0) werden beim ersten Start kopiert.
- macOS und Linux haben weder eine Firewall-Regel noch „Als Administrator ausführen“ (TUN fragt beim Start nach dem Passwort). Beide sind auf echten Geräten noch nicht genug getestet.

## Rückmeldung und Mitmachen

- Ein Fehler oder eine Idee: [ein Issue eröffnen](https://github.com/NenkaLab/route-dock/issues).
- Ein Sicherheitsproblem: [vertraulich melden](https://github.com/NenkaLab/route-dock/security/advisories/new), nicht in einem Issue. Siehe die [Sicherheitsrichtlinie](https://github.com/NenkaLab/route-dock/blob/main/SECURITY.md).
- Schwer zu bedienen mit Screenreader, Tastatur oder großer Schrift: [sag uns Bescheid](https://github.com/NenkaLab/route-dock/issues/new?template=accessibility.yml). Siehe die [Erklärung zur Barrierefreiheit](https://github.com/NenkaLab/route-dock/blob/main/ACCESSIBILITY.md).
- Selbst etwas beheben oder übersetzen: die [Anleitung zum Mitmachen](https://github.com/NenkaLab/route-dock/blob/main/CONTRIBUTING.md).
