//! Account settings that need no new sign-in: name and description, offline,
//! per-mailbox schedules, and certificate exceptions.
use {
    super::*,
    moonmail_network::{CertificateDetails, CertificatePin, Provider},
};

/// Certificates shown in the setup dialog, and the ones the user chose to
/// trust for an account that is not saved yet.
#[derive(Default)]
pub(super) struct Certificates {
    /// The last setup check failed on a certificate the system refused.
    refused: bool,
    found: Vec<CertificateDetails>,
    found_for: String,
    approved: Vec<(String, CertificatePin)>,
}

impl Certificates {
    pub(super) fn refused(&mut self) {
        self.refused = true;
    }

    pub(super) fn found(&mut self, email: String, found: Vec<CertificateDetails>) {
        self.found_for = email;
        self.found = found;
    }

    /// Pins approved in this session for the account being set up. Only an
    /// Other Mail Account takes them, and only for its own servers.
    pub(super) fn apply_approved(&self, account: &mut Account) {
        if account.provider != Provider::Other
            || account.transport != moonmail_network::Transport::Imap
        {
            return;
        }
        for (email, pin) in &self.approved {
            if *email == account.email
                && [&account.imap_host, &account.smtp_host]
                    .iter()
                    .any(|host| host.eq_ignore_ascii_case(&pin.host))
            {
                account
                    .certificate_pins
                    .retain(|old| !old.host.eq_ignore_ascii_case(&pin.host));
                account.certificate_pins.push(pin.clone());
            }
        }
    }

    pub(super) fn snapshot(&self, snapshot: &mut serde_json::Value) {
        snapshot["certificate_refused"] = json!(self.refused);
        snapshot["certificates"] = json!(self.found);
        snapshot["certificates_for"] = json!(self.found_for);
        snapshot["certificates_approved"] = json!(
            self.approved
                .iter()
                .map(|(email, pin)| json!({"email":email,"host":pin.host,"sha256":pin.sha256}))
                .collect::<Vec<_>>()
        );
    }

    /// Trust exactly a certificate this session probed and the system refused.
    fn approve(&mut self, email: &str, host: &str, sha256: &str) -> Result<()> {
        let found = self
            .found
            .iter()
            .find(|found| {
                self.found_for == email
                    && found.host.eq_ignore_ascii_case(host)
                    && found.sha256 == sha256
            })
            .context("Show the server's certificate again, then choose to trust it")?;
        anyhow::ensure!(
            !found.system_trusted,
            "macOS already trusts this certificate; no exception is needed"
        );
        let pin = CertificatePin {
            host: found.host.to_ascii_lowercase(),
            sha256: found.sha256.clone(),
        };
        self.approved
            .retain(|(owner, old)| !(owner == email && old.host == pin.host));
        self.approved.push((email.to_owned(), pin));
        self.refused = false;
        Ok(())
    }

    pub(super) fn forget(&mut self, email: &str, host: &str) {
        self.approved
            .retain(|(owner, pin)| !(owner == email && pin.host.eq_ignore_ascii_case(host)));
    }

    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }
}

impl Mail {
    pub(super) fn handle_account_settings(&mut self, action: &str, message: &Data) -> Result<()> {
        let text = |key| {
            message
                .get(key)
                .and_then(Data::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        match action {
            "certificate_probe" => {
                let provider = crate::account_setup::provider(&text("provider"))?;
                anyhow::ensure!(
                    provider == Provider::Other,
                    "Certificate exceptions are only for Other Mail Accounts"
                );
                let email = text("email");
                let account = accounts::configured(provider, &email, message.get("config"))?;
                anyhow::ensure!(
                    account.transport == moonmail_network::Transport::Imap,
                    "Certificate exceptions are only for IMAP and SMTP servers"
                );
                return self.launch(move |_, progress| {
                    let _ = progress.try_send(Event::Progress("Fetching certificates…".into()));
                    let found = moonmail_network::probe_certificates(&account)?;
                    let _ = progress.try_send(Event::Certificates(email, found));
                    Ok(())
                });
            },
            "certificate_trust" => {
                self.certificates
                    .approve(&text("email"), &text("host"), &text("sha256"))?;
                self.status = "Certificate exception added. Connect to check the account.".into();
                return Ok(());
            },
            "certificate_cancel" => {
                self.certificates.clear();
                return Ok(());
            },
            _ => {},
        }
        anyhow::ensure!(!self.demo, "Demo accounts cannot be changed");
        anyhow::ensure!(self.job.is_none(), "Wait for the current network operation");
        let mut account = Account::load_for(&self.root, &text("account"))?
            .context("Choose a connected account")?;
        match action {
            "account_update" => {
                account.name = text("name").trim().to_owned();
                account.label = text("label").trim().to_owned();
                if let Some(pattern) = message.get("address_pattern").and_then(Data::as_str) {
                    account.address_pattern = pattern.trim().to_owned();
                }
                self.status = "Account saved".into();
            },
            "account_offline" => {
                account.offline = message.get("offline").and_then(Data::as_bool) == Some(true);
                if account.offline {
                    self.evict_calendar_account(&account.email, false)?;
                }
                self.status = if account.offline {
                    "Account is offline: no sync or sending until you take it online".into()
                } else {
                    "Account is online".into()
                };
            },
            "account_read_only" => {
                account.read_only = message.get("read_only").and_then(Data::as_bool) == Some(true);
                // Allowing changes sends everything held back; ask first.
                if !account.read_only {
                    let held = self.archive()?.held_back(&account.email)?;
                    anyhow::ensure!(
                        held == 0 || message.get("confirmed").and_then(Data::as_bool) == Some(true),
                        "{held} held-back changes would go to the server; confirm Allow Changes to send them"
                    );
                }
                self.status = if account.read_only {
                    "Account is read-only: it syncs, but sends and changes nothing on the server"
                        .into()
                } else {
                    "Account is writable: queued changes go to the server".into()
                };
            },
            "mailbox_schedule" => {
                let mailbox = text("mailbox");
                anyhow::ensure!(!mailbox.is_empty(), "Choose a mailbox");
                match message.get("minutes").and_then(Data::as_i64) {
                    Some(minutes) if minutes >= 0 => {
                        let minutes = u16::try_from(minutes)
                            .ok()
                            .filter(|m| *m <= moonmail_network::MAX_SCHEDULE_MINUTES)
                            .context("Choose a schedule of at most one day")?;
                        account.mailbox_schedules.insert(mailbox, minutes);
                    },
                    _ => {
                        account.mailbox_schedules.remove(&mailbox);
                    },
                }
                self.status = "Mailbox schedule saved".into();
            },
            "certificate_forget" => {
                let host = text("host");
                account
                    .certificate_pins
                    .retain(|pin| !pin.host.eq_ignore_ascii_case(&host));
                self.certificates.forget(&account.email, &host);
                self.status =
                    "Certificate exception removed; the server now needs system trust".into();
            },
            _ => bail!("Unknown account action"),
        }
        account.save(&self.root)?;
        self.configure_workers()
    }
}

#[cfg(test)]
mod tests {
    use {super::*, crate::provider::tests::data};

    fn other(dir: &std::path::Path) -> Result<Account> {
        let mut account = Account::preset(Provider::Other, "alice@stal.test")?;
        account.imap_host = "mail.stal.test".into();
        account.smtp_host = "mail.stal.test".into();
        account.save(dir)?;
        Ok(account)
    }

    fn found(host: &str, trusted: bool) -> CertificateDetails {
        CertificateDetails {
            service: "IMAP",
            host: host.into(),
            port: 993,
            subject: "CN=mail.stal.test".into(),
            issuer: "CN=Synthetic CA".into(),
            not_before: String::new(),
            not_after: String::new(),
            names: vec![host.into()],
            sha256: moonmail_network::fingerprint(host.as_bytes()),
            self_signed: false,
            current: true,
            system_trusted: trusted,
            system_error: String::new(),
        }
    }

    #[test]
    fn only_a_probed_untrusted_certificate_can_be_trusted() -> Result<()> {
        let mut certificates = Certificates::default();
        let sha = moonmail_network::fingerprint(b"mail.stal.test");
        assert!(
            certificates
                .approve("alice@stal.test", "mail.stal.test", &sha)
                .is_err(),
            "nothing probed"
        );
        certificates.found(
            "alice@stal.test".into(),
            vec![found("mail.stal.test", false)],
        );
        assert!(
            certificates
                .approve("bob@stal.test", "mail.stal.test", &sha)
                .is_err(),
            "another account"
        );
        assert!(
            certificates
                .approve("alice@stal.test", "mail.stal.test", &"0".repeat(64))
                .is_err(),
            "another fingerprint"
        );
        certificates.approve("alice@stal.test", "MAIL.stal.test", &sha)?;
        let dir = tempfile::tempdir()?;
        let mut account = other(dir.path())?;
        certificates.apply_approved(&mut account);
        assert_eq!(
            account.certificate_pin("mail.stal.test"),
            Some(sha.as_str())
        );
        let mut preset = Account::preset(Provider::Fastmail, "alice@stal.test")?;
        certificates.apply_approved(&mut preset);
        assert!(
            preset.certificate_pins.is_empty(),
            "presets never take pins"
        );

        certificates.found(
            "alice@stal.test".into(),
            vec![found("mail.stal.test", true)],
        );
        assert!(
            certificates
                .approve("alice@stal.test", "mail.stal.test", &sha)
                .is_err(),
            "system-trusted certificates need no exception"
        );
        Ok(())
    }

    #[test]
    fn read_only_persists_and_its_dry_run_log_reaches_the_screen() -> Result<()> {
        let dir = tempfile::tempdir()?;
        // Offline, so no test step starts a network worker.
        let mut account = other(dir.path())?;
        account.offline = true;
        account.save(dir.path())?;
        let mut mail = Mail::new(dir.path().into(), false);
        mail.initialize()?;
        mail.handle(data(
            json!({"action":"account_read_only","account":"alice@stal.test","read_only":true}),
        ))?;
        let saved = Account::load_for(dir.path(), "alice@stal.test")?.context("saved")?;
        assert!(saved.read_only && saved.write_access().is_err());
        // A queued folder edit is held back and logged.
        mail.write_high("test_queue_folder", |archive| {
            archive.queue_folder_edit(
                "alice@stal.test",
                moonmail_store::FolderEdit::Create("Projects".into()),
            )?;
            archive.record_dry_run("alice@stal.test")
        })?;
        let snapshot = mail.snapshot()?;
        assert_eq!(snapshot["dry_runs"][0]["command"], "CREATE \"Projects\"");
        assert_eq!(snapshot["dry_runs"][0]["action"], "Create folder");
        assert_eq!(snapshot["held_back"]["alice@stal.test"], 1);
        mail.handle(data(json!({"action":"dry_run_clear"})))?;
        assert_eq!(mail.snapshot()?["dry_runs"], json!([]));
        // Clearing the log does not clear the queue: allowing changes would
        // send it, so it needs confirmation.
        assert!(
            mail.handle(data(
                json!({"action":"account_read_only","account":"alice@stal.test","read_only":false}),
            ))
            .is_err()
        );
        assert!(
            Account::load_for(dir.path(), "alice@stal.test")?
                .context("saved")?
                .read_only
        );
        mail.handle(data(
            json!({"action":"account_read_only","account":"alice@stal.test","read_only":false,"confirmed":true}),
        ))?;
        let saved = Account::load_for(dir.path(), "alice@stal.test")?.context("saved")?;
        assert!(!saved.read_only);
        assert_eq!(
            saved.write_access().is_ok(),
            !moonmail_network::READ_ONLY_BUILD
        );
        Ok(())
    }

    #[test]
    fn name_offline_and_schedules_persist_without_signing_in() -> Result<()> {
        let dir = tempfile::tempdir()?;
        other(dir.path())?;
        let mut mail = Mail::new(dir.path().into(), false);
        // Offline first, so no test step starts a network worker.
        mail.handle(data(
            json!({"action":"account_offline","account":"alice@stal.test","offline":true}),
        ))?;
        mail.handle(data(json!({"action":"account_update","account":"alice@stal.test","name":" Alice Example ","label":"Work","address_pattern":" *@stal\\.test "})))?;
        mail.handle(data(json!({"action":"mailbox_schedule","account":"alice@stal.test","mailbox":"Lists","minutes":60})))?;
        mail.handle(data(json!({"action":"mailbox_schedule","account":"alice@stal.test","mailbox":"Archive","minutes":0})))?;
        let saved = Account::load_for(dir.path(), "alice@stal.test")?.context("saved")?;
        assert_eq!(
            (
                saved.name.as_str(),
                saved.label.as_str(),
                saved.address_pattern.as_str(),
            ),
            ("Alice Example", "Work", r"*@stal\.test")
        );
        assert!(saved.offline);
        assert_eq!(saved.mailbox_schedules.get("Lists"), Some(&60));
        assert_eq!(saved.mailbox_schedules.get("Archive"), Some(&0));
        assert!(
            mail.workers
                .details()
                .iter()
                .any(|line| line.ends_with("Offline"))
        );
        assert!(
            !mail.workers.running(),
            "an offline account starts no worker"
        );
        mail.handle(data(
            json!({"action":"mailbox_schedule","account":"alice@stal.test","mailbox":"Lists"}),
        ))?;
        assert!(
            mail.handle(data(json!({"action":"mailbox_schedule","account":"alice@stal.test","mailbox":"Lists","minutes":5000})))
                .is_err()
        );
        let saved = Account::load_for(dir.path(), "alice@stal.test")?.context("saved")?;
        assert_eq!(saved.mailbox_schedules.get("Lists"), None);
        assert!(
            mail.handle(data(json!({"action":"account_update","account":"alice@stal.test","name":"Line\r\nBreak"})))
                .is_err()
        );
        assert!(
            mail.handle(data(json!({"action":"account_update","account":"alice@stal.test","name":"Alice Example","label":"Work","address_pattern":"*@*"})))
                .is_err()
        );
        mail.handle(data(json!({"action":"account_update","account":"alice@stal.test","name":"Alice Example","label":"Work","address_pattern":""})))?;
        let cleared = Account::load_for(dir.path(), "alice@stal.test")?.context("saved")?;
        assert!(cleared.address_pattern.is_empty());
        Ok(())
    }
}
