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
    let Some(header) = headers.get_first_header(name) else {
        return Ok(Vec::new());
    };
    Ok(mailparse::addrparse_header(header)?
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
