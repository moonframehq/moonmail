use {
    crate::{Error, Result},
    serde::{Deserialize, Serialize},
    std::{
        collections::{BTreeMap, HashSet},
        fs,
        io::Write,
        path::Path,
    },
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub email: String,
    #[serde(default)]
    pub provider: Provider,
    #[serde(default)]
    pub transport: Transport,
    // Optional for JMAP accounts; IMAP validation rejects empty values.
    #[serde(default)]
    pub imap_host: String,
    #[serde(default)]
    pub imap_port: u16,
    #[serde(default)]
    pub imap_tls: TlsMode,
    #[serde(default)]
    pub imap_username: String,
    #[serde(default)]
    pub smtp_host: String,
    #[serde(default)]
    pub smtp_port: u16,
    #[serde(default)]
    pub smtp_tls: TlsMode,
    #[serde(default)]
    pub smtp_username: String,
    #[serde(default)]
    pub sent_copy: SentCopy,
    /// JMAP session resource for an Other Mail Account. Empty for Fastmail,
    /// which always uses its fixed session URL.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub jmap_url: String,
    #[serde(default, skip_serializing_if = "JmapAuth::is_default")]
    pub jmap_auth: JmapAuth,
    /// Basic-authentication login. Empty means the account address.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub jmap_username: String,
    /// The sender's name in From when a draft has no explicit identity.
    #[serde(default)]
    pub name: String,
    /// The account's description in the sidebar and Settings; empty shows the address.
    #[serde(default)]
    pub label: String,
    /// Optional pattern matching additional addresses received by this account
    /// (e.g. `*@example.com` or `.*@example\.com`). Empty disables pattern matching.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub address_pattern: String,
    /// An offline account keeps its local mail but starts no network work:
    /// no sync, no IDLE, no sending.
    #[serde(default)]
    pub offline: bool,
    /// A read-only account downloads mail but never changes the server: no
    /// sending, no flag, keyword or label changes, no moves or deletions, no
    /// folder edits, and no draft or Sent uploads. Changes made in Moonmail
    /// stay queued and go out once the account is writable again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub read_only: bool,
    /// Automatic refresh per mailbox name, in minutes; 0 refreshes it only on
    /// an explicit Sync. Mailboxes not listed follow the account-wide interval.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub mailbox_schedules: BTreeMap<String, u16>,
    /// Certificates the user chose to trust for this account although the
    /// system does not. See `certificate_trust`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub certificate_pins: Vec<crate::CertificatePin>,
}

/// How a generic JMAP account authenticates its HTTP requests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum JmapAuth {
    /// `Authorization: Bearer`, for an API token or access token.
    #[default]
    Bearer,
    /// `Authorization: Basic` with the JMAP login and its password.
    Basic,
}

impl JmapAuth {
    fn is_default(&self) -> bool {
        *self == Self::Bearer
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Transport {
    #[default]
    Imap,
    Jmap,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SentCopy {
    #[default]
    Server,
    Append,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    #[default]
    Fastmail,
    Google,
    Microsoft,
    Icloud,
    Yahoo,
    Aol,
    Other,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TlsMode {
    #[default]
    Implicit,
    Starttls,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum SavedAccounts {
    Collection { accounts: Vec<Account> },
    Legacy(Box<Account>),
}

const MAX_ACCOUNTS: usize = 32;

impl Account {
    pub fn fastmail(email: &str) -> Result<Self> {
        Self::preset(Provider::Fastmail, email)
    }

    pub fn preset(provider: Provider, email: &str) -> Result<Self> {
        validate_address(email)?;
        let (imap, smtp, smtp_port, smtp_tls) = match provider {
            Provider::Fastmail => (
                "imap.fastmail.com",
                "smtp.fastmail.com",
                465,
                TlsMode::Implicit,
            ),
            Provider::Google => ("imap.gmail.com", "smtp.gmail.com", 465, TlsMode::Implicit),
            Provider::Microsoft => (
                "outlook.office365.com",
                if email.rsplit_once('@').is_some_and(|(_, domain)| {
                    matches!(
                        domain.to_ascii_lowercase().as_str(),
                        "outlook.com" | "hotmail.com" | "live.com" | "msn.com"
                    )
                }) {
                    "smtp-mail.outlook.com"
                } else {
                    "smtp.office365.com"
                },
                587,
                TlsMode::Starttls,
            ),
            Provider::Icloud => (
                "imap.mail.me.com",
                "smtp.mail.me.com",
                587,
                TlsMode::Starttls,
            ),
            Provider::Yahoo => (
                "imap.mail.yahoo.com",
                "smtp.mail.yahoo.com",
                465,
                TlsMode::Implicit,
            ),
            Provider::Aol => ("imap.aol.com", "smtp.aol.com", 465, TlsMode::Implicit),
            Provider::Other => ("", "", 587, TlsMode::Starttls),
        };
        Ok(Self {
            email: email.to_owned(),
            provider,
            transport: Transport::Imap,
            imap_host: imap.into(),
            imap_port: 993,
            imap_tls: TlsMode::Implicit,
            imap_username: String::new(),
            smtp_host: smtp.into(),
            smtp_port,
            smtp_tls,
            smtp_username: String::new(),
            sent_copy: if matches!(provider, Provider::Google | Provider::Fastmail) {
                SentCopy::Server
            } else {
                SentCopy::Append
            },
            jmap_url: String::new(),
            jmap_auth: JmapAuth::Bearer,
            jmap_username: String::new(),
            name: String::new(),
            label: String::new(),
            address_pattern: String::new(),
            offline: false,
            read_only: false,
            mailbox_schedules: BTreeMap::new(),
            certificate_pins: Vec::new(),
        })
    }

    /// The JMAP login for Basic authentication.
    pub fn jmap_login(&self) -> &str {
        if self.jmap_username.is_empty() {
            &self.email
        } else {
            &self.jmap_username
        }
    }

    /// The session resource this account discovers. Fastmail is fixed; an
    /// Other Mail Account uses its validated `jmap_url`.
    pub fn jmap_session(&self) -> &str {
        if self.provider == Provider::Fastmail {
            crate::jmap::SESSION
        } else {
            &self.jmap_url
        }
    }

    /// A JMAP account on any server other than Fastmail.
    pub fn generic_jmap(&self) -> bool {
        self.transport == Transport::Jmap && self.provider == Provider::Other
    }

    pub fn imap_login(&self) -> &str {
        if self.imap_username.is_empty() {
            &self.email
        } else {
            &self.imap_username
        }
    }

    pub fn smtp_login(&self) -> &str {
        if self.smtp_username.is_empty() {
            &self.email
        } else {
            &self.smtp_username
        }
    }

    pub fn validate(&self) -> Result<()> {
        validate_address(&self.email)?;
        if self.transport == Transport::Jmap {
            return self.validate_jmap();
        }
        if !self.jmap_url.is_empty() || !self.jmap_username.is_empty() {
            return Err(Error::Invalid("JMAP settings require the JMAP transport"));
        }
        self.validate_servers()
    }

    fn validate_jmap(&self) -> Result<()> {
        match self.provider {
            Provider::Fastmail => {
                if !self.jmap_url.is_empty()
                    || self.jmap_auth != JmapAuth::Bearer
                    || !self.jmap_username.is_empty()
                {
                    return Err(Error::Invalid(
                        "Fastmail JMAP uses its own session URL and an API or OAuth token",
                    ));
                }
                // The OAuth binding compares these preset hosts.
                self.validate_servers()
            },
            Provider::Other => {
                if crate::jmap_endpoint::session_url(&self.jmap_url)? != self.jmap_url {
                    return Err(Error::Invalid(
                        "Enter the JMAP session URL, such as https://mail.example.com/.well-known/jmap",
                    ));
                }
                if self.jmap_username.len() > 320
                    || self.jmap_username.chars().any(char::is_control)
                {
                    return Err(Error::Invalid("Invalid JMAP username"));
                }
                self.validate_common()
            },
            _ => Err(Error::Invalid(
                "JMAP is available for Fastmail and Other Mail Account",
            )),
        }
    }

    fn validate_common(&self) -> Result<()> {
        for text in [&self.name, &self.label] {
            if text.chars().count() > 128 || text.chars().any(char::is_control) {
                return Err(Error::Invalid(
                    "Names and descriptions are at most 128 characters on one line",
                ));
            }
        }
        crate::address_pattern::validate(&self.address_pattern)?;
        crate::mailbox_schedule::validate(&self.mailbox_schedules)?;
        crate::certificate_trust::validate_pins(self)
    }

    fn validate_servers(&self) -> Result<()> {
        for host in [&self.imap_host, &self.smtp_host] {
            if !valid_host(host) {
                return Err(Error::Invalid(
                    "Enter a server hostname, without a URL or port",
                ));
            }
        }
        self.validate_common()?;
        if self.imap_port == 0 || self.smtp_port == 0 {
            return Err(Error::Invalid("Server ports must be between 1 and 65535"));
        }
        for username in [&self.imap_username, &self.smtp_username] {
            if username.len() > 320 || username.chars().any(char::is_control) {
                return Err(Error::Invalid("Invalid mail server username"));
            }
        }
        Ok(())
    }

    /// Preflight registry validation before any browser or credential operation.
    pub fn check_registration(&self, root: &Path) -> Result<()> {
        let mut accounts = Self::load_all(root)?;
        if let Some(previous) = accounts.iter().find(|a| a.email == self.email) {
            self.check_transport_change(root, previous)?;
        }
        accounts.retain(|account| account.email != self.email);
        accounts.push(self.clone());
        Self::validate_accounts(&accounts)
    }

    fn check_transport_change(&self, root: &Path, previous: &Self) -> Result<()> {
        if previous.transport != self.transport && root.join("archive.sqlite3").exists() {
            let archive = moonmail_store::Archive::open_read_only(root)?;
            if archive.mail_edits_pending(&self.email)?
                || !archive.pending_sent_copies(&self.email)?.is_empty()
            {
                return Err(Error::Invalid(
                    "Sync queued edits and Sent copies before changing mail transport",
                ));
            }
        }
        Ok(())
    }

    pub fn load(root: &Path) -> Result<Option<Self>> {
        Ok(Self::load_all(root)?.into_iter().next())
    }

    /// Registration order is stable; the first account is the default. Legacy
    /// single-account files are read without modification until the next write.
    pub fn load_all(root: &Path) -> Result<Vec<Self>> {
        match fs::read(root.join("account.json")) {
            Ok(bytes) => {
                let accounts = match serde_json::from_slice(&bytes)? {
                    SavedAccounts::Collection { accounts } => accounts,
                    SavedAccounts::Legacy(account) => vec![*account],
                };
                Self::validate_accounts(&accounts)?;
                Ok(accounts)
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(error) => Err(error.into()),
        }
    }

    /// Resolve the owning account exactly. Never substitute the default for a
    /// disconnected draft or outbox account.
    pub fn load_for(root: &Path, email: &str) -> Result<Option<Self>> {
        Ok(Self::load_all(root)?
            .into_iter()
            .find(|account| account.email == email))
    }

    pub fn save(&self, root: &Path) -> Result<()> {
        let mut accounts = Self::load_all(root)?;
        if let Some(account) = accounts
            .iter_mut()
            .find(|account| account.email == self.email)
        {
            self.check_transport_change(root, account)?;
            *account = self.clone();
        } else {
            accounts.push(self.clone());
        }
        Self::persist(root, &accounts)
    }

    /// Removing an account retains all local mail and frozen drafts/outbox.
    pub fn remove(root: &Path, email: &str) -> Result<()> {
        let mut accounts = Self::load_all(root)?;
        accounts.retain(|account| account.email != email);
        Self::persist(root, &accounts)
    }

    fn validate_accounts(accounts: &[Self]) -> Result<()> {
        if accounts.len() > MAX_ACCOUNTS {
            return Err(Error::Invalid(
                "At most 32 connected accounts are supported",
            ));
        }
        let mut addresses = HashSet::new();
        for account in accounts {
            account.validate()?;
            if !addresses.insert(&account.email) {
                return Err(Error::Invalid("Duplicate connected account"));
            }
        }
        Ok(())
    }

    // Writers run under the app's archive lock. Publish the entire registry in
    // one atomic replacement, preserving the previous file on any failure.
    fn persist(root: &Path, accounts: &[Self]) -> Result<()> {
        Self::validate_accounts(accounts)?;
        fs::create_dir_all(root)?;
        let mut file = tempfile::NamedTempFile::new_in(root)?;
        file.write_all(&serde_json::to_vec_pretty(
            &serde_json::json!({"accounts": accounts}),
        )?)?;
        file.as_file().sync_all()?;
        file.persist(root.join("account.json"))
            .map_err(|error| error.error)?;
        Ok(())
    }
}

/// A DNS hostname: no URL, port, IP literal or empty label.
pub(crate) fn valid_host(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 253
        && host.split('.').all(|part| {
            !part.is_empty()
                && part.len() <= 63
                && !part.starts_with('-')
                && !part.ends_with('-')
                && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

pub fn validate_address(address: &str) -> Result<()> {
    if address.contains(['\r', '\n', '\0']) || !address.is_ascii() {
        return Err(Error::Invalid(
            "Use an ASCII email address without a display name",
        ));
    }
    let addresses = mailparse::addrparse(address)?;
    if addresses.len() != 1 {
        return Err(Error::Invalid("Enter one email address"));
    }
    match &addresses[0] {
        mailparse::MailAddr::Single(single)
            if single.addr == address
                && address
                    .rsplit_once('@')
                    .is_some_and(|(local, domain)| !local.is_empty() && !domain.is_empty()) =>
        {
            Ok(())
        },
        _ => Err(Error::Invalid(
            "Enter a bare email address, such as you@example.com",
        )),
    }
}
