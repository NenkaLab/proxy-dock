# RouteDock

[English](../README.md) · [한국어](README.ko.md) · **日本語** · [简体中文](README.zh-CN.md) · [繁體中文](README.zh-TW.md) · [Deutsch](README.de.md) · [Français](README.fr.md) · [Español](README.es.md)

複数のプロキシ、VPN サーバー、トンネルを並べて動かすデスクトップアプリです。キャンバスで**受信側**ブロック (通信の入口、例: ローカル SOCKS5 ポート) を
**送信側**ブロック (出口、例: Shadowsocks サーバー) につなぎ、カードごとにオン・オフします。

<sub>個人的に使うために作ったものを、そのまま公開しています。</sub>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="images/canvas-dark.png">
    <img src="images/canvas-light.png" width="98%" alt="キャンバス">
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

使い方: [Wiki](https://github.com/NenkaLab/route-dock/wiki/RouteDock-%E6%97%A5%E6%9C%AC%E8%AA%9E)（[English](https://github.com/NenkaLab/route-dock/wiki)）。

## 機能

- **キャンバスでブロックをつなぐ**: 受信側 (SOCKS5、HTTP、Mixed、Shadowsocks / Hysteria2 / WireGuard / OpenVPN / VLESS / VMess / Trojan / TUIC / AnyTLS サーバー、TUN など) を
  送信側 (Direct、上位プロキシ、Shadowsocks、Hysteria2、Hysteria、WireGuard、VLESS、VMess、Trojan、AnyTLS、TUIC、SSH、サブスクリプション) へ
- **ルーティング**: ドメイン、IP、プログラム、国、ルールリスト、クライアント IP、入ってきたカードごとに振り分け、ルールテスターでアドレスを試せる。IF スイッチはキルスイッチに、グループは最速サーバーや自動切り替えに
- **チェーン**: 送信側を別の送信側、または Tailscale・VPN アプリ・Wi-Fi 経由で出す
- **システムプロキシ**: カードを動作中だけ Windows のシステムプロキシとして使う
- **便利な機能**: 共有リンク、接続テスト、ログとリアルタイム統計、接続一覧、期間ごとの使用量と月間上限、出口の速度 (応答時間・ダウンロード・アップロード)・IP・DNS チェック、キャンバスのメモ・検索・ミニマップ、8 言語、トレイ、最前面に固定したり透かしたりできるウィンドウ
- **自動化**: カード・スイッチ・グループのスケジュール、ルーチンのページ (ネットワーク、アドレスへの接続、時刻、カード、ほかのルーチンをきっかけに手順を順番に実行: プロファイルの読み込み、スイッチ・カード・RouteDock のオン・オフ、待つ、「もし」で分岐、通知。終わったら元に戻す)、グローバルショートカット、コマンドライン (`routedock-ctl`)
- **他の機器**: 共有リンクと QR コード、サブスクリプションアドレス、PAC ファイル、スマホからカードを操作できる Web ダッシュボード (待ち受けるアドレスと固定・自動のポートを選べる)
- **インポートと再利用**: Clash や sing-box の設定全体をブロックに変換、ブロックをスニペットとして保存して再び挿入
- **バックアップ**: 設定とログをスケジュールでバックアップ (ログは 1 日 1 つの tar.xz)、選んだ日数・月数・年数だけ保管
- **回線直結**: 選んだブロックだけをネットワークカードから直接送り出す。PC 全体のネットワークを握る VPN、TUN、
  その他のアプリを、そのアプリのスプリットトンネリングなしで迂回 (Windows: 小さな Hyper-V または QEMU の VM、Linux: ネットワーク
  名前空間、macOS: 小さな VM、未検証)。インターネットに届かなくなった VM を
  復旧する監視と VM ごとの速度制限つき
- **ホーム画面**: アプリ全体のスイッチ (オフですべての接続を拒否するキルスイッチ。各カードのオン/オフはそのまま)、
  カードの状態、リアルタイムの通信量、回線直結 VM

カードは [sing-box](https://github.com/SagerNet/sing-box) で動き、リリースに同梱されています。

## 実行

[Releases](https://github.com/NenkaLab/route-dock/releases) から入手します。

- **Windows 10 / 11**: `RouteDock-<バージョン>-windows-x64-setup.exe` が現在のユーザーにインストールします (管理者権限
  は不要)。`.zip` は同じアプリをフォルダーにしたものです。
- **macOS** (Apple Silicon): `.dmg` を開いて RouteDock をアプリケーションフォルダーへドラッグします。Apple の公証が
  ないため初回の起動がブロックされます。システム設定 → プライバシーとセキュリティ → **このまま開く** を押すか
  (macOS 15 以降は右クリック → 開く では開けません)、ターミナルでダウンロードの印を消してください:
  ```
  xattr -dr com.apple.quarantine /Applications/RouteDock.app
  ```
- **Linux** (x64): `.AppImage` をそのまま実行します (先に `chmod +x`)。`.tar.gz` は同じアプリをフォルダーにしたものです。

設定は `%APPDATA%\RouteDock` (Windows)、`~/Library/Application Support/RouteDock` (macOS)、`~/.config/RouteDock`
(Linux) に保存されます。バージョン 4 は 2.x と 3.x の設定をそのまま読み込みます。詳しくはアプリの**使い方**ページを見て
ください。RouteDock はバージョン 3 から Rust で書かれています。2.x (Python 版) は [`old`](https://github.com/NenkaLab/route-dock/tree/old) ブランチにあります。

RouteDock は 4.1.0 まで **ProxyDock** という名前でした。初回起動時に ProxyDock の設定をコピーし、古いフォルダーはそのまま残します。

## ビルド

ソースからの実行、テスト、ビルド、インストーラー、リリース: [Build.md](Build.md) (英語)。リリース前の確認方法:
[TESTING.md](../TESTING.md) (韓国語)。

## 制限

- macOS と Linux は自動でビルド・テストしていますが、実機ではまだ確認していません。
- macOS / Linux: 他の PC をブロックするファイアウォール規則はなく (システムのファイアウォールを使ってください)、
  起動時の「管理者として実行」もありません (TUN カードは起動時にパスワードを尋ねます)。モニターのカラープロファイル
  は読まず (sRGB とみなします)、マウスの戻る/進むボタンでは移動しません。
- Linux: システムプロキシ (PC ブロック) は GNOME と KDE でのみ設定されます。通知には `notify-send` が必要です。
- TUN はまだ実環境で試していません。
- SOCKS4 にはパスワードがないので、この PC の中だけで使ってください。
- VLESS・VMess・Trojan・TUIC・AnyTLS のサーバーカードには WebSocket や gRPC のトランスポートがありません。
- Linux のグローバルショートカットは X11 でのみ動作します (Wayland は非対応)。
- Linux のルーチンは Wi-Fi 名を NetworkManager (`nmcli`) で読みます。ない場合はアドレス範囲で指定してください。
- 回線直結: Windows では Hyper-V (Pro、Enterprise、Education) と管理者権限、または QEMU (設定で追加ダウンロード、
  Npcap は各自でインストール。Home でも可) が必要です。VM ごとにルーターから新しい
  機器 (独自の MAC と IP アドレス) に見え、回線ごとに 1 つのアドレスしか割り当てないプロバイダーではアドレスを
  取得できないことがあります。この通信では実際の IP アドレスが見え、VPN は保護しません。使用の責任はユーザーに
  あります (VM を作る前にアプリが同意を求めます)。
- Linux の回線直結: コンテナーでのみ試験しました (macvlan を使うネットワーク名前空間。Wi-Fi は ipvlan で、DHCP が
  使えないことがあるので固定アドレスを使ってください)。`ip` (iproute2) と pkexec による root 権限が必要です。
- macOS (Apple Silicon) の回線直結: コードと型チェックまでで、**実際の Mac ではまだ一度も試していません**
  (Virtualization.framework とブリッジの vmnet インターフェイス。ヘルパーを root で実行する必要があります)。

## コントリビュート

バグ、まだ試していないプラットフォーム (macOS、Linux)、翻訳など、自分で直したり改善したりしたものがあれば
プルリクエストを送ってください。自分で書いても AI を使っても構いませんが、送る前に必ず検証してください。ビルドし、
テストを実行し (`native/` で `cargo test --workspace`)、アプリで変更を実際に使ってみてください (必要なら実機で)。
プルリクエストには何をどう確認したかを書いてください。

詳しくは [CONTRIBUTING.md](../CONTRIBUTING.md)、セキュリティの問題は [SECURITY.md](../SECURITY.md)、アクセシビリティは [ACCESSIBILITY.md](../ACCESSIBILITY.md) を参照してください (英語)。

## ライセンス

[GPL-3.0](../LICENSE)。同梱のコンポーネント (sing-box GPL-3.0、Hysteria MIT、GPUI Apache-2.0、Rust クレート、フォント OFL-1.1 など) と
ライセンスは [`licenses/`](../licenses/) にあります。

Copyright (C) 2026 NenkaLab
