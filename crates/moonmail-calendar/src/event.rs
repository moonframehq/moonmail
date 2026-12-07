use {
    crate::Error,
    chrono::{DateTime, Local, NaiveDate, NaiveDateTime, TimeZone, Utc},
    moonmail_network::WriteAccess,
    serde::{Deserialize, Serialize},
};
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Calendar {
    pub id: String,
    pub name: String,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Event {
    pub id: String,
    pub etag: String,
    #[serde(skip)]
    pub recurrence_id: String,
    pub title: String,
    pub start: String,
    pub end: String,
    pub pending: bool,
    pub accepted_guests: Vec<String>,
    /// Authenticated attendee address when a provider requires it for RSVP.
    #[serde(skip)]
    pub own_attendee: String,
}
/// Project a DATE or DATE-TIME into a calendar grid. DATE values are civil dates
/// in every zone. Floating times follow the local clock.
fn wall_time(value: &str, zone: &impl TimeZone) -> Option<NaiveDateTime> {
    if value.len() == 10
        && let Ok(d) = value.parse::<NaiveDate>()
    {
        return d.and_hms_opt(0, 0, 0);
    }
    if value
        .as_bytes()
        .get(10)
        .is_some_and(|b| matches!(b, b'T' | b't'))
        && let Ok(t) = DateTime::parse_from_rfc3339(value)
    {
        return Some(t.with_timezone(zone).naive_local());
    }
    let (time, label) = split_time(value)?;
    if label == "UTC" {
        Some(
            Utc.from_utc_datetime(&time)
                .with_timezone(zone)
                .naive_local(),
        )
    } else if label.is_empty() || label == "(floating)" {
        Local
            .from_local_datetime(&time)
            .earliest()
            .map(|t| t.with_timezone(zone).naive_local())
    } else {
        label
            .parse::<chrono_tz::Tz>()
            .ok()?
            .from_local_datetime(&time)
            .earliest()
            .map(|t| t.with_timezone(zone).naive_local())
    }
}
pub(super) fn split_time(value: &str) -> Option<(NaiveDateTime, &str)> {
    let (date, rest) = value.split_once(' ')?;
    let (clock, label) = rest.split_once(' ').unwrap_or((rest, ""));
    let datetime = format!("{date} {clock}");
    let time = NaiveDateTime::parse_from_str(&datetime, "%Y-%m-%d %H:%M:%S")
        .or_else(|_| NaiveDateTime::parse_from_str(&datetime, "%Y-%m-%d %H:%M"))
        .ok()?;
    Some((time, label))
}

impl Event {
    pub fn span_in(&self, zone: &impl TimeZone) -> Option<(NaiveDateTime, NaiveDateTime)> {
        let start = wall_time(&self.start, zone)?;
        let end = if self.end.is_empty() {
            start.checked_add_signed(if self.start.len() == 10 {
                chrono::Duration::days(1)
            } else {
                chrono::Duration::zero()
            })?
        } else {
            wall_time(&self.end, zone)?
        };
        Some((start, end))
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Window {
    pub start: NaiveDate,
    pub end: NaiveDate,
}
pub struct Invitation {
    pub(crate) uid: String,
    pub(crate) title: String,
    pub(crate) guest: String,
    pub(crate) start: DateTime<Utc>,
    pub(crate) end: DateTime<Utc>,
}
pub(crate) fn address(value: &str) -> bool {
    value.len() <= 254
        && value
            .split_once('@')
            .is_some_and(|(name, host)| !name.is_empty() && !host.is_empty() && !host.contains('@'))
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"@._%+-".contains(&b))
}
impl Invitation {
    pub fn uid(&self) -> &str {
        &self.uid
    }
    pub fn title(&self) -> &str {
        &self.title
    }
    pub fn guest(&self) -> &str {
        &self.guest
    }
    pub fn start(&self) -> DateTime<Utc> {
        self.start
    }
    pub fn end(&self) -> DateTime<Utc> {
        self.end
    }
    pub fn new(
        uid: uuid::Uuid,
        title: &str,
        guest: &str,
        start: DateTime<Utc>,
        end: DateTime<Utc>,
    ) -> Result<Self, Error> {
        if title.trim().is_empty()
            || title.len() > 512
            || title.chars().any(char::is_control)
            || !address(guest)
            || end <= start
        {
            return Err(Error::Invalid(
                "Enter a title, guest email and an end time after the start",
            ));
        }
        Ok(Self {
            uid: uid.simple().to_string(),
            title: title.trim().into(),
            guest: guest.into(),
            start,
            end,
        })
    }
}
/// Lists resources matching a half-open UTC date range. Mutations use server scheduling.
/// Accept updates only the authenticated attendee and requires the listed revision.
pub trait CalendarApi {
    type Error: std::error::Error + Send + Sync + 'static;
    fn calendars(&self) -> Result<Vec<Calendar>, Self::Error>;
    fn events(&self, calendar: &Calendar, window: &Window) -> Result<Vec<Event>, Self::Error>;
    /// Changing a calendar needs the account's permission to change its server.
    fn invite(
        &self,
        access: &WriteAccess,
        calendar: &Calendar,
        invite: &Invitation,
    ) -> Result<(), Self::Error>;
    fn accept(
        &self,
        access: &WriteAccess,
        calendar: &Calendar,
        event: &Event,
    ) -> Result<(), Self::Error>;
}
