# ProxyDock 기능 정리

ProxyDock 3(Rust + Slint) 기준입니다. 프록시 엔진은 [sing-box](https://github.com/SagerNet/sing-box)이고, 외부에 연
Hysteria2 서버만 공식 Hysteria2 코어를 함께 씁니다. 둘 다 릴리스에 들어 있습니다.

검증 수준 표시: 따로 적지 않은 기능은 자동 테스트나 실제 사용으로 확인한 것입니다. **(미시험)** 은 만들어 두었지만
실제 환경에서 아직 확인하지 않은 것입니다. 플랫폼별 제한은 [README](README.md#limitations)의 Limitations에도 있습니다.

## 목차

1. [기본 구조](#1-기본-구조)
2. [받는 쪽 블록](#2-받는-쪽-블록-inbound)
3. [내보내는 쪽 블록](#3-내보내는-쪽-블록-outbound)
4. [중간 블록](#4-중간-블록)
5. [회선 직결](#5-회선-직결-direct-line)
6. [홈 화면과 앱 전체 스위치](#6-홈-화면과-앱-전체-스위치)
7. [캔버스](#7-캔버스)
8. [프록시 목록과 카드](#8-프록시-목록과-카드)
9. [DNS](#9-dns)
10. [보안과 접근 제어](#10-보안과-접근-제어)
11. [통계·연결 테스트·로그](#11-통계연결-테스트로그)
12. [설정](#12-설정)
13. [트레이와 창](#13-트레이와-창)
14. [가져오기·내보내기](#14-가져오기내보내기)
15. [업데이트와 배포](#15-업데이트와-배포)
16. [플랫폼별 지원](#16-플랫폼별-지원)

---

## 1. 기본 구조

- **카드 = 받는 쪽 블록 하나**: 받는 쪽 블록에서 시작해 중간 블록을 거쳐 내보내는 쪽 블록에 닿는 경로가 하나의
  카드입니다. 카드마다 sing-box 프로세스가 하나씩 돌아서, 한 카드가 죽어도 다른 카드에는 영향이 없습니다.
- **캔버스에서 잇기**: 블록의 출력을 다른 블록의 입력으로 끌어 연결합니다. 블록을 더블클릭하면 편집기가 열립니다.
- **설정 파일**: `%APPDATA%\ProxyDock`(Windows), `~/Library/Application Support/ProxyDock`(macOS),
  `~/.config/ProxyDock`(Linux). 2.x(Python 앱)의 설정을 그대로 읽습니다. 비밀번호·키·구독 주소는 암호화해 저장합니다:
  Windows는 DPAPI, macOS는 로그인 키체인의 키, Linux는 Secret Service(GNOME 키링·KWallet, `secret-tool`)의 키로
  암호화합니다. 키를 둘 곳이 없는 Linux(키링 없는 세션)와 `PROXYDOCK_HOME`에서는 설정 폴더의 `secret.key`(사용자만
  읽기)를 씁니다 — 이때는 `config.json`만 복사해서는 비밀번호가 새지 않는 정도입니다.
- **프로세스 구조**: `proxydock`(트레이 + 코어, GUI 없음)이 카드를 돌리고, 창(`proxydock-ui`)은 열 때만 뜹니다.
  둘은 127.0.0.1 IPC(토큰)로 이야기합니다.

## 2. 받는 쪽 블록 (Inbound)

| 종류 | 설명 |
|---|---|
| SOCKS5 | 인증(아이디/비밀번호) 선택 |
| SOCKS4 / 4a | 인증 없음: 이 PC 안에서만 쓰기를 권장 |
| HTTP | 인증 선택. 카드를 PC의 시스템 프록시로 쓸 수 있음 |
| HTTPS | HTTP 프록시를 TLS로. 인증서 지정 또는 자동 생성 |
| SOCKS5 + HTTP (mixed) | 한 포트에서 SOCKS5와 HTTP를 함께 받음. 인증 선택. PC의 시스템 프록시로 쓸 수 있음 |
| Shadowsocks 서버 | 2022(blake3) 및 AEAD 암호. 다른 기기용 공유 링크 복사 |
| Hysteria2 서버 | Salamander 난독화, Brutal 대역폭 설정. 외부에 열면 공식 Hysteria2 코어 + ProxyDock 인증 서버(차단·IP당 제한) |
| WireGuard 서버 | 서버 키 생성, 기기 추가(키·주소 자동), 기기별 `.conf` 저장·복사 |
| 포트 포워딩 | TCP / UDP / 둘 다, 지정한 주소:포트로 전달 (프록시 설정이 없는 SSH·원격 데스크톱 등) |
| DNS 서버 | 다른 기기(또는 이 PC)용 DNS 서버(UDP·TCP, 기본 포트 53). 이어 둔 DNS 블록의 서버·규칙·레코드로 답하고, 없으면 PC의 DNS로 답함. 차단한 조회도 로그·카운트에 남음 |
| TUN | 모든 앱의 트래픽. 스택 mixed / system / gvisor, strict route, Fake-IP DNS, 프로그램 규칙. 관리자 권한(필요할 때만 UAC / pkexec / macOS 암호) **(실환경 미시험)** |

받는 쪽 공통: 주소·포트, 카드별 설정 덮어쓰기(허용 도메인, 내부망 차단, 시간 제한, DNS 등), 앱 시작 시 실행,
자동 재시작(3·6·12·30·60초 간격으로 재시도), 사이트 이름 알아내기(스니핑: 연결 첫 부분에서 사이트 이름을 읽어 IP로 접속하는 앱에도 도메인 규칙 적용, TUN은 항상). PAC 파일 제공(HTTP·Mixed·SOCKS5 카드, `pac_port`: 실행 중 `http://<주소>:<포트>/proxy.pac`, 내부 주소는 DIRECT, 끝에 DIRECT 없음, 0.0.0.0 카드는 요청받은 주소로 씀, 메뉴 "PAC 파일 주소 복사").

## 3. 내보내는 쪽 블록 (Outbound)

| 종류 | 설명 |
|---|---|
| Direct | 이 PC에서 바로 연결. 출발 주소(source IP) 지정 가능, IP 버전(자동 = 사이트마다 IPv4·IPv6 속도를 재서 빠른 쪽 먼저 / IPv4 먼저 / IPv6 먼저 / IPv4만 / IPv6만) |
| HTTP / HTTPS / SOCKS4 / SOCKS5 프록시 | 상위 프록시. 계정 지정 |
| Shadowsocks | 2022 및 AEAD 암호, 플러그인 obfs(simple-obfs) / v2ray-plugin(websocket) / ShadowTLS(v1·v2·v3, uTLS 지문) |
| Hysteria2 | SNI, 인증서 검증/고정, Salamander, Brutal(업/다운 Mbps), 포트 호핑(범위·간격) |
| Hysteria (v1) | 인증 문자열, 난독화(obfs), 업/다운 Mbps(둘 다 필요), SNI·검증·ALPN(기본 `hysteria`). UDP 프로토콜만(faketcp 제외) |
| WireGuard | 유저스페이스 터널. 키, 주소, peer, allowed IPs, MTU, keepalive. `.conf` 가져오기, 키 생성 |
| VLESS | 보안 none / TLS / REALITY, flow `xtls-rprx-vision`, 전송 tcp / ws / grpc / httpupgrade / http(HTTP/2) / quic, uTLS 지문 |
| VMess | 암호 선택, alterId, TLS, 전송 tcp / ws / grpc / httpupgrade / http / quic |
| Trojan | TLS, 전송 tcp / ws / grpc / httpupgrade / http / quic |
| AnyTLS | 비밀번호, TLS(SNI·검증·uTLS 지문) |
| TUIC | v5, 혼잡 제어 bbr / cubic / new_reno, UDP 릴레이 native / quic |
| SSH | 사용자 + 비밀번호 또는 개인 키(붙여 넣기·파일 경로, 한 줄로 붙여도 줄바꿈 복원), 키 암호, 서버 호스트 키(비우면 확인 안 함). TCP만. Clash `type: ssh` 가져오기 |
| 구독 | 구독 URL 하나 = 블록 하나. 서버를 직접 고르거나(select) 가장 빠른 서버 자동(auto). 주기적 자동 갱신, 제공자가 알려 주는 사용량·만료일 표시, 받을 때 앱 이름(ProxyDock / Clash / v2rayN) |
| 그룹 | 4장 참고 |
| 차단(Block) | 연결을 거부하는 출구. 차단 방식(드롭다운에서 묶음별로): 연결 — 거부(TCP RST, UDP ICMP) / 버리기(응답 없음, TUN에서) / 정상 종료(TCP FIN) / 붙잡아 두기(타르핏, 최대 15분). DNS(TUN 카드, 도메인·geosite 조건만) — 없는 이름(NXDOMAIN) / 널 주소(0.0.0.0, ::). TLS — TLS 경고(종류 선택) / 자체 인증서(이름별 자체 서명, 인증서 오류). HTTP — 상태 코드(403·404·410·451·503) / 빈 페이지(200). HTTPS에 HTTP 방식이면 TLS 경고 '접근 거부', UDP는 거부(타르핏은 버림) |

내보내는 쪽 공통 기능:

- **경유(via)**: 출구의 연결이 다른 출구를 거쳐 나감(체인, 예: 사내 프록시 → Hysteria2). 체인 위에서도 UDP가
  됩니다. 이중 VPN(WireGuard 안의 WireGuard)도 됩니다.
- **네트워크 인터페이스**: 특정 네트워크 카드(Tailscale, WireGuard, VPN 앱, Wi-Fi 등)로 내보냄(PC의 라우팅은
  그대로). 또는 **회선 직결 VM**(5장)으로 내보냄.
- **SNI 서버에서 감지**: 서버 인증서를 읽어 SNI를 채우고 SHA-256 지문을 보여 줌(TCP TLS와 QUIC 모두).
- **TLS 핸드셰이크 나누기·ECH**: 첫 TLS 메시지를 TCP 조각 / TLS 레코드 / 둘 다로 나누거나(QUIC 제외), ECH로 사이트 이름을 숨김(설정이 없으면 DNS HTTPS 레코드에서 찾음, REALITY 제외). 공유 링크 `ech=`·Clash `ech-opts`도 읽음.
- **멀티플렉스**(SS·Trojan·VMess·VLESS, Vision과 함께 불가): h2mux/smux/yamux, 최대 연결 수, 패딩, TCP Brutal 업/다운 Mbps(둘 다 필요). ProxyDock SS 서버 카드 "멀티플렉스 받기"(`mux_accept`). Clash `smux` 가져오기.
- **연결 확인**: 저장하지 않은 지금 설정으로 이 출구를 거쳐 HTTPS 사이트에 접속해 봄.
- **지연 시간 측정**: 캔버스에 지연 시간 배지 표시(선택한 블록 또는 전체).
- **속도 측정 (다운로드·업로드)**: 출구 블록 메뉴에서. 임시 카드로 응답 시간 5번(최소·평균·흔들림, TLS 연결 뒤 요청에서 첫 바이트까지), 다운로드 최대 10초·100MB(평균, 0.5초 구간 최고), 업로드(1MB로 속도를 본 뒤 6초 분량, 1~25MB, POST). 결과는 창(`show_text`)으로, 배지는 `↓ 85 ↑ 20 Mbps`. 업로드만 실패하면 다운로드 결과는 그대로. 한 번에 하나. 주소는 설정 "속도 측정 주소"·"업로드 측정 주소"(`speed_test_url`·`speed_test_upload_url`, 비우면 Cloudflare `__down?bytes=99999999`·`__up`. 100,000,000바이트 이상은 Cloudflare가 403). `core/src/probe.rs` `speed_parts`
- **출구 IP·DNS 확인**: 출구 블록 메뉴. 임시 카드로 bash.ws에 접속해 사이트가 보는 주소(나라·ASN)와, 테스트 이름 4개를 조회한 DNS 서버 목록을 대화상자로. DNS가 다른 나라면 경고.
- **출구 감시**(설정, 기본 끔): N분마다 실행 중인 카드가 쓰는 출구만 조용히 지연 측정, 2번 연속 실패 시 트레이 알림·로그, 다시 응답하면 알림. 켜는 순간 바로 한 번 측정.

## 4. 중간 블록

- **Router**: 규칙마다 출력이 따로 있는 라우터. 규칙에 맞지 않으면 기본 출구로 갑니다.
  - 조건: 도메인(하위 포함 / 정확히 / 키워드), IP·대역, 내부망, 목적지 포트, 프로그램 이름, 클라이언트 IP·대역(LAN 기기별), 보낸 카드(Router를 함께 쓰는 카드 중 일부만), GeoIP 국가,
    Geosite 분류. 조건끼리 AND로 묶을 수 있음
  - 보낼 곳: 내보내는 쪽 블록, 차단, 다른 Router
  - 편집기: 간편(조건마다 한 줄, 프로그램 선택기, 템플릿: 광고·추적기 → 차단, 로컬 네트워크 → Direct, 한 나라
    사이트 등) / 고급(전체 항목)
  - GeoIP·Geosite 규칙 파일은 ProxyDock이 직접 받아 하루마다 갱신하고(오래 켜 둔 카드도 재시작 없이 새 규칙으로), 받지 못하면 이전 사본을 씀
- **IF**: 조건 하나로 then / else. **수동 스위치 모드**에서는 조건 없이 켜면 then, 끄면 else로 보냅니다(킬 스위치
  등). 블록, 목록 카드, 트레이에서 켜고 끕니다.
- **그룹**: 여러 출구를 하나처럼 씀
  - auto: 가장 빠른 멤버(urltest, 허용 오차 지정)
  - failover: 순서대로 첫 번째로 살아 있는 멤버
  - select: 직접 고른 멤버(캔버스·목록·트레이에서 전환)
  - 부하 분산은 없음(sing-box에 해당 기능 없음)
- **DNS 블록**: 카드 바로 뒤에 두는 통과 블록(카드 → DNS → 라우터·출구, 레인마다 카드 하나). 지나가는 카드는 자기 DNS
  설정 대신 이 블록으로 이름을 찾고, 트래픽은 그대로 지나감. 라우터·출구 뒤에 두면 효과 없음(블록에 표시). 편집기에서:
  - 서버: UDP·TCP·DoT·DoH·DoQ·PC의 DNS(`local`), 서버마다 거쳐 갈 출구 블록(예: 회사 DNS는 회사 VPN으로), 기본 서버,
    모든 서버 동시 질의(race), 주소 종류(IPv4만·IPv6만·우선)
  - 규칙(위에서부터): 도메인·접미사·키워드·Geosite → 다른 서버에 묻기 / 없는 이름(NXDOMAIN) / 널 주소(0.0.0.0)
  - 레코드: hosts 파일처럼 A·AAAA·CNAME·TXT 고정 답, `*.이름`은 그 아래 이름 전부. 주소가 한 종류만 있으면 다른 종류는 빈 답
  - 레코드 이름과 차단 규칙의 이름은 출구와 상관없이(터널로 나가도) 먼저 해석되므로 레코드 주소로 연결되고 차단 이름은 연결 실패.
    Direct 출구는 블록의 규칙으로 해석. TUN 카드는 앱의 DNS 질의 자체에 답함
- **패스스루와 무선 연결 쌍**: 선 정리용. 패스스루는 블록을 넣을 수 없는 전용 상자로, 펼치면 레인마다 이름 칩(더블클릭으로
  이름 변경)과 안쪽 배선 편집, 위쪽 버튼으로 레인 추가(편집기에서 레인 순서 변경·삭제). 접으면 작은 블록이 되지만 안쪽 배선은 계속 보입니다. 무선 쌍은
  떨어진 두 블록을 선 없이 잇습니다(쌍 번호 표시).

## 5. 회선 직결 (Direct line)

PC 전체 네트워크를 잡고 있는 VPN·TUN·다른 앱을, 그 앱의 스플릿 터널링 없이 건너뛰고 **고른 블록만 실제 네트워크
카드로 바로** 내보냅니다.

- **쓰는 법**: 설정 → 회선 직결에서 이름을 붙여 VM을 만들고(여러 개 가능), 블록의 네트워크 인터페이스에서
  "회선 직결 (이름)"을 고릅니다. 편집기에는 실제 IP가 드러난다는 ⚠ 경고가 붙습니다.
- **VM마다 정하는 것**: 네트워크 카드(유선 / Wi-Fi), 메모리(200 ~ 2048 MB. 많으면 동시 연결이 많을 때 더
  안정적이지만 속도는 같음), 주소(DHCP 또는 고정 주소·게이트웨이·DNS).
- **동의 창**: VM을 처음 만들 때와 네트워크 카드를 바꿀 때 경고를 보여 줍니다. 체크박스로 책임에 동의해야
  [만들기]가 눌리고, 동의 시각과 카드를 기록합니다.
- **VM 켜기 스위치(VM마다)**: 켜면 VM이 바로 켜져 카드가 쓸 수 있고, 끄면 VM과 그 VM을 쓰는 카드가 멈춥니다.
  꺼진 VM은 카드가 쓸 수 없습니다.
- **VM 계속 켜 두기**: 끄면 마지막으로 쓰던 카드가 멈출 때 VM도 꺼집니다. 켜면 VM이 계속 돌고, 앱 시작 때 켜 둔
  VM도 시작합니다.
- **상태와 자동 복구(VM마다)**: 감시가 VM을 주기적으로 확인해 상태(정상 / 불안정 / 네트워크 카드 연결 없음 / 공유기에서
  주소 못 받음 / 게이트웨이 응답 없음 / VM 응답 없음 등), 가동 시간, 최근 연결 실패, 복구 횟수를 보여 줍니다. "자동
  복구"를 켜면 인터넷에 닿지 않을 때 주소를 다시 요청하고, 그래도 안 되면 VM을 재시작합니다(1시간에 최대 3번, 카드는 계속
  실행). [지금 확인]으로 바로 검사합니다.
- **최대 속도(Windows)**: VM 네트워크 카드의 속도 제한(이 VM을 쓰는 카드 전체에 함께). 바로 적용됩니다.
- **구조**: 관리자 도우미가 실행당 한 번 권한을 받아 VM(또는 네임스페이스)을 만들고, 127.0.0.1 포트로 이어 줍니다.
  카드의 sing-box는 그 포트에 SOCKS5(UDP over TCP)로 붙습니다. VM 안 SOCKS5에는 시작할 때마다 바뀌는 무작위
  계정이 걸려 있어서 PC의 다른 프로그램은 이 길을 쓸 수 없습니다.
- **플랫폼별**:
  - Windows: Hyper-V(Pro / Enterprise / Education) 브리지 스위치에 붙은 초소형 Linux VM. 시작할 때마다 새
    차등 디스크를 쓰고 이미지는 바뀌지 않습니다. Mullvad 킬스위치가 켜진 상태에서 ISP IP로 나가는 것을 확인했습니다.
  - Linux: VM 없이 네트워크 네임스페이스와 macvlan(Wi-Fi는 ipvlan). `ip`(iproute2)와 pkexec 필요.
    **(컨테이너에서만 시험)**
  - macOS(Apple Silicon): Virtualization.framework VM과 root vmnet 브리지. **(미시험: 코드와 타입 검사만)**
- **VM 이미지**: 설치기에 넣지 않고, 처음 VM을 만들 때 그 버전의 릴리스에서 받아 SHA256SUMS로 검증합니다.

## 6. 홈 화면과 앱 전체 스위치

창을 열면 처음 나오는 페이지입니다.

- **앱 전체 스위치(킬 스위치)**: 끄면 켜져 있는 모든 카드가 포트는 연 채 모든 연결을 거부하고 이미 열린 연결도
  끊습니다. 꺼진 동안 켠 카드도 거부 상태로 시작합니다. 각 카드의 켜짐/꺼짐 설정은 바뀌지 않으며, 다시 켜면 재시작
  없이 바로 통과합니다. 상태는 기억되어 앱을 다시 시작해도 유지됩니다. 트레이 메뉴에도 같은 스위치가 있고, 꺼져
  있으면 트레이 툴팁에 표시됩니다.
- **스위치가 보내는 곳**: 홈의 IF 스위치마다 아래에 지금 트래픽이 가는 블록을 표시("현재 출구: Direct Link"). 켜짐이면
  then, 꺼짐이면 else 쪽을 따라 패스스루·다른 스위치를 지금 상태대로 지나가며, 이어진 곳이 없으면 "연결 안 됨".
  Router는 규칙에 따라 출구가 달라서 Router 이름까지만 표시
- **상태 요약**: 실행 중인 카드 수 / 전체 카드 수와 오류 수(누르면 프록시 페이지)
- **실시간 트래픽**: 다운로드·업로드 속도와 누적량(누르면 통계 페이지)
- **회선 직결 VM**: VM마다 상태와 켜기 스위치. VM이 없으면 만들기 버튼

## 7. 캔버스

- 블록 추가(종류별 메뉴), 끌어서 잇기, 블록 이동, 휠로 확대/축소, Shift+휠 또는 가로 제스처로 이동
- **연결선 다루기**: 입력 핀을 누르면 그 선을 집어 옮기고, **선 자체를 잡고 끌면 그 선만** 다른 핀으로 옮깁니다
  (한 핀에 선이 여러 개여도 됨). 잡은 곳에서 가까운 쪽 끝이 움직여서, 출력 쪽 가까이를 잡으면 다른 출력으로 옮길 수 있습니다.
  빈 곳에 놓으면 끊기고, 클릭만 하면 선택됩니다.
- **실행 취소 / 다시 실행**(Ctrl+Z / Ctrl+Y·Ctrl+Shift+Z), 이름 바꾸기(F2), 복제(Ctrl+D), 삭제(Delete),
  모든 연결 끊기, 맞추기
- **화살표 키 이동**: ← → 연결을 따라 이전/다음 블록, ↑ ↓ 위/아래 블록(갈래가 여럿이면 다른 갈래)
- **블록 묶기(그룹화)**: 여러 블록을 묶어 색과 이름을 붙이고, 접으면 대리 블록 하나로 보임(펼치기 버튼, 더블클릭)
  - 입력/출력 포트: 그룹 머리글의 "입력 포트 추가 / 출력 포트 추가". 이름 수정(더블클릭), 빈 포트 가능. 포트는 레인 하나짜리
    패스스루라 실행 비용 없음. 묶을 때 그룹 경계를 넘는 선마다 포트가 자동으로 생기고, 접으면 포트가 순서대로 양옆에 정리됨
  - 그룹을 풀면 포트는 없어지고, 포트를 지나던 선은 그대로 이어짐
  - 그룹 삭제: 그룹만 고른 채 Delete 키·도구 모음 삭제, 그룹 머리글의 삭제 버튼, 그룹 메뉴의 삭제로 안의 블록·포트와 함께
    지움(확인 창을 거침)
- **그룹 메뉴와 설정**: 그룹 상자나 접힌 그룹을 우클릭하면 이름 변경·색·접기/펼치기·설정·그룹 풀기. 설정에서 이름과 포트 순서(위/아래, 삭제)
- **그룹 상자 유리 처리**: 상자 바탕이 캔버스 색에 그룹 색을 조금 섞은 반투명 유리라, 뒤의 격자와 선은 흐리게만 비침
- **차단 흐름 표시**: Block으로 가는 선에도 차단된 연결(DNS로 막은 조회 포함)마다 펄스가 지나감
- **포트 선 색**: Router 출력처럼 패스스루 레인과 그룹 포트도 나가는 선 색을 정할 수 있음(칩 안의 색 점)
- **겹친 블록 순서**: 선택한 블록이 맨 위로. 그룹 안 블록이나 그룹을 선택하면 그 그룹 전체가 맨 위로, 그룹 안에서도 선택한 블록이 위로
- **색**: 블록 색(우클릭 → 블록 색, 여러 블록 한 번에), 그룹 색, 선 색(라우터·IF 출력마다 다른 색, 패스스루·무선은 들어온 색을 섞음), 색 선택기(P3·oklch)
- **블록 정보**: 블록 안에 정보 줄, 포트 이름, 칩(실행 / 앱 시작 시 / 자동 재시작 체크), 지연 시간 배지
- **트래픽 보기**: 선마다 초당 전송량에 따라 굵기가 바뀌고, 트래픽이 있는 선에는 점이 흐름(20fps, 화면에 보일 때만)
- **경로 강조**: 로그에서 연결 한 줄을 누르면 그 연결이 지난 경로를 캔버스에 강조
- 오른쪽 클릭 메뉴: 편집, 이름, 복제, 삭제, 클라이언트 주소/링크 복사·QR 코드, PC 프록시로 사용, 그룹 멤버 선택, IF 스위치 등
- **스니펫**: 선택 블록 → 더 보기 "스니펫으로 저장"(`snippets::take`, 바깥 연결 끊고 비밀값 비움, snippets.json). 빈 캔버스 메뉴 "스니펫"으로 넣기(새 id·이름·포트, 내부 연결 유지)·삭제.
- **규칙 시험기**: 빈 캔버스 메뉴·더 보기 "규칙 시험" → 캔버스 오른쪽 아래 패널. 카드·사이트/주소·포트·프로그램·클라이언트 주소로 `ruletest::test`(컴파일된 routes를 sing-box 순서로: 목적지 조건 OR, 포트·출발지·프로그램 AND). 결과 문구 + `view.paths`로 경로 강조. GeoIP/GeoSite는 확인 못 함으로 표시.
- **스케줄**: 블록의 `schedule` {days: all|weekdays|weekend, on/off "HH:MM" 또는 slots "HH:MM 멤버, …"}. 카드 시작/정지, IF 스위치 켜기/끄기, 직접 선택 그룹 멤버. `schedule::due`를 컨트롤러 틱에서 분 단위로(놓친 분은 최대 2시간까지 따라잡음). 로컬 시각은 `log::local_clock`(Windows 외에는 UTC).
- **명령줄 제어**: `proxydock-ctl`(새 콘솔 바이너리). 코어가 설정 옆 `ctl.json`(port·token·pid, 종료 시 삭제)을 남기고, ctl은 `{"cmd":"hello","ctl":true}` 후 `{"cmd":"ctl","args":[…]}` → `{"ev":"ctl","ok","text"}`. status / start|stop|restart <카드|all> / switch <이름> on|off|toggle / group <이름> <멤버> / on|off. 종료 코드 0·1·3.
- **다른 기기용 구독**: 설정 `sub_serve`·`sub_serve_port`(8891)·`sub_serve_secret`(처음 켤 때 생성)·`sub_serve_host`(기본 0.0.0.0, 테스트는 127.0.0.1). `core/src/subserve.rs` 서버가 `/<secret>`에 실행 중인 공유 가능 카드 링크(base64), `/<secret>/clash`에 Clash YAML. 상태·그래프 변경 때 내용 갱신.
- **기간별 사용량·월 한도**: `core/src/usage.rs`가 카드·출구(`exit:<id>`)·전체("")의 분(1시간)·시간(31일)·날짜(400일) 버킷을 `usage.json`에 매분 저장. 통계 페이지 기간 버튼(실시간/1시간/하루/한 달)은 `usage_series` 명령으로 받음. 카드 `limit_gb`·`limit_action`(notify/stop), 달마다 한 번 알림(`notified`).
- **실시간 연결 페이지**(page 11, Alt+5, 이후 단축키 하나씩 밀림): `Engine::connections()`(poll이 채우는 live 맵 + 초당 속도, 경로 태그·processPath·rule), `close_connections`(Clash API DELETE). 창은 통계 이벤트마다 `connections` 명령, 필터는 창에서.
- **규칙 목록**: 라우터 조건 `rule_list`(URL·절대 경로). `rulesets::needed`가 ("list", 원본)을 내고 `ensure_in`이 `list-<fnv64>.srs|json`으로 저장(텍스트는 `convert_list`: hosts·AdGuard `||x^`·Clash payload·한 줄 하나). JSON은 compile에서 format source. DNS 규칙에서는 판단 불가 조건.
- **캔버스 메모·검색·미니맵**: 그래프 `notes`([{id,x,y,text}], `graph::clean_note`), 명령 `add` what=note / `note` op=move|text|delete(이동·글은 저장만). 검색 Ctrl+F(`canvas_search`, 제목·줄 단어 모두), 미니맵은 노드 에디터 내장 Minimap(오른쪽 위, 설정 `canvas_minimap`, 0.5초마다 갱신, 접힌 그룹은 대리 블록 하나로).
- **첫 실행 안내**: hello의 `welcome`(설정 `welcome_done`이 false이고 inbounds·outbounds·routers가 비었을 때). 고르면 `welcome_done` 명령 + template 0 / link(클립보드) / outbound subscription.
- **프로필**: `core/src/profiles.rs`(`profiles/<slug>-<hash>.json` = {name, graph}), 설정 `profile`(지금 이름). 명령 profile_save/load/delete, 전환 때 떠나는 보드를 자기 프로필에 먼저 저장, autostart 카드 시작. ctl `profile [<이름>]`, 캔버스 제목에 이름.
- **루틴**: 별도 페이지(page 12, Alt+8). 설정 `routines`(JSON 목록, `core/src/routines.rs`): 루틴마다 id·이름·켜짐·`fallback`(그 밖의 모든 네트워크)·`when`(그룹: `all` AND/OR + 조건 목록, 조건은 `not` 가능, 종류 wired / wifi(이름, 비면 아무 Wi-Fi) / network / range / gateway(주소 또는 CIDR) / offline / time(HH:MM~HH:MM, 자정 넘김) / days(비트, 월=bit0) / routine(다른 루틴 활성) / group(중첩))·`then`·`otherwise`(동작: profile / switch / power / card(id, start) / member(group, member) / notify / run(다른 루틴의 then)). 평가(`evaluate`): 꺼진 루틴·순환 참조·없는 루틴·fallback 참조는 비활성, 참조 순서대로 계산, 마지막에 fallback. 실행(`changes`/`plan`): 꺼지는 루틴의 otherwise 먼저, 켜지는 루틴의 then 다음(첫 감지 땐 then만), 끈 루틴은 otherwise 없이 종료, run은 펼쳐서 실행(같은 루틴 한 번), 프로필은 한 번에 첫 번째만. 3.12 `network_rules` 텍스트는 `config::validate_global`이 한 번 옮기고(`routines_moved`), 텍스트는 3.12용으로 남김. 감지(`core/src/netwatch.rs` `NetState`): 연결마다 kind(유선/Wi-Fi/기타)·SSID·네트워크 이름·IP·게이트웨이, TUN·가상 어댑터 제외(기타는 게이트웨이 있을 때만). Windows GetAdaptersAddresses + GetIfEntry2(하드웨어 여부) + netsh SSID + Get-NetConnectionProfile(어댑터 구성이 바뀔 때만), macOS getifaddrs + networksetup 하드웨어 포트 + ipconfig getoption router / getsummary SSID, Linux getifaddrs + /sys/class/net + /proc/net/route + iw / iwgetid / nmcli. 컨트롤러: 20초마다 감지, 바뀌면 `run_routines`, 시간 조건이 있으면 매 분(`routines_clock`), 저장(`routines_save` {routines} 또는 옛 {text}) 즉시 재평가. settings에 `routines`·`routines_active`·`routines_problems`·`routine_targets`(카드·수동 선택 그룹)·`network_links`·`network_gateway`. 창: 조건은 평탄화한 행(그룹 머리/조건/그룹 끝, path "2.0")으로 그림, 묶음은 2단계까지, 아님 토글, 이 네트워크(Wi-Fi 이름 / 이름 / /24 / 게이트웨이), 이름 입력, 위/아래, 실행 중 테두리·배지, 좁으면 아이콘만. 로컬 시각: Windows GetLocalTime, Unix localtime_r(일정도 같이).
- **설정 통째 가져오기**: `core/src/fullimport.rs`. Clash YAML(proxies는 clash.rs, proxy-groups → 그룹(중첩 그룹은 서버로 펼침, select/url-test/fallback), rule-providers → rule_list, rules → Router 하나(인접한 같은 대상·같은 종류 규칙은 합침), MATCH → 기본, mixed-port → 멈춘 Mixed 카드), sing-box JSON(서버는 Clash 형식으로 바꿔 같은 파서, selector/urltest, route.rules/rule_set/final). 삽입은 snippets::insert(새 id·빈 포트·안 겹치는 이름). 캔버스 메뉴(파일 열기)와 `proxydock-ctl import <파일>`.
- **서버 받는 쪽**: 받는 쪽 타입 vless/vmess/trojan/tuic/anytls. 키 `srv_uuid`, `srv_password`, `srv_security`(tls/reality/none, vmess는 reality 없음), `srv_flow`, `reality_private_key/public_key/short_id/handshake`. `config::inbound_uses_cert`로 인증서 여부(manager·probe·form·checks 공용), `checks::server_errors`, `links::server_link`(공유 링크, 자체 서명이면 insecure), subserve Clash 항목, `wg::reality_keypair`·`uuid4`. e2e `server_cards_through_their_links`(실제 sing-box, 링크로 만든 클라이언트로 6종 통과, REALITY는 로컬 HTTPS 카드의 핸드셰이크를 빌림).
- **웹 대시보드**: `core/src/webui.rs`(작은 HTTP 서버, `/<secret>/` 페이지·`/state` JSON·`/do` POST {"args"}, 허용 명령 start/stop/restart/switch/group/on/off/profile만). 설정 `web_ui`, `web_ui_port`(8892), `web_ui_secret`(처음 켤 때 생성), `web_ui_port_auto`(자동 포트: 지금 포트가 사용 중이거나 카드가 쓰면 카드가 쓰지 않는 빈 포트를 골라 저장, 끄면 손으로 정한 포트를 예약해 그 포트를 쓰는 카드가 있으면 설정 저장을 거절), `web_ui_host`(받을 주소, 설정 화면에서 입력·"모든 네트워크"/"이 PC만" 버튼, 기본 0.0.0.0. 바꾸면 서버를 다시 열고, 주소 표시는 0.0.0.0이면 LAN IP, 아니면 그 주소). 컨트롤러 `apply_webui`(버튼은 `ctl()`을 그대로 실행), `update_webui`(매초 상태). 페이지는 바뀔 때만 다시 그리고 드롭다운이 열려 있으면 건너뜀. 설정에 주소 복사·QR. IPC `web_dashboard_controls_cards`, 브라우저 창(모바일 크기)에서 스위치·그룹·시작/중지 확인.
- **M3 토큰**: `app.slint`의 `Type`(label/body/title/headline 크기, 앱 배율 적용), `Shape`(extra-small~extra-large-increased), `Motion`(spatial/effects 시간, emphasized 곡선). 대화상자는 페이드 + 92%에서 커지며 나타나고, 이름 바꾸기 창은 페이드 인·아웃, SpinBox −/+는 둥근 32px 버튼.

## 8. 프록시 목록과 카드

- 섹션별 카드 목록(받는 쪽, 내보내는 쪽, Router 등), 템플릿으로 새 카드 만들기, ⋯ 메뉴
- 카드마다 실행/정지, 상태(실행 중 / 시작 중 / 오류와 이유), 요약(예: `SOCKS5 127.0.0.1:1080 → Direct`), 트래픽
- 블록 편집기: 받는 쪽·내보내는 쪽·Router·IF·그룹·패스스루 편집, 로컬 설정(카드별 덮어쓰기), 키 생성,
  WireGuard 기기 관리, 공유 링크 붙여넣기, 파일 찾아보기, 경고 표시
- **PC 블록(시스템 프록시)**: HTTP 카드를 Windows 시스템 프록시로 씁니다. 원래 설정을 백업했다가 끄거나
  종료·비정상 종료 뒤에 되돌립니다(macOS networksetup, Linux GNOME / KDE도 지원).

## 9. DNS

- 전역 및 카드별 DNS 서버: PC의 DNS, 일반(UDP), TCP, DoT(`tls://`), DoH(`https://`), DoQ(`quic://`), HTTP/3(`h3://`)
- 서버 여러 개를 동시에 물어보고 먼저 온 답을 사용(race, 최대 5개)
- "DNS도 내보내는 쪽으로": DNS 질의도 카드의 출구를 거쳐 보냄
- TUN 카드의 Fake-IP DNS
- DNS 블록(4장)과 DNS 서버 카드(2장): 카드별 서버·규칙·레코드, 다른 기기용 DNS 서버
- 터널·상위 프록시는 도메인을 원격에서 해석합니다. ProxyDock이 직접 해석하는 곳은 Direct, IP·GeoIP 규칙,
  TUN입니다.

## 10. 보안과 접근 제어

- **허용 도메인 목록**(기본 `*` = 모두), **내부망 차단**(사설 IP·localhost 등)
- **자기 포트 차단**: 카드가 자기 포트로 다시 연결하는 무한 루프를 막음
- **인증 실패 차단**: 실패를 기록하고, 반복되는 IP를 일정 시간 차단(전역 차단 목록), IP당 연결 수 제한
- **유휴 시간 제한**: 지정 시간 동안 데이터가 오가지 않는 TCP 연결을 끊음
- **인증서 고정**(pin SHA-256, sing-box 1.15부터. 1.14에서는 카드를 실행하지 않고 이유를 표시하며, 경로를 따로 정하지 않았고
  "최신 sing-box 사용(실험적)"이 꺼져 있으면 그 설정을 켜라고 안내. TUN 카드는 관리자 도우미가 번들 sing-box만 쓰므로 해당 없음)
- **Windows 방화벽**: 다른 PC에서 ProxyDock(앱, sing-box, Hysteria)으로 들어오는 연결을 막는 규칙 켜기/끄기(UAC)
- 외부에 연 인증 없는 프록시는 로그에 경고(열린 프록시)
- 엔진 설정 파일은 실행 중에만 존재하며 권한을 좁혀 씀

## 11. 통계·연결 테스트·로그

- **통계**: 타일 6개(활성 TCP·UDP, 전체 연결, 다운로드, 업로드, 차단/실패), 최근 60초 그래프(합계 / 프록시별 /
  출구별). 눈금마다 속도 값, 마우스를 올리면 그 초의 줄별 값. 그래프 우클릭: 값 복사(초별 표, 탭 구분), 업데이트
  속도(1·2·5초, 일시 정지), 그래프 지우기
- **연결 테스트**: 기본 사이트 21개 + 사용자 사이트(최대 30개)를 6개씩 동시에 시험. 단계별 워터폴(TCP, TLS, 첫
  바이트), 정렬, 가로·세로 스크롤. 요청 방식 선택(설정 `test_method`에 저장): 자동(기본, HEAD를 보내고 405·501이면 GET으로
  한 번 더), HEAD, GET, OPTIONS, 셋 다 차례로("HEAD 405 · GET 202 · OPTIONS 400"). 읽기만 하는 방식만 제공. 결과마다 툴팁으로 설명
- **로그**: 레벨별 색, 필터(카드·레벨), 검색, 복사, 지우기. 줄 선택(클릭, Shift·Ctrl+클릭, 끌기, ↑↓·Shift,
  Home/End, Ctrl+A) 후 Ctrl+C·[복사]·우클릭 [복사]로 선택한 줄만 복사(선택이 없으면 보이는 줄 전체), Esc로 선택 해제.
  연결 줄의 우클릭 [캔버스에서 경로 보기]로 그 연결이 지난 선을 캔버스에 표시. 연결 시작/종료 기록(종료 시 바이트·시간), 차단 이유
  설명(허용 목록 밖, 내부망, 차단 IP, 자기 포트, 라우터 규칙, ProxyDock 꺼짐). 이름의 모든 주소로 연결이 실패한 긴 줄은
  "1.0.0.1:81 외 3개 주소: 네트워크 연결 불가 ×2, 연결 시간 초과 ×2"처럼 한 줄로 줄임(모양이 다르면 원문 그대로)
- **파일로 저장**: 2MB마다 새 파일, 백업 3개
- **이벤트 로그(항상 켜짐)**: 오류·경고·설정·정보 줄만(연결 줄 제외) 하루 한 파일 `events-YYYY-MM-DD.log`로 7일 보관(하루
  최대 8MB). 카드가 멈추거나 다시 시작한 이유, 자동 재시작, 회선 직결 VM 상태 변화가 남습니다.
- **저장 로그의 주소 가리기**: 켜면 저장 파일에는 공인 IP 앞부분(203.0.x.x)과 사이트 이름 대신 짧은 코드(#3fa2c1.com)만
  남습니다(같은 사이트는 같은 코드). 로그 화면에는 그대로 보입니다. 설정에 저장된 로그 크기와 [로그 파일 삭제]가 있습니다.

## 12. 설정

| 분류 | 항목 |
|---|---|
| 프록시 기본값 | 그룹으로 나눔: 프록시 기본값(허용 도메인, 내부망 차단, 시간 제한, 연결 기록, 종료 기록) · DNS(DNS 서버, DNS도 내보내는 쪽으로) · 속도 측정·출구 감시 · 다른 기기용 구독 · 웹 대시보드(사용, 포트+자동, 받을 주소, 주소) |
| 시작 | 로그인 시 시작, 시작 알림 숨기기, 관리자 권한으로 실행(Windows) |
| 단축키 | 전역 단축키(트레이 프로세스가 `global-hotkey`로 등록): ProxyDock 켜기/끄기, IF 스위치 하나 전환, 직접 선택 그룹의 다음 멤버. 바로 저장·재등록, 등록 실패는 설정 화면(빨간 글씨)과 로그. Linux는 X11만 |
| Windows 방화벽 | 외부 접근 차단 켜기/끄기 |
| 업데이트 | 시작할 때 업데이트 확인(하루 한 번, 앱 버전만 보냄) |
| 화면 | 언어(8개), 테마(시스템 / 밝게 / 어둡게), 테마 색(앱 기본 / 시스템 강조색 / 프리셋 / 사용자 지정), 앱 배율, 글자 크기 |
| 글꼴 | UI 글꼴, 로그 글꼴 |
| 프록시 엔진 | 번들 sing-box 정보, 최신 sing-box 사용(실험적, 백그라운드 다운로드) |
| 로그 | 로그 글자 크기, 파일로 저장, 저장 로그의 주소 가리기, 저장된 로그 크기·삭제, 로그 폴더 열기 |
| 회선 직결 | VM 추가, VM별 켜기·네트워크 카드·메모리·주소·최대 속도·자동 복구·상태, 만들기/다시 적용/삭제, VM 계속 켜 두기 |
| 백업 | 모든 블록·카드·설정을 파일 하나로 저장(비밀번호 평문 — 다른 PC용), 백업에서 복원(확인 후, 실행 취소 가능) |
| ProxyDock | 사용 방법(도움말), 정보(엔진 버전), 라이선스 |

설정 화면은 바꾼 항목이 있을 때만 아래에 적용 바가 뜹니다(취소하면 되돌림).

## 13. 트레이와 창

- **트레이 상태창**(Windows, 아이콘 왼쪽 클릭): 아이콘 옆에 뜨는 작은 창입니다. ProxyDock 켜짐/꺼짐 스위치(켜지면
  초록, 꺼지면 빨강), 실행 중인 프록시 수와 오류, 지금 속도(↓/↑), TCP/UDP 연결 수, 최근 60초 그래프가 있고, [스위치]
  탭에서 IF 스위치를 켜고 끄며 [그룹] 탭에서 직접 고르는 그룹의 멤버를 바꿉니다. 설정 버튼과 [ProxyDock 열기]로
  창을 엽니다. 다른 곳을 누르거나 Esc를 누르면 닫히고, 아이콘을 다시 눌러도 닫힙니다. 더블클릭하면 바로 창이 열립니다.
- **트레이 메뉴**(오른쪽 클릭): 창 열기/닫기, 로그, ProxyDock 켜짐/꺼짐, 카드 목록(눌러서 실행/정지), 모두 정지, IF 스위치,
  그룹 멤버 선택, PC 프록시 끄기, 로그인 시 시작, 시작 알림 숨기기, 재시작, 종료
- **알림**: 창이 열려 있으면 창 안 토스트, 아니면 트레이 풍선(Linux는 `notify-send`)
- **창**: Windows 11 한 줄 제목 표시줄, 좁은 창에서는 버튼이 아이콘만, 창 위치 기억, 마우스 뒤로/앞으로 버튼으로
  페이지 이동(Windows), X로 종료 여부 설정, 두 번째 실행 시 기존 창 표시
- **키보드·접근성**: Tab으로 모든 버튼·스위치·콤보·입력 칸·카드·목록 행 이동(키보드일 때만 포커스 링), 컨트롤이 쓰지 않는
  화살표도 Tab처럼 이동, Space/Enter 실행, 콤보·숫자 칸 ↑/↓(열린 콤보는 ↑/↓로 옮겨 Enter로 선택), Alt+1~9·Ctrl+1~9
  페이지 전환(설정 미적용 시 적용 바가 흔들리며 빨갛게 표시되고 이동 안 함), Esc로 대화상자·토스트 닫기, Ctrl+S(적용·저장), 로그 Ctrl+F, 캔버스 Ctrl+0(맞추기). 화면 읽기 프로그램용 역할·이름,
  아이콘 버튼 툴팁, 비밀 칸 보기/숨기기, 성공·경고 색은 밝게/어둡게 모두 대비 4.5:1 이상
- **명령줄**: `--hidden`(창 없이 시작), `--logs`(로그 페이지로), `--version`, `PROXYDOCK_HOME`(설정 폴더 지정,
  포터블)

## 14. 가져오기·내보내기

- **공유 링크**: `ss://`(SIP002·옛 base64, plugin 포함), `vless://`, `vmess://`, `trojan://`, `anytls://`, `tuic://`,
  `hysteria2://`·`hy2://`(Salamander·포트 호핑 포함), `hysteria://`(v1), `socks://`·`socks5://`, `http://`·`https://`(포트가 있고 경로가 없는
  주소만 — 웹 페이지 주소는 프록시로 읽지 않음). 클립보드에서 블록 추가, 편집기에 붙여넣기, 서버 카드의 링크 복사
- **구독**: 공유 링크 목록(평문 / base64), Clash YAML(`proxies:`의 ss(obfs·v2ray-plugin·shadow-tls 포함), vmess, vless+REALITY,
  trojan, anytls, hysteria2, hysteria(v1), tuic, socks5, http, wireguard. 전송 ws·grpc·h2·httpupgrade). 지원하지 않는 항목은 건너뜀. 비밀 정보는 암호화해 저장해서 오프라인에서도 시작 가능
- **WireGuard**: `.conf` 가져오기(첫 peer), 서버 카드에서 기기별 `.conf` 저장·복사·QR 코드
- **클라이언트 주소/링크 복사**: 받는 쪽 카드의 접속 주소 또는 공유 링크
- **QR 코드**: 받는 쪽 블록 우클릭 "클라이언트용 QR 코드"(주소·공유 링크), WireGuard 서버의 기기별 설정 QR(휴대폰 앱으로 스캔)
- **설정 백업**: 설정 → 백업에서 전체를 JSON 파일로 저장·복원(12절)

## 15. 업데이트와 배포

- **앱 업데이트**: GitHub 릴리스 확인 → 이 PC용 파일 다운로드 → SHA256SUMS로 검증 → 설치(Windows 설치기, macOS
  dmg, Linux AppImage 교체). Windows 설치기는 파일을 바꾸기 전에 실행 중인 ProxyDock을 정상 종료시키고(이전 버전은 닫음)
  관리자 권한 도우미가 끝나기를 기다리며, 관리자 권한으로 실행 중이라 닫을 수 없으면 종료할지 묻습니다(UAC).
- **배포 파일**: Windows 설치기(사용자 설치, 관리자 불필요)와 zip, macOS dmg와 zip(Apple Silicon), Linux
  AppImage와 tar.gz(x64), 회선 직결 VM 이미지(x64, arm64)
- **빌드 도구**: `tools/build_rust.py`(앱·패키지), `tools/build_bypass_image.py`(VM 이미지, Docker),
  `tools/fetch_singbox.py`(엔진), `tools/clean_target.py`(`native/target`의 증분 캐시와 옛 빌드 정리). 엔진 테스트는
  `PROXYDOCK_TEST_SINGBOX=<sing-box 경로>`로 다른 sing-box(예: 1.15 알파)로 돌릴 수 있음. 자세한 내용은 [docs/Build.md](docs/Build.md)와 [TESTING.md](TESTING.md)

## 16. 플랫폼별 지원

| 기능 | Windows 10/11 | Linux (x64) | macOS (Apple Silicon) |
|---|---|---|---|
| 카드·캔버스·모든 프록시 종류 | ✔ | ✔ (실기 미확인) | ✔ (실기 미확인) |
| 시스템 프록시(PC 블록) | ✔ | GNOME / KDE | ✔ |
| TUN | ✔ (실환경 미시험) | ✔ (미시험) | ✔ (미시험) |
| 관리자 권한으로 실행 | ✔ | - (TUN 시작 때 암호) | - (TUN 시작 때 암호) |
| Windows 방화벽 규칙 | ✔ | - | - |
| 로그인 시 시작 | ✔ | ✔ | ✔ |
| 회선 직결 | Hyper-V VM ✔ | 네트워크 네임스페이스 (컨테이너에서만 시험) | VM (미시험) |
| 설정의 비밀번호 암호화 | ✔ (DPAPI) | ✔ (Secret Service, 없으면 키 파일) | ✔ (키체인) |

언어: 영어, 한국어, 일본어, 중국어(간체·번체), 독일어, 프랑스어, 스페인어. 앱의 모든 문구와 도움말, README가
8개 언어로 되어 있습니다.
