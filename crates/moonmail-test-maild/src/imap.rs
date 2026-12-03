use {
    crate::{
        Error, Result,
        server::Shared,
        store::{ACCOUNTS, PASSWORD},
        wire::Wire,
    },
    imap_codec::{
        CommandCodec,
        decode::{CommandDecodeError, Decoder},
        imap_types::{
            command::{Command, CommandBody, FetchModifier},
            core::LiteralMode,
            fetch::{MacroOrMessageDataItemNames, MessageDataItemName},
            flag::{StoreResponse, StoreType},
            mailbox::Mailbox,
            sequence::{SeqOrUid, Sequence, SequenceSet},
            status::StatusDataItemName,
        },
    },
    std::{
        collections::{BTreeMap, BTreeSet},
        io::Write,
        sync::Arc,
    },
};

#[derive(Default)]
struct Session {
    account: Option<String>,
    selected: Option<String>,
    readonly: bool,
    observed_modseq: u64,
    observed: BTreeMap<u32, BTreeSet<String>>,
}

pub(crate) fn serve(wire: &mut Wire, shared: &Shared) -> Result {
    wire.send("* OK Moonmail ephemeral test IMAP\r\n")?;
    let mut session = Session::default();
    let mut malformed = 0;
    loop {
        let command = match command(wire, shared.limits.max_message_bytes)? {
            Ok(command) => command,
            // A syntax error is answered, not fatal (RFC 3501 7.1.5). Bound how
            // many a single session may send.
            Err(tag) => {
                malformed += 1;
                if malformed > 32 {
                    wire.send("* BYE too many malformed commands\r\n")?;
                    return Err(Error::Invalid("Too many malformed commands"));
                }
                wire.send(format!("{tag} BAD unsupported or malformed command\r\n"))?;
                continue;
            },
        };
        let tag = command.tag.as_ref();
        match &command.body {
            CommandBody::Capability => {
                wire.send(if !wire.encrypted {
                    "* CAPABILITY IMAP4rev1 STARTTLS LOGINDISABLED ID\r\n"
                } else if shared.disable_idle {
                    "* CAPABILITY IMAP4rev1 UIDPLUS MOVE CONDSTORE ID NAMESPACE UNSELECT\r\n"
                } else {
                    "* CAPABILITY IMAP4rev1 UIDPLUS MOVE CONDSTORE IDLE ID NAMESPACE UNSELECT\r\n"
                })?;
                wire.send(format!("{tag} OK capabilities\r\n"))?;
            },
            // RFC 2971: valid in any state. Client parameters are ignored.
            CommandBody::Id { .. } => wire.send(format!(
                "* ID (\"name\" \"moonmail-test-maild\" \"vendor\" \"Moonmail\")\r\n{tag} OK ID completed\r\n"
            ))?,
            CommandBody::Logout => {
                wire.send(format!("* BYE closing\r\n{tag} OK logout\r\n"))?;
                return Ok(());
            },
            CommandBody::Noop => wire.send(format!("{tag} OK noop\r\n"))?,
            CommandBody::StartTLS if !wire.encrypted && session.account.is_none() => {
                wire.send(format!("{tag} OK begin TLS\r\n"))?;
                wire.upgrade(Arc::clone(&shared.tls))?;
            },
            CommandBody::Login { username, password }
                if wire.encrypted && session.account.is_none() =>
            {
                let user = std::str::from_utf8(username.as_ref()).unwrap_or_default();
                if ACCOUNTS.contains(&user) && password.declassify().as_ref() == PASSWORD.as_bytes()
                {
                    session.account = Some(user.into());
                    wire.send(format!("{tag} OK authenticated\r\n"))?;
                } else {
                    wire.send(format!("{tag} NO authentication failed\r\n"))?;
                }
            },
            _ if session.account.is_none() => {
                wire.send(format!("{tag} NO TLS and login required\r\n"))?
            },
            CommandBody::Idle if session.selected.is_some() => {
                if shared.disable_idle {
                    wire.send(format!("{tag} NO IDLE disabled\r\n"))?;
                } else {
                    idle(wire, shared, &mut session, tag)?;
                }
            },
            _ => match note_and_execute(&command, &mut session, shared) {
                Ok(response) => wire.send(response)?,
                Err(Error::Invalid(reason)) => wire.send(format!("{tag} NO {reason}\r\n"))?,
                Err(error) => return Err(error),
            },
        }
    }
}

/// Run `command`, first noting it on the tripwire if it could change mail.
fn note_and_execute(
    command: &Command<'_>,
    session: &mut Session,
    shared: &Shared,
) -> Result<Vec<u8>> {
    use imap_codec::imap_types::fetch::{MacroOrMessageDataItemNames, MessageDataItemName};
    // A body FETCH without PEEK marks the message read on the server.
    let marks_read = matches!(
        &command.body,
        CommandBody::Fetch {
            macro_or_item_names: MacroOrMessageDataItemNames::MessageDataItemNames(items),
            ..
        } if items.iter().any(|item| matches!(
            item,
            MessageDataItemName::BodyExt { peek: false, .. }
                | MessageDataItemName::Binary { peek: false, .. }
                | MessageDataItemName::Rfc822
                | MessageDataItemName::Rfc822Text
        ))
    );
    let name = if marks_read {
        "FETCH (marks read)"
    } else {
        command.body.name()
    };
    if (marks_read
        || matches!(
            name,
            "SELECT"
                | "APPEND"
                | "STORE"
                | "COPY"
                | "MOVE"
                | "EXPUNGE"
                | "CLOSE"
                | "CREATE"
                | "DELETE"
                | "RENAME"
                | "SUBSCRIBE"
                | "UNSUBSCRIBE"
        ))
        && let Some(account) = &session.account
    {
        shared.record_change(account, name);
    }
    execute(command, session, shared)
}

fn idle(wire: &mut Wire, shared: &Shared, session: &mut Session, tag: &str) -> Result {
    use std::{sync::atomic::Ordering, time::Duration};
    let account = session
        .account
        .as_deref()
        .ok_or(Error::Invalid("Login required"))?;
    let folder = session
        .selected
        .as_deref()
        .ok_or(Error::Invalid("Select a mailbox"))?;
    wire.send("* OK starting idle\r\n+ idling\r\n")?;
    shared.idle_started.fetch_add(1, Ordering::Release);
    wire.idle_timeout(Duration::from_millis(40))?;
    let mut command = Vec::new();
    loop {
        let changed = {
            let store = shared.store()?;
            let current_folder = store.folder(account, folder)?;
            if current_folder.highest_modseq != session.observed_modseq {
                Some((current_folder.highest_modseq, folder_state(current_folder)))
            } else {
                None
            }
        };
        if let Some((modseq, current)) = changed {
            session.observed_modseq = modseq;
            if current != session.observed {
                // Descending sequence numbers stay valid as removals shift the mailbox.
                for (index, uid) in session.observed.keys().enumerate().rev() {
                    if !current.contains_key(uid) {
                        wire.send(format!("* {} EXPUNGE\r\n", index + 1))?;
                    }
                }
                if current
                    .keys()
                    .any(|uid| !session.observed.contains_key(uid))
                {
                    wire.send(format!("* {} EXISTS\r\n", current.len()))?;
                }
                for (index, (uid, flags)) in current.iter().enumerate() {
                    if session.observed.get(uid).is_some_and(|old| old != flags) {
                        let flags = flags.iter().cloned().collect::<Vec<_>>().join(" ");
                        wire.send(format!(
                            "* {} FETCH (UID {uid} FLAGS ({flags}))\r\n",
                            index + 1
                        ))?;
                    }
                }
                session.observed = current;
            }
        }
        if wire.idle_done(&mut command)? {
            wire.idle_timeout(shared.io_timeout)?;
            wire.send(format!("{tag} OK idle completed\r\n"))?;
            shared.idle_done.fetch_add(1, Ordering::Release);
            return Ok(());
        }
    }
}

fn folder_state(folder: &crate::store::Folder) -> BTreeMap<u32, BTreeSet<String>> {
    folder
        .messages
        .iter()
        .map(|m| (m.uid, m.flags.clone()))
        .collect()
}

/// The next command, or the tag of a complete but unparsable one (`*` when
/// no tag is readable). Framing errors that prevent resynchronizing still end
/// the session.
fn command(
    wire: &mut Wire,
    max_message_bytes: usize,
) -> Result<std::result::Result<Command<'static>, String>> {
    const MAX_LINE: usize = 65_536;
    let mut data = wire.line(MAX_LINE)?;
    for _ in 0..16 {
        match CommandCodec::default().decode_static(&data) {
            Ok(([], command)) => return Ok(Ok(command)),
            Err(CommandDecodeError::LiteralFound { length, mode, .. }) => {
                if data.len() + length as usize > max_message_bytes + MAX_LINE {
                    return Err(Error::Invalid("Command too large"));
                }
                if mode != LiteralMode::Sync {
                    return Err(Error::Invalid(
                        "Non-synchronizing literals are not advertised",
                    ));
                }
                wire.send("+ send literal\r\n")?;
                data.extend(wire.literal(length as usize, max_message_bytes)?);
                data.extend(wire.line(MAX_LINE)?);
            },
            _ => return Ok(Err(tag_of(&data))),
        }
    }
    Err(Error::Invalid("Too many command literals"))
}

fn tag_of(line: &[u8]) -> String {
    let tag = line
        .split(|b| b.is_ascii_whitespace())
        .next()
        .unwrap_or_default();
    if tag.is_empty()
        || tag.len() > 64
        || !tag.iter().all(|b| {
            b.is_ascii_graphic()
                && !matches!(b, b'(' | b')' | b'{' | b'%' | b'*' | b'"' | b'\\' | b'+')
        })
    {
        return "*".into();
    }
    String::from_utf8_lossy(tag).into_owned()
}

fn name(mailbox: &Mailbox<'_>) -> Result<String> {
    match mailbox {
        Mailbox::Inbox => Ok("INBOX".into()),
        Mailbox::Other(other) => std::str::from_utf8(other.as_ref())
            .map(str::to_owned)
            .map_err(|_| Error::Invalid("Fixture folder must be UTF-8")),
    }
}

const FOLDERS: [(&str, &str); 6] = [
    ("INBOX", ""),
    ("Sent", "\\Sent"),
    ("Archive", "\\Archive"),
    ("Trash", "\\Trash"),
    ("Junk", "\\Junk"),
    ("Drafts", "\\Drafts"),
];

/// Indexes of the messages a UID or sequence-number set names.
fn selection(folder: &crate::store::Folder, set: &SequenceSet, uid: bool) -> Vec<usize> {
    let largest = if uid {
        folder.messages.last().map_or(0, |m| m.uid)
    } else {
        u32::try_from(folder.messages.len()).unwrap_or(u32::MAX)
    };
    (0..folder.messages.len())
        .filter(|&index| {
            let value = if uid {
                folder.messages[index].uid
            } else {
                u32::try_from(index + 1).unwrap_or(u32::MAX)
            };
            contains(set, value, largest)
        })
        .collect()
}

/// Whether `value` is in `set`, with `*` standing for `largest`.
pub(crate) fn contains(set: &SequenceSet, value: u32, largest: u32) -> bool {
    let number = |n: &SeqOrUid| match n {
        SeqOrUid::Value(n) => n.get(),
        SeqOrUid::Asterisk => largest,
    };
    set.0.as_ref().iter().any(|s| match s {
        Sequence::Single(n) => number(n) == value,
        Sequence::Range(a, b) => {
            (number(a).min(number(b))..=number(a).max(number(b))).contains(&value)
        },
    })
}

fn execute(command: &Command<'_>, session: &mut Session, shared: &Shared) -> Result<Vec<u8>> {
    let account = session
        .account
        .as_deref()
        .ok_or(Error::Invalid("Login required"))?;
    let tag = command.tag.as_ref();
    let mut store = shared.store()?;
    let mut out = Vec::new();
    let mut code = String::new();
    match &command.body {
        CommandBody::Check if session.selected.is_some() => {},
        CommandBody::List {
            reference,
            mailbox_wildcard,
        }
        | CommandBody::Lsub {
            reference,
            mailbox_wildcard,
        } => {
            use imap_codec::imap_types::mailbox::ListMailbox;
            let pattern = match mailbox_wildcard {
                ListMailbox::Token(t) => t.as_ref(),
                ListMailbox::String(s) => s.as_ref(),
            };
            let kind = if matches!(command.body, CommandBody::Lsub { .. }) {
                "LSUB"
            } else {
                "LIST"
            };
            if !name(reference)?.is_empty() {
                return Err(Error::Invalid(
                    "Fixture LIST supports only an empty reference",
                ));
            }
            if pattern.is_empty() {
                // RFC 3501: an empty pattern returns the hierarchy delimiter.
                write!(out, "* {kind} (\\Noselect) \"/\" \"\"\r\n")?;
            } else {
                let all = matches!(pattern, b"*" | b"%");
                let mut listed = false;
                for (folder, role) in FOLDERS {
                    if all || pattern.eq_ignore_ascii_case(folder.as_bytes()) {
                        write!(out, "* {kind} ({role}) \"/\" \"{folder}\"\r\n")?;
                        listed = true;
                    }
                }
                if !all && !listed && pattern.iter().any(|b| matches!(b, b'*' | b'%')) {
                    return Err(Error::Invalid(
                        "Fixture LIST supports *, % or an exact folder name",
                    ));
                }
            }
        },
        CommandBody::Namespace => out.extend_from_slice(b"* NAMESPACE ((\"\" \"/\")) NIL NIL\r\n"),
        // Every fixture folder is subscribed and cannot be unsubscribed.
        CommandBody::Subscribe { mailbox } | CommandBody::Unsubscribe { mailbox } => {
            store.folder(account, &name(mailbox)?)?;
        },
        CommandBody::Status {
            mailbox,
            item_names,
        } => {
            let folder_name = name(mailbox)?;
            let folder = store.folder(account, &folder_name)?;
            let mut values = Vec::new();
            for item in item_names.as_ref() {
                let count = |flag: &str| {
                    folder
                        .messages
                        .iter()
                        .filter(|m| m.flags.contains(flag))
                        .count()
                };
                values.push(match item {
                    StatusDataItemName::Messages => format!("MESSAGES {}", folder.messages.len()),
                    StatusDataItemName::Recent => "RECENT 0".into(),
                    StatusDataItemName::UidNext => format!("UIDNEXT {}", folder.next),
                    StatusDataItemName::UidValidity => format!("UIDVALIDITY {}", store.epoch),
                    StatusDataItemName::Unseen => {
                        format!("UNSEEN {}", folder.messages.len() - count("\\Seen"))
                    },
                    StatusDataItemName::Deleted => format!("DELETED {}", count("\\Deleted")),
                    StatusDataItemName::HighestModSeq => {
                        format!("HIGHESTMODSEQ {}", folder.highest_modseq)
                    },
                    _ => return Err(Error::Invalid("Unsupported STATUS item")),
                });
            }
            out.extend_from_slice(b"* STATUS ");
            crate::mime::nstring(&mut out, Some(&folder_name));
            write!(out, " ({})\r\n", values.join(" "))?;
        },
        CommandBody::Unselect if session.selected.is_some() => {
            session.selected = None;
        },
        CommandBody::Close if session.selected.is_some() => {
            // CLOSE silently removes \Deleted messages from a writable folder.
            if let Some(folder) = session.selected.take()
                && !session.readonly
            {
                let messages = &store.folder(account, &folder)?.messages;
                let deleted: Vec<_> = (0..messages.len())
                    .rev()
                    .filter(|&i| messages[i].flags.contains("\\Deleted"))
                    .collect();
                for index in deleted {
                    store.remove(account, &folder, index)?;
                }
            }
        },
        CommandBody::Select { mailbox, .. } | CommandBody::Examine { mailbox, .. } => {
            session.selected = None;
            let folder = name(mailbox)?;
            let selected = store.folder(account, &folder)?;
            session.readonly = matches!(command.body, CommandBody::Examine { .. });
            write!(
                out,
                "* FLAGS (\\Seen \\Flagged \\Deleted \\Answered \\Draft)\r\n* {} EXISTS\r\n* 0 RECENT\r\n* OK [UIDVALIDITY {}] epoch\r\n* OK [UIDNEXT {}] next\r\n* OK [PERMANENTFLAGS (\\Seen \\Flagged \\Deleted \\Answered \\Draft \\*)] flags\r\n",
                selected.messages.len(),
                store.epoch,
                selected.next
            )?;
            write!(
                out,
                "* OK [HIGHESTMODSEQ {}] modseq\r\n",
                selected.highest_modseq
            )?;
            code = if session.readonly {
                "[READ-ONLY] "
            } else {
                "[READ-WRITE] "
            }
            .into();
            session.observed_modseq = selected.highest_modseq;
            session.observed = if shared.disable_idle {
                BTreeMap::new()
            } else {
                folder_state(selected)
            };
            session.selected = Some(folder);
        },
        CommandBody::Append {
            mailbox,
            flags,
            message,
            date: None,
        } => {
            let folder = name(mailbox)?;
            let imap_codec::imap_types::extensions::binary::LiteralOrLiteral8::Literal(message) =
                message
            else {
                return Err(Error::Invalid("BINARY is not supported"));
            };
            let uid = store.append(
                account,
                &folder,
                message.as_ref(),
                flags.iter().map(ToString::to_string).collect(),
            )?;
            code = format!("[APPENDUID {} {uid}] ", store.epoch);
        },
        CommandBody::Search { criteria, uid, .. } => {
            let folder = store.folder(
                account,
                session
                    .selected
                    .as_deref()
                    .ok_or(Error::Invalid("Select a mailbox"))?,
            )?;
            let key = imap_codec::imap_types::search::SearchKey::And(criteria.clone());
            let count = u32::try_from(folder.messages.len()).unwrap_or(u32::MAX);
            let largest_uid = folder.messages.last().map_or(0, |m| m.uid);
            out.extend_from_slice(b"* SEARCH");
            for (index, message) in folder.messages.iter().enumerate() {
                let seq = u32::try_from(index + 1).unwrap_or(u32::MAX);
                let at = crate::search::Position {
                    seq,
                    count,
                    largest_uid,
                };
                if crate::search::matches(&key, message, &at, store.header_search_misses)? {
                    write!(out, " {}", if *uid { message.uid } else { seq })?;
                }
            }
            out.extend_from_slice(b"\r\n");
        },
        CommandBody::Fetch {
            sequence_set,
            modifiers,
            macro_or_item_names,
            uid,
        } => {
            let since = match modifiers.as_slice() {
                [] => None,
                [FetchModifier::ChangedSince(value)] => Some(value.get()),
                _ => return Err(Error::Invalid("Unsupported FETCH modifiers")),
            };
            let items: Vec<MessageDataItemName<'_>> = match macro_or_item_names {
                MacroOrMessageDataItemNames::Macro(names) => names.expand(),
                MacroOrMessageDataItemNames::MessageDataItemNames(items) => items.clone(),
            };
            if items.len() > 16 || !items.iter().all(crate::fetch::supported) {
                return Err(Error::Invalid("Unsupported FETCH item"));
            }
            let seen = !session.readonly && items.iter().any(crate::fetch::marks_seen);
            let folder = store.folder_mut(
                account,
                session
                    .selected
                    .as_deref()
                    .ok_or(Error::Invalid("Select a mailbox"))?,
            )?;
            let indexes = selection(folder, sequence_set, *uid);
            // Render into a scratch buffer first: an unsupported section
            // returns NO before any state changes or partial output.
            let mut rendered = Vec::with_capacity(indexes.len());
            for &index in &indexes {
                let message = &folder.messages[index];
                if since.is_some_and(|m| message.modseq <= m) {
                    continue;
                }
                let mut line = Vec::new();
                crate::fetch::items(&mut line, message, &items)?;
                rendered.push((index, line));
            }
            let emit_flags = items
                .iter()
                .any(|i| matches!(i, MessageDataItemName::Flags));
            let emit_modseq = since.is_some()
                || items
                    .iter()
                    .any(|i| matches!(i, MessageDataItemName::ModSeq));
            for (index, line) in rendered {
                let message = &mut folder.messages[index];
                if seen && message.flags.insert("\\Seen".into()) {
                    folder.highest_modseq += 1;
                    message.modseq = folder.highest_modseq;
                }
                write!(out, "* {} FETCH (UID {}", index + 1, message.uid)?;
                if emit_flags {
                    write!(
                        out,
                        " FLAGS ({})",
                        message.flags.iter().cloned().collect::<Vec<_>>().join(" ")
                    )?;
                }
                if emit_modseq {
                    write!(out, " MODSEQ ({})", message.modseq)?;
                }
                out.extend_from_slice(&line);
                out.extend_from_slice(b")\r\n");
            }
        },
        CommandBody::Store {
            sequence_set,
            kind,
            response,
            flags,
            uid,
            ..
        } if !session.readonly => {
            let folder = store.folder_mut(
                account,
                session
                    .selected
                    .as_deref()
                    .ok_or(Error::Invalid("Select a mailbox"))?,
            )?;
            let flags: BTreeSet<String> = flags.iter().map(ToString::to_string).collect();
            // Stage every update so a quota rejection cannot partially change a UID set.
            let mut updates = Vec::new();
            for index in selection(folder, sequence_set, *uid) {
                let message = &folder.messages[index];
                let mut updated = message.flags.clone();
                match kind {
                    StoreType::Replace => updated = flags.clone(),
                    StoreType::Add => {
                        for flag in &flags {
                            if !updated.iter().any(|f| f.eq_ignore_ascii_case(flag)) {
                                updated.insert(flag.clone());
                            }
                        }
                    },
                    StoreType::Remove => {
                        updated.retain(|flag| !flags.iter().any(|f| f.eq_ignore_ascii_case(flag)))
                    },
                }
                crate::store::validate_flags(&updated)?;
                updates.push((index, updated));
            }
            for (index, flags) in updates {
                let message = &mut folder.messages[index];
                if message.flags != flags {
                    folder.highest_modseq += 1;
                    message.modseq = folder.highest_modseq;
                    message.flags = flags;
                }
                if *response == StoreResponse::Answer {
                    write!(
                        out,
                        "* {} FETCH (UID {} FLAGS ({}))\r\n",
                        index + 1,
                        message.uid,
                        message.flags.iter().cloned().collect::<Vec<_>>().join(" ")
                    )?;
                }
            }
        },
        CommandBody::Copy {
            sequence_set,
            mailbox,
            uid: true,
        }
        | CommandBody::Move {
            sequence_set,
            mailbox,
            uid: true,
        } if !session.readonly => {
            let source = session
                .selected
                .as_deref()
                .ok_or(Error::Invalid("Select a mailbox"))?;
            let folder = store.folder(account, source)?;
            let largest = folder.messages.last().map_or(0, |m| m.uid);
            let messages: Vec<_> = folder
                .messages
                .iter()
                .enumerate()
                .filter(|(_, m)| contains(sequence_set, m.uid, largest))
                .map(|(i, m)| (i, m.clone()))
                .collect();
            if messages.len() != 1 {
                return Err(Error::Invalid("Fixture COPY/MOVE supports exactly one UID"));
            }
            let (index, message) = &messages[0];
            let destination = name(mailbox)?;
            if destination == source {
                return Err(Error::Invalid("Destination equals source"));
            }
            let uid = store.append_with_date(
                account,
                &destination,
                &message.raw,
                message.flags.clone(),
                message.internal_date.clone(),
            )?;
            code = format!("[COPYUID {} {} {uid}] ", store.epoch, message.uid);
            if matches!(command.body, CommandBody::Move { .. }) {
                store.remove(account, source, *index)?;
                write!(out, "* {} EXPUNGE\r\n", index + 1)?;
            }
        },
        CommandBody::ExpungeUid { sequence_set } if !session.readonly => {
            let source = session
                .selected
                .as_deref()
                .ok_or(Error::Invalid("Select a mailbox"))?;
            let folder = store.folder(account, source)?;
            let largest = folder.messages.last().map_or(0, |m| m.uid);
            let mut removed = Vec::new();
            for index in (0..folder.messages.len()).rev() {
                let message = &folder.messages[index];
                if message.flags.contains("\\Deleted")
                    && contains(sequence_set, message.uid, largest)
                {
                    removed.push(index);
                }
            }
            for index in removed {
                store.remove(account, source, index)?;
                write!(out, "* {} EXPUNGE\r\n", index + 1)?;
            }
        },
        _ => return Err(Error::Invalid("Unsupported command in this fixture daemon")),
    }
    write!(out, "{tag} OK {code}completed\r\n")?;
    Ok(out)
}
