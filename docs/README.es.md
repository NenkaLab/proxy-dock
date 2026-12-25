# RouteDock

[English](../README.md) · [한국어](README.ko.md) · [日本語](README.ja.md) · [简体中文](README.zh-CN.md) · [繁體中文](README.zh-TW.md) · [Deutsch](README.de.md) · [Français](README.fr.md) · **Español**

Una aplicación de escritorio que ejecuta varios proxies, servidores VPN y túneles a la vez. En un lienzo se conectan bloques de
**entrada** (cómo entra el tráfico, p. ej. un puerto SOCKS5 local) con bloques de **salida** (cómo sale,
p. ej. un servidor Shadowsocks), y cada tarjeta se enciende o se apaga.

<sub>Hecho para uso personal y compartido tal cual.</sub>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="images/canvas-dark.png">
    <img src="images/canvas-light.png" width="98%" alt="Lienzo">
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

Guía: [la wiki](https://github.com/NenkaLab/route-dock/wiki) (inglés, coreano, japonés, chino).

## Funciones

- **Unir bloques en un lienzo**: entradas (SOCKS5, HTTP, Mixed, servidor Shadowsocks / Hysteria2 / WireGuard / OpenVPN / VLESS / VMess / Trojan / TUIC / AnyTLS, TUN, ...)
  con salidas (Directo, proxy superior, Shadowsocks, Hysteria2, Hysteria, WireGuard, VLESS, VMess, Trojan, AnyTLS, TUIC, SSH, suscripciones)
- **Enrutamiento**: repartir el tráfico por dominio, IP, programa, país, lista de reglas, IP del cliente o la tarjeta por la que entró, y probar una dirección en el probador de reglas; un interruptor IF sirve de kill switch; los
  grupos usan el servidor más rápido o cambian si uno falla
- **Cadenas**: enviar una salida a través de otra, o a través de Tailscale, una app de VPN o el Wi-Fi
- **Proxy del sistema**: usar una tarjeta como proxy del sistema de Windows mientras funciona
- **Herramientas de uso diario**: enlaces para compartir, pruebas de conexión, registros y estadísticas en vivo, conexiones activas,
  consumo en el tiempo con límites mensuales, velocidad (tiempo de respuesta, descarga y subida) / IP / DNS de una salida, notas, búsqueda y minimapa en el
  lienzo, 8 idiomas, bandeja, una ventana que puede quedar encima o ser translúcida
- **Automatización**: horarios para tarjetas, interruptores y grupos; rutinas en su propia página (cuando lo indiquen una red, una dirección que responde, una hora, una tarjeta u otra rutina, hacer pasos en orden: cargar un perfil, activar o desactivar interruptores, tarjetas o RouteDock, esperar, elegir con «si», avisar; y deshacerlo después); atajos de teclado globales; una línea de comandos (`routedock-ctl`)
- **Otros dispositivos**: enlaces para compartir y códigos QR, una dirección de suscripción, un archivo PAC y un panel web para manejar las tarjetas desde el móvil (dirección de escucha a elegir, puerto fijo o automático)
- **Importar y reutilizar**: una configuración entera de Clash o sing-box se convierte en bloques; guarda bloques como
  fragmento y vuelve a insertarlos
- **Copias de seguridad**: los ajustes y los registros copiados según un horario (los registros en un tar.xz al día), conservados
  tantos días, meses o años como elijas
- **Línea directa**: los bloques elegidos salen directamente por una tarjeta de red, saltándose una VPN, un TUN o
  cualquier app que tome la red de todo el PC, sin su túnel dividido (Windows: una pequeña VM de Hyper-V o QEMU; Linux: un
  espacio de nombres de red; macOS: una pequeña VM, aún sin probar), con un vigilante que recupera una VM que
  perdió internet y un límite de velocidad por VM
- **Inicio**: un interruptor para toda la app (apagado rechaza toda conexión, un kill switch; cada tarjeta mantiene
  su propio encendido / apagado), el estado de las tarjetas, el tráfico en vivo y las VM de línea directa

Las tarjetas funcionan con [sing-box](https://github.com/SagerNet/sing-box), incluido en la versión publicada.

## Ejecutar

Descárgala de [Releases](https://github.com/NenkaLab/route-dock/releases):

- **Windows 10 / 11**: `RouteDock-<versión>-windows-x64-setup.exe` la instala para tu usuario (sin permisos de
  administrador); el `.zip` es la misma aplicación como carpeta.
- **macOS** (Apple Silicon): abre el `.dmg` y arrastra RouteDock a Aplicaciones. No está notarizada por Apple, así que
  macOS bloquea el primer inicio: Ajustes del Sistema → Privacidad y seguridad → **Abrir igualmente** (clic derecho →
  Abrir ya no sirve desde macOS 15), o quita la marca de descarga en Terminal:
  ```
  xattr -dr com.apple.quarantine /Applications/RouteDock.app
  ```
- **Linux** (x64): el `.AppImage` se ejecuta tal cual (antes `chmod +x`); el `.tar.gz` es la misma aplicación como carpeta.

Los ajustes se guardan en `%APPDATA%\RouteDock` (Windows), `~/Library/Application Support/RouteDock` (macOS) o
`~/.config/RouteDock` (Linux); la versión 4 sigue usando los ajustes de la 2.x y la 3.x. La página **Cómo usar** de la aplicación
explica el resto. RouteDock está escrito en Rust desde la versión 3; la 2.x (la aplicación Python) está en la rama [`old`](https://github.com/NenkaLab/route-dock/tree/old).

RouteDock se llamaba **ProxyDock** hasta la 4.1.0. El primer inicio copia los ajustes de ProxyDock y conserva la carpeta anterior.

## Compilar

Ejecutar desde el código fuente, pruebas, compilación, instaladores y versiones: [Build.md](Build.md) (en inglés).
Comprobaciones antes de publicar: [TESTING.md](../TESTING.md) (en coreano).

## Limitaciones

- macOS y Linux se compilan y prueban automáticamente, pero aún no se han probado en equipos reales.
- macOS / Linux: no hay regla que bloquee otros PC (usa el cortafuegos del sistema), no hay «Ejecutar como
  administrador» al iniciar (una tarjeta TUN pide la contraseña al iniciarse), no se lee el perfil de color del monitor
  (se supone sRGB) y los botones atrás / adelante del
  ratón no navegan.
- Linux: el proxy del sistema (bloque PC) solo se configura en GNOME y KDE; las notificaciones necesitan `notify-send`.
- TUN todavía no se ha probado en equipos reales.
- SOCKS4 no tiene contraseña: úsalo solo en este PC.
- Las tarjetas de servidor VLESS, VMess, Trojan, TUIC y AnyTLS no tienen transporte WebSocket ni gRPC.
- Los atajos globales en Linux solo funcionan en X11, no en Wayland.
- En Linux, las rutinas leen el nombre del Wi-Fi con NetworkManager (`nmcli`); sin él, usa un rango de direcciones.
- Línea directa: en Windows necesita Hyper-V (Pro, Enterprise o Education) y permisos de administrador, o
  QEMU (una descarga adicional en los ajustes, con Npcap instalado por ti; también en Home); cada VM
  aparece en tu router como un dispositivo nuevo (sus propias direcciones MAC e IP), y un proveedor que da una sola
  dirección por línea puede no darle ninguna. Su tráfico muestra tu IP real y ninguna VPN lo protege: eres
  responsable de usarla (la app pide tu consentimiento antes de crear una VM).
- Línea directa en Linux: probada solo en un contenedor (un espacio de nombres de red con macvlan; el Wi-Fi usa
  ipvlan, donde DHCP puede no funcionar: usa una dirección fija). Necesita `ip` (iproute2) y root mediante pkexec.
- Línea directa en macOS (Apple Silicon): escrita y comprobada en tipos, pero **aún sin probar en ningún Mac**
  (Virtualization.framework con una interfaz vmnet en puente; el asistente debe ejecutarse como root).

## Contribuir

Si corregiste o mejoraste algo – un error, una plataforma aún sin probar (macOS, Linux), una traducción –, envía un
pull request. Hecho a mano o con una herramienta de IA, da igual, pero compruébalo antes de enviarlo: compílalo,
ejecuta las pruebas (`cargo test --workspace` en `native/`) y prueba el cambio en la app, en una máquina real cuando
importe. Indica en el pull request qué comprobaste y cómo.

Más en [CONTRIBUTING.md](../CONTRIBUTING.md); problemas de seguridad: [SECURITY.md](../SECURITY.md); accesibilidad: [ACCESSIBILITY.md](../ACCESSIBILITY.md) (en inglés).

## Licencia

[GPL-3.0](../LICENSE). Los componentes incluidos (sing-box GPL-3.0, Hysteria MIT, GPUI Apache-2.0, crates de Rust, fuentes OFL-1.1, ...)
y sus licencias están en [`licenses/`](../licenses/).

Copyright (C) 2026 NenkaLab
