//! Calendar navigation uses civil dates. Timed events are laid out in system local time.
use {
    anyhow::{Context, Result, bail, ensure},
    chrono::{Datelike, Days, Local, Months, NaiveDate, NaiveDateTime, Timelike},
    moonmail_calendar::Window,
    serde::Serialize,
};

const MONTH_NAMES: [&str; 12] = [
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

const DAY_NUMBERS: [&str; 32] = [
    "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15", "16",
    "17", "18", "19", "20", "21", "22", "23", "24", "25", "26", "27", "28", "29", "30", "31",
];

#[derive(Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Mode {
    Day,
    Week,
    Month,
    Year,
}
impl Mode {
    pub(super) fn parse(s: &str) -> Result<Self> {
        Ok(match s {
            "day" => Self::Day,
            "week" => Self::Week,
            "" | "month" => Self::Month,
            "year" => Self::Year,
            _ => bail!("Unknown calendar view"),
        })
    }
}

#[derive(Clone, PartialEq, Serialize)]
pub(super) struct DayCell {
    pub id: NaiveDate,
    pub day: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub today: bool,
    pub outside: bool,
    pub count: usize,
}

#[derive(Clone, PartialEq, Serialize)]
pub(super) struct MonthCell {
    pub name: &'static str,
    pub anchor: NaiveDate,
    pub weeks: Vec<Vec<DayCell>>,
}

#[derive(Clone, PartialEq, Serialize)]
pub(super) struct Block {
    pub id: String,
    pub day: NaiveDate,
    pub start: f64,
    pub finish: f64,
    pub title: String,
    pub all_day: bool,
    pub time: String,
}

#[derive(PartialEq, Serialize)]
pub(super) struct Layout {
    pub anchor: NaiveDate,
    pub mode: Mode,
    title: String,
    today: NaiveDate,
    previous: NaiveDate,
    next: NaiveDate,
    days: Vec<DayCell>,
    weeks: Vec<Vec<DayCell>>,
    months: Vec<MonthCell>,
    blocks: Vec<Block>,
}

pub(super) struct TimedSpan<'a> {
    pub start: NaiveDateTime,
    pub end: NaiveDateTime,
    pub all_day: bool,
    pub title: &'a str,
}

fn monday(d: NaiveDate) -> NaiveDate {
    d - Days::new(d.weekday().num_days_from_monday().into())
}
fn first(d: NaiveDate) -> Result<NaiveDate> {
    d.with_day(1).context("Invalid calendar month")
}
fn month_bounds(d: NaiveDate) -> Result<(NaiveDate, NaiveDate)> {
    let d = first(d)?;
    let last = (d + Months::new(1)) - Days::new(1);
    Ok((monday(d), monday(last) + Days::new(7)))
}
pub(super) fn window(d: NaiveDate, mode: Mode) -> Result<Window> {
    ensure!(
        (1900..=9998).contains(&d.year()),
        "Choose a date between 1900 and 9998"
    );
    let (start, end) = match mode {
        Mode::Day => (d, d + Days::new(1)),
        Mode::Week => (monday(d), monday(d) + Days::new(7)),
        Mode::Month => month_bounds(d)?,
        Mode::Year => {
            let start = NaiveDate::from_ymd_opt(d.year(), 1, 1).context("Invalid year")?;
            (start, start + Months::new(12))
        },
    };
    Ok(Window { start, end })
}
fn hours(t: NaiveDateTime) -> f64 {
    f64::from(t.num_seconds_from_midnight()) / 3600.0
}
impl Layout {
    pub(super) fn title(&self) -> &str {
        &self.title
    }

    pub(super) fn today(&self) -> NaiveDate {
        self.today
    }

    #[cfg(test)]
    pub(super) fn new(
        d: NaiveDate,
        mode: Mode,
        events: &[moonmail_calendar::Event],
    ) -> Result<Self> {
        let spans = events.iter().filter_map(|e| {
            let (start, end) = e.span_in(&Local)?;
            Some(TimedSpan {
                start,
                end,
                all_day: e.start.len() == 10,
                title: &e.title,
            })
        });
        Self::from_spans(d, mode, spans)
    }

    pub(super) fn from_spans<'a>(
        d: NaiveDate,
        mode: Mode,
        events: impl IntoIterator<Item = TimedSpan<'a>>,
    ) -> Result<Self> {
        let w = window(d, mode)?;
        let today = Local::now().date_naive();
        let total_days = usize::try_from((w.end - w.start).num_days().max(0)).unwrap_or(0);
        let mut counts = vec![0usize; total_days];
        let mut blocks = Vec::new();
        for (index, e) in events.into_iter().enumerate() {
            let start = e.start;
            let mut end = e.end;
            // Instantaneous events and a meeting crossing the autumn clock change still need a visible card.
            if end <= start {
                end = start
                    .checked_add_signed(chrono::Duration::minutes(15))
                    .context("Invalid event time")?;
            }
            let mut day = start.date().max(w.start);
            let time = if mode == Mode::Year {
                String::new()
            } else if e.all_day {
                "All day".to_owned()
            } else {
                format!("{:02}:{:02}", start.hour(), start.minute())
            };
            while day < w.end && day <= end.date() {
                let from = if day == start.date() {
                    hours(start)
                } else {
                    0.
                };
                let to = if day == end.date() { hours(end) } else { 24. };
                if to > from {
                    if let Ok(offset) = usize::try_from((day - w.start).num_days())
                        && let Some(slot) = counts.get_mut(offset)
                    {
                        *slot += 1;
                    }
                    if mode != Mode::Year {
                        ensure!(blocks.len() < 12000, "Too many events in this period");
                        blocks.push(Block {
                            id: (index + 1).to_string(),
                            day,
                            start: from,
                            finish: to,
                            title: e.title.to_owned(),
                            all_day: e.all_day,
                            time: time.clone(),
                        });
                    }
                }
                day = day.succ_opt().context("Invalid event date")?;
            }
        }
        let count_for = |day: NaiveDate| -> usize {
            usize::try_from((day - w.start).num_days())
                .ok()
                .and_then(|offset| counts.get(offset).copied())
                .unwrap_or(0)
        };
        let cell = |day: NaiveDate, month: u32, with_label: bool| DayCell {
            id: day,
            day: DAY_NUMBERS.get(day.day() as usize).copied().unwrap_or("1"),
            label: with_label.then(|| day.format("%a %e").to_string()),
            today: day == today,
            outside: day.month() != month,
            count: count_for(day),
        };
        let weeks_of = |month: NaiveDate| -> Result<Vec<Vec<DayCell>>> {
            let (start, end) = month_bounds(month)?;
            let days: Vec<_> = start
                .iter_days()
                .take_while(|day| *day < end)
                .map(|day| cell(day, month.month(), false))
                .collect();
            Ok(days.chunks(7).map(<[_]>::to_vec).collect())
        };
        let (previous, next, title) = match mode {
            Mode::Day => (
                d - Days::new(1),
                d + Days::new(1),
                d.format("%A, %B %-d, %Y").to_string(),
            ),
            Mode::Week => (
                d - Days::new(7),
                d + Days::new(7),
                format!(
                    "{} – {}",
                    w.start.format("%b %-d, %Y"),
                    (w.end - Days::new(1)).format("%b %-d, %Y")
                ),
            ),
            Mode::Month => (
                d - Months::new(1),
                d + Months::new(1),
                d.format("%B %Y").to_string(),
            ),
            Mode::Year => (
                d - Months::new(12),
                d + Months::new(12),
                d.year().to_string(),
            ),
        };
        let days = if matches!(mode, Mode::Week | Mode::Day) {
            w.start
                .iter_days()
                .take_while(|a| *a < w.end)
                .map(|a| cell(a, d.month(), true))
                .collect()
        } else {
            Vec::new()
        };
        let weeks = if mode == Mode::Month {
            weeks_of(d)?
        } else {
            Vec::new()
        };
        let mut months = Vec::new();
        if mode == Mode::Year {
            months.reserve(12);
            for (n, name) in MONTH_NAMES.iter().enumerate() {
                let m = w.start + Months::new(n as u32);
                months.push(MonthCell {
                    name,
                    anchor: m,
                    weeks: weeks_of(m)?,
                });
            }
        }
        Ok(Self {
            mode,
            anchor: d,
            today,
            previous,
            next,
            title,
            days,
            weeks,
            months,
            blocks,
        })
    }
}

#[cfg(test)]
mod tests {
    use {
        super::*,
        moonmail_calendar::{CalendarApi, Folder},
        std::fs,
    };

    #[test]
    fn folder_events_survive_replacement_failure_and_use_exclusive_ends() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("work.IcS");
        fs::write(&path, include_str!("../../../fixtures/caldav/studio.ics"))?;
        fs::write(tmp.path().join("partial.tmp"), "unfinished")?;
        let folder = Folder(tmp.path().into());
        let calendar = folder.calendars()?.pop().context("Missing folder")?;
        let day = "2026-11-25".parse()?;
        let events = folder.events(&calendar, &window(day, Mode::Month)?)?;
        let month = Layout::new(day, Mode::Month, &events)?;
        let dates: Vec<_> = month
            .blocks
            .iter()
            .filter(|b| b.title == "Open studio")
            .map(|b| b.day.to_string())
            .collect();
        assert_eq!(dates, ["2026-11-24", "2026-11-25"]);
        assert_eq!(month.weeks[0][0].id.to_string(), "2026-10-26");
        let day_view = Layout::new(day, Mode::Day, &events)?;
        assert_eq!(day_view.blocks.iter().filter(|b| !b.all_day).count(), 3);
        assert_eq!(day_view.days.len(), 1);
        let year = Layout::new(day, Mode::Year, &events)?;
        assert_eq!(year.months.len(), 12);
        assert_eq!(year.months[10].weeks[4][2].count, 4);
        let week = window("2027-01-01".parse()?, Mode::Week)?;
        assert_eq!(week.start.to_string(), "2026-12-28");
        assert_eq!(week.end.to_string(), "2027-01-04");
        fs::write(&path, "BEGIN:VCALENDAR\nBEGIN:VEVENT\n")?;
        assert!(folder.events(&calendar, &week).is_err());
        fs::remove_file(path)?;
        assert!(folder.events(&calendar, &week)?.is_empty());
        Ok(())
    }
}
