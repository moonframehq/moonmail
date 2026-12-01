//! One background Apple event at a time. Only the operation name appears in
//! argv. Message bytes arrive on stdin, and script errors never echo the mail.
use {
    super::*,
    moonmail_store::SpamSieveJob,
    std::{
        io::{Seek, Write},
        process::Command,
        time::{Duration, Instant},
    },
};

#[derive(Default)]
pub(super) struct Filter {
    reply: Option<(i64, Receiver<Result<Option<String>>>)>,
    next: Option<Instant>,
    pub error: Option<String>,
    pub enabled: bool,
}

impl Mail {
    pub(super) fn configure_spamsieve(&mut self, msg: &Data) -> Result<()> {
        anyhow::ensure!(cfg!(target_os = "macos"), "SpamSieve requires macOS");
        let mut settings = self.archive()?.spamsieve_settings()?;
        if let Some(value) = msg.get("enabled").and_then(Data::as_bool) {
            settings.enabled = value;
        }
        if let Some(value) = msg.get("train").and_then(Data::as_bool) {
            settings.train = value;
        }
        if let Some(value) = msg.get("good_below").and_then(Data::as_i64) {
            settings.good_below = u8::try_from(value)?;
        }
        if let Some(value) = msg.get("mailbox").and_then(Data::as_i64) {
            settings.mailbox = (value != 0).then_some(value);
            settings.smart_mailbox = None;
        }
        if let Some(search) = msg.get("smart_mailbox").and_then(Data::as_i64) {
            settings.smart_mailbox = Some(search);
            settings.mailbox = None;
        }
        self.write_high("spamsieve_settings", move |a| {
            a.configure_spamsieve(settings)
        })?;
        self.spamsieve.enabled = settings.enabled;
        self.spamsieve.error = None;
        self.spamsieve.next = None;
        Ok(())
    }

    pub(super) fn poll_spamsieve(&mut self) -> Result<bool> {
        if !cfg!(target_os = "macos") || self.demo {
            return Ok(false);
        }
        if let Some((id, rx)) = &self.spamsieve.reply {
            let id = *id;
            let result = match rx.try_recv() {
                Ok(result) => result,
                Err(mpsc::TryRecvError::Empty) => return Ok(false),
                Err(mpsc::TryRecvError::Disconnected) => {
                    Err(anyhow::anyhow!("SpamSieve worker stopped"))
                },
            };
            self.spamsieve.reply = None;
            if self.spamsieve.enabled {
                match result {
                    Ok(Some(account)) => self.workers.flush(&account),
                    Ok(None) => {},
                    Err(e)
                        if self
                            .archive()?
                            .next_spamsieve_job()?
                            .is_some_and(|job| job.id == id) =>
                    {
                        self.spamsieve.error = Some(format!("{e:#}"))
                    },
                    Err(_) => {},
                }
            }
            return Ok(true);
        }
        if !self.spamsieve.enabled
            || self.spamsieve.error.is_some()
            || self.spamsieve.next.is_some_and(|t| Instant::now() < t)
        {
            return Ok(false);
        }
        let Some(job) = self.archive()?.next_spamsieve_job()? else {
            self.spamsieve.next = Some(Instant::now() + Duration::from_secs(2));
            return Ok(false);
        };
        let writer = self.writer_handle()?;
        let root = self.root.clone();
        let id = job.id;
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("moonmail-spamsieve".into())
            .spawn(move || {
                let result = process(&root, &writer, &job, run);
                let _ = tx.send(result);
            })?;
        self.spamsieve.reply = Some((id, rx));
        Ok(false)
    }
}

fn process(
    root: &std::path::Path,
    writer: &ArchiveWriterHandle,
    job: &SpamSieveJob,
    classify: impl FnOnce(&FileBlobs, &SpamSieveJob) -> Result<Option<u8>>,
) -> Result<Option<String>> {
    let mut matches = true;
    let scope = if let Some(search) = job.smart_mailbox {
        let archive = Archive::open_read_only(root)?;
        let mut scope = moonmail_store::SpamSieveScope::load(&archive, search, job.message)?;
        if !scope.terms().is_empty() {
            let index = SqliteIndex::open_read_only(root.join("search.sqlite3"))?;
            let Some(hits) = index.document_terms(job.message, scope.terms())? else {
                return Ok(None);
            };
            scope.set_matches(hits);
        }
        matches = scope.includes(&archive)?;
        Some(scope)
    } else {
        None
    };
    let score = if matches {
        classify(&FileBlobs::new(root), job)?
    } else {
        None
    };
    let id = job.id;
    Ok(writer.write_low_labeled("spamsieve_reply", move |a| {
        a.finish_spamsieve_checked(id, score, scope.as_ref())
    })?)
}

fn run(blobs: &FileBlobs, job: &SpamSieveJob) -> Result<Option<u8>> {
    run_script(blobs, job, include_str!("spamsieve.applescript"))
}

fn run_script(blobs: &FileBlobs, job: &SpamSieveJob, script: &str) -> Result<Option<u8>> {
    let mut input = tempfile::tempfile()?;
    input.write_all(&blobs.get(&job.blob)?)?;
    input.rewind()?;
    let operation = match job.training {
        None if job.manual => "rescore",
        None => "score",
        Some(true) => "spam",
        Some(false) => "good",
    };
    let output = Command::new("/usr/bin/osascript")
        .args(["-e", script, operation])
        .stdin(input)
        .output()?;
    anyhow::ensure!(
        output.status.success(),
        "Could not run the SpamSieve script"
    );
    parse_reply(job.training, &output.stdout)
}

fn parse_reply(training: Option<bool>, bytes: &[u8]) -> Result<Option<u8>> {
    match std::str::from_utf8(bytes)?.trim() {
        "trained" if training.is_some() => Ok(None),
        "missing" => bail!("Install SpamSieve in Applications, then retry"),
        "error -1712" => bail!(
            "SpamSieve timed out. Check for an Automation prompt or a SpamSieve setup window, then retry."
        ),
        "error -1743" => bail!(
            "Allow Moonmail to control SpamSieve in System Settings → Privacy & Security → Automation, then retry"
        ),
        text if training.is_none()
            && let Ok(score @ 0..=100) = text.parse::<u8>() =>
        {
            Ok(Some(score))
        },
        _ => bail!("SpamSieve did not complete the request. Open SpamSieve and retry."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn saved_settings_drive_the_selected_message_actions() -> Result<()> {
        use super::super::tests::data;
        let dir = tempfile::tempdir()?;
        moonmail_store::seed_demo(&mut Archive::open(dir.path())?, &FileBlobs::new(dir.path()))?;
        let mut mail = Mail::new(dir.path().to_owned(), true);
        mail.initialize()?;
        assert!(
            !mail.snapshot()?["spamsieve"]["enabled"]
                .as_bool()
                .context("enabled")?
        );
        mail.handle(data(
            json!({"action":"spamsieve_settings","enabled":true,"good_below":10}),
        ))?;
        mail.handle(data(json!({"action":"spamsieve_rescore"})))?;
        let job = mail
            .archive()?
            .next_spamsieve_job()?
            .context("rescore request")?;
        mail.write_high("test_score", move |a| a.finish_spamsieve(job.id, Some(75)))?;
        assert_eq!(mail.snapshot()?["spamsieve_score"], 75);
        mail.preferences.columns =
            mail.preferences
                .columns
                .edit("toggle", "spamsieve_score", None)?;
        assert!(
            mail.listing()?
                .iter()
                .any(|row| row["spamsieve_score"] == "75")
        );
        mail.handle(data(json!({"action":"not_junk_messages"})))?;
        assert_eq!(
            mail.archive()?
                .next_spamsieve_job()?
                .context("training")?
                .training,
            Some(false)
        );
        mail.handle(data(json!({"action":"spamsieve_settings","train":false})))?;
        assert!(mail.archive()?.next_spamsieve_job()?.is_none());
        assert_eq!(mail.snapshot()?["spamsieve"]["good_below"], 10);
        Ok(())
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn synthetic_apple_events_score_rescore_and_train_original_mail() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let mut archive = Archive::open(root)?;
        let blobs = FileBlobs::new(root);
        let inbox = archive.mailbox("me@example.org", "INBOX")?;
        let spam = archive.mailbox("me@example.org", "Spam")?;
        archive.mailbox_server_role(spam, Some(MailboxRole::Junk))?;
        let source = "in:INBOX body:fixture";
        let scope = archive.save_search(
            "Incoming fixture",
            source,
            &moonmail_search::parse_query(source)?,
        )?;
        let mut settings = archive.spamsieve_settings()?;
        settings.enabled = true;
        settings.smart_mailbox = Some(scope);
        archive.configure_spamsieve(settings)?;
        let writer = ArchiveWriter::start(root)?;
        let handle = writer.handle();
        let source_script = include_str!("spamsieve.applescript");
        let receiver = r#"
script fixture
    on «event mtSSiSSc» given «class Mess»:mime, «class bAut»:automatic, «class bSup»:suppress
        if mime does not contain "X-Fixture: synthetic" or mime does not contain "café" then error number -1700
        if automatic is false and suppress is true then return 41
        return 82
    end «event mtSSiSSc»
    on «event mtSSaddS» given «class Mess»:mime
        if mime does not contain "X-Fixture: synthetic" then error number -1700
    end «event mtSSaddS»
    on «event mtSSaddG» given «class Mess»:mime
        if mime does not contain "X-Fixture: synthetic" then error number -1700
    end «event mtSSaddG»
end script
"#;
        let script = format!(
            "{receiver}\n{}",
            source_script
                .lines()
                .filter(|line| !line.contains("URLForApplicationWithBundleIdentifier:"))
                .map(|line| line.replace("tell application id bundleID", "tell fixture"))
                .collect::<Vec<_>>()
                .join("\n")
        );
        let next = |archive: &Archive| {
            archive
                .next_spamsieve_job()?
                .context("expected a filter request")
        };
        // AppleScript fixture handlers require every declared parameter. Use the
        // vendor command's short form when testing an ordinary incoming score.
        let short_script = script
            .replace(", «class bAut»:automatic, «class bSup»:suppress", "")
            .replace(
                "if automatic is false and suppress is true then return 41",
                "",
            );
        let deliver = |job: &SpamSieveJob| {
            process(root, &handle, job, |blobs, job| {
                run_script(blobs, job, if job.manual { &script } else { &short_script })
            })
        };
        let ingest = |archive: &mut Archive, uid: u32, body: &str| -> Result<MessageId> {
            let raw = format!(
                "From: demo@example.org\r\nSubject: Synthetic {uid}\r\nX-Fixture: synthetic\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n{body} café"
            );
            Ok(archive.ingest(
                &moonmail_mime::StalwartParser::default(),
                &blobs,
                moonmail_store::IncomingMessage {
                    account: "me@example.org",
                    mailbox: inbox,
                    origin: &raw,
                    epoch: 1,
                    uid: Some(uid),
                    seen: false,
                    starred: false,
                    received_at: 1,
                    raw: raw.as_bytes(),
                },
            )?)
        };
        crate::local::index_all(root)?;
        let filtered = ingest(&mut archive, 1, "fixture")?;
        let excluded = ingest(&mut archive, 2, "outside")?;
        process(root, &handle, &next(&archive)?, |_, _| {
            panic!("index is still catching up")
        })?;
        crate::local::index_all(root)?;
        archive.evaluate_spamsieve(&[filtered], None, true)?;
        deliver(&next(&archive)?)?;
        assert_eq!(archive.spamsieve_score(filtered)?, Some(82));
        assert_eq!(archive.move_operations()?[0].destination_id, spam);
        process(root, &handle, &next(&archive)?, |_, _| {
            panic!("outside smart mailbox")
        })?;
        assert_eq!(archive.spamsieve_score(excluded)?, None);
        archive.evaluate_spamsieve(&[excluded], None, true)?;
        deliver(&next(&archive)?)?;
        assert_eq!(archive.spamsieve_score(excluded)?, Some(41));
        for junk in [false, true] {
            archive.set_junk(&[excluded], Some(inbox), false, junk)?;
            let training = next(&archive)?;
            assert_eq!(training.training, Some(junk));
            deliver(&training)?;
        }
        assert!(archive.next_spamsieve_job()?.is_none());
        Ok(())
    }

    #[test]
    fn validates_score_and_training_responses() -> Result<()> {
        assert_eq!(parse_reply(None, b"50\n")?, Some(50));
        assert_eq!(parse_reply(Some(false), b"trained\n")?, None);
        for invalid in [
            b"101".as_slice(),
            b"-1",
            b"trained",
            b"missing",
            b"error -1743",
        ] {
            assert!(parse_reply(None, invalid).is_err());
        }
        assert!(parse_reply(Some(true), b"100").is_err());
        Ok(())
    }
}
