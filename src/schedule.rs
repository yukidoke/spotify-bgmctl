use chrono::{DateTime, Datelike, Timelike, Utc};

use crate::config::{parse_hhmm, ScheduleConfig};

/// Returns true if the UTC instant `now` is within the configured schedule.
///
/// Converts to config's timezone, then checks weekday and time range.
/// The `end` boundary is exclusive (08:30 is in, 22:30 is out).
pub fn is_within_schedule(config: &ScheduleConfig, now: DateTime<Utc>) -> bool {
    let tz: chrono_tz::Tz = config
        .timezone
        .parse()
        .expect("timezone was validated in Config::validate");

    let local = now.with_timezone(&tz);

    // Weekday check
    if !config.days.is_empty() {
        let weekday_str = match local.weekday() {
            chrono::Weekday::Mon => "mon",
            chrono::Weekday::Tue => "tue",
            chrono::Weekday::Wed => "wed",
            chrono::Weekday::Thu => "thu",
            chrono::Weekday::Fri => "fri",
            chrono::Weekday::Sat => "sat",
            chrono::Weekday::Sun => "sun",
        };
        if !config.days.iter().any(|d| d == weekday_str) {
            return false;
        }
    }

    // Time range check
    let current_mins = local.hour() * 60 + local.minute();

    if let Some(start_str) = &config.start {
        if let Ok((h, m)) = parse_hhmm(start_str) {
            let start_mins = h as u32 * 60 + m as u32;
            if current_mins < start_mins {
                return false;
            }
        }
    }

    if let Some(end_str) = &config.end {
        if let Ok((h, m)) = parse_hhmm(end_str) {
            let end_mins = h as u32 * 60 + m as u32;
            if current_mins >= end_mins {
                return false;
            }
        }
    }

    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use chrono_tz::Asia::Tokyo;

    fn jst(hour: u32, min: u32, weekday_offset: i64) -> DateTime<Utc> {
        // 2024-01-01 is a Monday
        let base = Tokyo
            .with_ymd_and_hms(2024, 1, 1 + weekday_offset as u32, hour, min, 0)
            .unwrap();
        base.with_timezone(&Utc)
    }

    fn weekday_config(days: &[&str], start: &str, end: &str) -> ScheduleConfig {
        ScheduleConfig {
            timezone: "Asia/Tokyo".to_string(),
            start: Some(start.to_string()),
            end: Some(end.to_string()),
            days: days.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn test_within_schedule_weekday_and_time() {
        // Monday 09:00 JST, days=["mon"], start=08:30, end=22:30
        let config = weekday_config(&["mon"], "08:30", "22:30");
        let now = jst(9, 0, 0); // Monday
        assert!(is_within_schedule(&config, now));
    }

    #[test]
    fn test_outside_schedule_wrong_weekday() {
        // Sunday (offset=6), days=["mon","tue","wed","thu","fri"]
        let config =
            weekday_config(&["mon", "tue", "wed", "thu", "fri"], "08:30", "22:30");
        let now = jst(9, 0, 6); // Sunday
        assert!(!is_within_schedule(&config, now));
    }

    #[test]
    fn test_outside_schedule_before_start() {
        // Monday 07:00 JST, start=08:30
        let config = weekday_config(&["mon"], "08:30", "22:30");
        let now = jst(7, 0, 0);
        assert!(!is_within_schedule(&config, now));
    }

    #[test]
    fn test_outside_schedule_after_end() {
        // Monday 23:00 JST, end=22:30
        let config = weekday_config(&["mon"], "08:30", "22:30");
        let now = jst(23, 0, 0);
        assert!(!is_within_schedule(&config, now));
    }

    #[test]
    fn test_boundary_start_inclusive() {
        // Monday 08:30 exactly
        let config = weekday_config(&["mon"], "08:30", "22:30");
        let now = jst(8, 30, 0);
        assert!(is_within_schedule(&config, now));
    }

    #[test]
    fn test_boundary_end_exclusive() {
        // Monday 22:30 exactly → outside (end is exclusive)
        let config = weekday_config(&["mon"], "08:30", "22:30");
        let now = jst(22, 30, 0);
        assert!(!is_within_schedule(&config, now));
    }

    #[test]
    fn test_timezone_jst_not_utc() {
        // 23:30 UTC = 08:30+09:00 JST (next day is Tuesday but same calendar Mon → +1 day offset)
        // Let's pick a time that's in schedule in JST but not in UTC
        // 2024-01-07 (Sunday) 23:30 UTC = 2024-01-08 (Monday) 08:30 JST
        let config = weekday_config(&["mon"], "08:30", "22:30");
        let utc = Utc.with_ymd_and_hms(2024, 1, 7, 23, 30, 0).unwrap();
        assert!(
            is_within_schedule(&config, utc),
            "should be in schedule (JST Monday 08:30)"
        );
    }

    #[test]
    fn test_empty_days_allows_any_weekday() {
        let config = ScheduleConfig {
            timezone: "Asia/Tokyo".to_string(),
            start: Some("08:30".to_string()),
            end: Some("22:30".to_string()),
            days: vec![],
        };
        let now = jst(9, 0, 6); // Sunday
        assert!(is_within_schedule(&config, now));
    }
}
