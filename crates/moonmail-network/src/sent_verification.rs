//! Recover and observe an accepted submission using only IMAP.
use {
    crate::{Account, Auth, Error, IncomingMail, Keychain, Result, RustImap, Transport},
    mailparse::MailHeaderMap,
    moonmail_core::{BlobStore, MailboxRole},
    moonmail_store::{Archive, FileBlobs},
    std::path::Path,
};

/// Entry point for an explicit Outbox repair, also safe beside the running app.
/// An older server-managed item may start a single filing attempt.
pub fn repair_sent_copy(root: &Path, id: i64) -> Result<()> {
    let archive = Archive::open(root)?;
    let item = archive.outbox_item(id)?;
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
    let secret = Auth::new(Keychain).credentials_for(&account)?;
    let mut incoming = RustImap::connect(&account, &secret)?;
    archive.request_sent_verification(id)?;
    verify_sent_copy(&mut incoming, &account, &archive, &FileBlobs::new(root), id)
}

/// Find the frozen Message-ID in the live Sent folder. An acknowledged or
/// uncertain APPEND can only be observed, even after a process restart.
pub fn verify_sent_copy(
    incoming: &mut RustImap,
    account: &Account,
    archive: &Archive,
    blobs: &FileBlobs,
    id: i64,
) -> Result<()> {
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
    incoming.session.examine(&folder)?;
    if matching_copy(incoming, &message_id)? {
        return archive.observed_sent_copy(id, &folder).map_err(Into::into);
    }
    if !matches!(item.sent_copy_state.as_str(), "pending" | "verify") {
        return Err(Error::Invalid(
            "No matching Sent copy is currently visible. A previous filing attempt cannot be repeated automatically.",
        ));
    }
    let raw = blobs.get(&item.blob)?;
    if !archive.claim_sent_copy(id, &folder)? {
        return if archive.outbox_item(id)?.sent_copy_state == "verified" {
            Ok(())
        } else {
            Err(Error::Invalid(
                "Sent copy state changed during verification; check Outbox",
            ))
        };
    }
    if let Err(error) = incoming.append_sent(&folder, &raw) {
        archive.sent_copy_result(
            id,
            "unknown",
            "IMAP filing outcome unknown; check Sent before any further action",
        )?;
        return Err(error);
    }
    archive.sent_copy_result(id, "confirm", "Filed on server; awaiting read-back")?;
    incoming.session.examine(&folder)?;
    if !matching_copy(incoming, &message_id)? {
        return Err(Error::Invalid(
            "Server acknowledged filing; the Sent copy is awaiting verification",
        ));
    }
    Ok(archive.observed_sent_copy(id, &folder)?)
}

fn matching_copy(incoming: &mut RustImap, message_id: &str) -> Result<bool> {
    let uids = incoming
        .session
        .uid_search(format!("HEADER Message-ID \"{message_id}\""))?;
    let mut matches = uids.into_iter();
    let Some(uid) = matches.next() else {
        return Ok(false);
    };
    if matches.next().is_some() {
        return Err(Error::Invalid(
            "Multiple copies match in Sent; inspect the folder",
        ));
    }
    // HEADER search is substring-based. Read back the actual header from the
    // matched UID in the same selected mailbox before recording verification.
    let fetched = incoming
        .session
        .uid_fetch(uid.to_string(), "(UID RFC822.HEADER)")?;
    let raw = fetched
        .iter()
        .find(|f| f.uid == Some(uid))
        .and_then(|f| f.header())
        .ok_or(Error::Invalid("Sent copy disappeared during verification"))?;
    let (headers, _) = mailparse::parse_headers(raw)
        .map_err(|_| Error::Invalid("Unreadable headers in Sent copy"))?;
    if headers.get_all_values("Message-ID") != [message_id] {
        return Err(Error::Invalid(
            "The Sent search result had a different Message-ID",
        ));
    }
    Ok(true)
}
