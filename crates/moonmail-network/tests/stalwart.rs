//! Run with `just test-stalwart`. All server and archive data are disposable.
use {
    moonmail_core::{BlobStore, MailRepository, MailboxRole, MessageId, MimeParser},
    moonmail_mime::StalwartParser,
    moonmail_network::{
        Account, Auth, CredentialStore, JmapAuth, KeychainError, LoginSecret, Provider,
        SecretString, Transport, check_account, jmap::Client, jmap_session_url, prepare_message,
        send_queued_with, sync_accounts_with, transmit_queued,
    },
    moonmail_store::{Archive, Draft, FileBlobs, FolderEdit, MoveTarget},
    rusqlite::{Connection, OpenFlags, params},
    serde_json::Value,
    std::{
        path::Path,
        thread,
        time::{Duration, Instant},
    },
};

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

/// Permission to change the test server, from a writable synthetic account.
#[allow(unused_qualifications)]
fn write() -> moonmail_network::Result<moonmail_network::WriteAccess> {
    moonmail_network::Account::fastmail("writer@example.org")?.write_access()
}
const ALICE: &str = "alice@moonmail.example.org";
const BOB: &str = "bob@moonmail.example.org";

fn peer(session: &str, key: &str, email: &str) -> Result<Client> {
    let token = SecretString::from(std::env::var(key).map_err(|_| "Missing fixture token")?);
    let client = Client::discover(session, token)?.with_write_access(write()?);
    client.check_identity(email)?;
    Ok(client)
}

fn sync(client: &Client, address: &str, archive: &mut Archive, blobs: &FileBlobs) -> Result {
    let deadline = Instant::now() + Duration::from_secs(30);
    client.sync(
        address,
        archive,
        blobs,
        |_| {},
        || Instant::now() >= deadline,
    )?;
    Ok(())
}

fn wait_for_sync(worker: &moonmail_network::LiveAccount, mut passes: usize) -> Result {
    let end = Instant::now() + Duration::from_secs(20);
    while Instant::now() < end {
        for event in worker.events() {
            match event {
                moonmail_network::LiveStatus::Error { error, .. } => return Err(error.into()),
                moonmail_network::LiveStatus::Waiting => {
                    passes -= 1;
                    if passes == 0 {
                        return Ok(());
                    }
                },
                _ => {},
            }
        }
        thread::sleep(Duration::from_millis(20));
    }
    Err("Account worker missed a push-triggered synchronization".into())
}

fn delivered(
    archive: &Archive,
    root: &Path,
    account: &str,
    role: MailboxRole,
    rfc_id: &str,
    body: &str,
) -> Result<(MessageId, String)> {
    let folder = archive.role_mailbox(account, role)?;
    let db = Connection::open_with_flags(
        root.join("archive.sqlite3"),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    let (id, remote, count): (i64, String, i64) = db.query_row(
        "SELECT m.id,e.remote,COUNT(*) FROM messages m JOIN occurrences o ON m.id=o.message_id
         JOIN jmap_emails e ON e.uid=o.uid AND e.account=m.account
         WHERE m.account=?1 AND o.mailbox_id=?2 AND m.rfc_id=?3 HAVING COUNT(*)>0",
        params![account, folder, rfc_id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    assert_eq!(count, 1);
    let id = MessageId(id as u64);
    let bytes = FileBlobs::new(root).get(&archive.message_blob(id)?)?;
    let message = StalwartParser::default().parse(&bytes)?;
    assert_eq!(message.message_id.as_deref(), Some(rfc_id));
    assert_eq!(message.text_body.as_deref().map(str::trim), Some(body));
    Ok((id, remote))
}

fn membership(root: &Path, id: MessageId) -> Result<Vec<String>> {
    let db = Connection::open_with_flags(
        root.join("archive.sqlite3"),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    let mut query=db.prepare("SELECT b.name FROM occurrences o JOIN mailboxes b ON b.id=o.mailbox_id WHERE message_id=?1 ORDER BY b.name")?;
    Ok(query
        .query_map([id.0 as i64], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

#[test]
#[ignore = "requires the two disposable accounts created by scripts/test_stalwart.py"]
fn two_account_round_trip() -> Result {
    let session = std::env::var("MOONMAIL_STALWART_URL")?;
    let url = url::Url::parse(&session)?;
    assert_eq!(url.host_str(), Some("127.0.0.1"));
    let mut a = peer(&session, "MOONMAIL_STALWART_ALICE_TOKEN", ALICE)?;
    let b = peer(&session, "MOONMAIL_STALWART_BOB_TOKEN", BOB)?;
    assert_ne!(a.account_id(), b.account_id());
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let mut archive = Archive::open(root)?;
    let blobs = FileBlobs::new(root);
    sync(&b, BOB, &mut archive, &blobs)?;
    let before = archive.jmap_states(BOB)?.1;
    let worker_session = session.clone();
    let token = SecretString::from(std::env::var("MOONMAIL_STALWART_BOB_TOKEN")?);
    let worker = moonmail_network::LiveAccount::start_jmap_with(
        root.to_owned(),
        BOB.into(),
        60,
        move || Ok(Client::discover(&worker_session, token.clone())?),
    )?;
    // Initial sync and the subscription catch-up both finish before submission.
    wait_for_sync(&worker, 2)?;
    let run = uuid::Uuid::new_v4().to_string();
    let draft = Draft {
        id: run.clone(),
        account: ALICE.into(),
        recipients: BOB.into(),
        subject: format!("Stalwart {run}"),
        body: format!("Moonmail synthetic round trip {run}"),
        ..Default::default()
    };
    let (raw, envelope) = prepare_message(&Account::fastmail(ALICE)?, &draft)?;
    let rfc = StalwartParser::default()
        .parse(&raw)?
        .message_id
        .ok_or("Missing frozen Message-ID")?;
    let outbox =
        archive.queue_with_message_id(&draft, ALICE, &blobs.put(&raw)?, &envelope, Some(&rfc))?;
    archive.prepare_sent_copy(outbox, false)?;
    transmit_queued(&archive, &write()?, ALICE, outbox, &blobs, &mut a)?;
    assert_eq!(archive.outbox_item(outbox)?.state, "sent");
    wait_for_sync(&worker, 1)?;
    drop(worker);
    println!("Recipient push verified after frozen outbox submission");
    drop(archive);
    let mut archive = Archive::open(root)?;
    assert_ne!(archive.jmap_states(BOB)?.1, before);
    let (id, remote) = delivered(&archive, root, BOB, MailboxRole::Inbox, &rfc, &draft.body)?;
    sync(&a, ALICE, &mut archive, &blobs)?;
    let (sent, _) = delivered(&archive, root, ALICE, MailboxRole::Sent, &rfc, &draft.body)?;
    assert_eq!(
        archive.message_blob(sent)?,
        archive.outbox_item(outbox)?.blob,
        "Sent MIME must match the frozen outbox bytes"
    );
    println!("Verified exact Message-ID and synthetic body in Inbox and Sent");

    archive.set_flag(id, "seen", true)?;
    archive.set_flag(id, "flagged", true)?;
    archive.set_keywords(&[id], "project", true)?;
    sync(&b, BOB, &mut archive, &blobs)?;
    // A fresh archive has no optimistic local edits. It observes the server independently.
    let observer = tempfile::tempdir()?;
    let mut witness = Archive::open(observer.path())?;
    let observed_blobs = FileBlobs::new(observer.path());
    sync(&b, BOB, &mut witness, &observed_blobs)?;
    let observed = witness
        .jmap_message(BOB, &remote)?
        .ok_or("Missing observed email")?;
    let flags = witness.detail(observed)?.summary;
    assert!(!flags.unread && flags.starred);
    assert!(
        witness
            .message_keywords(observed)?
            .iter()
            .any(|k| k == "project")
    );
    archive.set_flag(id, "seen", false)?;
    archive.set_flag(id, "flagged", false)?;
    archive.set_keywords(&[id], "project", false)?;
    sync(&b, BOB, &mut archive, &blobs)?;
    sync(&b, BOB, &mut witness, &observed_blobs)?;
    let flags = witness.detail(observed)?.summary;
    assert!(flags.unread && !flags.starred);
    assert!(
        !witness
            .message_keywords(observed)?
            .iter()
            .any(|k| k == "project")
    );

    archive.queue_folder_edit(BOB, FolderEdit::Create("Filed".into()))?;
    sync(&b, BOB, &mut archive, &blobs)?;
    let (_, folder, _) = archive
        .jmap_folder_map(BOB)?
        .into_iter()
        .find(|(_, _, name)| name == "Filed")
        .ok_or("Missing created folder")?;
    archive.queue_folder_edit(
        BOB,
        FolderEdit::Rename {
            id: folder,
            name: "Reviewed".into(),
        },
    )?;
    sync(&b, BOB, &mut archive, &blobs)?;
    let inbox = archive.role_mailbox(BOB, MailboxRole::Inbox)?;
    archive.queue_copies(&[id], Some(inbox), MoveTarget::Folder(folder))?;
    sync(&b, BOB, &mut archive, &blobs)?;
    sync(&b, BOB, &mut witness, &observed_blobs)?;
    assert_eq!(
        membership(observer.path(), observed)?,
        ["Inbox", "Reviewed"]
    );
    archive.queue_moves(&[id], Some(inbox), MoveTarget::Role(MailboxRole::Archive))?;
    sync(&b, BOB, &mut archive, &blobs)?;
    sync(&b, BOB, &mut witness, &observed_blobs)?;
    assert_eq!(
        membership(observer.path(), observed)?,
        ["Archived mail", "Reviewed"]
    );
    archive.queue_moves(&[id], Some(folder), MoveTarget::Role(MailboxRole::Trash))?;
    sync(&b, BOB, &mut archive, &blobs)?;
    archive.queue_folder_edit(BOB, FolderEdit::Delete(folder))?;
    sync(&b, BOB, &mut archive, &blobs)?;
    sync(&b, BOB, &mut witness, &observed_blobs)?;
    delivered(
        &witness,
        observer.path(),
        BOB,
        MailboxRole::Trash,
        &rfc,
        &draft.body,
    )?;
    assert!(
        !witness
            .jmap_folder_map(BOB)?
            .iter()
            .any(|(_, _, n)| n == "Reviewed")
    );
    let trash = archive.role_mailbox(BOB, MailboxRole::Trash)?;
    let trash_name = archive
        .jmap_folder_map(BOB)?
        .into_iter()
        .find(|(_, id, _)| *id == trash)
        .ok_or("Missing Trash")?
        .2;
    let (revision, _) = archive.deletion_bounds(trash, 0, None)?;
    assert_eq!(
        archive.queue_expunge(
            BOB,
            trash,
            &trash_name,
            0,
            MailboxRole::Trash,
            moonmail_store::DeletionTarget::Through(revision)
        )?,
        1
    );
    sync(&b, BOB, &mut archive, &blobs)?;
    sync(&b, BOB, &mut witness, &observed_blobs)?;
    assert_eq!(membership(observer.path(), observed)?, ["Archived mail"]);
    archive.queue_moves(
        &[id],
        Some(archive.role_mailbox(BOB, MailboxRole::Archive)?),
        MoveTarget::Role(MailboxRole::Trash),
    )?;
    sync(&b, BOB, &mut archive, &blobs)?;
    assert!(
        archive
            .queue_expunge(
                BOB,
                trash,
                &trash_name,
                0,
                MailboxRole::Trash,
                moonmail_store::DeletionTarget::Through(revision)
            )
            .is_err()
    );
    let (_, uid) = archive.deletion_bounds(trash, 0, Some(id))?;
    assert_eq!(
        archive.queue_expunge(
            BOB,
            trash,
            &trash_name,
            0,
            MailboxRole::Trash,
            moonmail_store::DeletionTarget::Message(id, uid.ok_or("Missing Trash member")?)
        )?,
        1
    );
    drop(archive);
    let mut archive = Archive::open(root)?;
    sync(&b, BOB, &mut archive, &blobs)?;
    assert_eq!(archive.unresolved_remote_count()?, 0);
    sync(&b, BOB, &mut witness, &observed_blobs)?;
    assert!(membership(observer.path(), observed)?.is_empty());
    println!(
        "Independent archive verified flags, keywords, folder edits, copy, archive, trash and destroy"
    );
    Ok(())
}

/// Registered credentials for the app-level path, without the macOS Keychain.
#[derive(Default)]
struct Memory(std::sync::Mutex<std::collections::HashMap<String, SecretString>>);
impl CredentialStore for Memory {
    type Error = KeychainError;
    type Guard = ();
    fn lock(&self, _: &str) -> std::result::Result<(), KeychainError> {
        Ok(())
    }
    fn load(&self, account: &str) -> std::result::Result<Option<SecretString>, KeychainError> {
        Ok(self.records()?.get(account).cloned())
    }
    fn save(&self, account: &str, secret: &SecretString) -> std::result::Result<(), KeychainError> {
        self.records()?.insert(account.into(), secret.clone());
        Ok(())
    }
    fn delete(&self, account: &str) -> std::result::Result<(), KeychainError> {
        self.records()?.remove(account);
        Ok(())
    }
}
impl Memory {
    fn records(
        &self,
    ) -> std::result::Result<
        std::sync::MutexGuard<'_, std::collections::HashMap<String, SecretString>>,
        KeychainError,
    > {
        self.0
            .lock()
            .map_err(|_| KeychainError::Io(std::io::ErrorKind::Other.into()))
    }
}

/// Register an Other Mail Account the way the account form and `moonmail
/// connect` do: normalize the server, check it, then store secret and account.
fn register(
    root: &Path,
    auth: &Auth<Memory>,
    server: &str,
    email: &str,
    kind: JmapAuth,
    secret: &str,
) -> Result<Account> {
    let mut account = Account::preset(Provider::Other, email)?;
    account.transport = Transport::Jmap;
    account.jmap_url = jmap_session_url(server)?;
    account.jmap_auth = kind;
    account.check_registration(root)?;
    let secret = LoginSecret {
        bearer: kind == JmapAuth::Bearer,
        value: SecretString::from(std::env::var(secret).map_err(|_| "Missing fixture secret")?),
    };
    check_account(&account, &secret)?;
    auth.save_login(&account, secret.value)?;
    account.save(root)?;
    Ok(account)
}

/// The app-level account path against a real server: registration with a bare
/// server address, the connection check, sync of every account, Outbox send
/// through EmailSubmission, and the server-filed Sent copy.
#[test]
#[ignore = "requires the two disposable accounts created by scripts/test_stalwart.py"]
fn app_account_round_trip() -> Result {
    let session = std::env::var("MOONMAIL_STALWART_URL")?;
    let server = url::Url::parse(&session)?;
    assert_eq!(server.host_str(), Some("127.0.0.1"));
    // A bare origin discovers the session through /.well-known/jmap.
    let origin = server.origin().ascii_serialization();
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let auth = Auth::new(Memory::default());
    // A wrong password fails the check and registers nothing.
    let mut wrong = Account::preset(Provider::Other, ALICE)?;
    wrong.transport = Transport::Jmap;
    wrong.jmap_url = jmap_session_url(&origin)?;
    wrong.jmap_auth = JmapAuth::Basic;
    let rejected = LoginSecret {
        bearer: false,
        value: "not-the-password".into(),
    };
    assert!(check_account(&wrong, &rejected).is_err());
    assert!(Account::load_all(root)?.is_empty());

    let alice = register(
        root,
        &auth,
        &origin,
        ALICE,
        JmapAuth::Basic,
        "MOONMAIL_STALWART_ALICE_PASSWORD",
    )?;
    let bob = register(
        root,
        &auth,
        &session,
        BOB,
        JmapAuth::Bearer,
        "MOONMAIL_STALWART_BOB_TOKEN",
    )?;
    assert_eq!(Account::load_all(root)?.len(), 2);
    let deadline = Instant::now() + Duration::from_secs(60);
    sync_accounts_with(root, &auth, |_| {}, || Instant::now() >= deadline)?;

    let run = uuid::Uuid::new_v4().to_string();
    let draft = Draft {
        id: run.clone(),
        account: ALICE.into(),
        recipients: BOB.into(),
        subject: format!("App JMAP {run}"),
        body: format!("Moonmail synthetic app round trip {run}"),
        ..Default::default()
    };
    let blobs = FileBlobs::new(root);
    let (raw, envelope) = prepare_message(&alice, &draft)?;
    let rfc = StalwartParser::default()
        .parse(&raw)?
        .message_id
        .ok_or("Missing frozen Message-ID")?;
    let outbox = Archive::open(root)?.queue_with_message_id(
        &draft,
        ALICE,
        &blobs.put(&raw)?,
        &envelope,
        Some(&rfc),
    )?;
    send_queued_with(root, outbox, &auth)?;
    let archive = Archive::open(root)?;
    assert_eq!(archive.outbox_item(outbox)?.state, "sent");
    drop(archive);

    let deadline = Instant::now() + Duration::from_secs(60);
    sync_accounts_with(root, &auth, |_| {}, || Instant::now() >= deadline)?;
    let archive = Archive::open(root)?;
    let (id, remote) = delivered(&archive, root, BOB, MailboxRole::Inbox, &rfc, &draft.body)?;
    let (sent, _) = delivered(&archive, root, ALICE, MailboxRole::Sent, &rfc, &draft.body)?;
    assert_eq!(
        archive.message_blob(sent)?,
        archive.outbox_item(outbox)?.blob,
        "Sent MIME must match the frozen outbox bytes"
    );
    assert!(
        archive.pending_sent_copies(ALICE)?.is_empty(),
        "JMAP Sent copies are filed by the server"
    );
    println!("App path verified: registration, check, sync, send and Sent for two JMAP accounts");

    // Queued flag, keyword, folder and move edits flush through the same sync.
    let mut archive = archive;
    archive.set_flag(id, "flagged", true)?;
    archive.set_keywords(&[id], "project", true)?;
    archive.queue_folder_edit(BOB, FolderEdit::Create("App filed".into()))?;
    drop(archive);
    let sync_all = || {
        let deadline = Instant::now() + Duration::from_secs(60);
        sync_accounts_with(root, &auth, |_| {}, || Instant::now() >= deadline)
    };
    sync_all()?;
    let mut archive = Archive::open(root)?;
    let (_, folder, _) = archive
        .jmap_folder_map(BOB)?
        .into_iter()
        .find(|(_, _, name)| name == "App filed")
        .ok_or("Missing created folder")?;
    let inbox = archive.role_mailbox(BOB, MailboxRole::Inbox)?;
    archive.queue_moves(&[id], Some(inbox), MoveTarget::Folder(folder))?;
    drop(archive);
    sync_all()?;
    // An independent archive, connected the way the app connects, observes the server.
    let observer = tempfile::tempdir()?;
    let mut witness = Archive::open(observer.path())?;
    let deadline = Instant::now() + Duration::from_secs(30);
    Client::connect(&bob, &auth.credentials_for(&bob)?)?.sync(
        BOB,
        &mut witness,
        &FileBlobs::new(observer.path()),
        |_| {},
        || Instant::now() >= deadline,
    )?;
    let observed = witness
        .jmap_message(BOB, &remote)?
        .ok_or("Missing observed email")?;
    assert!(witness.detail(observed)?.summary.starred);
    assert!(
        witness
            .message_keywords(observed)?
            .iter()
            .any(|k| k == "project")
    );
    assert_eq!(membership(observer.path(), observed)?, ["App filed"]);
    println!("App sync flushed flag, keyword, folder creation and move edits");
    Ok(())
}

/// Run with just bench-jmap. All fixture creation and verification are untimed.
#[test]
#[ignore = "requires an empty loopback Stalwart fixture"]
fn sync_performance() -> Result {
    use {
        moonmail_network::ExposeSecret,
        serde_json::{Map, json},
    };
    const COUNT: usize = 96;
    const RUNS: usize = 5;
    let session = std::env::var("MOONMAIL_STALWART_URL")?;
    assert_eq!(url::Url::parse(&session)?.host_str(), Some("127.0.0.1"));
    let token = SecretString::from(std::env::var("MOONMAIL_STALWART_BOB_TOKEN")?);
    let http = reqwest::blocking::Client::new();
    let info: Value = http
        .get(&session)
        .bearer_auth(token.expose_secret())
        .send()?
        .error_for_status()?
        .json()?;
    let api = url::Url::parse(&session)?.join(info["apiUrl"].as_str().ok_or("Missing API URL")?)?;
    assert_eq!(api.origin(), url::Url::parse(&session)?.origin());
    let client = peer(&session, "MOONMAIL_STALWART_BOB_TOKEN", BOB)?;
    let call = |name: &str, mut args: Value| -> Result<Value> {
        args["accountId"] = json!(client.account_id());
        let reply: Value = http
            .post(api.clone())
            .bearer_auth(token.expose_secret())
            .json(&json!({
                "using":["urn:ietf:params:jmap:core","urn:ietf:params:jmap:mail"],
                "methodCalls":[[name,args,"a"]]
            }))
            .send()?
            .error_for_status()?
            .json()?;
        assert_eq!(reply["methodResponses"][0][0], name);
        Ok(reply["methodResponses"][0][1].clone())
    };
    let folders = call("Mailbox/get", json!({}))?;
    let inbox = folders["list"]
        .as_array()
        .ok_or("Missing folders")?
        .iter()
        .find(|f| f["role"] == "inbox")
        .and_then(|f| f["id"].as_str())
        .ok_or("Missing inbox")?;
    let mut create = Map::new();
    for n in 0..COUNT {
        create.insert(
            n.to_string(),
            json!({
                "mailboxIds":{inbox:true}, "subject":format!("Synthetic {n}"),
                "from":[{"email":ALICE}],"to":[{"email":BOB}],
                "textBody":[{"partId":"1","type":"text/plain"}],
                "bodyValues":{"1":{"value":format!("Fixture message {n}")}}
            }),
        );
    }
    let created = call("Email/set", json!({"create":create}))?;
    let remote = created["created"]
        .as_object()
        .ok_or("No created messages")?
        .values()
        .map(|v| v["id"].as_str().ok_or("Missing created ID"))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    assert_eq!(remote.len(), COUNT);
    let mut cold = Vec::new();
    let mut delta = Vec::new();
    let mut write = Vec::new();
    let mut idle = Vec::new();
    for run in 0..RUNS {
        let root = tempfile::tempdir()?;
        let witness_root = tempfile::tempdir()?;
        let blobs = FileBlobs::new(root.path());
        let witness_blobs = FileBlobs::new(witness_root.path());
        let mut db = Archive::open(root.path())?;
        let mut witness = Archive::open(witness_root.path())?;
        let start = Instant::now();
        sync(&client, BOB, &mut db, &blobs)?;
        cold.push(start.elapsed());
        assert_eq!(db.total()?, COUNT as u64);
        sync(&client, BOB, &mut witness, &witness_blobs)?;
        let ids = remote
            .iter()
            .map(|key| {
                db.jmap_message(BOB, key)?
                    .ok_or(moonmail_store::Error::Invalid("Missing fixture"))
            })
            .collect::<moonmail_store::Result<Vec<_>>>()?;
        let enabled = run % 2 == 0;
        db.set_flags(&ids, "flagged", enabled)?;
        let start = Instant::now();
        sync(&client, BOB, &mut db, &blobs)?;
        write.push(start.elapsed());
        assert!(db.pending_flags(BOB)?.is_empty());
        let start = Instant::now();
        sync(&client, BOB, &mut witness, &witness_blobs)?;
        delta.push(start.elapsed());
        for key in &remote {
            let id = witness
                .jmap_message(BOB, key)?
                .ok_or("Missing witness record")?;
            assert_eq!(witness.detail(id)?.summary.starred, enabled);
        }
        let start = Instant::now();
        for _ in 0..20 {
            sync(&client, BOB, &mut db, &blobs)?;
        }
        idle.push(start.elapsed() / 20);
    }
    for (name, mut samples) in [
        ("cold", cold),
        ("write", write),
        ("delta", delta),
        ("idle", idle),
    ] {
        samples.sort();
        println!(
            "{name}: {:.2} ms median ({COUNT} messages, {RUNS} runs)",
            samples[RUNS / 2].as_secs_f64() * 1000.0
        );
    }
    Ok(())
}
