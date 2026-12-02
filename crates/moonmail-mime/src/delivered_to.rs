//! Envelope delivery headers used to identify the recipient address when
//! a message was delivered via Bcc or a mailing list and does not list the
//! user's address in To or Cc.

use std::collections::HashSet;

/// Headers checked in priority order: original/envelope headers come before
/// `Delivered-To`, which some servers rewrite to the final mailbox address.
const DELIVERY_HEADERS: [&str; 4] = [
    "x-delivered-to",
    "x-original-to",
    "envelope-to",
    "delivered-to",
];

/// Bare email addresses extracted from delivery trace headers, in priority order
/// and deduplicated (preserving local-part case, folding ASCII domain case).
pub fn delivered_to_addresses(raw: &[u8]) -> Vec<String> {
    let Ok((headers, _)) = mailparse::parse_headers(raw) else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    let mut addresses = Vec::new();
    for target in DELIVERY_HEADERS {
        for header in headers
            .iter()
            .filter(|header| header.get_key_ref().eq_ignore_ascii_case(target))
        {
            let value = header.get_value();
            let Ok(parsed) = mailparse::addrparse(&value) else {
                continue;
            };
            for entry in parsed.iter() {
                let singles = match entry {
                    mailparse::MailAddr::Single(single) => std::slice::from_ref(single),
                    mailparse::MailAddr::Group(group) => group.addrs.as_slice(),
                };
                for single in singles {
                    let addr = single.addr.trim();
                    if let Some((local, domain)) = addr.rsplit_once('@')
                        && !local.is_empty()
                        && !domain.is_empty()
                        && seen.insert(format!("{local}@{}", domain.to_ascii_lowercase()))
                    {
                        addresses.push(addr.to_owned());
                    }
                }
            }
        }
    }
    addresses
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_delivery_headers_in_priority_order() {
        let raw = concat!(
            "Delivered-To: fabien@pen.so\r\n",
            "X-Delivered-To: lists@pen.so\r\n",
            "X-Original-To: <alias@pen.so>\r\n",
            "Envelope-To: Lists@PEN.SO, env@pen.so\r\n",
            "Subject: List post\r\n\r\n",
            "body"
        );
        assert_eq!(
            delivered_to_addresses(raw.as_bytes()),
            vec![
                "lists@pen.so",
                "alias@pen.so",
                "Lists@PEN.SO",
                "env@pen.so",
                "fabien@pen.so"
            ]
        );
    }

    #[test]
    fn ignores_malformed_or_missing_headers() {
        assert!(delivered_to_addresses(b"Subject: hi\r\n\r\nbody").is_empty());
        assert!(delivered_to_addresses(b"Delivered-To: not-an-address\r\n\r\nbody").is_empty());
    }
}
