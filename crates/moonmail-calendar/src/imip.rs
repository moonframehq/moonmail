//! A minimal iTIP attendee reply to one mailed VEVENT. Only the scheduling
//! identity, organizer, sequence and recurrence identifier cross into the reply.
use {
    crate::{
        event::address,
        ical::{attendee, lines, serialize, split},
    },
    chrono::{DateTime, Utc},
};

pub struct MailReply {
    pub organizer: String,
    pub calendar: String,
}
pub fn mail_reply(raw: &[u8], email: &str) -> Option<MailReply> {
    if raw.len() > 256 * 1024 || !address(email) {
        return None;
    }
    let mut stack = Vec::new();
    let mut method = None;
    let mut organizer = None;
    let mut uid = None;
    let mut sequence = None;
    let mut recurrence = None;
    let mut events = 0;
    let mut own = false;
    for line in lines(std::str::from_utf8(raw).ok()?) {
        if line.chars().any(|c| c.is_control()) {
            return None;
        }
        let Some((head, value)) = split(&line, ':') else {
            continue;
        };
        let key = head.split(';').next()?.to_ascii_uppercase();
        match key.as_str() {
            "BEGIN" => {
                if value.eq_ignore_ascii_case("VEVENT") {
                    events += 1
                }
                stack.push(value.to_ascii_uppercase());
                continue;
            },
            "END" => {
                if !stack.pop()?.eq_ignore_ascii_case(value) {
                    return None;
                }
                continue;
            },
            "METHOD" if stack == ["VCALENDAR"] => {
                if method
                    .replace(value.eq_ignore_ascii_case("REQUEST"))
                    .is_some()
                {
                    return None;
                }
                continue;
            },
            _ => {},
        }
        if stack != ["VCALENDAR", "VEVENT"] {
            continue;
        }
        match key.as_str() {
            "UID" => {
                if value.is_empty() || uid.replace(format!("UID:{value}")).is_some() {
                    return None;
                }
            },
            "SEQUENCE" => sequence = Some(format!("SEQUENCE:{}", value.parse::<u32>().ok()?)),
            "RECURRENCE-ID" => recurrence = Some(line.into_owned()),
            "ORGANIZER" => {
                if !value.get(..7)?.eq_ignore_ascii_case("mailto:")
                    || !address(value.get(7..)?)
                    || organizer.replace(value[7..].to_owned()).is_some()
                {
                    return None;
                }
            },
            "ATTENDEE" => own |= attendee(head, value, email).is_some(),
            "STATUS" if value.eq_ignore_ascii_case("CANCELLED") => return None,
            _ => {},
        }
    }
    if method != Some(true) || events != 1 || !own || !stack.is_empty() {
        return None;
    }
    let organizer = organizer?;
    let mut reply = vec![
        "BEGIN:VCALENDAR".into(),
        "VERSION:2.0".into(),
        "PRODID:-//Moonmail//Calendar//EN".into(),
        "METHOD:REPLY".into(),
        "BEGIN:VEVENT".into(),
        uid?,
        format!(
            "DTSTAMP:{}",
            DateTime::<Utc>::from(std::time::SystemTime::now()).format("%Y%m%dT%H%M%SZ")
        ),
        format!("ORGANIZER:mailto:{organizer}"),
        format!("ATTENDEE;PARTSTAT=ACCEPTED:mailto:{email}"),
    ];
    reply.extend(sequence);
    reply.extend(recurrence);
    reply.extend(["END:VEVENT".into(), "END:VCALENDAR".into()]);
    Some(MailReply {
        organizer,
        calendar: serialize(reply),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reply_only_to_a_pending_request_for_this_address() {
        let raw = "BEGIN:VCALENDAR
METHOD:REQUEST
BEGIN:VEVENT
UID:fixture
SEQUENCE:4
ORGANIZER;CN=Host:mailto:host@example.test
ATTENDEE;CN=\"Peer; A:B\";RSVP=TRUE:mailto:bob@example.test
ATTENDEE:mailto:someone@example.test
END:VEVENT
END:VCALENDAR";
        let Some(reply) = mail_reply(raw.as_bytes(), "bob@example.test") else {
            panic!("missing reply")
        };
        assert_eq!(reply.organizer, "host@example.test");
        assert!(reply.calendar.contains("METHOD:REPLY\r\n"));
        assert!(reply.calendar.contains("SEQUENCE:4\r\n"));
        assert!(reply.calendar.contains("UID:fixture\r\n"));
        assert!(!reply.calendar.contains("someone@"));
        for invalid in [
            raw.replace("REQUEST", "REPLY"),
            raw.replace("REQUEST", "CANCEL"),
            raw.replace("bob@", "other@"),
            raw.replace("RSVP=TRUE", "PARTSTAT=ACCEPTED"),
        ] {
            assert!(mail_reply(invalid.as_bytes(), "bob@example.test").is_none());
        }
    }
}
