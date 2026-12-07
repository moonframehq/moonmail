use {
    super::*,
    crate::reader_backend::{DocumentSlot, Native, NativePages, ReaderBackend, Renderer, WebKit},
    moonmail_core::MimeParser,
};

#[derive(Default, serde::Serialize)]
pub(super) struct OutboxReader {
    pub(super) id: Option<i64>,
    revision: u64,
    url: String,
    unavailable: bool,
    #[serde(skip)]
    documents: DocumentSlot,
}

impl Mail {
    pub fn with_outbox_documents(mut self, slot: DocumentSlot) -> Self {
        self.outbox_reader.documents = slot;
        self
    }

    pub(super) fn select_outbox(&mut self, id: i64) -> Result<()> {
        let item = self.archive()?.outbox_item(id)?;
        let reader = &mut self.outbox_reader;
        reader.id = Some(id);
        reader.revision = reader.revision.wrapping_add(1);
        reader.url.clear();
        reader.unavailable = true;
        reader.documents.replace(NativePages::default());
        // Older queues also keep the frozen wire message. A missing original
        // must still leave the delivery state and recovery actions accessible.
        let parsed = FileBlobs::new(&self.root)
            .get(&item.blob)
            .ok()
            .and_then(|raw| moonmail_mime::StalwartParser::default().parse(&raw).ok());
        let Some(mail) = parsed else {
            return Ok(());
        };
        let font = &self.preferences.reader;
        let plain = mail.text_body.as_deref().unwrap_or_default();
        let html = mail.html_body.filter(|_| plain.is_empty()).map(|source| {
            crate::page::sanitize_images(&source, Default::default(), Default::default())
        });
        match self.preferences.reader_renderer {
            Renderer::Native => {
                let document = if let Some(html) = html {
                    Native.prepare(&html, font)?
                } else {
                    Native.plain(plain, font)?
                };
                reader.documents.replace(NativePages {
                    revision: reader.revision,
                    plain: Some(document.into()),
                    rich: None,
                });
            },
            Renderer::Webkit => {
                let web = WebKit {
                    directory: self
                        .reader_dir
                        .as_ref()
                        .context("Reader directory is missing")?
                        .path(),
                    alternative: "outbox",
                    revision: reader.revision,
                };
                reader.url = if let Some(html) = html {
                    web.prepare(&html, font)?
                } else {
                    web.plain(plain, font)?
                };
            },
        }
        reader.unavailable = false;
        Ok(())
    }

    fn outbox_rows(&self) -> Result<moonmail_store::OutboxPage> {
        Ok(self
            .archive()?
            .outbox_view(self.outbox_before, 50, self.outbox_show_history)?)
    }

    fn navigate_outbox(&mut self, action: &str, message: &Data) -> Result<()> {
        let page = self.outbox_rows()?;
        let mut last = false;
        let action = if action == "outbox_move" {
            let down = match message.get("value").and_then(Data::as_str) {
                Some("down") => true,
                Some("up") => false,
                _ => bail!("Choose the previous or next Outbox message"),
            };
            let current = page
                .rows
                .iter()
                .position(|row| Some(row.id) == self.outbox_reader.id);
            let index = current.and_then(|i| {
                if down {
                    i.checked_add(1)
                } else {
                    i.checked_sub(1)
                }
            });
            if let Some(row) = index.and_then(|i| page.rows.get(i)) {
                return self.select_outbox(row.id);
            }
            last = !down;
            if current.is_none() {
                "outbox_open"
            } else if down {
                "outbox_next"
            } else {
                "outbox_previous"
            }
        } else {
            action
        };
        match action {
            "outbox_open" => {
                if let Some(row) = page
                    .rows
                    .iter()
                    .find(|row| Some(row.id) == self.outbox_reader.id)
                {
                    return if self.outbox_reader.unavailable {
                        self.select_outbox(row.id)
                    } else {
                        Ok(())
                    };
                }
                if let Some(row) = page.rows.first() {
                    return self.select_outbox(row.id);
                }
                self.outbox_reader.id = None;
                return Ok(());
            },
            "outbox_first" => {
                self.outbox_before = None;
                self.outbox_history.clear();
            },
            "outbox_previous" => {
                let Some(previous) = self.outbox_history.pop() else {
                    return Ok(());
                };
                self.outbox_before = previous;
            },
            "outbox_next" => {
                let Some(next) = page.next else {
                    return Ok(());
                };
                self.outbox_history.push(self.outbox_before);
                self.outbox_before = Some(next);
            },
            _ => bail!("Unknown Outbox navigation action"),
        }
        let rows = self.outbox_rows()?.rows;
        if let Some(row) = if last { rows.last() } else { rows.first() } {
            self.select_outbox(row.id)?;
        } else {
            self.outbox_reader.id = None;
        }
        Ok(())
    }

    pub(super) fn handle_outbox(&mut self, action: &str, message: &Data) -> Result<()> {
        if matches!(
            action,
            "outbox_open" | "outbox_move" | "outbox_first" | "outbox_previous" | "outbox_next"
        ) {
            return self.navigate_outbox(action, message);
        }
        if action == "outbox_history" {
            // Verified messages leave the Outbox; history shows every entry.
            self.outbox_show_history = !self.outbox_show_history;
            self.outbox_before = None;
            self.outbox_history.clear();
            return self.navigate_outbox("outbox_open", message);
        }
        let id = message
            .get("id")
            .and_then(Data::as_i64)
            .context("Missing outbox ID")?;
        match action {
            "outbox_select" => self.select_outbox(id)?,
            "outbox_verify" => {
                let writer = self.writer_handle()?;
                self.launch(move |root, _| {
                    Ok(moonmail_network::repair_sent_copy_with_writer(
                        &root, id, writer,
                    )?)
                })?;
            },
            "outbox_sent" => {
                let item = self.archive()?.outbox_item(id)?;
                let account = item.account;
                self.write_high("reconcile_sent", move |archive| {
                    archive.reconcile_sent(&account)
                })?;
                let message = self.archive()?.outbox_item(id)?.sent_message.context("No unique matching copy in the synced Sent folder; Sync and check the folder role")?;
                self.select(message, true)?;
            },
            "outbox_cancel" => {
                self.write_high("cancel_outbox", move |archive| archive.cancel_outbox(id))?;
                self.status = "Outbox message cancelled before submission".into();
            },
            "outbox_edit" => {
                let draft_id = uuid::Uuid::new_v4().to_string();
                let blob = self.archive()?.outbox_item(id)?.blob;
                let original = FileBlobs::new(&self.root).get(&blob)?;
                let legacy = match moonmail_crypto::structure::envelope(&original)? {
                    moonmail_crypto::structure::Envelope::Signed { protocol, .. } => {
                        Some(moonmail_core::Protection {
                            protocol: Some(protocol),
                            sign: true,
                            encrypt: false,
                        })
                    },
                    moonmail_crypto::structure::Envelope::Opaque {
                        protocol,
                        encrypted,
                        ..
                    } => Some(moonmail_core::Protection {
                        protocol: Some(protocol),
                        sign: true,
                        encrypt: encrypted,
                    }),
                    _ => None,
                };
                let draft = self.write_high("restore_outbox_draft", move |archive| {
                    archive.restore_outbox_with_protection(id, &draft_id, legacy)
                })?;
                self.draft = Some(draft);
                self.draft_before = None;
                self.status = "Returned to drafts; original outbox entry cancelled".into();
            },
            "outbox_retry" => {
                anyhow::ensure!(!self.demo, "Sending is disabled in the synthetic demo");
                anyhow::ensure!(
                    self.job.is_none(),
                    "Wait for the current network operation to finish"
                );
                let account = self.archive()?.outbox_item(id)?.account;
                Account::load_for(&self.root, &account)?
                    .context("Connect the message's original account before retrying")?;
                self.write_high("retry_outbox", move |archive| archive.retry_outbox(id))?;
                let writer = self.writer_handle()?;
                self.launch(move |root, _| {
                    Ok(moonmail_network::send_queued_with_writer(
                        &root, id, writer,
                    )?)
                })?;
            },
            _ => {},
        }
        Ok(())
    }
}
