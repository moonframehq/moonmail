use {
    anyhow::{Result, ensure},
    moonmail_core::{Protection, Protocol},
    moonmail_store::Draft,
    serde::{Deserialize, Serialize},
    std::collections::BTreeMap,
};

#[derive(Clone, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct SecuritySettings {
    /// Show a signed message from the bytes its signature covers, in the
    /// native reader, rather than the stored body in the chosen renderer.
    pub verified_rendering: bool,
    pub collect_certificates: bool,
    pub lookup_keys: bool,
    pub rules: Vec<Rule>,
    pub pgp_keys: BTreeMap<String, String>,
    pub smime_serials: BTreeMap<String, String>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub sender: Option<String>,
    pub recipient: Option<String>,
    pub protocol: Protocol,
    #[serde(default)]
    pub sign: bool,
    #[serde(default)]
    pub encrypt: bool,
}

impl Default for SecuritySettings {
    fn default() -> Self {
        Self {
            verified_rendering: true,
            collect_certificates: false,
            lookup_keys: false,
            rules: Vec::new(),
            pgp_keys: BTreeMap::new(),
            smime_serials: BTreeMap::new(),
        }
    }
}

fn matches(pattern: &str, address: &str) -> bool {
    pattern == "*"
        || pattern.eq_ignore_ascii_case(address)
        || pattern.strip_prefix("*@").is_some_and(|domain| {
            address
                .rsplit_once('@')
                .is_some_and(|(_, d)| domain.eq_ignore_ascii_case(d))
        })
}

impl SecuritySettings {
    pub fn validate(&self) -> Result<()> {
        for rule in &self.rules {
            for pattern in rule.sender.iter().chain(rule.recipient.iter()) {
                ensure!(
                    pattern == "*"
                        || moonmail_network::validate_address(&pattern.replace("*@", "any@"))
                            .is_ok(),
                    "Invalid security rule address"
                );
            }
        }
        for (address, value) in self.pgp_keys.iter().chain(&self.smime_serials) {
            moonmail_network::validate_address(address)?;
            ensure!(
                *address == address.to_ascii_lowercase()
                    && !value.is_empty()
                    && value.len() <= 128
                    && value.len().is_multiple_of(2)
                    && value.bytes().all(|b| b.is_ascii_hexdigit()),
                "Security key mappings require a lowercase address and hexadecimal identifier"
            );
        }
        for value in self.pgp_keys.values() {
            ensure!(
                matches!(value.len(), 40 | 64),
                "Use a full OpenPGP fingerprint"
            );
        }
        Ok(())
    }

    /// Record a rule's encryption on the draft itself. A draft that will be
    /// encrypted must never be uploaded to the server's Drafts folder, and the
    /// archive can see only the draft's own choice, not these rules.
    pub fn pin_encryption(&self, draft: &mut Draft) {
        if draft.protection.is_some() {
            return;
        }
        let rule = self.protection(draft);
        if rule.encrypt && rule.protocol.is_some() {
            draft.protection = Some(rule);
        }
    }

    pub fn protection(&self, draft: &Draft) -> Protection {
        if let Some(choice) = draft.protection {
            return choice;
        }
        if draft.redirect.is_some() || self.rules.is_empty() {
            return Protection::default();
        }
        let recipients: Vec<_> = [&draft.recipients, &draft.cc, &draft.bcc]
            .into_iter()
            .filter_map(|field| moonmail_network::parse_recipients(field).ok())
            .flatten()
            .collect();
        self.rules
            .iter()
            .find(|rule| {
                rule.sender
                    .as_ref()
                    .is_none_or(|s| matches(s, draft.sender()))
                    && rule
                        .recipient
                        .as_ref()
                        .is_none_or(|r| recipients.iter().any(|a| matches(r, &a.address)))
            })
            .map(|rule| Protection {
                protocol: Some(rule.protocol),
                sign: rule.sign,
                encrypt: rule.encrypt,
            })
            .unwrap_or_default()
    }
}
