//! Scripted HTTP fixture. A malformed request should fail the fixture at its assertion site.
#![allow(clippy::unwrap_used)]

use {
    moonmail_core::{BlobStore, MailboxRole},
    moonmail_network::{
        SecretString, Submission, SubmissionFailure,
        jmap::{Client, Credential, JmapError},
    },
    moonmail_store::{Archive, FileBlobs},
    serde_json::{Value, json},
    std::{
        io::{BufRead, BufReader, Read, Write},
        net::{TcpListener, TcpStream},
        thread,
        time::Duration,
    },
};

const MIME:&[u8]=b"From: a@example.test\r\nTo: b@example.test\r\nSubject: Synthetic JMAP\r\nMessage-ID: <jmap@example.test>\r\n\r\nTest body\r\n";
const ACCOUNT: &str = "a@example.test";
type Result = std::result::Result<(), Box<dyn std::error::Error>>;

/// Permission to change the test server, from a writable synthetic account.
#[allow(unused_qualifications)]
fn write() -> moonmail_network::Result<moonmail_network::WriteAccess> {
    moonmail_network::Account::fastmail("writer@example.org")?.write_access()
}
struct Request {
    path: String,
    body: Vec<u8>,
}
impl Request {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap()
    }
}
struct Reply(u16, Vec<u8>);
fn json(v: Value) -> Reply {
    Reply(200, v.to_string().into_bytes())
}
fn server(
    count: usize,
    serve: impl FnMut(usize, &str, Request) -> Reply + Send + 'static,
) -> (String, thread::JoinHandle<()>) {
    server_expecting("Bearer fixture", count, serve)
}
fn server_expecting(
    authorization: &'static str,
    count: usize,
    mut serve: impl FnMut(usize, &str, Request) -> Reply + Send + 'static,
) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let url = format!("{base}/session");
    let thread = thread::spawn(move || {
        for n in 0..count {
            let (stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(4)))
                .unwrap();
            respond(stream, authorization, |r| serve(n, &base, r));
        }
    });
    (url, thread)
}
fn respond(mut stream: TcpStream, authorization: &str, serve: impl FnOnce(Request) -> Reply) {
    let mut input = BufReader::new(&stream);
    let mut line = String::new();
    input.read_line(&mut line).unwrap();
    let path = line.split_whitespace().nth(1).unwrap().to_owned();
    let mut len = 0;
    let mut auth = false;
    loop {
        line.clear();
        input.read_line(&mut line).unwrap();
        if line == "\r\n" {
            break;
        }
        let (k, v) = line.split_once(':').unwrap();
        if k.eq_ignore_ascii_case("content-length") {
            len = v.trim().parse().unwrap();
        }
        if k.eq_ignore_ascii_case("authorization") {
            auth = v.trim() == authorization;
        }
    }
    assert!(auth);
    let mut body = vec![0; len];
    input.read_exact(&mut body).unwrap();
    let Reply(code, bytes) = serve(Request { path, body });
    if (300..400).contains(&code) {
        let location = std::str::from_utf8(&bytes).unwrap();
        write!(stream,"HTTP/1.1 {code} Redirect\r\nLocation: {location}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n").unwrap();
        return;
    }
    write!(
        stream,
        "HTTP/1.1 {code} Response\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
        bytes.len()
    )
    .unwrap();
    stream.write_all(&bytes).unwrap();
}
const MAIL_CAPABILITY: &str = "urn:ietf:params:jmap:mail";
const SUBMISSION: &str = "urn:ietf:params:jmap:submission";
fn session_with(base: &str, granted: &[&str]) -> Reply {
    let capabilities = granted
        .iter()
        .map(|c| (c.to_string(), json!({})))
        .collect::<serde_json::Map<_, _>>();
    let mut session = json!({
        "apiUrl":format!("{base}/api"),"downloadUrl":format!("{base}/download/{{accountId}}/{{blobId}}/{{name}}"),
        "uploadUrl":format!("{base}/upload/{{accountId}}"),"eventSourceUrl":format!("{base}/events?types={{types}}&closeafter={{closeafter}}"),
        "primaryAccounts":{"urn:ietf:params:jmap:mail":"account"},
        "accounts":{"account":{"name":ACCOUNT,"isPersonal":true,"isReadOnly":false,"accountCapabilities":capabilities}},
        "capabilities":{"urn:ietf:params:jmap:core":{"maxObjectsInGet":2,"maxObjectsInSet":2,"maxConcurrentRequests":2}}
    });
    for capability in granted {
        session["capabilities"][*capability] = json!({});
    }
    json(session)
}
fn session(base: &str) -> Reply {
    session_with(base, &[MAIL_CAPABILITY, SUBMISSION])
}
fn response(call: &Value, mut data: Value) -> Value {
    assert_eq!(call[1]["accountId"], "account");
    data["accountId"] = json!("account");
    json!([call[0], data, call[2]])
}
fn method(request: &Request, name: &str, data: Value) -> Reply {
    assert_eq!(request.path, "/api");
    let call = &request.json()["methodCalls"][0];
    assert_eq!(call[0], name);
    json(json!({"methodResponses":[response(call,data)]}))
}
fn email(folder: &str) -> Value {
    json!({"id":"message","blobId":"blob","size":MIME.len(),"receivedAt":"2025-01-01T00:00:00Z","keywords":{"project":true},"mailboxIds":{folder:true}})
}
fn folders() -> Value {
    json!({"state":"f","list":[{"id":"in","name":"Inbox","role":"inbox"},{"id":"sent","name":"Sent","role":"sent"},{"id":"drafts","name":"Drafts","role":"drafts"}]})
}
fn page(request: &Request, position: usize, ids: &[&str], records: Vec<Value>) -> Reply {
    let body = request.json();
    let calls = body["methodCalls"].as_array().unwrap();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0][0], "Email/query");
    assert_eq!(calls[0][1]["position"], position);
    assert_eq!(calls[1][0], "Email/get");
    assert_eq!(
        calls[1][1]["#ids"],
        json!({"resultOf":calls[0][2],"name":"Email/query","path":"/ids"})
    );
    json(json!({"methodResponses":[
        response(&calls[0],json!({"queryState":"q","position":position,"ids":ids})),
        response(&calls[1],json!({"list":records,"notFound":[]}))
    ]}))
}
fn delta(
    request: &Request,
    old: &str,
    new: &str,
    updated: Vec<Value>,
    destroyed: Vec<&str>,
) -> Reply {
    let calls = &request.json()["methodCalls"];
    assert_eq!(calls[1][1]["sinceState"], old);
    assert_eq!(calls[3][1]["#ids"]["resultOf"], calls[1][2]);
    let changes = |from: &str, to: &str| json!({"oldState":from,"newState":to,"created":[],"updated":[],"destroyed":[],"hasMoreChanges":false});
    let mut messages = changes(old, new);
    messages["updated"] = json!(updated.iter().map(|v| &v["id"]).collect::<Vec<_>>());
    messages["destroyed"] = json!(destroyed);
    json(
        json!({"methodResponses":[response(&calls[0],changes("f","f")),response(&calls[1],messages),response(&calls[2],json!({"list":[],"notFound":[]})),response(&calls[3],json!({"list":updated,"notFound":[]}))]}),
    )
}
#[test]
fn initial_incremental_and_destroy_survive_reopen() -> Result {
    let (url, worker) = server(10, |n, base, r| match n {
        0 => session(base),
        1 => method(&r, "Mailbox/get", folders()),
        2 => method(&r, "Email/get", json!({"state":"s1","list":[]})),
        3 => page(&r, 0, &["message"], vec![email("in")]),
        4 => {
            assert_eq!(r.path, "/download/account/blob/message.eml");
            Reply(200, MIME.into())
        },
        5 => page(&r, 1, &[], vec![]),
        6 => delta(&r, "s1", "s1", vec![], vec![]),
        7 => {
            assert_eq!(
                r.json()["methodCalls"][0][1]["update"]["message"]["keywords/$seen"],
                true
            );
            method(&r, "Email/set", json!({"updated":{"message":null}}))
        },
        8 => delta(&r, "s1", "s2", vec![email("sent")], vec![]),
        _ => delta(&r, "s2", "s3", vec![], vec!["message"]),
    });
    let client = Client::discover(&url, "fixture".into())?.with_write_access(write()?);
    let dir = tempfile::tempdir()?;
    let blobs = FileBlobs::new(dir.path());
    let mut archive = Archive::open(dir.path())?;
    client.sync(ACCOUNT, &mut archive, &blobs, |_| {}, || false)?;
    let id = archive.jmap_message(ACCOUNT, "message")?.unwrap();
    assert_eq!(blobs.get(&archive.message_blob(id)?)?, MIME);
    archive.set_flag(id, "seen", true)?;
    drop(archive);
    let mut archive = Archive::open(dir.path())?;
    client.sync(ACCOUNT, &mut archive, &blobs, |_| {}, || false)?;
    let db = rusqlite::Connection::open(dir.path().join("archive.sqlite3"))?;
    let folder: i64 = db.query_row("SELECT mailbox_id FROM occurrences", [], |r| r.get(0))?;
    assert_eq!(folder, archive.role_mailbox(ACCOUNT, MailboxRole::Sent)?);
    client.sync(ACCOUNT, &mut archive, &blobs, |_| {}, || false)?;
    assert_eq!(
        db.query_row("SELECT count(*) FROM occurrences", [], |r| r
            .get::<_, i64>(0))?,
        0
    );
    assert_eq!(archive.jmap_states(ACCOUNT)?.1.as_deref(), Some("s3"));
    worker.join().unwrap();
    Ok(())
}
#[test]
fn submission_preserves_bytes_envelope_and_ambiguous_outcomes() -> Result {
    for uncertain in [false, true] {
        let (url, worker) = server(6, move |n, base, r| match n {
            0 => session(base),
            1 => method(
                &r,
                "Identity/get",
                json!({"list":[{"id":"identity","email":ACCOUNT}]}),
            ),
            2 => method(&r, "Mailbox/get", folders()),
            3 => {
                assert_eq!(r.path, "/upload/account");
                assert_eq!(r.body, MIME);
                json(json!({"accountId":"account","blobId":"upload","size":MIME.len()}))
            },
            4 => {
                assert_eq!(
                    r.json()["methodCalls"][0][1]["emails"]["message"]["blobId"],
                    "upload"
                );
                method(
                    &r,
                    "Email/import",
                    json!({"created":{"message":{"id":"draft"}}}),
                )
            },
            _ => {
                let call = &r.json()["methodCalls"][0];
                assert_eq!(
                    call[1]["create"]["send"]["envelope"]["rcptTo"][0]["email"],
                    "hidden@example.test"
                );
                assert_eq!(
                    call[1]["onSuccessUpdateEmail"]["#send"]["mailboxIds/sent"],
                    true
                );
                if uncertain {
                    Reply(200, b"{".into())
                } else {
                    method(
                        &r,
                        "EmailSubmission/set",
                        json!({"created":{"send":{"id":"submission"}}}),
                    )
                }
            },
        });
        let mut client = Client::discover(&url, "fixture".into())?.with_write_access(write()?);
        let outcome = client.submit(&write()?, ACCOUNT, &["hidden@example.test".into()], MIME);
        if uncertain {
            assert_eq!(
                Client::failure(&outcome.unwrap_err()),
                SubmissionFailure::Unknown
            );
        } else {
            outcome?;
        }
        worker.join().unwrap();
    }
    Ok(())
}
#[test]
fn token_expiry_and_failed_writes_are_visible() -> Result {
    let (url, w) = server(1, |_, _, _| Reply(401, vec![]));
    assert!(matches!(
        Client::discover(&url, SecretString::from("fixture")),
        Err(JmapError::Unauthorized)
    ));
    w.join().unwrap();
    let (url, w) = server(3, |n, base, r| match n {
        0 => session(base),
        1 => {
            assert!(
                r.json()["methodCalls"][0][1]["update"]["m"]
                    .get("keywords/a~1b~0")
                    .is_some()
            );
            method(
                &r,
                "Email/set",
                json!({"notUpdated":{"m":{"type":"forbidden"}}}),
            )
        },
        _ => {
            assert!(
                r.path
                    .starts_with("/events?types=Mailbox,Email&closeafter=state")
            );
            Reply(200, b"event: state\n\n".into())
        },
    });
    let client = Client::discover(&url, "fixture".into())?.with_write_access(write()?);
    assert!(matches!(
        client.keyword(&write()?, "m", "a/b~", false),
        Err(JmapError::Rejected)
    ));
    let mut s = String::new();
    client.events()?.read_to_string(&mut s)?;
    assert!(s.starts_with("event: state"));
    w.join().unwrap();
    Ok(())
}

#[test]
fn missing_blob_leaves_checkpoint_replayable() -> Result {
    let (url, worker) = server(5, |n, base, r| match n {
        0 => session(base),
        1 => method(&r, "Mailbox/get", folders()),
        2 => method(&r, "Email/get", json!({"state":"initial"})),
        3 => page(&r, 0, &["message"], vec![email("in")]),
        _ => Reply(200, b"truncated".into()),
    });
    let dir = tempfile::tempdir()?;
    let mut archive = Archive::open(dir.path())?;
    let client = Client::discover(&url, "fixture".into())?.with_write_access(write()?);
    assert!(
        client
            .sync(
                ACCOUNT,
                &mut archive,
                &FileBlobs::new(dir.path()),
                |_| {},
                || false
            )
            .is_err()
    );
    drop(archive);
    assert!(Archive::open(dir.path())?.jmap_states(ACCOUNT)?.1.is_none());
    worker.join().unwrap();
    Ok(())
}

#[test]
fn mailbox_and_membership_edits_validate_acknowledgements() -> Result {
    let (url, worker) = server(8, |n, base, r| match n {
        0 => Reply(404, vec![]),
        1 => {
            assert_eq!(r.path, "/.well-known/jmap");
            session(base)
        },
        2 => {
            assert_eq!(
                r.json()["methodCalls"][0][1]["create"]["new"]["parentId"],
                "p"
            );
            method(
                &r,
                "Mailbox/set",
                json!({"created":{"new":{"id":"folder"}}}),
            )
        },
        3 => {
            assert_eq!(
                r.json()["methodCalls"][0][1]["update"]["folder"]["name"],
                "Later"
            );
            method(&r, "Mailbox/set", json!({"updated":{"folder":null}}))
        },
        4 => {
            assert_eq!(
                r.json()["methodCalls"][0][1]["update"]["message"],
                json!({"mailboxIds/folder":true,"mailboxIds/in":null})
            );
            method(&r, "Email/set", json!({"updated":{"message":null}}))
        },
        5 => {
            assert_eq!(r.json()["methodCalls"][0][1]["destroy"], json!(["message"]));
            method(&r, "Email/set", json!({"destroyed":["message"]}))
        },
        6 => method(&r, "Mailbox/set", json!({"destroyed":["folder"]})),
        _ => method(&r, "Email/set", json!({"updated":{"other":null}})),
    });
    let client = Client::discover(&url, "fixture".into())?.with_write_access(write()?);
    let id = client.create_mailbox(&write()?, "New", Some("p"))?;
    client.rename_mailbox(&write()?, &id, "Later", None)?;
    client.transfer(&write()?, "message", Some("in"), &id)?;
    client.destroy_email(&write()?, "message")?;
    client.delete_mailbox(&write()?, &id)?;
    assert!(matches!(
        client.keyword(&write()?, "message", "$flagged", true),
        Err(JmapError::Protocol)
    ));
    worker.join().unwrap();
    Ok(())
}

#[test]
fn upgrade_keeps_existing_archive_and_transport() -> Result {
    use moonmail_network::{Account, Transport};
    let dir = tempfile::tempdir()?;
    let original = Account::fastmail(ACCOUNT)?;
    let mut legacy = serde_json::to_value(original)?;
    legacy.as_object_mut().unwrap().remove("transport");
    std::fs::write(
        dir.path().join("account.json"),
        serde_json::to_vec(&legacy)?,
    )?;
    assert_eq!(
        Account::load(dir.path())?.unwrap().transport,
        Transport::Imap
    );
    let archive = Archive::open(dir.path())?;
    let mailbox = archive.mailbox(ACCOUNT, "Old mailbox")?;
    drop(archive);
    let db = rusqlite::Connection::open(dir.path().join("archive.sqlite3"))?;
    db.execute_batch("DROP TRIGGER jmap_deletion_arrival; DROP TABLE jmap_accounts; DROP TABLE jmap_emails; DROP TABLE jmap_folders; PRAGMA user_version=23;")?;
    let archive = Archive::open(dir.path())?;
    assert_eq!(archive.mailbox(ACCOUNT, "Old mailbox")?, mailbox);
    archive.bind_jmap(ACCOUNT, "a")?;
    assert_eq!(archive.jmap_states(ACCOUNT)?, (None, None));
    assert!(archive.bind_jmap(ACCOUNT, "b").is_err());
    Ok(())
}

#[test]
fn expired_state_recovers_with_new_baseline() -> Result {
    let (url, worker) = server(6, |n, base, r| match n {
        0 => session(base),
        1 => {
            json(json!({"methodResponses":[["error",{"type":"cannotCalculateChanges"},"folders"]]}))
        },
        2 => method(&r, "Mailbox/get", folders()),
        3 => method(&r, "Email/get", json!({"state":"recovered"})),
        4 => page(&r, 0, &[], vec![]),
        _ => delta(&r, "recovered", "recovered", vec![], vec![]),
    });
    let dir = tempfile::tempdir()?;
    let mut archive = Archive::open(dir.path())?;
    archive.bind_jmap(ACCOUNT, "account")?;
    archive.jmap_folders(ACCOUNT, &[], "expired-folders")?;
    archive.checkpoint_jmap(ACCOUNT, "expired-mail", None, &[], false)?;
    let client = Client::discover(&url, "fixture".into())?.with_write_access(write()?);
    client.sync(
        ACCOUNT,
        &mut archive,
        &FileBlobs::new(dir.path()),
        |_| {},
        || false,
    )?;
    assert_eq!(
        archive.jmap_states(ACCOUNT)?.1.as_deref(),
        Some("recovered")
    );
    worker.join().unwrap();
    Ok(())
}

#[test]
fn flag_batches_preserve_concurrent_edits_and_partial_rejections() -> Result {
    use {
        moonmail_mime::StalwartParser,
        moonmail_store::{IncomingMessage, JmapFolder},
    };
    let dir = tempfile::tempdir()?;
    let root = dir.path().to_owned();
    let blobs = FileBlobs::new(&root);
    let mut archive = Archive::open(&root)?;
    archive.bind_jmap(ACCOUNT, "account")?;
    archive.jmap_folders(
        ACCOUNT,
        &[JmapFolder {
            remote: "in".into(),
            path: "Inbox".into(),
            role: Some(MailboxRole::Inbox),
        }],
        "f",
    )?;
    archive.checkpoint_jmap(ACCOUNT, "s", None, &[], false)?;
    let mailbox = archive.role_mailbox(ACCOUNT, MailboxRole::Inbox)?;
    let mut ids = Vec::new();
    for remote in ["one", "two", "three", "four"] {
        let uid = archive.jmap_uid(ACCOUNT, remote)?;
        ids.push(archive.ingest(
            &StalwartParser::default(),
            &blobs,
            IncomingMessage {
                account: ACCOUNT,
                mailbox,
                origin: &format!("jmap:{remote}"),
                epoch: 0,
                uid: Some(uid),
                seen: false,
                starred: false,
                received_at: 1,
                raw: MIME,
            },
        )?);
    }
    archive.set_flags(&ids, "seen", true)?;
    let revised = ids[0];
    let (url, worker) = server(5, move |n, base, r| match n {
        0 => session(base),
        1 => {
            assert_eq!(
                r.json()["methodCalls"][0][1]["update"],
                json!({"one":{"keywords/$seen":true},"two":{"keywords/$seen":true}})
            );
            Archive::open(&root)
                .unwrap()
                .set_flag(revised, "seen", false)
                .unwrap();
            method(&r, "Email/set", json!({"updated":{"one":null,"two":null}}))
        },
        2 => {
            assert_eq!(
                r.json()["methodCalls"][0][1]["update"],
                json!({"three":{"keywords/$seen":true},"four":{"keywords/$seen":true}})
            );
            method(
                &r,
                "Email/set",
                json!({"notUpdated":{"three":{"type":"notFound"},"four":{"type":"forbidden"}}}),
            )
        },
        3 => {
            assert_eq!(
                r.json()["methodCalls"][0][1]["update"],
                json!({"one":{"keywords/$seen":null},"four":{"keywords/$seen":true}})
            );
            method(&r, "Email/set", json!({"updated":{"one":null,"four":null}}))
        },
        _ => delta(&r, "s", "s", vec![], vec![]),
    });
    let client = Client::discover(&url, "fixture".into())?.with_write_access(write()?);
    assert!(matches!(
        client.sync(ACCOUNT, &mut archive, &blobs, |_| {}, || false),
        Err(moonmail_network::Error::Jmap(JmapError::Rejected))
    ));
    drop(archive);
    let mut archive = Archive::open(dir.path())?;
    assert_eq!(archive.pending_flags(ACCOUNT)?.len(), 2);
    client.sync(ACCOUNT, &mut archive, &blobs, |_| {}, || false)?;
    assert!(archive.pending_flags(ACCOUNT)?.is_empty());
    worker.join().unwrap();
    Ok(())
}

#[test]
fn interrupted_two_blob_window_replays_from_the_durable_cursor() -> Result {
    let (url, worker) = server(13, |n, base, r| match n {
        0 => session(base),
        1 | 6 => method(&r, "Mailbox/get", folders()),
        2 | 7 => method(&r, "Email/get", json!({"state":"s"})),
        3 | 8 => {
            let records = ["one", "two"].map(|id| {
                let mut record = email("in");
                record["id"] = json!(id);
                record["blobId"] = json!(id);
                record
            });
            page(&r, 0, &["one", "two"], records.to_vec())
        },
        4 | 5 | 9 | 10 => {
            assert!(matches!(
                r.path.as_str(),
                "/download/account/one/message.eml" | "/download/account/two/message.eml"
            ));
            if n < 7 && r.path.contains("/two/") {
                Reply(200, b"incomplete".into())
            } else {
                Reply(200, MIME.into())
            }
        },
        11 => page(&r, 2, &[], vec![]),
        _ => delta(&r, "s", "s", vec![], vec![]),
    });
    let dir = tempfile::tempdir()?;
    let blobs = FileBlobs::new(dir.path());
    let client = Client::discover(&url, "fixture".into())?.with_write_access(write()?);
    let mut archive = Archive::open(dir.path())?;
    assert!(
        client
            .sync(ACCOUNT, &mut archive, &blobs, |_| {}, || false)
            .is_err()
    );
    drop(archive);
    let mut archive = Archive::open(dir.path())?;
    assert_eq!(archive.jmap_states(ACCOUNT)?.1, None);
    client.sync(ACCOUNT, &mut archive, &blobs, |_| {}, || false)?;
    assert_eq!(archive.jmap_states(ACCOUNT)?.1.as_deref(), Some("s"));
    assert_eq!(archive.total()?, 2);
    for remote in ["one", "two"] {
        let id = archive.jmap_message(ACCOUNT, remote)?.unwrap();
        assert_eq!(blobs.get(&archive.message_blob(id)?)?, MIME);
    }
    worker.join().unwrap();
    Ok(())
}
fn journal_fixture(
    root: &std::path::Path,
) -> std::result::Result<(Archive, moonmail_core::MessageId, i64, i64), Box<dyn std::error::Error>>
{
    use moonmail_store::{IncomingMessage, JmapFolder};
    let mut db = Archive::open(root)?;
    db.bind_jmap(ACCOUNT, "account")?;
    db.jmap_folders(
        ACCOUNT,
        &[
            JmapFolder {
                remote: "in".into(),
                path: "Inbox".into(),
                role: Some(MailboxRole::Inbox),
            },
            JmapFolder {
                remote: "saved".into(),
                path: "Saved".into(),
                role: Some(MailboxRole::Archive),
            },
        ],
        "f",
    )?;
    db.checkpoint_jmap(ACCOUNT, "s", None, &[], false)?;
    let inbox = db.role_mailbox(ACCOUNT, MailboxRole::Inbox)?;
    let saved = db.role_mailbox(ACCOUNT, MailboxRole::Archive)?;
    let uid = db.jmap_uid(ACCOUNT, "m")?;
    let id = db.ingest(
        &moonmail_mime::StalwartParser::default(),
        &FileBlobs::new(root),
        IncomingMessage {
            account: ACCOUNT,
            mailbox: inbox,
            origin: "jmap:m",
            epoch: 0,
            uid: Some(uid),
            seen: false,
            starred: false,
            received_at: 1,
            raw: MIME,
        },
    )?;
    Ok((db, id, inbox, saved))
}

#[path = "jmap/archive.rs"]
mod archive;
#[path = "jmap/deletions.rs"]
mod deletions;
#[path = "jmap/journals.rs"]
mod journals;
#[path = "jmap/pages.rs"]
mod pages;
#[path = "jmap/transport.rs"]
mod transport;

#[test]
fn basic_authentication_reaches_every_request() -> Result {
    // "fixture-user:fixture" in Base64.
    let (url, worker) =
        server_expecting(
            "Basic Zml4dHVyZS11c2VyOmZpeHR1cmU=",
            2,
            |n, base, r| match n {
                0 => session(base),
                _ => method(
                    &r,
                    "Identity/get",
                    json!({"list":[{"id":"identity","email":ACCOUNT}]}),
                ),
            },
        );
    let client = Client::discover_with(
        &url,
        Credential::Basic {
            username: "fixture-user".into(),
            password: SecretString::from("fixture"),
        },
    )?;
    assert!(client.can_submit());
    client.check_identity(ACCOUNT)?;
    worker.join().unwrap();
    Ok(())
}

#[test]
fn sessions_without_mail_or_submission_are_explicit() -> Result {
    let (url, worker) = server(1, |_, base, _| session_with(base, &[SUBMISSION]));
    assert!(matches!(
        Client::discover(&url, "fixture".into()),
        Err(JmapError::Unsupported(_))
    ));
    worker.join().unwrap();
    // A read-only mail grant still syncs, but never uploads or submits.
    let (url, worker) = server(1, |_, base, _| session_with(base, &[MAIL_CAPABILITY]));
    let mut client = Client::discover(&url, "fixture".into())?.with_write_access(write()?);
    worker.join().unwrap();
    assert!(!client.can_submit());
    assert!(matches!(
        client.check_identity(ACCOUNT),
        Err(JmapError::Unsupported(_))
    ));
    let refused = client.submit(&write()?, ACCOUNT, &["b@example.test".into()], MIME);
    assert_eq!(
        Client::failure(&refused.unwrap_err()),
        SubmissionFailure::NotSubmitted
    );
    Ok(())
}

#[test]
fn report_junk_delivers_to_the_fastmail_learning_mailbox_after_keyword_rejection() -> Result {
    let (url, worker) = server(12, |n, base, r| match n {
        0 => session(base),
        1 => {
            let mut boxes = folders();
            boxes["list"]
                .as_array_mut()
                .unwrap()
                .push(json!({"id":"learn","name":"Learn spam","role":null}));
            method(&r, "Mailbox/get", boxes)
        },
        2 => method(&r, "Email/get", json!({"state":"s1","list":[]})),
        3 => page(&r, 0, &["message"], vec![email("in")]),
        4 => Reply(200, MIME.into()),
        5 => page(&r, 1, &[], vec![]),
        6 => delta(&r, "s1", "s1", vec![], vec![]),
        7 | 8 => {
            let patch = &r.json()["methodCalls"][0][1]["update"]["message"];
            let expected = if n == 7 {
                json!({"keywords/$junk":true})
            } else {
                json!({"keywords/$notjunk":null})
            };
            assert_eq!(patch, &expected);
            method(
                &r,
                "Email/set",
                json!({"notUpdated":{"message":{"type":"invalidProperties","properties":["keywords"]}}}),
            )
        },
        9 => method(&r, "Email/get", json!({"state":"s1","list":[email("in")]})),
        10 => {
            assert_eq!(
                r.json()["methodCalls"][0][1]["update"]["message"],
                json!({"mailboxIds/in":null,"mailboxIds/learn":true})
            );
            method(&r, "Email/set", json!({"updated":{"message":null}}))
        },
        _ => delta(&r, "s1", "s2", vec![email("learn")], vec![]),
    });
    let client = Client::discover(&url, "fixture".into())?.with_write_access(write()?);
    let dir = tempfile::tempdir()?;
    let blobs = FileBlobs::new(dir.path());
    let mut archive = Archive::open(dir.path())?;
    client.sync(ACCOUNT, &mut archive, &blobs, |_| {}, || false)?;
    let id = archive.jmap_message(ACCOUNT, "message")?.unwrap();
    let folder = archive.mailbox(ACCOUNT, "Learn spam")?;
    archive.set_junk_report_folder(ACCOUNT, Some(folder))?;
    assert_eq!(archive.set_junk(&[id], None, false, true)?.moved, 1);
    client.sync(ACCOUNT, &mut archive, &blobs, |_| {}, || false)?;
    assert!(archive.keyword_operations(ACCOUNT, 0)?.is_empty());
    assert!(archive.remote_image_policy(id)?.0);
    worker.join().unwrap();
    Ok(())
}

#[test]
fn submission_and_identity_check_support_rfc8621_wildcard_identities() -> Result {
    let (url, worker) = server(7, |n, base, r| match n {
        0 => session(base),
        1 | 2 => method(
            &r,
            "Identity/get",
            json!({"list":[
                {"id":"exact-primary","email":"fabien@pen.so"},
                {"id":"wildcard-domain","email":"*@pen.so"}
            ]}),
        ),
        3 => method(&r, "Mailbox/get", folders()),
        4 => json(json!({"accountId":"account","blobId":"upload","size":MIME.len()})),
        5 => method(
            &r,
            "Email/import",
            json!({"created":{"message":{"id":"draft"}}}),
        ),
        _ => {
            let send = &r.json()["methodCalls"][0][1]["create"]["send"];
            assert_eq!(send["identityId"], "wildcard-domain");
            assert_eq!(send["envelope"]["mailFrom"]["email"], "github@pen.so");
            method(
                &r,
                "EmailSubmission/set",
                json!({"created":{"send":{"id":"submission"}}}),
            )
        },
    });
    let mut client = Client::discover(&url, "fixture".into())?.with_write_access(write()?);
    client.check_identity("github@pen.so")?;
    client.submit(
        &write()?,
        "github@pen.so",
        &["peer@example.test".into()],
        MIME,
    )?;
    worker.join().unwrap();
    Ok(())
}

/// A JMAP client without write access syncs, sends only reading methods, and
/// keeps local flag edits queued and logged for the Dry Run screen.
#[test]
fn read_only_client_sends_only_reading_methods() -> Result {
    use {
        moonmail_mime::StalwartParser,
        moonmail_store::{IncomingMessage, JmapFolder},
    };
    let dir = tempfile::tempdir()?;
    let root = dir.path().to_owned();
    let blobs = FileBlobs::new(&root);
    let mut archive = Archive::open(&root)?;
    archive.bind_jmap(ACCOUNT, "account")?;
    archive.jmap_folders(
        ACCOUNT,
        &[JmapFolder {
            remote: "in".into(),
            path: "Inbox".into(),
            role: Some(MailboxRole::Inbox),
        }],
        "f",
    )?;
    archive.checkpoint_jmap(ACCOUNT, "s", None, &[], false)?;
    let mailbox = archive.role_mailbox(ACCOUNT, MailboxRole::Inbox)?;
    let uid = archive.jmap_uid(ACCOUNT, "one")?;
    let id = archive.ingest(
        &StalwartParser::default(),
        &blobs,
        IncomingMessage {
            account: ACCOUNT,
            mailbox,
            origin: "jmap:one",
            epoch: 0,
            uid: Some(uid),
            seen: false,
            starred: false,
            received_at: 1,
            raw: MIME,
        },
    )?;
    archive.set_flag(id, "seen", true)?;
    let (url, worker) = server(2, move |n, base, r| {
        if n == 0 {
            return session(base);
        }
        // The tripwire: every method in the request only reads.
        for call in r.json()["methodCalls"].as_array().unwrap() {
            let name = call[0].as_str().unwrap();
            assert!(
                ["/get", "/query", "/changes", "/queryChanges"]
                    .iter()
                    .any(|verb| name.ends_with(verb)),
                "read-only client sent {name}"
            );
        }
        delta(&r, "s", "s", vec![], vec![])
    });
    let client = Client::discover(&url, "fixture".into())?;
    client.sync(ACCOUNT, &mut archive, &blobs, |_| {}, || false)?;
    worker.join().map_err(|_| "fixture server panicked")?;
    assert_eq!(archive.pending_flags(ACCOUNT)?.len(), 1);
    let logged = archive.dry_runs(10)?;
    assert_eq!(logged.len(), 1);
    assert_eq!(logged[0].command, "Email/set keywords +$seen in Inbox");
    Ok(())
}
