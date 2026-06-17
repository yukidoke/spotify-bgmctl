use serde::Deserialize;
use std::path::Path;

use crate::error::BgmError;

pub const DEFAULT_CONFIG_PATH: &str = "/etc/bgmctl/config.toml";

#[derive(Debug, Deserialize, Clone)]
pub struct Config {
    pub spotify: SpotifyConfig,
    #[serde(default)]
    pub auth: AuthConfig,
    pub playback: PlaybackConfig,
    #[serde(default)]
    pub schedule: ScheduleConfig,
    #[serde(default)]
    pub device: DeviceConfig,
}

#[derive(Debug, Deserialize, Clone)]
pub struct SpotifyConfig {
    pub client_id: String,
    pub device_name: String,
}

#[derive(Debug, Deserialize, Clone)]
pub struct AuthConfig {
    #[serde(default = "default_listen_port")]
    pub listen_port: u16,
}

fn default_listen_port() -> u16 {
    8888
}

impl Default for AuthConfig {
    fn default() -> Self {
        Self {
            listen_port: default_listen_port(),
        }
    }
}

#[derive(Debug, Deserialize, Clone)]
pub struct PlaybackConfig {
    pub playlist_uri: String,
    #[serde(default = "default_shuffle")]
    pub shuffle: bool,
    pub volume_percent: u8,
}

fn default_shuffle() -> bool {
    true
}

#[derive(Debug, Deserialize, Clone)]
pub struct ScheduleConfig {
    #[serde(default = "default_timezone")]
    pub timezone: String,
    pub start: Option<String>,
    pub end: Option<String>,
    #[serde(default)]
    pub days: Vec<String>,
}

fn default_timezone() -> String {
    "Asia/Tokyo".to_string()
}

impl Default for ScheduleConfig {
    fn default() -> Self {
        Self {
            timezone: default_timezone(),
            start: None,
            end: None,
            days: vec![],
        }
    }
}

#[derive(Debug, Deserialize, Clone)]
pub struct DeviceConfig {
    #[serde(default = "default_lookup_retries")]
    pub lookup_retries: u32,
    #[serde(default = "default_lookup_interval_seconds")]
    pub lookup_interval_seconds: u64,
}

fn default_lookup_retries() -> u32 {
    12
}

fn default_lookup_interval_seconds() -> u64 {
    5
}

impl Default for DeviceConfig {
    fn default() -> Self {
        Self {
            lookup_retries: default_lookup_retries(),
            lookup_interval_seconds: default_lookup_interval_seconds(),
        }
    }
}

impl Config {
    pub fn load(path: impl AsRef<Path>) -> Result<Self, BgmError> {
        let content = std::fs::read_to_string(path)
            .map_err(|e| BgmError::Config(format!("failed to read config: {e}")))?;
        let config: Self = toml::from_str(&content)
            .map_err(|e| BgmError::Config(format!("failed to parse config: {e}")))?;
        config.validate()?;
        Ok(config)
    }

    fn validate(&self) -> Result<(), BgmError> {
        if self.playback.volume_percent > 100 {
            return Err(BgmError::Config(format!(
                "volume_percent must be 0-100, got {}",
                self.playback.volume_percent
            )));
        }

        const VALID_DAYS: &[&str] = &["mon", "tue", "wed", "thu", "fri", "sat", "sun"];
        for day in &self.schedule.days {
            if !VALID_DAYS.contains(&day.as_str()) {
                return Err(BgmError::Config(format!("invalid day: {day}")));
            }
        }

        self.schedule
            .timezone
            .parse::<chrono_tz::Tz>()
            .map_err(|_| BgmError::Config(format!("invalid timezone: {}", self.schedule.timezone)))?;

        if let Some(start) = &self.schedule.start {
            parse_hhmm(start)?;
        }
        if let Some(end) = &self.schedule.end {
            parse_hhmm(end)?;
        }

        Ok(())
    }
}

pub fn parse_hhmm(s: &str) -> Result<(u8, u8), BgmError> {
    let parts: Vec<&str> = s.split(':').collect();
    if parts.len() != 2 {
        return Err(BgmError::Config(format!("invalid time format: {s}")));
    }
    let h: u8 = parts[0]
        .parse()
        .map_err(|_| BgmError::Config(format!("invalid time: {s}")))?;
    let m: u8 = parts[1]
        .parse()
        .map_err(|_| BgmError::Config(format!("invalid time: {s}")))?;
    if h >= 24 || m >= 60 {
        return Err(BgmError::Config(format!("invalid time: {s}")));
    }
    Ok((h, m))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn minimal_config() -> &'static str {
        r#"
[spotify]
client_id = "abc123"
device_name = "proxmox-speaker"

[playback]
playlist_uri = "spotify:playlist:xyz"
volume_percent = 35
"#
    }

    #[test]
    fn test_minimal_config_parses() {
        let cfg = toml::from_str::<Config>(minimal_config()).unwrap();
        assert_eq!(cfg.spotify.client_id, "abc123");
        assert_eq!(cfg.spotify.device_name, "proxmox-speaker");
        assert_eq!(cfg.playback.playlist_uri, "spotify:playlist:xyz");
        assert_eq!(cfg.playback.volume_percent, 35);
        assert_eq!(cfg.auth.listen_port, 8888);
        assert_eq!(cfg.device.lookup_retries, 12);
        assert_eq!(cfg.device.lookup_interval_seconds, 5);
    }

    #[test]
    fn test_empty_days_parses() {
        let s = format!("{}\n[schedule]\ndays = []", minimal_config());
        let cfg = toml::from_str::<Config>(&s).unwrap();
        assert!(cfg.schedule.days.is_empty());
    }

    #[test]
    fn test_volume_out_of_range_is_error() {
        let s = r#"
[spotify]
client_id = "abc"
device_name = "dev"
[playback]
playlist_uri = "spotify:playlist:x"
volume_percent = 101
"#;
        let cfg = toml::from_str::<Config>(s).unwrap();
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn test_missing_required_fields_is_error() {
        let s = r#"
[spotify]
client_id = "abc"
"#;
        assert!(toml::from_str::<Config>(s).is_err());
    }

    #[test]
    fn test_unknown_keys_ignored() {
        // toml does NOT reject unknown sections in the absence of #[serde(deny_unknown_fields)].
        // This test documents that forward-compatibility is intentional.
        let s = format!("{}\n[unknown_section]\nfoo = 1", minimal_config());
        let result = toml::from_str::<Config>(&s);
        assert!(result.is_ok(), "unknown sections should be silently ignored");
    }

    #[test]
    fn test_invalid_day_is_error() {
        let s = r#"
[spotify]
client_id = "abc"
device_name = "dev"
[playback]
playlist_uri = "spotify:playlist:x"
volume_percent = 35
[schedule]
days = ["mon", "invalid"]
"#;
        let cfg = toml::from_str::<Config>(s).unwrap();
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn test_invalid_time_format_is_error() {
        let s = r#"
[spotify]
client_id = "abc"
device_name = "dev"
[playback]
playlist_uri = "spotify:playlist:x"
volume_percent = 35
[schedule]
start = "8:30"
"#;
        let cfg = toml::from_str::<Config>(s).unwrap();
        // "8:30" parses OK since it splits on ':'
        // But "25:00" should fail
        let s2 = s.replace("8:30", "25:00");
        let cfg2 = toml::from_str::<Config>(&s2).unwrap();
        assert!(cfg2.validate().is_err());
        let _ = cfg;
    }
}
