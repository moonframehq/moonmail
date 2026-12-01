//! Stage each encrypted delivery separately. The writer publishes every blob
//! reference and consumes the source draft in one transaction after success.
use {super::*, moonmail_store::FrozenDelivery};

pub(super) type ProtectFn = fn(
    &[u8],
    &str,
    &[String],
    Protection,
    &crate::security_settings::SecuritySettings,
) -> std::result::Result<Vec<u8>, String>;

/// The real engines: the keychain for S/MIME, the user's gpg for OpenPGP.
fn protect_with_engines(
    raw: &[u8],
    sender: &str,
    recipients: &[String],
    protection: Protection,
    settings: &crate::security_settings::SecuritySettings,
) -> std::result::Result<Vec<u8>, String> {
    match protection.protocol {
        Some(Protocol::Smime) => {
            let engine = AppleSmime::new().with_serials(settings.smime_serials.clone());
            moonmail_crypto::protect(raw, sender, recipients, protection, &engine, &engine)
                .map_err(|error| error.to_string())
        },
        _ => {
            let mut engine = gpg().with_keys(settings.pgp_keys.clone());
            if settings.lookup_keys {
                engine = engine.with_key_lookup();
            }
            moonmail_crypto::protect(raw, sender, recipients, protection, &engine, &engine)
                .map_err(|error| error.to_string())
        },
    }
}

pub(super) struct ProtectJob {
    draft: Draft,
    account: String,
    send: bool,
    source: QueueSource,
    result: Receiver<Result<Vec<FrozenDelivery>>>,
}

fn stage(
    root: &std::path::Path,
    account: &Account,
    draft: &Draft,
    protection: Protection,
    settings: &crate::security_settings::SecuritySettings,
    run: ProtectFn,
) -> Result<Vec<FrozenDelivery>> {
    let mut composed = draft.clone();
    if let Some(blob) = composed.quote_blob.take() {
        anyhow::ensure!(
            protection.encrypt,
            "Encrypted quotes require an encrypted reply"
        );
        let original = FileBlobs::new(root).get(&blob)?;
        let opened = moonmail_crypto::analyze(&original, &[], &AppleSmime::new(), &gpg(), true)?;
        anyhow::ensure!(opened.report.decrypted, "Quoted original is not encrypted");
        let mut inner = moonmail_mime::MailparseParser
            .parse(&opened.content.context("No decrypted content")?)?;
        let text = moonmail_store::display_text(&mut inner);
        composed.body.push_str("\n\n");
        moonmail_network::append_quote(&mut composed.body, &text);
    }
    let (raw, recipients) = moonmail_network::prepare_message_with_attachments(
        account,
        &composed,
        &FileBlobs::attachments(root),
    )?;
    let raw = raw.as_slice();
    let hidden = if protection.encrypt {
        let end = raw
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .context("Malformed outgoing message")?;
        moonmail_crypto::hidden_recipients(&raw[..end + 2], &recipients)
    } else {
        Vec::new()
    };
    let visible: Vec<_> = recipients
        .into_iter()
        .filter(|r| !hidden.contains(r))
        .collect();
    let mut groups = Vec::new();
    if !visible.is_empty() {
        groups.push((visible, None));
    }
    groups.extend(hidden.iter().map(|r| (vec![r.clone()], Some(r.as_str()))));
    let blobs = FileBlobs::new(root);
    let mut deliveries = Vec::new();
    for (index, (targets, blind)) in groups.into_iter().enumerate() {
        let mut draft_id = draft.id.clone();
        let replacement;
        let bytes = if index == 0 {
            raw
        } else {
            draft_id = uuid::Uuid::new_v4().to_string();
            replacement = replace_message_id(raw, draft.sender())?;
            &replacement
        };
        let protected = run(bytes, draft.sender(), &targets, protection, settings)
            .map_err(anyhow::Error::msg)?;
        let message_id = moonmail_mime::StalwartParser::default()
            .parse(&protected)?
            .message_id;
        deliveries.push(FrozenDelivery {
            draft_id,
            protection,
            split_bcc: (!hidden.is_empty()).then(|| blind.unwrap_or_default().to_owned()),
            recipients: targets,
            blob: blobs.put(&protected)?,
            message_id,
        });
    }
    Ok(deliveries)
}

fn replace_message_id(raw: &[u8], sender: &str) -> Result<Vec<u8>> {
    let mut replaced = Vec::with_capacity(raw.len());
    let mut header = true;
    let mut found = false;
    for line in raw.split_inclusive(|b| *b == b'\n') {
        if line == b"\r\n" {
            header = false;
        }
        if header
            && line
                .get(..11)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"Message-ID:"))
        {
            found = true;
            replaced.extend_from_slice(
                format!("Message-ID: <{}>\r\n", moonmail_network::message_id(sender)).as_bytes(),
            );
        } else {
            replaced.extend_from_slice(line);
        }
    }
    anyhow::ensure!(found, "Outgoing message has no Message-ID");
    Ok(replaced)
}

impl Mail {
    /// Sign and/or encrypt before the message is frozen into the Outbox, so
    /// delivery and the Sent copy use the same protected bytes.
    pub(in crate::provider) fn protect_and_queue(
        &mut self,
        draft: Draft,
        account: Account,
        send: bool,
        source: QueueSource,
    ) -> Result<()> {
        let protection = self.preferences.security.protection(&draft);
        let settings = self.preferences.security.clone();
        if !protection.sign && !protection.encrypt {
            anyhow::ensure!(
                draft.quote_blob.is_none(),
                "Encrypt the reply to include its quoted message"
            );
            let (raw, recipients) = moonmail_network::prepare_message_with_attachments(
                &account,
                &draft,
                &FileBlobs::attachments(&self.root),
            )?;
            return self.finish_queue(draft, &account.email, &raw, &recipients, send, source);
        }
        anyhow::ensure!(
            self.security.protect.is_none(),
            "Wait for the message being signed or encrypted to finish"
        );
        let worker_draft = draft.clone();
        let account_email = account.email.clone();
        let root = self.root.clone();
        #[cfg(test)]
        let run: ProtectFn = self.security.test_protect.unwrap_or(protect_with_engines);
        #[cfg(not(test))]
        let run: ProtectFn = protect_with_engines;
        let (deliver, result) = mpsc::channel();
        std::thread::Builder::new()
            .name("moonmail-protect".into())
            .spawn(move || {
                let _ = deliver.send(stage(
                    &root,
                    &account,
                    &worker_draft,
                    protection,
                    &settings,
                    run,
                ));
            })?;
        self.status = match (protection.sign, protection.encrypt) {
            (true, true) => "Signing and encrypting…",
            (true, false) => "Signing…",
            _ => "Encrypting…",
        }
        .into();
        self.security.protect = Some(ProtectJob {
            draft,
            account: account_email,
            send,
            source,
            result,
        });
        Ok(())
    }

    fn finish_protected(
        &mut self,
        draft: Draft,
        account: String,
        deliveries: Vec<FrozenDelivery>,
        send: bool,
        source: QueueSource,
    ) -> Result<()> {
        let open = self.draft.as_ref().is_some_and(|d| d.id == draft.id);
        let ids = self.write_high("queue_protected", move |archive| {
            let (saved, approval) = match source {
                QueueSource::SavedDraft { approval } => (true, approval),
                QueueSource::CalendarReply => (false, None),
            };
            archive.queue_protected_deliveries(&draft, &account, &deliveries, saved, approval)
        })?;
        if open {
            self.draft = None;
        }
        self.outbox_before = None;
        self.outbox_history.clear();
        if send {
            let writer = self.writer_handle()?;
            self.launch(move |root, _| {
                for id in ids {
                    moonmail_network::send_queued_with_writer(&root, id, writer.clone())?;
                }
                Ok(())
            })?;
        } else {
            self.status = "Queued locally. Open Outbox to send, edit, or cancel.".into();
        }
        Ok(())
    }

    pub(super) fn poll_protect(&mut self) -> Result<bool> {
        let Some(job) = &self.security.protect else {
            return Ok(false);
        };
        let protected = match job.result.try_recv() {
            Ok(protected) => protected,
            Err(TryRecvError::Empty) => return Ok(false),
            Err(TryRecvError::Disconnected) => {
                Err(anyhow::anyhow!("Signing stopped before it finished"))
            },
        };
        let Some(job) = self.security.protect.take() else {
            return Ok(false);
        };
        let outcome: Result<()> = match protected {
            Ok(raw) => {
                let draft_id = job.draft.id.clone();
                let queued =
                    self.finish_protected(job.draft, job.account, raw, job.send, job.source);
                if queued.is_ok() {
                    self.outside.composer = Some("close");
                    self.outside.composer_id = Some(draft_id);
                }
                queued
            },
            Err(error) => Err(anyhow::anyhow!("Could not protect the message: {error}")),
        };
        if let Err(error) = outcome {
            let detail = format!("{error:#}");
            self.status = "Not queued".into();
            self.error = detail.clone();
            if let QueueSource::SavedDraft {
                approval: Some(request_id),
            } = job.source
            {
                self.write_high("settle_protected_send", move |archive| {
                    archive.settle_request(request_id, "failed", &detail)
                })?;
            }
        }
        Ok(true)
    }
}
