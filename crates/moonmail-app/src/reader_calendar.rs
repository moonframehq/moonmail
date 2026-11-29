//! A read-only summary of an iCalendar (RFC 5545) invitation. Only the first
//! VEVENT is shown. Times are displayed as written: UTC values say UTC, values
//! with a TZID name that zone, and floating times say so. Moonmail does not
//! convert zones or send iMIP replies.
use serde::Serialize;

const MAX_CALENDAR: usize = 256 * 1024;
const MAX_FIELD: usize = 500;

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct EventSummary {
    pub method: String,
    pub title: String,
    pub starts: String,
    pub ends: String,
    pub organizer: String,
    pub location: String,
    pub status: String,
}

impl EventSummary {
    pub fn heading(&self) -> &'static str {
        match self.method.as_str() {
            "REQUEST" => "Invitation",
            "CANCEL" => "Event cancelled",
            "REPLY" => "Invitation reply",
            "COUNTER" => "Proposed new time",
            _ => "Calendar event",
        }
    }
}

/// Logical lines after RFC 5545 unfolding (CRLF or LF followed by space/tab).
fn unfold(text: &str) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for line in text.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if let Some(rest) = line.strip_prefix([' ', '\t'])
            && let Some(last) = lines.last_mut()
        {
            last.push_str(rest);
        } else {
            lines.push(line.to_owned());
        }
    }
    lines
}

fn unescape(value: &str) -> String {
    let mut out = String::new();
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('n' | 'N') => out.push(' '),
                Some(other) => out.push(other),
                None => {},
            }
        } else if !ch.is_control() {
            out.push(ch);
        }
    }
    out.chars()
        .take(MAX_FIELD)
        .collect::<String>()
        .trim()
        .to_owned()
}

/// Split `NAME;P=V;Q="x:y":VALUE`, honouring quoted parameter values.
type Params = Vec<(String, String)>;

fn property(line: &str) -> Option<(String, Params, &str)> {
    let mut quoted = false;
    let colon = line.char_indices().find_map(|(index, ch)| {
        if ch == '"' {
            quoted = !quoted;
        }
        (ch == ':' && !quoted).then_some(index)
    })?;
    let (head, value) = (&line[..colon], &line[colon + 1..]);
    let mut parts = head.split(';');
    let name = parts.next()?.trim().to_ascii_uppercase();
    let params = parts
        .filter_map(|part| part.split_once('='))
        .map(|(key, value)| {
            (
                key.trim().to_ascii_uppercase(),
                value.trim_matches('"').to_owned(),
            )
        })
        .collect();
    Some((name, params, value))
}

fn param<'a>(params: &'a [(String, String)], key: &str) -> Option<&'a str> {
    params
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.as_str())
}

fn time(value: &str, params: &[(String, String)]) -> String {
    let value = value.trim();
    let digits = |range: std::ops::Range<usize>| {
        value
            .get(range)
            .filter(|s| s.bytes().all(|b| b.is_ascii_digit()))
    };
    let (Some(year), Some(month), Some(day)) = (digits(0..4), digits(4..6), digits(6..8)) else {
        return unescape(value);
    };
    let date = format!("{year}-{month}-{day}");
    if value.len() == 8 || param(params, "VALUE") == Some("DATE") {
        return format!("{date} (all day)");
    }
    let (Some(hour), Some(minute)) = (digits(9..11), digits(11..13)) else {
        return unescape(value);
    };
    let zone = if value.ends_with('Z') {
        "UTC".to_owned()
    } else if let Some(zone) = param(params, "TZID") {
        unescape(zone)
    } else {
        "floating time".to_owned()
    };
    format!("{date} {hour}:{minute} ({zone})")
}

fn person(value: &str, params: &[(String, String)]) -> String {
    let address = value
        .trim()
        .strip_prefix("mailto:")
        .or_else(|| value.trim().strip_prefix("MAILTO:"))
        .unwrap_or(value.trim());
    let address = unescape(address);
    match param(params, "CN")
        .map(unescape)
        .filter(|name| !name.is_empty())
    {
        Some(name) if !address.is_empty() => format!("{name} <{address}>"),
        Some(name) => name,
        None => address,
    }
}

/// Parse the first event. Returns None when there is no VEVENT or the input is
/// too large to inspect on the selection path.
pub fn summary(bytes: &[u8]) -> Option<EventSummary> {
    if bytes.len() > MAX_CALENDAR {
        return None;
    }
    let text = String::from_utf8_lossy(bytes);
    let mut event = EventSummary::default();
    let mut depth = Vec::new();
    let mut found = false;
    for line in unfold(&text) {
        let Some((name, params, value)) = property(&line) else {
            continue;
        };
        match name.as_str() {
            "BEGIN" => depth.push(value.trim().to_ascii_uppercase()),
            "END" => {
                if depth.pop().as_deref() == Some("VEVENT")
                    && depth.last().map(String::as_str) == Some("VCALENDAR")
                {
                    found = true;
                }
            },
            "METHOD" if depth.len() == 1 => event.method = unescape(value).to_ascii_uppercase(),
            _ if found || depth.last().map(String::as_str) != Some("VEVENT") => {},
            "SUMMARY" => event.title = unescape(value),
            "DTSTART" => event.starts = time(value, &params),
            "DTEND" => event.ends = time(value, &params),
            "ORGANIZER" => event.organizer = person(value, &params),
            "LOCATION" => event.location = unescape(value),
            "STATUS" => event.status = unescape(value).to_ascii_uppercase(),
            _ => {},
        }
        if found && !event.method.is_empty() {
            break;
        }
    }
    (found || !event.title.is_empty() || !event.starts.is_empty()).then(|| {
        if event.title.is_empty() {
            event.title = "(Untitled event)".into();
        }
        event
    })
}

fn escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// A self-contained card fragment. All values are escaped text.
pub fn card(event: &EventSummary) -> String {
    let mut rows = String::new();
    let when = if event.ends.is_empty() {
        event.starts.clone()
    } else {
        format!("{} – {}", event.starts, event.ends)
    };
    for (label, value) in [
        ("When", when.as_str()),
        ("Organizer", event.organizer.as_str()),
        ("Location", event.location.as_str()),
    ] {
        if !value.is_empty() {
            rows.push_str(&format!(
                "<tr><th>{label}</th><td>{}</td></tr>",
                escape(value)
            ));
        }
    }
    let status = if event.status == "CANCELLED" && event.method != "CANCEL" {
        " · cancelled"
    } else {
        ""
    };
    format!(
        r#"<div class="mm-event"><div class="mm-event-kind">{}{status}</div><div class="mm-event-title">{}</div><table class="mm-fields">{rows}</table></div>"#,
        event.heading(),
        escape(&event.title)
    )
}

#[cfg(test)]
mod tests {
    use {super::*, anyhow::Context};

    #[test]
    fn invitation_fields_unfold_unescape_and_keep_zones_as_written() -> anyhow::Result<()> {
        let ics = "BEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\nBEGIN:VTIMEZONE\r\nTZID:Europe/Paris\r\nBEGIN:STANDARD\r\nDTSTART:19701025T030000\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\nBEGIN:VEVENT\r\nSUMMARY:Quarterly \r\n review\\, part 2\r\nDTSTART;TZID=Europe/Paris:20261201T150000\r\nDTEND:20261201T153000Z\r\nORGANIZER;CN=\"Alice Fixture\":mailto:alice@stal.test\r\nLOCATION:Room 4\\; east wing\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nSUMMARY:Second\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let event = summary(ics.as_bytes()).context("event")?;
        assert_eq!(event.method, "REQUEST");
        assert_eq!(event.title, "Quarterly review, part 2");
        assert_eq!(event.starts, "2026-12-01 15:00 (Europe/Paris)");
        assert_eq!(event.ends, "2026-12-01 15:30 (UTC)");
        assert_eq!(event.organizer, "Alice Fixture <alice@stal.test>");
        assert_eq!(event.location, "Room 4; east wing");
        let html = card(&event);
        assert!(html.contains("Invitation") && html.contains("Room 4; east wing"));
        let hostile = summary(b"BEGIN:VCALENDAR\nBEGIN:VEVENT\nSUMMARY:<script>x</script>\nDTSTART;VALUE=DATE:20261224\nEND:VEVENT\nEND:VCALENDAR\n").context("event")?;
        assert_eq!(hostile.starts, "2026-12-24 (all day)");
        assert!(!card(&hostile).contains("<script>"));
        assert!(summary(b"BEGIN:VCALENDAR\nEND:VCALENDAR\n").is_none());
        assert!(summary(&vec![b'a'; MAX_CALENDAR + 1]).is_none());
        Ok(())
    }
}
