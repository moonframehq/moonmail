//! A read-only snapshot of expanded iCalendar events published by an external producer.
use {
    crate::{Calendar, CalendarApi, Error, Event, Invitation, Window, ical},
    moonmail_network::WriteAccess,
    std::{ffi::OsString, fs, io::Read, path::PathBuf, time::SystemTime},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderFingerprint {
    entries: Vec<(OsString, u64, Option<SystemTime>)>,
}

impl FolderFingerprint {
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

pub struct Folder(pub PathBuf);

impl Folder {
    /// Inspect `.ics` file metadata in the folder without reading file contents.
    pub fn fingerprint(&self) -> Result<FolderFingerprint, Error> {
        let mut entries = Vec::new();
        for entry in fs::read_dir(&self.0)? {
            let entry = entry?;
            let path = entry.path();
            if entry.file_type()?.is_file()
                && path
                    .extension()
                    .is_some_and(|s| s.eq_ignore_ascii_case("ics"))
            {
                let meta = entry.metadata()?;
                entries.push((entry.file_name(), meta.len(), meta.modified().ok()));
                if entries.len() > 10000 {
                    return Err(Error::Invalid("Calendar folder exceeds 10,000 files"));
                }
            }
        }
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(FolderFingerprint { entries })
    }

    /// Read, validate, and parse every `.ics` file in the folder once.
    pub fn load_all(&self) -> Result<(FolderFingerprint, Calendar, Vec<Event>), Error> {
        let fingerprint = self.fingerprint()?;
        let calendar = Calendar {
            id: "ics".into(),
            name: self
                .0
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("Calendar folder")
                .into(),
        };
        let mut result = Vec::new();
        let mut remaining = 32 * 1024 * 1024;
        for (file_name, _, _) in &fingerprint.entries {
            let path = self.0.join(file_name);
            let mut raw = String::new();
            let size = fs::File::open(&path)?
                .take(remaining + 1)
                .read_to_string(&mut raw)? as u64;
            remaining = remaining
                .checked_sub(size)
                .ok_or(Error::Invalid("Calendar folder exceeds 32 MiB"))?;
            let prefix = file_name.to_string_lossy();
            for event in ical::parse_folder_events(&raw, &prefix)? {
                let (start, end) = event
                    .span_in(&chrono::Utc)
                    .ok_or(Error::Invalid("Invalid event time in calendar folder"))?;
                if end < start {
                    return Err(Error::Invalid("Calendar event ends before its start"));
                }
                result.push(event);
            }
        }
        Ok((fingerprint, calendar, result))
    }
}

impl CalendarApi for Folder {
    type Error = Error;
    fn calendars(&self) -> Result<Vec<Calendar>, Error> {
        Ok(vec![Calendar {
            id: "ics".into(),
            name: self
                .0
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("Calendar folder")
                .into(),
        }])
    }

    fn events(&self, _: &Calendar, window: &Window) -> Result<Vec<Event>, Error> {
        let (_, _, all) = self.load_all()?;
        let mut result = Vec::new();
        for event in all {
            let (start, end) = event
                .span_in(&chrono::Utc)
                .ok_or(Error::Invalid("Invalid event time in calendar folder"))?;
            let intersects = start.date() < window.end
                && (end.date() > window.start
                    || (end.date() == window.start
                        && (end.time() != chrono::NaiveTime::MIN || start == end)));
            if intersects {
                result.push(event);
            }
        }
        Ok(result)
    }

    fn invite(&self, _: &WriteAccess, _: &Calendar, _: &Invitation) -> Result<(), Error> {
        Err(Error::Invalid("Calendar folders are read-only"))
    }
    fn accept(&self, _: &WriteAccess, _: &Calendar, _: &Event) -> Result<(), Error> {
        Err(Error::Invalid("Calendar folders are read-only"))
    }
}
