use {
    chrono::{DateTime, Datelike, FixedOffset, Local, LocalResult, TimeZone, Timelike},
    serde::Serialize,
};

const FULL_MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

const SHORT_MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// Pre-formatted width tiers for a message timestamp in local time so the UI
/// can adapt live while dragging a column divider without re-querying Rust.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct DateFormat {
    /// Wide date column: `"Today"`, `"Yesterday"`, or `"October 26, 2026"`.
    pub full: String,
    /// Medium date column: `"Today"`, `"Yesterday"`, or `"Oct 26, 2026"`.
    pub medium: String,
    /// Narrow date column: `"Today"`, `"Yesterday"`, or `"26/10/26"`.
    pub short: String,
    /// Relative day label for recent messages (`0..=6` days ago).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relative: Option<String>,
    /// Ultra-compact single token when the column cannot fit date + time.
    pub compact: String,
    /// 24-hour local clock time (`"08:44"`).
    pub time: String,
}

/// Format a Unix timestamp (seconds) in the machine's local timezone relative to
/// `now` (captured once per snapshot so every row shares the same day boundary).
pub fn format_local(timestamp: i64, now: DateTime<FixedOffset>) -> Option<DateFormat> {
    let dt = match Local.timestamp_opt(timestamp, 0) {
        LocalResult::Single(dt) | LocalResult::Ambiguous(dt, _) => dt.fixed_offset(),
        LocalResult::None => return None,
    };
    Some(format_at(dt, now))
}

/// Pure, timezone-explicit formatter for deterministic testing.
pub fn format_at(dt: DateTime<FixedOffset>, now: DateTime<FixedOffset>) -> DateFormat {
    let month_idx = usize::try_from(dt.month0()).unwrap_or(0);
    let full_month = FULL_MONTHS.get(month_idx).copied().unwrap_or("Jan");
    let short_month = SHORT_MONTHS.get(month_idx).copied().unwrap_or("Jan");
    let day = dt.day();
    let month = dt.month();
    let year = dt.year();
    let short_year = year.rem_euclid(100);
    let time = format!("{:02}:{:02}", dt.hour(), dt.minute());

    let numeric_short = format!("{day}/{month:02}/{short_year:02}");
    let days_ago = (now.date_naive() - dt.date_naive()).num_days();

    let (full, medium, short, relative, compact) = match days_ago {
        0 => (
            "Today".to_owned(),
            "Today".to_owned(),
            "Today".to_owned(),
            Some("Today".to_owned()),
            time.clone(),
        ),
        1 => (
            "Yesterday".to_owned(),
            "Yesterday".to_owned(),
            "Yesterday".to_owned(),
            Some("Yesterday".to_owned()),
            "Yesterday".to_owned(),
        ),
        2..=6 => {
            let rel = format!("{days_ago} days ago");
            (
                format!("{full_month} {day}, {year}"),
                format!("{short_month} {day}, {year}"),
                numeric_short,
                Some(rel.clone()),
                rel,
            )
        },
        _ => (
            format!("{full_month} {day}, {year}"),
            format!("{short_month} {day}, {year}"),
            numeric_short.clone(),
            None,
            numeric_short,
        ),
    };

    DateFormat {
        full,
        medium,
        short,
        relative,
        compact,
        time,
    }
}

#[cfg(test)]
mod tests {
    use {
        super::*,
        anyhow::{Context, Result},
    };

    fn fixed(y: i32, m: u32, d: u32, h: u32, min: u32) -> Result<DateTime<FixedOffset>> {
        let tz = FixedOffset::west_opt(8 * 3600).context("valid PST offset")?;
        tz.with_ymd_and_hms(y, m, d, h, min, 0)
            .single()
            .context("valid test datetime")
    }

    #[test]
    fn formats_today_yesterday_recent_and_older_dates_like_mailmate() -> Result<()> {
        let now = fixed(2026, 11, 29, 20, 0)?;

        let today = format_at(fixed(2026, 11, 29, 18, 45)?, now);
        assert_eq!(today.full, "Today");
        assert_eq!(today.medium, "Today");
        assert_eq!(today.short, "Today");
        assert_eq!(today.relative.as_deref(), Some("Today"));
        assert_eq!(today.compact, "18:45");
        assert_eq!(today.time, "18:45");

        let yesterday = format_at(fixed(2026, 11, 28, 9, 5)?, now);
        assert_eq!(yesterday.full, "Yesterday");
        assert_eq!(yesterday.medium, "Yesterday");
        assert_eq!(yesterday.short, "Yesterday");
        assert_eq!(yesterday.relative.as_deref(), Some("Yesterday"));
        assert_eq!(yesterday.compact, "Yesterday");
        assert_eq!(yesterday.time, "09:05");

        let three_days = format_at(fixed(2026, 11, 26, 2, 3)?, now);
        assert_eq!(three_days.full, "November 26, 2026");
        assert_eq!(three_days.medium, "Nov 26, 2026");
        assert_eq!(three_days.short, "26/11/26");
        assert_eq!(three_days.relative.as_deref(), Some("3 days ago"));
        assert_eq!(three_days.compact, "3 days ago");
        assert_eq!(three_days.time, "02:03");

        let single_digit_day = format_at(fixed(2026, 11, 2, 0, 17)?, now);
        assert_eq!(single_digit_day.full, "November 2, 2026");
        assert_eq!(single_digit_day.medium, "Nov 2, 2026");
        assert_eq!(single_digit_day.short, "2/11/26");
        assert_eq!(single_digit_day.relative, None);
        assert_eq!(single_digit_day.compact, "2/11/26");
        assert_eq!(single_digit_day.time, "00:17");

        let older = format_at(fixed(2026, 10, 26, 8, 44)?, now);
        assert_eq!(older.full, "October 26, 2026");
        assert_eq!(older.medium, "Oct 26, 2026");
        assert_eq!(older.short, "26/10/26");
        assert_eq!(older.relative, None);
        assert_eq!(older.compact, "26/10/26");
        assert_eq!(older.time, "08:44");
        Ok(())
    }

    #[test]
    fn future_timestamp_never_produces_negative_relative_days() -> Result<()> {
        let now = fixed(2026, 11, 29, 20, 0)?;
        let future = format_at(fixed(2026, 12, 2, 10, 15)?, now);
        assert_eq!(future.full, "December 2, 2026");
        assert_eq!(future.medium, "Dec 2, 2026");
        assert_eq!(future.short, "2/12/26");
        assert_eq!(future.relative, None);
        assert_eq!(future.compact, "2/12/26");
        assert_eq!(future.time, "10:15");
        Ok(())
    }
}
