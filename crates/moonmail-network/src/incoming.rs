use {
    crate::{
        Account, Error, ExposeSecret, LoginSecret, Provider, Result, SecretString, TlsMode,
        WriteAccess, auth::account_bearer,
    },
    moonmail_core::{FolderChange, MailboxRole},
    std::{
        net::{TcpStream, ToSocketAddrs},
        time::Duration,
    },
};

pub struct RemoteFolder {
    pub name: String,
    pub delimiter: Option<String>,
    pub selectable: bool,
    pub role: Option<MailboxRole>,
}
pub use moonmail_store::SyncMessage as RemoteMessage;
use {
    moonmail_store::{InventoryKind, SyncCheckpoint, SyncFlags},
    std::collections::{HashMap, HashSet},
};

pub enum InventoryBatch<'a> {
    Metadata(&'a [RemoteMessage]),
    Flags(&'a [SyncFlags]),
    Live(&'a [u32]),
    Vanished(u32, u32),
}

pub enum ScanOutcome {
    Unchanged(SyncCheckpoint),
    Complete {
        kind: InventoryKind,
        modseq: Option<u64>,
    },
}
pub struct RemoteSnapshot {
    pub epoch: u32,
    pub messages: Vec<RemoteMessage>,
}

#[derive(Debug, thiserror::Error)]
pub enum ScanError<I, S> {
    #[error("mailbox inventory failed")]
    Incoming(#[source] I),
    #[error("mailbox inventory consumer stopped")]
    Sink(#[source] S),
}

pub struct RemoteUid {
    pub epoch: u32,
    pub exists: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum DraftAppend {
    Saved { epoch: u32, uid: u32 },
    Unverified,
    Unsupported,
}
#[derive(Debug, PartialEq, Eq)]
pub enum ExpungeOutcome {
    Removed,
    Stale,
    Unsupported,
}
pub enum MoveOutcome {
    /// Acknowledged; the server reported no usable destination UID.
    Moved,
    /// Acknowledged with a one-message COPYUID mapping: the destination
    /// copy's UIDVALIDITY and UID.
    MovedTo {
        epoch: u32,
        uid: u32,
    },
    Unsupported,
}

#[derive(Debug, PartialEq, Eq)]
pub enum KeywordOutcome {
    Applied,
    Unsupported,
    Stale,
}

pub enum FolderOutcome {
    Applied,
    /// No namespace mutation was dispatched.
    Unsupported,
}

/// Whether a folder holds a message with a given Message-ID.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Presence {
    Found,
    Missing,
    /// The adapter or server cannot search headers: no conclusion.
    Unknown,
}

pub enum CopyOutcome {
    /// No mutating command was sent; targeted removal is unavailable as well.
    Unsupported,
    /// COPY succeeded, but the server supplied no usable one-message mapping.
    Unverified,
    Copied {
        epoch: u32,
        uid: u32,
    },
}

/// A connection-owning, blocking adapter. A snapshot is authoritative only after
/// successful SELECT and complete UID/flag enumeration. Fetch must not mark read.
pub trait IncomingMail {
    type Error: std::error::Error + Send + Sync + 'static;

    fn supports_gmail(&self) -> bool {
        false
    }

    /// The complete LIST namespace, including unselectable folders. Return an
    /// error, never a partial list, if enumeration or its final response fails.
    /// This is not a subscription-filtered list: absence retires remote state.
    fn folders(&mut self) -> std::result::Result<Vec<RemoteFolder>, Self::Error>;

    /// Read-only epoch precondition for a selectable folder. Native adapters
    /// should use EXAMINE rather than enumerating its messages.
    fn folder_epoch(&mut self, folder: &str) -> std::result::Result<u32, Self::Error> {
        Ok(self.snapshot(folder)?.epoch)
    }

    fn snapshot(&mut self, folder: &str) -> std::result::Result<RemoteSnapshot, Self::Error>;

    /// Enumerate metadata in batches of at most 1000, within one SELECT epoch
    /// and a fixed inclusive UID upper bound. Call the sink even when empty.
    /// Only Ok means the whole scan completed. Errors/cancellation must never
    /// make a partial inventory authoritative. Concurrent arrivals beyond the
    /// upper bound are deferred; expunges may disappear on the next scan.
    /// The compatibility default materializes snapshot; native adapters override.
    fn scan<S>(
        &mut self,
        folder: &str,
        mut sink: impl FnMut(u32, u32, &[RemoteMessage]) -> std::result::Result<(), S>,
    ) -> std::result::Result<(), ScanError<Self::Error, S>> {
        let snapshot = self.snapshot(folder).map_err(ScanError::Incoming)?;
        // Legacy snapshots cover the entire namespace, including an empty
        // mailbox after its highest UID was expunged. Max(observed UID) is not
        // a valid deletion boundary in that case.
        let upper = u32::MAX;
        sink(snapshot.epoch, upper, &[]).map_err(ScanError::Sink)?;
        for batch in snapshot.messages.chunks(1000) {
            sink(snapshot.epoch, upper, batch).map_err(ScanError::Sink)?;
        }
        Ok(())
    }

    /// Emit one selected epoch and upper UID throughout a scan. Metadata and
    /// flag batches contain at most 1000 UIDs. Only the completed outcome
    /// authorizes publishing changes or using a new modification sequence.
    fn scan_changes<S>(
        &mut self,
        folder: &str,
        _previous: Option<SyncCheckpoint>,
        mut sink: impl FnMut(u32, u32, InventoryBatch<'_>) -> std::result::Result<(), S>,
    ) -> std::result::Result<ScanOutcome, ScanError<Self::Error, S>> {
        self.scan(folder, |epoch, upper, rows| {
            sink(epoch, upper, InventoryBatch::Metadata(rows))
        })?;
        Ok(ScanOutcome::Complete {
            kind: InventoryKind::Full,
            modseq: None,
        })
    }

    /// A missing entry is retried individually. Adapters without batch support
    /// leave all UIDs for the cancellable single-message path. A tagged batch
    /// rejection can return an empty map. Transport errors end the sync.
    fn fetch_batch(
        &mut self,
        _uids: &[u32],
    ) -> std::result::Result<HashMap<u32, Vec<u8>>, Self::Error> {
        Ok(HashMap::new())
    }

    fn fetch(&mut self, uid: u32) -> std::result::Result<Option<Vec<u8>>, Self::Error>;

    /// Look `message_id` (without angle brackets) up in `folder`, changing
    /// nothing on the server. Used when a queued transfer's source is already
    /// gone, to tell "another app filed it there" from "it is gone". May change
    /// the selected mailbox; callers select again before mutating.
    fn find_message_id(
        &mut self,
        _folder: &str,
        _message_id: &str,
    ) -> std::result::Result<Presence, Self::Error> {
        Ok(Presence::Unknown)
    }

    /// Select the source and validate one UID without mutating it. The selected
    /// mailbox remains current for flags/MOVE. Native adapters should bound this
    /// probe to one UID instead of enumerating the whole folder for every move.
    fn select_uid(
        &mut self,
        folder: &str,
        uid: u32,
    ) -> std::result::Result<RemoteUid, Self::Error> {
        let snapshot = self.snapshot(folder)?;
        Ok(RemoteUid {
            epoch: snapshot.epoch,
            exists: snapshot.messages.iter().any(|message| message.uid == uid),
        })
    }

    /// SHA-256 of exact selected-message bytes, or None for missing/oversized
    /// messages. Native implementations must bound the body fetch to 64 MiB.
    fn message_digest(&mut self, uid: u32) -> std::result::Result<Option<String>, Self::Error> {
        use sha2::{Digest, Sha256};
        Ok(self
            .fetch(uid)?
            .filter(|raw| raw.len() <= 64 * 1024 * 1024)
            .map(|raw| {
                Sha256::digest(raw)
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect()
            }))
    }
}

/// The server-changing half of an adapter. Every method takes a
/// [`WriteAccess`], which only a writable account can produce.
pub trait RemoteChanges: IncomingMail {
    /// Append one editable MIME message with Draft and Seen flags. A transport
    /// error can follow a committed append; reconcile the journaled Message-ID.
    fn append_draft(
        &mut self,
        _access: &WriteAccess,
        _mailbox: &str,
        _raw: &[u8],
    ) -> std::result::Result<DraftAppend, Self::Error> {
        Ok(DraftAppend::Unsupported)
    }

    /// Re-select and verify the epoch before touching flags. Missing in the
    /// expected epoch counts as removed. Unsupported sends no mutation.
    fn expunge_uid(
        &mut self,
        _access: &WriteAccess,
        _mailbox: &str,
        _epoch: u32,
        _uid: u32,
    ) -> std::result::Result<ExpungeOutcome, Self::Error> {
        Ok(ExpungeOutcome::Unsupported)
    }

    /// Append exact accepted MIME to Sent. False means unsupported and no
    /// command was dispatched; an error may follow a committed append.
    fn append_sent(
        &mut self,
        _access: &WriteAccess,
        _mailbox: &str,
        _raw: &[u8],
    ) -> std::result::Result<bool, Self::Error> {
        Ok(false)
    }

    /// Exactly one CREATE/RENAME/DELETE command. Any error may follow a committed
    /// namespace mutation. Never retry automatically or expunge on closing.
    fn edit_folder(
        &mut self,
        _access: &WriteAccess,
        _change: &FolderChange,
    ) -> std::result::Result<FolderOutcome, Self::Error> {
        Ok(FolderOutcome::Unsupported)
    }

    fn flag(
        &mut self,
        _access: &WriteAccess,
        uid: u32,
        kind: &str,
        value: bool,
    ) -> std::result::Result<(), Self::Error>;

    /// Select and validate UIDVALIDITY/UID and permanent keyword support before
    /// idempotent +/-FLAGS.SILENT. Errors remain retryable; never replace FLAGS.
    fn keyword(
        &mut self,
        _access: &WriteAccess,
        _folder: &str,
        _epoch: u32,
        _uid: u32,
        _keyword: &str,
        _value: bool,
    ) -> std::result::Result<KeywordOutcome, Self::Error> {
        Ok(KeywordOutcome::Unsupported)
    }

    fn gmail_label(
        &mut self,
        _access: &WriteAccess,
        _folder: &str,
        _epoch: u32,
        _uid: u32,
        _label: &str,
        _value: bool,
    ) -> std::result::Result<KeywordOutcome, Self::Error> {
        Ok(KeywordOutcome::Unsupported)
    }

    /// Move one UID from the selected mailbox. MovedTo carries the destination
    /// UID when the server reports one. Unsupported means no command was
    /// sent. Any error may follow a successful remote mutation and is uncertain.
    /// This method never performs a copy/delete fallback itself.
    fn move_message(
        &mut self,
        _access: &WriteAccess,
        _uid: u32,
        _destination: &str,
    ) -> std::result::Result<MoveOutcome, Self::Error> {
        Ok(MoveOutcome::Unsupported)
    }

    /// Copy one selected UID only when targeted source removal is supported.
    /// Copied identifies the destination UID/UIDVALIDITY from the acknowledged
    /// COPY response. Errors may follow a committed copy. Never remove source.
    fn copy_for_move(
        &mut self,
        _access: &WriteAccess,
        _uid: u32,
        _destination: &str,
    ) -> std::result::Result<CopyOutcome, Self::Error> {
        Ok(CopyOutcome::Unsupported)
    }

    /// Copy without source removal. Unverified means COPY was acknowledged but
    /// provided no usable UID mapping; that is a completed standalone copy.
    /// Any error may follow a committed copy and must not trigger automatic retry.
    fn copy_message(
        &mut self,
        _access: &WriteAccess,
        _uid: u32,
        _destination: &str,
    ) -> std::result::Result<CopyOutcome, Self::Error> {
        Ok(CopyOutcome::Unsupported)
    }

    /// Mark only this UID deleted, then UID EXPUNGE only this UID. Never issue
    /// ordinary EXPUNGE or CLOSE. Caller has verified the destination bytes and
    /// reselected/revalidated the source epoch. Errors are uncertain.
    fn remove_copied_source(
        &mut self,
        _access: &WriteAccess,
        _uid: u32,
    ) -> std::result::Result<MoveOutcome, Self::Error> {
        Ok(MoveOutcome::Unsupported)
    }
}

/// The connection is private to this module: other code reads through the
/// methods below and changes the server only through [`RemoteChanges`], whose
/// methods need a [`WriteAccess`]. Nothing else can send a raw IMAP command.
pub struct RustImap {
    session: imap::Session<crate::idle::IdleStream>,
    wire: crate::idle::IdleStream,
    gmail_folders: bool,
    special_use: bool,
    gmail: bool,
    condstore: bool,
    qresync: bool,
    /// Refuse every command that changes the server and open mailboxes with
    /// EXAMINE, for a read-only account.
    read_only: bool,
}

struct Bearer {
    payload: SecretString,
    xoauth2: bool,
}

impl imap::Authenticator for Bearer {
    type Response = Vec<u8>;
    fn process(&self, challenge: &[u8]) -> Vec<u8> {
        if challenge.is_empty() {
            self.payload.expose_secret().as_bytes().to_vec()
        } else if self.xoauth2 {
            Vec::new()
        } else {
            vec![1]
        }
    }
}

impl RustImap {
    pub fn connect(account: &Account, secret: &LoginSecret) -> Result<Self> {
        // A pinned host skips system trust; connect_with_tls then requires the pin.
        let connector = if account.certificate_pin(&account.imap_host).is_some() {
            crate::certificate_trust::pinned_imap_connector()?
        } else {
            native_tls::TlsConnector::new()?
        };
        Self::connect_with_tls(account, secret, &connector)
    }

    /// Connect with caller-supplied trust roots (for private servers and fixtures).
    pub fn connect_with_tls(
        account: &Account,
        secret: &LoginSecret,
        connector: &native_tls::TlsConnector,
    ) -> Result<Self> {
        account.validate()?;
        let timeout = Duration::from_secs(30);
        let mut socket = None;
        let mut last_error = None;
        for address in (account.imap_host.as_str(), account.imap_port)
            .to_socket_addrs()
            .map_err(imap::Error::Io)?
        {
            match TcpStream::connect_timeout(&address, timeout) {
                Ok(stream) => {
                    socket = Some(stream);
                    break;
                },
                Err(error) => last_error = Some(error),
            }
        }
        let socket = socket.ok_or_else(|| {
            last_error
                .map(Error::Io)
                .unwrap_or(Error::Invalid("No IMAP socket addresses resolved"))
        })?;
        socket.set_read_timeout(Some(timeout))?;
        socket.set_write_timeout(Some(timeout))?;
        let greeted = account.imap_tls == TlsMode::Starttls;
        let socket = if greeted {
            let mut client = imap::Client::new(socket);
            client.read_greeting()?;
            crate::imap_tls::upgrade(client)?
        } else {
            socket
        };
        let tls = connector.connect(&account.imap_host, socket).map_err(|_| {
            crate::CertificateError::Handshake {
                host: account.imap_host.clone(),
                port: account.imap_port,
            }
        })?;
        // Before the greeting or any credential: a pinned host must present
        // exactly the pinned certificate.
        if let Some(pin) = account.certificate_pin(&account.imap_host) {
            let presented = tls.peer_certificate()?.map(|c| c.to_der()).transpose()?;
            crate::certificate_trust::check_pin(&account.imap_host, pin, presented.as_deref())?;
        }
        let wire = crate::idle::IdleStream::new(tls);
        let mut client = imap::Client::new(wire.clone());
        if !greeted {
            client.read_greeting()?;
        }
        let mut session = if secret.bearer {
            let capabilities = client.capabilities()?;
            let (mechanism, payload) = if capabilities.has_str("AUTH=OAUTHBEARER") {
                (
                    "OAUTHBEARER",
                    account_bearer(
                        account.imap_login(),
                        &account.imap_host,
                        account.imap_port,
                        &secret.value,
                    ),
                )
            } else if capabilities.has_str("AUTH=XOAUTH2") {
                (
                    "XOAUTH2",
                    format!(
                        "user={}\x01auth=Bearer {}\x01\x01",
                        account.imap_login(),
                        secret.value.expose_secret()
                    )
                    .into(),
                )
            } else {
                return Err(Error::Invalid(
                    "Server does not advertise OAuth IMAP authentication",
                ));
            };
            tracing::debug!(mechanism, "authenticating IMAP connection");
            client
                .authenticate(
                    mechanism,
                    &Bearer {
                        payload,
                        xoauth2: mechanism == "XOAUTH2",
                    },
                )
                .map_err(|(error, _)| {
                    let response = match &error {
                        imap::Error::Bad(_) => "BAD",
                        imap::Error::No(_) => "NO",
                        imap::Error::Bye(_) => "BYE",
                        imap::Error::Io(_) | imap::Error::ConnectionLost => "transport",
                        _ => "protocol",
                    };
                    tracing::warn!(mechanism, response, "IMAP authentication failed");
                    match error {
                        imap::Error::No(_) => Error::LoginRejected,
                        e => Error::Imap(e),
                    }
                })?
        } else {
            client
                .login(account.imap_login(), secret.value.expose_secret())
                .map_err(|(error, _)| match error {
                    imap::Error::No(_) => Error::LoginRejected,
                    e => Error::Imap(e),
                })?
        };
        tracing::debug!("IMAP authenticated, requesting session capabilities");
        let caps = session.capabilities()?;
        let gmail = caps.has_str("X-GM-EXT-1");
        let condstore = caps.has_str("CONDSTORE") || caps.has_str("QRESYNC");
        let special_use = caps.has_str("SPECIAL-USE");
        // ENABLE is valid only before the first mailbox selection.
        let qresync = if caps.has_str("QRESYNC") {
            match session.run_command_and_read_response("ENABLE QRESYNC") {
                Ok(response) => response.split(|b| *b == b'\n').any(|line| {
                    let mut words = line
                        .split(|b| b.is_ascii_whitespace())
                        .filter(|word| !word.is_empty());
                    words.next() == Some(b"*".as_slice())
                        && words
                            .next()
                            .is_some_and(|w| w.eq_ignore_ascii_case(b"ENABLED"))
                        && words.any(|w| w.eq_ignore_ascii_case(b"QRESYNC"))
                }),
                Err(imap::Error::No(_) | imap::Error::Bad(_)) => false,
                Err(e) => return Err(e.into()),
            }
        } else {
            false
        };
        Ok(Self {
            gmail,
            wire,
            session,
            gmail_folders: gmail || account.provider == Provider::Google,
            special_use,
            condstore,
            qresync,
            read_only: !account.can_write(),
        })
    }

    /// APPEND `raw` to `folder` marked Seen, keeping the server's receipt.
    pub(crate) fn append_seen(
        &mut self,
        _access: &WriteAccess,
        folder: &str,
        raw: &[u8],
    ) -> Result<imap::types::Appended> {
        self.writable()?;
        Ok(self
            .session
            .append(folder, raw)
            .flag(imap::types::Flag::Seen)
            .finish()?)
    }

    pub(crate) fn has_capability(&mut self, name: &str) -> Result<bool> {
        Ok(self.session.capabilities()?.has_str(name))
    }

    /// Open `folder` read-only.
    pub(crate) fn examine(&mut self, folder: &str) -> Result<imap::types::Mailbox> {
        Ok(self.session.examine(folder)?)
    }

    pub(crate) fn uid_search(&mut self, query: &str) -> imap::error::Result<HashSet<u32>> {
        self.session.uid_search(query)
    }

    pub(crate) fn uid_fetch(&mut self, set: &str, query: &str) -> Result<imap::types::Fetches> {
        Ok(self.session.uid_fetch(set, query)?)
    }

    pub(crate) fn fetch_sequence(
        &mut self,
        set: &str,
        query: &str,
    ) -> Result<imap::types::Fetches> {
        Ok(self.session.fetch(set, query)?)
    }

    /// Server responses that arrived outside a command, such as new mail.
    pub(crate) fn unsolicited(&mut self) -> Vec<imap::types::UnsolicitedResponse> {
        self.session.take_all_unsolicited().collect()
    }

    /// IDLE until a change arrives, `until` passes, or `stop` returns true.
    pub(crate) fn idle(
        &mut self,
        until: std::time::Instant,
        stop: impl Fn() -> bool,
    ) -> Result<bool> {
        self.wire.idle(until, stop)
    }

    pub(crate) fn writable(&self) -> Result<()> {
        if self.read_only {
            Err(Error::ReadOnly)
        } else {
            Ok(())
        }
    }
}

impl IncomingMail for RustImap {
    type Error = Error;

    fn supports_gmail(&self) -> bool {
        self.gmail
    }

    fn folder_epoch(&mut self, folder: &str) -> Result<u32> {
        self.session
            .examine(folder)?
            .uid_validity
            .ok_or(Error::Invalid("Server omitted folder UIDVALIDITY"))
    }

    fn folders(&mut self) -> Result<Vec<RemoteFolder>> {
        if self.special_use {
            let response = self
                .session
                .run_command_and_read_response("LIST \"\" \"*\" RETURN (SPECIAL-USE)")?;
            let mut folders = crate::folders::parse_list(&response)?;
            crate::folders::provider_roles(self.gmail_folders, &mut folders);
            return Ok(folders);
        }
        let mut folders: Vec<_> = self
            .session
            .list(None, Some("*"))?
            .iter()
            .map(|folder| RemoteFolder {
                name: folder.name().to_owned(),
                delimiter: folder.delimiter().map(str::to_owned),
                selectable: !folder
                    .attributes()
                    .contains(&imap_proto::NameAttribute::NoSelect),
                role: crate::folders::role(folder.name(), folder.attributes()),
            })
            .collect();
        crate::folders::provider_roles(self.gmail_folders, &mut folders);
        Ok(folders)
    }

    fn snapshot(&mut self, folder: &str) -> Result<RemoteSnapshot> {
        let mut epoch = 0;
        let mut messages = Vec::new();
        self.scan(folder, |value, _, batch| {
            epoch = value;
            messages.extend_from_slice(batch);
            Ok::<_, std::convert::Infallible>(())
        })
        .map_err(|error| match error {
            ScanError::Incoming(error) => error,
            ScanError::Sink(never) => match never {},
        })?;
        Ok(RemoteSnapshot { epoch, messages })
    }

    fn scan<S>(
        &mut self,
        folder: &str,
        sink: impl FnMut(u32, u32, &[RemoteMessage]) -> std::result::Result<(), S>,
    ) -> std::result::Result<(), ScanError<Self::Error, S>> {
        crate::imap_inventory::scan(&mut self.session, folder, self.gmail, self.read_only, sink)
    }

    fn scan_changes<S>(
        &mut self,
        folder: &str,
        previous: Option<SyncCheckpoint>,
        sink: impl FnMut(u32, u32, InventoryBatch<'_>) -> std::result::Result<(), S>,
    ) -> std::result::Result<ScanOutcome, ScanError<Error, S>> {
        crate::imap_inventory::changes(
            &mut self.session,
            folder,
            self.condstore,
            self.qresync,
            self.gmail,
            self.read_only,
            previous,
            sink,
        )
    }

    fn fetch_batch(&mut self, uids: &[u32]) -> Result<HashMap<u32, Vec<u8>>> {
        let fetched = match self
            .session
            .uid_fetch(crate::imap_inventory::uid_set(uids), "(UID BODY.PEEK[])")
        {
            Ok(fetched) => fetched,
            Err(imap::Error::No(_) | imap::Error::Bad(_)) => return Ok(HashMap::new()),
            Err(e) => return Err(e.into()),
        };
        Ok(fetched
            .iter()
            .filter_map(|f| Some((f.uid?, f.body()?.to_vec())))
            .collect())
    }

    fn fetch(&mut self, uid: u32) -> Result<Option<Vec<u8>>> {
        Ok(self
            .session
            .uid_fetch(uid.to_string(), "(UID BODY.PEEK[])")?
            .iter()
            .find(|fetch| fetch.uid == Some(uid))
            .and_then(|fetch| fetch.body().map(<[u8]>::to_vec)))
    }

    fn message_digest(&mut self, uid: u32) -> Result<Option<String>> {
        crate::imap_copy::digest(&mut self.session, uid)
    }

    fn find_message_id(&mut self, folder: &str, message_id: &str) -> Result<Presence> {
        // A quoted IMAP string: no line breaks, quotes and backslashes escaped.
        if message_id.is_empty() || message_id.chars().any(|c| c.is_control() || !c.is_ascii()) {
            return Ok(Presence::Unknown);
        }
        let quoted = message_id.replace('\\', "\\\\").replace('"', "\\\"");
        self.session.examine(folder)?;
        match self
            .session
            .uid_search(format!("HEADER Message-ID \"{quoted}\""))
        {
            Ok(found) if found.is_empty() => Ok(Presence::Missing),
            Ok(_) => Ok(Presence::Found),
            // Some servers refuse HEADER search: no conclusion either way.
            Err(imap::Error::No(_) | imap::Error::Bad(_)) => Ok(Presence::Unknown),
            Err(error) => Err(error.into()),
        }
    }

    fn select_uid(&mut self, folder: &str, uid: u32) -> Result<RemoteUid> {
        let selected = if self.read_only {
            self.session.examine(folder)?
        } else {
            self.session.select(folder)?
        };
        let epoch = selected
            .uid_validity
            .ok_or(Error::Invalid("Server omitted UIDVALIDITY"))?;
        let exists = self
            .session
            .uid_fetch(uid.to_string(), "(UID)")?
            .iter()
            .any(|fetch| fetch.uid == Some(uid));
        Ok(RemoteUid { epoch, exists })
    }
}

impl RemoteChanges for RustImap {
    fn append_draft(
        &mut self,
        _access: &WriteAccess,
        mailbox: &str,
        raw: &[u8],
    ) -> Result<DraftAppend> {
        self.writable()?;
        let receipt = self
            .session
            .append(mailbox, raw)
            .flag(imap::types::Flag::Draft)
            .flag(imap::types::Flag::Seen)
            .finish()?;
        Ok(match (receipt.uid_validity, receipt.uids.as_deref()) {
            (Some(epoch), Some([imap_proto::UidSetMember::Uid(uid)])) if epoch > 0 && *uid > 0 => {
                DraftAppend::Saved { epoch, uid: *uid }
            },
            _ => DraftAppend::Unverified,
        })
    }

    fn expunge_uid(
        &mut self,
        _access: &WriteAccess,
        mailbox: &str,
        epoch: u32,
        uid: u32,
    ) -> Result<ExpungeOutcome> {
        self.writable()?;
        if uid == 0 || epoch == 0 {
            return Ok(ExpungeOutcome::Stale);
        }
        let selected = self.select_uid(mailbox, uid)?;
        if selected.epoch != epoch {
            return Ok(ExpungeOutcome::Stale);
        }
        if !selected.exists {
            return Ok(ExpungeOutcome::Removed);
        }
        Ok(match crate::imap_copy::remove(&mut self.session, uid)? {
            MoveOutcome::Moved | MoveOutcome::MovedTo { .. } => {
                if self
                    .session
                    .uid_fetch(uid.to_string(), "(UID)")?
                    .iter()
                    .any(|f| f.uid == Some(uid))
                {
                    return Err(Error::Invalid("Server retained UID after targeted expunge"));
                }
                ExpungeOutcome::Removed
            },
            MoveOutcome::Unsupported => ExpungeOutcome::Unsupported,
        })
    }

    fn append_sent(&mut self, _access: &WriteAccess, mailbox: &str, raw: &[u8]) -> Result<bool> {
        self.writable()?;
        self.session
            .append(mailbox, raw)
            .flag(imap::types::Flag::Seen)
            .finish()?;
        Ok(true)
    }

    fn gmail_label(
        &mut self,
        _access: &WriteAccess,
        folder: &str,
        epoch: u32,
        uid: u32,
        label: &str,
        value: bool,
    ) -> Result<KeywordOutcome> {
        self.writable()?;
        if !self.gmail {
            return Ok(KeywordOutcome::Unsupported);
        }
        crate::imap_gmail::store(&mut self.session, folder, epoch, uid, label, value)
    }

    fn keyword(
        &mut self,
        _access: &WriteAccess,
        folder: &str,
        epoch: u32,
        uid: u32,
        keyword: &str,
        value: bool,
    ) -> Result<KeywordOutcome> {
        self.writable()?;
        crate::imap_keywords::store(&mut self.session, folder, epoch, uid, keyword, value)
    }

    fn edit_folder(
        &mut self,
        _access: &WriteAccess,
        change: &FolderChange,
    ) -> Result<FolderOutcome> {
        self.writable()?;
        crate::imap_folders::edit(&mut self.session, change)?;
        Ok(FolderOutcome::Applied)
    }

    fn flag(&mut self, _access: &WriteAccess, uid: u32, kind: &str, value: bool) -> Result<()> {
        self.writable()?;
        let flag = match kind {
            "seen" => "\\Seen",
            "flagged" => "\\Flagged",
            _ => return Err(Error::Invalid("Unknown flag")),
        };
        self.session.uid_store(
            uid.to_string(),
            format!("{}FLAGS.SILENT ({flag})", if value { "+" } else { "-" }),
        )?;
        Ok(())
    }

    fn move_message(
        &mut self,
        _access: &WriteAccess,
        uid: u32,
        destination: &str,
    ) -> Result<MoveOutcome> {
        self.writable()?;
        if !self.session.capabilities()?.has_str("MOVE") {
            return Ok(MoveOutcome::Unsupported);
        }
        crate::imap_copy::move_one(&mut self.session, uid, destination)
    }

    fn copy_for_move(
        &mut self,
        _access: &WriteAccess,
        uid: u32,
        destination: &str,
    ) -> Result<CopyOutcome> {
        self.writable()?;
        crate::imap_copy::copy(&mut self.session, uid, destination, true)
    }

    fn copy_message(
        &mut self,
        _access: &WriteAccess,
        uid: u32,
        destination: &str,
    ) -> Result<CopyOutcome> {
        self.writable()?;
        crate::imap_copy::copy(&mut self.session, uid, destination, false)
    }

    fn remove_copied_source(&mut self, _access: &WriteAccess, uid: u32) -> Result<MoveOutcome> {
        self.writable()?;
        crate::imap_copy::remove(&mut self.session, uid)
    }
}

#[cfg(test)]
mod auth_tests {
    use {super::*, imap::Authenticator};
    #[test]
    fn xoauth2_failure_challenge_uses_empty_response() {
        let xoauth = Bearer {
            payload: "synthetic".into(),
            xoauth2: true,
        };
        assert_eq!(xoauth.process(b""), b"synthetic");
        assert!(xoauth.process(b"{\"status\":\"401\"}").is_empty());
        let bearer = Bearer {
            payload: "synthetic".into(),
            xoauth2: false,
        };
        assert_eq!(bearer.process(b"failure"), vec![1]);
    }
}
