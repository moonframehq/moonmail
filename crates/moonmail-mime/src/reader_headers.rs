use {
    crate::AttachmentError,
    mailparse::{MailAddr, MailHeader, MailHeaderMap},
    moonmail_core::MailboxAddress,
};

/// Root headers the reader shows. Values are decoded (RFC 2047) text and
/// addresses keep their spelling; groups are flattened in document order. Bcc is
/// only meaningful in the user's own Sent or Drafts copies, which callers decide.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ReaderHeaders {
    pub from: Vec<MailboxAddress>,
    pub reply_to: Vec<MailboxAddress>,
    pub to: Vec<MailboxAddress>,
    pub cc: Vec<MailboxAddress>,
    pub bcc: Vec<MailboxAddress>,
    pub list_unsubscribe: Option<String>,
    pub list_unsubscribe_post: Option<String>,
}

fn addresses(
    headers: &[MailHeader<'_>],
    name: &str,
) -> Result<Vec<MailboxAddress>, AttachmentError> {
    // Match `StalwartParser` (`mail-parser`'s `last_known()`): use the last
    // header when duplicates appear so the reader never hides a Reply-To or
    // recipient header that Reply / Reply-All will actually target.
    let Some(header) = headers
        .iter()
        .rev()
        .find(|header| header.get_key_ref().eq_ignore_ascii_case(name))
    else {
        return Ok(Vec::new());
    };
    let Ok(parsed) = mailparse::addrparse_header(header) else {
        return Ok(Vec::new());
    };
    Ok(parsed
        .iter()
        .flat_map(|address| match address {
            MailAddr::Single(single) => vec![single.clone()],
            MailAddr::Group(group) => group.addrs.clone(),
        })
        .map(|single| MailboxAddress {
            name: single.display_name,
            address: single.addr,
        })
        .collect())
}

/// Parse only the root header block; bodies are not decoded.
pub fn reader_headers(raw: &[u8]) -> Result<ReaderHeaders, AttachmentError> {
    let (headers, _) = mailparse::parse_headers(raw)?;
    Ok(ReaderHeaders {
        from: addresses(&headers, "From")?,
        reply_to: addresses(&headers, "Reply-To")?,
        to: addresses(&headers, "To")?,
        cc: addresses(&headers, "Cc")?,
        bcc: addresses(&headers, "Bcc")?,
        list_unsubscribe: headers.get_first_value("List-Unsubscribe"),
        list_unsubscribe_post: headers.get_first_value("List-Unsubscribe-Post"),
    })
}

#[cfg(test)]
mod tests {
    use {super::*, moonmail_core::MimeParser};

    #[test]
    fn duplicate_reply_to_matches_stalwart_parser_last_header()
    -> Result<(), Box<dyn std::error::Error>> {
        let raw = b"From: Trusted <trusted@example.com>\r\n\
Reply-To: Trusted <trusted@example.com>\r\n\
Reply-To: Attacker <attacker@evil.example>\r\n\
To: user@example.com\r\n\
Subject: Hi\r\n\r\nBody\r\n";
        let headers = reader_headers(raw)?;
        let parsed = crate::StalwartParser::default().parse(raw)?;
        assert_eq!(headers.reply_to.len(), 1);
        assert_eq!(headers.reply_to[0].address, "attacker@evil.example");
        assert_eq!(parsed.reply_to[0].address, headers.reply_to[0].address);
        Ok(())
    }
}
