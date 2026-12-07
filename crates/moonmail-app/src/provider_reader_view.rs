//! Reader state derived from the selected original: header fields, the file
//! strip, attached messages, calendar card, search marks, zoom, read-only
//! source views and List-Unsubscribe actions.
use {
    super::*,
    crate::reader_message::{self, ReaderMessage},
    std::sync::Arc,
};

const ZOOM_STEPS: [u16; 11] = [50, 67, 75, 80, 90, 100, 110, 125, 150, 175, 200];
const MAX_SOURCE: usize = 4 * 1024 * 1024;
/// Originals up to this size are inspected during the click (a few
/// milliseconds); larger ones, whose attachments and images take hundreds of
/// milliseconds to decode, are inspected on a thread.
const INLINE_INSPECT: usize = 1024 * 1024;

type Inspection = std::result::Result<ReaderMessage, String>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Source {
    Raw,
    Html,
}

pub(super) struct ReaderView {
    message: ReaderMessage,
    reply: Option<moonmail_calendar::MailReply>,
    notice: String,
    zoom: u16,
    source: Option<(Source, String)>,
    unsubscribe: Option<(MessageId, Receiver<std::result::Result<u16, String>>)>,
    unsubscribe_status: String,
    inspecting: Option<(MessageId, Receiver<Inspection>)>,
    safety_copied: bool,
    safety_copy_error: String,
}

impl Default for ReaderView {
    fn default() -> Self {
        Self {
            message: ReaderMessage::default(),
            reply: None,
            notice: String::new(),
            zoom: 100,
            source: None,
            unsubscribe: None,
            unsubscribe_status: String::new(),
            inspecting: None,
            safety_copied: false,
            safety_copy_error: String::new(),
        }
    }
}

impl ReaderView {
    pub(super) fn invalidate_source(&mut self) {
        self.source = None;
    }

    /// Forget everything tied to the previous message; zoom is a view setting.
    pub(super) fn reset(&mut self) {
        let zoom = self.zoom;
        *self = Self {
            zoom,
            ..Self::default()
        };
    }

    pub(super) fn set_notice(&mut self, notice: impl Into<String>) {
        self.notice = notice.into();
    }

    pub(super) fn message(&self) -> &ReaderMessage {
        &self.message
    }

    pub(super) fn safety_copied(&self) -> bool {
        self.safety_copied
    }

    pub(super) fn safety_copy_error(&self) -> &str {
        &self.safety_copy_error
    }

    pub(super) fn set_safety_copy_result(&mut self, result: std::result::Result<(), String>) {
        match result {
            Ok(()) => {
                self.safety_copied = true;
                self.safety_copy_error.clear();
            },
            Err(error) => {
                self.safety_copied = false;
                self.safety_copy_error = error;
            },
        }
    }
}

pub(super) struct Fragments {
    pub plain: String,
    pub rich: Option<String>,
    /// True when the plain alternative is exactly the message text, so a
    /// backend may use its dedicated plain-text path.
    pub plain_is_text: bool,
}

impl Mail {
    /// Read and verify the selected original once, for inspection and the
    /// security check alike.
    pub(super) fn read_original(&self, detail: &MailDetail) -> Result<Arc<[u8]>> {
        Ok(FileBlobs::new(&self.root).get(&detail.blob)?.into())
    }

    /// Parse the verified original once per selection. A structure the parser
    /// cannot inspect still shows its body; only the extras are missing.
    pub(super) fn inspect_message(&mut self, detail: &MailDetail, raw: Result<Arc<[u8]>>) {
        let id = detail.summary.id;
        self.view.inspecting = None;
        struct PreparedInspect {
            raw: Arc<[u8]>,
            outgoing: bool,
            cid: bool,
            trusted_auth: Vec<String>,
        }
        let prepared = (|| -> Result<PreparedInspect> {
            let raw = raw?;
            let archive = self.archive()?;
            let outgoing = archive.in_outgoing_mailbox(id)?;
            let trusted_auth = archive
                .message_account(id)
                .ok()
                .map(|account| reader_message::trusted_auth_domains(&self.root, &account))
                .unwrap_or_default();
            let cid = detail
                .html
                .as_deref()
                .is_some_and(|html| html.to_ascii_lowercase().contains("cid:"));
            Ok(PreparedInspect {
                raw,
                outgoing,
                cid,
                trusted_auth,
            })
        })();
        self.view.reply = None;
        let PreparedInspect {
            raw,
            outgoing,
            cid,
            trusted_auth,
        } = match prepared {
            Ok(prepared) => prepared,
            Err(error) => return self.apply_inspection(id, Err(format!("{error:#}"))),
        };
        if self.background.is_none() || raw.len() <= INLINE_INSPECT {
            let result = reader_message::read(&raw, outgoing, cid, &trusted_auth)
                .map_err(|e| format!("{e:#}"));
            return self.apply_inspection(id, result);
        }
        // The body is already in the reader; files and extra headers follow.
        self.view.message = ReaderMessage::default();
        self.attachments.clear();
        self.attachment_message = None;
        self.view.notice = "Reading attachments…".into();
        let (send, receive) = mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("moonmail-inspect".into())
            .spawn(move || {
                let start = std::time::Instant::now();
                let result = reader_message::read(&raw, outgoing, cid, &trusted_auth)
                    .map_err(|e| format!("{e:#}"));
                crate::perf::record("worker.inspect", start);
                let _ = send.send(result);
            });
        match spawned {
            Ok(_) => self.view.inspecting = Some((id, receive)),
            Err(error) => self.apply_inspection(id, Err(error.to_string())),
        }
    }

    /// Apply a finished threaded inspection if its message is still open.
    pub(super) fn poll_inspection(&mut self) -> Result<bool> {
        let Some((id, receiver)) = &self.view.inspecting else {
            return Ok(false);
        };
        let id = *id;
        let result = match receiver.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return Ok(false),
            Err(mpsc::TryRecvError::Disconnected) => Err("Inspection stopped".into()),
        };
        self.view.inspecting = None;
        let Some(detail) = self
            .selected
            .clone()
            .filter(|detail| detail.summary.id == id)
        else {
            return Ok(false);
        };
        self.apply_inspection(id, result);
        // Embedded images are part of the rendered page.
        self.prepare_reader(&detail)?;
        Ok(true)
    }

    pub(super) fn apply_inspection(&mut self, id: MessageId, result: Inspection) {
        self.view.notice.clear();
        match result {
            Ok(mut message) => {
                let has_files = message.has_files;
                if let Err(error) = self.write_high("record_attachments", move |archive| {
                    archive.record_attachments(id, has_files)
                }) {
                    tracing::warn!("attachment flag not recorded: {error}");
                }
                self.attachments = message.attachments.clone();
                self.attachment_message = Some(id);
                self.image_state
                    .set_embedded(message.images.resources.clone());
                if message.images.skipped > 0 {
                    self.view.notice = match message.images.skipped {
                        1 => "1 embedded image could not be shown".into(),
                        n => format!("{n} embedded images could not be shown"),
                    };
                }
                if let Some(invitation) = message.invitation.take()
                    && let Ok(account) = self
                        .archive()
                        .and_then(|archive| Ok(archive.message_account(id)?))
                {
                    self.view.reply = moonmail_calendar::mail_reply(&invitation, &account);
                }
                self.view.message = message;
            },
            Err(error) => {
                tracing::warn!("reader could not inspect message structure");
                self.view.message = ReaderMessage::default();
                self.attachments.clear();
                self.attachment_message = None;
                self.view.notice = format!("Attachments and headers unavailable: {error}");
            },
        }
    }

    pub(super) fn reset_reader_view(&mut self) {
        self.view.reset();
    }

    pub(super) fn reader_font(&self) -> crate::fonts::ReaderFont {
        let mut font = self.preferences.reader.clone();
        font.size = (u32::from(font.size) * u32::from(self.view.zoom) / 100).clamp(6, 64) as u16;
        font
    }

    pub(super) fn search_terms(&self) -> Vec<String> {
        if !self.query.search_matches || self.search.trim().is_empty() {
            return Vec::new();
        }
        let predicate = match &self.saved_predicate {
            Some(predicate) => Some(predicate.clone()),
            None => moonmail_search::parse_query(&self.search).ok(),
        };
        predicate
            .map(|predicate| crate::reader_highlight::terms(&predicate))
            .unwrap_or_default()
    }

    /// Plain and rich fragments with the calendar card above the body, search
    /// marks inside it, and attached messages below it. `rich` is sanitized.
    pub(super) fn reader_fragments(&self, detail: &MailDetail, rich: Option<String>) -> Fragments {
        if let Some((_, source)) = &self.view.source {
            return Fragments {
                plain: crate::page::plain_fragment(source),
                rich: Some(crate::page::plain_fragment(source)),
                plain_is_text: false,
            };
        }
        let terms = self.search_terms();
        let message = &self.view.message;
        let card = message
            .event
            .as_ref()
            .map(crate::reader_calendar::card)
            .unwrap_or_default();
        let compose = |body: String, rich: bool| {
            let body = crate::reader_highlight::highlight(&body, &terms);
            format!(
                "{card}{body}{}",
                reader_message::attached_fragment(&message.attached, rich)
            )
        };
        let plain_is_text = terms.is_empty() && card.is_empty() && message.attached.is_empty();
        Fragments {
            plain: compose(crate::page::plain_fragment(&detail.text), false),
            rich: rich.map(|rich| compose(rich, true)),
            plain_is_text,
        }
    }

    pub(super) fn accept_mail_invite(&mut self, message: &Data) -> Result<()> {
        let id = Self::reader_message_id(message)?;
        let detail = self
            .selected
            .as_ref()
            .filter(|d| d.summary.id == id)
            .context("Select the invitation first")?;
        let reply = self
            .view
            .reply
            .as_ref()
            .context("No pending invitation for this account")?;
        let account = self.archive()?.message_account(id)?;
        let raw = reply.calendar.as_bytes();
        let draft = Draft {
            id: self.archive()?.calendar_reply_draft_id(id)?,
            account,
            recipients: reply.organizer.clone(),
            subject: format!("Accepted: {}", detail.summary.subject),
            body: "I accept your invitation.".into(),
            attachments: vec![moonmail_store::DraftAttachment {
                calendar_reply: true,
                id: uuid::Uuid::new_v4().to_string(),
                name: "reply.ics".into(),
                blob: FileBlobs::attachments(&self.root).put(raw)?,
                bytes: raw.len() as u64,
            }],
            ..Default::default()
        };
        self.queue_draft(draft, true, QueueSource::CalendarReply)?;
        self.view.reply = None;
        Ok(())
    }
    fn reader_message_id(message: &Data) -> Result<MessageId> {
        Ok(MessageId(
            message
                .get("message")
                .and_then(Data::as_i64)
                .filter(|id| *id > 0)
                .context("Missing message ID")? as u64,
        ))
    }

    pub(super) fn handle_reader_view(&mut self, action: &str, message: &Data) -> Result<()> {
        let value = message
            .get("value")
            .and_then(Data::as_str)
            .unwrap_or_default();
        if action == "reader_zoom" {
            let index = ZOOM_STEPS
                .iter()
                .position(|step| *step >= self.view.zoom)
                .unwrap_or(ZOOM_STEPS.len() - 1);
            self.view.zoom = match value {
                "in" => ZOOM_STEPS[(index + 1).min(ZOOM_STEPS.len() - 1)],
                "out" => ZOOM_STEPS[index.saturating_sub(1)],
                "actual" => 100,
                _ => bail!("Unknown zoom step"),
            };
            if self.selected.is_some() {
                self.rebuild_reader()?;
            }
            return Ok(());
        }
        // Menu commands act on the current selection; reader buttons name it.
        let id = match message.get("message") {
            Some(_) => Self::reader_message_id(message)?,
            None if action == "reader_source" => {
                self.selected
                    .as_ref()
                    .context("Select a message")?
                    .summary
                    .id
            },
            None => bail!("Missing message ID"),
        };
        let detail = self.loaded_selected()?;
        anyhow::ensure!(
            detail.summary.id == id,
            "This reader action belongs to a different message"
        );
        match action {
            "reader_source" => {
                let current = self.view.source.as_ref().map(|(kind, _)| *kind);
                let value = match (value, current) {
                    ("raw", Some(Source::Raw)) | ("html", Some(Source::Html)) => "off",
                    _ => value,
                };
                self.view.source = match value {
                    "raw" => {
                        // FileBlobs verifies the content hash before returning bytes.
                        let raw = FileBlobs::new(&self.root).get(&detail.blob)?;
                        let shown = &raw[..raw.len().min(MAX_SOURCE)];
                        let mut text = String::from_utf8_lossy(shown).into_owned();
                        if raw.len() > MAX_SOURCE {
                            text.push_str(&format!(
                                "\n\n[Moonmail shows the first 4 MiB of {} bytes. Save .eml for the complete original.]",
                                raw.len()
                            ));
                        }
                        Some((Source::Raw, text))
                    },
                    "html" => Some((
                        Source::Html,
                        self.security
                            .view(&detail)
                            .as_ref()
                            .unwrap_or(&detail)
                            .html
                            .clone()
                            .context("This message has no HTML alternative")?,
                    )),
                    "off" => None,
                    _ => bail!("Unknown source view"),
                };
                self.rebuild_reader()?;
            },
            "reader_unsubscribe" => {
                let unsubscribe = self.view.message.unsubscribe.clone();
                match message.get("method").and_then(Data::as_str) {
                    Some("one_click") => {
                        anyhow::ensure!(!self.demo, "The demo keeps the network offline");
                        anyhow::ensure!(
                            message.get("confirmed").and_then(Data::as_bool) == Some(true),
                            "Confirm the one-click unsubscribe first"
                        );
                        anyhow::ensure!(
                            self.view.unsubscribe.is_none(),
                            "An unsubscribe request is already running"
                        );
                        let target = unsubscribe
                            .one_click
                            .context("This message offers no one-click unsubscribe")?;
                        let account = self.archive()?.message_account(id)?;
                        let access = Account::load_for(&self.root, &account)?
                            .context("Reconnect this message's account")?
                            .write_access()
                            .context("This account is read-only; nothing is sent")?;
                        let (send, receive) = mpsc::channel();
                        std::thread::spawn(move || {
                            let result = crate::reader_unsubscribe::post(&access, &target)
                                .map_err(|error| format!("{error:#}"));
                            let _ = send.send(result);
                        });
                        self.view.unsubscribe = Some((id, receive));
                        self.view.unsubscribe_status = format!(
                            "Sending unsubscribe request to {}…",
                            unsubscribe.one_click_host
                        );
                    },
                    Some("web") => {
                        let url = unsubscribe
                            .web
                            .context("This message offers no unsubscribe page")?;
                        open::that_detached(url)?;
                    },
                    Some("mail") => {
                        let mailto = unsubscribe
                            .mailto
                            .context("This message offers no unsubscribe address")?;
                        let original = self.archive()?.message_account(id)?;
                        let account = if moonmail_network::validate_address(&original).is_ok() {
                            original
                        } else {
                            self.configured_account()?
                        };
                        let identities = self.archive()?.identities(&account)?;
                        let headers = self
                            .archive()?
                            .reply_headers(
                                id,
                                &moonmail_mime::StalwartParser::default(),
                                &FileBlobs::new(&self.root),
                            )
                            .ok();
                        let identity = self.choose_reply_identity(
                            &account,
                            &identities,
                            headers.as_ref(),
                            Some(id),
                            None,
                        )?;
                        let draft = Draft {
                            id: uuid::Uuid::new_v4().to_string(),
                            identity,
                            account,
                            recipients: mailto.to,
                            subject: mailto.subject,
                            body: mailto.body,
                            ..Default::default()
                        };
                        // A draft only: the user reviews and sends it themselves.
                        let draft_to_save = draft.clone();
                        self.write_high("save_unsubscribe_draft", move |archive| {
                            archive.save_draft(&draft_to_save)
                        })?;
                        self.draft = Some(draft);
                        self.draft_before = None;
                    },
                    _ => bail!("Unknown unsubscribe method"),
                }
            },
            _ => {},
        }
        Ok(())
    }

    pub(super) fn poll_unsubscribe(&mut self) -> bool {
        let Some((id, receiver)) = &self.view.unsubscribe else {
            return false;
        };
        let result = match receiver.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return false,
            Err(mpsc::TryRecvError::Disconnected) => Err("The unsubscribe request stopped".into()),
        };
        let current = self.selected.as_ref().is_some_and(|d| d.summary.id == *id);
        self.view.unsubscribe = None;
        if current {
            self.view.unsubscribe_status = match result {
                Ok(status) => format!("Unsubscribe request accepted (HTTP {status})"),
                Err(error) => error,
            };
        }
        true
    }

    pub(super) fn reader_view_snapshot(&self, snapshot: &mut serde_json::Value) {
        let message = &self.view.message;
        let unsubscribe = &message.unsubscribe;
        snapshot["reader_fields"] = json!(message.fields);
        snapshot["reader_attachments"] = json!(message.strip());
        snapshot["reader_attached_count"] = json!(message.attached.len());
        snapshot["invitation_organizer"] = json!(self.view.reply.as_ref().map(|r| &r.organizer));
        snapshot["reader_event"] = json!(message.event);
        snapshot["reader_notice"] = json!(self.view.notice);
        snapshot["reader_zoom"] = json!(self.view.zoom);
        snapshot["reader_source"] = json!(self.view.source.as_ref().map(|(kind, _)| match kind {
            Source::Raw => "raw",
            Source::Html => "html",
        }));
        snapshot["unsubscribe"] = json!({
            "available": unsubscribe.available(),
            "one_click": unsubscribe.one_click.is_some() && !self.demo,
            "host": unsubscribe.one_click_host,
            "web": unsubscribe.web.is_some(),
            "mail": unsubscribe.mailto.is_some(),
            "running": self.view.unsubscribe.is_some(),
            "status": self.view.unsubscribe_status,
        });
    }
}
