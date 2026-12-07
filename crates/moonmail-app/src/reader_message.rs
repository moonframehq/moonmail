//! Everything the reader derives from the selected message's verified original
//! bytes: full address headers, the file strip, local CID images, attached
//! messages, a calendar summary and List-Unsubscribe methods. Built once per
//! selection; navigation queries never read message bodies.
use {
    crate::{
        reader_calendar::{self, EventSummary},
        reader_resources::{self, EmbeddedImages},
        reader_unsubscribe::{self, Unsubscribe},
    },
    anyhow::Result,
    moonmail_core::{Attachment, MailboxAddress, MessageSafety, MimeAttachments, MimeParser},
    moonmail_mime::MailparseParser,
    moonmail_network::{Account, Provider},
    serde::Serialize,
    std::{collections::HashSet, path::Path},
};

const MAX_ATTACHED: usize = 4;
const MAX_ATTACHED_BYTES: u64 = 8 * 1024 * 1024;
const MAX_CALENDAR_BYTES: u64 = 256 * 1024;

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct Field {
    pub label: &'static str,
    pub value: String,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct AttachedMessage {
    pub fields: Vec<Field>,
    #[serde(skip)]
    pub text: String,
    #[serde(skip)]
    pub html: Option<String>,
}

#[derive(Default)]
pub struct ReaderMessage {
    /// Address headers after From: To, Cc, Reply-To (when it differs), Bcc.
    pub fields: Vec<Field>,
    pub attachments: Vec<Attachment>,
    /// Same rule as the ingest flag: files other than inline CID resources.
    pub has_files: bool,
    pub images: EmbeddedImages,
    pub attached: Vec<AttachedMessage>,
    pub event: Option<EventSummary>,
    pub invitation: Option<Vec<u8>>,
    pub unsubscribe: Unsubscribe,
    pub safety: MessageSafety,
}

impl ReaderMessage {
    /// Files shown in the reader strip: everything except CID images that the
    /// HTML body actually rendered inline.
    pub fn strip(&self) -> Vec<&Attachment> {
        self.attachments
            .iter()
            .filter(|item| {
                !(item.inline
                    && item
                        .content_id
                        .as_ref()
                        .is_some_and(|cid| self.images.resources.contains_key(cid)))
            })
            .collect()
    }
}

pub fn address_list(addresses: &[MailboxAddress]) -> String {
    addresses
        .iter()
        .map(|address| match address.name.as_deref().map(str::trim) {
            Some(name) if !name.is_empty() && name != address.address => {
                format!("{name} <{}>", address.address)
            },
            _ => address.address.clone(),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn same_addresses(left: &[MailboxAddress], right: &[MailboxAddress]) -> bool {
    let set = |items: &[MailboxAddress]| {
        items
            .iter()
            .map(|item| item.address.to_ascii_lowercase())
            .collect::<HashSet<_>>()
    };
    set(left) == set(right)
}

fn push(fields: &mut Vec<Field>, label: &'static str, addresses: &[MailboxAddress]) {
    if !addresses.is_empty() {
        fields.push(Field {
            label,
            value: address_list(addresses),
        });
    }
}

fn date_label(value: Option<i64>) -> String {
    value
        .and_then(|value| time::OffsetDateTime::from_unix_timestamp(value).ok())
        .and_then(|date| {
            date.format(&time::format_description::well_known::Rfc2822)
                .ok()
        })
        .unwrap_or_default()
}

fn attached(bytes: &[u8]) -> Result<AttachedMessage> {
    let parsed = MailparseParser.parse(bytes)?;
    let mut fields = Vec::new();
    push(&mut fields, "From", &parsed.from);
    if let Some(subject) = parsed.subject.filter(|s| !s.is_empty()) {
        fields.push(Field {
            label: "Subject",
            value: subject,
        });
    }
    if parsed.date.is_some() {
        fields.push(Field {
            label: "Date",
            value: date_label(parsed.date),
        });
    }
    push(&mut fields, "To", &parsed.to);
    push(&mut fields, "Cc", &parsed.cc);
    Ok(AttachedMessage {
        fields,
        text: parsed.text_body.unwrap_or_default(),
        html: parsed.html_body,
    })
}

/// Derive the trusted receiving-server `authserv-id` domains for a connected
/// account. Imported or unconfigured accounts return an empty list so sender-
/// injected `Authentication-Results` headers are never treated as verified.
pub fn trusted_auth_domains(root: &Path, account: &str) -> Vec<String> {
    let Ok(Some(config)) = Account::load_for(root, account) else {
        return Vec::new();
    };
    let mut domains: Vec<String> = match config.provider {
        Provider::Fastmail => vec![
            "messagingengine.com".into(),
            "fastmail.com".into(),
            "fastmail.fm".into(),
        ],
        Provider::Google => vec!["google.com".into(), "gmail.com".into()],
        Provider::Microsoft => vec![
            "protection.outlook.com".into(),
            "outlook.com".into(),
            "hotmail.com".into(),
            "live.com".into(),
            "microsoft.com".into(),
        ],
        Provider::Icloud => vec![
            "icloud.com".into(),
            "me.com".into(),
            "mac.com".into(),
            "apple.com".into(),
        ],
        Provider::Yahoo => vec!["yahoo.com".into(), "yahoodns.net".into()],
        Provider::Aol => vec!["aol.com".into(), "yahoo.com".into(), "yahoodns.net".into()],
        Provider::Other => Vec::new(),
    };
    let mut add_host = |host: &str| {
        let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
        if host.is_empty() {
            return;
        }
        if !domains.contains(&host) {
            domains.push(host.clone());
        }
        let reg = moonmail_mime::registrable_domain(&host);
        if !reg.is_empty() && !domains.contains(&reg) {
            domains.push(reg);
        }
    };
    if !config.imap_host.is_empty() {
        add_host(&config.imap_host);
    }
    if !config.jmap_url.is_empty()
        && let Ok(url) = url::Url::parse(&config.jmap_url)
        && let Some(host) = url.host_str()
    {
        add_host(host);
    }
    domains
}

/// Inspect the original. `outgoing` says whether this copy lives in the user's
/// Sent or Drafts, the only place a stored Bcc header is shown. `html_cid`
/// says whether the HTML body references CID resources worth decoding.
pub fn read(
    raw: &[u8],
    outgoing: bool,
    html_cid: bool,
    trusted_auth: &[String],
) -> Result<ReaderMessage> {
    let parser = MailparseParser;
    let headers = moonmail_mime::reader_headers(raw)?;
    let mut fields = Vec::new();
    push(&mut fields, "To", &headers.to);
    push(&mut fields, "Cc", &headers.cc);
    if !headers.reply_to.is_empty() && !same_addresses(&headers.reply_to, &headers.from) {
        push(&mut fields, "Reply-To", &headers.reply_to);
    }
    if outgoing {
        push(&mut fields, "Bcc", &headers.bcc);
    }
    let attachments = parser.attachments(raw)?;
    let has_files = attachments
        .iter()
        .any(|item| !(item.inline && item.content_id.is_some()));
    let images = if html_cid {
        reader_resources::images(raw, &parser)?
    } else {
        EmbeddedImages::default()
    };
    let safety = moonmail_mime::inspect_safety_with_trust(raw, trusted_auth).unwrap_or_default();
    let mut message = ReaderMessage {
        fields,
        has_files,
        images,
        unsubscribe: reader_unsubscribe::parse(
            headers.list_unsubscribe.as_deref(),
            headers.list_unsubscribe_post.as_deref(),
        ),
        safety,
        ..Default::default()
    };
    for item in &attachments {
        let media = item.media_type.to_ascii_lowercase();
        if media == "message/rfc822"
            && message.attached.len() < MAX_ATTACHED
            && item.bytes <= MAX_ATTACHED_BYTES
        {
            // A malformed attached message stays a file in the strip.
            if let Ok(inner) = parser
                .attachment(raw, &item.id)
                .map_err(anyhow::Error::from)
                .and_then(|bytes| attached(&bytes))
            {
                message.attached.push(inner);
            }
        } else if message.event.is_none()
            && (matches!(media.as_str(), "text/calendar" | "application/ics")
                || item.name.to_ascii_lowercase().ends_with(".ics"))
            && item.bytes <= MAX_CALENDAR_BYTES
            && let Ok(bytes) = parser.attachment(raw, &item.id)
        {
            message.event = reader_calendar::summary(&bytes);
            if message
                .event
                .as_ref()
                .is_some_and(|e| e.method == "REQUEST")
            {
                message.invitation = Some(bytes)
            }
        }
    }
    message.attachments = attachments;
    Ok(message)
}

fn escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Attached messages as a fragment appended below the body. HTML bodies are
/// sanitized like the outer message, without any images.
pub fn attached_fragment(messages: &[AttachedMessage], rich: bool) -> String {
    let mut out = String::new();
    for message in messages {
        out.push_str(r#"<div class="mm-attached"><table class="mm-fields">"#);
        for field in &message.fields {
            out.push_str(&format!(
                "<tr><th>{}</th><td>{}</td></tr>",
                field.label,
                escape(&field.value)
            ));
        }
        out.push_str(r#"</table><div class="mm-attached-body">"#);
        match (&message.html, rich || message.text.trim().is_empty()) {
            (Some(html), true) => {
                out.push_str(&crate::page::sanitize_images(
                    html,
                    Default::default(),
                    Default::default(),
                ));
            },
            _ => out.push_str(&crate::page::plain_fragment(&message.text)),
        }
        out.push_str("</div></div>");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const RAW: &[u8] = b"From: \"Bob Fixture\" <bob@stal.test>\r\nReply-To: Lists <list@stal.test>\r\nTo: \"Alice Fixture\" <alice@stal.test>, carol@stal.test\r\nCc: =?utf-8?q?Dan=C3=A9?= <dane@stal.test>\r\nBcc: hidden@stal.test\r\nList-Unsubscribe: <https://lists.example.org/u/1>\r\nList-Unsubscribe-Post: List-Unsubscribe=One-Click\r\nSubject: Fixture\r\nContent-Type: multipart/mixed; boundary=outer\r\n\r\n--outer\r\nContent-Type: text/plain\r\n\r\nSee the attached note.\r\n--outer\r\nContent-Type: text/calendar; method=REQUEST\r\n\r\nBEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nSUMMARY:Planning\r\nDTSTART:20261201T090000Z\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n--outer\r\nContent-Type: message/rfc822\r\nContent-Disposition: attachment\r\n\r\nFrom: Inner Sender <inner@stal.test>\r\nSubject: Inner <b>subject</b>\r\nContent-Type: text/plain\r\n\r\nInner body <script>\r\n--outer--\r\n";

    #[test]
    fn headers_keep_names_and_bcc_is_only_shown_for_outgoing_copies() -> Result<()> {
        let message = read(RAW, false, false, &[])?;
        let labels: Vec<_> = message.fields.iter().map(|f| f.label).collect();
        assert_eq!(labels, ["To", "Cc", "Reply-To"]);
        assert_eq!(
            message.fields[0].value,
            "Alice Fixture <alice@stal.test>, carol@stal.test"
        );
        assert_eq!(message.fields[1].value, "Dané <dane@stal.test>");
        let outgoing = read(RAW, true, false, &[])?;
        assert_eq!(outgoing.fields.last().map(|f| f.label), Some("Bcc"));
        assert!(message.has_files);
        assert_eq!(
            message.event.as_ref().map(|e| e.title.as_str()),
            Some("Planning")
        );
        assert!(message.unsubscribe.one_click.is_some());
        assert_eq!(message.attached.len(), 1);
        let fragment = attached_fragment(&message.attached, false);
        assert!(fragment.contains("Inner Sender &lt;inner@stal.test&gt;"));
        assert!(fragment.contains("Inner &lt;b&gt;subject&lt;/b&gt;"));
        assert!(fragment.contains("Inner body &lt;script&gt;"));
        let names: Vec<_> = message.strip().iter().map(|a| a.name.clone()).collect();
        assert_eq!(names, ["invite.ics", "message.eml"]);
        let same = read(
            b"From: a@stal.test\r\nReply-To: A@stal.test\r\n\r\nbody",
            false,
            false,
            &[],
        )?;
        assert!(same.fields.is_empty() && !same.has_files);
        Ok(())
    }
}
