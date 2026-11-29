//! FETCH data items for one message. Every response is a slice of the stored
//! bytes or derived from its bounded MIME view, so output stays within the
//! store's size limits.
use {
    crate::{Error, Result, mime, store::Message},
    imap_codec::imap_types::fetch::{MessageDataItemName, Section},
    std::io::Write,
};

/// Whether this item is accepted. BINARY and part paths deeper than the MIME
/// view are refused before any response is written.
pub(crate) fn supported(item: &MessageDataItemName<'_>) -> bool {
    !matches!(
        item,
        MessageDataItemName::Binary { .. } | MessageDataItemName::BinarySize { .. }
    )
}

/// Whether fetching this item sets `\Seen` (RFC 3501 6.4.5).
pub(crate) fn marks_seen(item: &MessageDataItemName<'_>) -> bool {
    matches!(
        item,
        MessageDataItemName::BodyExt { peek: false, .. }
            | MessageDataItemName::Rfc822
            | MessageDataItemName::Rfc822Text
    )
}

/// Append all requested items (each with its leading space) to `out`.
/// Parses the MIME tree lazily at most once per message, and skips MIME parsing
/// completely when only metadata or raw whole-message bytes are requested.
pub(crate) fn items(
    out: &mut Vec<u8>,
    message: &Message,
    items: &[MessageDataItemName<'_>],
) -> Result<()> {
    let raw = message.raw.as_slice();
    let mut tree: Option<mime::Part> = None;
    for item in items {
        match item {
            MessageDataItemName::Uid => {},
            MessageDataItemName::Flags => write!(
                out,
                " FLAGS ({})",
                message.flags.iter().cloned().collect::<Vec<_>>().join(" ")
            )?,
            MessageDataItemName::ModSeq => write!(out, " MODSEQ ({})", message.modseq)?,
            MessageDataItemName::Rfc822Size => write!(out, " RFC822.SIZE {}", raw.len())?,
            MessageDataItemName::InternalDate => {
                write!(out, " INTERNALDATE \"{}\"", message.internal_date)?;
            },
            MessageDataItemName::Envelope => {
                let part = tree.get_or_insert_with(|| mime::parse(raw));
                out.extend_from_slice(b" ENVELOPE ");
                mime::envelope(out, &raw[part.header.clone()]);
            },
            MessageDataItemName::BodyStructure => {
                let part = tree.get_or_insert_with(|| mime::parse(raw));
                out.extend_from_slice(b" BODYSTRUCTURE ");
                mime::structure(out, raw, part, true);
            },
            MessageDataItemName::Body => {
                let part = tree.get_or_insert_with(|| mime::parse(raw));
                out.extend_from_slice(b" BODY ");
                mime::structure(out, raw, part, false);
            },
            MessageDataItemName::Rfc822 => literal(out, " RFC822", raw)?,
            MessageDataItemName::Rfc822Header => {
                let part = tree.get_or_insert_with(|| mime::parse(raw));
                literal(out, " RFC822.HEADER", &raw[part.header.clone()])?;
            },
            MessageDataItemName::Rfc822Text => {
                let part = tree.get_or_insert_with(|| mime::parse(raw));
                literal(out, " RFC822.TEXT", &raw[part.body.clone()])?;
            },
            MessageDataItemName::BodyExt {
                section, partial, ..
            } => {
                let (name, bytes) = match section.as_ref() {
                    None => (String::new(), raw.to_vec()),
                    Some(section) => {
                        let part = tree.get_or_insert_with(|| mime::parse(raw));
                        section_bytes(raw, part, Some(section))?
                    },
                };
                let (label, bytes) = match partial {
                    None => (format!(" BODY[{name}]"), bytes),
                    Some((start, length)) => {
                        let start = (*start as usize).min(bytes.len());
                        let end = start.saturating_add(length.get() as usize).min(bytes.len());
                        (
                            format!(" BODY[{name}]<{start}>"),
                            bytes[start..end].to_vec(),
                        )
                    },
                };
                literal(out, &label, &bytes)?;
            },
            _ => return Err(Error::Invalid("Unsupported FETCH item")),
        }
    }
    Ok(())
}

fn literal(out: &mut Vec<u8>, label: &str, bytes: &[u8]) -> Result<()> {
    write!(out, "{label} {{{}}}\r\n", bytes.len())?;
    out.extend_from_slice(bytes);
    Ok(())
}

/// The section's canonical name in the response and its bytes.
fn section_bytes(
    raw: &[u8],
    tree: &mime::Part,
    section: Option<&Section<'_>>,
) -> Result<(String, Vec<u8>)> {
    let missing = Error::Invalid("No such body part");
    let path = |part: &Option<imap_codec::imap_types::fetch::Part>| -> Vec<u32> {
        part.as_ref()
            .map(|p| p.0.as_ref().iter().map(|n| n.get()).collect())
            .unwrap_or_default()
    };
    let prefix =
        |path: &[u32]| -> String { path.iter().map(|n| format!("{n}.")).collect::<String>() };
    // HEADER and TEXT of a part path address its encapsulated message.
    let message = |path: &[u32]| -> Result<&mime::Part> {
        if path.is_empty() {
            return Ok(tree);
        }
        tree.child(path)
            .and_then(mime::Part::message)
            .ok_or(Error::Invalid("No such body part"))
    };
    Ok(match section {
        None => (String::new(), raw.to_vec()),
        Some(Section::Part(part)) => {
            let path: Vec<u32> = part.0.as_ref().iter().map(|n| n.get()).collect();
            let found = tree.child(&path).ok_or(missing)?;
            let name = prefix(&path);
            (
                name.trim_end_matches('.').to_owned(),
                raw[found.body.clone()].to_vec(),
            )
        },
        Some(Section::Mime(part)) => {
            let path: Vec<u32> = part.0.as_ref().iter().map(|n| n.get()).collect();
            let found = tree.child(&path).ok_or(missing)?;
            (
                format!("{}MIME", prefix(&path)),
                raw[found.header.clone()].to_vec(),
            )
        },
        Some(Section::Header(part)) => {
            let path = path(part);
            let found = message(&path)?;
            (
                format!("{}HEADER", prefix(&path)),
                raw[found.header.clone()].to_vec(),
            )
        },
        Some(Section::Text(part)) => {
            let path = path(part);
            let found = message(&path)?;
            (
                format!("{}TEXT", prefix(&path)),
                raw[found.body.clone()].to_vec(),
            )
        },
        Some(Section::HeaderFields(part, names) | Section::HeaderFieldsNot(part, names)) => {
            let not = matches!(section, Some(Section::HeaderFieldsNot(..)));
            let path = path(part);
            let found = message(&path)?;
            let names: Vec<Vec<u8>> = names.as_ref().iter().map(|n| n.as_ref().to_vec()).collect();
            let list = names
                .iter()
                .map(|n| String::from_utf8_lossy(n).into_owned())
                .collect::<Vec<_>>()
                .join(" ");
            (
                format!(
                    "{}HEADER.FIELDS{} ({list})",
                    prefix(&path),
                    if not { ".NOT" } else { "" }
                ),
                mime::header_fields(&raw[found.header.clone()], &names, not),
            )
        },
    })
}
