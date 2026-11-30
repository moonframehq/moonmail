//! Blocking calendar adapters. Call from a connection-owning worker.
mod dav;
mod duration;
mod event;
mod folder;
pub use folder::{Folder, FolderFingerprint};
mod google;
mod ical;
mod imip;
pub use imip::{MailReply, mail_reply};
mod http;
pub use {
    dav::CalDav,
    event::{Calendar, CalendarApi, Event, Invitation, Window},
    google::Google,
    http::Error,
};
