use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use rand::RngCore;
use sha2::{Digest, Sha256};
use std::path::Path;

use crate::config::Config;
use crate::error::BgmError;
use crate::token::{self, TokenData};

pub fn generate_pkce_pair() -> (String, String) {
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    let verifier = URL_SAFE_NO_PAD.encode(bytes);

    let mut hasher = Sha256::new();
    hasher.update(verifier.as_bytes());
    let digest = hasher.finalize();
    let challenge = URL_SAFE_NO_PAD.encode(digest);

    (verifier, challenge)
}

pub fn build_auth_url(config: &Config, code_challenge: &str, accounts_base: &str) -> String {
    let redirect_uri = format!("http://127.0.0.1:{}/callback", config.auth.listen_port);
    let scope = "user-read-playback-state user-modify-playback-state \
                 playlist-read-private playlist-read-collaborative";

    let mut url = url::Url::parse(&format!("{accounts_base}/authorize"))
        .expect("accounts_base must be a valid URL");
    url.query_pairs_mut()
        .append_pair("client_id", &config.spotify.client_id)
        .append_pair("response_type", "code")
        .append_pair("redirect_uri", &redirect_uri)
        .append_pair("scope", scope)
        .append_pair("code_challenge", code_challenge)
        .append_pair("code_challenge_method", "S256");
    url.to_string()
}

/// Listen on `port` for a single OAuth callback, with a 60-second timeout.
/// Returns the authorization code.
pub async fn wait_for_callback(port: u16) -> Result<String, BgmError> {
    use tokio::net::TcpListener;

    let listener = TcpListener::bind(format!("127.0.0.1:{port}"))
        .await
        .map_err(|e| BgmError::Auth(format!("failed to bind callback server: {e}")))?;

    wait_for_callback_on(listener).await
}

async fn wait_for_callback_on(listener: tokio::net::TcpListener) -> Result<String, BgmError> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::time::{timeout, Duration};

    let accept_future = async {
        let (mut stream, _) = listener
            .accept()
            .await
            .map_err(|e| BgmError::Auth(format!("accept error: {e}")))?;

        let (reader, mut writer) = stream.split();
        let mut reader = BufReader::new(reader);
        let mut request_line = String::new();
        reader
            .read_line(&mut request_line)
            .await
            .map_err(|e| BgmError::Auth(format!("read error: {e}")))?;

        let code = extract_code_from_request(&request_line).ok_or_else(|| {
            BgmError::Auth("no authorization code in callback".to_string())
        })?;

        let response = "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\n\r\n\
                        Authorization successful. You may close this tab.";
        writer
            .write_all(response.as_bytes())
            .await
            .map_err(|e| BgmError::Auth(format!("write error: {e}")))?;

        Ok::<String, BgmError>(code)
    };

    timeout(Duration::from_secs(60), accept_future)
        .await
        .map_err(|_| BgmError::Auth("timed out waiting for OAuth callback".to_string()))?
}

fn extract_code_from_request(request_line: &str) -> Option<String> {
    // "GET /callback?code=xxx&state=yyy HTTP/1.1"
    let path = request_line.split_whitespace().nth(1)?;
    let dummy = format!("http://localhost{path}");
    let parsed = url::Url::parse(&dummy).ok()?;
    parsed
        .query_pairs()
        .find(|(k, _)| k == "code")
        .map(|(_, v)| v.into_owned())
}

#[derive(serde::Deserialize)]
struct TokenResponse {
    access_token: String,
    refresh_token: String,
    expires_in: u64,
}

pub async fn exchange_code(
    config: &Config,
    code: &str,
    verifier: &str,
    accounts_base: &str,
) -> Result<TokenData, BgmError> {
    let redirect_uri = format!("http://127.0.0.1:{}/callback", config.auth.listen_port);

    let params = [
        ("grant_type", "authorization_code"),
        ("code", code),
        ("redirect_uri", &redirect_uri),
        ("client_id", &config.spotify.client_id),
        ("code_verifier", verifier),
    ];

    let client = reqwest::Client::new();
    let response = client
        .post(format!("{accounts_base}/api/token"))
        .form(&params)
        .send()
        .await
        .map_err(|e| BgmError::Auth(format!("token request failed: {e}")))?;

    if !response.status().is_success() {
        let status = response.status();
        return Err(BgmError::Auth(format!("token endpoint returned {status}")));
    }

    let body: TokenResponse = response
        .json()
        .await
        .map_err(|e| BgmError::Auth(format!("failed to parse token response: {e}")))?;

    Ok(TokenData {
        access_token: body.access_token,
        refresh_token: body.refresh_token,
        expires_at: chrono::Utc::now().timestamp() + body.expires_in as i64,
    })
}

pub async fn cmd_login(config_path: &Path, token_path: &Path) -> Result<(), BgmError> {
    cmd_login_with_urls(
        config_path,
        token_path,
        "https://accounts.spotify.com",
    )
    .await
}

pub async fn cmd_login_with_urls(
    config_path: &Path,
    token_path: &Path,
    accounts_base: &str,
) -> Result<(), BgmError> {
    let config = Config::load(config_path)?;
    let (verifier, challenge) = generate_pkce_pair();
    let auth_url = build_auth_url(&config, &challenge, accounts_base);

    println!("Open this URL in your browser:");
    println!("{auth_url}");
    println!();
    println!("Waiting for callback on port {}...", config.auth.listen_port);

    let code = wait_for_callback(config.auth.listen_port).await?;
    let token = exchange_code(&config, &code, &verifier, accounts_base).await?;
    token::save(token_path, &token)?;

    println!("Authentication successful. Token saved.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_pkce_verifier_length() {
        let (verifier, _) = generate_pkce_pair();
        // base64url of 32 bytes = 43 chars
        assert!(
            verifier.len() >= 43 && verifier.len() <= 128,
            "verifier length: {}",
            verifier.len()
        );
    }

    #[test]
    fn test_pkce_verifier_url_safe() {
        let (verifier, _) = generate_pkce_pair();
        assert!(
            verifier
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '~')),
            "verifier contains non-URL-safe chars: {verifier}"
        );
    }

    #[test]
    fn test_pkce_challenge_is_sha256_base64url() {
        let (verifier, challenge) = generate_pkce_pair();
        let mut hasher = Sha256::new();
        hasher.update(verifier.as_bytes());
        let digest = hasher.finalize();
        let expected = URL_SAFE_NO_PAD.encode(digest);
        assert_eq!(challenge, expected);
    }

    #[test]
    fn test_auth_url_contains_required_params() {
        use crate::config::*;
        let config = Config {
            spotify: SpotifyConfig {
                client_id: "myclient".to_string(),
                device_name: "dev".to_string(),
            },
            auth: AuthConfig { listen_port: 8888 },
            playback: PlaybackConfig {
                playlist_uri: "uri".to_string(),
                shuffle: true,
                volume_percent: 35,
            },
            schedule: ScheduleConfig::default(),
            device: DeviceConfig::default(),
        };

        let (_, challenge) = generate_pkce_pair();
        let url_str = build_auth_url(&config, &challenge, "https://accounts.spotify.com");

        // Parse the generated URL and check query params.
        let parsed = url::Url::parse(&url_str).unwrap();
        let params: std::collections::HashMap<_, _> = parsed.query_pairs().collect();
        assert_eq!(params.get("client_id").map(|v| v.as_ref()), Some("myclient"));
        assert_eq!(params.get("response_type").map(|v| v.as_ref()), Some("code"));
        assert!(params.contains_key("redirect_uri"), "missing redirect_uri");
        assert!(params.contains_key("scope"), "missing scope");
        assert!(params.contains_key("code_challenge"), "missing code_challenge");
        assert_eq!(params.get("code_challenge_method").map(|v| v.as_ref()), Some("S256"));
    }

    #[test]
    fn test_extract_code_from_callback() {
        let req = "GET /callback?code=abc123&state=xyz HTTP/1.1";
        assert_eq!(extract_code_from_request(req), Some("abc123".to_string()));
    }

    #[test]
    fn test_extract_code_percent_encoded() {
        // Verify that url::Url correctly decodes percent-encoded values.
        let req = "GET /callback?code=abc%2B123&state=xyz HTTP/1.1";
        assert_eq!(extract_code_from_request(req), Some("abc+123".to_string()));
    }

    #[tokio::test]
    async fn test_callback_server_receives_code() {
        use tokio::io::AsyncWriteExt;
        use tokio::net::TcpListener;

        // Bind to port 0 to let the OS pick an available port.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();

        let server_handle = tokio::spawn(wait_for_callback_on(listener));
        tokio::time::sleep(tokio::time::Duration::from_millis(50)).await;

        let mut stream = tokio::net::TcpStream::connect(format!("127.0.0.1:{port}"))
            .await
            .unwrap();
        stream
            .write_all(b"GET /callback?code=testcode123 HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .await
            .unwrap();

        let result = server_handle.await.unwrap();
        assert_eq!(result.unwrap(), "testcode123");
    }

    #[tokio::test]
    async fn test_exchange_code(
    ) {
        use wiremock::matchers::{body_string_contains, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/token"))
            .and(body_string_contains("grant_type=authorization_code"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "access_token": "new_access",
                "refresh_token": "new_refresh",
                "expires_in": 3600
            })))
            .mount(&server)
            .await;

        use crate::config::*;
        let config = Config {
            spotify: SpotifyConfig {
                client_id: "myclient".to_string(),
                device_name: "dev".to_string(),
            },
            auth: AuthConfig { listen_port: 8888 },
            playback: PlaybackConfig {
                playlist_uri: "uri".to_string(),
                shuffle: true,
                volume_percent: 35,
            },
            schedule: ScheduleConfig::default(),
            device: DeviceConfig::default(),
        };

        let token = exchange_code(&config, "code123", "verifier", &server.uri())
            .await
            .unwrap();

        assert_eq!(token.access_token, "new_access");
        assert_eq!(token.refresh_token, "new_refresh");
    }

    #[tokio::test]
    async fn test_exchange_code_saves_token() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "access_token": "at",
                "refresh_token": "rt",
                "expires_in": 3600
            })))
            .mount(&server)
            .await;

        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("config.toml");
        let token_path = dir.path().join("token.json");

        std::fs::write(
            &config_path,
            r#"[spotify]
client_id = "cid"
device_name = "dev"
[playback]
playlist_uri = "uri"
volume_percent = 35
"#,
        )
        .unwrap();

        use crate::config::*;
        let config = Config::load(&config_path).unwrap();
        let token_data = exchange_code(&config, "code", "verifier", &server.uri())
            .await
            .unwrap();
        crate::token::save(&token_path, &token_data).unwrap();

        let loaded = crate::token::load(&token_path).unwrap().unwrap();
        assert_eq!(loaded.access_token, "at");
    }
}
