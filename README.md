# bgmctl

`bgmctl`はSpotifyの自動再生・停止を行う CLIです。
Linux 上の spotifyd と組み合わせて使うことを想定しています。

スケジュール実行は systemd timer に任せ、bgmctl 自体は常駐しない。

## 前提

- Spotify Premium アカウント
- Linux 内で spotifyd が起動済み
- [Spotify Developer Dashboard](https://developer.spotify.com/dashboard) でアプリを作成し、Redirect URI に `http://127.0.0.1:8888/callback` を登録

## ビルド

```bash
cd bgmctl
cargo build --release
sudo install -m 755 target/release/bgmctl /usr/local/bin/
```

ターゲットアーキテクチャ: x86_64-unknown-linux-gnu

## セットアップ

```bash
# ユーザー・ディレクトリ作成
sudo useradd --system --home /var/lib/bgmctl --create-home bgm
sudo install -d -o bgm -g bgm -m 700 /var/lib/bgmctl
sudo install -d -m 755 /etc/bgmctl

# 設定ファイル配置
sudoedit /etc/bgmctl/config.toml

# OAuth 認証 (SSH ポートフォワード: ssh -L 8888:127.0.0.1:8888 user@lxc)
sudo -u bgm bgmctl auth login

# 動作確認
sudo -u bgm bgmctl devices
sudo -u bgm bgmctl playlists
sudo -u bgm bgmctl start
sudo -u bgm bgmctl status
sudo -u bgm bgmctl stop

# systemd timer インストール
sudo bgmctl systemd install
sudo systemctl enable --now bgm-start.timer bgm-stop.timer
```

## 設定

`/etc/bgmctl/config.toml`:

```toml
[spotify]
client_id = "xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx"
device_name = "proxmox-speaker"

[playback]
playlist_uri = "spotify:playlist:xxxxxxxxxxxxxxxxxxxxxx"
shuffle = true          # default: true
volume_percent = 35

[schedule]
timezone = "Asia/Tokyo" # default: Asia/Tokyo
start = "08:30"
end = "22:30"
days = ["mon", "tue", "wed", "thu", "fri"]  # 省略時: 毎日

[auth]
listen_port = 8888      # default: 8888

[device]
lookup_retries = 12     # default: 12
lookup_interval_seconds = 5  # default: 5
```

## コマンド

| コマンド | 説明 |
|---|---|
| `auth login` | OAuth PKCE 認証 |
| `devices` | Spotify Connect デバイス一覧 |
| `playlists` | プレイリスト一覧 |
| `start` | 再生開始 |
| `stop` | 再生停止 (pause) |
| `status` | 再生状態表示 |
| `systemd install` | systemd unit/timer 生成・配置 |

`start` / `stop` に `--scheduled` を付けると systemd timer 用の安全モードで動作する。

## 終了コード

| コード | 意味 |
|---|---|
| 0 | 成功 |
| 1 | 設定エラー |
| 2 | デバイス未検出 |
| 3 | 認証エラー |
| 4 | API エラー |
| 5 | Premium 必須 |
| 6 | 多重起動 (lock) |

## ログ

stderr に出力。`BGMCTL_LOG` 環境変数でレベル制御 (default: `info`)。

```bash
journalctl -u bgm-start.service  # systemd 経由のログ確認
systemctl list-timers bgm-*      # timer 状態確認
```

## 詳細

- [USAGE.md](USAGE.md) — 詳しい使い方・トラブルシューティング
- [SPEC.md](SPEC.md) — 仕様
