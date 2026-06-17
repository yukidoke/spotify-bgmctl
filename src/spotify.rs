use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::config::Config;
use crate::error::BgmError;
use crate::retry::{retry_request, RetryConfig};
use crate::token::{self, TokenData};

const SPOTIFY_API: &str = "https://api.spotify.com";
const SPOTIFY_ACCOUNTS: &str = "https://accounts.spotify.com";

// ────────────────────────────────────────────────────────────
// Domain types
// ────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Deserialize)]
pub struct Device {
    pub id: Option<String>,
    pub name: String,
    #[serde(rename = "type")]
    pub type_: String,
    pub is_active: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Playlist {
    pub name: String,
    pub uri: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PlaybackState {
    pub device: DeviceInfo,
    pub is_playing: bool,
    pub item: Option<TrackItem>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct DeviceInfo {
    pub name: String,
    pub volume_percent: Option<u8>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TrackItem {
    pub name: String,
    pub artists: Vec<Artist>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Artist {
    pub name: String,
}

// ────────────────────────────────────────────────────────────
// Client
// ────────────────────────────────────────────────────────────

pub struct SpotifyClient {
    http: reqwest::Client,
    config: Config,
    token_path: PathBuf,
    api_base: String,
    accounts_base: String,
    /// In-process token cache: avoids repeated file reads within one command.
    token_cache: Mutex<Option<TokenData>>,
}

impl SpotifyClient {
    pub fn new(config: Config, token_path: PathBuf) -> Self {
        Self {
            http: reqwest::Client::new(),
            config,
            token_path,
            api_base: SPOTIFY_API.to_string(),
            accounts_base: SPOTIFY_ACCOUNTS.to_string(),
            token_cache: Mutex::new(None),
        }
    }

    #[cfg(test)]
    pub fn with_base_urls(
        config: Config,
        token_path: PathBuf,
        api_base: &str,
        accounts_base: &str,
    ) -> Self {
        Self {
            http: reqwest::Client::new(),
            config,
            token_path,
            api_base: api_base.to_string(),
            accounts_base: accounts_base.to_string(),
            token_cache: Mutex::new(None),
        }
    }

    async fn get_valid_token(&self) -> Result<TokenData, BgmError> {
        // Return cached token if still valid.
        {
            let cache = self.token_cache.lock().unwrap();
            if let Some(cached) = &*cache {
                if !cached.is_expired() {
                    return Ok(cached.clone());
                }
            }
        }

        // Cache miss or expired: load from file.
        let token = token::load(&self.token_path)?
            .ok_or_else(|| BgmError::Auth("no token found – run 'bgmctl auth login'".to_string()))?;

        let fresh = if token.is_expired() {
            tracing::info!("access token expired, refreshing");
            self.refresh_token(&token).await?
        } else {
            token
        };

        *self.token_cache.lock().unwrap() = Some(fresh.clone());
        Ok(fresh)
    }

    async fn refresh_token(&self, old: &TokenData) -> Result<TokenData, BgmError> {
        #[derive(Deserialize)]
        struct RefreshResponse {
            access_token: String,
            refresh_token: Option<String>,
            expires_in: u64,
        }

        let params = [
            ("grant_type", "refresh_token"),
            ("refresh_token", old.refresh_token.as_str()),
            ("client_id", self.config.spotify.client_id.as_str()),
        ];

        let accounts_base = &self.accounts_base;
        let http = &self.http;
        let response = retry_request(
            || {
                http.post(format!("{accounts_base}/api/token"))
                    .form(&params)
                    .send()
            },
            &RetryConfig::default(),
        )
        .await
        .map_err(|e| match e {
            BgmError::HttpError { status: 400, .. } => {
                BgmError::Auth("refresh token invalid (400 Bad Request)".to_string())
            }
            other => BgmError::Auth(format!("refresh request failed: {other}")),
        })?;

        let body: RefreshResponse = response
            .json()
            .await
            .map_err(|e| BgmError::Auth(format!("failed to parse refresh response: {e}")))?;

        let new_token = TokenData {
            access_token: body.access_token,
            refresh_token: body
                .refresh_token
                .unwrap_or_else(|| old.refresh_token.clone()),
            expires_at: chrono::Utc::now().timestamp() + body.expires_in as i64,
        };

        token::save(&self.token_path, &new_token)?;
        *self.token_cache.lock().unwrap() = Some(new_token.clone());
        tracing::info!("token refreshed and saved");
        Ok(new_token)
    }

    // ── Devices ────────────────────────────────────────────

    pub async fn get_devices(&self) -> Result<Vec<Device>, BgmError> {
        let token = self.get_valid_token().await?;
        let http = &self.http;
        let url = format!("{}/v1/me/player/devices", self.api_base);

        let response = retry_request(
            || http.get(&url).bearer_auth(&token.access_token).send(),
            &RetryConfig::default(),
        )
        .await?;

        #[derive(Deserialize)]
        struct Response {
            devices: Vec<Device>,
        }

        let body: Response = response
            .json()
            .await
            .map_err(|e| BgmError::Api(format!("failed to parse devices: {e}")))?;

        Ok(body.devices)
    }

    // ── Playlists ──────────────────────────────────────────

    pub async fn get_playlists(&self) -> Result<Vec<Playlist>, BgmError> {
        let token = self.get_valid_token().await?;
        let mut playlists = Vec::new();
        let mut url = Some(format!(
            "{}/v1/me/playlists?limit=50",
            self.api_base
        ));
        let http = &self.http;
        let access_token = &token.access_token;

        while let Some(current_url) = url.take() {
            let cu = current_url.clone();
            let response = retry_request(
                || http.get(&cu).bearer_auth(access_token).send(),
                &RetryConfig::default(),
            )
            .await?;

            #[derive(Deserialize)]
            struct Response {
                items: Vec<PlaylistItem>,
                next: Option<String>,
            }
            #[derive(Deserialize)]
            struct PlaylistItem {
                name: String,
                uri: String,
            }

            let body: Response = response
                .json()
                .await
                .map_err(|e| BgmError::Api(format!("failed to parse playlists: {e}")))?;

            for item in body.items {
                playlists.push(Playlist {
                    name: item.name,
                    uri: item.uri,
                });
            }

            url = body.next;
        }

        Ok(playlists)
    }

    // ── Playback ───────────────────────────────────────────

    pub async fn set_shuffle(&self, device_id: &str, state: bool) -> Result<(), BgmError> {
        let token = self.get_valid_token().await?;
        let http = &self.http;
        let url = format!(
            "{}/v1/me/player/shuffle?state={state}&device_id={device_id}",
            self.api_base
        );

        retry_request(
            || http.put(&url).bearer_auth(&token.access_token).send(),
            &RetryConfig::default(),
        )
        .await?;

        Ok(())
    }

    pub async fn play(&self, device_id: &str, playlist_uri: &str) -> Result<(), BgmError> {
        let token = self.get_valid_token().await?;
        let http = &self.http;
        let url = format!(
            "{}/v1/me/player/play?device_id={device_id}",
            self.api_base
        );

        #[derive(Serialize)]
        struct Body<'a> {
            context_uri: &'a str,
        }

        let result = retry_request(
            || {
                http.put(&url)
                    .bearer_auth(&token.access_token)
                    .json(&Body {
                        context_uri: playlist_uri,
                    })
                    .send()
            },
            &RetryConfig::default(),
        )
        .await;

        match result {
            Ok(_) => Ok(()),
            Err(BgmError::HttpError { status: 403, ref body })
                if body.contains("PREMIUM_REQUIRED") =>
            {
                Err(BgmError::PlaybackRejected(
                    "Spotify Premium subscription required".to_string(),
                ))
            }
            Err(e) => Err(e),
        }
    }

    pub async fn set_volume(&self, device_id: &str, volume: u8) -> Result<(), BgmError> {
        let token = self.get_valid_token().await?;
        let http = &self.http;
        let url = format!(
            "{}/v1/me/player/volume?volume_percent={volume}&device_id={device_id}",
            self.api_base
        );

        retry_request(
            || http.put(&url).bearer_auth(&token.access_token).send(),
            &RetryConfig::default(),
        )
        .await?;

        Ok(())
    }

    pub async fn pause(&self) -> Result<(), BgmError> {
        let token = self.get_valid_token().await?;
        let http = &self.http;
        let url = format!("{}/v1/me/player/pause", self.api_base);

        let result = retry_request(
            || http.put(&url).bearer_auth(&token.access_token).send(),
            &RetryConfig::default(),
        )
        .await;

        match result {
            Ok(_) => Ok(()),
            Err(BgmError::HttpError { status: 403, .. }) => {
                // 403 = already paused or no active device; treat as success
                tracing::warn!("pause returned 403 – already stopped, ignoring");
                Ok(())
            }
            Err(e) => Err(e),
        }
    }

    pub async fn get_status(&self) -> Result<Option<PlaybackState>, BgmError> {
        let token = self.get_valid_token().await?;
        let http = &self.http;
        let url = format!("{}/v1/me/player", self.api_base);

        let response = retry_request(
            || http.get(&url).bearer_auth(&token.access_token).send(),
            &RetryConfig::default(),
        )
        .await?;

        if response.status() == reqwest::StatusCode::NO_CONTENT {
            return Ok(None);
        }

        let state: PlaybackState = response
            .json()
            .await
            .map_err(|e| BgmError::Api(format!("failed to parse status: {e}")))?;

        Ok(Some(state))
    }
}

// ────────────────────────────────────────────────────────────
// Device lookup helper
// ────────────────────────────────────────────────────────────

pub fn find_device_by_name<'a>(devices: &'a [Device], name: &str) -> Option<&'a Device> {
    devices.iter().find(|d| d.name == name)
}

// ────────────────────────────────────────────────────────────
// Device lookup with retries
// ────────────────────────────────────────────────────────────

pub async fn find_device_with_retries(
    client: &SpotifyClient,
    name: &str,
    retries: u32,
    interval_secs: u64,
) -> Result<Device, BgmError> {
    for attempt in 0..=retries {
        let devices = client.get_devices().await?;
        if let Some(dev) = find_device_by_name(&devices, name) {
            return Ok(dev.clone());
        }
        if attempt < retries {
            tracing::warn!(
                attempt = attempt + 1,
                max = retries,
                "device '{}' not found, retrying",
                name
            );
            tokio::time::sleep(tokio::time::Duration::from_secs(interval_secs)).await;
        }
    }
    Err(BgmError::DeviceNotFound(format!(
        "device '{}' not found after {} retries",
        name, retries
    )))
}

// ────────────────────────────────────────────────────────────
// Command handlers
// ────────────────────────────────────────────────────────────

pub async fn cmd_devices(config_path: &Path, token_path: &Path) -> Result<(), BgmError> {
    let config = Config::load(config_path)?;
    let client = SpotifyClient::new(config, token_path.to_path_buf());
    let devices = client.get_devices().await?;

    for dev in &devices {
        println!("{}", dev.name);
        if let Some(id) = &dev.id {
            println!("  id: {id}");
        }
        println!("  type: {}", dev.type_);
        println!("  active: {}", dev.is_active);
        println!();
    }

    Ok(())
}

pub async fn cmd_playlists(config_path: &Path, token_path: &Path) -> Result<(), BgmError> {
    let config = Config::load(config_path)?;
    let client = SpotifyClient::new(config, token_path.to_path_buf());
    let playlists = client.get_playlists().await?;

    for pl in &playlists {
        println!("{}", pl.name);
        println!("  {}", pl.uri);
        println!();
    }

    Ok(())
}

pub async fn cmd_start(
    config_path: &Path,
    token_path: &Path,
    scheduled: bool,
) -> Result<(), BgmError> {
    let config = Config::load(config_path)?;

    if scheduled {
        let now = chrono::Utc::now();
        if !crate::schedule::is_within_schedule(&config.schedule, now) {
            tracing::info!("outside scheduled window, skipping playback");
            return Ok(());
        }
    }

    let retries = config.device.lookup_retries;
    let interval = config.device.lookup_interval_seconds;
    let device_name = config.spotify.device_name.clone();
    let playlist_uri = config.playback.playlist_uri.clone();
    let shuffle = config.playback.shuffle;
    let volume = config.playback.volume_percent;

    let client = SpotifyClient::new(config, token_path.to_path_buf());

    let device = find_device_with_retries(&client, &device_name, retries, interval).await?;
    let device_id = device
        .id
        .as_deref()
        .ok_or_else(|| BgmError::DeviceNotFound("device has no id".to_string()))?;

    tracing::info!("setting shuffle={shuffle} on device '{device_name}'");
    client.set_shuffle(device_id, shuffle).await?;

    tracing::info!("playing playlist on '{device_name}'");
    client.play(device_id, &playlist_uri).await?;

    tracing::info!("setting volume to {volume}");
    client.set_volume(device_id, volume).await?;

    tracing::info!("start: done");
    Ok(())
}

pub async fn cmd_stop(
    config_path: &Path,
    token_path: &Path,
    scheduled: bool,
) -> Result<(), BgmError> {
    let config = Config::load(config_path)?;

    // stop --scheduled always pauses (safety-first: never skip the stop)
    let _ = scheduled;

    let device_name = config.spotify.device_name.clone();
    let client = SpotifyClient::new(config, token_path.to_path_buf());

    // No retries: if device is absent, nothing is playing → success.
    match find_device_with_retries(&client, &device_name, 0, 0).await {
        Err(BgmError::DeviceNotFound(_)) => {
            tracing::warn!("device not found during stop, assuming already stopped");
            return Ok(());
        }
        Err(e) => return Err(e),
        Ok(_) => {}
    }

    client.pause().await?;
    tracing::info!("stop: paused");
    Ok(())
}

pub async fn cmd_status(config_path: &Path, token_path: &Path) -> Result<(), BgmError> {
    let config = Config::load(config_path)?;
    let client = SpotifyClient::new(config, token_path.to_path_buf());

    match client.get_status().await? {
        None => println!("not playing"),
        Some(state) => {
            println!("device: {}", state.device.name);
            println!("playing: {}", state.is_playing);
            if let Some(track) = &state.item {
                println!("track: {}", track.name);
                let artists: Vec<&str> = track.artists.iter().map(|a| a.name.as_str()).collect();
                println!("artist: {}", artists.join(", "));
            }
            if let Some(vol) = state.device.volume_percent {
                println!("volume: {vol}");
            }
        }
    }

    Ok(())
}

// ────────────────────────────────────────────────────────────
// Tests
// ────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::*;
    use crate::token::TokenData;
    use tempfile::tempdir;
    use wiremock::matchers::{header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn test_config(device_name: &str) -> Config {
        Config {
            spotify: SpotifyConfig {
                client_id: "cid".to_string(),
                device_name: device_name.to_string(),
            },
            auth: AuthConfig { listen_port: 8888 },
            playback: PlaybackConfig {
                playlist_uri: "spotify:playlist:test".to_string(),
                shuffle: true,
                volume_percent: 35,
            },
            schedule: ScheduleConfig::default(),
            device: DeviceConfig {
                lookup_retries: 1,
                lookup_interval_seconds: 0,
            },
        }
    }

    fn save_fresh_token(path: &std::path::Path) {
        let token = TokenData {
            access_token: "token123".to_string(),
            refresh_token: "refresh123".to_string(),
            expires_at: chrono::Utc::now().timestamp() + 3600,
        };
        token::save(path, &token).unwrap();
    }

    fn save_expired_token(path: &std::path::Path) {
        let token = TokenData {
            access_token: "old_token".to_string(),
            refresh_token: "refresh123".to_string(),
            expires_at: chrono::Utc::now().timestamp() - 100,
        };
        token::save(path, &token).unwrap();
    }

    // ── Authorization header ─────────────────────────────

    #[tokio::test]
    async fn test_bearer_token_in_header() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/me/player/devices"))
            .and(header("Authorization", "Bearer token123"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "devices": []
            })))
            .mount(&server)
            .await;

        let dir = tempdir().unwrap();
        let token_path = dir.path().join("token.json");
        save_fresh_token(&token_path);

        let client =
            SpotifyClient::with_base_urls(test_config("dev"), token_path, &server.uri(), "");
        let devices = client.get_devices().await.unwrap();
        assert!(devices.is_empty());
    }

    // ── Token cache ──────────────────────────────────────

    #[tokio::test]
    async fn test_token_cached_across_calls() {
        let server = MockServer::start().await;
        // Two API calls should both succeed with the same token, reading the file only once.
        Mock::given(method("GET"))
            .and(path("/v1/me/player/devices"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "devices": []
            })))
            .expect(2)
            .mount(&server)
            .await;

        let dir = tempdir().unwrap();
        let token_path = dir.path().join("token.json");
        save_fresh_token(&token_path);

        let client =
            SpotifyClient::with_base_urls(test_config("dev"), token_path, &server.uri(), "");

        // Two calls; token file still contains the original — no refresh needed.
        client.get_devices().await.unwrap();
        client.get_devices().await.unwrap();

        server.verify().await;
    }

    // ── Token refresh ────────────────────────────────────

    #[tokio::test]
    async fn test_expired_token_triggers_refresh() {
        let api_server = MockServer::start().await;
        let accounts_server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/api/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "access_token": "new_access",
                "refresh_token": "new_refresh",
                "expires_in": 3600
            })))
            .expect(1)
            .mount(&accounts_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/v1/me/player/devices"))
            .and(header("Authorization", "Bearer new_access"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "devices": []
            })))
            .expect(1)
            .mount(&api_server)
            .await;

        let dir = tempdir().unwrap();
        let token_path = dir.path().join("token.json");
        save_expired_token(&token_path);

        let client = SpotifyClient::with_base_urls(
            test_config("dev"),
            token_path.clone(),
            &api_server.uri(),
            &accounts_server.uri(),
        );
        client.get_devices().await.unwrap();

        api_server.verify().await;
        accounts_server.verify().await;

        // Token file should be updated
        let saved = token::load(&token_path).unwrap().unwrap();
        assert_eq!(saved.access_token, "new_access");
    }

    // ── Refresh token ────────────────────────────────────

    #[tokio::test]
    async fn test_refresh_updates_token_file() {
        let accounts_server = MockServer::start().await;
        let api_server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/api/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "access_token": "refreshed",
                "expires_in": 3600
            })))
            .mount(&accounts_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/v1/me/player/devices"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "devices": []
            })))
            .mount(&api_server)
            .await;

        let dir = tempdir().unwrap();
        let token_path = dir.path().join("token.json");
        save_expired_token(&token_path);

        let client = SpotifyClient::with_base_urls(
            test_config("dev"),
            token_path.clone(),
            &api_server.uri(),
            &accounts_server.uri(),
        );
        client.get_devices().await.unwrap();

        let saved = token::load(&token_path).unwrap().unwrap();
        assert_eq!(saved.access_token, "refreshed");
    }

    #[tokio::test]
    async fn test_invalid_refresh_token_is_error() {
        let accounts_server = MockServer::start().await;
        let api_server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/api/token"))
            .respond_with(ResponseTemplate::new(400))
            .mount(&accounts_server)
            .await;

        let dir = tempdir().unwrap();
        let token_path = dir.path().join("token.json");
        save_expired_token(&token_path);

        let client = SpotifyClient::with_base_urls(
            test_config("dev"),
            token_path,
            &api_server.uri(),
            &accounts_server.uri(),
        );
        let result = client.get_devices().await;

        assert!(matches!(result, Err(BgmError::Auth(_))), "expected Auth error, got {result:?}");
    }

    // ── Devices ──────────────────────────────────────────

    #[tokio::test]
    async fn test_parse_devices_response() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/me/player/devices"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "devices": [
                    {
                        "id": "abc",
                        "name": "proxmox-speaker",
                        "type": "Computer",
                        "is_active": false
                    }
                ]
            })))
            .mount(&server)
            .await;

        let dir = tempdir().unwrap();
        let token_path = dir.path().join("token.json");
        save_fresh_token(&token_path);

        let client =
            SpotifyClient::with_base_urls(test_config("proxmox-speaker"), token_path, &server.uri(), "");
        let devices = client.get_devices().await.unwrap();

        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].name, "proxmox-speaker");
    }

    #[tokio::test]
    async fn test_empty_devices() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/me/player/devices"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "devices": []
            })))
            .mount(&server)
            .await;

        let dir = tempdir().unwrap();
        let token_path = dir.path().join("token.json");
        save_fresh_token(&token_path);

        let client =
            SpotifyClient::with_base_urls(test_config("dev"), token_path, &server.uri(), "");
        let devices = client.get_devices().await.unwrap();

        assert!(devices.is_empty());
    }

    // ── find_device_by_name ──────────────────────────────

    #[test]
    fn test_find_device_by_name_found() {
        let devices = vec![
            Device {
                id: Some("id1".to_string()),
                name: "proxmox-speaker".to_string(),
                type_: "Computer".to_string(),
                is_active: false,
            },
            Device {
                id: Some("id2".to_string()),
                name: "Pixel".to_string(),
                type_: "Smartphone".to_string(),
                is_active: true,
            },
        ];

        let found = find_device_by_name(&devices, "proxmox-speaker");
        assert!(found.is_some());
        assert_eq!(found.unwrap().id.as_deref(), Some("id1"));
    }

    #[test]
    fn test_find_device_by_name_not_found() {
        let devices = vec![Device {
            id: Some("id1".to_string()),
            name: "other".to_string(),
            type_: "Computer".to_string(),
            is_active: false,
        }];
        assert!(find_device_by_name(&devices, "proxmox-speaker").is_none());
    }

    #[test]
    fn test_find_device_case_sensitive() {
        let devices = vec![Device {
            id: Some("id1".to_string()),
            name: "Proxmox-Speaker".to_string(),
            type_: "Computer".to_string(),
            is_active: false,
        }];
        assert!(find_device_by_name(&devices, "proxmox-speaker").is_none());
        assert!(find_device_by_name(&devices, "Proxmox-Speaker").is_some());
    }

    // ── Device lookup retries ────────────────────────────

    #[tokio::test]
    async fn test_device_lookup_found_first_try() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/me/player/devices"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "devices": [{"id": "abc", "name": "target", "type": "Computer", "is_active": false}]
            })))
            .expect(1)
            .mount(&server)
            .await;

        let dir = tempdir().unwrap();
        let token_path = dir.path().join("token.json");
        save_fresh_token(&token_path);

        let client =
            SpotifyClient::with_base_urls(test_config("target"), token_path, &server.uri(), "");
        let dev = find_device_with_retries(&client, "target", 3, 0).await.unwrap();
        assert_eq!(dev.name, "target");
        server.verify().await;
    }

    #[tokio::test]
    async fn test_device_lookup_retries_until_found() {
        let server = MockServer::start().await;
        // First 2 calls return empty, 3rd returns the device
        Mock::given(method("GET"))
            .and(path("/v1/me/player/devices"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "devices": []
            })))
            .up_to_n_times(2)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/v1/me/player/devices"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "devices": [{"id": "abc", "name": "target", "type": "Computer", "is_active": false}]
            })))
            .mount(&server)
            .await;

        let dir = tempdir().unwrap();
        let token_path = dir.path().join("token.json");
        save_fresh_token(&token_path);

        let client =
            SpotifyClient::with_base_urls(test_config("target"), token_path, &server.uri(), "");
        let dev = find_device_with_retries(&client, "target", 5, 0).await.unwrap();
        assert_eq!(dev.name, "target");

        let reqs = server.received_requests().await.unwrap();
        assert_eq!(reqs.len(), 3);
    }

    #[tokio::test]
    async fn test_device_lookup_exhausts_retries() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/me/player/devices"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "devices": []
            })))
            .mount(&server)
            .await;

        let dir = tempdir().unwrap();
        let token_path = dir.path().join("token.json");
        save_fresh_token(&token_path);

        let client =
            SpotifyClient::with_base_urls(test_config("target"), token_path, &server.uri(), "");
        let result = find_device_with_retries(&client, "target", 3, 0).await;

        assert!(matches!(result, Err(BgmError::DeviceNotFound(_))));
        let reqs = server.received_requests().await.unwrap();
        assert_eq!(reqs.len(), 4); // initial + 3 retries
    }

    // ── Shuffle ──────────────────────────────────────────

    #[tokio::test]
    async fn test_shuffle_true_called() {
        let server = MockServer::start().await;
        Mock::given(method("PUT"))
            .and(path("/v1/me/player/shuffle"))
            .and(query_param("state", "true"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;

        let dir = tempdir().unwrap();
        let token_path = dir.path().join("token.json");
        save_fresh_token(&token_path);

        let client =
            SpotifyClient::with_base_urls(test_config("dev"), token_path, &server.uri(), "");
        client.set_shuffle("device_id", true).await.unwrap();
        server.verify().await;
    }

    #[tokio::test]
    async fn test_shuffle_false_called() {
        let server = MockServer::start().await;
        Mock::given(method("PUT"))
            .and(path("/v1/me/player/shuffle"))
            .and(query_param("state", "false"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;

        let dir = tempdir().unwrap();
        let token_path = dir.path().join("token.json");
        save_fresh_token(&token_path);

        let client =
            SpotifyClient::with_base_urls(test_config("dev"), token_path, &server.uri(), "");
        client.set_shuffle("device_id", false).await.unwrap();
        server.verify().await;
    }

    // ── Play ─────────────────────────────────────────────

    #[tokio::test]
    async fn test_play_403_premium_required_is_playback_rejected() {
        let server = MockServer::start().await;
        Mock::given(method("PUT"))
            .and(path("/v1/me/player/play"))
            .respond_with(
                ResponseTemplate::new(403).set_body_json(serde_json::json!({
                    "error": {
                        "status": 403,
                        "message": "Player command failed: Premium required",
                        "reason": "PREMIUM_REQUIRED"
                    }
                })),
            )
            .mount(&server)
            .await;

        let dir = tempdir().unwrap();
        let token_path = dir.path().join("token.json");
        save_fresh_token(&token_path);

        let client =
            SpotifyClient::with_base_urls(test_config("dev"), token_path, &server.uri(), "");
        let result = client.play("device_id", "spotify:playlist:test").await;
        assert!(
            matches!(result, Err(BgmError::PlaybackRejected(_))),
            "expected PlaybackRejected, got {result:?}"
        );
    }

    #[tokio::test]
    async fn test_play_403_other_is_http_error() {
        let server = MockServer::start().await;
        Mock::given(method("PUT"))
            .and(path("/v1/me/player/play"))
            .respond_with(
                ResponseTemplate::new(403).set_body_json(serde_json::json!({
                    "error": {"status": 403, "message": "Forbidden", "reason": "NOT_PLAYING_LOCALLY"}
                })),
            )
            .mount(&server)
            .await;

        let dir = tempdir().unwrap();
        let token_path = dir.path().join("token.json");
        save_fresh_token(&token_path);

        let client =
            SpotifyClient::with_base_urls(test_config("dev"), token_path, &server.uri(), "");
        let result = client.play("device_id", "spotify:playlist:test").await;
        assert!(
            matches!(result, Err(BgmError::HttpError { status: 403, .. })),
            "expected HttpError(403), got {result:?}"
        );
    }

    #[tokio::test]
    async fn test_play_called_with_correct_body() {
        let server = MockServer::start().await;
        Mock::given(method("PUT"))
            .and(path("/v1/me/player/play"))
            .and(query_param("device_id", "mydevice"))
            .and(wiremock::matchers::body_json(serde_json::json!({
                "context_uri": "spotify:playlist:test"
            })))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;

        let dir = tempdir().unwrap();
        let token_path = dir.path().join("token.json");
        save_fresh_token(&token_path);

        let client =
            SpotifyClient::with_base_urls(test_config("dev"), token_path, &server.uri(), "");
        client.play("mydevice", "spotify:playlist:test").await.unwrap();
        server.verify().await;
    }

    // ── Volume ───────────────────────────────────────────

    #[tokio::test]
    async fn test_set_volume() {
        let server = MockServer::start().await;
        Mock::given(method("PUT"))
            .and(path("/v1/me/player/volume"))
            .and(query_param("volume_percent", "35"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;

        let dir = tempdir().unwrap();
        let token_path = dir.path().join("token.json");
        save_fresh_token(&token_path);

        let client =
            SpotifyClient::with_base_urls(test_config("dev"), token_path, &server.uri(), "");
        client.set_volume("device_id", 35).await.unwrap();
        server.verify().await;
    }

    // ── Pause ────────────────────────────────────────────

    #[tokio::test]
    async fn test_pause_called() {
        let server = MockServer::start().await;
        Mock::given(method("PUT"))
            .and(path("/v1/me/player/pause"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;

        let dir = tempdir().unwrap();
        let token_path = dir.path().join("token.json");
        save_fresh_token(&token_path);

        let client =
            SpotifyClient::with_base_urls(test_config("dev"), token_path, &server.uri(), "");
        client.pause().await.unwrap();
        server.verify().await;
    }

    #[tokio::test]
    async fn test_pause_403_is_ok() {
        let server = MockServer::start().await;
        Mock::given(method("PUT"))
            .and(path("/v1/me/player/pause"))
            .respond_with(ResponseTemplate::new(403))
            .mount(&server)
            .await;

        let dir = tempdir().unwrap();
        let token_path = dir.path().join("token.json");
        save_fresh_token(&token_path);

        let client =
            SpotifyClient::with_base_urls(test_config("dev"), token_path, &server.uri(), "");
        // Should NOT return error for 403
        assert!(client.pause().await.is_ok());
    }

    // ── Status ───────────────────────────────────────────

    #[tokio::test]
    async fn test_status_204_returns_none() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/me/player"))
            .respond_with(ResponseTemplate::new(204))
            .mount(&server)
            .await;

        let dir = tempdir().unwrap();
        let token_path = dir.path().join("token.json");
        save_fresh_token(&token_path);

        let client =
            SpotifyClient::with_base_urls(test_config("dev"), token_path, &server.uri(), "");
        let status = client.get_status().await.unwrap();
        assert!(status.is_none());
    }

    #[tokio::test]
    async fn test_status_200_parses() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/me/player"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "device": {"name": "proxmox-speaker", "volume_percent": 35},
                "is_playing": true,
                "item": {
                    "name": "Some Track",
                    "artists": [{"name": "Some Artist"}]
                }
            })))
            .mount(&server)
            .await;

        let dir = tempdir().unwrap();
        let token_path = dir.path().join("token.json");
        save_fresh_token(&token_path);

        let client =
            SpotifyClient::with_base_urls(test_config("dev"), token_path, &server.uri(), "");
        let status = client.get_status().await.unwrap().unwrap();
        assert_eq!(status.device.name, "proxmox-speaker");
        assert!(status.is_playing);
        let track = status.item.unwrap();
        assert_eq!(track.name, "Some Track");
        assert_eq!(track.artists[0].name, "Some Artist");
    }

    // ── Playlists pagination ─────────────────────────────

    #[tokio::test]
    async fn test_playlists_pagination() {
        let server = MockServer::start().await;

        // First page
        let page2_url = format!("{}/v1/me/playlists?limit=50&offset=50", server.uri());
        Mock::given(method("GET"))
            .and(path("/v1/me/playlists"))
            .and(query_param("limit", "50"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "items": [{"name": "Playlist1", "uri": "spotify:playlist:1"}],
                "next": page2_url
            })))
            .up_to_n_times(1)
            .mount(&server)
            .await;

        // Second page (next is null)
        Mock::given(method("GET"))
            .and(path("/v1/me/playlists"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "items": [{"name": "Playlist2", "uri": "spotify:playlist:2"}],
                "next": null
            })))
            .mount(&server)
            .await;

        let dir = tempdir().unwrap();
        let token_path = dir.path().join("token.json");
        save_fresh_token(&token_path);

        let client =
            SpotifyClient::with_base_urls(test_config("dev"), token_path, &server.uri(), "");
        let playlists = client.get_playlists().await.unwrap();

        assert_eq!(playlists.len(), 2);
        assert_eq!(playlists[0].name, "Playlist1");
        assert_eq!(playlists[1].name, "Playlist2");
    }
}
