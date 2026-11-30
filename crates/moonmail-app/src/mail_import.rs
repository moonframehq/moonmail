//! Read local mail sources without changing the source. Each message is durable
//! before the next one is read, so a failed import can be retried.
use {
    anyhow::{Context, Result, ensure},
    moonmail_mime::StalwartParser,
    moonmail_store::{Archive, ArchiveWriterHandle, FileBlobs, IncomingMessage, StoredMime},
    std::{
        fs::{self, File},
        io::{BufReader, Read},
        path::Path,
    },
};

mod mbox;
const LIMIT: usize = 64 * 1024 * 1024;

pub(super) fn from_path(path: &Path, root: &Path) -> Result<usize> {
    check_destination(path, root)?;
    run(path, &mut Archive::open(root)?, &FileBlobs::new(root))
}

/// Import local mail preparing MIME and blobs off-writer and committing via
/// `ArchiveWriterHandle::write_low`.
pub(super) fn from_path_with_writer(
    path: &Path,
    root: &Path,
    writer: ArchiveWriterHandle,
) -> Result<usize> {
    check_destination(path, root)?;
    let blobs = FileBlobs::new(root);
    let mut reader = Import {
        target: Target::Writer(writer),
        blobs: &blobs,
        parser: StalwartParser::default(),
        count: 0,
    };
    reader
        .visit(path, "Imported", "Imported", true)
        .with_context(|| format!("Importing {}", path.display()))?;
    Ok(reader.count)
}

// The CLI checks before it creates the archive directory, lock, or database.
pub(super) fn check_destination(path: &Path, root: &Path) -> Result<()> {
    let source = path.canonicalize()?;
    let absolute = std::path::absolute(root)?;
    for parent in absolute.ancestors() {
        match parent.canonicalize() {
            Ok(existing) => {
                ensure!(
                    !existing.starts_with(&source)
                        && !(parent == absolute && source.starts_with(&existing)),
                    "Choose a source outside the Moonmail archive"
                );
                return Ok(());
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                ensure!(
                    parent.file_name().is_some(),
                    "Use a destination without unresolved parent components"
                );
            },
            Err(error) => return Err(error.into()),
        }
    }
    anyhow::bail!("Cannot resolve the archive directory")
}

enum Target<'a> {
    Direct(&'a mut Archive),
    Writer(ArchiveWriterHandle),
}

impl Target<'_> {
    fn mailbox(&mut self, account: &str, name: &str) -> moonmail_store::Result<i64> {
        match self {
            Self::Direct(archive) => archive.mailbox(account, name),
            Self::Writer(writer) => {
                let account = account.to_owned();
                let name = name.to_owned();
                writer.write_low_labeled("import_mailbox", move |archive| {
                    archive.mailbox(&account, &name)
                })
            },
        }
    }

    fn ingest_stored(
        &mut self,
        mailbox: i64,
        origin: String,
        seen: bool,
        starred: bool,
        stored: StoredMime,
    ) -> moonmail_store::Result<moonmail_core::MessageId> {
        match self {
            Self::Direct(archive) => archive.ingest_stored_with_keywords(
                IncomingMessage {
                    account: "local",
                    mailbox,
                    origin: &origin,
                    epoch: 0,
                    uid: None,
                    seen,
                    starred,
                    received_at: 0,
                    raw: stored,
                },
                &[],
            ),
            Self::Writer(writer) => writer.write_low_labeled("import_ingest", move |archive| {
                archive.ingest_stored_with_keywords(
                    IncomingMessage {
                        account: "local",
                        mailbox,
                        origin: &origin,
                        epoch: 0,
                        uid: None,
                        seen,
                        starred,
                        received_at: 0,
                        raw: stored,
                    },
                    &[],
                )
            }),
        }
    }
}

fn run(path: &Path, archive: &mut Archive, blobs: &FileBlobs) -> Result<usize> {
    let mut reader = Import {
        target: Target::Direct(archive),
        blobs,
        parser: StalwartParser::default(),
        count: 0,
    };
    reader
        .visit(path, "Imported", "Imported", true)
        .with_context(|| format!("Importing {}", path.display()))?;
    Ok(reader.count)
}

struct Import<'a> {
    target: Target<'a>,
    blobs: &'a FileBlobs,
    parser: StalwartParser,
    count: usize,
}

impl Import<'_> {
    fn visit(
        &mut self,
        path: &Path,
        folder: &str,
        loose_folder: &str,
        explicit: bool,
    ) -> Result<()> {
        let kind = fs::symlink_metadata(path)?.file_type();
        if kind.is_dir() {
            let maildir = ["cur", "new"]
                .into_iter()
                .all(|dir| fs::symlink_metadata(path.join(dir)).is_ok_and(|m| m.is_dir()));
            if maildir {
                let mailbox = self.target.mailbox("local", folder)?;
                for dir in ["cur", "new"] {
                    for entry in fs::read_dir(path.join(dir))? {
                        let entry = entry?;
                        if entry.file_type()?.is_file()
                            && !entry.file_name().as_encoded_bytes().starts_with(b".")
                        {
                            let name = entry.file_name();
                            let flags = name.to_string_lossy();
                            let flags = flags.rsplit_once(":2,").map_or("", |(_, flags)| flags);
                            self.single(
                                &entry.path(),
                                mailbox,
                                flags.contains('S'),
                                flags.contains('F'),
                            )?;
                        }
                    }
                }
            }
            for entry in fs::read_dir(path)? {
                let entry = entry?;
                let kind = entry.file_type()?;
                if kind.is_dir() {
                    let name = entry.file_name();
                    let name = name.to_string_lossy();
                    if maildir && matches!(name.as_ref(), "cur" | "new" | "tmp") {
                        continue;
                    }
                    let child = if maildir && let Some(inbox) = name.strip_prefix("..") {
                        format!("INBOX/{}", inbox.replace('.', "/"))
                    } else if maildir && let Some(subfolder) = name.strip_prefix('.') {
                        subfolder.replace('.', "/")
                    } else {
                        name.into_owned()
                    };
                    let child = format!("{folder}/{child}");
                    self.visit(
                        &entry.path(),
                        &child,
                        if maildir { &child } else { loose_folder },
                        false,
                    )?;
                } else if !maildir && kind.is_file() {
                    self.visit_file(&entry.path(), loose_folder, false)?;
                }
            }
        } else if kind.is_file() {
            self.visit_file(path, loose_folder, explicit)?;
        }
        Ok(())
    }

    fn visit_file(&mut self, path: &Path, folder: &str, explicit: bool) -> Result<()> {
        let extension = path.extension().unwrap_or_default();
        if extension.eq_ignore_ascii_case("eml") {
            let mailbox = self.target.mailbox("local", folder)?;
            self.single(path, mailbox, true, false)?;
        } else if explicit
            || extension.eq_ignore_ascii_case("mbox")
            || extension.eq_ignore_ascii_case("mbx")
            || (path.file_name().is_some_and(|name| name == "mbox")
                && path
                    .parent()
                    .and_then(Path::extension)
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("mbox")))
        {
            let file = File::open(path)?;
            let mailbox = self.target.mailbox("local", folder)?;
            mbox::read(BufReader::new(file), |bytes| {
                self.store(bytes, mailbox, true, false)
            })?;
        }
        Ok(())
    }

    fn single(&mut self, path: &Path, mailbox: i64, seen: bool, starred: bool) -> Result<()> {
        let mut raw = Vec::new();
        File::open(path)?
            .take((LIMIT + 1) as u64)
            .read_to_end(&mut raw)?;
        ensure!(
            raw.len() <= LIMIT,
            "Message exceeds 64 MiB in {}",
            path.display()
        );
        self.store(&raw, mailbox, seen, starred)
    }

    fn store(&mut self, raw: &[u8], mailbox: i64, seen: bool, starred: bool) -> Result<()> {
        let origin = format!("import:{}", moonmail_store::content_digest(raw));
        let stored = StoredMime::prepare(&self.parser, self.blobs, raw)?;
        self.target
            .ingest_stored(mailbox, origin, seen, starred, stored)?;
        self.count += 1;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use {
        super::*,
        moonmail_core::{MailQuery, MailRepository},
        tempfile::tempdir,
    };

    #[test]
    fn imports_maildir_folders_flags_and_eml_on_repeat() -> Result<()> {
        let source = tempdir()?;
        let root = tempdir()?;
        let mut archive = Archive::open(root.path())?;
        let blobs = FileBlobs::new(root.path());
        for path in ["cur", "new", "tmp", ".Lists.Rust/cur", ".Lists.Rust/new"] {
            fs::create_dir_all(source.path().join(path))?;
        }
        let bytes = b"Subject: Flags\r\n\r\nhello";
        fs::write(source.path().join("cur/unique:2,FS"), bytes)?;
        fs::write(
            source.path().join(".Lists.Rust/new/other"),
            b"Subject: New\n\nbody",
        )?;
        fs::write(source.path().join("tmp/in-flight.eml"), b"unfinished")?;
        #[cfg(unix)]
        std::os::unix::fs::symlink(source.path(), source.path().join(".Loop"))?;
        for _ in 0..2 {
            assert_eq!(run(source.path(), &mut archive, &blobs)?, 2);
        }
        assert_eq!(archive.total()?, 2);
        let boxes = archive.mailboxes()?;
        assert!(
            boxes
                .iter()
                .any(|b| b.name == "Imported/Lists/Rust" && b.unread == 1)
        );
        let rows = archive.page(&MailQuery::default(), 20)?.rows;
        assert!(
            rows.iter()
                .any(|m| m.subject == "Flags" && m.starred && !m.unread)
        );
        let eml = source.path().join("copy.eml");
        fs::write(&eml, bytes)?;
        assert_eq!(run(&eml, &mut archive, &blobs)?, 1);
        assert_eq!(archive.total()?, 2);
        Ok(())
    }

    #[test]
    fn invalid_length_does_not_commit_a_partial_record() {
        for record in [
            "Content-Length: -1\n\nx",
            "Content-Length: 2\ncontent-length: 3\n\nabc",
            "Content-Length: 20\n\nshort",
            "Content-Length: 1\n\nabc",
            "Content-Length: 67108865\n\n",
        ] {
            let input = format!("From first\nSubject: valid\n\nbody\n\nFrom second\n{record}");
            let mut decoded = Vec::new();
            assert!(
                mbox::read(input.as_bytes(), |msg| {
                    decoded.push(msg.to_vec());
                    Ok(())
                })
                .is_err()
            );
            assert_eq!(decoded, [b"Subject: valid\n\nbody\n"]);
        }
    }

    #[test]
    fn streams_mboxrd_and_recovers_original_message_bytes() -> Result<()> {
        let mut decoded = Vec::new();
        mbox::read(&b"From a Wed Jan  1 00:00:00 2025\r\nSubject: One\r\n\r\n>>From nested\r\n>From body\r\n\r\nFrom b Thu Jan  2 00:00:00 2025\nSubject: Two\n\nlast"[..], |msg| {
            decoded.push(msg.to_owned());
            Ok(())
        })?;
        assert_eq!(
            decoded,
            [
                b"Subject: One\r\n\r\n>From nested\r\nFrom body\r\n".to_vec(),
                b"Subject: Two\n\nlast".to_vec()
            ]
        );
        assert!(mbox::read(&b"invalid\n"[..], |_| Ok(())).is_err());
        Ok(())
    }
}
