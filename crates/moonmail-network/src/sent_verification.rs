//! Recover and observe an accepted submission using only IMAP.
use {
    crate::{
        Account, Auth, Error, IncomingMail, Keychain, Result, RustImap, Transport, WriteAccess,
        store::SyncStore,
    },
    mailparse::MailHeaderMap,
    moonmail_core::{BlobStore, MailboxRole},
    moonmail_store::{Archive, ArchiveWriterHandle, FileBlobs},
    std::{collections::BTreeSet, path::Path},
};

/// Entry point for an explicit Outbox repair, also safe beside the running app.
/// An older server-managed item may start a single filing attempt.
pub fn repair_sent_copy(root: &Path, id: i64) -> Result<()> {
    let mut store = SyncStore::open(root, None)?;
    repair_sent_copy_store(root, id, &mut store)
}

/// Repair a Sent copy while routing all archive writes through `writer` (`write_high`).
pub fn repair_sent_copy_with_writer(
    root: &Path,
    id: i64,
    writer: ArchiveWriterHandle,
) -> Result<()> {
    let mut store = SyncStore::managed(root, writer)?;
    repair_sent_copy_store(root, id, &mut store)
}

fn repair_sent_copy_store(root: &Path, id: i64, store: &mut SyncStore<'_>) -> Result<()> {
    let item = store.reader().outbox_item(id)?;
    if item.state != "sent" || item.rfc_id.is_none() {
        return Err(Error::Invalid(
            "Choose an SMTP-accepted message with a tracked Message-ID",
        ));
    }
    let account = Account::load_for(root, &item.account)?
        .ok_or(Error::Invalid("Reconnect the original sending account"))?;
    if account.transport != Transport::Imap {
        return Err(Error::Invalid("This account uses JMAP; Sync to check Sent"));
    }
    // Repair may append the Sent copy.
    let access = account.write_access()?;
    let secret = Auth::new(Keychain).credentials_for(&account)?;
    let mut incoming = RustImap::connect(&account, &secret)?;
    store.write_high("request_sent_verification", move |archive| {
        archive.request_sent_verification(id)
    })?;
    match check_sent_copy_store(
        &mut incoming,
        &access,
        &account,
        store,
        &FileBlobs::new(root),
        id,
    )? {
        SentCopyCheck::Verified => Ok(()),
        SentCopyCheck::Filed => Err(Error::Invalid(
            "Server acknowledged filing; the Sent copy is awaiting verification",
        )),
        SentCopyCheck::Absent => Err(Error::Invalid(
            "No matching Sent copy is currently visible. A previous filing attempt cannot be repeated automatically.",
        )),
    }
}

/// What one check observed in the live Sent folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SentCopyCheck {
    /// Exactly one message with the frozen Message-ID is visible in Sent.
    Verified,
    /// The server acknowledged our APPEND, but the copy could not be read back yet.
    Filed,
    /// No copy is visible, and an earlier filing attempt forbids filing again.
    Absent,
}

/// How many of the newest Sent messages are read when the server's SEARCH misses
/// the copy. Stalwart 0.15.5 returns no results for `SEARCH HEADER Message-ID`
/// although the header is present, so SEARCH alone cannot prove absence.
const RECENT_SCAN: u32 = 500;
/// Only the Message-ID header is fetched while looking for a copy.
const HEADER_QUERY: &str = "(UID BODY.PEEK[HEADER.FIELDS (MESSAGE-ID)])";

/// Where a copy filed by this check should appear: the UIDPLUS APPENDUID and the
/// folder's UIDNEXT before APPEND, each paired with its UIDVALIDITY.
#[derive(Default)]
struct Hint {
    appended: Option<(u32, u32)>,
    from_uid: Option<(u32, u32)>,
}

/// Find the frozen Message-ID in the live Sent folder, filing the frozen bytes
/// once if it is absent and no earlier attempt was made. An acknowledged or
/// uncertain APPEND can only be observed, even after a process restart.
pub fn verify_sent_copy(
    incoming: &mut RustImap,
    access: &WriteAccess,
    account: &Account,
    archive: &Archive,
    blobs: &FileBlobs,
    id: i64,
) -> Result<()> {
    match check_sent_copy(incoming, access, account, archive, blobs, id)? {
        SentCopyCheck::Verified => Ok(()),
        SentCopyCheck::Filed => Err(Error::Invalid(
            "Server acknowledged filing; the Sent copy is awaiting verification",
        )),
        SentCopyCheck::Absent => Err(Error::Invalid(
            "No matching Sent copy is currently visible. A previous filing attempt cannot be repeated automatically.",
        )),
    }
}

/// Like [`verify_sent_copy`], but reports a copy that is not visible yet as an
/// outcome instead of an error, so Sync can continue with other messages.
pub fn check_sent_copy(
    incoming: &mut RustImap,
    access: &WriteAccess,
    account: &Account,
    archive: &Archive,
    blobs: &FileBlobs,
    id: i64,
) -> Result<SentCopyCheck> {
    let item = archive.outbox_item(id)?;
    if item.account != account.email || item.state != "sent" || account.transport != Transport::Imap
    {
        return Err(Error::Invalid(
            "Only an accepted message from this IMAP account can be verified",
        ));
    }
    let mid = item
        .rfc_id
        .as_deref()
        .ok_or(Error::Invalid("Outbox entry has no tracked Message-ID"))?;
    // Locally generated IDs are plain addr-specs. Never interpolate arbitrary
    // headers, controls or quote delimiters into a SEARCH command.
    if mid.is_empty()
        || mid.len() > 998
        || !mid
            .bytes()
            .all(|b| b.is_ascii_graphic() && !matches!(b, b'"' | b'\\' | b'<' | b'>'))
    {
        return Err(Error::Invalid("Invalid tracked Message-ID"));
    }

    let explicit = archive.role_override(&account.email, MailboxRole::Sent)?;
    let mut folders = incoming.folders()?.into_iter().filter(|folder| {
        folder.selectable
            && explicit.as_ref().map_or_else(
                || folder.role == Some(MailboxRole::Sent),
                |(_, name)| folder.name == *name,
            )
    });
    let folder = folders
        .next()
        .ok_or(Error::Invalid(
            "Choose an available Sent folder for this account",
        ))?
        .name;
    if folders.next().is_some() {
        return Err(Error::Invalid("Choose one Sent folder for this account"));
    }
    let message_id = format!("<{mid}>");
    let before = incoming.examine(&folder)?;
    if find_copy(incoming, &message_id, &before, &Hint::default())? {
        archive.observed_sent_copy(id, &folder)?;
        return Ok(SentCopyCheck::Verified);
    }
    if !matches!(item.sent_copy_state.as_str(), "pending" | "verify") {
        return Ok(SentCopyCheck::Absent);
    }
    // Refuse before claiming, so a mismatched connection records nothing.
    incoming.writable()?;
    let raw = blobs.get(&item.blob)?;
    if !archive.claim_sent_copy(id, &folder)? {
        return if archive.outbox_item(id)?.sent_copy_state == "verified" {
            Ok(SentCopyCheck::Verified)
        } else {
            Err(Error::Invalid(
                "Sent copy state changed during verification; check Outbox",
            ))
        };
    }
    let receipt = match incoming.append_seen(access, &folder, &raw) {
        Ok(receipt) => receipt,
        Err(error) => {
            archive.sent_copy_result(
                id,
                "unknown",
                "IMAP filing outcome unknown; check Sent before any further action",
            )?;
            return Err(error);
        },
    };
    archive.sent_copy_result(id, "confirm", "Filed on server; awaiting read-back")?;
    let hint = Hint {
        appended: match (receipt.uid_validity, receipt.uids.as_deref()) {
            (Some(epoch), Some([imap_proto::UidSetMember::Uid(uid)])) if epoch > 0 && *uid > 0 => {
                Some((epoch, *uid))
            },
            _ => None,
        },
        from_uid: before.uid_validity.zip(before.uid_next),
    };
    let after = incoming.examine(&folder)?;
    if !find_copy(incoming, &message_id, &after, &hint)? {
        return Ok(SentCopyCheck::Filed);
    }
    archive.observed_sent_copy(id, &folder)?;
    Ok(SentCopyCheck::Verified)
}

pub(crate) fn check_sent_copy_store(
    incoming: &mut RustImap,
    access: &WriteAccess,
    account: &Account,
    store: &mut SyncStore<'_>,
    blobs: &FileBlobs,
    id: i64,
) -> Result<SentCopyCheck> {
    let item = store.reader().outbox_item(id)?;
    if item.account != account.email || item.state != "sent" || account.transport != Transport::Imap
    {
        return Err(Error::Invalid(
            "Only an accepted message from this IMAP account can be verified",
        ));
    }
    let mid = item
        .rfc_id
        .as_deref()
        .ok_or(Error::Invalid("Outbox entry has no tracked Message-ID"))?;
    if mid.is_empty()
        || mid.len() > 998
        || !mid
            .bytes()
            .all(|b| b.is_ascii_graphic() && !matches!(b, b'"' | b'\\' | b'<' | b'>'))
    {
        return Err(Error::Invalid("Invalid tracked Message-ID"));
    }
    let explicit = store
        .reader()
        .role_override(&account.email, MailboxRole::Sent)?;
    let mut folders = incoming.folders()?.into_iter().filter(|folder| {
        folder.selectable
            && explicit.as_ref().map_or_else(
                || folder.role == Some(MailboxRole::Sent),
                |(_, name)| folder.name == *name,
            )
    });
    let folder = folders
        .next()
        .ok_or(Error::Invalid(
            "Choose an available Sent folder for this account",
        ))?
        .name;
    if folders.next().is_some() {
        return Err(Error::Invalid("Choose one Sent folder for this account"));
    }
    let message_id = format!("<{mid}>");
    let before = incoming.examine(&folder)?;
    if find_copy(incoming, &message_id, &before, &Hint::default())? {
        let folder_owned = folder.clone();
        store.write_high("observed_sent_copy", move |archive| {
            archive.observed_sent_copy(id, &folder_owned)
        })?;
        return Ok(SentCopyCheck::Verified);
    }
    if !matches!(item.sent_copy_state.as_str(), "pending" | "verify") {
        return Ok(SentCopyCheck::Absent);
    }
    // Refuse before claiming, so a mismatched connection records nothing.
    incoming.writable()?;
    let raw = blobs.get(&item.blob)?;
    let folder_for_claim = folder.clone();
    if !store.write_high("claim_sent_copy", move |archive| {
        archive.claim_sent_copy(id, &folder_for_claim)
    })? {
        return if store.reader().outbox_item(id)?.sent_copy_state == "verified" {
            Ok(SentCopyCheck::Verified)
        } else {
            Err(Error::Invalid(
                "Sent copy state changed during verification; check Outbox",
            ))
        };
    }
    let receipt = match incoming.append_seen(access, &folder, &raw) {
        Ok(receipt) => receipt,
        Err(error) => {
            store.write_high("sent_copy_result", move |archive| {
                archive.sent_copy_result(
                    id,
                    "unknown",
                    "IMAP filing outcome unknown; check Sent before any further action",
                )
            })?;
            return Err(error);
        },
    };
    store.write_high("sent_copy_result", move |archive| {
        archive.sent_copy_result(id, "confirm", "Filed on server; awaiting read-back")
    })?;
    let hint = Hint {
        appended: match (receipt.uid_validity, receipt.uids.as_deref()) {
            (Some(epoch), Some([imap_proto::UidSetMember::Uid(uid)])) if epoch > 0 && *uid > 0 => {
                Some((epoch, *uid))
            },
            _ => None,
        },
        from_uid: before.uid_validity.zip(before.uid_next),
    };
    let after = incoming.examine(&folder)?;
    if !find_copy(incoming, &message_id, &after, &hint)? {
        return Ok(SentCopyCheck::Filed);
    }
    store.write_high("observed_sent_copy", move |archive| {
        archive.observed_sent_copy(id, &folder)
    })?;
    Ok(SentCopyCheck::Verified)
}

/// Look for exactly one message whose Message-ID header equals `message_id` in
/// the examined folder. SEARCH is tried first; when it finds nothing, the copy
/// we filed (APPENDUID), then a bounded set of the newest messages, is read.
fn find_copy(
    incoming: &mut RustImap,
    message_id: &str,
    mailbox: &imap::types::Mailbox,
    hint: &Hint,
) -> Result<bool> {
    let session = incoming;
    let epoch = mailbox.uid_validity;
    let searched = match session.uid_search(&format!("HEADER Message-ID \"{message_id}\"")) {
        Ok(uids) => uids,
        // A server may refuse HEADER search; the scan below still applies.
        Err(imap::Error::No(_) | imap::Error::Bad(_)) => Default::default(),
        Err(error) => return Err(error.into()),
    };
    if searched.len() > 16 {
        return Err(Error::Invalid(
            "Multiple copies match in Sent; inspect the folder",
        ));
    }
    let mut found = BTreeSet::new();
    if !searched.is_empty() {
        let set = searched
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(",");
        exact(
            &session.uid_fetch(&set, HEADER_QUERY)?,
            message_id,
            0,
            &mut found,
        )?;
    }
    if found.is_empty()
        && let Some((appended_epoch, uid)) = hint.appended
        && epoch == Some(appended_epoch)
    {
        exact(
            &session.uid_fetch(&uid.to_string(), HEADER_QUERY)?,
            message_id,
            uid,
            &mut found,
        )?;
    }
    if found.is_empty() && mailbox.exists > 0 {
        match hint.from_uid {
            // Read only what arrived since our APPEND began, when that is few.
            Some((from_epoch, from))
                if epoch == Some(from_epoch)
                    && mailbox
                        .uid_next
                        .is_some_and(|next| next.saturating_sub(from) <= RECENT_SCAN) =>
            {
                exact(
                    &session.uid_fetch(&format!("{from}:*"), HEADER_QUERY)?,
                    message_id,
                    from,
                    &mut found,
                )?;
            },
            _ => {
                let first = mailbox.exists.saturating_sub(RECENT_SCAN - 1).max(1);
                exact(
                    &session.fetch_sequence(&format!("{first}:*"), HEADER_QUERY)?,
                    message_id,
                    0,
                    &mut found,
                )?;
            },
        }
    }
    match found.len() {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(Error::Invalid(
            "Multiple copies match in Sent; inspect the folder",
        )),
    }
}

/// Collect the UIDs (at or above `min_uid`) whose only Message-ID header equals
/// `message_id` exactly. HEADER search is substring-based, so every candidate
/// is read back before it counts.
fn exact(
    fetched: &imap::types::Fetches,
    message_id: &str,
    min_uid: u32,
    found: &mut BTreeSet<u32>,
) -> Result<()> {
    for fetch in fetched.iter() {
        let (Some(uid), Some(raw)) = (fetch.uid, fetch.header()) else {
            continue;
        };
        if uid < min_uid {
            continue;
        }
        let (headers, _) = mailparse::parse_headers(raw)
            .map_err(|_| Error::Invalid("Unreadable headers in Sent copy"))?;
        let values = headers.get_all_values("Message-ID");
        if let [value] = values.as_slice()
            && value.trim() == message_id
        {
            found.insert(uid);
        }
    }
    Ok(())
}
