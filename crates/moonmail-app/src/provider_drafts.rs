use super::*;

impl Mail {
    // Open only after a successful durable action and its published snapshot.
    // Deleting a different draft in the mailbox must not close the composer.
    pub(super) fn composer_window_event(&self, message: &Data) -> Option<&'static str> {
        match message.get("action").and_then(Data::as_str)? {
            "compose" | "reply" | "reply_all" | "forward" | "forward_text" | "reply_list"
            | "forward_attachment" | "redirect" | "draft_open" | "outbox_edit" => Some("open"),
            "reader_unsubscribe"
                if message.get("method").and_then(Data::as_str) == Some("mail") =>
            {
                Some("open")
            },
            "draft_close" | "queue" | "queue_only" => Some("close"),
            "draft_discard"
                if message.get("id").and_then(Data::as_str).is_some_and(|id| {
                    self.composers
                        .as_ref()
                        .is_some_and(|windows| windows.contains(id))
                }) || self.draft.as_ref().is_some_and(|draft| {
                    message.get("id").and_then(Data::as_str) == Some(draft.id.as_str())
                }) =>
            {
                Some("close")
            },
            _ => None,
        }
    }

    pub(super) fn composer_event(
        &mut self,
        host: &Handle,
        event: &str,
        id: Option<&str>,
    ) -> Result<()> {
        let Some(windows) = self.composers.as_mut() else {
            host.send("mail-composer", event.into());
            return Ok(());
        };
        match event {
            "open" => {
                let id = self.draft.as_ref().context("No draft to open")?.id.clone();
                if let Some(name) = windows.open(&id)? {
                    self.send_composer(host, &id, &name, true)?;
                }
            },
            "close" => {
                if let Some(id) = id {
                    windows.close(id, host);
                }
            },
            _ => {},
        }
        Ok(())
    }

    fn send_composer(&self, host: &Handle, id: &str, name: &str, open: bool) -> Result<()> {
        let Some(draft) = self.archive()?.draft(id)? else {
            return Ok(());
        };
        let choices = self.sender_choices(&self.sending_accounts()?, Some(&draft))?;
        let protection = self
            .security
            .draft_snapshot(Some(&draft), &self.preferences.security);
        let quote = draft
            .quote_blob
            .as_ref()
            .and_then(|_| self.security.quote(&draft.id));
        let data = outside::data_from_json(
            json!({"window_name":name,"bound_draft":draft,"choices":choices,"protection":protection,"quote":quote,"raise":open,"can_send":!self.demo && self.job.is_none()}),
        );
        host.send(name, data);
        Ok(())
    }

    pub(super) fn refresh_composers(&mut self, host: &Handle, outside: bool) -> Result<()> {
        let Some(windows) = self.composers.as_mut() else {
            return Ok(());
        };
        let ready = windows.ready();
        for (id, name, status) in ready {
            if let Err(error) = status {
                if let Some(windows) = self.composers.as_mut() {
                    windows.close(&id, host);
                }
                bail!("{error}");
            }
            self.send_composer(host, &id, &name, true)?;
        }
        if outside {
            let ids = self.composers.as_ref().map(|w| w.ids()).unwrap_or_default();
            for id in ids {
                if self.archive()?.draft(&id)?.is_none() {
                    if let Some(windows) = self.composers.as_mut() {
                        windows.close(&id, host);
                    }
                } else if let Some(name) = self.composers.as_ref().and_then(|w| w.name(&id)) {
                    self.send_composer(host, &id, name, false)?;
                }
            }
        }
        Ok(())
    }

    pub(super) fn handle_draft(&mut self, action: &str, message: &Data) -> Result<()> {
        let text = |key| {
            message
                .get(key)
                .and_then(Data::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        match action {
            "compose" | "reply" | "reply_all" | "forward" | "forward_text" | "reply_list"
            | "forward_attachment" | "redirect" => {
                let configured = self.configured_account()?;
                let mut draft =
                    if matches!(action, "reply_list" | "forward_attachment" | "redirect") {
                        self.message_mode_draft(action)?
                    } else if action == "compose" {
                        let account = self.compose_account()?;
                        Draft {
                            identity: moonmail_network::choose_identity(
                                &self.archive()?.identities(&account)?,
                                &account,
                                None,
                            ),
                            account,
                            ..Default::default()
                        }
                    } else {
                        let detail = self
                            .loaded_selected()
                            .context("Select a message to reply to")?;
                        let detail_id = detail.summary.id;
                        let headers = match self.archive()?.cached_reply_headers(detail_id)? {
                            Some(headers) => headers,
                            None => {
                                let blob = self.archive()?.message_blob(detail_id)?;
                                let raw = FileBlobs::new(&self.root).get(&blob)?;
                                let parsed = moonmail_core::MimeParser::parse(
                                    &moonmail_mime::StalwartParser::default(),
                                    &raw,
                                )?;
                                let addresses = moonmail_core::ReplyAddresses::from(&parsed);
                                let refs = parsed.references.clone();
                                let irt = parsed.in_reply_to.clone();
                                let addrs = addresses.clone();
                                self.write_high("cache_reply_headers", move |archive| {
                                    archive.cache_reply_headers(
                                        detail_id,
                                        &refs,
                                        irt.as_deref(),
                                        &addrs,
                                    )
                                })?;
                                moonmail_core::ReplyHeaders {
                                    message_id: parsed.message_id,
                                    references: parsed.references,
                                    in_reply_to: parsed.in_reply_to,
                                    addresses,
                                }
                            },
                        };
                        let original = self.archive()?.message_account(detail.summary.id)?;
                        let account = if moonmail_network::validate_address(&original).is_ok() {
                            original
                        } else {
                            configured
                        };
                        let identities = self.archive()?.identities(&account)?;
                        let identity = self.choose_reply_identity(
                            &account,
                            &identities,
                            Some(&headers),
                            Some(detail_id),
                            None,
                        )?;
                        let mut draft = if matches!(action, "forward" | "forward_text") {
                            moonmail_network::compose_forward(&detail, &headers, &account)?
                        } else {
                            let mode = if action == "reply_all" {
                                moonmail_network::ReplyMode::All
                            } else {
                                moonmail_network::ReplyMode::Sender
                            };
                            if let Some(account_config) = Account::load_for(&self.root, &account)? {
                                moonmail_network::compose_reply_for_account(
                                    &detail,
                                    headers,
                                    &account_config,
                                    mode,
                                    &identities,
                                )?
                            } else {
                                moonmail_network::compose_reply_with_identities(
                                    &detail,
                                    headers,
                                    &account,
                                    mode,
                                    &identities,
                                )?
                            }
                        };
                        draft.identity = identity;
                        draft
                    };
                let mut quote = None;
                if matches!(action, "reply" | "reply_all" | "reply_list")
                    && let Some((protocol, original)) = self.security.encrypted_original()
                {
                    let mut preview = String::new();
                    if let Some(text) = self.security.opened_text() {
                        moonmail_network::append_quote(&mut preview, text);
                    }
                    quote = Some(preview);
                    draft.body.clear();
                    draft.quote_blob = Some(original);
                    draft.protection = Some(moonmail_core::Protection {
                        protocol: Some(protocol),
                        sign: self.preferences.security.protection(&draft).sign,
                        encrypt: true,
                    });
                }
                if draft.redirect.is_none() {
                    moonmail_network::insert_signature(&mut draft);
                }
                if action == "forward" {
                    let id = self
                        .selected
                        .as_ref()
                        .context("Select a message to forward")?
                        .summary
                        .id;
                    self.copy_forward_attachments(&mut draft, id)?;
                }
                draft.id = uuid::Uuid::new_v4().to_string();
                if let Some(quote) = quote {
                    self.security.remember_quote(&draft.id, quote);
                }
                self.preferences.security.pin_encryption(&mut draft);
                let draft_to_save = draft.clone();
                self.write_high("save_draft", move |archive| {
                    archive.save_draft(&draft_to_save)
                })?;
                self.draft = Some(draft);
                self.draft_before = None;
                self.suggestions = None;
            },
            "draft_markdown" => {
                let mut draft = self.draft.clone().context("Open a draft first")?;
                anyhow::ensure!(text("id") == draft.id, "This compose view is stale");
                anyhow::ensure!(
                    draft.redirect.is_none(),
                    "A redirect resends the original as it is"
                );
                draft.markdown = !draft.markdown;
                let draft_to_save = draft.clone();
                self.write_high("save_draft", move |archive| {
                    archive.save_draft(&draft_to_save)
                })?;
                self.draft = Some(draft);
            },
            "draft_open" => {
                let draft = self
                    .archive()?
                    .draft(&text("id"))?
                    .context("Draft no longer exists")?;
                self.draft = Some(draft);
            },
            "draft_close" => {
                let draft = self.draft.as_ref().context("No open draft")?;
                anyhow::ensure!(text("id") == draft.id, "This compose view is stale");
                // Inputs are persisted before this ordered close request. Keep
                // the draft available; closing its window is not discarding it.
            },
            "draft_account" => {
                let mut draft = self.draft.clone().context("Open a draft first")?;
                anyhow::ensure!(text("id") == draft.id, "This compose view is stale");
                let account = text("account");
                anyhow::ensure!(
                    self.sending_accounts()?
                        .iter()
                        .any(|item| item.email == account),
                    "This sending account is no longer connected"
                );
                let identity_id = text("identity");
                let identity = self.resolve_draft_identity(&draft, &account, &identity_id)?;
                // The SMTP account and frozen From/Reply-To identity change
                // together. Edited text, signatures, recipients and files stay.
                draft.account = account;
                draft.identity = identity;
                self.preferences.security.pin_encryption(&mut draft);
                let draft_to_save = draft.clone();
                self.write_high("save_draft", move |archive| {
                    archive.save_draft(&draft_to_save)
                })?;
                self.draft = Some(draft);
                self.status = "Sending account saved".into();
            },
            "draft_identity" | "draft_signature" => {
                let mut draft = self.draft.clone().context("Open a draft first")?;
                anyhow::ensure!(text("id") == draft.id, "This compose view is stale");
                if action == "draft_signature" {
                    moonmail_network::insert_signature(&mut draft);
                } else {
                    let identity_id = text("identity");
                    draft.identity =
                        self.resolve_draft_identity(&draft, &draft.account, &identity_id)?;
                }
                let draft_to_save = draft.clone();
                self.write_high("save_draft", move |archive| {
                    archive.save_draft(&draft_to_save)
                })?;
                self.draft = Some(draft);
                self.status =
                    "Sender saved. Signature text changes only when explicitly inserted.".into();
            },
            "draft_discard" => {
                let id = text("id");
                let id_for_write = id.clone();
                self.write_high("discard_draft", move |archive| {
                    archive.discard_draft(&id_for_write)?;
                    archive.expire_requests("send", &id_for_write, "The draft was discarded")?;
                    Ok(())
                })?;
                if self.draft.as_ref().is_some_and(|draft| draft.id == id) {
                    self.draft = None;
                }
                self.draft_before = None;
            },
            "draft" => {
                // Late input events from an old compose view cannot overwrite
                // another draft, resurrect a deleted draft, or alter queued MIME.
                if let Some(mut draft) = self.draft.clone() {
                    if text("id") != draft.id {
                        return Ok(());
                    }
                    let field = text("field");
                    let value = text("value");
                    let caret = message
                        .get("caret")
                        .and_then(Data::as_i64)
                        .and_then(|caret| usize::try_from(caret).ok())
                        .unwrap_or(value.len());
                    self.suggestions = if matches!(field.as_str(), "recipients" | "cc" | "bcc") {
                        self.suggest_recipients(&draft.id, &field, &value, caret)?
                    } else {
                        None
                    };
                    if draft.redirect.is_some() && matches!(field.as_str(), "subject" | "body") {
                        return Ok(());
                    }
                    match field.as_str() {
                        "recipients" => draft.recipients = text("value"),
                        "cc" => draft.cc = text("value"),
                        "bcc" => draft.bcc = text("value"),
                        "subject" => draft.subject = text("value"),
                        "body" => draft.body = text("value"),
                        _ => return Ok(()),
                    }
                    self.preferences.security.pin_encryption(&mut draft);
                    let draft_to_save = draft.clone();
                    self.write_high("save_draft", move |archive| {
                        archive.save_draft(&draft_to_save)
                    })?;
                    self.draft = Some(draft);
                }
            },
            "drafts_first" => self.draft_before = None,
            "drafts_next" => {
                if let Some(next) = self.archive()?.drafts(self.draft_before.as_ref(), 50)?.next {
                    self.draft_before = Some(next);
                }
            },
            _ => {},
        }
        Ok(())
    }
}
