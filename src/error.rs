use thiserror::Error;

#[derive(Debug, Error)]
pub enum BgmError {
    #[error("config error: {0}")]
    Config(String),

    #[error("device not found: {0}")]
    DeviceNotFound(String),

    #[error("auth error: {0}")]
    Auth(String),

    #[error("spotify api error: {0}")]
    Api(String),

    /// HTTP 4xx error (excluding 429, which is handled as retry).
    /// Carries the status code and raw response body so callers can branch on content.
    #[error("http error {status}")]
    HttpError { status: u16, body: String },

    #[error("playback rejected: {0}")]
    PlaybackRejected(String),

    #[cfg_attr(not(unix), allow(dead_code))]
    #[error("lock already held")]
    LockHeld,
}

impl BgmError {
    pub fn exit_code(&self) -> i32 {
        match self {
            Self::Config(_) => 1,
            Self::DeviceNotFound(_) => 2,
            Self::Auth(_) => 3,
            Self::Api(_) => 4,
            Self::HttpError { .. } => 4,
            Self::PlaybackRejected(_) => 5,
            Self::LockHeld => 6,
        }
    }
}
