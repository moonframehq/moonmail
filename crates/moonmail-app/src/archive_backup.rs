//! Verified, non-overwriting copies of Moonmail's local archive directory.
use {
    anyhow::{Context, Result, bail},
    rusqlite::{Connection, OpenFlags},
    serde::{Deserialize, Serialize},
    sha2::{Digest, Sha256},
    std::{
        collections::BTreeMap,
        fs::{self, File, OpenOptions},
        io::{Read, Write},
        path::{Component, Path, PathBuf},
    },
};

const MANIFEST: &str = "moonmail-backup.json";
const MANIFEST_LIMIT: u64 = 16 * 1024 * 1024;

#[derive(Debug)]
pub(crate) struct Summary {
    pub files: usize,
    pub bytes: u64,
    pub destination: PathBuf,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum EntryKind {
    Directory,
    File,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    path: String,
    kind: EntryKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sha256: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    format: String,
    version: u8,
    entries: Vec<Entry>,
}

/// Copy a closed archive to a new directory. `main` holds app.lock while this
/// runs, so a live Moonmail process refuses the command before any copying.
pub(crate) fn backup(root: &Path, destination: &Path) -> Result<Summary> {
    let root = fs::canonicalize(root).context("Could not locate the archive directory")?;
    anyhow::ensure!(root.is_dir(), "Archive path is not a directory");
    let destination = new_destination(destination)?;
    anyhow::ensure!(
        !destination.starts_with(&root),
        "Backup destination cannot be inside the archive"
    );
    ensure_new(&destination)?;

    let stage = tempfile::Builder::new()
        .prefix(".moonmail-backup-")
        .tempdir_in(destination.parent().context("Destination has no parent")?)?;
    create_private_dir_all(stage.path())?;
    let mut entries = Vec::new();
    copy_tree(&root, stage.path(), Path::new(""), &mut entries)?;
    entries.sort_by(|left, right| left.path.cmp(&right.path));
    validate_entries(&entries)?;
    validate_database(&stage.path().join("archive.sqlite3"))?;

    let summary = summary(&entries, destination.clone())?;
    write_manifest(stage.path(), &entries)?;
    sync_directory_tree(stage.path())?;
    ensure_new(&destination)?;
    let staged_path = stage.path().to_path_buf();
    fs::rename(&staged_path, &destination)
        .context("Could not publish the backup at the requested destination")?;
    let _ = stage.keep();
    sync_directory(destination.parent().context("Destination has no parent")?)?;
    Ok(summary)
}

/// Restore a verified backup into a new directory. The backup remains unchanged;
/// a corrupt or incomplete restore is discarded with its temporary staging area.
pub(crate) fn restore(backup: &Path, destination: &Path) -> Result<Summary> {
    let backup = fs::canonicalize(backup).context("Could not locate the backup directory")?;
    anyhow::ensure!(backup.is_dir(), "Backup path is not a directory");
    let destination = new_destination(destination)?;
    anyhow::ensure!(
        !destination.starts_with(&backup),
        "Restore destination cannot be inside the backup"
    );
    ensure_new(&destination)?;

    let entries = read_manifest(&backup)?;
    validate_entries(&entries)?;
    validate_inventory(&backup, &entries)?;

    let stage = tempfile::Builder::new()
        .prefix(".moonmail-restore-")
        .tempdir_in(destination.parent().context("Destination has no parent")?)?;
    create_private_dir_all(stage.path())?;
    for entry in &entries {
        if entry.kind == EntryKind::Directory {
            let path = stage.path().join(safe_relative(&entry.path)?);
            create_private_dir_all(&path)?;
        }
    }
    for entry in &entries {
        if entry.kind == EntryKind::File {
            let relative = safe_relative(&entry.path)?;
            let source = backup.join(&relative);
            let target = stage.path().join(&relative);
            let (bytes, digest) = copy_hashed(&source, &target)?;
            anyhow::ensure!(
                Some(bytes) == entry.bytes && Some(digest) == entry.sha256,
                "Backup file failed its size or SHA-256 check: {}",
                entry.path
            );
        }
    }
    validate_database(&stage.path().join("archive.sqlite3"))?;
    sync_directory_tree(stage.path())?;
    ensure_new(&destination)?;
    let staged_path = stage.path().to_path_buf();
    fs::rename(&staged_path, &destination)
        .context("Could not publish the restored archive at the requested destination")?;
    let _ = stage.keep();
    sync_directory(destination.parent().context("Destination has no parent")?)?;
    summary(&entries, destination)
}

fn summary(entries: &[Entry], destination: PathBuf) -> Result<Summary> {
    let bytes = entries.iter().try_fold(0_u64, |total, entry| {
        total
            .checked_add(entry.bytes.unwrap_or(0))
            .context("Archive size exceeds supported limits")
    })?;
    Ok(Summary {
        files: entries
            .iter()
            .filter(|entry| entry.kind == EntryKind::File)
            .count(),
        bytes,
        destination,
    })
}

fn new_destination(path: &Path) -> Result<PathBuf> {
    let absolute = std::path::absolute(path)?;
    let name = absolute
        .file_name()
        .context("Destination must name a new directory")?;
    anyhow::ensure!(
        name != "." && name != "..",
        "Destination must name a new directory"
    );
    let parent = absolute.parent().context("Destination has no parent")?;
    let parent = if parent.as_os_str().is_empty() {
        std::env::current_dir()?
    } else {
        fs::canonicalize(parent).context("Destination parent must already exist")?
    };
    anyhow::ensure!(parent.is_dir(), "Destination parent is not a directory");
    Ok(parent.join(name))
}

fn ensure_new(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(_) => bail!(
            "Destination already exists; Moonmail never overwrites it: {}",
            path.display()
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).context("Could not inspect destination"),
    }
}

fn copy_tree(
    source: &Path,
    destination: &Path,
    relative: &Path,
    entries: &mut Vec<Entry>,
) -> Result<()> {
    let mut children = fs::read_dir(source)
        .with_context(|| format!("Could not list archive directory {}", source.display()))?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<std::io::Result<Vec<_>>>()?;
    children.sort_by(|left, right| left.file_name().cmp(&right.file_name()));

    for child in children {
        let name = child.file_name().context("Archive entry has no filename")?;
        if relative.as_os_str().is_empty() && name == "app.lock" {
            continue;
        }
        anyhow::ensure!(
            !(relative.as_os_str().is_empty() && name == MANIFEST),
            "Archive contains the reserved backup manifest name"
        );
        let child_relative = if relative.as_os_str().is_empty() {
            PathBuf::from(name)
        } else {
            relative.join(name)
        };
        let path = relative_string(&child_relative)?;
        let metadata = fs::symlink_metadata(&child)
            .with_context(|| format!("Could not inspect archive entry {path}"))?;
        let target = destination.join(&child_relative);
        if metadata.file_type().is_dir() {
            create_private_dir(&target)?;
            entries.push(Entry {
                path,
                kind: EntryKind::Directory,
                bytes: None,
                sha256: None,
            });
            copy_tree(&child, destination, &child_relative, entries)?;
        } else if metadata.file_type().is_file() {
            let (bytes, sha256) = copy_hashed(&child, &target)?;
            entries.push(Entry {
                path,
                kind: EntryKind::File,
                bytes: Some(bytes),
                sha256: Some(sha256),
            });
        } else {
            bail!("Archive contains a symlink or unsupported entry: {path}");
        }
    }
    Ok(())
}

fn copy_hashed(source: &Path, destination: &Path) -> Result<(u64, String)> {
    let metadata = fs::symlink_metadata(source)?;
    anyhow::ensure!(
        metadata.file_type().is_file(),
        "Expected a regular file: {}",
        source.display()
    );
    let mut input = File::open(source)?;
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(destination)
        .with_context(|| format!("Could not create {}", destination.display()))?;
    set_private_file(destination)?;
    let mut hasher = Sha256::new();
    let mut bytes = 0_u64;
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let count = input.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        output.write_all(&buffer[..count])?;
        hasher.update(&buffer[..count]);
        bytes = bytes
            .checked_add(count as u64)
            .context("File size exceeds supported limits")?;
    }
    output.sync_all()?;
    anyhow::ensure!(
        bytes == metadata.len(),
        "Archive file changed while being copied: {}",
        source.display()
    );
    let digest = hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    Ok((bytes, digest))
}

fn write_manifest(root: &Path, entries: &[Entry]) -> Result<()> {
    let manifest = Manifest {
        format: "moonmail-archive-backup".into(),
        version: 1,
        entries: entries.to_vec(),
    };
    let bytes = serde_json::to_vec_pretty(&manifest)?;
    anyhow::ensure!(
        bytes.len() as u64 <= MANIFEST_LIMIT,
        "Archive has too many entries for a supported backup manifest"
    );
    let path = root.join(MANIFEST);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)?;
    set_private_file(&path)?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    Ok(())
}

fn read_manifest(root: &Path) -> Result<Vec<Entry>> {
    let path = root.join(MANIFEST);
    let metadata = fs::symlink_metadata(&path).context("Backup has no completion manifest")?;
    anyhow::ensure!(
        metadata.file_type().is_file() && metadata.len() <= MANIFEST_LIMIT,
        "Backup manifest is not a regular file or is too large"
    );
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    File::open(path)?
        .take(MANIFEST_LIMIT + 1)
        .read_to_end(&mut bytes)?;
    anyhow::ensure!(
        bytes.len() as u64 <= MANIFEST_LIMIT,
        "Backup manifest is too large"
    );
    let manifest: Manifest = serde_json::from_slice(&bytes).context("Invalid backup manifest")?;
    anyhow::ensure!(
        manifest.format == "moonmail-archive-backup" && manifest.version == 1,
        "Unsupported Moonmail backup format"
    );
    Ok(manifest.entries)
}

fn validate_entries(entries: &[Entry]) -> Result<()> {
    let mut previous: Option<&str> = None;
    let mut by_path = BTreeMap::new();
    for entry in entries {
        let _ = safe_relative(&entry.path)?;
        anyhow::ensure!(
            entry.path != MANIFEST && entry.path != "app.lock",
            "Backup manifest contains a reserved path"
        );
        anyhow::ensure!(
            previous.is_none_or(|old| old < entry.path.as_str()),
            "Backup manifest paths are duplicated or out of order"
        );
        previous = Some(&entry.path);
        match entry.kind {
            EntryKind::Directory => anyhow::ensure!(
                entry.bytes.is_none() && entry.sha256.is_none(),
                "Directory entry has file metadata"
            ),
            EntryKind::File => {
                let digest = entry
                    .sha256
                    .as_deref()
                    .context("File entry has no SHA-256")?;
                anyhow::ensure!(
                    digest.len() == 64
                        && digest
                            .bytes()
                            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)),
                    "Invalid SHA-256 in backup manifest"
                );
                anyhow::ensure!(entry.bytes.is_some(), "File entry has no size");
            },
        }
        by_path.insert(entry.path.as_str(), &entry.kind);
    }
    anyhow::ensure!(
        matches!(by_path.get("archive.sqlite3"), Some(EntryKind::File)),
        "Backup does not contain archive.sqlite3"
    );
    for entry in entries {
        let mut parent = safe_relative(&entry.path)?;
        while let Some(path) = parent.parent() {
            if path.as_os_str().is_empty() {
                break;
            }
            let name = relative_string(path)?;
            anyhow::ensure!(
                matches!(by_path.get(name.as_str()), Some(EntryKind::Directory)),
                "Backup manifest is missing parent directory {name}"
            );
            parent = path.to_path_buf();
        }
    }
    Ok(())
}

fn validate_inventory(root: &Path, expected: &[Entry]) -> Result<()> {
    let mut actual = Vec::new();
    inventory_tree(root, Path::new(""), &mut actual)?;
    actual.sort_by(|left: &Entry, right| left.path.cmp(&right.path));
    anyhow::ensure!(
        actual.len() == expected.len(),
        "Backup contains missing or unlisted files"
    );
    for (actual, expected) in actual.iter().zip(expected) {
        anyhow::ensure!(
            actual.path == expected.path
                && actual.kind == expected.kind
                && actual.bytes == expected.bytes,
            "Backup inventory does not match its manifest"
        );
    }
    Ok(())
}

fn inventory_tree(root: &Path, relative: &Path, entries: &mut Vec<Entry>) -> Result<()> {
    let mut children = fs::read_dir(root)
        .with_context(|| format!("Could not list backup directory {}", root.display()))?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<std::io::Result<Vec<_>>>()?;
    children.sort_by(|left, right| left.file_name().cmp(&right.file_name()));
    for child in children {
        let name = child.file_name().context("Backup entry has no filename")?;
        if relative.as_os_str().is_empty() && name == MANIFEST {
            continue;
        }
        let child_relative = if relative.as_os_str().is_empty() {
            PathBuf::from(name)
        } else {
            relative.join(name)
        };
        let path = relative_string(&child_relative)?;
        let metadata = fs::symlink_metadata(&child)?;
        if metadata.file_type().is_dir() {
            entries.push(Entry {
                path,
                kind: EntryKind::Directory,
                bytes: None,
                sha256: None,
            });
            inventory_tree(&child, &child_relative, entries)?;
        } else if metadata.file_type().is_file() {
            entries.push(Entry {
                path,
                kind: EntryKind::File,
                bytes: Some(metadata.len()),
                sha256: None,
            });
        } else {
            bail!("Backup contains a symlink or unsupported entry: {path}");
        }
    }
    Ok(())
}

fn safe_relative(value: &str) -> Result<PathBuf> {
    anyhow::ensure!(
        !value.is_empty() && !value.starts_with('/') && !value.contains('\\'),
        "Invalid path in backup manifest"
    );
    let path = Path::new(value);
    let components = path.components().collect::<Vec<_>>();
    anyhow::ensure!(
        !components.is_empty()
            && components
                .iter()
                .all(|part| matches!(part, Component::Normal(_))),
        "Invalid path in backup manifest"
    );
    anyhow::ensure!(
        relative_string(path)? == value,
        "Non-canonical path in backup manifest"
    );
    Ok(path.to_path_buf())
}

fn relative_string(path: &Path) -> Result<String> {
    let value = path
        .to_str()
        .context("Archive contains a non-UTF-8 path that cannot be backed up")?;
    anyhow::ensure!(
        !value.is_empty() && !value.starts_with('/') && !value.contains('\\'),
        "Archive contains a non-portable path"
    );
    Ok(value.to_owned())
}

fn validate_database(path: &Path) -> Result<()> {
    let wal = sidecar_path(path, "-wal");
    let shm = sidecar_path(path, "-shm");
    let had_wal = wal.exists();
    let had_shm = shm.exists();
    let check = (|| -> Result<()> {
        let connection = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .with_context(|| format!("Could not open archive database {}", path.display()))?;
        let result: String =
            connection.pragma_query_value(None, "integrity_check", |row| row.get(0))?;
        anyhow::ensure!(
            result == "ok",
            "Archive database failed SQLite integrity_check"
        );
        Ok(())
    })();
    // A read-only WAL connection can create a transient SHM file. Do not let
    // the verifier silently add files that are absent from the backup manifest.
    if !had_shm {
        remove_if_present(&shm)?;
    }
    if !had_wal {
        remove_if_present(&wal)?;
    }
    check
}

fn sidecar_path(database: &Path, suffix: &str) -> PathBuf {
    let mut name = database.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

fn remove_if_present(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).with_context(|| format!("Could not remove {}", path.display())),
    }
}

fn create_private_dir(path: &Path) -> Result<()> {
    fs::create_dir(path).with_context(|| format!("Could not create {}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn create_private_dir_all(path: &Path) -> Result<()> {
    fs::create_dir_all(path).with_context(|| format!("Could not create {}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn set_private_file(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

fn sync_directory(path: &Path) -> Result<()> {
    #[cfg(unix)]
    File::open(path)?.sync_all()?;
    Ok(())
}

fn sync_directory_tree(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            let metadata = fs::symlink_metadata(entry.path())?;
            if metadata.file_type().is_dir() {
                sync_directory_tree(&entry.path())?;
            }
        }
        sync_directory(path)?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn archive(root: &Path) -> Result<()> {
        drop(moonmail_store::Archive::open(root)?);
        fs::create_dir_all(root.join("messages/a1"))?;
        fs::write(
            root.join(format!("messages/a1/a1{}.eml", "0".repeat(62))),
            b"fixture MIME",
        )?;
        fs::create_dir_all(root.join("attachments"))?;
        fs::write(root.join("attachments/draft.bin"), b"fixture attachment")?;
        fs::write(root.join("preferences.json"), br#"{"font_size":12}"#)?;
        fs::write(root.join("account.json"), br#"{"accounts":[]}"#)?;
        fs::write(root.join("app.lock"), b"ignored lock marker")?;
        Ok(())
    }

    #[test]
    fn backup_and_restore_verify_all_files_and_keep_destinations_private() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let source = temp.path().join("archive");
        let backup_path = temp.path().join("backup");
        let restored = temp.path().join("restored");
        archive(&source)?;

        let made = backup(&source, &backup_path)?;
        assert!(made.files >= 4);
        assert!(backup_path.join(MANIFEST).is_file());
        assert!(!backup_path.join("app.lock").exists());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&backup_path)?.permissions().mode() & 0o777,
                0o700
            );
            assert_eq!(
                fs::metadata(backup_path.join("preferences.json"))?
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }

        let restored_summary = restore(&backup_path, &restored)?;
        assert_eq!(made.files, restored_summary.files);
        assert_eq!(
            fs::read(restored.join("preferences.json"))?,
            br#"{"font_size":12}"#
        );
        assert_eq!(
            fs::read(restored.join("attachments/draft.bin"))?,
            b"fixture attachment"
        );
        assert!(!restored.join(MANIFEST).exists());
        assert!(!restored.join("app.lock").exists());
        validate_database(&restored.join("archive.sqlite3"))?;
        Ok(())
    }

    #[test]
    fn refuses_existing_backup_and_restore_destinations() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let source = temp.path().join("archive");
        let existing = temp.path().join("existing");
        archive(&source)?;
        fs::create_dir(&existing)?;
        fs::write(existing.join("keep"), b"untouched")?;
        assert!(backup(&source, &existing).is_err());
        assert_eq!(fs::read(existing.join("keep"))?, b"untouched");

        let backup_path = temp.path().join("backup");
        backup(&source, &backup_path)?;
        assert!(restore(&backup_path, &existing).is_err());
        assert_eq!(fs::read(existing.join("keep"))?, b"untouched");
        Ok(())
    }

    #[test]
    fn rejects_tampered_backup_without_publishing_a_restore() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let source = temp.path().join("archive");
        let backup_path = temp.path().join("backup");
        let restored = temp.path().join("restored");
        archive(&source)?;
        backup(&source, &backup_path)?;

        fs::write(backup_path.join("preferences.json"), br#"{"font_size":13}"#)?;
        assert!(restore(&backup_path, &restored).is_err());
        assert!(!restored.exists());
        Ok(())
    }

    #[test]
    fn rejects_manifest_path_traversal_before_writing_files() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let source = temp.path().join("archive");
        let backup_path = temp.path().join("backup");
        let restored = temp.path().join("restored");
        archive(&source)?;
        backup(&source, &backup_path)?;

        let path = backup_path.join(MANIFEST);
        let mut manifest: serde_json::Value = serde_json::from_slice(&fs::read(&path)?)?;
        manifest["entries"][0]["path"] = "../outside".into();
        fs::write(path, serde_json::to_vec(&manifest)?)?;
        assert!(restore(&backup_path, &restored).is_err());
        assert!(!temp.path().join("outside").exists());
        assert!(!restored.exists());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlinks_in_the_archive() -> Result<()> {
        use std::os::unix::fs::symlink;

        let temp = tempfile::tempdir()?;
        let source = temp.path().join("archive");
        let backup_path = temp.path().join("backup");
        archive(&source)?;
        symlink("preferences.json", source.join("linked-preferences"))?;
        assert!(backup(&source, &backup_path).is_err());
        assert!(!backup_path.exists());
        Ok(())
    }
}
