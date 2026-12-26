# RouteDock

[English](../README.md) · **한국어** · [日本語](README.ja.md) · [简体中文](README.zh-CN.md) · [繁體中文](README.zh-TW.md) · [Deutsch](README.de.md) · [Français](README.fr.md) · [Español](README.es.md)

여러 프록시, VPN 서버, 터널을 나란히 돌리는 데스크톱 앱입니다. 캔버스에서 **받는 쪽** 블록(트래픽이 들어오는 곳, 예: 로컬 SOCKS5 포트)을
**내보내는 쪽** 블록(나가는 방법, 예: Shadowsocks 서버)에 잇고, 카드마다 켜고 끕니다.

<sub>개인적으로 쓰려고 만든 것을 그대로 공유합니다.</sub>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="images/canvas-dark.png">
    <img src="images/canvas-light.png" width="98%" alt="캔버스">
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

사용 안내: [위키](https://github.com/NenkaLab/route-dock/wiki/RouteDock-%ED%95%9C%EA%B5%AD%EC%96%B4) (한국어, [English](https://github.com/NenkaLab/route-dock/wiki)).

## 기능

- **캔버스에서 블록 잇기**: 받는 쪽(SOCKS5, HTTP, Mixed, Shadowsocks / Hysteria2 / WireGuard / OpenVPN / VLESS / VMess / Trojan / TUIC / AnyTLS 서버, TUN 등)을
  내보내는 쪽(Direct, 상위 프록시, Shadowsocks, Hysteria2, Hysteria, WireGuard, VLESS, VMess, Trojan, AnyTLS, TUIC, SSH, 구독)에 연결
- **라우팅**: 도메인, IP, 프로그램, 국가, 규칙 목록, 클라이언트 IP, 들어온 카드별로 나눠 보내고 규칙 테스트로 주소를 미리 확인. IF 스위치는 킬 스위치로, 그룹은 가장 빠른 서버나 자동 전환으로
- **체인**: 출구를 다른 출구, 또는 Tailscale·VPN 앱·Wi-Fi를 거쳐 내보내기
- **시스템 프록시**: 카드를 켜져 있는 동안 Windows 시스템 프록시로 사용
- **편의 기능**: 공유 링크, 연결 테스트, 로그와 실시간 통계, 현재 연결 목록, 기간별 사용량과 월 한도, 출구 속도(응답 시간, 다운로드, 업로드)·IP·DNS 확인, 캔버스 메모·검색·미니맵, 8개 언어, 트레이, 맨 위에 고정하거나 투명하게 할 수 있는 창
- **자동화**: 카드·스위치·그룹 일정, 루틴 페이지(네트워크, 주소 접근 여부, 시간, 카드, 다른 루틴에 따라 할 일을 차례대로 실행: 프로필 불러오기, 스위치·카드·RouteDock 켜기·끄기, 기다리기, 조건에 따라 나누기, 알림. 끝나면 원래대로 되돌리기), 전역 단축키, 명령줄(`routedock-ctl`)
- **다른 기기**: 공유 링크와 QR 코드, 다른 기기용 구독 주소, PAC 파일, 휴대폰에서 카드를 다루는 웹 대시보드(받을 주소와 고정·자동 포트를 정할 수 있음)
- **가져오기와 재사용**: Clash·sing-box 설정 전체를 블록으로 가져오기, 블록을 스니펫으로 저장해 다시 넣기
- **백업**: 설정과 로그를 일정에 맞춰 백업(로그는 하루에 tar.xz 하나), 고른 기간(일·개월·년) 동안 보관
- **회선 직결**: 고른 블록만 네트워크 카드로 바로 내보내기. PC 전체 네트워크를 잡는 VPN, TUN, 다른 앱을 그 앱의
  스플릿 터널링 없이 건너뜀 (Windows: 작은 Hyper-V 또는 QEMU VM, Linux: 네트워크 네임스페이스, macOS: 작은 VM, 아직 미시험). 인터넷이 끊긴 VM을 되살리는
  감시와 VM별 최대 속도 포함
- **홈 화면**: 앱 전체 스위치(끄면 모든 연결 거부, 킬 스위치. 각 카드의 켜짐/꺼짐은 그대로), 카드 상태, 실시간
  트래픽, 회선 직결 VM

카드는 [sing-box](https://github.com/SagerNet/sing-box)로 돌아가며 릴리스에 포함되어 있습니다.

## 실행

[Releases](https://github.com/NenkaLab/route-dock/releases)에서 받습니다.

- **Windows 10 / 11**: `RouteDock-<버전>-windows-x64-setup.exe`가 현재 사용자에게 설치합니다(관리자 권한 필요 없음).
  `.zip`은 같은 앱을 폴더로 담은 것입니다.
- **macOS**(Apple Silicon): `.dmg`를 열어 RouteDock을 응용 프로그램 폴더로 끌어 넣습니다. Apple 공증이 없어서 처음
  실행이 막힙니다. 시스템 설정 → 개인정보 보호 및 보안에서 **그래도 열기**를 누르거나(macOS 15부터는 오른쪽 클릭 →
  열기로는 열리지 않습니다), 터미널에서 다운로드 표시를 지웁니다:
  ```
  xattr -dr com.apple.quarantine /Applications/RouteDock.app
  ```
- **Linux**(x64): `.AppImage`를 그대로 실행합니다(먼저 `chmod +x`). `.tar.gz`는 같은 앱을 폴더로 담은 것입니다.

설정은 `%APPDATA%\RouteDock`(Windows), `~/Library/Application Support/RouteDock`(macOS),
`~/.config/RouteDock`(Linux)에 저장되며, 버전 4는 2.x와 3.x의 설정을 그대로 읽어 씁니다. 나머지는 앱의 **사용법**
페이지에 있습니다. RouteDock은 버전 3부터 Rust로 만들며, 2.x의 마지막 버전은 [`v2.6.0`](https://github.com/NenkaLab/route-dock/tree/v2.6.0) 태그에 있습니다.

RouteDock의 이름은 4.1.0까지 **ProxyDock**이었습니다. 처음 시작할 때 ProxyDock의 설정을 복사하고 옛 폴더는 그대로 둡니다.

## 빌드

소스로 실행, 테스트, 빌드, 설치 파일, 릴리스: [Build.md](Build.md) (영어). 릴리스 전 확인 방법:
[TESTING.md](../TESTING.md).

## 제한

- macOS와 Linux는 자동 빌드·테스트는 하지만 실제 기기에서는 아직 확인하지 않았습니다.
- macOS / Linux: 다른 PC를 막는 방화벽 규칙이 없고(시스템 방화벽을 쓰세요), 시작할 때 "관리자로 실행"이 없으며(TUN
  카드는 시작할 때 암호를 묻습니다), 모니터 색 프로파일을 읽지 않고(sRGB로 봄), 마우스 뒤로/앞으로 버튼으로 이동하지 않습니다.
- Linux: 시스템 프록시(PC 블록)는 GNOME과 KDE에서만 설정됩니다. 알림에는 `notify-send`가 필요합니다.
- TUN은 아직 실제 환경에서 시험하지 않았습니다.
- SOCKS4는 비밀번호가 없으니 이 PC에서만 쓰세요.
- VLESS·VMess·Trojan·TUIC·AnyTLS 서버 카드는 WebSocket·gRPC 전송을 지원하지 않습니다.
- Linux의 전역 단축키는 X11에서만 동작합니다(Wayland 미지원).
- Linux의 루틴은 Wi-Fi 이름을 NetworkManager(`nmcli`)로 읽습니다. 없으면 주소 범위로 맞추세요.
- 회선 직결: Windows에서는 Hyper-V(Pro, Enterprise, Education)와 관리자 권한, 또는 QEMU(설정에서 추가 다운로드,
  Npcap은 직접 설치. Home도 가능)가 필요합니다. VM마다 공유기에 새
  기기(새 MAC·IP 주소)로 보이고, 회선당 주소를 하나만 주는 인터넷 회사라면 주소를 받지 못할 수 있습니다. 이
  트래픽은 실제 IP 주소가 드러나며 VPN이 보호하지 않습니다. 사용에 대한 책임은 사용자에게 있습니다(앱이 VM을
  만들기 전에 동의를 받습니다).
- Linux의 회선 직결: 컨테이너에서만 시험했습니다(macvlan을 쓰는 네트워크 네임스페이스. Wi-Fi는 ipvlan을 쓰는데 DHCP가
  안 될 수 있으니 고정 주소를 쓰세요). `ip`(iproute2)와 pkexec를 통한 root 권한이 필요합니다.
- macOS(Apple Silicon)의 회선 직결: 코드와 타입 검사까지만 했고 **실제 Mac에서는 아직 한 번도 시험하지 않았습니다**
  (Virtualization.framework와 브리지 vmnet 인터페이스. 도우미가 root로 실행되어야 합니다).

## 기여

버그, 아직 시험하지 않은 플랫폼(macOS, Linux), 번역 등 직접 고치거나 개선한 것이 있으면 PR을 보내 주세요. 직접
고쳤든 AI를 썼든 상관없지만, 보내기 전에 꼭 검증해 주세요. 빌드하고, 테스트를 돌리고(`native/`에서
`cargo test --workspace`), 앱에서 바뀐 부분을 직접 써 보세요(필요하면 실제 기기에서). PR에는 무엇을 어떻게
확인했는지 적어 주세요.

자세한 내용은 [CONTRIBUTING.md](../CONTRIBUTING.md), 보안 문제는 [SECURITY.md](../SECURITY.md), 접근성은 [ACCESSIBILITY.md](../ACCESSIBILITY.md)를 참고하세요(영어).

## 라이선스

[GPL-3.0](../LICENSE). 포함된 구성 요소(sing-box GPL-3.0, Hysteria MIT, GPUI Apache-2.0, Rust 크레이트, 글꼴 OFL-1.1 등)와
라이선스는 [`licenses/`](../licenses/)에 있습니다.

Copyright (C) 2026 NenkaLab
