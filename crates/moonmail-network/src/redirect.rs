//! Redirect (also called Bounce or Resend): an archived message goes to new
//! recipients unchanged, as RFC 5322 §3.6.6 describes. Moonmail prepends a
//! Resent block (Resent-Date, Resent-From, Resent-To, Resent-Cc and
//! Resent-Message-ID) to the original's verified bytes. Its From, Subject,
//! Date, Message-ID, body and attachments stay the original's.
//!
//! The SMTP envelope sender (MAIL FROM) is the redirecting account or
//! identity, the address in Resent-From, never the original From: the
//! redirect is this account's submission, so its server authenticates it,
//! SPF/DMARC alignment is the account's own, and bounces return to it.
//! Resent-Bcc recipients are only in the envelope, as Bcc is.

use {
    crate::{
        Account, Error, PreparedMessage, Result,
        recipients::{header_addresses, parse_recipients, unique},
        validate_address,
    },
    mail_builder::headers::{
        Header, address::Address, date::Date, message_id::MessageId, text::Text,
    },
    moonmail_store::Draft,
    std::collections::HashSet,
};

/// Trace headers the final delivery adds; a resent copy keeping them could be
/// taken for a delivery loop (Postfix rejects a Delivered-To it adds itself).
const DROPPED: [&str; 2] = ["return-path", "delivered-to"];

/// The redirect of `original`, the archived message's bytes (verified by the
/// caller against the blob hash), to the draft's To, Cc and Bcc.
pub fn prepare_redirect(
    account: &Account,
    draft: &Draft,
    original: &[u8],
) -> Result<PreparedMessage> {
    validate_address(&account.email)?;
    draft.validate_identity()?;
    if draft.redirect.is_none() {
        return Err(Error::Invalid("This draft is not a redirect"));
    }
    if !draft.account.is_empty() && draft.account != account.email {
        return Err(Error::Invalid(
            "Connect the draft's original account before sending",
        ));
    }
    let mut seen = HashSet::new();
    let to = unique(parse_recipients(&draft.recipients)?, &mut seen);
    let cc = unique(parse_recipients(&draft.cc)?, &mut seen);
    let bcc = unique(parse_recipients(&draft.bcc)?, &mut seen);
    let recipients: Vec<_> = to
        .iter()
        .chain(&cc)
        .chain(&bcc)
        .map(|address| address.address.clone())
        .collect();
    if recipients.is_empty() || recipients.len() > 100 {
        return Err(Error::Invalid("Enter between one and 100 recipients"));
    }
    let (header, body) = split(original)?;
    let mut raw = Vec::with_capacity(original.len() + 512);
    let field = |raw: &mut Vec<u8>, name: &str, value: &dyn Fn(&mut Vec<u8>, usize)| {
        raw.extend_from_slice(name.as_bytes());
        raw.extend_from_slice(b": ");
        value(raw, name.len() + 2);
    };
    field(&mut raw, "Resent-Date", &|raw, column| {
        Date::now().write_header(raw, column);
    });
    let from = match &draft.identity {
        Some(identity) => {
            crate::validate_identity(identity)?;
            Address::new_address(
                Some(identity.name.as_str()).filter(|name| !name.is_empty()),
                identity.address.as_str(),
            )
        },
        None => Address::new_address(None::<&str>, account.email.as_str()),
    };
    field(&mut raw, "Resent-From", &|raw, column| {
        from.write_header(raw, column);
    });
    if !to.is_empty() {
        let list = Address::new_list(header_addresses(&to));
        field(&mut raw, "Resent-To", &|raw, column| {
            list.write_header(raw, column);
        });
    }
    if !cc.is_empty() {
        let list = Address::new_list(header_addresses(&cc));
        field(&mut raw, "Resent-Cc", &|raw, column| {
            list.write_header(raw, column);
        });
    }
    let id = format!("{}@moonmail.local", uuid::Uuid::new_v4());
    field(&mut raw, "Resent-Message-ID", &|raw, column| {
        MessageId::new(id.as_str()).write_header(raw, column);
    });
    // A note no client shows, for whoever reads the source.
    field(&mut raw, "X-Moonmail-Redirect", &|raw, column| {
        Text::new("resent unchanged").write_header(raw, column);
    });
    for line in header_fields(header) {
        let name = line
            .split(|byte| *byte == b':')
            .next()
            .map(|name| String::from_utf8_lossy(name).trim().to_ascii_lowercase())
            .unwrap_or_default();
        if DROPPED.contains(&name.as_str()) {
            continue;
        }
        push_crlf(&mut raw, line);
    }
    raw.extend_from_slice(b"\r\n");
    push_crlf(&mut raw, body);
    Ok((raw, recipients))
}

/// The header (without its blank line) and the body of `message`.
fn split(message: &[u8]) -> Result<(&[u8], &[u8])> {
    for (at, window) in message.windows(2).enumerate() {
        if window == b"\n\n" {
            return Ok((&message[..=at], &message[at + 2..]));
        }
        if window == b"\r\n" && message[at + 2..].starts_with(b"\r\n") {
            return Ok((&message[..at + 2], &message[at + 4..]));
        }
    }
    if message.is_empty() {
        return Err(Error::Invalid("The original message is empty"));
    }
    // A message that is all header.
    Ok((message, &[]))
}

/// Each header field with its folded continuation lines, line ends kept.
fn header_fields(header: &[u8]) -> Vec<&[u8]> {
    let mut fields = Vec::new();
    let mut start = 0;
    let mut at = 0;
    while at < header.len() {
        let end = header[at..]
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(header.len(), |offset| at + offset + 1);
        let folded = header
            .get(end)
            .is_some_and(|byte| matches!(byte, b' ' | b'\t'));
        if !folded {
            fields.push(&header[start..end]);
            start = end;
        }
        at = end;
    }
    fields
}

/// Appends `bytes` with every line ending as CRLF, as SMTP requires; a bare
/// LF (an mbox import) becomes CRLF, and nothing else changes.
fn push_crlf(raw: &mut Vec<u8>, bytes: &[u8]) {
    let mut previous = 0u8;
    for &byte in bytes {
        if byte == b'\n' && previous != b'\r' {
            raw.push(b'\r');
        }
        raw.push(byte);
        previous = byte;
    }
}

#[cfg(test)]
mod tests {
    use {super::*, moonmail_store::RedirectSource};

    fn draft() -> Draft {
        Draft {
            id: "d".into(),
            account: "me@example.org".into(),
            recipients: "Bea <bea@example.net>".into(),
            bcc: "hidden@example.net".into(),
            redirect: Some(RedirectSource::default()),
            ..Default::default()
        }
    }

    #[test]
    fn resends_the_original_bytes_after_a_resent_block() -> Result<()> {
        let account = Account::preset(crate::Provider::Fastmail, "me@example.org")?;
        let original = b"Return-Path: <x@example.com>\nFrom: Ann <ann@example.com>\nSubject: Hello\n folded\nDelivered-To: me@example.org\n\nBody line\n";
        let (raw, recipients) = prepare_redirect(&account, &draft(), original)?;
        let text = String::from_utf8_lossy(&raw);
        assert_eq!(recipients, ["bea@example.net", "hidden@example.net"]);
        assert!(text.starts_with("Resent-Date: "), "{text}");
        assert!(text.contains("Resent-From: <me@example.org>\r\n"), "{text}");
        assert!(
            text.contains("Resent-To: \"Bea\" <bea@example.net>\r\n"),
            "{text}"
        );
        assert!(text.contains("Resent-Message-ID: <"), "{text}");
        assert!(
            !text.contains("hidden@"),
            "Bcc stays in the envelope: {text}"
        );
        assert!(
            !text.contains("Return-Path") && !text.contains("Delivered-To"),
            "{text}"
        );
        assert!(
            text.ends_with(
                "From: Ann <ann@example.com>\r\nSubject: Hello\r\n folded\r\n\r\nBody line\r\n"
            ),
            "{text}"
        );
        Ok(())
    }

    #[test]
    fn refuses_no_recipients_a_plain_draft_and_another_account() -> Result<()> {
        let account = Account::preset(crate::Provider::Fastmail, "me@example.org")?;
        let original = b"From: a@example.com\r\n\r\nx";
        let mut empty = draft();
        empty.recipients.clear();
        empty.bcc.clear();
        assert!(prepare_redirect(&account, &empty, original).is_err());
        let mut plain = draft();
        plain.redirect = None;
        assert!(prepare_redirect(&account, &plain, original).is_err());
        let mut other = draft();
        other.account = "else@example.org".into();
        assert!(prepare_redirect(&account, &other, original).is_err());
        Ok(())
    }
}
