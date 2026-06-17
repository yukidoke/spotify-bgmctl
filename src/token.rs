use serde::{Deserialize, Serialize};
use std::io::Write as _;
use std::path::Path;

use crate::error::BgmError;

pub const DEFAULT_TOKEN_PATH: &str = "/var/lib/bgmctl/token.json";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TokenData {
    pub access_token: String,
    pub refresh_token: String,
    /// Unix timestamp of expiry
    pub expires_at: i64,
}

impl TokenData {
    /// Returns true if the token is expired (or within 60s of expiry).
    pub fn is_expired(&self) -> bool {
        let now = chrono::Utc::now().timestamp();
        self.expires_at <= now + 60
    }
}

pub fn load(path: impl AsRef<Path>) -> Result<Option<TokenData>, BgmError> {
    let path = path.as_ref();
    if !path.exists() {
        return Ok(None);
    }
    let content = std::fs::read_to_string(path)
        .map_err(|e| BgmError::Auth(format!("failed to read token: {e}")))?;
    let data: TokenData = serde_json::from_str(&content)
        .map_err(|e| BgmError::Auth(format!("failed to parse token: {e}")))?;
    Ok(Some(data))
}

/// Atomically write token: write to .tmp, fsync, then rename.
pub fn save(path: impl AsRef<Path>, data: &TokenData) -> Result<(), BgmError> {
    let path = path.as_ref();
    let tmp_path = path.with_extension("json.tmp");

    let json = serde_json::to_string_pretty(data)
        .map_err(|e| BgmError::Auth(format!("failed to serialize token: {e}")))?;

    let mut file = std::fs::File::create(&tmp_path)
        .map_err(|e| BgmError::Auth(format!("failed to create tmp token file: {e}")))?;
    file.write_all(json.as_bytes())
        .map_err(|e| BgmError::Auth(format!("failed to write token: {e}")))?;
    file.sync_all()
        .map_err(|e| BgmError::Auth(format!("failed to fsync token: {e}")))?;
    drop(file);

    std::fs::rename(&tmp_path, path)
        .map_err(|e| BgmError::Auth(format!("failed to rename token file: {e}")))?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn make_token(expires_offset: i64) -> TokenData {
        TokenData {
            access_token: "access".to_string(),
            refresh_token: "refresh".to_string(),
            expires_at: chrono::Utc::now().timestamp() + expires_offset,
        }
    }

    #[test]
    fn test_roundtrip() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("token.json");
        let token = make_token(3600);

        save(&path, &token).unwrap();
        let loaded = load(&path).unwrap().unwrap();

        assert_eq!(loaded, token);
    }

    #[test]
    fn test_atomic_write_no_tmp_remaining() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("token.json");
        let tmp_path = path.with_extension("json.tmp");

        save(&path, &make_token(3600)).unwrap();

        assert!(!tmp_path.exists(), ".tmp file should not remain after save");
    }

    #[test]
    fn test_load_nonexistent_returns_none() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("missing.json");
        assert!(load(&path).unwrap().is_none());
    }

    #[test]
    fn test_load_corrupt_json_is_error() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("token.json");
        std::fs::write(&path, b"not json").unwrap();
        assert!(load(&path).is_err());
    }

    #[test]
    fn test_is_expired_in_past() {
        let token = make_token(-100); // expired 100s ago
        assert!(token.is_expired());
    }

    #[test]
    fn test_is_expired_in_far_future() {
        let token = make_token(7200); // expires in 2 hours
        assert!(!token.is_expired());
    }

    #[test]
    fn test_is_expired_within_safety_margin() {
        let token = make_token(30); // expires in 30s (< 60s margin)
        assert!(token.is_expired());
    }
}
