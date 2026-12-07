use {
    mailparse::MailHeaderMap,
    moonmail_core::{BlobStore, MailRepository, MimeParser},
    moonmail_mime::{StalwartParser, delivered_to_addresses},
    moonmail_network::{
        Account, ReplyMode, choose_identity, choose_identity_for_account,
        compose_reply_for_account, compose_reply_with_identities, insert_signature,
        is_pattern_identity, prepare_message,
    },
    moonmail_store::{Archive, Draft, FileBlobs, Identity, IncomingMessage},
};
type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

fn identity() -> Identity {
    Identity {
        id: "work".into(),
        account: "me@example.org".into(),
        name: "Élodie, Work".into(),
        address: "work@example.org".into(),
        reply_to: "replies@example.org".into(),
        signature: "Élodie\nDesign team".into(),
        is_default: true,
    }
}

#[test]
fn identity_snapshot_survives_edit_delete_restore_and_uses_alias_envelope_with_one_from_header()
-> Result {
    let dir = tempfile::tempdir()?;
    let mut archive = Archive::open(dir.path())?;
    let account = Account::fastmail("me@example.org")?;
    let identity = identity();
    archive.save_identity(&identity)?;
    let mut draft = Draft {
        id: "draft".into(),
        account: account.email.clone(),
        identity: Some(identity.clone()),
        recipients: "peer@example.org".into(),
        body: "My edited text".into(),
        ..Default::default()
    };
    insert_signature(&mut draft);
    archive.save_draft(&draft)?;
    let mut changed = identity.clone();
    changed.name = "Changed".into();
    changed.signature = "New signature".into();
    archive.save_identity(&changed)?;
    archive.delete_identity(&account.email, &identity.id)?;
    drop(archive);
    let mut archive = Archive::open(dir.path())?;
    let saved = archive.draft(&draft.id)?.ok_or("missing draft")?;
    assert_eq!(saved.body, draft.body);
    assert_eq!(
        saved.identity.as_ref().ok_or("missing identity")?.name,
        identity.name
    );
    let (raw, envelope) = prepare_message(&account, &saved)?;
    let headers = mailparse::parse_mail(&raw)?;
    assert_eq!(headers.headers.get_all_values("From").len(), 1);
    let parsed = StalwartParser::default().parse(&raw)?;
    assert_eq!(parsed.reply_to[0].address, "replies@example.org");
    assert_eq!(parsed.from[0].address, "work@example.org");
    assert_eq!(parsed.from[0].name.as_deref(), Some("Élodie, Work"));
    let blobs = FileBlobs::new(dir.path());
    let id = archive.queue_with_message_id(
        &saved,
        &account.email,
        &blobs.put(&raw)?,
        &envelope,
        parsed.message_id.as_deref(),
    )?;
    assert_eq!(archive.outbox_item(id)?.sender, "work@example.org");
    assert_eq!(archive.outbox_item(id)?.account, "me@example.org");
    let restored = archive.restore_outbox_draft(id, "restored")?;
    assert_eq!(restored.sender(), "work@example.org");
    assert_eq!(restored.body, draft.body);
    let mut invalid = restored.clone();
    invalid.account = "other@example.org".into();
    assert!(archive.save_draft(&invalid).is_err());
    assert!(prepare_message(&Account::fastmail("other@example.org")?, &invalid).is_err());
    invalid = restored;
    invalid
        .identity
        .as_mut()
        .ok_or("missing identity")?
        .reply_to = "good@example.org\r\nBcc: injected@example.org".into();
    assert!(prepare_message(&account, &invalid).is_err());
    Ok(())
}

#[test]
fn replies_choose_explicit_addressed_identity_and_exclude_only_owned_aliases() -> Result {
    let dir = tempfile::tempdir()?;
    let mut archive = Archive::open(dir.path())?;
    let blobs = FileBlobs::new(dir.path());
    let inbox = archive.mailbox("me@example.org", "INBOX")?;
    let identities = vec![identity()];
    let raw = b"From: peer@example.org\r\nTo: work@EXAMPLE.org, Work@example.org, me@example.org\r\nCc: work+unknown@example.org, copy@example.org\r\nBcc: hidden@example.org\r\nMessage-ID: <original@example.org>\r\nSubject: Identity test\r\n\r\nOriginal text";
    let id = archive.ingest(
        &StalwartParser::default(),
        &blobs,
        IncomingMessage {
            account: "me@example.org",
            mailbox: inbox,
            origin: "original",
            epoch: 0,
            uid: None,
            seen: true,
            starred: false,
            received_at: 0,
            raw,
        },
    )?;
    let headers = archive.reply_headers(id, &StalwartParser::default(), &blobs)?;
    assert_eq!(
        choose_identity(&identities, "me@example.org", Some(&headers))
            .ok_or("missing chosen identity")?
            .id,
        "work"
    );
    assert!(choose_identity(&identities, "other@example.org", Some(&headers)).is_none());
    let reply = compose_reply_with_identities(
        &archive.detail(id)?,
        headers.clone(),
        "me@example.org",
        ReplyMode::All,
        &identities,
    )?;
    assert_eq!(reply.recipients, "peer@example.org, Work@example.org");
    assert_eq!(reply.cc, "work+unknown@example.org, copy@example.org");
    assert!(reply.bcc.is_empty());
    let mut own = headers;
    own.addresses.from[0].address = "work@EXAMPLE.org".into();
    own.addresses.reply_to = vec![moonmail_core::MailboxAddress {
        name: None,
        address: "replies@example.org".into(),
    }];
    own.addresses.to[0].address = "peer@example.org".into();
    let reply = compose_reply_with_identities(
        &archive.detail(id)?,
        own,
        "me@example.org",
        ReplyMode::Sender,
        &identities,
    )?;
    assert!(reply.recipients.starts_with("peer@example.org"));
    assert!(!reply.recipients.contains("work@EXAMPLE.org"));
    Ok(())
}

#[test]
fn address_pattern_selects_matching_from_and_excludes_pattern_addresses_on_reply() -> Result {
    let dir = tempfile::tempdir()?;
    let mut archive = Archive::open(dir.path())?;
    let blobs = FileBlobs::new(dir.path());
    let inbox = archive.mailbox("fabien@pen.so", "INBOX")?;
    let mut account = Account::fastmail("fabien@pen.so")?;
    account.name = "Fabien Penso".into();
    account.address_pattern = r"*@pen\.so".into();
    account.validate()?;

    let explicit = Identity {
        id: "work".into(),
        account: "fabien@pen.so".into(),
        name: "Fabien Work".into(),
        address: "work@pen.so".into(),
        reply_to: "team@pen.so".into(),
        signature: "Work sig".into(),
        is_default: false,
    };
    let identities = vec![explicit.clone()];

    // Incoming message addressed to a catch-all alias on @pen.so.
    let raw = b"From: alice@example.org\r\nTo: github@PEN.SO, peer@example.org\r\nCc: ops@pen.so, copy@example.org\r\nMessage-ID: <m1@example.org>\r\nSubject: PR review\r\n\r\nLooks good";
    let id = archive.ingest(
        &StalwartParser::default(),
        &blobs,
        IncomingMessage {
            account: "fabien@pen.so",
            mailbox: inbox,
            origin: "m1",
            epoch: 0,
            uid: None,
            seen: true,
            starred: false,
            received_at: 0,
            raw,
        },
    )?;
    let headers = archive.reply_headers(id, &StalwartParser::default(), &blobs)?;
    let chosen = choose_identity_for_account(&account, &identities, Some(&headers), &[])
        .ok_or("missing pattern identity")?;
    assert!(is_pattern_identity(&chosen));
    assert_eq!(chosen.address, "github@pen.so");
    assert_eq!(chosen.name, "Fabien Penso");

    // Reply-All excludes all pattern-matched addresses on this account.
    let mut reply = compose_reply_for_account(
        &archive.detail(id)?,
        headers.clone(),
        &account,
        ReplyMode::All,
        &identities,
    )?;
    reply.identity = Some(chosen);
    assert_eq!(reply.recipients, "alice@example.org, peer@example.org");
    assert_eq!(reply.cc, "copy@example.org");
    let (prepared, _) = prepare_message(&account, &reply)?;
    let parsed = StalwartParser::default().parse(&prepared)?;
    assert_eq!(parsed.from[0].address, "github@pen.so");
    assert_eq!(parsed.from[0].name.as_deref(), Some("Fabien Penso"));

    // Primary address in To resolves to None (account primary) instead of skipping to Cc.
    let mut primary_headers = headers.clone();
    primary_headers.addresses.to = vec![moonmail_core::MailboxAddress {
        name: None,
        address: "fabien@pen.so".into(),
    }];
    assert!(
        choose_identity_for_account(&account, &identities, Some(&primary_headers), &[]).is_none()
    );

    // Explicit configured identity wins over the address pattern.
    let mut explicit_headers = headers.clone();
    explicit_headers.addresses.to = vec![moonmail_core::MailboxAddress {
        name: None,
        address: "work@pen.so".into(),
    }];
    let chosen_explicit =
        choose_identity_for_account(&account, &identities, Some(&explicit_headers), &[])
            .ok_or("missing explicit identity")?;
    assert_eq!(chosen_explicit.id, explicit.id);
    assert_eq!(chosen_explicit.name, "Fabien Work");

    // Bcc / mailing-list mail uses delivery headers (X-Delivered-To before Delivered-To).
    let list_raw = b"From: alice@example.org\r\nTo: dev@lists.example.org\r\nDelivered-To: fabien@pen.so\r\nX-Delivered-To: rust-list@pen.so\r\nMessage-ID: <list@example.org>\r\nSubject: RFC\r\n\r\nThoughts?";
    let list_id = archive.ingest(
        &StalwartParser::default(),
        &blobs,
        IncomingMessage {
            account: "fabien@pen.so",
            mailbox: inbox,
            origin: "list",
            epoch: 0,
            uid: None,
            seen: true,
            starred: false,
            received_at: 0,
            raw: list_raw,
        },
    )?;
    let list_headers = archive.reply_headers(list_id, &StalwartParser::default(), &blobs)?;
    let delivered = delivered_to_addresses(list_raw);
    let chosen_list =
        choose_identity_for_account(&account, &identities, Some(&list_headers), &delivered)
            .ok_or("missing delivered-to pattern identity")?;
    assert_eq!(chosen_list.address, "rust-list@pen.so");

    // Replying to one's own sent message from a pattern address targets original To and keeps From.
    let mut own = headers;
    own.addresses.from = vec![moonmail_core::MailboxAddress {
        name: None,
        address: "github@pen.so".into(),
    }];
    own.addresses.to = vec![moonmail_core::MailboxAddress {
        name: None,
        address: "alice@example.org".into(),
    }];
    own.addresses.cc = vec![moonmail_core::MailboxAddress {
        name: None,
        address: "ops@pen.so".into(),
    }];
    let own_chosen = choose_identity_for_account(&account, &identities, Some(&own), &[])
        .ok_or("missing own pattern identity")?;
    assert_eq!(own_chosen.address, "github@pen.so");
    let own_reply = compose_reply_for_account(
        &archive.detail(id)?,
        own,
        &account,
        ReplyMode::All,
        &identities,
    )?;
    assert_eq!(own_reply.recipients, "alice@example.org");
    assert!(own_reply.cc.is_empty());
    Ok(())
}
