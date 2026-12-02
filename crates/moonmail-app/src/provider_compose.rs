//! Composer modes beyond Compose, Reply and Forward: the default From of a
//! new message, Reply to List, Forward as Attachment, Redirect, Markdown,
//! and recipient suggestions while typing To, Cc or Bcc.

use {super::*, moonmail_store::RecipientSuggestion};

/// The most suggestions shown under a recipient field.
const MOST_SUGGESTIONS: usize = 8;

/// Suggestions for the address being typed in one recipient field.
#[derive(Clone, Debug, serde::Serialize)]
pub(super) struct Suggestions {
    pub draft: String,
    pub field: String,
    /// The text they complete: from the last comma or semicolon to the caret.
    pub token: String,
    /// The caret's byte offset in the field when they were asked for.
    pub caret: usize,
    pub items: Vec<Suggestion>,
}

#[derive(Clone, Debug, serde::Serialize)]
pub(super) struct Suggestion {
    pub label: String,
    pub address: String,
    /// What replaces the token: the address with its name, then ", ".
    pub insert: String,
}

impl Mail {
    /// The account a new message is from: the selected mailbox's, the
    /// selected account's, or in the unified Inbox the selected message's,
    /// when that account can send; otherwise the first configured account.
    pub(super) fn compose_account(&self) -> Result<String> {
        let archive = self.archive()?;
        let candidate = if let Some(id) = self.query.mailbox {
            archive.mailbox_account(id)?
        } else if let Some(account) = &self.query.account {
            Some(account.clone())
        } else if self.query.unified_inbox
            && let Some(detail) = &self.selected
        {
            Some(archive.message_account(detail.summary.id)?)
        } else {
            None
        };
        if let Some(account) = candidate
            && self
                .sending_accounts()?
                .iter()
                .any(|item| item.email == account)
        {
            return Ok(account);
        }
        self.configured_account()
    }

    /// The draft for Reply to List, Forward as Attachment or Redirect of the
    /// selected message, from the account that received it.
    pub(super) fn message_mode_draft(&self, action: &str) -> Result<Draft> {
        let detail = self.loaded_selected().context("Select a message first")?;
        let id = detail.summary.id;
        let archive = self.archive()?;
        let original = archive.message_account(id)?;
        let account = if moonmail_network::validate_address(&original).is_ok() {
            original
        } else {
            self.configured_account()?
        };
        let blob = archive.message_blob(id)?;
        // Verified against its hash as it is read.
        let raw = FileBlobs::new(&self.root).get(&blob)?;
        let headers = archive.reply_headers(
            id,
            &moonmail_mime::StalwartParser::default(),
            &FileBlobs::new(&self.root),
        )?;
        let identity = self.choose_reply_identity(
            &account,
            &archive.identities(&account)?,
            Some(&headers),
            None,
            Some(&raw),
        )?;
        let mut draft = match action {
            "reply_list" => {
                let list = moonmail_mime::list_post_address(&raw)
                    .context("This message has no List-Post address to reply to")?;
                moonmail_network::compose_list_reply(&detail, headers, &account, &list)?
            },
            "forward_attachment" => {
                anyhow::ensure!(
                    raw.len() as u64 <= moonmail_store::MAX_ATTACHMENT_BYTES,
                    "This message is over 25 MiB; use Message → Forward Text Only instead"
                );
                let mut draft = moonmail_network::compose_forward_as_attachment(&detail, &account)?;
                draft.attachments.push(moonmail_store::DraftAttachment {
                    calendar_reply: false,
                    id: uuid::Uuid::new_v4().to_string(),
                    name: moonmail_network::attached_message_name(&detail.summary.subject),
                    blob: FileBlobs::attachments(&self.root).put(&raw)?,
                    bytes: raw.len() as u64,
                });
                draft
            },
            "redirect" => Draft {
                account: account.clone(),
                subject: detail.summary.subject.clone(),
                redirect: Some(moonmail_store::RedirectSource {
                    blob,
                    subject: detail.summary.subject.clone(),
                    from: if detail.summary.address.is_empty() {
                        detail.summary.sender.clone()
                    } else {
                        detail.summary.address.clone()
                    },
                }),
                ..Default::default()
            },
            _ => bail!("Unknown message action"),
        };
        draft.identity = identity;
        Ok(draft)
    }

    /// The frozen redirect of `draft`'s archived original.
    pub(super) fn prepare_redirect(
        &self,
        account: &Account,
        draft: &Draft,
    ) -> Result<moonmail_network::PreparedMessage> {
        let source = draft
            .redirect
            .as_ref()
            .context("This draft is not a redirect")?;
        let original = FileBlobs::new(&self.root)
            .get(&source.blob)
            .context("The redirected message is no longer in the archive")?;
        Ok(moonmail_network::prepare_redirect(
            account, draft, &original,
        )?)
    }

    /// Suggestions for the address before `caret` in a draft's recipient
    /// `field`, or none when nothing is being typed there.
    pub(super) fn suggest_recipients(
        &self,
        draft: &str,
        field: &str,
        value: &str,
        caret: usize,
    ) -> Result<Option<Suggestions>> {
        let Some(token) = token_before(value, caret) else {
            return Ok(None);
        };
        let present = value.to_lowercase();
        let items: Vec<_> = self
            .archive()?
            .recipient_suggestions(token, MOST_SUGGESTIONS + 4)?
            .into_iter()
            .filter(|item| !present.contains(&format!("{}>", item.address.to_lowercase())))
            .take(MOST_SUGGESTIONS)
            .map(suggestion)
            .collect();
        Ok((!items.is_empty()).then(|| Suggestions {
            draft: draft.to_owned(),
            field: field.to_owned(),
            token: token.to_owned(),
            caret,
            items,
        }))
    }
}

fn suggestion(item: RecipientSuggestion) -> Suggestion {
    let insert = moonmail_network::editable_recipients(&[moonmail_core::MailboxAddress {
        name: Some(item.name.clone()).filter(|name| !name.is_empty()),
        address: item.address.clone(),
    }]) + ", ";
    Suggestion {
        label: if item.name.is_empty() {
            item.address.clone()
        } else {
            format!("{} <{}>", item.name, item.address)
        },
        address: item.address,
        insert,
    }
}

/// The address being typed: the text from the last comma or semicolon
/// before `caret` up to it, without leading spaces. None when it is empty,
/// already a finished `Name <address>`, or `caret` is not in `value`.
pub(super) fn token_before(value: &str, caret: usize) -> Option<&str> {
    let before = value.get(..caret)?;
    let start = before.rfind([',', ';']).map_or(0, |at| at + 1);
    let token = before[start..].trim_start();
    (!token.trim().is_empty() && !token.contains('>')).then_some(token)
}

#[cfg(test)]
mod tests {
    use super::token_before;

    #[test]
    fn the_token_is_the_address_being_typed() {
        assert_eq!(token_before("al", 2), Some("al"));
        assert_eq!(token_before("Ann <ann@example.org>, bo", 25), Some("bo"));
        assert_eq!(token_before("a@example.org; c", 16), Some("c"));
        // The caret is in the first address: the text after it is not typed yet.
        assert_eq!(token_before("ann, bob", 3), Some("ann"));
        assert_eq!(token_before("Ann <ann@example.org>", 21), None);
        assert_eq!(token_before("ann, ", 5), None);
        assert_eq!(token_before("é", 1), None);
        assert_eq!(token_before("x", 9), None);
    }
}
