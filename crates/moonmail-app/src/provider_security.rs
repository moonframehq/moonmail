//! Message security in the reader and the composer. Verification, decryption,
//! signing and encryption run on worker threads because gpg and the keychain
//! block and may ask for a passphrase. Decrypted content stays in memory: it is
//! never written to the archive, the persistent search index, a blob or a reader file.
use {
    super::*,
    moonmail_core::MimeParser,
    moonmail_crypto::{Gpg, Protection, Protocol, SecurityReport, smime::AppleSmime},
    std::sync::{Arc, mpsc::TryRecvError},
};

#[path = "protected_delivery.rs"]
mod protected_delivery;

enum SecurityAction {
    SearchChanged(&'static str),
    CertificateSaved,
}

struct Checked {
    analysis: moonmail_crypto::Analysis,
    certificate_error: Option<String>,
}

#[derive(Default)]
pub(super) struct SecurityState {
    message: Option<MessageId>,
    report: SecurityReport,
    checking: bool,
    decrypting: bool,
    error: String,
    /// The recovered inner message, shown in place of the stored body.
    opened: Option<MailDetail>,
    job: Option<(MessageId, Receiver<std::result::Result<Checked, String>>)>,
    protect: Option<ProtectJob>,
    details: bool,
    auxiliary: Option<Receiver<Result<SecurityAction>>>,
    /// The quoted text an encrypted reply will carry, by draft ID. It is shown
    /// in the composer so nothing is sent that the user has not seen, and it
    /// stays in memory: the draft stores only a reference to the ciphertext.
    quotes: HashMap<String, String>,
    #[cfg(test)]
    test_protect: Option<ProtectFn>,
}

#[cfg(test)]
use protected_delivery::ProtectFn;
use protected_delivery::ProtectJob;

fn gpg() -> Gpg {
    // A missing gpg surfaces as a typed error from the first call.
    Gpg::discover().unwrap_or_else(|_| Gpg::new("gpg"))
}

impl SecurityState {
    pub(super) fn reset(&mut self) {
        let protect = self.protect.take();
        let auxiliary = self.auxiliary.take();
        let quotes = std::mem::take(&mut self.quotes);
        *self = Self {
            protect,
            auxiliary,
            quotes,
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
    pub(super) fn encrypted_original(&self) -> Option<(Protocol, String)> {
        if !self.report.decrypted {
            return None;
        }
        Some((self.report.protocol?, self.opened.as_ref()?.blob.clone()))
    }

    /// The decrypted text the reader shows, which an encrypted reply quotes.
    pub(super) fn opened_text(&self) -> Option<&str> {
        self.opened.as_ref().map(|opened| opened.text.as_str())
    }

    pub(super) fn remember_quote(&mut self, draft: &str, quote: String) {
        self.quotes.insert(draft.to_owned(), quote);
    }

    pub(super) fn quote(&self, draft: &str) -> Option<&str> {
        self.quotes.get(draft).map(String::as_str)
    }

    pub(super) fn forget_quote(&mut self, draft: &str) {
        self.quotes.remove(draft);
    }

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
            "can_decrypt": self.report.encrypted
                && !self.report.decrypted
                && !self.report.decryption_refused
                && self.job.is_none(),
            "checking": self.checking,
            "decrypting": self.decrypting,
            "in_memory": self.in_memory(),
            "show_details": self.details,
            "details": self.report.signature.as_ref().map(|s| &s.details),
            "can_lookup": verdict == Some(moonmail_crypto::Verdict::UnknownKey) && self.report.signature.as_ref().is_some_and(|s|s.protocol==Protocol::OpenPgp),
            "can_remember": self.report.signature.as_ref().is_some_and(|s| s.verdict == moonmail_crypto::Verdict::Valid && s.certificate.is_some()),
            "error": self.error,
        })
    }

    pub(super) fn draft_snapshot(
        &self,
        draft: Option<&Draft>,
        settings: &crate::security_settings::SecuritySettings,
    ) -> serde_json::Value {
        let protection = draft
            .map(|draft| settings.protection(draft))
            .unwrap_or_default();
        json!({
            "protocol": protection.protocol,
            "sign": protection.sign,
            "encrypt": protection.encrypt,
            "busy": self.protect.is_some(),
        })
    }

    pub(super) fn protecting(&self) -> bool {
        self.protect.is_some()
    }

    pub(super) fn message(&self) -> Option<MessageId> {
        self.message
    }

    pub(super) fn report(&self) -> &SecurityReport {
        &self.report
    }

    pub(super) fn error(&self) -> &str {
        &self.error
    }

    pub(super) fn checking(&self) -> bool {
        self.checking
    }

    pub(super) fn decrypting(&self) -> bool {
        self.decrypting
    }

    #[cfg(test)]
    pub(super) fn set_checking_for_test(&mut self, id: MessageId) {
        self.message = Some(id);
        self.checking = true;
    }
}

impl Mail {
    /// Check the selected message; `decrypt` may prompt for keys.
    pub(super) fn start_security(&mut self, detail: &MailDetail, decrypt: bool) -> Result<()> {
        self.start_security_inner(detail, decrypt, None, false)
    }

    /// As [`Mail::start_security`], with the verified original already read.
    pub(super) fn start_security_with(
        &mut self,
        detail: &MailDetail,
        decrypt: bool,
        raw: Arc<[u8]>,
    ) -> Result<()> {
        self.start_security_inner(detail, decrypt, Some(raw), false)
    }

    fn start_security_inner(
        &mut self,
        detail: &MailDetail,
        decrypt: bool,
        raw: Option<Arc<[u8]>>,
        lookup: bool,
    ) -> Result<()> {
        let id = detail.summary.id;
        if self.security.message != Some(id) {
            self.security.reset();
            self.security.message = Some(id);
        } else if self.security.job.is_some() || (!decrypt && !lookup) {
            // Already checked or in progress; keep any opened content.
            return Ok(());
        }
        let raw = match raw {
            Some(raw) => raw,
            None => FileBlobs::new(&self.root)
                .get(&self.archive()?.message_blob(id)?)?
                .into(),
        };
        if !decrypt && !moonmail_crypto::structure::needs_check(&raw) {
            return Ok(());
        }
        let from = vec![detail.summary.address.clone()];
        // Fetching a signer's key tells a sender-chosen key server or WKD
        // domain that this message was opened, so it happens only when the
        // user asks with Look up key, never on display.
        let collect = self.preferences.security.collect_certificates;
        let (send, result) = mpsc::channel();
        std::thread::Builder::new()
            .name("moonmail-security".into())
            .spawn(move || {
                let checked = moonmail_crypto::analyze(
                    &raw,
                    &from,
                    &AppleSmime::new(),
                    &if lookup {
                        gpg().with_key_lookup()
                    } else {
                        gpg()
                    },
                    decrypt,
                )
                .map_err(|error| error.to_string())
                .map(|analysis| {
                    let certificate_error = analysis
                        .report
                        .signature
                        .as_ref()
                        .filter(|s| collect && s.verdict == moonmail_crypto::Verdict::Valid)
                        .and_then(|s| s.certificate.as_deref())
                        .and_then(|der| moonmail_crypto::smime::remember_certificate(der).err())
                        .map(|error| error.to_string());
                    Checked {
                        analysis,
                        certificate_error,
                    }
                });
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
        if let Some(rx) = &self.security.auxiliary {
            let done = match rx.try_recv() {
                Ok(result) => Some(result),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => {
                    Some(Err(anyhow::anyhow!("Security operation stopped")))
                },
            };
            if let Some(done) = done {
                self.security.auxiliary = None;
                self.status = match done? {
                    SecurityAction::SearchChanged(status) => {
                        self.prepared_search = None;
                        if let Some(worker) = &self.background {
                            worker.wake_smart_counts();
                        }
                        if !self.search.trim().is_empty() || self.active_saved_search.is_some() {
                            self.refresh()?;
                        }
                        status
                    },
                    SecurityAction::CertificateSaved => "Signer certificate saved to Keychain",
                }
                .into();
                changed = true;
            }
        }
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
            Ok(Checked {
                analysis,
                certificate_error,
            }) => {
                if let Some(error) = certificate_error {
                    self.status = format!("Could not save the signer’s certificate: {error}");
                }
                state.report = analysis.report;
                let verified = self.preferences.security.verified_rendering;
                if let Some(content) = analysis
                    .content
                    .or(analysis.signed_content.filter(|_| verified))
                    && let Some(selected) = self.selected.clone()
                    && selected.summary.id == id
                {
                    let mut inner = moonmail_mime::MailparseParser.parse(&content)?;
                    let mut opened = selected;
                    opened.text = moonmail_store::display_text(&mut inner);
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

    fn start_security_action(
        &mut self,
        action: impl FnOnce() -> Result<SecurityAction> + Send + 'static,
    ) -> Result<()> {
        anyhow::ensure!(
            self.security.auxiliary.is_none(),
            "Wait for the security operation"
        );
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("moonmail-security-action".into())
            .spawn(move || {
                let _ = tx.send(action());
            })?;
        self.security.auxiliary = Some(rx);
        Ok(())
    }

    pub(super) fn handle_security(&mut self, action: &str, message: &Data) -> Result<()> {
        let text = |key: &str| message.get(key).and_then(Data::as_str).unwrap_or_default();
        match action {
            "security_index" | "security_details" | "security_remember" | "security_lookup" => {
                let detail = self.loaded_selected()?;
                anyhow::ensure!(
                    self.security.message == Some(detail.summary.id)
                        && message.get("message").and_then(Data::as_i64)
                            == Some(detail.summary.id.0 as i64),
                    "Select the message again"
                );
                match action {
                    "security_index" => {
                        let opened = self
                            .security
                            .view(&detail)
                            .context("Decrypt this message first")?;
                        anyhow::ensure!(
                            self.security.report.decrypted,
                            "Decrypt this message first"
                        );
                        let id = detail.summary.id;
                        let writer = self.writer_handle()?;
                        let search = self.session_search.clone();
                        self.start_security_action(move || {
                            writer
                                .write_high_labeled("include_encrypted_search", move |archive| {
                                    archive.include_encrypted_search(id)
                                })?;
                            search.include(id, &opened.text)?;
                            Ok(SecurityAction::SearchChanged(
                                "Included in encrypted message search",
                            ))
                        })?;
                    },
                    "security_details" => self.security.details = !self.security.details,
                    "security_lookup" => {
                        anyhow::ensure!(
                            self.security
                                .report
                                .signature
                                .as_ref()
                                .is_some_and(|s| s.protocol == Protocol::OpenPgp
                                    && s.verdict == moonmail_crypto::Verdict::UnknownKey),
                            "No missing OpenPGP key"
                        );
                        self.start_security_inner(
                            &detail,
                            self.security.report.decrypted,
                            None,
                            true,
                        )?;
                    },
                    _ => {
                        let signature = self
                            .security
                            .report
                            .signature
                            .as_ref()
                            .filter(|s| s.verdict == moonmail_crypto::Verdict::Valid)
                            .context("Verify the sender before saving a certificate")?;
                        let der = signature
                            .certificate
                            .clone()
                            .context("No signer certificate")?;
                        self.start_security_action(move || {
                            moonmail_crypto::smime::remember_certificate(&der)?;
                            Ok(SecurityAction::CertificateSaved)
                        })?;
                    },
                }
            },
            "security_unlock_search" | "security_clear_search" => {
                let root = self.root.clone();
                let search = self.session_search.clone();
                let writer = self.writer_handle()?;
                let clear = action == "security_clear_search";
                self.start_security_action(move || {
                    if clear {
                        writer.write_high_labeled("forget_encrypted_search", |archive| {
                            archive.forget_encrypted_search()
                        })?;
                        *search.lock() = Default::default();
                        return Ok(SecurityAction::SearchChanged(
                            "Cleared encrypted message search",
                        ));
                    }
                    let sources = Archive::open_read_only(&root)?.encrypted_search_sources()?;
                    if sources.is_empty() {
                        return Ok(SecurityAction::SearchChanged(
                            "No encrypted messages have been included in search",
                        ));
                    }
                    let unlocked = session_search::SessionSearch::default();
                    let blobs = FileBlobs::new(&root);
                    let mut failed = 0usize;
                    for (id, hash) in sources {
                        // One message whose key is gone must not lock the rest;
                        // it stays listed and is retried at the next unlock.
                        let text = (|| -> Result<Option<String>> {
                            let raw = blobs.get(&hash)?;
                            let opened = moonmail_crypto::analyze(
                                &raw,
                                &[],
                                &AppleSmime::new(),
                                &gpg(),
                                true,
                            )?;
                            let Some(content) = opened.content.filter(|_| opened.report.decrypted)
                            else {
                                return Ok(None);
                            };
                            let mut inner = moonmail_mime::MailparseParser.parse(&content)?;
                            Ok(Some(moonmail_store::display_text(&mut inner)))
                        })();
                        match text {
                            Ok(Some(text)) => unlocked.include(id, &text)?,
                            Ok(None) | Err(_) => failed += 1,
                        }
                    }
                    *search.lock() = std::mem::take(&mut *unlocked.lock());
                    Ok(SecurityAction::SearchChanged(if failed == 0 {
                        "Unlocked encrypted message search"
                    } else {
                        "Unlocked encrypted message search; some messages could not be decrypted"
                    }))
                })?;
            },
            "reader_decrypt" => {
                // The reader button names its message; the menu item acts on
                // the selected one.
                let id = message.get("message").and_then(Data::as_i64);
                let detail = self
                    .loaded_selected()
                    .ok()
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
                let mut draft = self.draft.clone().context("Open a draft first")?;
                let choice = self.preferences.security.protection(&draft);
                let protection = draft.protection.get_or_insert(choice);
                match text("field") {
                    "protocol" => {
                        protection.protocol = match text("value") {
                            "smime" => Some(Protocol::Smime),
                            "openpgp" => Some(Protocol::OpenPgp),
                            "" => None,
                            _ => bail!("Unknown security protocol"),
                        };
                        if protection.protocol.is_none() {
                            *protection = Protection::default();
                        }
                        if protection.protocol.is_some() && !protection.sign && !protection.encrypt
                        {
                            protection.sign = true;
                        }
                    },
                    "remove_quote" => {
                        draft.quote_blob = None;
                        self.security.forget_quote(&draft.id);
                    },
                    "sign" => protection.sign = !protection.sign,
                    "encrypt" => protection.encrypt = !protection.encrypt,
                    _ => bail!("Unknown security option"),
                }
                let saved = draft.clone();
                self.write_high("save_protection", move |archive| archive.save_draft(&saved))?;
                self.draft = Some(draft);
            },
            _ => bail!("Unknown security action"),
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "provider_security_tests.rs"]
mod tests;
