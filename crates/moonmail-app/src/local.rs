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
    let name = if std::env::var_os("MOONMAIL_DEMO").is_some() {
        "moonmail-demo"
    } else {
        "moonmail"
    };
    Ok(home.join("Library/Application Support").join(name))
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
}
