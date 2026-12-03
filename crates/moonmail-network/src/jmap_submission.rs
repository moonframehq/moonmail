use {
    crate::{
        Submission, SubmissionFailure, WriteAccess,
        jmap::{Client, JmapError, Result, field},
        jmap_writes::pointer,
    },
    serde_json::{Value, json},
};
#[derive(Debug, thiserror::Error)]
pub enum SubmissionError {
    #[error("JMAP submission preparation failed")]
    Prepare(#[from] JmapError),
    #[error("JMAP submission outcome is uncertain; inspect Sent before retrying")]
    Unknown(#[source] JmapError),
}
fn lookup<'a>(v: &'a Value, key: &str, expected: &str) -> Result<&'a str> {
    let mut matches = v["list"]
        .as_array()
        .ok_or(JmapError::Protocol)?
        .iter()
        .filter(|v| {
            v[key]
                .as_str()
                .is_some_and(|s| s.eq_ignore_ascii_case(expected))
        });
    let id = field(matches.next().ok_or(JmapError::Rejected)?, "id")?;
    if matches.next().is_some() {
        return Err(JmapError::Rejected);
    }
    Ok(id)
}

/// Match a JMAP Identity by exact address first, then fall back to an RFC 8621
/// §6 domain wildcard identity (`*@domain`) when present and unambiguous.
fn lookup_identity<'a>(v: &'a Value, expected: &str) -> Result<&'a str> {
    let list = v["list"].as_array().ok_or(JmapError::Protocol)?;
    let mut exact = list.iter().filter(|v| {
        v["email"]
            .as_str()
            .is_some_and(|s| s.eq_ignore_ascii_case(expected))
    });
    if let Some(first) = exact.next() {
        if exact.next().is_some() {
            return Err(JmapError::Rejected);
        }
        return field(first, "id");
    }
    let Some((_, domain)) = expected.rsplit_once('@') else {
        return Err(JmapError::Rejected);
    };
    let wildcard = format!("*@{domain}");
    let mut matches = list.iter().filter(|v| {
        v["email"]
            .as_str()
            .is_some_and(|s| s.eq_ignore_ascii_case(&wildcard))
    });
    let id = field(matches.next().ok_or(JmapError::Rejected)?, "id")?;
    if matches.next().is_some() {
        return Err(JmapError::Rejected);
    }
    Ok(id)
}
impl Submission for Client {
    type Error = SubmissionError;
    fn failure(error: &Self::Error) -> SubmissionFailure {
        match error {
            SubmissionError::Unknown(_) => SubmissionFailure::Unknown,
            SubmissionError::Prepare(_) => SubmissionFailure::NotSubmitted,
        }
    }
    fn submit(
        &mut self,
        access: &WriteAccess,
        sender: &str,
        recipients: &[String],
        raw: &[u8],
    ) -> std::result::Result<(), Self::Error> {
        // Checked before any request: a read-only grant must never upload a draft.
        if !self.can_submit() {
            return Err(JmapError::Unsupported("mail submission for this account").into());
        }
        let identities = self.method("Identity/get", json!({}))?;
        let identity = lookup_identity(&identities, sender)?;
        let folders = self.method("Mailbox/get", json!({"properties":["id","role"]}))?;
        let drafts = lookup(&folders, "role", "drafts")?;
        let sent = lookup(&folders, "role", "sent")?;
        let blob = self.upload(access, raw)?;
        let imported = self.change(
            access,
            "Email/import",
            json!({
                "emails": {
                    "message": {
                        "blobId": blob,
                        "mailboxIds": { drafts: true },
                        "keywords": { "$draft": true, "$seen": true }
                    }
                }
            }),
        )?;
        let email = field(&imported["created"]["message"], "id")?;
        let rcpt = recipients
            .iter()
            .map(|r| json!({"email":r}))
            .collect::<Vec<_>>();
        let submission = json!({
            "create": {
                "send": {
                    "emailId": email,
                    "identityId": identity,
                    "envelope": { "mailFrom": { "email": sender }, "rcptTo": rcpt }
                }
            },
            "onSuccessUpdateEmail": {
                "#send": {
                    format!("mailboxIds/{}", pointer(drafts)): null,
                    format!("mailboxIds/{}", pointer(sent)): true,
                    "keywords/$draft": null
                }
            }
        });
        let response = self
            .change(access, "EmailSubmission/set", submission)
            .map_err(|error| match error {
                JmapError::Rejected | JmapError::Unauthorized => SubmissionError::Prepare(error),
                _ => SubmissionError::Unknown(error),
            })?;
        if response["notCreated"].get("send").is_some() {
            return Err(JmapError::Rejected.into());
        }
        field(&response["created"]["send"], "id").map_err(SubmissionError::Unknown)?;
        Ok(())
    }
}

impl Client {
    /// Moonmail sends JMAP mail only through EmailSubmission, so a connected
    /// account needs that capability and a sending identity for its address.
    pub fn check_identity(&self, address: &str) -> Result<()> {
        if !self.can_submit() {
            return Err(JmapError::Unsupported("mail submission for this account"));
        }
        let identities = self.method("Identity/get", json!({}))?;
        lookup_identity(&identities, address)?;
        Ok(())
    }
}
