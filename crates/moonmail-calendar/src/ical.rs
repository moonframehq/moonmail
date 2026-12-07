use {
    crate::{Error, Event, Invitation},
    chrono::{DateTime, Utc},
    std::borrow::Cow,
};

pub(super) fn lines(raw: &str) -> impl Iterator<Item = Cow<'_, str>> + '_ {
    let mut source = raw.lines().peekable();
    std::iter::from_fn(move || {
        let first = source.next()?;
        if source
            .peek()
            .is_some_and(|line| line.starts_with([' ', '\t']))
        {
            let mut line = first.to_owned();
            while let Some(continuation) = source.next_if(|line| line.starts_with([' ', '\t'])) {
                line.push_str(&continuation[1..]);
            }
            Some(Cow::Owned(line))
        } else {
            Some(Cow::Borrowed(first))
        }
    })
}
/// Locate an unquoted separator in the property header.
pub(super) fn split(input: &str, separator: char) -> Option<(&str, &str)> {
    let mut quoted = false;
    for (offset, c) in input.char_indices() {
        if c == '"' {
            quoted = !quoted
        }
        if c == separator && !quoted {
            return Some((&input[..offset], &input[offset + 1..]));
        }
    }
    None
}
pub(super) fn attendee(head: &str, value: &str, email: &str) -> Option<String> {
    if !value.get(..7)?.eq_ignore_ascii_case("mailto:")
        || !value.get(7..)?.eq_ignore_ascii_case(email)
    {
        return None;
    }
    let mut parts = Vec::new();
    let mut rest = head;
    while let Some((part, tail)) = split(rest, ';') {
        parts.push(part);
        rest = tail
    }
    parts.push(rest);
    if !parts.first()?.eq_ignore_ascii_case("ATTENDEE") {
        return None;
    }
    let mut kept = Vec::new();
    for part in parts {
        if let Some((key, v)) = part.split_once('=') {
            if key.eq_ignore_ascii_case("PARTSTAT") {
                if !v.trim_matches('"').eq_ignore_ascii_case("NEEDS-ACTION") {
                    return None;
                }
                continue;
            }
            if key.eq_ignore_ascii_case("RSVP") {
                continue;
            }
        }
        kept.push(part);
    }
    Some(format!("{};PARTSTAT=ACCEPTED:{value}", kept.join(";")))
}
fn parse_event_field(
    e: &mut Event,
    head: &str,
    key: &str,
    value: &str,
    email: &str,
    duration: &mut Option<String>,
) -> Result<(bool, bool), Error> {
    let mut recurring = false;
    let mut cancelled = false;
    if key.eq_ignore_ascii_case("SUMMARY") {
        if value.contains('\\') {
            let mut chars = value.chars();
            let mut title = String::with_capacity(value.len());
            while let Some(c) = chars.next() {
                if c == '\\' {
                    if let Some(next) = chars.next() {
                        title.push(if matches!(next, 'n' | 'N') { ' ' } else { next })
                    }
                } else {
                    title.push(c)
                }
            }
            e.title = title;
        } else {
            e.title = value.into();
        }
    } else if key.eq_ignore_ascii_case("DTSTART") || key.eq_ignore_ascii_case("DTEND") {
        let tzid = head
            .split(';')
            .filter_map(|param| param.split_once('='))
            .find(|(name, _)| name.eq_ignore_ascii_case("TZID"))
            .map(|(_, value)| value.trim_matches('"'));
        if tzid.is_some_and(|zone| zone.parse::<chrono_tz::Tz>().is_err()) {
            return Err(Error::Invalid(
                "Unsupported calendar time zone. Export as UTC or use an IANA time zone",
            ));
        }
        let date = chrono::NaiveDateTime::parse_from_str(value, "%Y%m%dT%H%M%SZ")
            .map(|d| {
                d.format(if value.ends_with("00Z") {
                    "%Y-%m-%d %H:%M UTC"
                } else {
                    "%Y-%m-%d %H:%M:%S UTC"
                })
                .to_string()
            })
            .or_else(|_| {
                chrono::NaiveDateTime::parse_from_str(value, "%Y%m%dT%H%M%S").map(|d| {
                    format!(
                        "{} {}",
                        d.format(if value.ends_with("00") {
                            "%Y-%m-%d %H:%M"
                        } else {
                            "%Y-%m-%d %H:%M:%S"
                        }),
                        tzid.unwrap_or("(floating)")
                    )
                })
            })
            .or_else(|_| chrono::NaiveDate::parse_from_str(value, "%Y%m%d").map(|d| d.to_string()))
            .unwrap_or_else(|_| value.into());
        if key.eq_ignore_ascii_case("DTSTART") {
            e.start = date
        } else {
            e.end = date
        }
    } else if key.eq_ignore_ascii_case("DURATION") {
        *duration = Some(value.to_owned());
    } else if key.eq_ignore_ascii_case("ATTENDEE") {
        if !email.is_empty() {
            e.pending |= attendee(head, value, email).is_some();
        }
        let mut params = head;
        while let Some((_, tail)) = split(params, ';') {
            params = tail;
            let current = split(params, ';').map_or(params, |(part, _)| part);
            if current.eq_ignore_ascii_case("PARTSTAT=ACCEPTED")
                && let Some(address) = value.get(7..)
            {
                e.accepted_guests.push(address.into());
                break;
            }
        }
    } else if key.eq_ignore_ascii_case("RECURRENCE-ID") || key.eq_ignore_ascii_case("RRULE") {
        recurring = true;
        if key.eq_ignore_ascii_case("RECURRENCE-ID") {
            e.recurrence_id = value.to_owned();
        }
    } else if key.eq_ignore_ascii_case("STATUS") {
        cancelled = value.eq_ignore_ascii_case("CANCELLED");
    }
    Ok((recurring, cancelled))
}

pub(super) fn events(raw: &str, id: &str, etag: &str, email: &str) -> Result<Vec<Event>, Error> {
    let mut result = Vec::new();
    let mut event = None;
    let mut duration: Option<String> = None;
    let mut depth = 0usize;
    let mut recurring = false;
    let mut cancelled = false;
    for line in lines(raw) {
        let Some((head, value)) = split(&line, ':') else {
            continue;
        };
        let key = head.split(';').next().unwrap_or("");
        if key.eq_ignore_ascii_case("BEGIN") {
            depth += 1;
            if depth == 2 && value.eq_ignore_ascii_case("VEVENT") {
                duration = None;
                event = Some(Event {
                    recurrence_id: String::new(),
                    id: id.into(),
                    etag: etag.into(),
                    title: "(Untitled event)".into(),
                    start: String::new(),
                    end: String::new(),
                    pending: false,
                    own_attendee: String::new(),
                    accepted_guests: Vec::new(),
                });
                recurring = false;
                cancelled = false
            }
        } else if key.eq_ignore_ascii_case("END") {
            if depth == 2
                && value.eq_ignore_ascii_case("VEVENT")
                && let Some(mut e) = event.take()
            {
                if e.end.is_empty()
                    && let Some(d) = &duration
                {
                    e.end = crate::duration::end(&e.start, d)
                        .ok_or(Error::Invalid("Invalid event duration"))?;
                }
                e.pending &= !recurring && !cancelled && !etag.is_empty();
                if !cancelled {
                    result.push(e)
                }
            }
            depth = depth.saturating_sub(1)
        } else if depth == 2
            && let Some(e) = event.as_mut()
        {
            let (r, c) = parse_event_field(e, head, key, value, email, &mut duration)?;
            recurring |= r;
            cancelled |= c;
        }
    }
    Ok(result)
}

/// Validate and extract all expanded VEVENTs from a read-only calendar folder
/// file in a single pass.
pub(super) fn parse_folder_events(raw: &str, file_name: &str) -> Result<Vec<Event>, Error> {
    let trimmed = raw.trim_start_matches('\u{feff}');
    if !raw
        .trim()
        .trim_start_matches('\u{feff}')
        .lines()
        .next()
        .is_some_and(|s| s.eq_ignore_ascii_case("BEGIN:VCALENDAR"))
    {
        return Err(Error::Invalid("Incomplete iCalendar file"));
    }
    let mut stack: Vec<String> = Vec::new();
    let mut result = Vec::new();
    let mut event = None;
    let mut duration: Option<String> = None;
    let mut cancelled = false;
    let mut index = 0usize;
    for line in lines(trimmed) {
        let Some((head, value)) = split(&line, ':') else {
            continue;
        };
        if head.eq_ignore_ascii_case("BEGIN") {
            stack.push(value.to_ascii_uppercase());
            if stack.len() == 2 && value.eq_ignore_ascii_case("VEVENT") {
                duration = None;
                event = Some(Event {
                    recurrence_id: String::new(),
                    id: String::new(),
                    etag: String::new(),
                    title: "(Untitled event)".into(),
                    start: String::new(),
                    end: String::new(),
                    pending: false,
                    own_attendee: String::new(),
                    accepted_guests: Vec::new(),
                });
                cancelled = false;
            }
            continue;
        }
        if head.eq_ignore_ascii_case("END") {
            let expected = value.to_ascii_uppercase();
            if stack.pop().as_deref() != Some(expected.as_str()) {
                return Err(Error::Invalid("Invalid iCalendar component"));
            }
            if stack.len() == 1
                && expected == "VEVENT"
                && let Some(mut e) = event.take()
                && !cancelled
            {
                if e.end.is_empty()
                    && let Some(d) = &duration
                {
                    e.end = crate::duration::end(&e.start, d)
                        .ok_or(Error::Invalid("Invalid event duration"))?;
                }
                e.id = format!("{file_name}#{index}");
                index += 1;
                result.push(e);
            }
            continue;
        }
        let key = head.split(';').next().unwrap_or("");
        if stack.last().is_some_and(|s| s == "VEVENT")
            && (key.eq_ignore_ascii_case("RRULE")
                || key.eq_ignore_ascii_case("RDATE")
                || key.eq_ignore_ascii_case("EXRULE"))
        {
            return Err(Error::Invalid(
                "Export expanded recurring occurrences to the calendar folder",
            ));
        }
        if stack.len() == 2
            && let Some(e) = event.as_mut()
        {
            let (_, c) = parse_event_field(e, head, key, value, "", &mut duration)?;
            cancelled |= c;
        }
    }
    if !stack.is_empty() {
        return Err(Error::Invalid("Incomplete iCalendar file"));
    }
    Ok(result)
}
pub(super) fn serialize(lines: impl IntoIterator<Item = String>) -> String {
    let mut output = String::new();
    for line in lines {
        let mut width = 0;
        for c in line.chars() {
            if width + c.len_utf8() > 75 {
                output.push_str("\r\n ");
                width = 1
            }
            output.push(c);
            width += c.len_utf8()
        }
        output.push_str("\r\n");
    }
    output
}
pub(super) fn accepted(raw: &str, email: &str) -> Result<String, Error> {
    let mut lines: Vec<String> = lines(raw).map(Cow::into_owned).collect();
    let mut depth = 0usize;
    let mut in_event = false;
    let mut events = 0;
    let mut changed = 0;
    for line in &mut lines {
        let Some((head, value)) = split(line, ':') else {
            continue;
        };
        if head.eq_ignore_ascii_case("BEGIN") {
            depth += 1;
            if depth == 2 && value.eq_ignore_ascii_case("VEVENT") {
                events += 1;
                in_event = true
            }
        } else if head.eq_ignore_ascii_case("END") {
            if depth == 2 {
                in_event = false
            }
            depth = depth.saturating_sub(1)
        } else if depth == 2 && in_event {
            if head.eq_ignore_ascii_case("RRULE")
                || head.eq_ignore_ascii_case("RECURRENCE-ID")
                || (head.eq_ignore_ascii_case("STATUS") && value.eq_ignore_ascii_case("CANCELLED"))
            {
                return Err(Error::Invalid(
                    "Cannot accept this series or cancelled event",
                ));
            }
            if let Some(new) = attendee(head, value, email) {
                *line = new;
                changed += 1
            }
        }
    }
    if changed != 1 || events != 1 {
        return Err(Error::Invalid("Refresh this invitation before accepting"));
    }
    Ok(serialize(lines))
}
pub(super) fn invitation(i: &Invitation, organizer: &str) -> String {
    let title = i
        .title
        .replace('\\', "\\\\")
        .replace(',', "\\,")
        .replace(';', "\\;");
    let now = DateTime::<Utc>::from(std::time::SystemTime::now());
    serialize([
        "BEGIN:VCALENDAR".into(),
        "VERSION:2.0".into(),
        "PRODID:-//Moonmail//Calendar//EN".into(),
        "BEGIN:VEVENT".into(),
        format!("UID:{}", i.uid),
        format!("DTSTAMP:{}", now.format("%Y%m%dT%H%M%SZ")),
        format!("DTSTART:{}", i.start.format("%Y%m%dT%H%M%SZ")),
        format!("DTEND:{}", i.end.format("%Y%m%dT%H%M%SZ")),
        format!("SUMMARY:{title}"),
        format!("ORGANIZER:mailto:{organizer}"),
        format!(
            "ATTENDEE;PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:{}",
            i.guest
        ),
        "END:VEVENT".into(),
        "END:VCALENDAR".into(),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_and_caldav_reject_unknown_zones_and_project_known_zones() -> Result<(), Error> {
        let raw = "BEGIN:VCALENDAR\r\nBEGIN:VTIMEZONE\r\nTZID:Custom/Office\r\nBEGIN:STANDARD\r\nDTSTART:19700101T000000\r\nTZOFFSETFROM:-0500\r\nTZOFFSETTO:-0500\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\nBEGIN:VEVENT\r\nDTSTART;TZID=\"Custom/Office\":20260101T090000\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        assert!(matches!(
            events(raw, "/a", "etag", ""),
            Err(Error::Invalid(_))
        ));
        assert!(matches!(
            parse_folder_events(raw, "a.ics"),
            Err(Error::Invalid(_))
        ));
        let known = raw.replace("Custom/Office", "America/New_York");
        for result in [
            events(&known, "/a", "etag", "")?,
            parse_folder_events(&known, "a.ics")?,
        ] {
            let span = result[0]
                .span_in(&Utc)
                .ok_or(Error::Invalid("Missing event time"))?;
            assert_eq!(span.0.to_string(), "2026-01-01 14:00:00");
        }
        Ok(())
    }
}
