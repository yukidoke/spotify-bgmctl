# bgmctl 仕様

## 目的

Linux 上で spotifyd を常駐させ、指定時刻に Spotify のプレイリストを BGM として再生・停止する。

常駐デーモンは自作しない。自作するのは Spotify Web API を叩く CLI であり、スケジュール実行は systemd timer に任せる。

## 全体構成

```
Linux host
  ├─ spotifyd.service        Spotify Connect 受信機 (ALSA → USB DAC → Speaker)
  ├─ bgmctl                  Spotify Web API を操作する CLI
  └─ systemd timers
       ├─ bgm-start.timer → bgmctl start --scheduled
       └─ bgm-stop.timer  → bgmctl stop --scheduled
```

## 前提

- Spotify Premium アカウント
- spotifyd が起動し、Spotify Connect デバイスとして見えている
- ALSA / USB DAC 経由で音声出力できる

## 非目標

Web UI、曲検索、キュー編集、複数アカウント、複数部屋、YouTube 対応、推薦、時間帯別音量調整。

---

## 設定ファイル

### `/etc/bgmctl/config.toml`

```toml
[spotify]
client_id = "xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx"
device_name = "proxmox-speaker"       # spotifyd 側と一致させる

[auth]
listen_port = 8888                    # default: 8888

[playback]
playlist_uri = "spotify:playlist:xxxxxxxxxxxxxxxxxxxxxx"
shuffle = true                        # default: true
volume_percent = 35                   # 0-100

[schedule]
timezone = "Asia/Tokyo"               # default: Asia/Tokyo
start = "08:30"                       # HH:MM
end = "22:30"
days = ["mon", "tue", "wed", "thu", "fri"]  # 省略時: 毎日

[device]
lookup_retries = 12                   # default: 12
lookup_interval_seconds = 5           # default: 5
```

`client_secret` は不要。OAuth PKCE Authorization Code Flow を使う。

### バリデーション

- `volume_percent`: 0-100
- `days`: mon/tue/wed/thu/fri/sat/sun のみ
- `timezone`: chrono-tz でパース可能な IANA タイムゾーン
- `start` / `end`: HH:MM 形式 (00:00-23:59)

---

## Token

`/var/lib/bgmctl/token.json` に保存。config とは別ファイル。

```json
{
  "access_token": "...",
  "refresh_token": "...",
  "expires_at": 1790000000
}
```

書き込みはアトミック: tmp 書き出し → fsync → rename。

期限判定は 60 秒の安全マージンを持つ (expires_at - 60 で期限切れとみなす)。

---

## OAuth

PKCE 拡張付き Authorization Code Flow。`client_secret` 不要。

### Scope

```
user-read-playback-state
user-modify-playback-state
playlist-read-private
playlist-read-collaborative
```

### Redirect URI

```
http://127.0.0.1:{listen_port}/callback
```

Spotify Developer Dashboard にも同じ URI を登録する。

---

## CLI コマンド

### `bgmctl auth login`

1. code_verifier / code_challenge (S256) を生成
2. OAuth URL を stdout に表示
3. listen_port で callback サーバーを起動
4. callback で authorization code を受信
5. code_verifier と共に token エンドポイントへ送信
6. token.json に保存

callback サーバーは 1 回受信で終了。60 秒タイムアウト。

ヘッドレス環境では SSH ポートフォワード (`ssh -L 8888:127.0.0.1:8888`) で callback を転送する。

### `bgmctl devices`

`GET /v1/me/player/devices` でデバイス一覧を stdout に表示。

### `bgmctl playlists`

`GET /v1/me/playlists` でプレイリスト一覧を stdout に表示。ページネーションで全件取得する。

### `bgmctl start [--scheduled]`

1. token 読み込み (期限切れなら refresh)
2. デバイス検索 (見つからなければ `lookup_retries` 回リトライ)
3. shuffle 設定
4. playlist_uri を再生 (`PUT /v1/me/player/play`)
5. volume 設定 (再生後に設定 — API は active device にのみ有効)

`--scheduled`: 現在時刻が schedule 範囲外なら何もせず exit 0。

### `bgmctl stop [--scheduled]`

1. デバイス検索 (リトライなし — 不在なら再生していないと見なし exit 0)
2. pause (`PUT /v1/me/player/pause`)
   - 403 (既に停止中) → exit 0

`--scheduled` でも常に pause を実行する。止め漏れ防止優先。

### `bgmctl status`

`GET /v1/me/player` で再生状態を stdout に表示。204 → "not playing"。

### `bgmctl systemd install`

config から 4 ファイルを `/etc/systemd/system/` に生成し `daemon-reload` を実行。root 必須。冪等。

---

## グローバルオプション

| オプション | デフォルト |
|-----------|-----------|
| `--config` | `/etc/bgmctl/config.toml` |
| `--token` | `/var/lib/bgmctl/token.json` |

---

## API リトライ

- 5xx: 指数バックオフ (1s, 2s, 4s)、最大 3 回
- 429: Retry-After ヘッダー秒数を待機、最大 3 回
- 4xx (429 以外): リトライなし、即エラー

---

## systemd unit

### Service

- `bgm-start.service`: `bgmctl start --scheduled` (After=spotifyd.service)
- `bgm-stop.service`: `bgmctl stop --scheduled`
- 共通: Type=oneshot, User=bgm, Group=bgm

### Timer

- `bgm-start.timer`: Persistent=false (復帰時に突然再生しない)
- `bgm-stop.timer`: Persistent=true (復帰時に確実に停止する)

OnCalendar 形式:

```
{曜日} *-*-* {HH:MM}:00 {timezone}
```

- 曜日はカンマ区切り (`Mon,Tue,Wed,Thu,Fri`)
- 全曜日または days 省略時は曜日指定なし
- timezone は config.timezone をそのまま埋め込む

`--scheduled` 側にも曜日・時刻チェックを残す (defense in depth)。

---

## 多重起動防止

`/var/lock/bgmctl.lock` に flock (advisory lock)。`start` / `stop` で取得。クラッシュ時は自動解放。

---

## 終了コード

| コード | 意味 |
|--------|------|
| 0 | 成功 |
| 1 | 設定エラー |
| 2 | デバイス未検出 |
| 3 | 認証/token エラー |
| 4 | Spotify API エラー |
| 5 | Premium 必須 |
| 6 | lock 競合 |

---

## ログ

- 出力先: stderr (systemd 経由で journal に記録)
- レベル制御: 環境変数 `BGMCTL_LOG` (default: info)
- stdout は表示系コマンド (status / devices / playlists) の出力のみ
