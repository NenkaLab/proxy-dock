# Primeros pasos

## Qué es RouteDock

RouteDock es una aplicación de escritorio que ejecuta varios proxies, servidores VPN y túneles en paralelo. En el lienzo unes con líneas los bloques de **entrada** (cómo entra el tráfico) con los de **salida** (cómo sale) y activas o desactivas cada tarjeta. El motor es [sing-box](https://github.com/SagerNet/sing-box), que viene incluido en la versión.

## Ideas básicas

- Un bloque de **entrada (inbound)** acepta conexiones en este PC. Ejemplos: un puerto SOCKS5, un puerto HTTP, TUN.
- Un bloque de **salida (outbound)** es por donde sale el tráfico: Direct, otro proxy, un túnel, una suscripción, etc.
- Los **bloques intermedios** (Router, IF, Grupo, DNS, Paso) eligen el camino entre entradas y salidas.
- Una **tarjeta** es un camino de un bloque de entrada a uno de salida. Cada tarjeta ejecuta su propio proceso del motor, así que si una cae, las demás no se ven afectadas.

## Crea tu primer proxy

- En el **Lienzo**, añade un bloque de entrada (por ejemplo SOCKS5) y uno de salida (por ejemplo Shadowsocks).
- Arrastra desde el pin de salida de la entrada hasta el pin de entrada de la salida. Haz doble clic en un bloque para editarlo.
- Inicia la tarjeta con clic derecho en su bloque de entrada → **Ejecutar**, con su interruptor en Inicio o haciendo clic en ella en el menú de la bandeja. La tarjeta muestra Iniciando / En ejecución / Error (con el motivo).
- **Comprobar conexión** en el editor prueba los ajustes actuales sin guardar: se conecta a un sitio HTTPS y comprueba que se puede abrir el puerto de entrada.
- Si tienes un enlace de servidor, pégalo en el editor o añade un bloque directamente desde el portapapeles (consulta los enlaces para compartir en la pestaña **Tipos de bloque**).

## Usarlo en una aplicación

- Clic derecho en una entrada → **Copiar dirección/enlace para clientes** y escríbelo en los ajustes de proxy de la aplicación.
  Para un teléfono, **Código QR para clientes** muestra la misma dirección o enlace como código QR para escanear; los dispositivos de un servidor WireGuard tienen un botón **Código QR** para su configuración.
- La dirección es `127.0.0.1:puerto`. Introdúcela como SOCKS5 o HTTP en un navegador o lanzador de juegos.
- Para programas sin ajuste de proxy (SSH, escritorio remoto, etc.), una entrada de **reenvío de puerto** conecta por ellos una dirección y un puerto fijos.
- Para capturar todas las aplicaciones a la vez, usa una entrada **TUN** (necesita derechos de administrador, consulta la pestaña **Tipos de bloque**).

## Usarlo en todo el PC

Clic derecho en una entrada HTTP → **Usar como proxy del PC** y mientras funcione será el proxy del sistema de Windows. El ajuste original se guarda y se restaura al apagarlo, al salir o tras un fallo. Si RouteDock se cierra a la fuerza o falla, un pequeño vigilante lo restaura al momento, sin esperar al siguiente inicio; un ajuste de proxy que hayas cambiado mientras tanto se deja como está. También puedes pulsar **Restaurar anterior** en el menú de clic derecho del bloque PC del lienzo. Funciona también en macOS (networksetup) y Linux (GNOME, KDE).

## Usarlo en móviles y otros PC

- En entradas de servidor Shadowsocks, Hysteria2 y WireGuard, clic derecho → copia el enlace y ponlo en la aplicación del móvil o del otro PC. Con WireGuard guardas o copias un `.conf` por dispositivo. En un servidor OpenVPN guardas en el editor un `.ovpn` por dispositivo y lo abres en la aplicación OpenVPN. Una tarjeta OpenVPN nueva da a los dispositivos acceso a internet, pero no a tu red local: para permitirlo, desactiva **Bloquear destinos de red privada** en los ajustes locales de la tarjeta.
- Con la dirección `0.0.0.0` otros PC pueden conectarse. Activa siempre la autenticación de usuario y revisa el cortafuegos. Un proxy abierto sin autenticación genera un aviso en el registro.
- Para acceder desde internet, redirige el puerto (UDP en WireGuard y Hysteria2) en tu router hacia este PC.

## Inicio e interruptor general

- Inicio tiene un gran **interruptor general (kill switch)**. Apagado, cada tarjeta en marcha mantiene el puerto abierto pero rechaza todas las conexiones y corta las abiertas. Al encenderlo, el tráfico fluye al instante sin reiniciar. Cada tarjeta conserva su propio estado de encendido/apagado, y el ajuste se mantiene tras reiniciar.
- Debajo ves la descarga y la subida en vivo con los totales y un gráfico de 60 segundos, cada tarjeta con su interruptor (y por qué falló alguna), los interruptores IF, el estado de las máquinas virtuales de Línea directa, tus perfiles y las rutinas activas.
- El mismo interruptor está en el menú de la bandeja y en su ventana de estado.

## Bandeja y cierre

- La X solo oculta la ventana y las tarjetas siguen funcionando en la bandeja. Sal desde el menú de la bandeja, o activa **Salir con el botón X** (Configuración > Pantalla) para salir con la X.
- **Clic izquierdo** en el icono de la bandeja abre la ventana de estado: interruptor general, tarjetas en marcha, velocidad actual, número de conexiones y un gráfico de 60 segundos. La pestaña Interruptores cambia los interruptores IF y la pestaña Grupos cambia el miembro de un grupo que eliges tú.
- El menú de **clic derecho** tiene Abrir ventana, Registro, la lista de tarjetas (clic = iniciar/parar), Parar todo, interruptores IF, miembros de grupo, Apagar proxy del PC, Reiniciar y Salir.
- Si inicias la aplicación otra vez, aparece la ventana ya abierta. Con `--background` arranca solo en la bandeja.

# Lienzo

## Unir y editar

- Añade bloques con el botón **+** de la barra de herramientas o con clic derecho en un lugar vacío. Arrastra el pin de salida de un bloque al pin de entrada de otro para unirlos.
- Doble clic edita un bloque, la rueda hace zoom y arrastrar con el botón central desplaza la vista. Arrastrar sobre un lugar vacío selecciona varios bloques.
- Menú de clic derecho de un bloque: editar, renombrar, duplicar, eliminar, copiar dirección/enlace para clientes, usar como proxy del PC, elegir miembro del grupo, interruptor IF, color del bloque y más.
- **Fragmentos**: selecciona bloques y haz clic derecho en uno de ellos → **Guardar como fragmento**. El menú del lienzo vacío → Fragmentos pone una copia donde hiciste clic, cuantas veces quieras (nombres y puertos nuevos, se conservan los enlaces entre ellos). Las contraseñas y claves no se guardan: escríbelas de nuevo. Se guardan en snippets.json junto a los ajustes.
- **Prefabricados**: clic derecho en la cabecera de un grupo → **Crear un prefabricado** (o selecciona bloques y haz lo mismo). El menú del lienzo → Prefabricados pone copias en el tablero. A diferencia de los fragmentos, siguen vinculadas: cambia una copia y elige **Prefabricado → Aplicar los cambios a todas las copias**, y el prefabricado y las demás copias del tablero cambian también. Las copias de otros perfiles se ponen al día cuando cambias a ellos. Lo que hayas cambiado a mano en una copia se queda; **Restablecer según el prefabricado** lo deshace. Nombres, posiciones, puertos, inicio automático y enlaces con el exterior son propios de cada copia. La cabecera indica si una copia ha cambiado. Las contraseñas y claves se guardan cifradas en prefabs.json, junto a los ajustes.
- **Compartir en archivos**: un perfil (`.rdprofile`), un fragmento (`.rdsnippet`) o un prefabricado (`.rdprefab`) se puede guardar en un archivo: menú de un perfil → **Guardar en un archivo…**, menú del lienzo → **Guardar un fragmento o prefabricado**. Un perfil siempre necesita contraseña. Los fragmentos y prefabricados pueden ir sin ella; entonces se omiten sus contraseñas y claves, pero las direcciones de los servidores quedan legibles. Ábrelos con **Abrir un archivo de RouteDock…** o con doble clic (Windows, versión instalada): RouteDock muestra lo que contienen antes de usarlos.
- **Modo de inspección** (barra de herramientas, menú del lienzo vacío o clic derecho en un bloque): el lienzo solo se observa, y un panel abajo sustituye a la barra de herramientas hasta que pulses su X o Esc. **Comprobar una conexión**: pulsa el bloque de partida (A) y luego el que debe alcanzar (B). Indica si A lleva a B, por qué bloques, o por qué ahora no pasa nada (un interruptor, una regla sin condición), e ilumina el camino. **Probar reglas**: elige una tarjeta, un router o un IF y escribe un sitio o dirección (y un puerto, programa o dirección de cliente). Indica la regla que lo toma, o el camino predeterminado. Los nombres se resuelven con el DNS de la tarjeta, y GeoIP / GeoSite y las listas de reglas se comprueban con los mismos archivos que usa la tarjeta (se descargan si faltan).
- **Programaciones**: una tarjeta (iniciar / detener a las), un interruptor IF (encender / apagar a las) y un grupo elegido a mano (miembros por hora, p. ej. `08:00 Work, 18:00 Home`) tienen una sección Programación en su editor: todos los días, entre semana o el fin de semana, según el reloj de este PC, mientras RouteDock está abierto.
- Un bloque muestra su estado, una línea de información, nombres de puertos y una insignia de latencia. **Ejecutar**, **Iniciar con la aplicación** y **Reiniciar automáticamente** están en su menú de clic derecho.

## Trabajar con líneas

- Haz clic en un pin de entrada para recoger su línea. **Agarra la propia línea y arrastra** para mover solo esa línea a otro pin. Un pin puede tener varias líneas.
- Se mueve el extremo más cercano a donde la agarraste, así que si la agarras cerca del extremo de salida puedes pasarla a otra salida.
- Si la sueltas en un punto vacío, la línea se corta. Un simple clic la selecciona.
- **Haz doble clic en una línea** para añadir un punto de quiebre y arrástralo para que la línea rodee los bloques. Se alinea con el punto o pin vecino (con **Alt** queda libre). Selecciona un punto y pulsa **Supr** para quitarlo; la línea sigue conectada.
- Clic derecho en un punto vacío → **Forma de las líneas** las dibuja como curvas, en ángulos rectos o rectas. El menú contextual de una línea cambia solo la forma de esa línea.
- Las líneas se engrosan con el tráfico por segundo y fluyen puntos por las que llevan tráfico. Una línea hacia Block muestra un pulso por cada conexión bloqueada.
- Clic derecho en una línea de conexión del registro → **Mostrar su ruta en el lienzo** resalta el camino que siguió esa conexión.

## Agrupar bloques

- Selecciona varios bloques y agrúpalos para darles nombre y color. Plegado, un grupo se convierte en un bloque único (botón de desplegar o doble clic). El botón de plegar de su cabecera lo vuelve a plegar.
- Mantén pulsado **Alt** y suelta un bloque en la caja de un grupo para meterlo, o fuera de ella para sacarlo. Sin Alt, el bloque solo se mueve. También puedes usar **Sacar del grupo** en el menú contextual del bloque. Sus líneas siguen conectadas.
- Añade puertos con **Añadir puerto de entrada / Añadir puerto de salida** en la cabecera del grupo. Al agrupar se crea un puerto por cada línea que cruza el borde. Un puerto es un paso de un solo carril, así que no cuesta nada al ejecutar.
- Clic derecho en la caja del grupo o en un grupo plegado: renombrar, color, plegar/desplegar, ajustes (orden de puertos, eliminar) y desagrupar. Al desagrupar se mantienen conectadas las líneas que pasaban por los puertos.
- Bloques superpuestos: el seleccionado pasa al frente. Si seleccionas un bloque de un grupo, sube todo el grupo. Los bloques que tapa el marco de un grupo se ven a través de él borrosos y atenuados; haz clic en uno para traerlo al frente.

## Colores e información

- Clic derecho → **Color del bloque** cambia el color de varios bloques a la vez. Los grupos tienen color, y las líneas también (un color distinto por cada salida de Router o IF; las líneas de paso e inalámbricas mezclan el color entrante).
- Los carriles de paso y los puertos de grupo fijan el color de su línea saliente con el punto de color dentro del chip.
- La insignia de latencia se mide para el bloque seleccionado o para todos.

## Atajos del lienzo

| Tecla | Acción |
|---|---|
| Ctrl+Z / Ctrl+Y (Ctrl+Mayús+Z) | Deshacer / rehacer |
| F2 · Ctrl+D · Supr | Renombrar · duplicar · eliminar |
| ← → ↑ ↓ | Mover los bloques seleccionados |
| Ctrl+← → ↑ ↓ | El bloque anterior / siguiente a lo largo de los enlaces, o el de arriba / abajo |
| Intro · Mayús+F10 · Ctrl+G | Editar · abrir el menú · agrupar |
| Ctrl+0 | Ajustar la vista |
| Arrastrar con el botón central | Desplazar la vista |
| Agarrar una línea y arrastrar | Mover solo esa línea a otro pin (cortarla en un punto vacío) |

# Tipos de bloque

## Bloques de entrada

| Tipo | Descripción |
|---|---|
| SOCKS5 | Usuario / contraseña opcionales |
| SOCKS4 / 4a | Sin autenticación, úsalo solo en este PC |
| HTTP | Autenticación opcional. Puede ser el proxy del sistema del PC |
| HTTPS | Proxy HTTP sobre TLS. Indica un certificado o se genera uno (los clientes deben omitir la verificación) |
| SOCKS5 + HTTP | SOCKS5 y HTTP en un mismo puerto (se distinguen por el primer byte). Autenticación opcional. Puede ser el proxy del sistema del PC |
| Servidor Shadowsocks | Cifrados 2022 (blake3) y AEAD, generador de contraseña, enlace para compartir |
| Servidor Hysteria2 | Contraseña, ofuscación Salamander, límite de velocidad por cliente. Abierto a la red, usa además el núcleo oficial de Hysteria2 y el servidor de autenticación de RouteDock (bloqueo, límites por IP) |
| Servidor WireGuard | Clave del servidor, añadir dispositivos (clave y dirección automáticas), guardar o copiar un `.conf` por dispositivo. Define la red del túnel y la dirección a la que se conectan los dispositivos (automática, una tarjeta de red de este PC o escrita). Responde él mismo al DNS de los dispositivos (con el DNS del PC o el bloque DNS enlazado) |
| Servidor OpenVPN | UDP o TCP. Añadir dispositivos (cada uno con su certificado), guardar o copiar un `.ovpn` por dispositivo para la aplicación OpenVPN; un dispositivo quitado ya no puede conectarse. Define la red del túnel y la dirección a la que se conectan los dispositivos (automática, una tarjeta de red de este PC o escrita). Responde él mismo al DNS de los dispositivos (con el DNS del PC o el bloque DNS enlazado). El IPv6 de los dispositivos se rechaza y no se filtra; elige **Permitir** si la salida tiene IPv6 |
| Reenvío de puerto | TCP / UDP / ambos, a una dirección:puerto que elijas |
| Servidor DNS | Un servidor DNS para otros dispositivos o este PC (UDP y TCP, puerto 53 por defecto). Responde con los servidores, reglas y registros del bloque DNS enlazado y, si no, con el DNS del PC |
| TUN | Tráfico de todas las aplicaciones. Pila mixed / system / gvisor, strict route, DNS Fake-IP, reglas por programa |

## Ajustes de entrada

- **Iniciar con la aplicación** y **Reiniciar automáticamente** (si se detiene o no arranca, reintenta a los 3 s y luego con menos frecuencia, hasta una vez por minuto).
- **Detectar nombres de sitio** (sniffing): lee el nombre del sitio al inicio de cada conexión (TLS, HTTP, QUIC) para que las reglas de dominio y los dominios permitidos también funcionen con las apps que se conectan por dirección IP. Las tarjetas TUN siempre lo hacen.
- **Puerto del archivo PAC** (tarjetas HTTP, SOCKS5 + HTTP y SOCKS5): mientras la tarjeta funciona, `http://<dirección de la tarjeta>:<puerto>/proxy.pac` sirve un archivo de configuración automática de proxy. Configura un navegador, Windows o un teléfono con «proxy automático» y esa dirección; las direcciones locales van directas. «Copiar dirección del archivo PAC» está en el menú de la tarjeta.
- **Dirección · puerto**: `127.0.0.1` es solo este PC, `0.0.0.0` admite otros PC. **Comprobar disponibilidad** dice si el puerto está libre.
- **Ajustes locales (sobrescrituras)**: dominios permitidos, bloquear red privada, tiempo de inactividad, registrar conexiones, registrar detalles de cierre, servidor DNS, DNS por la salida. Cada uno muestra el valor global que sigue; elige otro, o **Valor propio**, solo para esta tarjeta. Los valores por defecto vienen de **Ajustes > Tarjetas y DNS**.
- **TUN** necesita derechos de administrador: un aviso UAC en Windows, una contraseña en macOS y Linux. **Strict route** también detiene el tráfico que intenta rodear el TUN, pero puede romper IPv6 en Windows, así que actívalo solo si hace falta. **DNS Fake-IP** da a las aplicaciones direcciones ficticias (198.18.x.x) y resuelve el nombre real donde sale el tráfico, para que no se filtren nombres.

## Bloques de salida

| Tipo | Descripción |
|---|---|
| Direct | Conectar directamente desde este PC. Dirección de origen, interfaz de red, versión de IP (automático mide IPv4 e IPv6 por sitio y usa primero la más rápida / IPv4 primero / IPv6 primero / solo IPv4 / solo IPv6) |
| HTTP / HTTPS / SOCKS4 / SOCKS5 | Un proxy ascendente, con cuenta opcional |
| Shadowsocks | Cifrados 2022 y AEAD. Complementos obfs / v2ray-plugin (websocket) / ShadowTLS (v1, v2, v3) |
| Hysteria2 | SNI, verificación o fijación del certificado, Salamander, Brutal (tu velocidad real de línea como subida / bajada en Mbps, 0 = BBR automático), salto de puertos (por ejemplo 20000-30000, con un intervalo en segundos) |
| Hysteria (v1) | Cadena de autenticación, ofuscación, subida / bajada en Mbps (ambas necesarias), solo protocolo UDP |
| WireGuard | Túnel en espacio de usuario. Clave privada, dirección, clave pública del servidor, clave precompartida, allowed IPs, MTU, keepalive. Importar un `.conf` |
| VLESS | Seguridad none / TLS / REALITY (clave pública, short ID, SNI), flow `xtls-rprx-vision`, transporte tcp / ws / grpc / httpupgrade / http / quic, huella uTLS |
| VMess | Cifrado, alterId (0 = servidores actuales), TLS, los mismos transportes |
| Trojan | Contraseña, TLS, los mismos transportes |
| AnyTLS | Contraseña, TLS (SNI, verificación, huella uTLS) |
| TUIC | v5, control de congestión bbr / cubic / new_reno, retransmisión UDP native / quic |
| SSH | usuario con contraseña o clave privada (pegada o ruta de archivo), frase de contraseña, clave de host del servidor (vacío = sin comprobar). Solo TCP: el UDP no pasa |
| Suscripción | Una URL de suscripción es un bloque. Elige tú el servidor (select) o el más rápido automáticamente (auto). Actualización automática, se muestran consumo y caducidad |
| Grupo | Varias salidas como una (consulta la pestaña **Enrutamiento y grupos**) |
| Block | Una salida que rechaza conexiones (consulta los métodos de rechazo abajo) |

## Ajustes de salida

- **A través de**: la propia conexión de esta salida pasa por otra salida (una cadena). También puedes unirla en el lienzo.
- **Interfaz de red**: salir por una tarjeta de red concreta (Tailscale, WireGuard, una aplicación VPN, Wi-Fi...) sin cambiar las rutas del PC. Elige **Línea directa** para salir por una máquina virtual (consulta la pestaña **Línea directa**).
- **SNI**: **Detectar desde el servidor** lee el certificado del servidor, rellena el SNI y muestra su huella SHA-256. Útil al conectar por IP o a servidores que comprueban el nombre (como el Hysteria2 oficial).
- **Dividir el handshake TLS** (segmentos TCP / registros TLS / ambos) y **ECH** (Encrypted Client Hello): ocultan a los filtros el nombre del sitio en el handshake TLS. ECH necesita un servidor compatible; sin configuración se busca en el DNS. No con REALITY; la división no vale para QUIC (Hysteria, TUIC).
- **Multiplexación** (Shadowsocks, Trojan, VMess, VLESS sin Vision): h2mux, smux o yamux lleva muchas conexiones en unas pocas, con relleno y **TCP Brutal** (velocidad fija de subida / bajada para líneas con pérdidas). El servidor debe tenerla activada: una tarjeta servidor Shadowsocks de RouteDock tiene «Aceptar multiplexación». Se lee el `smux` de Clash.
- **Fijar la huella del certificado**: solo se acepta un certificado con esta huella. Para un servidor con certificado autofirmado, desactiva la verificación y fija la huella.
- **Comprobar conexión**: se conecta a un sitio HTTPS a través de esta salida con los ajustes actuales sin guardar.

## Enlaces para compartir y suscripciones

- **Enlaces para compartir**: `ss://` (SIP002 y base64 antiguo, con plugin), `vless://`, `vmess://`, `trojan://`, `anytls://`, `tuic://`, `hysteria2://` y `hy2://` (con Salamander y salto de puertos), `hysteria://`, `socks://` y `socks5://`, `http://` y `https://`. Solo se leen como proxy las direcciones con puerto y sin ruta (la dirección de una página web no).
- Puedes añadir un bloque desde el portapapeles, pegar un enlace en el editor y copiar el enlace de una entrada de servidor. WireGuard importa un archivo `.conf` (el primer peer).
- **Suscripción**: la dirección de una lista de servidores de tu proveedor. RouteDock lee una lista de enlaces para compartir (texto plano o base64) y YAML de Clash (ss, vmess, vless+REALITY, trojan, anytls, hysteria2, hysteria, tuic, socks5, http, wireguard). Las entradas no admitidas se omiten.
- **Descargar como**: cuando un proveedor envía listas distintas a aplicaciones distintas, elige RouteDock / Clash / v2rayN. Si la lista llega vacía, prueba Clash.
- La dirección y los servidores se guardan cifrados, así que también arranca sin conexión. El consumo y la caducidad que informa el proveedor se muestran en el bloque. El modo de servidor más rápido mide los servidores cada pocos minutos y se aparta de los que dejan de funcionar.

## Métodos de rechazo

Un bloque Block elige **cómo rechazar**.

| Método | Qué hace |
|---|---|
| Conexión: rechazar / descartar / cerrar / mantener abierta | Rechazo TCP RST y UDP ICMP / sin respuesta / TCP FIN / tarpit (hasta 15 minutos) |
| DNS (tarjetas TUN y servidor VPN, solo condiciones de dominio y geosite) | Nombre inexistente (NXDOMAIN) / dirección nula (0.0.0.0, ::) |
| TLS | Alerta TLS (tipo a elegir) / un certificado autofirmado propio por nombre (error de certificado) |
| HTTP | Código de estado (403, 404, 410, 451, 503) / página vacía (200) |

## Funciones que necesitan el motor sing-box

Los campos del editor que necesitan el motor sing-box incluido lo indican: elegir una interfaz de red, Salamander, DNS Fake-IP en TUN, elegir un servidor DNS (DoT, DoH, DoQ, HTTP/3), fijar la huella de un certificado (sing-box 1.15 y posteriores). Un servidor Hysteria2 abierto a la red usa además el núcleo oficial de Hysteria2. Ambos vienen en la versión.

# Enrutamiento y grupos

## Router

- Las reglas se comprueban de arriba abajo y **gana la primera coincidencia**. Sin coincidencia, el tráfico va a la salida **Predeterminada**. Cada regla tiene su propia salida: un bloque de salida, Block u otro Router.
- **Condiciones**: dominio (con subdominios / exacto / palabra clave), IP o rango, país GeoIP (`kr, jp, us`), categoría Geosite (`google, netflix, category-ads-all`), puerto de destino (`443, 8000-9000`), nombre de programa (`chrome.exe`), red privada.
- Dentro de una regla basta una de las condiciones de dirección (dominio, IP, GeoIP, Geosite, red privada); el puerto y el programa también deben coincidir. Separa varios valores con comas.
- El editor muestra las condiciones que tiene la regla: **Añadir una condición** ofrece las demás (adónde va, programa y puerto, de dónde viene), con selector de programas, y **Añadir regla** ofrece plantillas (anuncios y rastreadores → Block, red local → Direct, sitios de un país, etc.).
- **IP / rango del cliente** (`192.168.0.10, 10.0.0.0/24`) envía cada dispositivo de la LAN por su propio camino, y **Desde tarjetas** hace que una regla cuente solo para las tarjetas indicadas (un Router compartido por varias tarjetas). Ambas deben coincidir también, como el puerto y el programa.
- Las reglas de programa funcionan para conexiones de este PC. RouteDock descarga por sí mismo los archivos de reglas GeoIP y Geosite y los actualiza cada día; si no puede, conserva la copia anterior.

## IF

- Una condición divide el tráfico en **then / else**.
- En el modo de **interruptor manual** (Qué decide → Un interruptor, a mano) no hay condición: encendido, todo va a then; apagado, a else. Es un kill switch muy práctico. Lo cambias en el bloque, en Inicio o desde el menú y la ventana de estado de la bandeja. Las tarjetas en marcha no se reinician: solo se cierran las conexiones que ahora van por otro camino. (Si solo un lado usa una máquina virtual de Línea directa, la tarjeta sí se reinicia.)

## Grupo

- **auto**: usa el miembro más rápido. Defines la dirección de prueba, el intervalo (10 a 3600 s) y la tolerancia (0 a 5000 ms). Solo cambia cuando otro miembro es más rápido por más que la tolerancia.
- **failover**: usa el primer miembro que funciona. Cuando falla, pasa al siguiente y se queda ahí hasta que también falle.
- **select**: usa el miembro que eliges, que cambias en el editor, en el menú de clic derecho del bloque o en la bandeja. Las tarjetas en marcha no se reinician: solo se cierran las conexiones que pasan por este grupo, y las nuevas usan el nuevo miembro.
- Elige los miembros en el editor o únelos en el lienzo a la salida **members** del grupo. Un grupo sin miembros es un error. No hay reparto de carga.

## Bloque DNS

- Va justo detrás de una tarjeta (tarjeta → DNS → router o salida). Las tarjetas que pasan resuelven nombres con este bloque en lugar de con sus propios ajustes DNS, y su tráfico sigue de largo. Detrás de un router o una salida no hace nada.
- **Servidores**: simple (UDP), TCP, DoT (`tls://`), DoH (`https://`), DoQ (`quic://`), HTTP/3 (`h3://`), `local` (el DNS del PC). Por servidor puedes elegir la salida por la que se consulta (por ejemplo el DNS de la empresa por la VPN de la empresa), el servidor predeterminado, consultar a todos a la vez (race, hasta 5) y la familia de direcciones.
- **Reglas**: de arriba abajo, miran dominio, sufijo, palabra clave o Geosite y consultan a otro servidor, o responden nombre inexistente (NXDOMAIN) o dirección nula (0.0.0.0).
- **Registros**: respuestas fijas A, AAAA, CNAME y TXT, como un archivo hosts. `*.nombre` cubre todos los nombres por debajo.
- Las tarjetas TUN, servidor WireGuard y servidor OpenVPN responden ellas mismas a las consultas DNS de sus aplicaciones y dispositivos. Una entrada de servidor DNS también puede unirse a este bloque.

## Cadenas (a través de) y UDP

- Elige **A través de** en una salida y su conexión pasa por otra salida (por ejemplo, por un proxy de empresa hasta un servidor Shadowsocks). UDP funciona sobre una cadena, y una VPN doble (WireGuard dentro de WireGuard) también.
- Hysteria y Hysteria2 usan QUIC (UDP), así que **no pueden pasar por otra salida**.
- WireGuard y TUIC necesitan UDP, así que no pueden pasar por un proxy HTTP, HTTPS o SOCKS4 ni por Direct. Por lo que sí pueden pasar: Shadowsocks, Hysteria, Hysteria2, WireGuard, SOCKS5, VLESS, VMess, Trojan, TUIC y suscripciones.
- Direct termina una cadena y ninguna cadena pasa por un grupo. El editor y las comprobaciones señalan como error las combinaciones que no encajan.

## Paso y pares inalámbricos

- Un **paso** es una caja que ordena el cableado. Defines el número de entradas y salidas (carriles) y editas el cableado interno como **Directo** o **Enrutado** (cablear los carriles libremente). Cada carril tiene un chip con nombre (doble clic para renombrar); plegado es un bloque pequeño, pero sus líneas internas siguen visibles.
- Un **par inalámbrico** une dos bloques distantes sin línea. El bloque de entrada y el de salida llevan el mismo número de par.
- Ninguno cuesta nada al ejecutar; solo ordenan los caminos.

# Registro, estadísticas y prueba de red

## Registro

- Colores por nivel, filtro por tarjeta y nivel, búsqueda (Ctrl+F), copiar y borrar. Las líneas largas se desplazan hacia los lados (barra inferior, ←→); **Ajustar líneas largas** las parte junto a la hora y el nivel, y la elección se conserva.
- Seleccionar líneas: clic, Mayús o Ctrl+clic, arrastrar, Mayús+↑↓, Inicio / Fin, Ctrl+A. Ctrl+C o clic derecho [Copiar] copia solo las líneas elegidas, o todas las visibles si no hay ninguna elegida. Esc quita la selección.
- Se registran el inicio y el fin de las conexiones (bytes y tiempo al final), y una conexión bloqueada indica el motivo: fuera de la lista permitida, red privada, IP bloqueada, puerto propio, regla del router, RouteDock apagado.
- Clic derecho en una línea de conexión → **Mostrar su ruta en el lienzo** para ver su camino en el lienzo.

## Archivos de registro y registro de eventos

- **Guardar en archivo** empieza un archivo nuevo cada 2 MB y conserva 3 copias. **Ocultar direcciones en los registros guardados** deja la primera parte de las IP públicas y un código corto en lugar de los nombres de sitio (el mismo sitio recibe siempre el mismo código). La pantalla sigue mostrándolo todo.
- El **registro de eventos** está siempre activo. Guarda solo líneas de error, aviso, ajustes e información en un archivo por día (`events-AAAA-MM-DD.log`) durante 7 días: por qué una tarjeta se detuvo o reinició, reinicios automáticos y cambios de estado de las máquinas virtuales de Línea directa.
- Abrir la carpeta de registros, el tamaño de los registros guardados y [Eliminar archivos de registro] están, junto con la copia diaria de registros, en **Ajustes > Registros y copia de seguridad**.

## Estadísticas

- Seis mosaicos: TCP y UDP activos, conexiones totales, descarga, subida, bloqueadas / fallidas.
- Un gráfico de 60 segundos como total / por tarjeta / por salida. La escala muestra velocidades y al pasar el ratón ves el valor de cada línea en ese segundo.
- Clic derecho en el gráfico: copiar valores (una tabla por segundo), velocidad de actualización (1, 2, 5 s, pausa), borrar gráfico.

## Prueba de red

Las pestañas de arriba eligen la **prueba de conexión** o la **prueba de velocidad**.

- La **prueba de conexión** prueba 56 sitios predeterminados (32 países y regiones) y tus propios sitios (hasta 30), seis a la vez. Es la forma más rápida de ver que una tarjeta o una salida realmente sale.
  - Las filas van en orden de cascada por defecto. Cada barra se divide en proxy (la conexión al proxy de este PC), conexión (por la salida hasta el sitio), TLS, espera (de la petición al primer byte) y respuesta; pasa el ratón por una barra para ver el tiempo de cada paso.
  - La **latencia** es una conexión nueva hasta su primer byte, el **ping** es una petición en una conexión ya abierta hasta su respuesta (la mediana de los pings de cada sitio) y el **jitter** es cuánto varían los pings. El ping ICMP no atraviesa un proxy, así que una pequeña petición HTTPS lo sustituye.
  - De una tarjeta TUN, WireGuard u OpenVPN se prueba el camino hacia fuera (reglas, salida, DNS), no el túnel en sí. Un reenvío de puerto o una tarjeta de servidor DNS no se puede probar.
- La **prueba de velocidad** mide ping, latencia, bajada y subida a través de una tarjeta en ejecución o una salida.
  - Elige un servidor (automático = el más cercano, o uno por región y país) o añade el tuyo con **Añadir servidor** (`{bytes}` en la dirección de bajada se sustituye por el tamaño).
  - Elige la cantidad en cada sentido (de 1 KB a 1 GB, 20 MB por defecto) y las conexiones simultáneas. Una cantidad pequeña muestra más la latencia que la velocidad; por encima de 100 MB cada conexión la envía en partes de unos 100 MB.
  - La descarga y la subida tienen cada una su gráfico a todo el ancho: los puntos se comprimen hacia la izquierda según llegan. A un lado figuran las velocidades y debajo los segundos; más abajo, sobre los mismos segundos, el ping y el jitter durante la transferencia. Pasa el ratón sobre un gráfico para ver el tiempo, la velocidad, el ping, el jitter y lo transferido en ese momento.
  - Los pings siguen durante la bajada y la subida, así que el **ping con carga** muestra cuánto crece el retardo cuando la línea está llena (bufferbloat).

## Latencia

La insignia de latencia del lienzo se mide para el bloque seleccionado o para todas las salidas. Las suscripciones y los grupos auto miden sus servidores por sí mismos y eligen el más rápido.

**Probar velocidad (bajada y subida)** (menú contextual de una salida) abre la pestaña de velocidad de la prueba de red y empieza a medir esa salida. El resultado aparece en la pestaña y la insignia del bloque muestra `↓ 85 ↑ 20 Mbps`. Solo se mide una a la vez.

- **Suscripción para otros dispositivos** (Ajustes → Acceso remoto): los teléfonos y otros PC de la red añaden una dirección como suscripción y reciben las tarjetas servidor en ejecución que pueden alcanzar (Shadowsocks, Hysteria2, SOCKS5, HTTP), como enlaces para compartir o, con `/clash` al final, como archivo Clash. Mantén la dirección privada: incluye las contraseñas.

- **Consumo en el tiempo** (Estadísticas): además del minuto en vivo, el gráfico muestra la última hora, el último día o 30 días, y los totales de hoy y del mes; se conservan entre reinicios (`usage.json`). Una tarjeta puede tener un **límite mensual** (GB, en su editor): al alcanzarlo avisa, o avisa y detiene la tarjeta.

- Página **Conexiones** (Alt+3): las conexiones abiertas de todas las tarjetas en ejecución, actualizadas cada segundo: destino, velocidad, tarjeta, cliente, programa, salida y regla aplicada, cantidad y duración. Filtra por cualquier palabra, cierra una conexión o todas las mostradas.

- **Listas de reglas** (condición del router «Lista de reglas (URL o archivo)»): una dirección web o un archivo con un rule-set de sing-box (.srs o .json), un rule-provider de Clash, una lista AdGuard / Adblock o un archivo hosts. RouteDock la convierte en un rule-set; una lista web se renueva cada día (sin conexión se usa la última copia) y un archivo se vuelve a leer en cada inicio.

- **Notas, búsqueda y minimapa del lienzo**: «Nota», en el menú de clic derecho del lienzo vacío, coloca texto libre (muévela por su franja superior); Ctrl+F busca bloques por nombre o texto e Intro va a cada coincidencia; «Minimapa», en la barra de herramientas (en su menú «Más opciones» si la ventana es estrecha), muestra todo el tablero en una esquina y un clic lleva allí.

- **Una tarjeta nueva, paso a paso**: se abre desde la guía con el tablero vacío, desde las tarjetas de Inicio y desde **Nueva tarjeta, paso a paso...** en el menú del lienzo. Elige quién la usa, por dónde sale, y su nombre y puerto; RouteDock la crea, la inicia y comprueba la conexión. Desde la guía también puedes explorar el lienzo por tu cuenta.

- **Perfiles** (clic derecho en el lienzo vacío → Perfiles): guarda tableros completos con nombres como Casa y Trabajo y cambia en un paso; el tablero que dejas se guarda antes en su perfil y arrancan las tarjetas de inicio automático del nuevo. `routedock-ctl profile <nombre>` también cambia.

- **Rutinas** (página propia, Alt+5): pasos que se hacen en orden cuando algo los inicia. **Cuándo** (basta uno) es un momento (una hora en los días elegidos, el inicio de RouteDock, una tarjeta que se detiene por un error) o un estado que dura: un Wi-Fi, una red por cable, un adaptador de red, el nombre de una red, el rango de direcciones de este PC, la dirección de la puerta de enlace, sin red, la puerta de enlace o una dirección que responde, una franja del día (`22:00`–`06:00` pasa la medianoche), días de la semana, una tarjeta en marcha, un interruptor activado, otra rutina activa o ninguna. Se pueden juntar varios en un grupo e invertir cada condición (**No**). Sin inicio, solo se ejecuta a mano (**Ejecutar ahora**). **Solo si** se comprueba al ir a empezar. **Qué hace**: cargar un perfil, activar o desactivar un interruptor o RouteDock, iniciar o detener una tarjeta, elegir el miembro de un grupo, mostrar una notificación, ejecutar otra rutina, esperar, elegir con **Si… si no…** o terminar ahí. **Cuando termina** (el estado ya no se cumple) se descartan los pasos pendientes, y deja todo como está, deshace lo que cambió (no lo que hayas cambiado a mano mientras tanto) o hace otros pasos; desactivar o borrar una rutina no hace nada más. Si dos empiezan a la vez, se carga el perfil de la primera. TUN y los adaptadores virtuales no cuentan como redes.
- **Una dirección responde** comprueba una IP o un nombre (ping), `host:puerto` o una URL: `https://` y `http://` (cualquier respuesta salvo un error del servidor), `tls://`, `dns://` y otras como `ssh://`, `rdp://`, `smb://` (si el puerto se abre). Puede ir por un adaptador de red concreto, y **Comprobar ahora** lo prueba al momento. Se comprueba cada 30 segundos y justo después de un cambio de red; hacen falta dos fallos seguidos para contar como sin respuesta. No se verifican los certificados, y UDP no se puede comprobar. Con una tarjeta TUN en marcha, elige un adaptador: a través del TUN, un ping o un puerto puede parecer que responde aunque no haya nada.

- **Importar una configuración entera** (menú del lienzo → Importar una configuración de Clash / sing-box..., o `routedock-ctl import <archivo>`): un YAML de Clash / mihomo o un JSON de sing-box se convierte en bloques: sus servidores, sus grupos de proxies como grupos, sus reglas como un Router (DOMAIN, DOMAIN-SUFFIX, DOMAIN-KEYWORD, IP-CIDR, GEOIP, GEOSITE, DST-PORT, PROCESS-NAME, SRC-IP-CIDR, RULE-SET, MATCH) y una tarjeta Mixed detenida en su puerto. Lo que no tiene bloque (reglas AND/OR, proveedores) queda en el registro.

- **Tarjetas de servidor para otros dispositivos**: entradas VLESS (TLS o REALITY, flow Vision), VMess, Trojan, TUIC y AnyTLS. Una tarjeta nueva recibe al momento un UUID / contraseña (y, con REALITY, un par de claves y un Short ID); con TLS se crea un certificado autofirmado si no se indica uno. El QR de la tarjeta, «Copiar dirección» y la suscripción para otros dispositivos dan el enlace para compartir correspondiente.

- **Panel web** (Ajustes → Acceso remoto): una página para el navegador de un móvil en la misma red, en una dirección secreta (Copiar o código QR). Muestra y cambia las tarjetas, los interruptores IF, los grupos elegidos a mano y los perfiles (iniciar / detener, activar / desactivar, miembro, perfil, el interruptor general de RouteDock). Cualquiera con la dirección puede usarla: manténgala privada. La dirección en la que escucha también se ajusta: 0.0.0.0 para todas las redes, 127.0.0.1 solo para este PC, o una dirección de este PC. El puerto tiene su propia fila: **Automático** elige un puerto libre que ninguna tarjeta use y lo mantiene mientras siga libre; sin Automático, el puerto queda reservado para el panel y no se guarda mientras una tarjeta escuche en él.
- **Panel: más controles, HTTPS e inicio de sesión.** Pestañas: Inicio (tarjetas con velocidad y conexiones, interruptores, grupos, perfiles; el lápiz edita el nombre, el puerto y «Iniciar con RouteDock» de una tarjeta), Acciones (iniciar / detener todo, cerrar todas las conexiones, pruebas de conexión y velocidad de tarjetas en marcha, prueba de velocidad e IP de salida de bloques de salida, resultados), Estadísticas (el tráfico en un gráfico, en vivo o de la última hora, el último día o el último mes, en total, por tarjeta o por salida; el tráfico de hoy y de este mes, y el mes de cada tarjeta frente a su límite; en **Conexiones**, lo que está abierto ahora, con un filtro y botones para cerrar una o todas las mostradas, solo con el inicio de sesión activado), Registro (las últimas 100 líneas) y Ajustes (vigilancia de salidas, suscripción, rutinas sí / no, guardar como perfil, las licencias de código abierto de la página). **HTTPS**: Desactivado, Autofirmado (nombres y días a elegir; los navegadores avisan hasta que confíes en él), Archivos de certificado (certificado PEM con su cadena y clave; **Leer certificado** muestra emisor, nombres y fechas) o Let's Encrypt (un dominio que apunte a este PC; comprobación por HTTP en el puerto 80 o por DNS con un token de la API de Cloudflare guardado cifrado; servicio de pruebas, renovación automática, **Obtener certificado ahora**). Primero TLS 1.3, 1.2 para clientes antiguos, HTTP/2 si el navegador lo ofrece y HTTP/3 con un certificado de confianza. Con HTTPS, los navegadores que pueden usarlo se envían allí; solo los demás reciben HTTP. El **inicio de sesión** pide una contraseña (guardada solo como hash) o un archivo de clave creado por RouteDock; dura hasta cerrar la pestaña o, con **Recordar este dispositivo**, una cookie durante los días elegidos. **Cerrar sesión en todos los dispositivos** los termina todos. Si la dirección se filtró, **Nueva dirección** crea otra al instante: la anterior deja de funcionar y todos vuelven a iniciar sesión (la suscripción tiene el mismo botón). La página usa el idioma del dispositivo en que se abre; en su pestaña Ajustes se puede elegir otro, que se guarda en ese navegador.

**Comprobar IP y DNS de la salida** (menú de una salida) muestra la dirección que ven los sitios a través de esa salida, con su país y red, y los servidores DNS que resuelven los nombres para ella (con el servicio bash.ws). Aparece un aviso si los servidores DNS están en otro país.

**Vigilar salidas** (Ajustes > Tarjetas y DNS) mide cada pocos minutos las salidas de las tarjetas en marcha. Cuando una falla dos veces seguidas, lo indican una notificación y una línea del registro, y también cuando vuelve a responder.

# Ajustes y copia de seguridad

## La página de ajustes

La configuración tiene una pestaña por categoría: Tarjetas y DNS / Pantalla / Sistema e inicio / Acceso remoto / Línea directa / Registros y copia de seguridad / Bloqueo de la aplicación / Acerca de. Cómo se usa (esta ayuda) y las licencias están en Acerca de. Los ajustes de una función que se activa y desactiva entera (panel web, inicio de sesión, suscripción, copias automáticas) aparecen bajo su interruptor solo mientras está activada. Al cambiar algo aparece abajo una barra: [Aplicar] o Ctrl+S guarda, [Revertir] lo deshace. Puedes mirar antes otra página: los cambios esperan hasta que los apliques o los reviertas.

El cuadro de búsqueda sobre los ajustes (Ctrl+F) encuentra un ajuste en todas las pestañas por cualquier palabra de su nombre o descripción. Cada resultado indica dónde está; Intro o un clic lleva allí y resalta la fila un momento. Si el ajuste está dentro de una función apagada, el resultado lleva al interruptor de esa función: actívala para ver el ajuste. Las flechas arriba y abajo recorren los resultados; Esc los cierra.

## Pantalla

Idioma (8), **Términos técnicos** (palabras de red como inbound, outbound y router tal como las escriben las herramientas y la documentación, en lugar de palabras sencillas), tema (sistema / claro / oscuro), color del tema (predeterminado de la aplicación / acento del sistema / preajuste / personalizado), tamaño del texto, aletas de flujo y **Salir con el botón X**. La opacidad de la ventana, las fuentes de la interfaz y del registro y el tamaño del texto del registro también están aquí.

## Sistema e inicio

- **Iniciar al iniciar sesión**: solo aparece el icono de la bandeja. Activa **Abrir la ventana al iniciar sesión** para que salga también la ventana; **Ocultar notificación de inicio** quita el aviso de lo que está en marcha. (Hasta la 4.6 la ventana se abría al iniciar sesión salvo que el aviso estuviera oculto.)
- **Ejecutar como administrador** (Windows): desde el próximo inicio se abre una única copia elevada mediante UAC. Si rechazas UAC, sigue funcionando sin derechos de administrador y el registro recibe un aviso.
- **Atajos de teclado**: funcionan en cualquier programa mientras RouteDock está abierto: encender o apagar RouteDock, cambiar un interruptor IF, pasar un grupo elegido a mano a su siguiente miembro. Haz clic en el campo y pulsa las teclas (Ctrl, Alt o Win con una tecla; F1–F24 solas). Una tecla que ya usa otro programa se muestra en rojo. En Linux, solo con X11.
- **Línea de comandos**: `routedock-ctl` (junto a RouteDock) controla la app en ejecución desde una terminal o un script: `routedock-ctl status`, `start|stop|restart <card|all>`, `switch <name> on|off|toggle`, `group <name> <member>`, `on|off`. Los nombres no distinguen mayúsculas. Código de salida 0 = hecho, 1 = no hecho, 3 = RouteDock no está en ejecución.
- **Accesos directos en el escritorio** (Windows): haz clic derecho en una tarjeta o un bloque interruptor del lienzo, o en una rutina, y elige **Crear un acceso directo en el escritorio**. Al abrirlo se cambia el interruptor, se inicia o detiene la tarjeta o se ejecuta la rutina, y un aviso dice el resultado; el bloque puede cambiar de nombre. Si RouteDock no está en marcha, primero se inicia en la bandeja. Con la aplicación bloqueada, la pantalla se oscurece y pide desbloquear (primero Windows Hello, si está configurado): solo se hace esa acción y todo lo demás sigue bloqueado. Esc o **Cancelar** lo deja sin hacer. Para que no pregunte, añade `--key "E:\routedock.key"` (un archivo de clave que sea una de las formas de desbloqueo) al final de **Destino** en las propiedades del acceso directo: esa acción se hace al momento y todo lo demás sigue bloqueado. Mientras el archivo esté ahí, cualquiera que use este PC puede hacerlo, así que conviene guardarlo en una memoria USB. Si falta, no es correcto o hace falta un código en dos pasos, pregunta como siempre. Su icono es verde mientras la tarjeta o el interruptor está activado y rojo mientras está desactivado, siempre que el acceso directo siga en el escritorio. El de una tarjeta se pone rojo al cerrar RouteDock.
- **Cortafuegos de Windows**, bloquear acceso externo: activa o desactiva una regla que bloquea las conexiones de otros PC hacia RouteDock, sing-box y Hysteria (UAC). El mismo PC (127.0.0.1) sigue funcionando. Si una regla que Windows creó al cerrar o rechazar su aviso de permiso deja fuera a otros dispositivos, lo indican la tarjeta, el registro y esta página, y **Permitir** la quita (UAC).

## Tarjetas y DNS

- **Dominios permitidos** (`*` = todos, `*.example.com` = incluidos subdominios), **bloquear red privada** (IP privadas, localhost) y **tiempo de inactividad**. También **registrar conexiones** y **registrar detalles de cierre**.
- **Servidor DNS** (varios separados por comas) y **DNS por la salida**.
- Cada tarjeta puede sobrescribirlos con sus ajustes locales en el editor.
- **Vigilar salidas**, con los minutos entre comprobaciones.

## Acceso remoto

El **panel web** (puerto, dirección en la que escucha, su dirección, HTTPS), el **inicio de sesión** y la **suscripción para otros dispositivos**, cada uno en su tarjeta. Lo que hace cada uno se explica arriba en **Latencia**.

## Motor

La versión del sing-box incluido está en **Acerca de**. **Usar el último sing-box** (experimental, en **Sistema e inicio**) descarga la versión más reciente en segundo plano.

## Registros y copia de seguridad

- **Registros**: guardar en archivo, la carpeta de registros, ocultar direcciones en los registros guardados, el tamaño de los registros guardados y su borrado, y **Hacer copia ahora** con la hora de la última copia de registros.
- **Copia manual**: guarda todos los bloques, tarjetas y ajustes, y tus perfiles, fragmentos y prefabricados, en un archivo `.rdconf`, cifrado con una contraseña que elijas (al menos 8 caracteres). Sin ella nadie puede abrirlo, y si se olvida no se puede recuperar. **Restaurar desde una copia**, o un doble clic en el archivo (Windows, versión instalada), pide la contraseña y muestra lo que contiene: **Reemplazar** lo pone todo en lugar de lo tuyo (Ctrl+Z devuelve los bloques), y **Añadir** pone sus bloques debajo de los tuyos, sin iniciar. También vienen los perfiles, fragmentos y prefabricados: **Reemplazar** usa los del archivo cuando el nombre coincide (Ctrl+Z no los recupera; el diálogo los nombra antes), **Añadir** deja los tuyos y agrega lo que sea distinto, y en ningún caso se quitan los demás. Las copias `.json` de versiones anteriores también se abren. Las rutas de los motores definidas en este PC y los dispositivos con sesión en el panel no cambian. Usa solo archivos de personas de confianza: tu tráfico va adonde diga el archivo.
- **Guardar la configuración automáticamente**: guarda tus ajustes por sí sola en el intervalo y la carpeta que definas; las copias más antiguas que el periodo definido se pueden borrar. Aunque la copia automática esté desactivada, **Hacer copia ahora** guarda una vez.
- **Guardar los registros cada día**: empaqueta los registros de cada día en un tar.xz; define cuánto tiempo se conservan (días, meses, años) y las copias más antiguas se borran automáticamente.
- Las copias automáticas de los ajustes están **bloqueadas con DPAPI** por defecto (solo se abren para esta cuenta de usuario de Windows), así que las contraseñas no salen en texto plano. Para una copia que quieras usar en otro PC, activa el interruptor **Restaurable en otros PC**. Entonces el archivo contiene las contraseñas tal cual, así que guárdalo con cuidado.
- Si restauras en otro PC, las contraseñas se vuelven a cifrar en ese PC.

## Actualizaciones (Sistema e inicio)

**Buscar actualizaciones automáticamente** (una vez al día, solo envía la versión de la aplicación) y un botón **Comprobar ahora**. Una versión nueva se descarga para este PC, se verifica con SHA256SUMS y se instala. Solo funciona desde una copia instalada, y el instalador cierra un RouteDock en marcha antes de cambiar archivos. Si se ejecuta como administrador, se te pregunta si cerrarlo. Mientras haya una versión más nueva, la barra de título muestra un botón de descarga relleno: enseña las novedades.

## Barra de título

En Windows 11 RouteDock dibuja su propia barra de título (Windows 10 conserva la normal). El botón **Opacidad** abre un control deslizante que hace la ventana transparente, y el botón **fijar** mantiene la ventana siempre encima. Con el bloqueo de la aplicación hay además un botón que bloquea al instante. Se recuerda la posición de la ventana. En una ventana estrecha la lista de páginas se pliega: ábrela con el botón de **menú** de arriba a la izquierda.

## Funciones de seguridad

- Evita el bucle infinito de una tarjeta que se conecta a su propio puerto.
- Se registran los fallos de autenticación, una IP que sigue fallando se bloquea un tiempo y se limitan las conexiones por IP.
- Se cierran las conexiones TCP sin datos durante el tiempo de inactividad.
- Las contraseñas, claves y direcciones de suscripción se guardan cifradas (DPAPI de Windows, llavero de macOS, Secret Service de Linux o un archivo de clave en la carpeta de ajustes si no hay otro sitio). El archivo de configuración del motor existe solo mientras se ejecuta.

## Bloqueo de la aplicación

Configuración > **Bloqueo de la aplicación** cifra toda la configuración (tarjetas, perfiles, copias automáticas, claves de certificados) y pide un método de desbloqueo al abrir RouteDock y antes de cambiar algo. Las tarjetas siguen funcionando mientras está bloqueado; el panel de la bandeja oculta sus interruptores hasta desbloquearlo (en el propio panel o en la ventana), y la línea de comandos y el panel web solo pueden leer.

- **Métodos de desbloqueo**: una contraseña (al menos 8 caracteres), un PIN (de 6 a 12 dígitos, solo en este PC y cuenta), un **Archivo de clave** (cualquier archivo de 16 bytes o más, o uno nuevo creado con **Crear un archivo de clave...**; guárdalo en una memoria USB, por ejemplo), **Windows Hello** (cara, huella o el PIN de Windows; aparece donde Hello está configurado) o **Esta cuenta del sistema** (sin escribir; para abrir al iniciar sesión). Cualquiera de ellos abre.
- **Touch ID** (Mac) y **Huella digital** (Linux, mediante fprintd: un dedo registrado con `fprintd-enroll` y un llavero Secret Service) sustituyen allí a Windows Hello. El sistema comprueba el dedo y luego RouteDock toma una clave guardada en el llavero de la sesión, así que solo funciona en este equipo y esta cuenta. La comprobación del dedo la hace la propia app: detiene a alguien frente a tu sesión desbloqueada, no a un programa que ya se ejecuta como tú (como el PIN).
- **Nombres**: ponle nombre a una forma al añadirla (**Nombre (opcional)**) o después con su botón de lápiz, para distinguir dos del mismo tipo (dos contraseñas, una llave de seguridad del trabajo y otra de casa). La pantalla de bloqueo muestra la forma que usará en una fila con su icono, nombre y tipo; haz clic para elegir otra. La frase de recuperación va al final.
- **Pausar el bloqueo**: el botón de bloqueo de la barra de título bloquea al instante; **Pausar el bloqueo** en Configuración > Bloqueo de la aplicación detiene los bloqueos automáticos (inactividad, bloqueo de pantalla, suspensión, abrir la ventana) **hasta que lo vuelva a activar** o **durante un tiempo**: marca uno o más periodos (5 min a 2 sem.) y se suman, como máximo 30 días. Los cambios de ajustes se siguen confirmando, y la pausa misma se confirma como un cambio de ajustes (por el administrador si el bloqueo de administrador está activo). Reiniciar RouteDock mantiene la pausa; reiniciar el equipo o cerrar sesión la termina (hasta entonces la clave de los datos se guarda en esta cuenta, ligada a este arranque). Bloquear a mano también la termina.
- **Bandeja y orden**: el panel de la bandeja tiene su propio desbloqueo. Desbloquear ahí abre solo la bandeja (interruptores, grupos, menú y atajos); la ventana sigue pidiéndolo. Desbloquear la ventana abre también la bandeja, y cualquier bloqueo (a mano, por inactividad, al bloquear la pantalla) bloquea ambas. Los cambios de configuración nunca se confirman desde la bandeja. Pulsa **Cambiar orden** sobre la lista y usa las flechas junto a las formas para cambiar el orden; **Listo** lo termina: la primera es la que muestra primero la pantalla de bloqueo. **Desbloqueo en la bandeja** elige la forma que el panel muestra primero (la primera de la lista, salvo que elijas otra); las demás también están a un clic ahí.
- **Red de confianza**: abre los datos por sí sola mientras el PC está en una red que cumple todas las condiciones indicadas: MAC de la puerta de enlace, rango de IP, nombre de la Wi-Fi, sufijo DNS. **Usar esta red** las rellena con la red actual. Como **Esta cuenta del sistema**, solo arranca las tarjetas; la ventana sigue pidiendo desbloqueo. Cualquiera en esa red puede falsificar estas condiciones, así que úsala donde baste con una ventana bloqueada (un PC de oficina que no debe preguntar en cada arranque).
- **Código en dos pasos**: **Configurar** muestra un código QR para una app de autenticación (Google Authenticator, Microsoft Authenticator, 1Password, Aegis...); escribe su código para activarlo. Tras un método de desbloqueo también se pide el código de 6 dígitos, en cada desbloqueo o solo para confirmar cambios. Un código erróneo cuenta como una contraseña errónea. La frase de recuperación abre sin él, por si se pierde el teléfono.
- **Llaves de seguridad** (Windows): una **Llave de seguridad (FIDO2)** (una YubiKey 5, SoloKey, Titan... con `hmac-secret`; Windows pide dos toques al añadirla y uno al desbloquear) o una **YubiKey (desafío-respuesta)** (antes, la ranura 2 en desafío-respuesta HMAC-SHA1 con YubiKey Manager; igual que KeePassXC). La llave responde a una pregunta fija con un secreto que solo ella puede generar, así que, como un archivo de clave, abre la configuración también en otro PC. Conserva otro método: una llave perdida no se puede reemplazar. Aún no en macOS ni Linux.
- **Llave de acceso del teléfono (este PC)**: para un teléfono cuyas llaves de acceso no dan un secreto (las de Samsung, por ejemplo). El teléfono firma cada vez un desafío nuevo y RouteDock comprueba la firma con la clave guardada al añadirlo; la clave de la ranura queda en el almacén de esta cuenta del sistema, como la del PIN. Por eso solo funciona en este PC y cuenta, y alguien que ya haya iniciado sesión como tú podría pasar sin el teléfono. Las llaves de acceso con PRF (Gestor de contraseñas de Google, llavero de iCloud) mejor añádelas como **Llave de seguridad (FIDO2)**, que es más fuerte.
- **Servidor de claves de la empresa (Tang)**: abre los datos por sí solo mientras este PC pueda alcanzar el servidor [Tang](https://github.com/latchset/tang) de la empresa (el que usa Clevis para desbloquear discos). Escribe su dirección y pulsa **Buscar**: aparece la huella de la clave de firma del servidor, que debe coincidir con la que da el administrador (si no, se podría confiar en un servidor falso). El servidor nunca conoce la clave; solo responde una pregunta enmascarada, y la clave de la ranura también necesita el almacén de esta cuenta del sistema, así que solo funciona en este PC y esta cuenta. Como **Red de confianza**, solo arranca las tarjetas; la ventana sigue preguntando. Mientras los datos están cerrados se consulta al servidor cada 15 segundos, y el registro indica cuándo se abrió.
- **Frase de recuperación**: 12, 18 o 24 palabras en inglés creadas al activar el bloqueo. Anótalas: abren la configuración cuando se pierden todos los demás métodos, y se piden dos de ellas para comprobar. **Crear una frase nueva** hace que la anterior deje de servir.
- **Cuándo bloquear**: al abrir la ventana, tras un tiempo sin actividad (10 minutos por defecto), con el equipo (bloqueo de sesión o suspensión) o ya con **Bloquear ahora**. Tras una confirmación, los cambios siguientes se aplican durante 5 minutos.
- **Bloqueo de administrador** (PC compartidos o de empresa): solo los métodos del administrador cambian la configuración; los demás solo abren RouteDock.
- Los intentos fallidos alargan cada vez más la espera. **Borrar tras intentos fallidos** puede eliminar la configuración tras varios fallos seguidos.
- **Desactivar el bloqueo** vuelve a pedir el método del administrador y lo descifra todo.

# Línea directa

## Para qué sirve

Aunque una VPN, TUN u otra aplicación retenga toda la red del PC, poner la **Interfaz de red** de un bloque en **Línea directa** envía solo ese bloque directamente por la tarjeta de red. No tienes que tocar los ajustes de túnel dividido de la VPN.

## Cómo usarla

- En **Ajustes > Línea directa**, añade una máquina virtual con un nombre, elige su tarjeta de red (cableada / Wi-Fi), memoria (200 a 2048 MB) y dirección (DHCP, o dirección fija, puerta de enlace y DNS) y pulsa **Crear**. Aparece una advertencia al crearla por primera vez y al cambiar la tarjeta de red; debes marcar la casilla que acepta la responsabilidad para que [Crear] funcione.
- Después elige «Línea directa (nombre)» como interfaz de red de un bloque de salida. El editor muestra una advertencia ⚠ de que tu IP real queda expuesta.
- Puedes tener varias máquinas virtuales. Al eliminar una se borran la máquina virtual y el conmutador virtual que RouteDock creó para ella.
- **Cómo se ejecutan las VM** (Windows): **Automático** usa Hyper-V y, donde no funciona, QEMU una vez que lo hayas descargado. **Rápido (Hyper-V)** necesita Windows Pro o superior y virtualización. Si falla a menudo, elige **Compatible (QEMU)**: funciona también en Windows Home y sin virtualización, pero necesita una descarga adicional (el botón está justo debajo) y el controlador de red gratuito Npcap, que instalas tú desde npcap.com. Usa más memoria y procesador.

## Ajustes y estado de la máquina virtual

- **Interruptor de encendido**: apagado, detiene la máquina virtual y las tarjetas que la usan. Una tarjeta no puede usar una máquina virtual apagada.
- **Mantener la máquina virtual en marcha**: desactivado, la máquina se detiene cuando se detiene la última tarjeta que la usa; activado, sigue funcionando y las máquinas dejadas encendidas se inician con la aplicación.
- **Vigilancia de estado**: Sana / Inestable / Tarjeta de red sin conexión / Sin dirección del router / La puerta de enlace no responde / La máquina virtual no responde, con tiempo de actividad, fallos recientes y número de recuperaciones. **Comprobar ahora** prueba al instante.
- **Recuperación automática**: si no hay internet, vuelve a pedir la dirección y, si falla, reinicia la máquina virtual (como máximo 3 veces por hora, las tarjetas siguen funcionando).
- **Velocidad máxima** (Windows): un límite de velocidad en la tarjeta de red de la máquina virtual, aplicado al instante.
- Un ayudante de administrador obtiene permiso una vez por ejecución, crea la máquina virtual y la une a un puerto 127.0.0.1. El SOCKS5 dentro de la máquina tiene una cuenta aleatoria que cambia en cada inicio, de modo que ningún otro programa del PC puede usar este camino. La imagen de la máquina se descarga de la versión la primera vez y se verifica con SHA256SUMS.

## Por plataforma

| Plataforma | Cómo funciona |
|---|---|
| Windows | Una diminuta máquina virtual Linux en un conmutador puente de Hyper-V (Pro / Enterprise / Education). Necesita permiso de administrador para Hyper-V. O la misma máquina en QEMU, unida a la tarjeta mediante Npcap, sin permiso de administrador |
| Linux | Sin máquina virtual: un espacio de nombres de red (macvlan, ipvlan para Wi-Fi). Necesita `ip` (iproute2) y pkexec. Probado solo en un contenedor |
| macOS (Apple Silicon) | Una máquina virtual de Virtualization.framework. Aún no probado en un Mac real |

## Precauciones

- Este tráfico muestra tu dirección IP real, y el kill switch y la protección DNS de la VPN no lo cubren. Con una VPN de empresa o escuela puede incumplir sus normas, y eres responsable de lo que resulte de activarlo.
- Una máquina virtual aparece en tu router como un dispositivo nuevo (su propia MAC e IP). Un proveedor que da una sola dirección por línea puede no darle una. En QEMU comparte la MAC de la tarjeta de red y solo tiene una IP propia (IPv4).

# Solución de problemas

## Problemas habituales

| Problema | Qué comprobar |
|---|---|
| Una tarjeta no arranca | Lee el motivo del error en la tarjeta y usa **Comprobar disponibilidad** para ver si el puerto ya está en uso. Con el reinicio automático desactivado falla una vez y se detiene. El registro de eventos guarda el motivo |
| Conecta pero no se abre ningún sitio | ¿Está apagado el interruptor general de Inicio (el registro dice «Bloqueado (RouteDock apagado)»)? Revisa dominios permitidos, bloquear red privada y las reglas del Router |
| Otros PC no pueden conectar | ¿La dirección es `0.0.0.0` y no `127.0.0.1`? ¿Está activado «bloquear acceso externo» del cortafuegos de Windows? ¿Dice la tarjeta «El firewall de Windows bloquea otros dispositivos» (clic derecho > Permitir en el firewall de Windows)? ¿Redirige el router el puerto? |
| Error de nombre de servidor o de certificado | Revisa el SNI en el editor y pulsa **Detectar desde el servidor**. Con un servidor autofirmado, fija la huella |
| Una suscripción no carga servidores | Cambia Descargar como a Clash o v2rayN. Las entradas no admitidas se omiten |
| Una cadena muestra un error | Hysteria y Hysteria2 no pueden pasar por otra salida; WireGuard y TUIC no pueden pasar por HTTP, SOCKS4 ni Direct |
| TUN no arranca | ¿Permitiste los derechos de administrador (UAC, contraseña en macOS y Linux)? Prueba una pila distinta de mixed. Aún no se ha probado lo suficiente en entornos reales |
| IPv6 deja de funcionar con TUN | Desactiva strict route |
| Solo fallan algunas aplicaciones | Cambia la pila de red de TUN |
| El puerto cambió | Si otro programa tomó un puerto que la aplicación había elegido, esta arranca de nuevo en otro |
| Una máquina virtual de Línea directa no está lista | ¿Está activado Hyper-V (Pro o superior), permitiste derechos de administrador? Mira el estado y pulsa **Comprobar ahora** Si Hyper-V no funciona en este PC, elige **Compatible (QEMU)** en Cómo se ejecutan las VM |
| La actualización no se instala | Solo funciona desde una copia instalada. Si RouteDock se ejecuta como administrador, acepta el aviso de cierre |

## Atajos

| Tecla | Acción |
|---|---|
| Alt+1 a 8 | Inicio · Estadísticas · Conexiones · Lienzo · Rutinas · Prueba de red · Registro · Configuración |
| Ctrl+S | Aplicar ajustes / guardar en el editor |
| Esc | Cerrar ventanas de confirmación, consentimiento, selector de programa y actualización y los avisos; quitar la selección del registro |
| Ctrl+F | Buscar en las páginas Lienzo, Conexiones, Registro y Configuración |
| Ctrl+C | Copiar las líneas de registro seleccionadas |
| Ctrl+Z / Ctrl+Y | Deshacer / rehacer en el lienzo |
| F2 · Ctrl+D · Supr | Renombrar · duplicar · eliminar |
| Ctrl+0 | Ajustar la vista del lienzo |
| Tab / Mayús+Tab | Control siguiente / anterior (anillo de foco solo con el teclado) |
| Espacio / Intro | Pulsar el control enfocado |

## Línea de comandos y ubicación de los ajustes

- `--background` arranca en la bandeja sin ventana, `--foreground` abre la ventana, `--hidden` es `--background` sin el aviso de inicio, `--logs` abre la página de registro y `--version` muestra la versión.
- Todas las opciones de cada programa (`RouteDock`, `routedock-ctl`, `routedock-ui`, `routedock-update`) están en Configuración → Acerca de → **Línea de comandos**, donde el texto se puede seleccionar y copiar. `--help` muestra lo mismo.
- Los ajustes están en `%APPDATA%\RouteDock` (Windows), `~/Library/Application Support/RouteDock` (macOS) o `~/.config/RouteDock` (Linux). Define la variable de entorno `ROUTEDOCK_HOME` para usar otra carpeta (uso portátil). Los ajustes de la 2.x (la aplicación Python) se leen tal cual. Los ajustes de ProxyDock, el nombre de la aplicación hasta la 4.1.0, se copian en el primer inicio.
- macOS y Linux no tienen regla de cortafuegos ni «Ejecutar como administrador» (TUN pide la contraseña al iniciar). Ambos aún no se han probado lo suficiente en equipos reales.

## Comentarios y contribuciones

- Un error o una idea: [abre una issue](https://github.com/NenkaLab/route-dock/issues).
- Un problema de seguridad: [infórmalo en privado](https://github.com/NenkaLab/route-dock/security/advisories/new), no en una issue. Consulta la [política de seguridad](https://github.com/NenkaLab/route-dock/blob/main/SECURITY.md).
- Difícil de usar con un lector de pantalla, el teclado o texto grande: [cuéntanoslo](https://github.com/NenkaLab/route-dock/issues/new?template=accessibility.yml). Consulta la [declaración de accesibilidad](https://github.com/NenkaLab/route-dock/blob/main/ACCESSIBILITY.md).
- Para corregir o traducir algo tú mismo: la [guía de contribución](https://github.com/NenkaLab/route-dock/blob/main/CONTRIBUTING.md).
