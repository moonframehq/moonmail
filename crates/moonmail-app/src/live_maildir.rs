//! Polling coalesces deliveries and rename bursts on one connection-owning worker.
use {
    anyhow::{Context, Result, ensure},
    inventory::{Entry, Inventory, fingerprint, identity},
    moonmail_mime::StalwartParser,
    moonmail_store::{
        Archive, ArchiveWriterHandle, FileBlobs, IncomingMessage, MaildirAccount, MaildirFile,
        MaildirLocation, StoredMime,
    },
    std::{
        collections::{HashMap, HashSet},
        fs,
        path::Path,
    },
};
mod delivery;
mod inventory;
mod matching;
mod worker;
use delivery::{read_delivery, write_flags};
pub use worker::Worker;

#[cfg(test)]
pub fn attach(root: &Path, path: &Path) -> Result<()> {
    let (canonical, device) = validate_attach(root, path)?;
    Archive::open(root)?.register_maildir(&canonical, &device)?;
    Ok(())
}

pub fn attach_with_writer(root: &Path, path: &Path, writer: &ArchiveWriterHandle) -> Result<()> {
    let (canonical, device) = validate_attach(root, path)?;
    writer.write_high_labeled("register_maildir", move |archive| {
        archive.register_maildir(&canonical, &device)
    })?;
    Ok(())
}

fn validate_attach(root: &Path, path: &Path) -> Result<(String, String)> {
    let path = path.canonicalize()?;
    let archive = root.canonicalize()?;
    ensure!(
        !path.starts_with(&archive) && !archive.starts_with(&path),
        "Choose a Maildir outside the archive"
    );
    let device = identity(&fs::metadata(&path)?);
    ensure!(
        !Inventory::read(&path, &device)?.folders.is_empty(),
        "No complete Maildir found"
    );
    let canonical = path
        .to_str()
        .context("Maildir path must be UTF-8")?
        .to_owned();
    Ok((canonical, device))
}

#[cfg(test)]
fn reconcile(archive: &mut Archive, blobs: &FileBlobs, account: &MaildirAccount) -> Result<bool> {
    let scan = Inventory::read(Path::new(&account.root), &account.device)?;
    let mut folders = HashMap::new();
    let previous = archive.maildir_folders(&account.account)?;
    let mut removed = Vec::new();
    for (name, (id, relative)) in &previous {
        if !scan.folders.contains_key(name) {
            // A removed mailbox disappears as a directory. If the path is
            // still there but its Maildir structure is gone, retry intact.
            inventory::confirm_removed(&account.root, relative)?;
            removed.push(*id);
        }
    }
    let mut changed = !removed.is_empty();
    for (name, relative) in &scan.folders {
        let id = match previous.get(name) {
            Some((id, old)) if old == relative => *id,
            _ => {
                changed = true;
                archive.ensure_maildir_folder(&account.account, name, relative)?
            },
        };
        folders.insert(name.clone(), id);
    }
    let old = archive.maildir_files(&account.account)?;
    let entries = &scan.entries;
    let matching::Matches {
        pairs,
        mut used,
        candidates,
    } = matching::match_entries(entries, &old, &folders);
    let mut observations = Vec::new();
    let parser = StalwartParser::default();
    for (i, (entry, matched)) in entries.iter().zip(pairs).enumerate() {
        let mut delivery = None;
        let mut matched = matched;
        if matched.is_none() {
            let (raw, timestamp) = read_delivery(entry)?;
            if let Some(j) = candidates[i]
                && moonmail_store::content_digest(&raw) == old[j].blob
            {
                used.insert(j);
                matched = Some(j);
            } else {
                delivery = Some((raw, timestamp));
            }
        }
        let mailbox = folders[&entry.folder];
        let seen = entry.flags.contains('S');
        let star = entry.flags.contains('F');
        if let Some(j) = matched {
            let file = &old[j];
            let desired = (
                file.want_seen.unwrap_or(seen),
                file.want_star.unwrap_or(star),
            );
            if file.mailbox == mailbox
                && file.location.stem == entry.stem
                && file.location.fingerprint == entry.fingerprint
                && file.seen == seen
                && file.starred == star
                && file.want_seen.is_none()
                && file.want_star.is_none()
            {
                continue;
            }
            observations.push((file, entry, mailbox, desired, desired != (seen, star)));
        } else if let Some((raw, received_at)) = delivery {
            archive.ingest_maildir(
                &parser,
                blobs,
                IncomingMessage {
                    account: &account.account,
                    mailbox,
                    origin: &uuid::Uuid::new_v4().to_string(),
                    epoch: 0,
                    uid: None,
                    seen,
                    starred: star,
                    received_at,
                    raw: &raw,
                },
                &MaildirLocation {
                    stem: entry.stem.clone(),
                    fingerprint: entry.fingerprint.clone(),
                },
            )?;
        }
        changed = true;
    }
    let missing = old
        .iter()
        .enumerate()
        .filter_map(|(i, f)| (!used.contains(&i)).then_some(f))
        .collect::<Vec<_>>();
    if !missing.is_empty() || !removed.is_empty() {
        scan.validate()?;
        archive.prune_maildir(&missing, &removed)?;
        changed = true;
    }
    for (file, entry, mailbox, desired, rename) in observations {
        if rename {
            write_flags(entry, desired)?;
        } else {
            ensure!(
                fingerprint(&fs::symlink_metadata(&entry.path)?) == entry.fingerprint,
                "Maildir entry changed before observation"
            );
        }
        archive.observe_maildir(
            file,
            mailbox,
            &MaildirLocation {
                stem: entry.stem.clone(),
                fingerprint: entry.fingerprint.clone(),
            },
            desired.0,
            desired.1,
        )?;
    }
    Ok(changed)
}

/// Reconcile a live Maildir using a read-only `Archive` for reads, preparing
/// `StoredMime` off-writer, and routing all commits through `writer` (`write_low`).
fn reconcile_with_writer(
    reader: &Archive,
    writer: &ArchiveWriterHandle,
    blobs: &FileBlobs,
    account: &MaildirAccount,
) -> Result<bool> {
    let scan = Inventory::read(Path::new(&account.root), &account.device)?;
    let mut folders = HashMap::new();
    let previous = reader.maildir_folders(&account.account)?;
    let mut removed = Vec::new();
    for (name, (id, relative)) in &previous {
        if !scan.folders.contains_key(name) {
            inventory::confirm_removed(&account.root, relative)?;
            removed.push(*id);
        }
    }
    let mut changed = !removed.is_empty();
    for (name, relative) in &scan.folders {
        let id = match previous.get(name) {
            Some((id, old)) if old == relative => *id,
            _ => {
                changed = true;
                let acct = account.account.clone();
                let name_owned = name.clone();
                let rel_owned = relative.clone();
                writer.write_low_labeled("maildir_folder", move |archive| {
                    archive.ensure_maildir_folder(&acct, &name_owned, &rel_owned)
                })?
            },
        };
        folders.insert(name.clone(), id);
    }
    let old = reader.maildir_files(&account.account)?;
    let entries = &scan.entries;
    let matching::Matches {
        pairs,
        mut used,
        candidates,
    } = matching::match_entries(entries, &old, &folders);
    let mut observations = Vec::new();
    let parser = StalwartParser::default();
    for (i, (entry, matched)) in entries.iter().zip(pairs).enumerate() {
        let mut delivery = None;
        let mut matched = matched;
        if matched.is_none() {
            let (raw, timestamp) = read_delivery(entry)?;
            if let Some(j) = candidates[i]
                && moonmail_store::content_digest(&raw) == old[j].blob
            {
                used.insert(j);
                matched = Some(j);
            } else {
                delivery = Some((raw, timestamp));
            }
        }
        let mailbox = folders[&entry.folder];
        let seen = entry.flags.contains('S');
        let star = entry.flags.contains('F');
        if let Some(j) = matched {
            let file = &old[j];
            let desired = (
                file.want_seen.unwrap_or(seen),
                file.want_star.unwrap_or(star),
            );
            if file.mailbox == mailbox
                && file.location.stem == entry.stem
                && file.location.fingerprint == entry.fingerprint
                && file.seen == seen
                && file.starred == star
                && file.want_seen.is_none()
                && file.want_star.is_none()
            {
                continue;
            }
            observations.push((file, entry, mailbox, desired, desired != (seen, star)));
        } else if let Some((raw, received_at)) = delivery {
            let stored = StoredMime::prepare(&parser, blobs, &raw)?;
            let acct = account.account.clone();
            let origin = uuid::Uuid::new_v4().to_string();
            let location = MaildirLocation {
                stem: entry.stem.clone(),
                fingerprint: entry.fingerprint.clone(),
            };
            writer.write_low_labeled("maildir_ingest", move |archive| {
                archive.ingest_stored_maildir(
                    IncomingMessage {
                        account: &acct,
                        mailbox,
                        origin: &origin,
                        epoch: 0,
                        uid: None,
                        seen,
                        starred: star,
                        received_at,
                        raw: stored,
                    },
                    &location,
                )
            })?;
        }
        changed = true;
    }
    let missing: Vec<MaildirFile> = old
        .iter()
        .enumerate()
        .filter(|(i, _)| !used.contains(i))
        .map(|(_, f)| f.clone())
        .collect();
    if !missing.is_empty() || !removed.is_empty() {
        scan.validate()?;
        writer.write_low_labeled("maildir_prune", move |archive| {
            let refs: Vec<&MaildirFile> = missing.iter().collect();
            archive.prune_maildir(&refs, &removed)
        })?;
        changed = true;
    }
    for (file, entry, mailbox, desired, rename) in observations {
        if rename {
            write_flags(entry, desired)?;
        } else {
            ensure!(
                fingerprint(&fs::symlink_metadata(&entry.path)?) == entry.fingerprint,
                "Maildir entry changed before observation"
            );
        }
        let file_owned = file.clone();
        let location = MaildirLocation {
            stem: entry.stem.clone(),
            fingerprint: entry.fingerprint.clone(),
        };
        writer.write_low_labeled("maildir_observe", move |archive| {
            archive.observe_maildir(&file_owned, mailbox, &location, desired.0, desired.1)
        })?;
    }
    Ok(changed)
}

#[cfg(test)]
mod tests;
