use {
    crate::MailparseParser,
    mailparse::{DispositionType, MailHeaderMap, ParsedMail},
    moonmail_core::{Attachment, MimeAttachments},
};

const MAX_RAW: usize = 64 * 1024 * 1024;
const MAX_PARTS: usize = 256;

#[derive(Debug, thiserror::Error)]
pub enum AttachmentError {
    #[error("attachment MIME could not be decoded")]
    Parse(#[from] mailparse::MailParseError),
    #[error("attachment inspection supports messages up to 64 MiB and 256 MIME parts")]
    Limit,
    #[error("attachment no longer exists in this message")]
    NotFound,
}

/// A suggested basename, never a sender-controlled path. Original spelling stays
/// in immutable MIME. Also used for local attachment display/header names.
pub fn attachment_name(name: &str) -> String {
    let name: String = name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .chars()
        .filter(|ch| !ch.is_control() && !is_bidi_override(*ch) && *ch != ':')
        .take(180)
        .collect();
    let name = name.trim_matches(['.', ' ']);
    if name.is_empty() {
        "attachment.bin".into()
    } else {
        name.to_owned()
    }
}

fn is_bidi_override(ch: char) -> bool {
    matches!(
        ch,
        '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

/// A display name for a part that has no filename: the Content-ID local part
/// when it already looks like a filename, else a generic stem with an
/// extension from the media type (`image.png`, `message.eml`, `invite.ics`).
pub fn derived_name(media_type: &str, content_id: Option<&str>) -> String {
    let extension = match media_type.to_ascii_lowercase().as_str() {
        "message/rfc822" => return "message.eml".into(),
        "text/calendar" | "application/ics" => return "invite.ics".into(),
        "image/png" => "png",
        "image/jpeg" | "image/jpg" | "image/pjpeg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/heic" => "heic",
        "image/tiff" => "tiff",
        "image/bmp" => "bmp",
        "image/svg+xml" => "svg",
        "application/pdf" => "pdf",
        "application/zip" => "zip",
        "application/json" => "json",
        "text/csv" => "csv",
        "text/plain" => "txt",
        "text/html" => "html",
        "text/vcard" | "text/x-vcard" => "vcf",
        "audio/mpeg" => "mp3",
        "audio/wav" | "audio/x-wav" => "wav",
        "video/mp4" => "mp4",
        "message/delivery-status" => "txt",
        _ => return "attachment.bin".into(),
    };
    if let Some(local) = content_id
        .and_then(|id| id.split('@').next())
        .map(attachment_name)
        .filter(|local| local != "attachment.bin" && local.contains('.'))
    {
        return local;
    }
    let stem = match media_type.split('/').next().unwrap_or_default() {
        "image" => "image",
        "audio" => "audio",
        "video" => "video",
        "text" => "text",
        _ => "attachment",
    };
    format!("{stem}.{extension}")
}

/// Whether the message carries files the reader lists: any inventory part
/// except inline parts with a Content-ID, which are body resources (CID images).
/// Structural parse only; payloads are not decoded. Malformed MIME is an error.
pub fn has_attachments(raw: &[u8]) -> Result<bool, AttachmentError> {
    let parsed = parse(raw)?;
    let mut found = false;
    visit(&parsed, "0", &mut 0, &mut |_, item| {
        found |= !(item.inline && item.content_id.is_some());
        Ok(())
    })?;
    Ok(found)
}

fn metadata(part: &ParsedMail<'_>, id: &str) -> Option<Attachment> {
    let disposition = part.get_content_disposition();
    let name = disposition
        .params
        .get("filename")
        .or_else(|| part.ctype.params.get("name"));
    let explicit = disposition.disposition == DispositionType::Attachment;
    let binary = part.subparts.is_empty()
        && !matches!(part.ctype.mimetype.as_str(), "text/plain" | "text/html")
        && !part.ctype.mimetype.starts_with("multipart/");
    if !explicit && name.is_none() && !binary {
        return None;
    }
    let content_id = part.headers.get_first_value("Content-ID").map(|id| {
        id.trim()
            .trim_start_matches('<')
            .trim_end_matches('>')
            .to_owned()
    });
    Some(Attachment {
        id: id.to_owned(),
        name: match name {
            Some(name) => attachment_name(name),
            None => derived_name(&part.ctype.mimetype, content_id.as_deref()),
        },
        media_type: part.ctype.mimetype.clone(),
        bytes: 0,
        inline: disposition.disposition == DispositionType::Inline && !explicit,
        content_id,
    })
}

fn visit(
    part: &ParsedMail<'_>,
    id: &str,
    count: &mut usize,
    visitor: &mut impl FnMut(&ParsedMail<'_>, Attachment) -> Result<(), AttachmentError>,
) -> Result<(), AttachmentError> {
    *count += 1;
    if *count > MAX_PARTS {
        return Err(AttachmentError::Limit);
    }
    if let Some(item) = metadata(part, id) {
        visitor(part, item)?;
    } else {
        for (index, child) in part.subparts.iter().enumerate() {
            visit(child, &format!("{id}.{index}"), count, visitor)?;
        }
    }
    Ok(())
}

fn parse(raw: &[u8]) -> Result<ParsedMail<'_>, AttachmentError> {
    if raw.len() > MAX_RAW {
        return Err(AttachmentError::Limit);
    }
    Ok(mailparse::parse_mail(raw)?)
}

/// Read filenames without decoding attachment payloads.
pub fn attachment_filenames(raw: &[u8]) -> Result<Vec<String>, AttachmentError> {
    let parsed = parse(raw)?;
    let mut names = Vec::new();
    visit(&parsed, "0", &mut 0, &mut |_, item| {
        names.push(item.name);
        Ok(())
    })?;
    Ok(names)
}

impl MimeAttachments for MailparseParser {
    type Error = AttachmentError;

    fn attachments(&self, raw: &[u8]) -> Result<Vec<Attachment>, AttachmentError> {
        let parsed = parse(raw)?;
        let mut result = Vec::new();
        visit(&parsed, "0", &mut 0, &mut |part, mut item| {
            item.bytes = part.get_body_raw()?.len() as u64;
            result.push(item);
            Ok(())
        })?;
        Ok(result)
    }

    fn attachment(&self, raw: &[u8], id: &str) -> Result<Vec<u8>, AttachmentError> {
        let parsed = parse(raw)?;
        let mut result = None;
        visit(&parsed, "0", &mut 0, &mut |part, item| {
            if item.id == id {
                result = Some(part.get_body_raw()?);
            }
            Ok(())
        })?;
        result.ok_or(AttachmentError::NotFound)
    }
}
