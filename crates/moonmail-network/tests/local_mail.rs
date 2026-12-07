//! Real adapters against the native fixture or the same daemon running in Docker.
use {
    moonmail_core::{BlobStore, MailRepository, MailboxRole, MimeAttachments, MimeParser},
    moonmail_mime::{MailparseParser, StalwartParser},
    moonmail_network::{
        Account, IncomingMail, LoginSecret, Provider, RemoteChanges, ReplyMode, RustImap,
        SmtpSubmission, Submission, SubmissionFailure, SubmitError, TlsMode, WriteAccess,
        compose_reply, prepare_message_with_attachments, synchronize_cancellable,
    },
    moonmail_store::{Archive, Draft, DraftAttachment, FileBlobs},
    moonmail_test_maild::{ACCOUNTS, Config, Endpoints, PASSWORD, Server},
    std::{path::PathBuf, sync::Arc},
};

#[path = "support/stalwart_mail.rs"]
mod stalwart_mail;

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

/// Permission to change the test server, from a writable synthetic account.
#[allow(unused_qualifications)]
fn write() -> moonmail_network::Result<moonmail_network::WriteAccess> {
    moonmail_network::Account::fastmail("writer@example.org")?.write_access()
}

struct Fixture {
    _server: Option<Server>,
    endpoints: Endpoints,
    stalwart_credentials: Option<[LoginSecret; 2]>,
    imap: native_tls::TlsConnector,
    smtp: tokio_rustls::TlsConnector,
}

impl Fixture {
    fn new(external: bool, server_sent: bool) -> Result<Self> {
        let (server, endpoints, ca) =
            if external && let Some(path) = std::env::var_os("MOONMAIL_TEST_MAILD_STATE") {
                let path = PathBuf::from(path);
                (
                    None,
                    serde_json::from_slice(&std::fs::read(path.join("ready.json"))?)?,
                    std::fs::read(path.join("ca.der"))?,
                )
            } else {
                let server = Server::start(Config {
                    server_sent,
                    ..Default::default()
                })?;
                let endpoints = server.endpoints.clone();
                let ca = server.ca_der.clone();
                (Some(server), endpoints, ca)
            };
        Self::trusted(server, endpoints, ca, None)
    }

    /// A local daemon whose `SEARCH HEADER` finds nothing, like Stalwart 0.15.5.
    fn header_search_misses(server_sent: bool) -> Result<Self> {
        let server = Server::start(Config {
            server_sent,
            header_search_misses: true,
            ..Default::default()
        })?;
        let endpoints = server.endpoints.clone();
        let ca = server.ca_der.clone();
        Self::trusted(Some(server), endpoints, ca, None)
    }

    fn stalwart(bearer: bool) -> Result<Self> {
        let path = PathBuf::from(
            std::env::var_os("MOONMAIL_STALWART_STATE")
                .ok_or("Run just test-stalwart-imap-smtp")?,
        );
        let credentials = |user| -> Result<LoginSecret> {
            let kind = if bearer { "TOKEN" } else { "PASSWORD" };
            Ok(LoginSecret {
                value: std::env::var(format!("MOONMAIL_STALWART_{user}_{kind}"))?.into(),
                bearer,
            })
        };
        Self::trusted(
            None,
            serde_json::from_slice(&std::fs::read(path.join("ready.json"))?)?,
            std::fs::read(path.join("ca.der"))?,
            Some([credentials("ALICE")?, credentials("BOB")?]),
        )
    }

    fn trusted(
        server: Option<Server>,
        endpoints: Endpoints,
        ca: Vec<u8>,
        stalwart_credentials: Option<[LoginSecret; 2]>,
    ) -> Result<Self> {
        let imap = native_tls::TlsConnector::builder()
            .disable_built_in_roots(true)
            .add_root_certificate(native_tls::Certificate::from_der(&ca)?)
            .build()?;
        let mut roots = rustls::RootCertStore::empty();
        roots.add(rustls::pki_types::CertificateDer::from(ca))?;
        let config = rustls::ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();
        Ok(Self {
            _server: server,
            endpoints,
            stalwart_credentials,
            imap,
            smtp: Arc::new(config).into(),
        })
    }

    fn peer(&self, index: usize, mode: TlsMode) -> Result<Peer> {
        let (address, secret) = match &self.stalwart_credentials {
            Some(credentials) => (
                ["alice@moonmail.example.org", "bob@moonmail.example.org"][index],
                credentials[index].clone(),
            ),
            None => (ACCOUNTS[index], secret()),
        };
        let mut account = Account::preset(Provider::Other, address)?;
        account.imap_host = "localhost".into();
        account.smtp_host = "localhost".into();
        account.imap_tls = mode;
        account.smtp_tls = mode;
        (account.imap_port, account.smtp_port) = if mode == TlsMode::Implicit {
            (self.endpoints.imap_tls, self.endpoints.smtp_tls)
        } else {
            (self.endpoints.imap_starttls, self.endpoints.smtp_starttls)
        };
        Ok(Peer {
            account,
            secret,
            root: tempfile::tempdir()?,
        })
    }

    fn incoming(&self, peer: &Peer) -> Result<RustImap> {
        Ok(RustImap::connect_with_tls(
            &peer.account,
            &peer.secret,
            &self.imap,
        )?)
    }

    fn session(
        &self,
        peer: &Peer,
    ) -> Result<imap::Session<native_tls::TlsStream<std::net::TcpStream>>> {
        let socket = std::net::TcpStream::connect(("127.0.0.1", peer.account.imap_port))?;
        socket.set_read_timeout(Some(std::time::Duration::from_secs(5)))?;
        let mut client = imap::Client::new(self.imap.connect("localhost", socket)?);
        client.read_greeting()?;
        Ok(client
            .login(&peer.account.email, PASSWORD)
            .map_err(|(e, _)| e)?)
    }

    fn sync(&self, peer: &Peer) -> Result {
        synchronize_cancellable(
            &mut self.incoming(peer)?,
            &peer.account,
            &mut Archive::open(peer.root.path())?,
            &FileBlobs::new(peer.root.path()),
            |_| {},
            || false,
        )?;
        Ok(())
    }
}

fn secret() -> LoginSecret {
    LoginSecret {
        bearer: false,
        value: PASSWORD.into(),
    }
}
struct Peer {
    account: Account,
    secret: LoginSecret,
    root: tempfile::TempDir,
}
struct TrustedSubmission<'a> {
    smtp: SmtpSubmission,
    fixture: &'a Fixture,
}
impl Submission for TrustedSubmission<'_> {
    type Error = SubmitError;
    fn submit(
        &mut self,
        _access: &WriteAccess,
        sender: &str,
        recipients: &[String],
        raw: &[u8],
    ) -> std::result::Result<(), SubmitError> {
        self.smtp
            .submit_with_tls(_access, self.fixture.smtp.clone(), sender, recipients, raw)
    }
    fn failure(error: &SubmitError) -> SubmissionFailure {
        SmtpSubmission::failure(error)
    }
}

impl Peer {
    fn send(&self, fixture: &Fixture, draft: &Draft, server_sent: bool) -> Result<(i64, Vec<u8>)> {
        let (raw, recipients) = prepare_message_with_attachments(
            &self.account,
            draft,
            &FileBlobs::attachments(self.root.path()),
        )?;
        let parsed = StalwartParser::default().parse(&raw)?;
        let mut archive = Archive::open(self.root.path())?;
        let blobs = FileBlobs::new(self.root.path());
        let hash = blobs.put(&raw)?;
        let id = archive.queue_with_message_id(
            draft,
            &self.account.email,
            &hash,
            &recipients,
            parsed.message_id.as_deref(),
        )?;
        let mut account = self.account.clone();
        account.sent_copy = if server_sent {
            moonmail_network::SentCopy::Server
        } else {
            moonmail_network::SentCopy::Append
        };
        moonmail_network::send_smtp_with(
            &archive,
            &account,
            id,
            &blobs,
            &mut TrustedSubmission {
                smtp: SmtpSubmission {
                    account: account.clone(),
                    secret: self.secret.clone(),
                },
                fixture,
            },
            || RustImap::connect_with_tls(&account, &self.secret, &fixture.imap),
        )?;
        Ok((id, raw))
    }

    fn observe(&self, raw: &[u8], role: MailboxRole) -> Result<moonmail_core::MessageId> {
        self.find_observed(raw, role, false)?
            .ok_or_else(|| "Missing remote copy".into())
    }

    fn find_observed(
        &self,
        raw: &[u8],
        role: MailboxRole,
        smtp_trace: bool,
    ) -> Result<Option<moonmail_core::MessageId>> {
        let archive = Archive::open(self.root.path())?;
        let folder = archive.role_mailbox(&self.account.email, role)?;
        let rfc_id = StalwartParser::default()
            .parse(raw)?
            .message_id
            .ok_or("missing Message-ID")?;
        let db = rusqlite::Connection::open_with_flags(
            self.root.path().join("archive.sqlite3"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        let mut query = db.prepare("SELECT m.id FROM messages m JOIN occurrences o ON o.message_id=m.id WHERE m.account=?1 AND m.rfc_id=?2 AND o.mailbox_id=?3 AND o.uid IS NOT NULL")?;
        let ids = query
            .query_map(rusqlite::params![self.account.email, rfc_id, folder], |r| {
                r.get::<_, i64>(0)
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if ids.is_empty() {
            return Ok(None);
        }
        assert_eq!(ids.len(), 1, "expected exactly one observed remote copy");
        let id = moonmail_core::MessageId(u64::try_from(ids[0])?);
        let actual = FileBlobs::new(self.root.path()).get(&archive.message_blob(id)?)?;
        // SMTP relays prepend transport headers. The frozen MIME must still be
        // byte-identical, including its headers, attachments, and dot-stuffed body.
        let actual = if smtp_trace && role == MailboxRole::Inbox {
            let start = actual
                .windows(raw.len())
                .position(|w| w == raw)
                .ok_or("Delivered MIME differs from frozen message")?;
            assert!(
                !actual[..start].windows(4).any(|w| w == b"\r\n\r\n"),
                "Transport headers ended before frozen MIME"
            );
            &actual[start..]
        } else {
            actual.as_slice()
        };
        // mail-send terminates DATA with an additional CRLF before the dot.
        assert!(
            actual == raw || actual == [raw, b"\r\n"].concat(),
            "received MIME bytes changed beyond SMTP framing"
        );
        Ok(Some(id))
    }
}

fn await_copy(
    fixture: &Fixture,
    peer: &Peer,
    raw: &[u8],
    role: MailboxRole,
) -> Result<moonmail_core::MessageId> {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        fixture.sync(peer)?;
        if let Some(id) = peer.find_observed(raw, role, fixture.stalwart_credentials.is_some())? {
            return Ok(id);
        }
        if std::time::Instant::now() >= until {
            return Err("IMAP delivery deadline expired".into());
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

fn round_trip(fixture: &Fixture, mode: TlsMode, server_sent: bool) -> Result {
    let a = fixture.peer(0, mode)?;
    let b = fixture.peer(1, mode)?;
    for peer in [&a, &b] {
        SmtpSubmission {
            account: peer.account.clone(),
            secret: peer.secret.clone(),
        }
        .check_connection_with_tls(fixture.smtp.clone())?;
        fixture.sync(peer)?;
    }
    let bytes = b"synthetic attachment\n\0\xff";
    let draft = Draft {
        id: uuid::Uuid::new_v4().to_string(),
        account: a.account.email.clone(),
        recipients: b.account.email.clone(),
        subject: format!("Local round trip {}", uuid::Uuid::new_v4()),
        body: "Unicode café 🌙\n.dot-stuffed line\n".into(),
        attachments: vec![DraftAttachment {
            calendar_reply: false,
            id: "fixture".into(),
            name: "fixture.bin".into(),
            blob: FileBlobs::attachments(a.root.path()).put(bytes)?,
            bytes: bytes.len() as u64,
        }],
        ..Default::default()
    };
    let watcher = if fixture.stalwart_credentials.is_some() {
        Some(stalwart_mail::watch(fixture, &b)?)
    } else {
        None
    };
    let (a_outbox, raw) = a.send(fixture, &draft, server_sent)?;
    let received = if let Some((worker, checkpoint)) = watcher {
        stalwart_mail::pushed(worker, checkpoint, &b, &raw)?
    } else {
        await_copy(fixture, &b, &raw, MailboxRole::Inbox)?
    };
    let attachments = MailparseParser.attachments(&raw)?;
    assert_eq!(attachments.len(), 1);
    assert_eq!(MailparseParser.attachment(&raw, &attachments[0].id)?, bytes);
    let archive = Archive::open(b.root.path())?;
    let mut reply = compose_reply(
        &archive.detail(received)?,
        archive.reply_headers(
            received,
            &StalwartParser::default(),
            &FileBlobs::new(b.root.path()),
        )?,
        &b.account.email,
        ReplyMode::Sender,
    )?;
    reply.id = uuid::Uuid::new_v4().to_string();
    reply.body = format!("Reply from Bob\n{}", reply.body);
    let (b_outbox, response) = b.send(fixture, &reply, server_sent)?;
    let parsed = StalwartParser::default().parse(&response)?;
    let original = StalwartParser::default()
        .parse(&raw)?
        .message_id
        .ok_or("missing Message-ID")?;
    assert_eq!(parsed.in_reply_to.as_deref(), Some(original.as_str()));
    assert!(parsed.references.contains(&original));
    // Reconnect and reopen archives, including a second scan after Sent APPEND.
    for _ in 0..2 {
        fixture.sync(&a)?;
        fixture.sync(&b)?;
    }
    await_copy(fixture, &a, &response, MailboxRole::Inbox)?;
    await_copy(fixture, &b, &raw, MailboxRole::Inbox)?;
    a.observe(&raw, MailboxRole::Sent)?;
    b.observe(&response, MailboxRole::Sent)?;
    for (peer, id) in [(&a, a_outbox), (&b, b_outbox)] {
        let item = Archive::open(peer.root.path())?.outbox_item(id)?;
        assert_eq!(item.state, "sent");
        assert_eq!(item.sent_status, "visible");
        assert_eq!(
            item.sent_copy_state,
            if server_sent { "server" } else { "verified" }
        );
    }
    if fixture.stalwart_credentials.is_some() {
        stalwart_mail::verify_edits(fixture, &a, &b, received)?;
    }
    Ok(())
}

#[test]
#[ignore = "requires an independent loopback Stalwart, run just test-stalwart-imap-smtp"]
fn stalwart_imap_smtp() -> Result {
    for bearer in [false, true] {
        let fixture = Fixture::stalwart(bearer)?;
        for mode in [TlsMode::Implicit, TlsMode::Starttls] {
            round_trip(&fixture, mode, false)?;
            println!(
                "Verified bidirectional delivery, IDLE and mailbox edits over {mode:?} with {}",
                if bearer { "OAuth" } else { "passwords" }
            );
        }
    }
    Ok(())
}

#[test]
fn local_round_trip() -> Result {
    let fixture = Fixture::new(true, false)?;
    for mode in [TlsMode::Implicit, TlsMode::Starttls] {
        round_trip(&fixture, mode, false)?;
    }
    Ok(())
}

#[test]
fn fastmail_verifies_sent_with_and_without_server_filing() -> Result {
    for server_files in [false, true] {
        let fixture = Fixture::new(false, server_files)?;
        let mut sender = fixture.peer(0, TlsMode::Implicit)?;
        sender.account.provider = Provider::Fastmail;
        let recipient = fixture.peer(1, TlsMode::Implicit)?;
        // Sending must also work before the first mailbox sync.
        let draft = Draft {
            id: "verify".into(),
            account: sender.account.email.clone(),
            recipients: recipient.account.email.clone(),
            subject: "Sent verification".into(),
            body: "One submission".into(),
            ..Default::default()
        };
        let (id, raw) = sender.send(&fixture, &draft, true)?;
        let archive = Archive::open(sender.root.path())?;
        assert_eq!(archive.outbox_item(id)?.sent_copy_state, "verified");
        assert_eq!(
            archive.outbox_item(id)?.sent_copy_detail,
            if server_files {
                "Existing copy verified in IMAP Sent"
            } else {
                "Filed and verified in IMAP Sent"
            }
        );
        assert!(archive.retry_outbox(id).is_err());
        moonmail_network::verify_sent_copy(
            &mut fixture.incoming(&sender)?,
            &write()?,
            &sender.account,
            &archive,
            &FileBlobs::new(sender.root.path()),
            id,
        )?;
        fixture.sync(&recipient)?;
        fixture.sync(&sender)?;
        recipient.observe(&raw, MailboxRole::Inbox)?;
        sender.observe(&raw, MailboxRole::Sent)?;
        assert_eq!(archive.outbox_item(id)?.sent_status, "visible");
    }
    Ok(())
}

#[test]
fn sent_copy_is_verified_when_header_search_finds_nothing() -> Result {
    // (provider, the server files its own copy)
    for (provider, server_files) in [
        (Provider::Other, false),
        (Provider::Fastmail, false),
        (Provider::Fastmail, true),
    ] {
        let fixture = Fixture::header_search_misses(server_files)?;
        let mut sender = fixture.peer(0, TlsMode::Implicit)?;
        sender.account.provider = provider;
        let recipient = fixture.peer(1, TlsMode::Implicit)?;
        let draft = Draft {
            id: format!("search-{provider:?}-{server_files}"),
            account: sender.account.email.clone(),
            recipients: recipient.account.email.clone(),
            subject: "Header search misses".into(),
            body: "Found without SEARCH".into(),
            ..Default::default()
        };
        let mut session = fixture.session(&sender)?;
        session.select("Sent")?;
        // The daemon really hides the header from SEARCH.
        let (id, raw) = sender.send(&fixture, &draft, false)?;
        let mid = StalwartParser::default()
            .parse(&raw)?
            .message_id
            .ok_or("missing Message-ID")?;
        session.select("Sent")?;
        assert!(
            session
                .uid_search(format!("HEADER Message-ID \"<{mid}>\""))?
                .is_empty()
        );
        let archive = Archive::open(sender.root.path())?;
        let item = archive.outbox_item(id)?;
        assert_eq!(item.sent_copy_state, "verified");
        assert_eq!(
            item.sent_copy_detail,
            if server_files {
                "Existing copy verified in IMAP Sent"
            } else {
                "Filed and verified in IMAP Sent"
            }
        );
        // A copy filed by the server is found, never appended a second time.
        assert_eq!(session.examine("Sent")?.exists, 1);
        assert_eq!(archive.outbox_pending_count()?, 0);
    }
    Ok(())
}

#[test]
fn check_sent_copy_finds_an_earlier_filing_without_header_search() -> Result {
    let fixture = Fixture::header_search_misses(false)?;
    let sender = fixture.peer(0, TlsMode::Implicit)?;
    let recipient = fixture.peer(1, TlsMode::Implicit)?;
    for state in ["saved", "confirm", "unknown"] {
        let draft = Draft {
            id: format!("earlier-{state}"),
            account: sender.account.email.clone(),
            recipients: recipient.account.email.clone(),
            subject: "Filed earlier".into(),
            body: "Already in Sent".into(),
            ..Default::default()
        };
        let (id, raw) = sender.send(&fixture, &draft, true)?;
        let archive = Archive::open(sender.root.path())?;
        // Reproduce an earlier filing whose read-back never happened: the
        // APPENDUID is gone after a restart, so only the header scan remains.
        archive.request_sent_verification(id)?;
        assert!(archive.claim_sent_copy(id, "Sent")?);
        fixture
            .incoming(&sender)?
            .append_sent(&write()?, "Sent", &raw)?;
        archive.sent_copy_result(id, state, "Filed by an earlier version")?;
        let before = fixture.session(&sender)?.examine("Sent")?.exists;
        assert_eq!(archive.outbox_pending_count()?, 1);
        moonmail_network::verify_sent_copy(
            &mut fixture.incoming(&sender)?,
            &write()?,
            &sender.account,
            &archive,
            &FileBlobs::new(sender.root.path()),
            id,
        )?;
        let item = archive.outbox_item(id)?;
        assert_eq!(item.sent_copy_state, "verified");
        assert_eq!(item.sent_copy_detail, "Filed and verified in IMAP Sent");
        assert_eq!(fixture.session(&sender)?.examine("Sent")?.exists, before);
        assert_eq!(archive.outbox_pending_count()?, 0);
    }
    Ok(())
}

#[test]
fn desktop_client_commands_are_answered() -> Result {
    let fixture = Fixture::new(false, false)?;
    let sender = fixture.peer(0, TlsMode::Implicit)?;
    let mut session = fixture.session(&sender)?;
    let raw = b"From: \"Alice A\" <alice@moonmail.test>\r\nTo: bob@moonmail.test\r\nSubject: Desktop\r\nMessage-ID: <desktop@moonmail.test>\r\nContent-Type: multipart/alternative; boundary=\"b\"\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\nPlain\r\n--b\r\nContent-Type: text/html\r\n\r\n<p>Rich</p>\r\n--b--\r\n";
    session.append("INBOX", raw).finish()?;
    let text = |bytes: Vec<u8>| String::from_utf8_lossy(&bytes).into_owned();
    let id = text(session.run_command_and_read_response("ID (\"name\" \"client\")")?);
    assert!(
        id.contains("* ID (\"name\" \"moonmail-test-maild\""),
        "{id}"
    );
    let lsub = text(session.run_command_and_read_response("LSUB \"\" \"*\"")?);
    assert!(lsub.contains("* LSUB (\\Sent) \"/\" \"Sent\""), "{lsub}");
    let delimiter = text(session.run_command_and_read_response("LIST \"\" \"\"")?);
    assert!(
        delimiter.contains("* LIST (\\Noselect) \"/\" \"\""),
        "{delimiter}"
    );
    let status = text(
        session
            .run_command_and_read_response("STATUS INBOX (MESSAGES UIDNEXT UNSEEN UIDVALIDITY)")?,
    );
    assert!(
        status.contains("MESSAGES 1 UIDNEXT 2 UNSEEN 1 UIDVALIDITY "),
        "{status}"
    );
    session.examine("INBOX")?;
    // Sequence-number FETCH with ENVELOPE, BODYSTRUCTURE and part sections.
    let fetched = session.fetch(
        "1",
        "(ENVELOPE BODYSTRUCTURE BODY.PEEK[2] BODY.PEEK[HEADER.FIELDS (SUBJECT)])",
    )?;
    let message = fetched.iter().next().ok_or("missing message")?;
    let envelope = message.envelope().ok_or("missing ENVELOPE")?;
    assert_eq!(envelope.subject.as_deref(), Some(b"Desktop".as_slice()));
    assert_eq!(
        envelope.message_id.as_deref(),
        Some(b"<desktop@moonmail.test>".as_slice())
    );
    let from = envelope
        .from
        .as_deref()
        .and_then(<[_]>::first)
        .ok_or("missing From")?;
    assert_eq!(from.name.as_deref(), Some(b"Alice A".as_slice()));
    assert_eq!(from.host.as_deref(), Some(b"moonmail.test".as_slice()));
    assert!(matches!(
        message.bodystructure(),
        Some(imap_proto::BodyStructure::Multipart { .. })
    ));
    assert_eq!(
        message.header(),
        Some(b"Subject: Desktop\r\n\r\n".as_slice())
    );
    let part = imap_proto::SectionPath::Part(vec![2], None);
    assert_eq!(message.section(&part), Some(b"<p>Rich</p>".as_slice()));
    assert_eq!(
        session.search("UNSEEN")?.into_iter().collect::<Vec<_>>(),
        [1]
    );
    // EXAMINE is read-only: a non-PEEK fetch does not set \Seen.
    session.fetch("1", "BODY[TEXT]")?;
    assert_eq!(session.search("UNSEEN")?.len(), 1);
    session.select("INBOX")?;
    session.store("1", "+FLAGS (\\Flagged)")?;
    assert_eq!(session.search("FLAGGED")?.len(), 1);
    session.run_command_and_read_response("UNSELECT")?;
    Ok(())
}

#[test]
fn rejected_recipient_allows_draft_recovery_before_any_delivery() -> Result {
    let fixture = Fixture::new(false, false)?;
    let sender = fixture.peer(0, TlsMode::Implicit)?;
    let recipient = fixture.peer(1, TlsMode::Implicit)?;
    let draft = Draft {
        id: "rejected".into(),
        account: sender.account.email.clone(),
        recipients: format!("{}, absent@example.invalid", recipient.account.email),
        subject: "Correct the address".into(),
        body: "Editable original".into(),
        ..Default::default()
    };
    assert!(sender.send(&fixture, &draft, true).is_err());
    let mut archive = Archive::open(sender.root.path())?;
    let item = archive.outbox()?.pop().ok_or("missing rejected entry")?;
    assert_eq!(item.state, "failed");
    assert!(item.detail.contains("550"));
    let recovered = archive.restore_outbox_draft(item.id, "corrected")?;
    assert_eq!(recovered.body, draft.body);
    let mut session = fixture.session(&recipient)?;
    assert_eq!(session.examine("INBOX")?.exists, 0);
    Ok(())
}

#[test]
fn legacy_accepted_copy_can_be_repaired_once_after_reopening() -> Result {
    let fixture = Fixture::new(false, false)?;
    let sender = fixture.peer(0, TlsMode::Implicit)?;
    let recipient = fixture.peer(1, TlsMode::Implicit)?;
    let draft = Draft {
        id: "legacy".into(),
        account: sender.account.email.clone(),
        recipients: recipient.account.email.clone(),
        subject: "Older accepted message".into(),
        body: "Frozen before the repair".into(),
        ..Default::default()
    };
    let (id, raw) = sender.send(&fixture, &draft, true)?;
    let archive = Archive::open(sender.root.path())?;
    assert_eq!(archive.outbox_item(id)?.sent_copy_state, "server");
    let mut session = fixture.session(&sender)?;
    assert_eq!(session.examine("Sent")?.exists, 0);
    assert_eq!(archive.outbox_pending_count()?, 1);
    archive.request_sent_verification(id)?;
    drop(archive);
    for _ in 0..2 {
        let archive = Archive::open(sender.root.path())?;
        moonmail_network::verify_sent_copy(
            &mut fixture.incoming(&sender)?,
            &write()?,
            &sender.account,
            &archive,
            &FileBlobs::new(sender.root.path()),
            id,
        )?;
        assert_eq!(archive.outbox_item(id)?.sent_copy_state, "verified");
        assert!(archive.retry_outbox(id).is_err());
        assert_eq!(archive.outbox_pending_count()?, 0);
    }
    assert_eq!(session.examine("Sent")?.exists, 1);
    fixture.sync(&recipient)?;
    recipient.observe(&raw, MailboxRole::Inbox)?;
    Ok(())
}

#[test]
fn interrupted_filing_only_observes_remote_state() -> Result {
    let fixture = Fixture::new(false, false)?;
    let sender = fixture.peer(0, TlsMode::Implicit)?;
    let recipient = fixture.peer(1, TlsMode::Implicit)?;
    for server_committed in [false, true] {
        let draft = Draft {
            id: format!("interrupted-{server_committed}"),
            account: sender.account.email.clone(),
            recipients: recipient.account.email.clone(),
            subject: "Interrupted filing".into(),
            body: "Keep the original".into(),
            ..Default::default()
        };
        let (id, raw) = sender.send(&fixture, &draft, true)?;
        let archive = Archive::open(sender.root.path())?;
        archive.request_sent_verification(id)?;
        assert!(archive.claim_sent_copy(id, "Sent")?);
        if server_committed {
            fixture
                .incoming(&sender)?
                .append_sent(&write()?, "Sent", &raw)?;
        }
        drop(archive);
        let archive = Archive::open(sender.root.path())?;
        archive.recover_interrupted_sent_copies()?;
        archive.request_sent_verification(id)?;
        let check = moonmail_network::verify_sent_copy(
            &mut fixture.incoming(&sender)?,
            &write()?,
            &sender.account,
            &archive,
            &FileBlobs::new(sender.root.path()),
            id,
        );
        assert_eq!(check.is_ok(), server_committed);
        assert_eq!(
            archive.outbox_item(id)?.sent_copy_state,
            if server_committed {
                "verified"
            } else {
                "unknown"
            }
        );
        assert!(archive.retry_outbox(id).is_err());
        assert_eq!(
            fixture.session(&sender)?.examine("Sent")?.exists,
            u32::from(server_committed)
        );
    }
    Ok(())
}

#[test]
fn server_managed_sent_round_trip() -> Result {
    round_trip(&Fixture::new(false, true)?, TlsMode::Implicit, true)
}

#[test]
fn trust_authentication_isolation_and_uid_operations() -> Result {
    let fixture = Fixture::new(false, false)?;
    let a = fixture.peer(0, TlsMode::Implicit)?;
    let b = fixture.peer(1, TlsMode::Starttls)?;
    assert!(
        RustImap::connect(&a.account, &secret()).is_err(),
        "untrusted fixture CA accepted"
    );
    let unrelated = Fixture::new(false, false)?;
    assert!(RustImap::connect_with_tls(&a.account, &secret(), &unrelated.imap).is_err());
    let mut bad = secret();
    bad.value = "wrong".into();
    assert!(RustImap::connect_with_tls(&a.account, &bad, &fixture.imap).is_err());
    let smtp = SmtpSubmission {
        account: a.account.clone(),
        secret: secret(),
    };
    assert!(
        smtp.check_connection_with_tls(unrelated.smtp.clone())
            .is_err()
    );
    assert!(
        SmtpSubmission {
            account: a.account.clone(),
            secret: bad
        }
        .check_connection_with_tls(fixture.smtp.clone())
        .is_err()
    );
    assert!(
        smtp.submit_with_tls(
            &write()?,
            fixture.smtp.clone(),
            ACCOUNTS[0],
            &["outside@example.org".into()],
            b"Subject: no relay\r\n\r\nno"
        )
        .is_err()
    );
    let mut alice = fixture.incoming(&a)?;
    let mut bob = fixture.incoming(&b)?;
    assert!(alice.append_sent(&write()?, "Sent", b"Subject: literal\r\n\r\nsynthetic")?);
    let snapshot = alice.snapshot("Sent")?;
    assert_eq!(snapshot.messages.len(), 1);
    let uid = snapshot.messages[0].uid;
    let epoch = snapshot.epoch;
    assert!(bob.snapshot("Sent")?.messages.is_empty());
    alice.flag(&write()?, uid, "flagged", true)?;
    drop(alice);
    let mut alice = fixture.incoming(&a)?;
    let snapshot = alice.snapshot("Sent")?;
    assert_eq!(snapshot.epoch, epoch);
    assert_eq!(snapshot.messages[0].uid, uid);
    assert!(snapshot.messages[0].starred);
    alice.move_message(&write()?, uid, "Archive")?;
    assert!(alice.snapshot("Sent")?.messages.is_empty());
    let moved = alice.snapshot("Archive")?;
    assert_eq!(moved.messages.len(), 1);
    alice.remove_copied_source(&write()?, moved.messages[0].uid)?;
    assert!(alice.snapshot("Archive")?.messages.is_empty());
    assert!(alice.append_sent(&write()?, "Archive", b"Subject: next\r\n\r\nnext")?);
    assert!(alice.snapshot("Archive")?.messages[0].uid > moved.messages[0].uid);
    Ok(())
}

#[test]
fn plaintext_auth_is_rejected_and_examine_cannot_mutate_flags() -> Result {
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpStream,
        time::Duration,
    };
    let fixture = Fixture::new(false, false)?;
    let a = fixture.peer(0, TlsMode::Implicit)?;
    let socket = TcpStream::connect(("127.0.0.1", fixture.endpoints.imap_starttls))?;
    socket.set_read_timeout(Some(Duration::from_secs(2)))?;
    let mut client = imap::Client::new(socket);
    client.read_greeting()?;
    assert!(client.login(ACCOUNTS[0], PASSWORD).is_err());

    let socket = TcpStream::connect(("127.0.0.1", fixture.endpoints.smtp_starttls))?;
    socket.set_read_timeout(Some(Duration::from_secs(2)))?;
    let mut smtp = BufReader::new(socket);
    let mut line = String::new();
    smtp.read_line(&mut line)?;
    assert!(line.starts_with("220 "));
    smtp.get_mut()
        .write_all(b"AUTH PLAIN AGFsaWNlAHBhc3N3b3Jk\r\n")?;
    line.clear();
    smtp.read_line(&mut line)?;
    assert!(line.starts_with("503 "));
    smtp.get_mut()
        .write_all(b"MAIL FROM:<alice@moonmail.test>\r\n")?;
    line.clear();
    smtp.read_line(&mut line)?;
    assert!(line.starts_with("503 "));

    let socket = TcpStream::connect(("127.0.0.1", a.account.imap_port))?;
    socket.set_read_timeout(Some(Duration::from_secs(2)))?;
    let mut client = imap::Client::new(fixture.imap.connect("localhost", socket)?);
    client.read_greeting()?;
    let mut session = client.login(ACCOUNTS[0], PASSWORD).map_err(|(e, _)| e)?;
    session
        .append("INBOX", b"Subject: read-only\r\n\r\nbody")
        .finish()?;
    session.examine("INBOX")?;
    assert!(session.uid_store("1", "+FLAGS (\\Seen)").is_err());
    session.select("INBOX")?;
    // An unsupported item refuses the whole FETCH before BODY[] sets \Seen.
    assert!(session.uid_fetch("1", "(BODY[] BINARY[1])").is_err());
    let messages = session.uid_fetch("1", "(UID FLAGS)")?;
    assert_eq!(messages.len(), 1);
    assert!(
        !messages
            .iter()
            .next()
            .ok_or("missing fetched message")?
            .flags()
            .contains(&imap::types::Flag::Seen)
    );
    assert!(
        session.uid_fetch("999", "BINARY[1]").is_err(),
        "unsupported FETCH must not silently pass on empty results"
    );
    session.logout()?;
    Ok(())
}

#[test]
fn disabled_folder_is_listed_without_selecting_it() -> Result {
    let fixture = Fixture::new(false, false)?;
    let peer = fixture.peer(0, TlsMode::Implicit)?;
    let archive = Archive::open(peer.root.path())?;
    let inbox = archive.mailbox(&peer.account.email, "INBOX")?;
    archive.set_sync_enabled(inbox, false)?;
    fixture.sync(&peer)?;
    let folders = archive.mailboxes()?;
    assert!(
        folders
            .iter()
            .any(|f| f.id == inbox && f.epoch == 0 && !f.sync_enabled)
    );
    assert!(folders.iter().any(|f| f.id != inbox && f.epoch != 0));
    archive.set_sync_enabled(inbox, true)?;
    fixture.sync(&peer)?;
    assert!(
        archive
            .mailboxes()?
            .iter()
            .any(|f| f.id == inbox && f.epoch != 0)
    );
    Ok(())
}

#[test]
fn remote_draft_round_trip_replace_pull_send_and_discard() -> Result {
    let fixture = Fixture::new(false, false)?;
    let a = fixture.peer(0, TlsMode::Implicit)?;
    let b = fixture.peer(0, TlsMode::Implicit)?;
    let mut draft = Draft {
        id: "editable".into(),
        account: a.account.email.clone(),
        body: "unfinished".into(),
        ..Default::default()
    };
    let store = Archive::open(a.root.path())?;
    store.save_draft(&draft)?;
    fixture.sync(&a)?;
    let mut imap = fixture.incoming(&a)?;
    let first = imap.snapshot("Drafts")?;
    assert_eq!(first.messages.len(), 1);
    assert!(first.messages[0].seen);
    let old = first.messages[0].uid;
    let mut observer = fixture.session(&a)?;
    observer.examine("Drafts")?;
    let flags = observer.uid_fetch(old.to_string(), "(UID FLAGS)")?;
    let flags = flags.iter().next().ok_or("missing remote draft")?.flags();
    assert!(flags.contains(&imap::types::Flag::Draft) && flags.contains(&imap::types::Flag::Seen));
    draft.subject = "revised".into();
    draft.bcc = ACCOUNTS[1].into();
    draft.attachments.push(DraftAttachment {
        calendar_reply: false,
        id: "slot".into(),
        name: "sample.bin".into(),
        blob: FileBlobs::attachments(a.root.path()).put(b"test")?,
        bytes: 4,
    });
    store.save_draft(&draft)?;
    fixture.sync(&a)?;
    let next = imap.snapshot("Drafts")?;
    assert_eq!(next.messages.len(), 1);
    assert!(old < next.messages[0].uid);
    fixture.sync(&b)?;
    let other = Archive::open(b.root.path())?;
    let pulled = other.latest_draft()?.ok_or("expected remote draft")?;
    assert_eq!(pulled.subject, "revised");
    assert_eq!(pulled.body.trim(), "unfinished");
    assert_eq!(pulled.bcc, ACCOUNTS[1]);
    assert_eq!(
        FileBlobs::attachments(b.root.path()).get(&pulled.attachments[0].blob)?,
        b"test"
    );
    b.send(&fixture, &pulled, false)?;
    fixture.sync(&b)?;
    assert!(imap.snapshot("Drafts")?.messages.is_empty());
    fixture.sync(&a)?;
    assert_eq!(store.draft_count()?, 0);

    imap.append_draft(
        &write()?,
        "Drafts",
        b"From: sender@example.org\r\nSubject: foreign\r\n\r\nexternal",
    )?;
    fixture.sync(&a)?;
    let foreign = store.latest_draft()?.ok_or("missing external draft")?;
    assert_eq!(foreign.subject, "foreign");
    store.discard_draft(&foreign.id)?;
    fixture.sync(&a)?;
    assert!(imap.snapshot("Drafts")?.messages.is_empty());
    assert_eq!(store.draft_count()?, 0);
    Ok(())
}

#[test]
fn incremental_drafts_keep_untouched_messages() -> Result {
    let fixture = Fixture::new(false, false)?;
    let peer = fixture.peer(0, TlsMode::Implicit)?;
    let mut session = fixture.incoming(&peer)?;
    session.append_draft(&write()?, "Drafts", b"Subject: earlier\r\n\r\none")?;
    fixture.sync(&peer)?;
    let archive = Archive::open(peer.root.path())?;
    let first = archive.latest_draft()?.ok_or("missing original draft")?;
    session.append_draft(&write()?, "Drafts", b"Subject: later\r\n\r\ntwo")?;
    fixture.sync(&peer)?;
    assert_eq!(archive.draft_count()?, 2);
    assert_eq!(
        archive
            .draft(&first.id)?
            .ok_or("original draft retired")?
            .subject,
        "earlier"
    );
    Ok(())
}

#[test]
fn permanent_delete_is_bound_to_folder_epoch_and_confirmed_uids() -> Result {
    use moonmail_store::DeletionTarget;
    let fixture = Fixture::new(false, false)?;
    let a = fixture.peer(0, TlsMode::Implicit)?;
    let mut imap = fixture.incoming(&a)?;
    for role in [MailboxRole::Trash, MailboxRole::Junk] {
        let folder = if role == MailboxRole::Trash {
            "Trash"
        } else {
            "Junk"
        };
        imap.append_sent(&write()?, folder, b"Subject: first\r\n\r\nfirst")?;
        imap.append_sent(&write()?, folder, b"Subject: second\r\n\r\nsecond")?;
        fixture.sync(&a)?;
        let mut store = Archive::open(a.root.path())?;
        let mailbox = store.role_mailbox(&a.account.email, role)?;
        let snapshot = imap.snapshot(folder)?;
        let first = snapshot.messages[0].uid;
        let upper = snapshot.messages[1].uid;
        let mut observer = fixture.session(&a)?;
        observer.select(folder)?;
        observer.uid_store(upper.to_string(), "+FLAGS.SILENT (\\Deleted)")?;
        assert_eq!(
            imap.expunge_uid(&write()?, folder, snapshot.epoch.wrapping_add(1), first)?,
            moonmail_network::ExpungeOutcome::Stale
        );
        assert_eq!(imap.snapshot(folder)?.messages.len(), 2);
        let flags = observer.uid_fetch(first.to_string(), "(UID FLAGS)")?;
        assert!(
            !flags
                .iter()
                .next()
                .ok_or("stale preflight removed UID")?
                .flags()
                .contains(&imap::types::Flag::Deleted)
        );
        let page = store.page(
            &moonmail_core::MailQuery {
                mailbox: Some(mailbox),
                ..Default::default()
            },
            10,
        )?;
        let first_id = page
            .rows
            .iter()
            .find(|row| row.subject == "first")
            .ok_or("first occurrence")?
            .id;
        store.queue_expunge(
            &a.account.email,
            mailbox,
            folder,
            snapshot.epoch,
            role,
            DeletionTarget::Message(first_id, first),
        )?;
        fixture.sync(&a)?;
        assert_eq!(imap.snapshot(folder)?.messages.len(), 1);
        store.queue_expunge(
            &a.account.email,
            mailbox,
            folder,
            snapshot.epoch,
            role,
            DeletionTarget::Through(upper),
        )?;
        imap.append_sent(&write()?, folder, b"Subject: later\r\n\r\nkeep")?;
        fixture.sync(&a)?;
        let remaining = imap.snapshot(folder)?;
        assert_eq!(remaining.messages.len(), 1);
        assert!(remaining.messages[0].uid > upper);
    }
    Ok(())
}

#[test]
fn scan_recovers_append_without_acknowledgement_by_message_id() -> Result {
    let fixture = Fixture::new(false, false)?;
    let peer = fixture.peer(0, TlsMode::Implicit)?;
    let mut archive = Archive::open(peer.root.path())?;
    let draft = Draft {
        id: "interrupted".into(),
        subject: "unfinished".into(),
        account: peer.account.email.clone(),
        ..Default::default()
    };
    archive.save_draft(&draft)?;
    let (_, revision) = archive
        .dirty_draft(&draft.account, 0)?
        .ok_or("missing revision")?;
    let message_id = "synthetic-attempt@moonmail.local";
    assert!(archive.claim_draft_upload(&draft, revision, "Drafts", message_id)?);
    let mut incoming = fixture.incoming(&peer)?;
    incoming.append_draft(
        &write()?,
        "Drafts",
        format!("Message-ID: <{message_id}>\r\nSubject: unfinished\r\n\r\n").as_bytes(),
    )?;
    // The socket worker stopped before writing the APPEND receipt.
    drop(archive);
    fixture.sync(&peer)?;
    let mut archive = Archive::open(peer.root.path())?;
    assert_eq!(archive.unresolved_remote_count()?, 0);
    assert_eq!(archive.draft_count()?, 1);
    assert!(archive.dirty_draft(&draft.account, 0)?.is_none());
    assert_eq!(incoming.snapshot("Drafts")?.messages.len(), 1);
    archive.discard_draft(&draft.id)?;
    fixture.sync(&peer)?;
    assert!(incoming.snapshot("Drafts")?.messages.is_empty());
    Ok(())
}

#[test]
fn condstore_delta_recovers_after_cancellation_and_reconciles_expunge() -> Result {
    let fixture = Fixture::new(false, false)?;
    let peer = fixture.peer(0, TlsMode::Implicit)?;
    let mut remote = fixture.incoming(&peer)?;
    for uid in 1..=3 {
        remote.append_sent(
            &write()?,
            "INBOX",
            format!("Subject: {uid}\r\n\r\nFixture").as_bytes(),
        )?;
    }
    let mut archive = Archive::open(peer.root.path())?;
    let mailbox = archive.mailbox(&peer.account.email, "INBOX")?;
    let stop = std::cell::Cell::new(false);
    let result = synchronize_cancellable(
        &mut remote,
        &peer.account,
        &mut archive,
        &FileBlobs::new(peer.root.path()),
        |s| {
            if s.starts_with("Downloaded") {
                stop.set(true)
            }
        },
        || stop.get(),
    );
    assert!(matches!(
        result,
        Err(moonmail_network::SyncError::Cancelled)
    ));
    assert_eq!(archive.total()?, 1);
    assert_eq!(archive.sync_checkpoint(mailbox)?, None);
    fixture.sync(&peer)?;
    let before = archive
        .sync_checkpoint(mailbox)?
        .ok_or("no initial checkpoint")?;
    fixture.sync(&peer)?;
    assert_eq!(archive.sync_checkpoint(mailbox)?, Some(before));
    remote.select_uid("INBOX", 2)?;
    remote.flag(&write()?, 2, "flagged", true)?;
    remote.remove_copied_source(&write()?, 1)?;
    remote.append_sent(&write()?, "INBOX", b"Subject: 4\r\n\r\nFixture")?;
    fixture.sync(&peer)?;
    let after = archive
        .sync_checkpoint(mailbox)?
        .ok_or("no delta checkpoint")?;
    assert_eq!(after.upper, 4);
    assert!(after.highest_modseq > before.highest_modseq);
    let rows = archive.page(&Default::default(), 10)?.rows;
    assert_eq!(rows.len(), 3);
    assert!(rows.iter().any(|r| r.subject == "2" && r.starred));
    assert!(rows.iter().any(|r| r.subject == "4"));
    assert!(rows.iter().all(|r| r.subject != "1"));
    assert_eq!(archive.total()?, 4);
    Ok(())
}

#[test]
fn live_workers_push_flush_and_pause_independently() -> Result {
    use {
        moonmail_network::{LiveAccount, LiveStatus},
        std::{
            sync::atomic::{AtomicUsize, Ordering},
            time::{Duration, Instant},
        },
    };

    #[track_caller]
    fn until(mut observed: impl FnMut() -> bool) -> Result {
        let caller = std::panic::Location::caller();
        let end = Instant::now() + Duration::from_secs(20);
        while !observed() {
            if Instant::now() >= end {
                return Err(format!("live worker missed fixture deadline at {caller}").into());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        Ok(())
    }

    let fixture = Fixture::new(false, false)?;
    let server = fixture._server.as_ref().ok_or("expected native fixture")?;
    let healthy = fixture.peer(0, TlsMode::Implicit)?;
    let failing = fixture.peer(1, TlsMode::Implicit)?;
    let root = healthy.root.path();
    let mut archive = Archive::open(root)?;
    let tls = fixture.imap.clone();
    let (release_login, gate) = std::sync::mpsc::channel();
    let bad = LiveAccount::start_with(root.into(), failing.account, 15, move |a| {
        gate.recv_timeout(Duration::from_secs(30))
            .map_err(|_| moonmail_network::Error::Invalid("Fixture login gate expired"))?;
        let mut credentials = secret();
        credentials.value = "wrong synthetic password".into();
        RustImap::connect_with_tls(a, &credentials, &tls)
    })?;
    let tls = fixture.imap.clone();
    let connections = Arc::new(AtomicUsize::new(0));
    let count = connections.clone();
    let live = LiveAccount::start_with(root.into(), healthy.account.clone(), 15, move |a| {
        count.fetch_add(1, Ordering::Relaxed);
        RustImap::connect_with_tls(a, &secret(), &tls)
    })?;
    // The healthy account reaches IDLE while its peer is still connecting.
    until(|| {
        for event in live.events() {
            if let LiveStatus::Error { error, .. } = event {
                panic!("healthy fixture worker failed before IDLE: {error}");
            }
        }
        server.idle_counts() == (1, 0)
    })?;
    release_login.send(())?;
    until(|| {
        bad.events()
            .any(|event| matches!(event, LiveStatus::Error { retry: None, .. }))
    })?;
    let raw = b"Subject: push\r\nMessage-ID: <push@moonmail.test>\r\nFrom: sender@moonmail.test\r\nTo: bob@moonmail.test\r\n\r\nfixture body\r\n";
    let mut probe = fixture.incoming(&healthy)?;
    probe.append_sent(&write()?, "INBOX", raw)?;
    until(|| server.idle_counts() == (2, 1))?;
    let id = healthy.observe(raw, MailboxRole::Inbox)?;
    archive.set_flag(id, "flagged", true)?;
    live.flush();
    until(|| server.idle_counts() == (3, 2))?;
    assert!(probe.snapshot("INBOX")?.messages.iter().any(|m| m.starred));
    let uid = probe
        .snapshot("INBOX")?
        .messages
        .first()
        .ok_or("missing remote message")?
        .uid;
    probe.flag(&write()?, uid, "flagged", false)?;
    until(|| server.idle_counts() == (4, 3))?;
    assert!(!archive.detail(id)?.summary.starred);
    archive.queue_moves(
        &[id],
        None,
        moonmail_store::MoveTarget::Role(MailboxRole::Archive),
    )?;
    live.flush();
    until(|| server.idle_counts() == (5, 4))?;
    assert!(probe.snapshot("INBOX")?.messages.is_empty());
    healthy.observe(raw, MailboxRole::Archive)?;
    assert_eq!(connections.load(Ordering::Relaxed), 1);
    live.pause();
    until(|| server.idle_counts() == (5, 5))?;
    until(|| live.events().any(|s| matches!(s, LiveStatus::Paused)))?;
    live.flush();
    std::thread::sleep(Duration::from_millis(350));
    assert_eq!(server.idle_counts(), (5, 5));
    live.sync();
    until(|| server.idle_counts() == (6, 5))?;
    drop(live);
    until(|| server.idle_counts() == (6, 6))?;
    Ok(())
}

#[test]
fn focusing_a_folder_syncs_it_in_manual_mode_without_syncing_other_folders() -> Result {
    use {
        moonmail_core::MailQuery,
        moonmail_network::{LiveAccount, LiveStatus},
        std::time::{Duration, Instant},
    };
    let fixture = Fixture::new(false, true)?;
    let peer = fixture.peer(0, TlsMode::Implicit)?;
    let mut probe = fixture.incoming(&peer)?;
    let archive_raw = b"Subject: Archived folder item\r\nMessage-ID: <cm@moonmail.test>\r\nFrom: sender@moonmail.test\r\nTo: alice@moonmail.test\r\n\r\nFolder body\r\n";
    let inbox_raw = b"Subject: Unsynced inbox\r\nMessage-ID: <in@moonmail.test>\r\nFrom: sender@moonmail.test\r\nTo: alice@moonmail.test\r\n\r\nInbox body\r\n";
    probe.append_sent(&write()?, "Archive", archive_raw)?;
    probe.append_sent(&write()?, "INBOX", inbox_raw)?;

    let archive = Archive::open(peer.root.path())?;
    let inbox_id = archive.mailbox(&peer.account.email, "INBOX")?;
    let archive_id = archive.mailbox(&peer.account.email, "Archive")?;

    let imap = fixture.imap.clone();
    let secret = peer.secret.clone();
    let live = LiveAccount::start_with(
        peer.root.path().to_owned(),
        peer.account.clone(),
        0,
        move |a| RustImap::connect_with_tls(a, &secret, &imap),
    )?;
    fn until(mut ready: impl FnMut() -> Result<bool>) -> Result {
        let end = Instant::now() + Duration::from_secs(10);
        while !ready()? {
            assert!(Instant::now() < end, "timed out waiting for focused sync");
            std::thread::sleep(Duration::from_millis(25));
        }
        Ok(())
    }
    until(|| Ok(live.events().any(|s| matches!(s, LiveStatus::Manual))))?;
    live.focus("Archive");
    until(|| {
        let rows = archive
            .page(
                &MailQuery {
                    mailbox: Some(archive_id),
                    ..Default::default()
                },
                10,
            )?
            .rows;
        Ok(rows.len() == 1)
    })?;
    // Manual-mode folder focus syncs only the selected folder, not the whole account.
    assert!(
        archive
            .page(
                &MailQuery {
                    mailbox: Some(inbox_id),
                    ..Default::default()
                },
                10,
            )?
            .rows
            .is_empty()
    );
    Ok(())
}

#[test]
fn focusing_drafts_in_manual_mode_imports_remote_drafts_for_editing() -> Result {
    use {
        moonmail_network::{LiveAccount, LiveStatus},
        std::time::{Duration, Instant},
    };
    let fixture = Fixture::new(false, true)?;
    let peer = fixture.peer(0, TlsMode::Implicit)?;
    let mut probe = fixture.incoming(&peer)?;
    let draft_raw = b"From: alice@moonmail.test\r\nTo: bob@moonmail.test\r\nSubject: Focused draft\r\nMessage-ID: <focused-draft@moonmail.test>\r\n\r\nDraft body from server\r\n";
    probe.append_draft(&write()?, "Drafts", draft_raw)?;

    let archive = Archive::open(peer.root.path())?;
    let drafts_id = archive.mailbox(&peer.account.email, "Drafts")?;
    archive.mailbox_server_role(drafts_id, Some(MailboxRole::Drafts))?;

    let imap = fixture.imap.clone();
    let secret = peer.secret.clone();
    let live = LiveAccount::start_with(
        peer.root.path().to_owned(),
        peer.account.clone(),
        0,
        move |a| RustImap::connect_with_tls(a, &secret, &imap),
    )?;
    fn until(mut ready: impl FnMut() -> Result<bool>) -> Result {
        let end = Instant::now() + Duration::from_secs(10);
        while !ready()? {
            assert!(Instant::now() < end, "timed out waiting for focused drafts");
            std::thread::sleep(Duration::from_millis(25));
        }
        Ok(())
    }
    until(|| Ok(live.events().any(|s| matches!(s, LiveStatus::Manual))))?;
    live.focus("Drafts");
    until(|| {
        Ok(archive
            .drafts(None, 10)?
            .rows
            .iter()
            .any(|draft| draft.subject == "Focused draft"))
    })?;
    Ok(())
}

/// Another client files or deletes a message after Moonmail queued its own
/// move. Moonmail sends nothing, checks the destination by Message-ID, and
/// records done (already there) or failed (gone), never "remains in INBOX".
#[test]
fn a_move_another_client_made_first_is_recorded_without_sending() -> Result {
    use {moonmail_core::MailQuery, moonmail_network::Presence, moonmail_store::MoveTarget};
    let fixture = Fixture::new(false, false)?;
    let a = fixture.peer(0, TlsMode::Implicit)?;
    let mut setup = fixture.incoming(&a)?;
    for n in 1..=2 {
        let raw = format!(
            "From: peer@example.org\r\nTo: {}\r\nSubject: Other client {n}\r\nMessage-ID: <other-{n}@example.org>\r\n\r\nSynthetic body {n}",
            ACCOUNTS[0]
        );
        assert!(setup.append_sent(&write()?, "INBOX", raw.as_bytes())?);
    }
    assert_eq!(
        setup.find_message_id("INBOX", "other-1@example.org")?,
        Presence::Found
    );
    assert_eq!(
        setup.find_message_id("Archive", "other-1@example.org")?,
        Presence::Missing
    );
    drop(setup);
    fixture.sync(&a)?;

    let mut archive = Archive::open(a.root.path())?;
    let inbox = archive.role_mailbox(ACCOUNTS[0], MailboxRole::Inbox)?;
    let filed = archive.role_mailbox(ACCOUNTS[0], MailboxRole::Archive)?;
    let folder = |mailbox| MailQuery {
        mailbox: Some(mailbox),
        ..Default::default()
    };
    let mut rows = archive.page(&folder(inbox), 10)?.rows;
    rows.sort_by_key(|row| row.subject.clone());
    let ids: Vec<_> = rows.iter().map(|row| row.id).collect();
    assert_eq!(ids.len(), 2);
    archive.queue_moves(&ids, Some(inbox), MoveTarget::Role(MailboxRole::Archive))?;
    drop(archive);

    // The other client: files the first in Archive, deletes the second.
    let mut other = fixture.incoming(&a)?;
    let uids: Vec<_> = other
        .snapshot("INBOX")?
        .messages
        .iter()
        .map(|m| m.uid)
        .collect();
    other.move_message(&write()?, uids[0], "Archive")?;
    other.move_message(&write()?, uids[1], "Trash")?;
    drop(other);
    fixture.sync(&a)?;

    let archive = Archive::open(a.root.path())?;
    let mut operations = archive.move_operations()?;
    operations.sort_by_key(|operation| operation.subject.clone());
    let outcome: Vec<_> = operations
        .iter()
        .map(|operation| {
            (
                operation.state.as_str(),
                operation.detail.split(" (").next().unwrap_or(""),
            )
        })
        .collect();
    assert_eq!(
        outcome,
        [
            ("done", "Already in Archive on the server"),
            ("failed", "No longer in INBOX on the server")
        ]
    );
    assert!(archive.page(&folder(inbox), 10)?.rows.is_empty());
    assert_eq!(archive.page(&folder(filed), 10)?.rows.len(), 1);
    // Exactly the other client's two messages exist on the server: nothing was moved twice.
    let mut check = fixture.incoming(&a)?;
    assert!(check.snapshot("INBOX")?.messages.is_empty());
    assert_eq!(check.snapshot("Archive")?.messages.len(), 1);
    assert_eq!(check.snapshot("Trash")?.messages.len(), 1);
    Ok(())
}

/// A read-only account downloads new mail but sends nothing and changes
/// nothing on the server. Its own changes stay queued and go out once the
/// account is writable again.
#[test]
fn read_only_account_syncs_but_never_changes_the_server() -> Result {
    use {
        moonmail_core::{FolderChange, MailQuery},
        moonmail_network::Error,
        moonmail_store::MoveTarget,
    };
    let fixture = Fixture::new(false, false)?;
    let mut a = fixture.peer(0, TlsMode::Implicit)?;
    let raw = format!(
        "From: peer@example.org\r\nTo: {}\r\nSubject: Read-only\r\nMessage-ID: <read-only@example.org>\r\n\r\nSynthetic body",
        ACCOUNTS[0]
    );
    assert!(
        fixture
            .incoming(&a)?
            .append_sent(&write()?, "INBOX", raw.as_bytes())?
    );
    a.account.read_only = true;
    let server = fixture._server.as_ref().ok_or("expected native fixture")?;
    let setup = server.changes().len();
    let read_only = |result: moonmail_network::Result<_>| matches!(result, Err(Error::ReadOnly));
    // No write permission exists for the account, so no write can be called
    // on its behalf.
    assert!(read_only(a.account.write_access().map(drop)));

    // Even handed another account's permission, the read-only connection
    // refuses every mutation before sending a command.
    let mut incoming = fixture.incoming(&a)?;
    let uid = incoming.snapshot("INBOX")?.messages[0].uid;
    assert!(read_only(
        incoming
            .append_sent(&write()?, "INBOX", b"Subject: x\r\n\r\nx")
            .map(drop)
    ));
    assert!(read_only(incoming.flag(&write()?, uid, "seen", true)));
    assert!(read_only(
        incoming.move_message(&write()?, uid, "Archive").map(drop)
    ));
    assert!(read_only(
        incoming.copy_message(&write()?, uid, "Archive").map(drop)
    ));
    assert!(read_only(
        incoming.remove_copied_source(&write()?, uid).map(drop)
    ));
    assert!(read_only(
        incoming
            .edit_folder(
                &write()?,
                &FolderChange::Create {
                    name: "Made read-only".into()
                }
            )
            .map(drop)
    ));
    drop(incoming);

    // Sync still downloads; queued edits stay local and queued.
    fixture.sync(&a)?;
    let mut archive = Archive::open(a.root.path())?;
    let inbox = archive.role_mailbox(ACCOUNTS[0], MailboxRole::Inbox)?;
    let rows = archive
        .page(
            &MailQuery {
                mailbox: Some(inbox),
                ..Default::default()
            },
            10,
        )?
        .rows;
    assert_eq!(rows.len(), 1);
    archive.set_flag(rows[0].id, "flagged", true)?;
    archive.queue_moves(
        &[rows[0].id],
        Some(inbox),
        MoveTarget::Role(MailboxRole::Archive),
    )?;
    drop(archive);
    fixture.sync(&a)?;
    let archive = Archive::open(a.root.path())?;
    assert_eq!(archive.move_operations()?[0].state, "queued");
    assert_eq!(archive.pending_flags(ACCOUNTS[0])?.len(), 1);
    // The dry-run log says what would have gone to the server.
    let logged = archive.dry_runs(10)?;
    let commands: Vec<_> = logged
        .iter()
        .map(|entry| (entry.kind.as_str(), entry.command.as_str()))
        .collect();
    assert!(commands.contains(&(
        "move",
        format!("UID MOVE {uid} \"Archive\" from INBOX").as_str()
    )));
    assert!(commands.contains(&(
        "flag",
        format!("UID STORE {uid} +FLAGS.SILENT (\\Flagged) in INBOX").as_str()
    )));
    assert!(logged.iter().all(|entry| entry.target == "Read-only"));
    drop(archive);
    let mut session = fixture.session(&a)?;
    session.examine("INBOX")?;
    let fetched = session.uid_fetch(uid.to_string(), "(UID FLAGS)")?;
    let message = fetched.iter().next().ok_or("message left INBOX")?;
    assert!(!message.flags().contains(&imap::types::Flag::Flagged));
    assert_eq!(session.examine("Archive")?.exists, 0);
    session.logout()?;

    // Sending refuses before any connection and leaves the message queued.
    let draft = Draft {
        id: "read-only".into(),
        account: a.account.email.clone(),
        recipients: ACCOUNTS[1].into(),
        subject: "Never sent".into(),
        body: "Synthetic".into(),
        ..Default::default()
    };
    let error = a
        .send(&fixture, &draft, false)
        .err()
        .ok_or("read-only sent")?;
    assert!(matches!(
        error.downcast_ref::<Error>(),
        Some(Error::ReadOnly)
    ));
    let archive = Archive::open(a.root.path())?;
    assert!(archive.outbox()?.iter().all(|item| item.state == "queued"));
    assert!(
        archive
            .dry_runs(10)?
            .iter()
            .any(|entry| entry.kind == "send"
                && entry.target == "Never sent"
                && entry.action == format!("Send to {}", ACCOUNTS[1]))
    );
    drop(archive);

    // Nothing that could change mail reached the server while read-only.
    assert_eq!(server.changes()[setup..], [] as [String; 0]);

    // Writable again: the queued flag and move go out.
    a.account.read_only = false;
    fixture.sync(&a)?;
    let archive = Archive::open(a.root.path())?;
    assert_eq!(archive.move_operations()?[0].state, "done");
    assert!(archive.pending_flags(ACCOUNTS[0])?.is_empty());
    let mut session = fixture.session(&a)?;
    assert_eq!(session.examine("Archive")?.exists, 1);
    let fetched = session.fetch("1", "(FLAGS)")?;
    let message = fetched
        .iter()
        .next()
        .ok_or("message missing from Archive")?;
    assert!(message.flags().contains(&imap::types::Flag::Flagged));
    session.logout()?;
    // The tripwire also sees a body FETCH without PEEK, which marks mail read.
    let mut session = fixture.session(&a)?;
    session.examine("INBOX")?;
    session.fetch("1", "BODY[]")?;
    session.logout()?;
    assert!(
        server
            .changes()
            .last()
            .is_some_and(|change| change.ends_with("FETCH (marks read)"))
    );
    Ok(())
}

/// The background worker the app runs, for a read-only account: it syncs and
/// idles, but the server's tripwire records no command that changes mail,
/// even after local edits and an explicit flush.
#[test]
fn read_only_worker_never_sends_a_change_command() -> Result {
    use {
        moonmail_core::MailQuery,
        moonmail_network::LiveAccount,
        moonmail_store::MoveTarget,
        std::time::{Duration, Instant},
    };
    fn until(mut observed: impl FnMut() -> Result<bool>) -> Result {
        let end = Instant::now() + Duration::from_secs(10);
        while !observed()? {
            if Instant::now() >= end {
                return Err("read-only worker missed fixture deadline".into());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        Ok(())
    }
    let fixture = Fixture::new(false, false)?;
    let server = fixture._server.as_ref().ok_or("expected native fixture")?;
    let mut a = fixture.peer(0, TlsMode::Implicit)?;
    let raw = format!(
        "From: peer@example.org\r\nTo: {}\r\nSubject: Tripwire\r\nMessage-ID: <tripwire@example.org>\r\n\r\nSynthetic body",
        ACCOUNTS[0]
    );
    assert!(
        fixture
            .incoming(&a)?
            .append_sent(&write()?, "INBOX", raw.as_bytes())?
    );
    // The tripwire sees the setup's own APPEND, so silence below means something.
    let setup = server.changes().len();
    assert_eq!(server.changes(), [format!("{} APPEND", ACCOUNTS[0])]);
    a.account.read_only = true;

    let tls = fixture.imap.clone();
    let live = LiveAccount::start_with(
        a.root.path().into(),
        a.account.clone(),
        15,
        move |account| RustImap::connect_with_tls(account, &secret(), &tls),
    )?;
    until(|| Ok(server.idle_counts().0 >= 1))?;
    let mut archive = Archive::open(a.root.path())?;
    let inbox = archive.role_mailbox(ACCOUNTS[0], MailboxRole::Inbox)?;
    let id = archive
        .page(
            &MailQuery {
                mailbox: Some(inbox),
                ..Default::default()
            },
            10,
        )?
        .rows
        .first()
        .ok_or("worker did not sync INBOX")?
        .id;
    archive.set_flag(id, "flagged", true)?;
    archive.set_keywords(&[id], "Prototype", true)?;
    archive.queue_moves(&[id], Some(inbox), MoveTarget::Role(MailboxRole::Archive))?;
    let idles = server.idle_counts().0;
    live.flush();
    // The flushed pass ends in IDLE again instead of spinning on the queue.
    until(|| Ok(server.idle_counts().0 > idles))?;
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        server.idle_counts().0 <= idles + 2,
        "queued changes kept a read-only worker busy"
    );
    let kinds: Vec<_> = archive
        .dry_runs(10)?
        .into_iter()
        .map(|entry| entry.kind)
        .collect();
    for kind in ["flag", "keyword", "move"] {
        assert!(
            kinds.iter().any(|k| k == kind),
            "{kind} not logged: {kinds:?}"
        );
    }
    drop(live);
    assert_eq!(server.changes()[setup..], [] as [String; 0]);
    Ok(())
}
