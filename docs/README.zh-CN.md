# RouteDock

[English](../README.md) · [한국어](README.ko.md) · [日本語](README.ja.md) · **简体中文** · [繁體中文](README.zh-TW.md) · [Deutsch](README.de.md) · [Français](README.fr.md) · [Español](README.es.md)

同时运行多个代理、VPN 服务器和隧道的桌面应用。在画布上把**入站**块 (流量进入的方式，例如本地 SOCKS5 端口) 连到
**出站**块 (流量离开的方式，例如 Shadowsocks 服务器)，每张卡片可单独开关。

<sub>这是为个人使用而做的工具，按原样分享。</sub>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="images/canvas-dark.png">
    <img src="images/canvas-light.png" width="98%" alt="画布">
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

使用说明：[Wiki](https://github.com/NenkaLab/route-dock/wiki/RouteDock-%E7%AE%80%E4%BD%93%E4%B8%AD%E6%96%87)（[English](https://github.com/NenkaLab/route-dock/wiki)）。

## 功能

- **在画布上连接块**：把入站（SOCKS5、HTTP、Mixed、Shadowsocks / Hysteria2 / WireGuard / OpenVPN / VLESS / VMess / Trojan / TUIC / AnyTLS 服务器、TUN 等）
  连到出站（直连、上游代理、Shadowsocks、Hysteria2、Hysteria、WireGuard、VLESS、VMess、Trojan、AnyTLS、TUIC、SSH、订阅）
- **路由**：按域名、IP、程序、国家、规则列表、客户端 IP 或流量进入的卡片分流，并可在规则测试中试一个地址；IF 开关可当作断网保护（kill switch）；分组选用最快的服务器或自动切换
- **链式**：让一个出站经过另一个出站，或经过 Tailscale、VPN 应用、Wi-Fi
- **系统代理**：在卡片运行期间把它用作 Windows 系统代理
- **常用工具**：分享链接、连接测试、日志和实时统计、当前连接、按时间的用量与每月上限、出站的速度（响应时间、下载、上传）/ IP / DNS 检查、画布便签、搜索和小地图、8 种语言、托盘、可置顶或半透明的窗口
- **自动化**：卡片、开关和分组的计划；例程页面（根据网络、地址是否可访问、时间、卡片或其他例程按顺序执行步骤：加载配置方案、打开或关闭开关、卡片和 RouteDock、等待、按条件分支、通知；结束后还原）；全局快捷键；命令行（`routedock-ctl`）
- **其他设备**：分享链接和二维码、订阅地址、PAC 文件，以及在手机上控制卡片的网页控制台（可选择监听地址，端口可固定或自动）
- **导入与复用**：把整份 Clash 或 sing-box 配置变成块；把块存为片段并再次插入
- **备份**：按计划备份设置和日志（日志每天一个 tar.xz），按你选的天数、月数或年数保留
- **线路直连**：让选定的块直接从网卡发出，绕过接管整台电脑网络的 VPN、TUN 或其他应用，无需它们的分流功能
  （Windows：小型 Hyper-V 或 QEMU 虚拟机；Linux：网络命名空间；macOS：小型虚拟机，尚未测试）；附带在虚拟机断网时自动恢复的看守和每台虚拟机的
  速度上限
- **主页**：整个应用的开关（关闭即拒绝所有连接的断网开关；每张卡片的开关状态保持不变）、卡片状态、实时流量、
  线路直连虚拟机

卡片由 [sing-box](https://github.com/SagerNet/sing-box) 运行，已随发布版附带。

## 运行

从 [Releases](https://github.com/NenkaLab/route-dock/releases) 下载。

- **Windows 10 / 11**：`RouteDock-<版本>-windows-x64-setup.exe` 为当前用户安装 (不需要管理员权限)；`.zip` 是同一个应用的
  文件夹版本。
- **macOS** (Apple Silicon)：打开 `.dmg`，把 RouteDock 拖到"应用程序"文件夹。没有经过 Apple 公证，第一次启动会被阻止：
  打开"系统设置 → 隐私与安全性"，点**仍要打开** (从 macOS 15 起，右键 → 打开已不能绕过)；或在终端里清除下载标记：
  ```
  xattr -dr com.apple.quarantine /Applications/RouteDock.app
  ```
- **Linux** (x64)：`.AppImage` 可直接运行 (先 `chmod +x`)；`.tar.gz` 是同一个应用的文件夹版本。

设置保存在 `%APPDATA%\RouteDock` (Windows)、`~/Library/Application Support/RouteDock` (macOS) 或 `~/.config/RouteDock`
(Linux)，版本 4 直接读取 2.x 和 3.x 的设置。其余内容见应用内的**使用方法**页面。RouteDock 从版本 3 起用 Rust 编写，2.x
的最后版本在 [`v2.6.0`](https://github.com/NenkaLab/route-dock/tree/v2.6.0) 标签。

RouteDock 在 4.1.0 及之前名为 **ProxyDock**。首次启动时会复制 ProxyDock 的设置，旧文件夹保留不动。

## 构建

从源码运行、测试、构建、安装包和发布：[Build.md](Build.md)（英文）。发布前的检查方法：[TESTING.md](../TESTING.md)（韩文）。

## 限制

- macOS 和 Linux 已自动构建和测试，但还没有在真机上试过。
- macOS / Linux：没有阻止其他电脑的防火墙规则 (请用系统防火墙)，启动时没有"以管理员身份运行" (TUN 卡片启动时会询问
  密码)，不读取显示器色彩配置文件 (按 sRGB 处理)，鼠标的后退/前进键不会返回。
- Linux：系统代理 (PC 块) 只在 GNOME 和 KDE 上设置；通知需要 `notify-send`。
- TUN 还没有在真实环境中试过。
- SOCKS4 没有密码，只在本机使用。
- VLESS、VMess、Trojan、TUIC、AnyTLS 服务器卡片不支持 WebSocket 或 gRPC 传输。
- Linux 上的全局快捷键只在 X11 下可用，不支持 Wayland。
- Linux 上的例程通过 NetworkManager（`nmcli`）读取 Wi-Fi 名称；没有时请按地址范围匹配。
- 线路直连：在 Windows 上需要 Hyper-V（专业版、企业版或教育版）和管理员权限，或者 QEMU（在设置中额外下载，
  并自行安装 Npcap；家庭版也可用）；每台虚拟机在路由器上显示为新设备
  （有自己的 MAC 和 IP 地址），如果服务商每条线路只分配一个地址，它可能获取不到地址。这些流量会暴露你的真实 IP
  地址，不受任何 VPN 保护：使用责任由你承担（应用在创建虚拟机前会征求同意）。
- Linux 上的线路直连：只在容器中测试过（使用 macvlan 的网络命名空间；Wi-Fi 使用 ipvlan，可能无法 DHCP，请使用
  固定地址）。需要 `ip`（iproute2）以及通过 pkexec 获得的 root 权限。
- macOS（Apple 芯片）上的线路直连：只写好了代码并做了类型检查，**尚未在任何 Mac 上测试过**
  （Virtualization.framework 加桥接的 vmnet 接口，助手需要以 root 运行）。

## 贡献

如果你修复或改进了什么——bug、尚未测试的平台（macOS、Linux）、翻译——欢迎提交 pull request。自己写或用 AI
都可以，但提交前请务必验证：构建、运行测试（在 `native/` 中执行 `cargo test --workspace`），并在应用里实际试用
改动（必要时在真机上）。请在 pull request 里说明你检查了什么、怎么检查的。

详见 [CONTRIBUTING.md](../CONTRIBUTING.md)；安全问题见 [SECURITY.md](../SECURITY.md)；无障碍见 [ACCESSIBILITY.md](../ACCESSIBILITY.md)（英文）。

## 许可证

[GPL-3.0](../LICENSE)。内置组件 (sing-box GPL-3.0、Hysteria MIT、GPUI Apache-2.0、Rust crate、字体 OFL-1.1 等) 及其许可证
见 [`licenses/`](../licenses/)。

Copyright (C) 2026 NenkaLab
