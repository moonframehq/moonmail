use {
    anyhow::{Context, Result},
    moonmail_core::{BlobStore, IndexChange, SearchIndex},
    moonmail_search::SqliteIndex,
    moonmail_store::{Archive, ArchiveWriterHandle},
    std::path::{Path, PathBuf},
};

pub fn root() -> Result<PathBuf> {
    if let Some(root) = std::env::var_os("MOONMAIL_DATA_DIR") {
        return Ok(root.into());
    }
    let home =
        PathBuf::from(std::env::var_os("HOME").context("HOME is unset; set MOONMAIL_DATA_DIR")?);
    let support = home.join("Library/Application Support");
    if std::env::var_os("MOONMAIL_DEMO").is_some() {
        return Ok(support.join("moonmail-demo"));
    }
    if moonmail_network::READ_ONLY_BUILD {
        let root = support.join("moonmail-read-only");
        seed_read_only(&support.join("moonmail"), &root)?;
        return Ok(root);
    }
    Ok(support.join("moonmail"))
}

/// A read-only build keeps its own archive, so nothing queued while
/// prototyping can go out later from a normal build. On first use it copies
/// only account settings and preferences from the normal archive, never mail;
/// credentials stay in the Keychain. Its mail then syncs from the servers.
pub(crate) fn seed_read_only(normal: &Path, root: &Path) -> Result<()> {
    if root.exists() {
        return Ok(());
    }
    let parent = root.parent().context("Archive directory has no parent")?;
    std::fs::create_dir_all(parent)?;
    // Built aside and renamed, so an interrupted first launch seeds again.
    let staging = tempfile::tempdir_in(parent)?;
    for name in ["account.json", "preferences.json"] {
        let source = normal.join(name);
        if source.is_file() {
            std::fs::copy(&source, staging.path().join(name))?;
        }
    }
    let staged = staging.keep();
    if let Err(error) = std::fs::rename(&staged, root) {
        let _ = std::fs::remove_dir_all(&staged);
        return Err(error.into());
    }
    Ok(())
}

pub fn open_index(root: &Path, archive: &Archive) -> Result<SqliteIndex> {
    let path = root.join("search.sqlite3");
    if !path.exists() {
        archive.reset_index()?;
    }
    Ok(SqliteIndex::open(path)?)
}

pub fn open_index_with_writer(root: &Path, writer: &ArchiveWriterHandle) -> Result<SqliteIndex> {
    let path = root.join("search.sqlite3");
    if !path.exists() {
        writer.write_high_labeled("reset_index", |archive| archive.reset_index())?;
    }
    Ok(SqliteIndex::open(path)?)
}

/// Commit the projection before acknowledging its durable source journal via `writer`.
pub fn index_batch_with_writer(
    root: &Path,
    archive: &Archive,
    writer: &ArchiveWriterHandle,
    index: &mut impl SearchIndex<Error = moonmail_search::Error>,
) -> Result<bool> {
    let mut work = archive.index_work(100)?;
    let blobs = moonmail_store::FileBlobs::new(root);
    for entry in &mut work {
        let raw = blobs.get(&entry.blob)?;
        match moonmail_mime::attachment_filenames(&raw) {
            Ok(names) => entry.document.filenames = names.join("\n"),
            Err(error) => {
                tracing::warn!(message_id = entry.id.0, %error, "Attachment names unavailable")
            },
        }
    }
    let Some(last) = work.last() else {
        return Ok(false);
    };
    index.apply(
        &work
            .iter()
            .map(|entry| IndexChange::Upsert(entry.id, &entry.document))
            .collect::<Vec<_>>(),
    )?;
    let sequence = last.sequence;
    writer.write_low_labeled("index_ack", move |archive| {
        archive.acknowledge_index(sequence)
    })?;
    Ok(true)
}

/// Commit the projection before acknowledging its durable source journal.
pub fn index_batch(
    root: &Path,
    archive: &Archive,
    index: &mut impl SearchIndex<Error = moonmail_search::Error>,
) -> Result<bool> {
    let generation = archive.index_generation()?;
    let mut work = archive.index_work(100)?;
    let blobs = moonmail_store::FileBlobs::new(root);
    for entry in &mut work {
        let raw = blobs.get(&entry.blob)?;
        match moonmail_mime::attachment_filenames(&raw) {
            Ok(names) => entry.document.filenames = names.join("\n"),
            Err(error) => {
                tracing::warn!(message_id = entry.id.0, %error, "Attachment names unavailable")
            },
        }
    }
    let Some(last) = work.last() else {
        return Ok(false);
    };
    index.apply(
        &work
            .iter()
            .map(|entry| IndexChange::Upsert(entry.id, &entry.document))
            .collect::<Vec<_>>(),
    )?;
    archive.acknowledge_index_for(generation, last.sequence)?;
    Ok(true)
}

pub fn index_all(root: &Path) -> Result<()> {
    let archive = Archive::open(root)?;
    let mut index = open_index(root, &archive)?;
    while index_batch(root, &archive, &mut index)? {}
    Ok(())
}

#[cfg(test)]
mod tests {
    use {
        super::*,
        moonmail_core::{MailQuery, MailRepository},
    };

    #[test]
    fn filename_is_searchable_by_field_and_as_plain_text() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let source = tempfile::tempdir()?;
        let path = source.path().join("invoice.eml");
        std::fs::write(&path, b"From: alice@example.test\r\nSubject: Invoice\r\nMIME-Version: 1.0\r\nContent-Type: text/csv; name=\"line-items-Q4.csv\"\r\nContent-Disposition: attachment; filename=\"line-items-Q4.csv\"\r\n\r\nSKU,count\r\n")?;
        crate::mail_import::from_path(&path, dir.path())?;
        index_all(dir.path())?;
        let mut archive = Archive::open(dir.path())?;
        let index = open_index(dir.path(), &archive)?;
        for query in ["filename:line-items-Q4.csv", "line-items-Q4.csv"] {
            archive.prepare_predicate(&index, &moonmail_search::parse_query(query)?)?;
            assert_eq!(
                archive
                    .page(
                        &MailQuery {
                            search_matches: true,
                            ..Default::default()
                        },
                        2
                    )?
                    .rows
                    .len(),
                1
            );
        }
        Ok(())
    }

    #[test]
    fn read_only_archive_copies_settings_once_and_never_mail() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let normal = dir.path().join("moonmail");
        std::fs::create_dir_all(normal.join("messages"))?;
        std::fs::write(normal.join("account.json"), br#"{"accounts":[]}"#)?;
        std::fs::write(normal.join("archive.sqlite3"), b"not copied")?;
        let root = dir.path().join("moonmail-read-only");
        seed_read_only(&normal, &root)?;
        assert_eq!(
            std::fs::read(root.join("account.json"))?,
            br#"{"accounts":[]}"#
        );
        assert!(!root.join("preferences.json").exists());
        assert!(!root.join("archive.sqlite3").exists() && !root.join("messages").exists());
        // Later launches keep the read-only archive's own settings.
        std::fs::write(root.join("account.json"), b"changed")?;
        seed_read_only(&normal, &root)?;
        assert_eq!(std::fs::read(root.join("account.json"))?, b"changed");
        Ok(())
    }
}
