use std::path::Path;

use crate::config::Config;
use crate::error::BgmError;

/// Convert a days array to the systemd OnCalendar weekday prefix.
/// Returns empty string if all 7 days are present (no restriction needed).
/// Otherwise returns comma-separated capitalised abbreviations, e.g. "Mon,Tue,Wed".
pub fn days_to_oncalendar(days: &[String]) -> String {
    if days.is_empty() || days.len() == 7 {
        return String::new();
    }

    let day_map = [
        ("mon", "Mon"),
        ("tue", "Tue"),
        ("wed", "Wed"),
        ("thu", "Thu"),
        ("fri", "Fri"),
        ("sat", "Sat"),
        ("sun", "Sun"),
    ];

    let parts: Vec<&str> = day_map
        .iter()
        .filter(|(lower, _)| days.iter().any(|d| d == lower))
        .map(|(_, upper)| *upper)
        .collect();

    parts.join(",")
}

fn oncalendar_expr(days: &[String], time: &str, timezone: &str) -> String {
    let day_prefix = days_to_oncalendar(days);
    if day_prefix.is_empty() {
        format!("*-*-* {time}:00 {timezone}")
    } else {
        format!("{day_prefix} *-*-* {time}:00 {timezone}")
    }
}

pub fn generate_start_service() -> String {
    r#"[Unit]
Description=Start Spotify BGM
After=network-online.target spotifyd.service
Wants=network-online.target

[Service]
Type=oneshot
User=bgm
Group=bgm
ExecStart=/usr/local/bin/bgmctl start --scheduled
"#
    .to_string()
}

pub fn generate_stop_service() -> String {
    r#"[Unit]
Description=Stop Spotify BGM
After=network-online.target
Wants=network-online.target

[Service]
Type=oneshot
User=bgm
Group=bgm
ExecStart=/usr/local/bin/bgmctl stop --scheduled
"#
    .to_string()
}

pub fn generate_start_timer(config: &Config) -> Result<String, BgmError> {
    let start_time = config
        .schedule
        .start
        .as_deref()
        .ok_or_else(|| BgmError::Config("schedule.start is required for timer generation".to_string()))?;
    let oncalendar =
        oncalendar_expr(&config.schedule.days, start_time, &config.schedule.timezone);

    Ok(format!(
        "[Unit]\nDescription=Start Spotify BGM timer\n\n\
         [Timer]\nOnCalendar={oncalendar}\nPersistent=false\nUnit=bgm-start.service\n\n\
         [Install]\nWantedBy=timers.target\n"
    ))
}

pub fn generate_stop_timer(config: &Config) -> Result<String, BgmError> {
    let end_time = config
        .schedule
        .end
        .as_deref()
        .ok_or_else(|| BgmError::Config("schedule.end is required for timer generation".to_string()))?;
    let oncalendar =
        oncalendar_expr(&config.schedule.days, end_time, &config.schedule.timezone);

    Ok(format!(
        "[Unit]\nDescription=Stop Spotify BGM timer\n\n\
         [Timer]\nOnCalendar={oncalendar}\nPersistent=true\nUnit=bgm-stop.service\n\n\
         [Install]\nWantedBy=timers.target\n"
    ))
}

pub async fn cmd_install(config_path: &Path) -> Result<(), BgmError> {
    // Root check
    #[cfg(unix)]
    {
        if unsafe { libc::geteuid() } != 0 {
            eprintln!("Error: 'systemd install' requires root privileges (run with sudo)");
            return Err(BgmError::Config(
                "requires root privileges".to_string(),
            ));
        }
    }

    let config = Config::load(config_path)?;
    install_to("/etc/systemd/system", &config).await
}

pub(crate) async fn install_to(dest: &str, config: &Config) -> Result<(), BgmError> {
    let dest = std::path::Path::new(dest);

    let files = vec![
        ("bgm-start.service", generate_start_service()),
        ("bgm-stop.service", generate_stop_service()),
        ("bgm-start.timer", generate_start_timer(config)?),
        ("bgm-stop.timer", generate_stop_timer(config)?),
    ];

    for (name, content) in &files {
        let path = dest.join(name);
        std::fs::write(&path, content)
            .map_err(|e| BgmError::Config(format!("failed to write {name}: {e}")))?;
        tracing::info!("wrote {}", path.display());
    }

    let status = std::process::Command::new("systemctl")
        .arg("daemon-reload")
        .status()
        .map_err(|e| BgmError::Config(format!("failed to run systemctl: {e}")))?;

    if !status.success() {
        return Err(BgmError::Config("systemctl daemon-reload failed".to_string()));
    }

    println!("systemd units installed. Enable with:");
    println!("  sudo systemctl enable --now bgm-start.timer bgm-stop.timer");

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::*;
    use tempfile::tempdir;

    fn config_with_schedule(days: &[&str], start: &str, end: &str, tz: &str) -> Config {
        Config {
            spotify: SpotifyConfig {
                client_id: "cid".to_string(),
                device_name: "dev".to_string(),
            },
            auth: AuthConfig { listen_port: 8888 },
            playback: PlaybackConfig {
                playlist_uri: "uri".to_string(),
                shuffle: true,
                volume_percent: 35,
            },
            schedule: ScheduleConfig {
                timezone: tz.to_string(),
                start: Some(start.to_string()),
                end: Some(end.to_string()),
                days: days.iter().map(|s| s.to_string()).collect(),
            },
            device: DeviceConfig::default(),
        }
    }

    // ── days_to_oncalendar ───────────────────────────────

    #[test]
    fn test_days_to_oncalendar_mon_fri() {
        let days: Vec<String> = ["mon", "tue", "wed", "thu", "fri"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(days_to_oncalendar(&days), "Mon,Tue,Wed,Thu,Fri");
    }

    #[test]
    fn test_days_to_oncalendar_scattered() {
        let days: Vec<String> = ["mon", "wed", "fri"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(days_to_oncalendar(&days), "Mon,Wed,Fri");
    }

    #[test]
    fn test_days_to_oncalendar_all_days_empty_prefix() {
        let days: Vec<String> = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(days_to_oncalendar(&days), "");
    }

    #[test]
    fn test_days_to_oncalendar_empty_is_empty() {
        assert_eq!(days_to_oncalendar(&[]), "");
    }

    // ── Start service ────────────────────────────────────

    #[test]
    fn test_start_service_content() {
        let content = generate_start_service();
        assert!(content.contains("Description=Start Spotify BGM"), "missing description");
        assert!(
            content.contains("ExecStart=/usr/local/bin/bgmctl start --scheduled"),
            "missing ExecStart"
        );
        assert!(content.contains("User=bgm"), "missing User");
        assert!(content.contains("Type=oneshot"), "missing Type");
    }

    // ── Stop service ─────────────────────────────────────

    #[test]
    fn test_stop_service_content() {
        let content = generate_stop_service();
        assert!(content.contains("Description=Stop Spotify BGM"), "missing description");
        assert!(
            content.contains("ExecStart=/usr/local/bin/bgmctl stop --scheduled"),
            "missing ExecStart"
        );
    }

    // ── Start timer ──────────────────────────────────────

    #[test]
    fn test_start_timer_oncalendar() {
        let config = config_with_schedule(
            &["mon", "tue", "wed", "thu", "fri"],
            "08:30",
            "22:30",
            "Asia/Tokyo",
        );
        let timer = generate_start_timer(&config).unwrap();
        assert!(
            timer.contains("OnCalendar=Mon,Tue,Wed,Thu,Fri *-*-* 08:30:00 Asia/Tokyo"),
            "unexpected OnCalendar: {timer}"
        );
        assert!(timer.contains("Persistent=false"), "missing Persistent=false");
        assert!(timer.contains("Unit=bgm-start.service"), "missing Unit");
    }

    #[test]
    fn test_start_timer_all_days_no_prefix() {
        let config = config_with_schedule(
            &["mon", "tue", "wed", "thu", "fri", "sat", "sun"],
            "08:30",
            "22:30",
            "Asia/Tokyo",
        );
        let timer = generate_start_timer(&config).unwrap();
        assert!(
            timer.contains("OnCalendar=*-*-* 08:30:00 Asia/Tokyo"),
            "unexpected OnCalendar: {timer}"
        );
    }

    #[test]
    fn test_start_timer_persistent_false() {
        let config = config_with_schedule(&["mon"], "08:30", "22:30", "Asia/Tokyo");
        let timer = generate_start_timer(&config).unwrap();
        assert!(timer.contains("Persistent=false"));
        assert!(!timer.contains("Persistent=true"));
    }

    #[test]
    fn test_start_timer_none_start_is_error() {
        let mut config = config_with_schedule(&["mon"], "08:30", "22:30", "Asia/Tokyo");
        config.schedule.start = None;
        assert!(generate_start_timer(&config).is_err());
    }

    // ── Stop timer ───────────────────────────────────────

    #[test]
    fn test_stop_timer_oncalendar() {
        let config = config_with_schedule(
            &["mon", "tue", "wed", "thu", "fri"],
            "08:30",
            "22:30",
            "Asia/Tokyo",
        );
        let timer = generate_stop_timer(&config).unwrap();
        assert!(
            timer.contains("OnCalendar=Mon,Tue,Wed,Thu,Fri *-*-* 22:30:00 Asia/Tokyo"),
            "unexpected OnCalendar: {timer}"
        );
        assert!(timer.contains("Persistent=true"), "missing Persistent=true");
        assert!(timer.contains("Unit=bgm-stop.service"), "missing Unit");
    }

    #[test]
    fn test_stop_timer_persistent_true() {
        let config = config_with_schedule(&["mon"], "08:30", "22:30", "Asia/Tokyo");
        let timer = generate_stop_timer(&config).unwrap();
        assert!(timer.contains("Persistent=true"));
    }

    #[test]
    fn test_stop_timer_none_end_is_error() {
        let mut config = config_with_schedule(&["mon"], "08:30", "22:30", "Asia/Tokyo");
        config.schedule.end = None;
        assert!(generate_stop_timer(&config).is_err());
    }

    // ── Install ──────────────────────────────────────────

    #[tokio::test]
    async fn test_install_writes_four_files() {
        let dir = tempdir().unwrap();
        let config = config_with_schedule(
            &["mon", "tue", "wed", "thu", "fri"],
            "08:30",
            "22:30",
            "Asia/Tokyo",
        );

        write_unit_files(dir.path(), &config).unwrap();

        for name in &[
            "bgm-start.service",
            "bgm-stop.service",
            "bgm-start.timer",
            "bgm-stop.timer",
        ] {
            let path = dir.path().join(name);
            assert!(path.exists(), "{name} was not written");
        }
    }

    #[tokio::test]
    async fn test_install_overwrites_existing() {
        let dir = tempdir().unwrap();
        let config = config_with_schedule(&["mon"], "08:30", "22:30", "Asia/Tokyo");

        // Write initial content
        std::fs::write(dir.path().join("bgm-start.service"), "old content").unwrap();

        write_unit_files(dir.path(), &config).unwrap();

        let content =
            std::fs::read_to_string(dir.path().join("bgm-start.service")).unwrap();
        assert_ne!(content, "old content");
    }

    /// Write unit files to `dest` without calling systemctl (for testing).
    fn write_unit_files(
        dest: &std::path::Path,
        config: &Config,
    ) -> Result<(), BgmError> {
        let files = vec![
            ("bgm-start.service", generate_start_service()),
            ("bgm-stop.service", generate_stop_service()),
            ("bgm-start.timer", generate_start_timer(config)?),
            ("bgm-stop.timer", generate_stop_timer(config)?),
        ];
        for (name, content) in &files {
            let path = dest.join(name);
            std::fs::write(&path, content)
                .map_err(|e| BgmError::Config(format!("failed to write {name}: {e}")))?;
        }
        Ok(())
    }
}
