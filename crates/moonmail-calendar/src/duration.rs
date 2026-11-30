//! RFC 5545 durations add civil weeks/days first, then elapsed hours/minutes/seconds.
use chrono::{Days, Local, NaiveDate, NaiveDateTime, TimeDelta, TimeZone, Utc};

fn number(value: &str) -> Option<u64> {
    value
        .bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| value.parse().ok())
        .flatten()
}

fn parts(value: &str) -> Option<(Days, TimeDelta)> {
    let value = value.strip_prefix('+').unwrap_or(value).strip_prefix('P')?;
    if let Some(weeks) = value.strip_suffix('W') {
        return Some((Days::new(number(weeks)?.checked_mul(7)?), TimeDelta::zero()));
    }
    let (date, time) = value
        .split_once('T')
        .map_or((value, None), |(d, t)| (d, Some(t)));
    let days = if date.is_empty() && time.is_some() {
        0
    } else {
        number(date.strip_suffix('D')?)?
    };
    let mut seconds = 0u64;
    if let Some(mut time) = time {
        if time.is_empty() {
            return None;
        }
        for (suffix, scale) in [('H', 3600), ('M', 60), ('S', 1)] {
            if let Some((n, rest)) = time.split_once(suffix) {
                seconds = seconds.checked_add(number(n)?.checked_mul(scale)?)?;
                time = rest;
            }
        }
        if !time.is_empty() {
            return None;
        }
    }
    Some((
        Days::new(days),
        TimeDelta::try_seconds(seconds.try_into().ok()?)?,
    ))
}

fn zoned(
    time: NaiveDateTime,
    zone: &impl TimeZone,
    days: Days,
    seconds: TimeDelta,
) -> Option<String> {
    let end = zone
        .from_local_datetime(&time)
        .earliest()?
        .checked_add_days(days)?
        .checked_add_signed(seconds)?;
    Some(end.to_utc().to_rfc3339())
}

pub(super) fn end(start: &str, duration: &str) -> Option<String> {
    let (days, seconds) = parts(duration)?;
    if let Ok(date) = start.parse::<NaiveDate>() {
        return (!duration.contains('T'))
            .then(|| date.checked_add_days(days))?
            .map(|d| d.to_string());
    }
    let (time, label) = super::event::split_time(start)?;
    match label {
        "UTC" => zoned(time, &Utc, days, seconds),
        "" | "(floating)" => zoned(time, &Local, days, seconds),
        label => zoned(time, &label.parse::<chrono_tz::Tz>().ok()?, days, seconds),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn folder_and_caldav_apply_duration_after_parsing_the_event() -> Result<(), crate::Error> {
        let raw = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nDURATION:PT2H\r\nDTSTART:20261130T101512Z\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        for events in [
            crate::ical::events(raw, "/a", "etag", "")?,
            crate::ical::parse_folder_events(raw, "a.ics")?,
        ] {
            assert_eq!(events.len(), 1);
            assert_eq!(events[0].end, "2026-11-30T12:15:12+00:00");
        }
        Ok(())
    }

    #[test]
    fn duration_uses_civil_days_then_elapsed_seconds() {
        assert_eq!(
            end("2026-03-07 12:00 America/Los_Angeles", "P1DT2H").as_deref(),
            Some("2026-03-08T21:00:00+00:00")
        );
        assert_eq!(end("2026-01-30", "P3D").as_deref(), Some("2026-02-02"));
        assert_eq!(end("2026-01-30", "PT24H"), None);
        assert_eq!(end("2026-01-30", "P18446744073709551615W"), None);
    }
}
