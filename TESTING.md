# 테스트 방법

릴리스 전에 확인하는 순서입니다. **자동 테스트**(CI가 push마다 돌림)와, 자동으로 할 수 없어 **사람이 직접 확인하는 것**으로 나뉩니다.

## 자동 테스트

모두 `native/` 폴더에서 실행합니다. GitHub Actions의 CI(`.github/workflows/ci.yml`)가 main push·PR마다 같은 것을 Windows·Linux·macOS에서 돌리고, 각 OS의 릴리스 빌드(`proxydock`, `proxydock-ui`)를 아티팩트로 올립니다. 릴리스(`release.yml`)는 세 OS의 설치본(Windows 설치기·zip, Linux AppImage·tar.gz, macOS dmg·zip)을 만들며, Linux·macOS는 실제 기기에서 아직 확인하지 않아 실패해도 Windows만으로 릴리스됩니다.

```powershell
python ..\tools\fetch_singbox.py      # sing-box·Hysteria 엔진 (처음 한 번, bin\windows-amd64)
cargo fmt --check                    # 코드 형식
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace               # 코어·IPC·엔진·매니저·앱 테스트 (엔진 테스트는 실제 sing-box를 띄움)
```

- 테스트는 실제 설정·레지스트리를 건드리지 않습니다(임시 폴더, `HKCU\Software\ProxyDockTest`).

### Python 앱과의 동등성 (CI의 "parity" 작업)

Rust 코어가 이전 Python 앱과 같은 결과를 내는지 무작위 설정·링크·편집으로 비교합니다. 기준은 Python 앱이 main에서 빠지기 직전 커밋 `1e882fc`입니다. 저장소 루트에서 실행합니다.

```powershell
git worktree add --detach ..\proxy-py 1e882fc
python -m pip install -r ..\proxy-py\requirements.txt
$env:PROXYDOCK_PY = "..\proxy-py"; $env:QT_QPA_PLATFORM = "offscreen"
python native\tools\parity_all.py 150
```

- 마지막 줄에 `all parity checks passed`가 나오면 통과입니다.
- Python 앱 이후에 Rust에만 생긴 것(새 설정 필드, 바뀐 문구, 새 링크 형식, Direct 출구의 IP 버전 규칙, `uuid` 암호화)은 `native/tools/rust_only.py`에 모아 두고 비교 전에 걸러 냅니다. 의도해서 Python 앱과 달라지는 기능을 넣으면 그 파일에 함께 적습니다.

### 설치본 만들기

```powershell
python tools\build_rust.py           # dist\release-rust 에 zip·설치기 (각각 .sha256 포함)
```

- 버전은 `native/Cargo.toml`의 `version`입니다. 설치기를 만들려면 Inno Setup 6이 필요합니다(`winget install JRSoftware.InnoSetup`).

## 사람이 직접 확인하는 것

자동 테스트와 창 확인으로는 다룰 수 없는 기능들입니다. 모두 Windows 시스템(레지스트리·방화벽·UAC·드라이버)을 실제로 바꾸므로, 사람이 직접 눌러 확인해야 합니다. 항목마다 **되돌리는 방법**을 함께 적었습니다.

### 준비

- 설치본(`dist/release-rust/ProxyDock-<버전>-windows-x64-setup.exe`)이나 `native/target/release/proxydock.exe`로 실행합니다.
- 평소 설정을 건드리지 않으려면 PowerShell에서 임시 설정 폴더로 띄웁니다.
  ```powershell
  $env:PROXYDOCK_HOME = "$env:TEMP\proxydock-check"; & "C:\proxy\native\target\release\proxydock.exe"
  ```
  - 단, 아래의 시작 시 실행·방화벽·시스템 프록시는 설정 폴더와 상관없이 **실제 시스템**에 적용됩니다.
- 2.x(Python) ProxyDock이 켜져 있으면 먼저 종료합니다(같은 포트·같은 시작 등록 이름을 씀).

### 1. 관리자 권한으로 실행 (UAC)

1. 설정 → 시작 → "관리자 권한으로 실행"을 켜고 적용합니다.
2. 앱을 종료한 뒤 다시 실행합니다.
   - 기대 결과: UAC 창이 뜨고, 승인하면 트레이 아이콘이 하나만 생깁니다(관리자 복사본).
3. UAC 창에서 "아니요"를 누르면: 앱이 일반 권한으로 계속 실행되고 로그에 "Not running as administrator" 경고가 남습니다.
- 되돌리기: 같은 스위치를 끄고 적용 → 재시작.

### 2. TUN (모든 앱의 트래픽)

1. 새 받는 쪽 블록을 TUN으로 만들고 Direct(또는 테스트할 내보내는 쪽)에 연결해 실행합니다.
   - 기대 결과: 관리자 권한이 아니면 UAC 창이 뜨고(TUN 도우미), 승인하면 카드가 "실행 중"이 됩니다.
2. 브라우저로 아무 사이트나 열어 봅니다.
   - 기대 결과: 열리고, 로그에 TUN 카드의 연결 줄이 생깁니다.
3. 카드를 중지합니다.
   - 기대 결과: 인터넷이 원래대로 되고, 네트워크 어댑터 목록에서 TUN 어댑터가 사라집니다.
- 되돌리기: 카드 중지 또는 앱 종료. 남아 있으면 PC를 다시 시작합니다.

### 3. Windows 방화벽

1. 설정 → Windows 방화벽 → "외부 접속 차단"을 켭니다.
   - 기대 결과: UAC 창 → 승인하면 규칙 "ProxyDock - Block External"이 생깁니다.
2. 확인 명령:
   ```powershell
   netsh advfirewall firewall show rule name="ProxyDock - Block External"
   ```
   - 기대 결과: ProxyDock.exe, sing-box.exe, hysteria.exe 각각에 대해 들어오는 연결 차단 규칙이 있습니다.
3. 다른 PC에서 0.0.0.0으로 연 카드에 접속해 봅니다 → 막혀야 합니다. 같은 PC(127.0.0.1)는 됩니다.
- 되돌리기: 같은 스위치를 끄면 규칙이 지워집니다.

### 4. 시작 시 실행

1. 설정 → 시작 → "시작프로그램 등록"을 켭니다(필요하면 "시작 알림 숨기기"도).
2. 확인 명령:
   ```powershell
   Get-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run' | Select-Object ProxyDock
   ```
   - 기대 결과: `"…\ProxyDock.exe"`, 숨기기를 켰다면 뒤에 ` --hidden`.
   - 2.x(Python) 앱과 같은 이름("ProxyDock")이라, 켜면 2.x의 등록을 덮어씁니다.
3. 로그아웃 후 다시 로그인해 트레이에 뜨는지 봅니다.
- 되돌리기: 같은 스위치를 끄면 값이 지워집니다.

### 5. 트레이 풍선 알림

1. 창을 닫은 상태(트레이만)에서 트레이 메뉴의 IF 스위치(켜짐/꺼짐)를 바꿉니다. 설정이 바뀌는 동작이면 무엇이든 됩니다.
   - 기대 결과: 화면 오른쪽 아래에 "ProxyDock" 알림이 뜹니다(창이 열려 있으면 알림 대신 창 아래쪽에 메시지).
   - 자동 재시작이 꺼진 카드가 시작에 실패할 때도 알림이 뜹니다.
2. 앱을 `--hidden` 없이 시작하면 "실행 중 · 자동 시작 프록시 N개" 알림이 뜹니다.
- Windows 알림 설정에서 앱 알림이 꺼져 있으면 뜨지 않습니다(정상).

### 6. 한글 입력(IME)

1. 블록 이름 바꾸기(F2), 편집기의 이름 칸, 로그 검색 칸, 프로그램 고르기 검색 칸에서 한글을 입력합니다.
   - 기대 결과: 조합 중인 글자가 칸 안에 보이고, 완성된 글자가 빠지거나 두 번 들어가지 않습니다.
2. 한글 입력 중 Enter와 Esc가 기대대로 동작하는지 봅니다(이름 바꾸기 상자).

### 7. 함께 보면 좋은 것

- **시스템 프록시(PC 블록):** HTTP 받는 쪽을 PC 블록에 연결 → 인터넷 옵션(`inetcpl.cpl`) → 연결 → LAN 설정에 주소가 들어갑니다. 목록 페이지의 PC 바에서 "이전으로 되돌리기"를 누르면 원래 값으로 돌아갑니다.
- **클립보드:** 카드의 "클라이언트 주소/링크 복사", WireGuard 기기 "설정 복사", 로그 "복사"가 실제 클립보드에 들어가는지 확인합니다.
- **Windows 10:** 직접 그린 제목 표시줄은 Windows 11에서만 켜집니다. Windows 10에서는 기본 Windows 제목 표시줄이 나오는 것이 정상입니다.
- **앱 업데이트:** 설치본에서만 동작합니다(설치 폴더에 unins000.exe가 있을 때). 새 릴리스가 있으면 설정 → 업데이트에서 받아 설치합니다.

### 8. 회선 직결과 홈 스위치

1. **회선 직결 VM 만들기 (Windows, Hyper-V):** 설정 → 회선 직결에서 VM 이름을 넣어 추가하고 네트워크 카드를 골라 [만들기]를 누릅니다. 동의 창의 체크박스를 켜야 [만들기]가 눌리고, UAC 승인 뒤 20초 안팎에 "준비됨"이 됩니다.
2. **카드로 확인:** SOCKS5 카드의 출구(Direct)에서 네트워크 인터페이스를 "회선 직결 (이름)"으로 고르면 편집기에 ⚠ 경고가 붙습니다. 카드를 켜고 PC 전체 VPN이 켜진 상태에서 `https://am.i.mullvad.net/json`(또는 IP 확인 사이트)을 그 카드로 열면 VPN이 아닌 실제 IP가 나와야 합니다.
3. **VM 켜기 스위치:** 끄면 그 VM을 쓰는 카드가 멈추고, 그 카드를 다시 켜면 "꺼져 있습니다"로 시작하지 않아야 합니다.
4. **홈 스위치:** 카드를 켠 채 홈의 큰 스위치를 끄면 카드는 켜져 있지만 접속이 거부되고(로그 "차단됨 (ProxyDock 꺼짐)"), 켜면 바로 다시 됩니다. 트레이 메뉴의 "ProxyDock 켜짐/꺼짐" 항목도 같습니다. 앱을 다시 시작해도 꺼짐 상태가 유지됩니다.
5. **캔버스 연결선:** 한 입력 핀에 선이 여러 개일 때 원하는 선을 잡고 끌면 그 선만 다른 핀으로 옮겨지고, 빈 곳에 놓으면 끊깁니다.
6. **정리:** 회선 직결에서 [삭제]를 누르면 Hyper-V VM과 ProxyDock이 만든 스위치("ProxyDock (카드 이름)")가 지워집니다.
7. **Linux:** `tools/docker_linux_bypass_check.sh`(컨테이너) 외에 실제 Linux에서 유선·Wi-Fi로 확인합니다. Wi-Fi는 ipvlan이라 DHCP가 안 될 수 있습니다(고정 주소로 확인).
8. **자동 복구:** VM을 켠 채 그 VM의 네트워크 카드를 잠깐 끊으면(케이블·Wi-Fi) 상태가 "네트워크 카드 연결 없음" 등으로 바뀌고, 다시 연결하면 "정상"으로 돌아와야 합니다. 자동 복구가 켜져 있으면 이벤트 로그(`events-날짜.log`)에 "주소를 다시 요청합니다"/"VM을 재시작합니다"가 남고 카드는 계속 실행 중이어야 합니다.
9. **최대 속도:** VM을 쓰는 카드로 큰 파일을 받으면서 최대 속도를 바꾸면 바로 그 속도 근처로 바뀌어야 합니다(카드 없이 켜 둔 VM도 같음).
10. **자동 재시작 유지:** 자동 재시작이 켜진 카드를 켠 채 ProxyDock을 끝내고 다시 켜면 그 카드가 다시 켜지고, 로그에 이유가 남아야 합니다.
11. **macOS (Apple 실리콘):** 아직 실기 시험 전입니다. 위 1~6을 Mac에서 해 보고, 안 되면 도우미 로그와 함께 이슈나 PR로 알려 주세요.

### 9. 키보드와 화면 읽기(접근성)

1. **Tab 이동:** 마우스를 쓰지 않고 Tab / Shift+Tab으로 레일 → 페이지 버튼 → 스위치·콤보·입력 칸을 돌 수 있고, 키보드로 온 곳에만 테마 색 테두리(포커스 링)가 보여야 합니다. 마우스로 누를 때는 링이 나오지 않습니다.
2. **실행 키:** 버튼·스위치·레일 항목·카드·목록 행은 Space / Enter로 눌리고, 숫자 칸은 ↑/↓로 1씩 바뀝니다. 콤보는 닫힌 채 ↑/↓로 값이 바뀌고, Enter로 열면 현재 항목에 링이 있고 ↑/↓로 옮겨(구분 제목은 건너뜀) Enter/Space로 고르며 Esc·Tab으로 닫힙니다.
3. **화살표 이동:** 컨트롤이 쓰지 않는 화살표(버튼·스위치·레일의 ↑↓←→, 콤보의 ←→)는 Tab처럼 ↓/→가 다음, ↑/←가 이전 컨트롤로 옮기고 포커스 링이 따라갑니다. 아무 곳에도 포커스가 없을 때도 화살표가 Tab처럼 시작합니다. 입력 칸 안의 화살표는 커서 이동 그대로입니다.
4. **페이지 단축키:** Alt+1~7(또는 Ctrl+1~7, macOS는 Cmd)로 홈·캔버스·프록시·통계·연결 테스트·로그·설정으로 바뀝니다(대화상자가 열려 있으면 무시). 설정에서 바꾼 것을 적용하지 않은 채 다른 페이지로 가려 하면(단축키·레일 모두) 페이지가 그대로이고 아래 적용 바가 좌우로 흔들리며 1초 동안 빨갛게 바뀌고 "먼저 변경 사항을 적용하거나 되돌리세요"로 바뀌어야 합니다.
5. **단축키:** Esc로 확인 창·동의 창·프로그램 고르기·명령 팔레트·업데이트 창·토스트가 닫히고, 확인 창에서 Enter는 [예]입니다. Ctrl+S는 설정의 [적용](바꾼 것이 있을 때)과 편집기 저장, 로그 페이지의 Ctrl+F는 검색 칸으로, 캔버스의 Ctrl+0은 화면 맞추기입니다.
6. **툴팁:** 좁은 창에서 아이콘만 남은 버튼, 카드의 복사·⋮ 버튼에 마우스를 올리면 0.6초 뒤 이름이 뜹니다.
7. **내레이터(Win+Ctrl+Enter):** 레일 항목이 "탭, 선택됨"으로, 스위치는 이름과 켜짐/꺼짐으로, 콤보는 이름과 현재 값으로, 숫자 칸은 이름·값으로 읽히는지 봅니다. 아이콘만 있는 버튼(복사·더 보기·닫기)도 이름이 읽혀야 합니다.
8. **색 외 단서:** 밝게/어둡게 테마 모두에서 성공(초록)·경고(노랑) 글자가 배경 위에서 읽기 쉬운지, 카드 트래픽이 ↑/↓ 아이콘과 함께 보이는지 확인합니다.

### 10. 설정 백업과 복원

1. 설정 → 백업 → [다른 이름으로 저장...]으로 `ProxyDock-backup-날짜.json`을 저장합니다. 파일에 비밀번호가 평문으로 들어 있는 것이 정상입니다(다른 PC에서도 읽도록).
2. 블록 몇 개를 지우거나 설정을 바꾼 뒤 [열기...]로 그 파일을 고르면 확인 창이 뜨고, [복원]을 누르면 블록·카드·설정이 백업대로 돌아옵니다. 실행 취소(Ctrl+Z)로 블록을 복원 전으로 되돌릴 수 있습니다.
3. 다른 PC(또는 `PROXYDOCK_HOME`을 바꾼 빈 폴더)에서 복원하면 비밀번호가 그 PC에서 다시 암호화되어(Windows `_dpapi`, macOS·Linux `_sealed`) 저장되는지(`config.json`에 평문이 남지 않는지) 확인합니다.
4. 설정 파일이 아닌 것(아무 텍스트 파일)을 고르면 "ProxyDock 설정 파일이 아닙니다" 알림이 뜨고 아무것도 바뀌지 않아야 합니다.

### 11. macOS·Linux 비밀번호 암호화

1. 비밀번호가 있는 출구 블록을 저장하고 `config.json`에 `ss_password_sealed`처럼 `_sealed` 필드만 있고 평문이 없는지 확인합니다.
2. macOS: 키체인 접근 앱의 로그인 키체인에 `ProxyDock`(계정 `settings-key`) 항목이 생겼는지 봅니다. 앱을 새 버전으로 바꾼 뒤 처음 열 때 키체인 접근 허용을 물을 수 있습니다.
3. Linux(GNOME/KDE): `secret-tool lookup application ProxyDock name settings-key`가 값을 돌려주는지, 키링이 없는 세션(예: SSH)에서는 설정 폴더에 `secret.key`(권한 600)가 생기는지 확인합니다.
4. 앱을 다시 시작해 비밀번호가 그대로 읽히는지, 키를 지우면 해당 칸이 비고 다시 입력하라는 안내가 나오는지 확인합니다.

## 릴리스

위 확인이 끝나면 `native/Cargo.toml`의 버전과 같은 태그를 올립니다. 릴리스 워크플로(`.github/workflows/release.yml`)가 테스트 → 빌드 → 설치기·zip·SHA256SUMS를 GitHub 릴리스에 올립니다.

```powershell
$v = python tools/build_rust.py --current   # native/Cargo.toml의 버전
git tag -s "v$v" -m "ProxyDock $v"
git push origin "v$v"
```

- 태그 이름이 Cargo.toml 버전과 다르면 워크플로가 멈춥니다.
- Actions의 "Run workflow"로 돌리면 릴리스 없이 빌드만 확인합니다.
