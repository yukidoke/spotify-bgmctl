# bgmctl 使い方ガイド

## 初期セットアップ

### 1. Spotify Developer Dashboard

1. https://developer.spotify.com/dashboard でアプリを作成
2. Settings → Redirect URIs に `http://127.0.0.1:8888/callback` を追加
3. Client ID をコピーしておく

### 2. システム準備

```bash
# 実行ユーザー作成
sudo useradd --system --home /var/lib/bgmctl --create-home bgm

# ディレクトリ作成
sudo install -d -o bgm -g bgm -m 700 /var/lib/bgmctl
sudo install -d -m 755 /etc/bgmctl
```

### 3. ビルド・インストール

```bash
cd bgmctl
cargo build --release
sudo install -m 755 target/release/bgmctl /usr/local/bin/
```

### 4. 設定ファイル

```bash
sudoedit /etc/bgmctl/config.toml
```

最小構成:

```toml
[spotify]
client_id = "your_client_id_here"
device_name = "proxmox-speaker"  # spotifyd の device_name と一致させる

[playback]
playlist_uri = "spotify:playlist:xxxxxxxxxxxxxxxxxxxxxx"
volume_percent = 35
```

全項目:

```toml
[spotify]
client_id = "xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx"
device_name = "proxmox-speaker"

[auth]
listen_port = 8888              # OAuth callback ポート (default: 8888)

[playback]
playlist_uri = "spotify:playlist:xxxxxxxxxxxxxxxxxxxxxx"
shuffle = true                  # default: true
volume_percent = 35             # 0-100

[schedule]
timezone = "Asia/Tokyo"         # default: Asia/Tokyo
start = "08:30"                 # 再生開始時刻 (HH:MM)
end = "22:30"                   # 再生停止時刻 (HH:MM)
days = ["mon", "tue", "wed", "thu", "fri"]  # 省略時: 毎日

[device]
lookup_retries = 12             # default: 12
lookup_interval_seconds = 5     # default: 5
```

### 5. OAuth 認証

ヘッドレス環境では SSH ポートフォワードが必要:

```bash
# 手元の PC から
ssh -L 8888:127.0.0.1:8888 user@linux-host
```

認証実行:

```bash
sudo -u bgm bgmctl auth login
```

表示される URL を手元の PC のブラウザで開き、Spotify にログインする。
callback 受信後、token が `/var/lib/bgmctl/token.json` に保存される。

タイムアウトは 60 秒。`listen_port` を変更した場合は Spotify Dashboard の Redirect URI も合わせること。

---

## コマンド詳細

### `bgmctl auth login`

OAuth PKCE 認証を行い、token を保存する。

```bash
sudo -u bgm bgmctl auth login
```

初回セットアップ時と、refresh token が失効した場合に使う。

### `bgmctl devices`

Spotify Connect デバイスの一覧を表示する。

```bash
sudo -u bgm bgmctl devices
```

```
proxmox-speaker
  id: abcdef123456
  type: Computer
  active: false
```

spotifyd が Spotify Connect デバイスとして見えているか、device_name が正しいかの確認に使う。

### `bgmctl playlists`

ユーザーのプレイリスト一覧を表示する。

```bash
sudo -u bgm bgmctl playlists
```

```
Daily Mix 1
  spotify:playlist:37i9dQZF1E35...

作業用BGM
  spotify:playlist:5Rrf7mqN8u...
```

`config.toml` の `playlist_uri` に設定する URI を確認するために使う。50 件を超えるプレイリストもページネーションで全件取得する。

### `bgmctl start`

設定されたプレイリストの再生を開始する。

```bash
sudo -u bgm bgmctl start
```

処理の順序:

1. token を読み込み、期限切れなら refresh
2. Spotify Connect デバイスを検索 (見つからなければリトライ)
3. shuffle を設定
4. プレイリストを再生
5. ボリュームを設定

`--scheduled` を付けると、現在時刻がスケジュール範囲内かチェックしてから再生する:

```bash
sudo -u bgm bgmctl start --scheduled
```

範囲外なら何もせず正常終了する。systemd timer から呼ばれることを想定。

### `bgmctl stop`

再生を停止 (pause) する。

```bash
sudo -u bgm bgmctl stop
```

- デバイスが見つからない場合: 再生していないと見なし正常終了
- 既に停止中 (403): 正常終了

`--scheduled` でも動作は同じ (常に pause を実行する)。止め漏れ防止が目的。

```bash
sudo -u bgm bgmctl stop --scheduled
```

### `bgmctl status`

現在の再生状態を表示する。

```bash
sudo -u bgm bgmctl status
```

```
device: proxmox-speaker
playing: true
track: Weightless
artist: Marconi Union
volume: 35
```

何も再生していない場合は `not playing` と表示する。

### `bgmctl systemd install`

config から systemd unit/timer ファイルを生成して `/etc/systemd/system/` に配置する。

```bash
sudo bgmctl systemd install
```

生成されるファイル:

| ファイル | 説明 |
|---------|------|
| `bgm-start.service` | `bgmctl start --scheduled` を実行 |
| `bgm-stop.service` | `bgmctl stop --scheduled` を実行 |
| `bgm-start.timer` | 開始時刻に start service を起動 (Persistent=false) |
| `bgm-stop.timer` | 終了時刻に stop service を起動 (Persistent=true) |

start timer は `Persistent=false` (マシン復帰時に突然再生しない)。
stop timer は `Persistent=true` (マシン復帰時に確実に停止する)。

timer の有効化:

```bash
sudo systemctl enable --now bgm-start.timer bgm-stop.timer
```

設定変更後の再適用:

```bash
sudo bgmctl systemd install
sudo systemctl restart bgm-start.timer bgm-stop.timer
```

---

## グローバルオプション

```bash
bgmctl --config <path> --token <path> <command>
```

| オプション | デフォルト | 説明 |
|-----------|-----------|------|
| `--config` | `/etc/bgmctl/config.toml` | 設定ファイルパス |
| `--token` | `/var/lib/bgmctl/token.json` | token ファイルパス |

---

## 終了コード

| コード | 意味 | 対処 |
|--------|------|------|
| 0 | 成功 | — |
| 1 | 設定エラー | config.toml の内容を確認 |
| 2 | デバイス未検出 | spotifyd の起動状態と device_name を確認 |
| 3 | 認証エラー | `bgmctl auth login` で再認証 |
| 4 | Spotify API エラー | ログで詳細を確認、時間をおいてリトライ |
| 5 | Premium 必須 | Spotify Premium の契約状態を確認 |
| 6 | 多重起動 | 他の bgmctl プロセスが実行中 |

---

## ログ

ログは stderr に出力される。systemd 経由では journal に記録される。

```bash
# ログ確認
journalctl -u bgm-start.service
journalctl -u bgm-stop.service

# timer 状態確認
systemctl list-timers bgm-*
```

ログレベルは `BGMCTL_LOG` 環境変数で制御する (default: `info`):

```bash
BGMCTL_LOG=debug bgmctl start
```

---

## 多重起動防止

`start` と `stop` は `/var/lock/bgmctl.lock` で排他制御される。
flock を使用しているため、プロセスがクラッシュしてもロックは自動解放される。

---

## トラブルシューティング

### デバイスが見つからない

```
device 'proxmox-speaker' not found after 12 retries
```

- spotifyd が起動しているか: `systemctl status spotifyd`
- device_name が一致しているか: `bgmctl devices` で確認
- `lookup_retries` / `lookup_interval_seconds` を増やす

### token refresh 失敗

```
auth error: refresh token invalid (400 Bad Request)
```

refresh token が失効している。`bgmctl auth login` で再認証する。

### 403 PREMIUM_REQUIRED

```
playback rejected: Spotify Premium subscription required
```

Spotify Premium アカウントが必要。Free プランでは再生制御 API が使えない。

### systemd install で権限エラー

```
Error: 'systemd install' requires root privileges (run with sudo)
```

`sudo bgmctl systemd install` で実行する。
