//! A bounded MIME view of stored messages for ENVELOPE, BODYSTRUCTURE and
//! `BODY[section]`. It is a fixture, not a MIME library: it splits on
//! boundaries and reads unfolded header fields, without decoding content.
use std::{fmt::Write, ops::Range};

/// Deeper nesting is reported as an opaque single part.
const MAX_DEPTH: usize = 8;
/// More parts than this in one multipart are ignored.
const MAX_PARTS: usize = 64;

pub(crate) struct Part {
    /// The header block, including the blank line that ends it.
    pub header: Range<usize>,
    pub body: Range<usize>,
    kind: Kind,
}

enum Kind {
    Single,
    Multipart(Vec<Part>),
    Message(Box<Part>),
}

pub(crate) fn parse(raw: &[u8]) -> Part {
    part(raw, 0..raw.len(), 0, false)
}

fn part(raw: &[u8], range: Range<usize>, depth: usize, digest: bool) -> Part {
    let bytes = &raw[range.clone()];
    // A part without a header starts with its blank line.
    let (header_len, body_start) = if bytes.starts_with(b"\r\n") {
        (2, 2)
    } else if bytes.starts_with(b"\n") {
        (1, 1)
    } else {
        match find(bytes, b"\r\n\r\n") {
            Some(i) => (i + 4, i + 4),
            None => find(bytes, b"\n\n").map_or((bytes.len(), bytes.len()), |i| (i + 2, i + 2)),
        }
    };
    let header = range.start..range.start + header_len;
    let body = range.start + body_start..range.end;
    let (media, sub, params) = content_type(&raw[header.clone()], digest);
    let kind = if depth >= MAX_DEPTH {
        Kind::Single
    } else if media == "multipart" {
        match param(&params, "boundary") {
            Some(boundary) => Kind::Multipart(
                split(raw, body.clone(), boundary.as_bytes())
                    .into_iter()
                    .map(|child| part(raw, child, depth + 1, sub == "digest"))
                    .collect(),
            ),
            None => Kind::Single,
        }
    } else if media == "message" && sub == "rfc822" {
        Kind::Message(Box::new(part(raw, body.clone(), depth + 1, false)))
    } else {
        Kind::Single
    };
    Part { header, body, kind }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// Byte ranges between `--boundary` delimiter lines, ending at `--boundary--`.
fn split(raw: &[u8], body: Range<usize>, boundary: &[u8]) -> Vec<Range<usize>> {
    let mut parts = Vec::new();
    let mut open: Option<usize> = None;
    let mut line_start = body.start;
    while line_start < body.end && parts.len() < MAX_PARTS {
        let line_end = raw[line_start..body.end]
            .iter()
            .position(|&b| b == b'\n')
            .map_or(body.end, |i| line_start + i + 1);
        let line = raw[line_start..line_end].trim_ascii_end();
        if let Some(rest) = line.strip_prefix(b"--")
            && let Some(rest) = rest.strip_prefix(boundary)
        {
            let closing = rest.starts_with(b"--");
            if closing || rest.trim_ascii().is_empty() {
                if let Some(start) = open {
                    // The line break before a delimiter belongs to the delimiter.
                    let mut end = line_start;
                    if raw[..end].ends_with(b"\r\n") {
                        end -= 2;
                    } else if raw[..end].ends_with(b"\n") {
                        end -= 1;
                    }
                    parts.push(start..end.max(start));
                }
                if closing {
                    return parts;
                }
                open = Some(line_end);
            }
        }
        line_start = line_end;
    }
    if let Some(start) = open
        && parts.len() < MAX_PARTS
    {
        parts.push(start..body.end);
    }
    parts
}

/// Unfolded values of one header field, case-insensitively, in order.
pub(crate) fn fields(header: &[u8], name: &str) -> Vec<String> {
    let mut values = Vec::new();
    let mut current: Option<String> = None;
    for line in header.split(|&b| b == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if line.first().is_some_and(|b| *b == b' ' || *b == b'\t') {
            if let Some(value) = current.as_mut() {
                value.push(' ');
                value.push_str(String::from_utf8_lossy(line).trim());
            }
            continue;
        }
        if let Some(value) = current.take() {
            values.push(value);
        }
        if let Some(colon) = line.iter().position(|&b| b == b':')
            && line[..colon].eq_ignore_ascii_case(name.as_bytes())
        {
            current = Some(
                String::from_utf8_lossy(&line[colon + 1..])
                    .trim()
                    .to_owned(),
            );
        }
    }
    values.extend(current);
    values
}

fn field(header: &[u8], name: &str) -> Option<String> {
    fields(header, name).into_iter().next()
}

/// Lowercased type and subtype, and the parameters with lowercased names.
fn content_type(header: &[u8], digest: bool) -> (String, String, Vec<(String, String)>) {
    let Some(value) = field(header, "Content-Type") else {
        return if digest {
            ("message".into(), "rfc822".into(), Vec::new())
        } else {
            (
                "text".into(),
                "plain".into(),
                vec![("charset".into(), "us-ascii".into())],
            )
        };
    };
    let mut pieces = value.split(';');
    let mut kind = pieces.next().unwrap_or_default().trim().splitn(2, '/');
    let media = kind.next().unwrap_or_default().trim().to_ascii_lowercase();
    let sub = kind.next().unwrap_or_default().trim().to_ascii_lowercase();
    let params = pieces
        .filter_map(|piece| {
            let (name, value) = piece.split_once('=')?;
            Some((
                name.trim().to_ascii_lowercase(),
                value.trim().trim_matches('"').to_owned(),
            ))
        })
        .collect();
    if media.is_empty() || sub.is_empty() {
        return ("text".into(), "plain".into(), Vec::new());
    }
    (media, sub, params)
}

fn param<'a>(params: &'a [(String, String)], name: &str) -> Option<&'a str> {
    params
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

impl Part {
    /// Resolve a part path (`1.2`) to the part it names. A single-part message
    /// is its own part 1; an encapsulated message's parts continue its path.
    pub fn child(&self, path: &[u32]) -> Option<&Part> {
        let Some((&first, rest)) = path.split_first() else {
            return Some(self);
        };
        let index = usize::try_from(first.checked_sub(1)?).ok()?;
        let next = match &self.kind {
            Kind::Multipart(children) => children.get(index)?,
            Kind::Message(inner) => return inner.child(path),
            Kind::Single if index == 0 => self,
            Kind::Single => return None,
        };
        if rest.is_empty() {
            Some(next)
        } else {
            match &next.kind {
                Kind::Message(inner) => inner.child(rest),
                _ => next.child(rest),
            }
        }
    }

    /// The encapsulated message of a message/rfc822 part.
    pub fn message(&self) -> Option<&Part> {
        match &self.kind {
            Kind::Message(inner) => Some(inner),
            _ => None,
        }
    }
}

/// Append an IMAP string: quoted when safe, a literal otherwise, NIL when absent.
pub(crate) fn nstring(out: &mut Vec<u8>, value: Option<&str>) {
    match value {
        None => out.extend_from_slice(b"NIL"),
        Some(value) if value.bytes().all(|b| (0x20..0x7f).contains(&b)) => {
            out.push(b'"');
            for byte in value.bytes() {
                if matches!(byte, b'"' | b'\\') {
                    out.push(b'\\');
                }
                out.push(byte);
            }
            out.push(b'"');
        },
        Some(value) => {
            let _ = write!(Sink(out), "{{{}}}\r\n", value.len());
            out.extend_from_slice(value.as_bytes());
        },
    }
}

struct Sink<'a>(&'a mut Vec<u8>);
impl Write for Sink<'_> {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        self.0.extend_from_slice(s.as_bytes());
        Ok(())
    }
}

/// RFC 3501 ENVELOPE from a header block.
pub(crate) fn envelope(out: &mut Vec<u8>, header: &[u8]) {
    let from = field(header, "From");
    out.push(b'(');
    for name in ["Date", "Subject"] {
        nstring(out, field(header, name).as_deref());
        out.push(b' ');
    }
    addresses(out, from.as_deref());
    for name in ["Sender", "Reply-To"] {
        out.push(b' ');
        addresses(out, field(header, name).or_else(|| from.clone()).as_deref());
    }
    for name in ["To", "Cc", "Bcc"] {
        out.push(b' ');
        addresses(out, field(header, name).as_deref());
    }
    for name in ["In-Reply-To", "Message-ID"] {
        out.push(b' ');
        nstring(out, field(header, name).as_deref());
    }
    out.push(b')');
}

/// Address list split on commas outside quotes and angle brackets. Groups are
/// listed as their members; an unparsable entry keeps its text as the name.
fn addresses(out: &mut Vec<u8>, value: Option<&str>) {
    let Some(value) = value.filter(|v| !v.trim().is_empty()) else {
        out.extend_from_slice(b"NIL");
        return;
    };
    let mut entries = Vec::new();
    let (mut quoted, mut angle, mut start) = (false, false, 0);
    for (i, c) in value.char_indices() {
        match c {
            '"' => quoted = !quoted,
            '<' if !quoted => angle = true,
            '>' if !quoted => angle = false,
            ',' | ';' if !quoted && !angle => {
                entries.push(&value[start..i]);
                start = i + 1;
            },
            ':' if !quoted && !angle => start = i + 1,
            _ => {},
        }
    }
    entries.push(&value[start..]);
    out.push(b'(');
    for entry in entries
        .into_iter()
        .map(str::trim)
        .filter(|e| !e.is_empty())
        .take(64)
    {
        let (name, address) = match (entry.rfind('<'), entry.rfind('>')) {
            (Some(open), Some(close)) if open < close => (
                Some(entry[..open].trim().trim_matches('"').trim()).filter(|n| !n.is_empty()),
                &entry[open + 1..close],
            ),
            _ => (None, entry),
        };
        let (mailbox, host) = address.rsplit_once('@').unwrap_or((address, ""));
        out.push(b'(');
        nstring(out, name);
        out.extend_from_slice(b" NIL ");
        nstring(out, Some(mailbox.trim()));
        out.push(b' ');
        nstring(out, Some(host.trim()).filter(|h| !h.is_empty()));
        out.push(b')');
    }
    out.push(b')');
}

/// RFC 3501 BODYSTRUCTURE (`extended`) or BODY, without disposition/language.
pub(crate) fn structure(out: &mut Vec<u8>, raw: &[u8], part: &Part, extended: bool) {
    let header = &raw[part.header.clone()];
    out.push(b'(');
    if let Kind::Multipart(children) = &part.kind {
        for child in children {
            structure(out, raw, child, extended);
        }
        if children.is_empty() {
            // A multipart needs at least one body; show the opaque content.
            out.extend_from_slice(b"(\"text\" \"plain\" NIL NIL NIL \"7bit\" 0 0)");
        }
        let (_, sub, params) = content_type(header, false);
        out.push(b' ');
        nstring(out, Some(&sub));
        if extended {
            out.push(b' ');
            parameters(out, &params);
        }
        out.push(b')');
        return;
    }
    let (media, sub, params) = content_type(header, false);
    nstring(out, Some(&media));
    out.push(b' ');
    nstring(out, Some(&sub));
    out.push(b' ');
    parameters(out, &params);
    out.push(b' ');
    nstring(out, field(header, "Content-ID").as_deref());
    out.push(b' ');
    nstring(out, field(header, "Content-Description").as_deref());
    out.push(b' ');
    let encoding = field(header, "Content-Transfer-Encoding")
        .map_or_else(|| "7bit".to_owned(), |e| e.to_ascii_lowercase());
    nstring(out, Some(&encoding));
    let body = &raw[part.body.clone()];
    let lines = body.iter().filter(|&&b| b == b'\n').count();
    let _ = write!(Sink(out), " {}", body.len());
    if let Kind::Message(inner) = &part.kind {
        out.push(b' ');
        envelope(out, &raw[inner.header.clone()]);
        out.push(b' ');
        structure(out, raw, inner, extended);
        let _ = write!(Sink(out), " {lines}");
    } else if media == "text" {
        let _ = write!(Sink(out), " {lines}");
    }
    if extended {
        out.push(b' ');
        nstring(out, field(header, "Content-MD5").as_deref());
    }
    out.push(b')');
}

fn parameters(out: &mut Vec<u8>, params: &[(String, String)]) {
    if params.is_empty() {
        out.extend_from_slice(b"NIL");
        return;
    }
    out.push(b'(');
    for (i, (name, value)) in params.iter().take(32).enumerate() {
        if i > 0 {
            out.push(b' ');
        }
        nstring(out, Some(name));
        out.push(b' ');
        nstring(out, Some(value));
    }
    out.push(b')');
}

/// Header lines whose field name is (or, with `not`, is not) in `names`,
/// followed by the blank line, as `BODY[HEADER.FIELDS (...)]` returns them.
pub(crate) fn header_fields(header: &[u8], names: &[Vec<u8>], not: bool) -> Vec<u8> {
    let mut out = Vec::new();
    let mut keep = false;
    for line in header.split_inclusive(|&b| b == b'\n') {
        if line.trim_ascii().is_empty() {
            break;
        }
        if !line.first().is_some_and(|b| *b == b' ' || *b == b'\t') {
            let name = line
                .iter()
                .position(|&b| b == b':')
                .map_or(&line[..0], |colon| &line[..colon]);
            keep = names
                .iter()
                .any(|n| n.eq_ignore_ascii_case(name.trim_ascii()))
                != not;
        }
        if keep {
            out.extend_from_slice(line);
        }
    }
    out.extend_from_slice(b"\r\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const MULTIPART: &[u8] = b"From: \"Alice A\" <alice@moonmail.test>\r\nTo: bob@moonmail.test, Carol <carol@moonmail.test>\r\nSubject: Hi\r\nMessage-ID: <m1@moonmail.test>\r\nContent-Type: multipart/mixed; boundary=\"b1\"\r\n\r\npreamble\r\n--b1\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nHello\r\n--b1\r\nContent-Type: application/octet-stream\r\nContent-Transfer-Encoding: base64\r\n\r\nAAAA\r\n--b1--\r\n";

    #[test]
    fn multipart_sections_and_structure() {
        let tree = parse(MULTIPART);
        let first = tree.child(&[1]).map(|p| &MULTIPART[p.body.clone()]);
        assert_eq!(first, Some(b"Hello".as_slice()));
        let second = tree.child(&[2]).map(|p| &MULTIPART[p.body.clone()]);
        assert_eq!(second, Some(b"AAAA".as_slice()));
        assert!(tree.child(&[3]).is_none());
        let mut out = Vec::new();
        structure(&mut out, MULTIPART, &tree, true);
        let text = String::from_utf8_lossy(&out);
        assert!(text.starts_with("((\"text\" \"plain\" (\"charset\" \"utf-8\") NIL NIL \"7bit\" 5 0 NIL)(\"application\" \"octet-stream\" NIL NIL NIL \"base64\" 4 NIL) \"mixed\" (\"boundary\" \"b1\"))"), "{text}");
    }

    #[test]
    fn envelope_lists_addresses_and_ids() {
        let tree = parse(MULTIPART);
        let mut out = Vec::new();
        envelope(&mut out, &MULTIPART[tree.header.clone()]);
        let text = String::from_utf8_lossy(&out);
        assert!(
            text.contains("((\"Alice A\" NIL \"alice\" \"moonmail.test\"))"),
            "{text}"
        );
        assert!(
            text.contains(
                "((NIL NIL \"bob\" \"moonmail.test\")(\"Carol\" NIL \"carol\" \"moonmail.test\"))"
            ),
            "{text}"
        );
        assert!(text.ends_with(" NIL \"<m1@moonmail.test>\")"), "{text}");
    }

    #[test]
    fn header_fields_select_case_insensitively() {
        let tree = parse(MULTIPART);
        let header = &MULTIPART[tree.header.clone()];
        assert_eq!(
            header_fields(header, &[b"message-id".to_vec()], false),
            b"Message-ID: <m1@moonmail.test>\r\n\r\n"
        );
        assert!(
            !header_fields(header, &[b"Subject".to_vec()], true)
                .windows(8)
                .any(|w| w == b"Subject:")
        );
    }
}
