//! A PGP/MIME message signed before freezing reaches the recipient and the
//! sender's Sent mailbox byte-identical, and both copies still verify. Uses a
//! throwaway gpg key; skipped when gpg is not installed.
use {
    moonmail_core::{BlobStore, MailboxRole, MimeParser},
    moonmail_crypto::{Gpg, Protection, Protocol, Verdict, analyze},
    moonmail_mime::StalwartParser,
    moonmail_network::{
        Account, LoginSecret, Provider, RustImap, SmtpSubmission, Submission, SubmissionFailure,
        SubmitError, TlsMode, WriteAccess, prepare_message_with_attachments,
        synchronize_cancellable, transmit_queued,
    },
    moonmail_store::{Archive, Draft, FileBlobs},
    moonmail_test_maild::{ACCOUNTS, Config, PASSWORD, Server},
    std::{process::Command, sync::Arc},
};

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

/// Permission to change the test server, from a writable synthetic account.
#[allow(unused_qualifications)]
fn write() -> moonmail_network::Result<moonmail_network::WriteAccess> {
    moonmail_network::Account::fastmail("writer@example.org")?.write_access()
}

struct Trusted<'a> {
    smtp: SmtpSubmission,
    tls: &'a tokio_rustls::TlsConnector,
}

impl Submission for Trusted<'_> {
    type Error = SubmitError;
    fn submit(
        &mut self,
        _access: &WriteAccess,
        sender: &str,
        recipients: &[String],
        raw: &[u8],
    ) -> std::result::Result<(), SubmitError> {
        self.smtp
            .submit_with_tls(_access, self.tls.clone(), sender, recipients, raw)
    }
    fn failure(error: &SubmitError) -> SubmissionFailure {
        SmtpSubmission::failure(error)
    }
}

struct GpgHome(tempfile::TempDir);

impl Drop for GpgHome {
    fn drop(&mut self) {
        let _ = Command::new("gpgconf")
            .arg("--homedir")
            .arg(self.0.path())
            .args(["--kill", "gpg-agent"])
            .output();
    }
}

fn secret() -> LoginSecret {
    LoginSecret {
        bearer: false,
        value: PASSWORD.into(),
    }
}

fn copy_in(
    root: &std::path::Path,
    account: &str,
    role: MailboxRole,
    rfc_id: &str,
) -> Result<Option<Vec<u8>>> {
    let archive = Archive::open(root)?;
    let folder = archive.role_mailbox(account, role)?;
    let db = rusqlite::Connection::open_with_flags(
        root.join("archive.sqlite3"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    let id: Option<i64> = db
        .query_row(
            "SELECT m.id FROM messages m JOIN occurrences o ON o.message_id=m.id WHERE m.account=?1 AND m.rfc_id=?2 AND o.mailbox_id=?3 AND o.uid IS NOT NULL",
            rusqlite::params![account, rfc_id, folder],
            |row| row.get(0),
        )
        .ok();
    let Some(id) = id else { return Ok(None) };
    let blob = archive.message_blob(moonmail_core::MessageId(u64::try_from(id)?))?;
    Ok(Some(FileBlobs::new(root).get(&blob)?))
}

#[test]
fn signed_message_is_delivered_and_saved_unchanged() -> Result {
    let Ok(gpg) = Gpg::discover() else {
        eprintln!("gpg is not installed; skipping signed delivery");
        return Ok(());
    };
    let home = GpgHome(
        tempfile::Builder::new()
            .prefix("mm-gpg")
            .tempdir_in("/tmp")?,
    );
    let made = Command::new(gpg.program())
        .arg("--homedir")
        .arg(home.0.path())
        .args([
            "--batch",
            "--pinentry-mode",
            "loopback",
            "--passphrase",
            "",
            "--quick-gen-key",
        ])
        .arg(format!("Alice <{}>", ACCOUNTS[0]))
        .args(["default", "default", "never"])
        .output()?;
    assert!(
        made.status.success(),
        "{}",
        String::from_utf8_lossy(&made.stderr)
    );
    let gpg = gpg.with_home(home.0.path());

    let server = Server::start(Config::default())?;
    let ca = server.ca_der.clone();
    let imap = native_tls::TlsConnector::builder()
        .disable_built_in_roots(true)
        .add_root_certificate(native_tls::Certificate::from_der(&ca)?)
        .build()?;
    let mut roots = rustls::RootCertStore::empty();
    roots.add(rustls::pki_types::CertificateDer::from(ca))?;
    let tls: tokio_rustls::TlsConnector = Arc::new(
        rustls::ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth(),
    )
    .into();
    let peer = |address: &str| -> Result<(Account, tempfile::TempDir)> {
        let mut account = Account::preset(Provider::Other, address)?;
        account.imap_host = "localhost".into();
        account.smtp_host = "localhost".into();
        account.imap_tls = TlsMode::Implicit;
        account.smtp_tls = TlsMode::Implicit;
        account.imap_port = server.endpoints.imap_tls;
        account.smtp_port = server.endpoints.smtp_tls;
        Ok((account, tempfile::tempdir()?))
    };
    let (alice, alice_root) = peer(ACCOUNTS[0])?;
    let (bob, bob_root) = peer(ACCOUNTS[1])?;
    let sync = |account: &Account, root: &std::path::Path| -> Result {
        synchronize_cancellable(
            &mut RustImap::connect_with_tls(account, &secret(), &imap)?,
            account,
            &mut Archive::open(root)?,
            &FileBlobs::new(root),
            |_| {},
            || false,
        )?;
        Ok(())
    };
    sync(&alice, alice_root.path())?;
    sync(&bob, bob_root.path())?;

    let draft = Draft {
        id: uuid::Uuid::new_v4().to_string(),
        account: alice.email.clone(),
        recipients: bob.email.clone(),
        subject: "Signed delivery".into(),
        body: "Unicode café 🌙\n.dot-stuffed line\nFrom the start of a line\n".into(),
        ..Default::default()
    };
    let (raw, recipients) = prepare_message_with_attachments(
        &alice,
        &draft,
        &FileBlobs::attachments(alice_root.path()),
    )?;
    let protection = Protection {
        protocol: Some(Protocol::OpenPgp),
        sign: true,
        encrypt: false,
    };
    let signed = moonmail_crypto::protect(&raw, &alice.email, &recipients, protection, &gpg, &gpg)?;
    let rfc_id = StalwartParser::default()
        .parse(&signed)?
        .message_id
        .ok_or("no Message-ID")?;

    let mut archive = Archive::open(alice_root.path())?;
    let blobs = FileBlobs::new(alice_root.path());
    let id = archive.queue_with_message_id(
        &draft,
        &alice.email,
        &blobs.put(&signed)?,
        &recipients,
        Some(&rfc_id),
    )?;
    archive.prepare_sent_copy(id, true)?;
    transmit_queued(
        &archive,
        &write()?,
        &alice.email,
        id,
        &blobs,
        &mut Trusted {
            smtp: SmtpSubmission {
                account: alice.clone(),
                secret: secret(),
            },
            tls: &tls,
        },
    )?;
    moonmail_network::save_sent_copy(
        &mut RustImap::connect_with_tls(&alice, &secret(), &imap)?,
        &write()?,
        &alice,
        &archive,
        &blobs,
        id,
    )?;

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let (received, sent) = loop {
        sync(&alice, alice_root.path())?;
        sync(&bob, bob_root.path())?;
        let received = copy_in(bob_root.path(), &bob.email, MailboxRole::Inbox, &rfc_id)?;
        let sent = copy_in(alice_root.path(), &alice.email, MailboxRole::Sent, &rfc_id)?;
        if let (Some(received), Some(sent)) = (received, sent) {
            break (received, sent);
        }
        if std::time::Instant::now() >= deadline {
            return Err("signed copies did not arrive".into());
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    };
    // mail-send may add one CRLF before the terminating dot.
    for copy in [&received, &sent] {
        assert!(
            *copy == signed || *copy == [signed.as_slice(), b"\r\n"].concat(),
            "copy changed"
        );
        let report = analyze(
            copy,
            std::slice::from_ref(&alice.email),
            &smime(),
            &gpg,
            false,
        )?
        .report;
        assert_eq!(
            report.signature.ok_or("no signature")?.verdict,
            Verdict::Valid
        );
    }
    Ok(())
}

fn smime() -> moonmail_crypto::smime::AppleSmime {
    moonmail_crypto::smime::AppleSmime::new()
}
