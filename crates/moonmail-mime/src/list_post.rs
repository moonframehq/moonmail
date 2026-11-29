//! The List-Post header (RFC 2369): where a reply to a mailing list goes.

/// The first `mailto:` address in the message's List-Post header, without
/// its `?subject=` or other parameters. None when there is no header, when
/// it says `NO` (posting is not allowed), or when it names no mail address.
pub fn list_post_address(raw: &[u8]) -> Option<String> {
    let (headers, _) = mailparse::parse_headers(raw).ok()?;
    let value = headers
        .iter()
        .find(|header| header.get_key_ref().eq_ignore_ascii_case("list-post"))?
        .get_value();
    value.split('<').skip(1).find_map(|item| {
        let uri = item.split('>').next()?.trim();
        let address = uri
            .get(..7)
            .filter(|scheme| scheme.eq_ignore_ascii_case("mailto:"))
            .and_then(|_| uri.get(7..))?;
        let address = address.split('?').next()?.trim();
        let address = percent_decode(address)?;
        (address.contains('@') && !address.chars().any(char::is_whitespace)).then_some(address)
    })
}

/// `%40`-style escapes in a mailto address; None when one is malformed.
fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%' {
            let hex = text.get(at + 1..at + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            at += 3;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_posting_address() {
        let raw = b"From: a@example.com\r\nList-Post: <https://lists.example.org/post>,\r\n <mailto:dev%2Blist@lists.example.org?subject=hi>\r\n\r\nbody";
        assert_eq!(
            list_post_address(raw).as_deref(),
            Some("dev+list@lists.example.org")
        );
    }

    #[test]
    fn no_posting_no_header_or_no_address() {
        assert_eq!(list_post_address(b"List-Post: NO\r\n\r\nx"), None);
        assert_eq!(list_post_address(b"Subject: x\r\n\r\nx"), None);
        assert_eq!(
            list_post_address(b"List-Post: <mailto:nobody>\r\n\r\nx"),
            None
        );
    }
}
