//! Message security in the reader and the composer. Verification, decryption,
//! signing and encryption run on worker threads because gpg and the keychain
//! block and may ask for a passphrase. Decrypted content stays in memory: it is
//! never written to the archive, the search index, a blob or a reader file.
use {
    super::*,
    moonmail_core::MimeParser,
    moonmail_crypto::{Gpg, Protection, Protocol, SecurityReport, smime::AppleSmime},
    std::sync::{Arc, mpsc::TryRecvError},
};

type Checked = std::result::Result<(SecurityReport, Option<Vec<u8>>), String>;

#[derive(Default)]
pub(super) struct SecurityState {
    message: Option<MessageId>,
    report: SecurityReport,
    checking: bool,
    decrypting: bool,
    error: String,
    /// The recovered inner message, shown in place of the stored body.
    opened: Option<MailDetail>,
    job: Option<(MessageId, Receiver<Checked>)>,
    protect: Option<ProtectJob>,
    /// Per-draft choices; kept for this session only.
    drafts: HashMap<String, Protection>,
    #[cfg(test)]
    test_protect: Option<ProtectFn>,
}

type ProtectFn = fn(&[u8], &str, &[String], Protection) -> std::result::Result<Vec<u8>, String>;

/// The real engines: the keychain for S/MIME, the user's gpg for OpenPGP.
fn protect_with_engines(
    raw: &[u8],
    sender: &str,
    recipients: &[String],
    protection: Protection,
) -> std::result::Result<Vec<u8>, String> {
    match protection.protocol {
        Some(Protocol::Smime) => {
            let engine = AppleSmime::new();
            moonmail_crypto::protect(raw, sender, recipients, protection, &engine, &engine)
                .map_err(|error| error.to_string())
        },
        _ => {
            let engine = gpg();
            moonmail_crypto::protect(raw, sender, recipients, protection, &engine, &engine)
                .map_err(|error| error.to_string())
        },
    }
}

struct ProtectJob {
    draft: Draft,
    draft_digest: String,
    account: String,
    recipients: Vec<String>,
    send: bool,
    agent_request: Option<i64>,
    result: Receiver<std::result::Result<Vec<u8>, String>>,
}

fn draft_fingerprint(draft: &Draft) -> String {
    moonmail_store::content_digest(serde_json::to_vec(draft).unwrap_or_default().as_slice())
}

fn gpg() -> Gpg {
    // A missing gpg surfaces as a typed error from the first call.
    Gpg::discover().unwrap_or_else(|_| Gpg::new("gpg"))
}

impl SecurityState {
    pub(super) fn forget_draft(&mut self, id: &str) {
        self.drafts.remove(id);
    }

    pub(super) fn reset(&mut self) {
        let drafts = std::mem::take(&mut self.drafts);
        let protect = self.protect.take();
        *self = Self {
            drafts,
            protect,
            #[cfg(test)]
            test_protect: self.test_protect,
            ..Self::default()
        };
    }

    /// The detail the reader should render: the opened content when present.
    pub(super) fn view(&self, detail: &MailDetail) -> Option<MailDetail> {
        self.opened
            .as_ref()
            .filter(|opened| opened.summary.id == detail.summary.id)
            .cloned()
    }

    /// Decrypted or unwrapped content renders only with the in-memory reader.
    pub(super) fn in_memory(&self) -> bool {
        self.opened.is_some()
    }

    pub(super) fn snapshot(&self) -> serde_json::Value {
        let verdict = self.report.signature.as_ref().map(|s| s.verdict);
        json!({
            "message": self.message,
            "protected": self.report.is_protected(),
            "label": self.report.label(),
            "verdict": verdict,
            "encrypted": self.report.encrypted,
            "decrypted": self.report.decrypted,
            "can_decrypt": self.report.encrypted && !self.report.decrypted && self.job.is_none(),
            "checking": self.checking,
            "decrypting": self.decrypting,
            "in_memory": self.in_memory(),
            "error": self.error,
        })
    }

    pub(super) fn draft_snapshot(&self, draft: Option<&Draft>) -> serde_json::Value {
        let protection = draft
            .and_then(|draft| self.drafts.get(&draft.id))
            .copied()
            .unwrap_or_default();
        json!({
            "protocol": protection.protocol,
            "sign": protection.sign,
            "encrypt": protection.encrypt,
            "busy": self.protect.is_some(),
        })
    }

    pub(super) fn drafts_snapshot(&self) -> serde_json::Value {
        let mut map = serde_json::Map::with_capacity(self.drafts.len());
        let busy = self.protect.is_some();
        for (id, protection) in &self.drafts {
            map.insert(
                id.clone(),
                json!({
                    "protocol": protection.protocol,
                    "sign": protection.sign,
                    "encrypt": protection.encrypt,
                    "busy": busy,
                }),
            );
        }
        serde_json::Value::Object(map)
    }

    pub(super) fn protecting(&self) -> bool {
        self.protect.is_some()
    }

    pub(super) fn attach_agent_request(&mut self, draft_id: &str, request_id: i64) -> bool {
        if let Some(job) = self.protect.as_mut()
            && job.draft.id == draft_id
        {
            job.agent_request = Some(request_id);
            return true;
        }
        false
    }
}

impl Mail {
    /// Check the selected message; `decrypt` may prompt for keys.
    pub(super) fn start_security(&mut self, detail: &MailDetail, decrypt: bool) -> Result<()> {
        self.start_security_inner(detail, decrypt, None)
    }

    /// As [`Mail::start_security`], with the verified original already read.
    pub(super) fn start_security_with(
        &mut self,
        detail: &MailDetail,
        decrypt: bool,
        raw: Arc<[u8]>,
    ) -> Result<()> {
        self.start_security_inner(detail, decrypt, Some(raw))
    }

    fn start_security_inner(
        &mut self,
        detail: &MailDetail,
        decrypt: bool,
        raw: Option<Arc<[u8]>>,
    ) -> Result<()> {
        let id = detail.summary.id;
        if self.security.message != Some(id) {
            self.security.reset();
            self.security.message = Some(id);
        } else if self.security.job.is_some() || !decrypt {
            // Already checked or in progress; keep any opened content.
            return Ok(());
        }
        let raw = match raw {
            Some(raw) => raw,
            None => FileBlobs::new(&self.root)
                .get(&self.archive()?.message_blob(id)?)?
                .into(),
        };
        // Header parsing is cheap; only protected messages need the worker.
        // Malformed envelopes go to the worker too, which reports them.
        let unprotected = matches!(
            moonmail_crypto::structure::envelope(&raw),
            Ok(envelope) if envelope.protocol().is_none()
        );
        if unprotected && !decrypt {
            self.security.report =
                moonmail_crypto::analyze(&raw, &[], &AppleSmime::new(), &Gpg::new("gpg"), false)
                    .map(|analysis| analysis.report)
                    .unwrap_or_default();
            return Ok(());
        }
        let from = vec![detail.summary.address.clone()];
        let (send, result) = mpsc::channel();
        std::thread::Builder::new()
            .name("moonmail-security".into())
            .spawn(move || {
                let checked =
                    moonmail_crypto::analyze(&raw, &from, &AppleSmime::new(), &gpg(), decrypt)
                        .map(|analysis| (analysis.report, analysis.content))
                        .map_err(|error| error.to_string());
                let _ = send.send(checked);
            })?;
        self.security.job = Some((id, result));
        self.security.checking = !decrypt;
        self.security.decrypting = decrypt;
        self.security.error.clear();
        Ok(())
    }

    pub(super) fn poll_security(&mut self) -> Result<bool> {
        let mut changed = self.poll_protect()?;
        let Some((id, receiver)) = &self.security.job else {
            return Ok(changed);
        };
        let id = *id;
        let checked = match receiver.try_recv() {
            Ok(checked) => checked,
            Err(TryRecvError::Empty) => return Ok(changed),
            Err(TryRecvError::Disconnected) => Err("The security check stopped".into()),
        };
        changed = true;
        let state = &mut self.security;
        state.job = None;
        state.checking = false;
        state.decrypting = false;
        if state.message != Some(id) {
            return Ok(changed);
        }
        match checked {
            Err(error) => state.error = error,
            Ok((report, content)) => {
                state.report = report;
                if let Some(content) = content
                    && let Some(selected) = self.selected.clone()
                    && selected.summary.id == id
                {
                    let inner = moonmail_mime::MailparseParser.parse(&content)?;
                    let mut opened = selected;
                    opened.text = inner.text_body.unwrap_or_default();
                    opened.html = inner.html_body;
                    self.reader_links =
                        crate::reader_resources::links(&opened.text, opened.html.as_deref())?;
                    self.security.opened = Some(opened.clone());
                    self.view.invalidate_source();
                    self.prepare_reader(&opened)?;
                }
            },
        }
        Ok(changed)
    }

    pub(super) fn handle_security(&mut self, action: &str, message: &Data) -> Result<()> {
        let text = |key: &str| message.get(key).and_then(Data::as_str).unwrap_or_default();
        match action {
            "reader_decrypt" => {
                // The reader button names its message; the menu item acts on
                // the selected one.
                let id = message.get("message").and_then(Data::as_i64);
                let detail = self
                    .selected
                    .clone()
                    .filter(|detail| id.is_none_or(|id| detail.summary.id.0 == id as u64))
                    .context("Select this message before decrypting it")?;
                anyhow::ensure!(
                    self.security.report.encrypted,
                    "This message is not encrypted"
                );
                self.start_security(&detail, true)?;
            },
            "draft_protection" => {
                let id = text("id");
                anyhow::ensure!(
                    self.draft.as_ref().is_some_and(|draft| draft.id == id),
                    "Open this draft before changing its security"
                );
                let protection = self.security.drafts.entry(id.to_owned()).or_default();
                match text("field") {
                    "protocol" => {
                        protection.protocol = match text("value") {
                            "smime" => Some(Protocol::Smime),
                            "openpgp" => Some(Protocol::OpenPgp),
                            _ => None,
                        };
                        if protection.protocol.is_some() && !protection.sign && !protection.encrypt
                        {
                            protection.sign = true;
                        }
                    },
                    "sign" => protection.sign = !protection.sign,
                    "encrypt" => protection.encrypt = !protection.encrypt,
                    _ => bail!("Unknown security option"),
                }
            },
            _ => bail!("Unknown security action"),
        }
        Ok(())
    }

    /// Sign and/or encrypt before the message is frozen into the Outbox, so
    /// delivery and the Sent copy use the same protected bytes.
    pub(super) fn protect_and_queue(
        &mut self,
        draft: Draft,
        account: &str,
        raw: Vec<u8>,
        recipients: Vec<String>,
        send: bool,
    ) -> Result<()> {
        let protection = self
            .security
            .drafts
            .get(&draft.id)
            .copied()
            .unwrap_or_default();
        if !protection.is_requested() {
            return self.finish_queue(draft, account, &raw, &recipients, send);
        }
        anyhow::ensure!(
            self.security.protect.is_none(),
            "Wait for the message being signed or encrypted to finish"
        );
        let sender = draft.sender().to_owned();
        let targets = recipients.clone();
        #[cfg(test)]
        let run: ProtectFn = self.security.test_protect.unwrap_or(protect_with_engines);
        #[cfg(not(test))]
        let run: ProtectFn = protect_with_engines;
        let (deliver, result) = mpsc::channel();
        std::thread::Builder::new()
            .name("moonmail-protect".into())
            .spawn(move || {
                let _ = deliver.send(run(&raw, &sender, &targets, protection));
            })?;
        self.status = match (protection.sign, protection.encrypt) {
            (true, true) => "Signing and encrypting…",
            (true, false) => "Signing…",
            _ => "Encrypting…",
        }
        .into();
        let draft_digest = draft_fingerprint(&draft);
        self.security.protect = Some(ProtectJob {
            draft,
            draft_digest,
            account: account.to_owned(),
            recipients,
            send,
            agent_request: None,
            result,
        });
        Ok(())
    }

    fn poll_protect(&mut self) -> Result<bool> {
        let Some(job) = &self.security.protect else {
            return Ok(false);
        };
        let protected = match job.result.try_recv() {
            Ok(protected) => protected,
            Err(TryRecvError::Empty) => return Ok(false),
            Err(TryRecvError::Disconnected) => Err("Signing stopped before it finished".into()),
        };
        let Some(job) = self.security.protect.take() else {
            return Ok(false);
        };
        let outcome: Result<()> = match protected {
            Ok(raw) => {
                let current = self.archive()?.draft(&job.draft.id)?;
                let unchanged = current
                    .as_ref()
                    .is_some_and(|draft| draft_fingerprint(draft) == job.draft_digest);
                if !unchanged {
                    Err(anyhow::anyhow!(
                        "Draft changed or was discarded while signing or encrypting"
                    ))
                } else {
                    let draft_id = job.draft.id.clone();
                    self.security.drafts.remove(&draft_id);
                    let queued =
                        self.finish_queue(job.draft, &job.account, &raw, &job.recipients, job.send);
                    if queued.is_ok() {
                        self.outside.composer = Some("close");
                        self.outside.composer_id = Some(draft_id);
                    }
                    queued
                }
            },
            Err(error) => Err(anyhow::anyhow!("Could not protect the message: {error}")),
        };
        match outcome {
            Ok(()) => {
                if let Some(request_id) = job.agent_request {
                    self.archive()?
                        .settle_request(request_id, "done", &self.status)?;
                }
            },
            Err(error) => {
                let detail = format!("{error:#}");
                self.status = "Not queued".into();
                self.error = detail.clone();
                if let Some(request_id) = job.agent_request {
                    self.archive()?
                        .settle_request(request_id, "failed", &detail)?;
                }
            },
        }
        Ok(true)
    }
}

#[cfg(test)]
#[path = "provider_security_tests.rs"]
mod tests;
