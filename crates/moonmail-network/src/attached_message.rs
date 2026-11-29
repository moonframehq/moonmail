//! A whole message attached to another (Forward as Attachment, or an `.eml`
//! file the user attached): a `message/rfc822` part, so the recipient's
//! client opens it as a message with its own headers and attachments.

use mail_builder::{MessageBuilder, mime::MimePart};

/// Whether an attachment named `name` is a message: an `.eml` file.
pub(crate) fn is_message(name: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, extension)| extension.eq_ignore_ascii_case("eml"))
}

/// Adds `bytes` as a `message/rfc822` attachment named `name`, byte for
/// byte. RFC 2046 allows only 7bit, 8bit or binary for it, so a message SMTP
/// can carry as it is (CRLF line ends, no NUL, no line over 998 bytes) goes
/// unencoded; any other (a bare-LF mbox import) is base64-encoded instead,
/// which clients still open, rather than rewriting its line ends.
pub(crate) fn attach<'x>(
    mut builder: MessageBuilder<'x>,
    name: &'x str,
    bytes: &'x [u8],
) -> MessageBuilder<'x> {
    let part = MimePart::new("message/rfc822", bytes).attachment(name);
    let part = if !sendable(bytes) {
        part
    } else if bytes.is_ascii() {
        part.transfer_encoding("7bit")
    } else {
        part.transfer_encoding("8bit")
    };
    builder.attachments.get_or_insert_with(Vec::new).push(part);
    builder
}

/// Whether SMTP carries `bytes` unchanged: CRLF line ends only, ending in
/// one, no NUL and no line over 998 bytes.
fn sendable(bytes: &[u8]) -> bool {
    if !bytes.ends_with(b"\r\n") || bytes.contains(&0) {
        return false;
    }
    let mut previous = 0u8;
    let mut length = 0usize;
    for &byte in bytes {
        match byte {
            b'\n' if previous != b'\r' => return false,
            b'\n' => length = 0,
            b'\r' => {},
            _ => {
                length += 1;
                if length > 998 {
                    return false;
                }
            },
        }
        previous = byte;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn built(original: &[u8]) -> String {
        let builder = MessageBuilder::new()
            .from("me@example.org")
            .to("you@example.net")
            .subject("Fwd: Hi")
            .text_body("See attached.");
        let raw = attach(builder, "Hi.eml", original)
            .write_to_vec()
            .unwrap_or_default();
        String::from_utf8_lossy(&raw).into_owned()
    }

    #[test]
    fn attaches_the_message_unencoded() {
        let text = built(b"From: a@example.com\r\nSubject: Hi\r\n\r\nHello\r\n");
        assert!(text.contains("Content-Type: message/rfc822"), "{text}");
        assert!(text.contains("Content-Transfer-Encoding: 7bit"), "{text}");
        assert!(text.contains("filename=\"Hi.eml\""), "{text}");
        assert!(
            text.contains("From: a@example.com\r\nSubject: Hi\r\n\r\nHello\r\n"),
            "{text}"
        );
    }

    #[test]
    fn eight_bit_and_unsendable_messages() {
        assert!(
            built("Subject: Caf\u{e9}\r\n\r\nx\r\n".as_bytes())
                .contains("Content-Transfer-Encoding: 8bit")
        );
        assert!(built(b"Subject: mbox\n\nx\n").contains("Content-Transfer-Encoding: base64"));
        let long = format!("Subject: x\r\n\r\n{}\r\n", "y".repeat(1200));
        assert!(built(long.as_bytes()).contains("Content-Transfer-Encoding: base64"));
        assert!(is_message("Note.EML") && !is_message("eml") && !is_message("a.emlx"));
    }
}
