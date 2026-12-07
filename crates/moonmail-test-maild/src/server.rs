use {
    crate::{
        Error, Result,
        corpus::{self, CorpusEntry},
        store::{Limits, MAX_BYTES, MAX_MESSAGE, MAX_MESSAGES, Store},
        wire::Wire,
    },
    rcgen::{
        BasicConstraints, CertificateParams, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
        KeyUsagePurpose,
    },
    rustls::{ServerConfig, pki_types::PrivatePkcs8KeyDer},
    serde::{Deserialize, Serialize},
    std::{
        collections::BTreeMap,
        net::{IpAddr, Ipv4Addr, Shutdown, TcpListener, TcpStream},
        sync::{
            Arc, Mutex, MutexGuard,
            atomic::{AtomicBool, AtomicU64, Ordering},
        },
        thread::{self, JoinHandle},
        time::Duration,
    },
};

pub struct Config {
    pub bind: IpAddr,
    pub ports: [u16; 4],
    pub server_sent: bool,
    /// Make `SEARCH HEADER` return no results, as Stalwart 0.15.5 does for
    /// `HEADER Message-ID`, so clients must find messages another way.
    pub header_search_misses: bool,
    /// Opt-in limits; defaults match the small test fixture bounds.
    pub max_messages: usize,
    pub max_bytes: usize,
    pub max_message_bytes: usize,
    /// Omit IDLE from CAPABILITY and refuse IDLE commands.
    pub disable_idle: bool,
    /// Per-session read/write inactivity timeout.
    pub io_timeout: Duration,
    /// When non-zero, seed this many deterministic synthetic messages into
    /// `alice@moonmail.test`'s INBOX on startup.
    pub seed_corpus: usize,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            bind: Ipv4Addr::LOCALHOST.into(),
            ports: [0; 4],
            server_sent: false,
            header_search_misses: false,
            max_messages: MAX_MESSAGES,
            max_bytes: MAX_BYTES,
            max_message_bytes: MAX_MESSAGE,
            disable_idle: false,
            // Match the client connection budget. On macOS the first TLS
            // handshake can wait for the system trust service under load.
            io_timeout: Duration::from_secs(30),
            seed_corpus: 0,
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Endpoints {
    pub imap_tls: u16,
    pub smtp_tls: u16,
    pub imap_starttls: u16,
    pub smtp_starttls: u16,
}

pub(crate) struct Shared {
    store: Mutex<Store>,
    pub tls: Arc<ServerConfig>,
    pub limits: Limits,
    pub disable_idle: bool,
    pub io_timeout: Duration,
    stop: AtomicBool,
    sockets: Mutex<BTreeMap<u64, TcpStream>>,
    next: AtomicU64,
    pub idle_started: AtomicU64,
    pub idle_done: AtomicU64,
    /// Every command that could change mail, as `account COMMAND`, in order.
    changes: Mutex<Vec<String>>,
}
impl Shared {
    pub fn store(&self) -> Result<MutexGuard<'_, Store>> {
        self.store
            .lock()
            .map_err(|_| Error::Invalid("Fixture state lock poisoned"))
    }
    /// Note a command that could change mail. SELECT counts too: a read-only
    /// client opens mailboxes with EXAMINE.
    pub fn record_change(&self, account: &str, command: &str) {
        if let Ok(mut changes) = self.changes.lock() {
            changes.push(format!("{account} {command}"));
        }
    }
}

pub struct Server {
    pub endpoints: Endpoints,
    pub ca_der: Vec<u8>,
    pub ca_pem: String,
    pub corpus_manifest: Vec<CorpusEntry>,
    shared: Arc<Shared>,
    listeners: Vec<JoinHandle<()>>,
}

impl Server {
    /// A tripwire: every command clients sent that could change mail, as
    /// `account COMMAND` (SELECT, APPEND, STORE, COPY, MOVE, EXPUNGE, CLOSE,
    /// CREATE, DELETE, RENAME, (UN)SUBSCRIBE, a body FETCH without PEEK, and
    /// SMTP `MAIL`), in order.
    pub fn changes(&self) -> Vec<String> {
        self.shared
            .changes
            .lock()
            .map(|changes| changes.clone())
            .unwrap_or_default()
    }
    /// Counts of accepted IDLE commands and clean DONE completions.
    pub fn idle_counts(&self) -> (u64, u64) {
        (
            self.shared.idle_started.load(Ordering::Acquire),
            self.shared.idle_done.load(Ordering::Acquire),
        )
    }
    pub fn start(config: Config) -> Result<Self> {
        let (tls, ca_der, ca_pem) = certificates()?;
        let limits = if config.seed_corpus > 0 {
            Limits {
                max_messages: config
                    .max_messages
                    .max(config.seed_corpus.saturating_add(64)),
                max_message_bytes: config.max_message_bytes.max(2 * 1024 * 1024),
                max_bytes: config.max_bytes.max(
                    config
                        .seed_corpus
                        .saturating_mul(64 * 1024)
                        .max(256 * 1024 * 1024),
                ),
            }
        } else {
            Limits {
                max_messages: config.max_messages,
                max_message_bytes: config.max_message_bytes,
                max_bytes: config.max_bytes,
            }
        };
        let mut store = Store::with_limits(config.server_sent, config.header_search_misses, limits);
        let corpus_manifest = if config.seed_corpus > 0 {
            corpus::seed(&mut store, config.seed_corpus)?
        } else {
            Vec::new()
        };
        let sockets: Vec<_> = config
            .ports
            .into_iter()
            .map(|port| TcpListener::bind((config.bind, port)))
            .collect::<std::io::Result<_>>()?;
        let ports: Vec<_> = sockets
            .iter()
            .map(|s| s.local_addr().map(|a| a.port()))
            .collect::<std::io::Result<_>>()?;
        for socket in &sockets {
            socket.set_nonblocking(true)?;
        }
        let mut server = Self {
            endpoints: Endpoints {
                imap_tls: ports[0],
                smtp_tls: ports[1],
                imap_starttls: ports[2],
                smtp_starttls: ports[3],
            },
            ca_der,
            ca_pem,
            corpus_manifest,
            shared: Arc::new(Shared {
                store: Mutex::new(store),
                tls: Arc::new(tls),
                limits,
                disable_idle: config.disable_idle,
                io_timeout: config.io_timeout,
                stop: AtomicBool::new(false),
                sockets: Mutex::new(BTreeMap::new()),
                next: AtomicU64::new(1),
                idle_started: AtomicU64::default(),
                idle_done: AtomicU64::default(),
                changes: Mutex::default(),
            }),
            listeners: Vec::new(),
        };
        for (index, socket) in sockets.into_iter().enumerate() {
            let shared = Arc::clone(&server.shared);
            server.listeners.push(
                thread::Builder::new()
                    .name(format!("test-mail-listener-{index}"))
                    .spawn(move || accept(socket, shared, index % 2 == 0, index < 2))?,
            );
        }
        Ok(server)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        if let Ok(sockets) = self.shared.sockets.lock() {
            for socket in sockets.values() {
                let _ = socket.shutdown(Shutdown::Both);
            }
        }
        for listener in self.listeners.drain(..) {
            let _ = listener.join();
        }
    }
}

fn accept(listener: TcpListener, shared: Arc<Shared>, imap: bool, implicit: bool) {
    let mut workers: Vec<JoinHandle<()>> = Vec::new();
    while !shared.stop.load(Ordering::Acquire) {
        match listener.accept() {
            Ok((socket, _)) => {
                if socket.set_nonblocking(false).is_err() {
                    continue;
                }
                let id = shared.next.fetch_add(1, Ordering::Relaxed);
                let Ok(copy) = socket.try_clone() else {
                    continue;
                };
                if socket.set_read_timeout(Some(shared.io_timeout)).is_err()
                    || socket.set_write_timeout(Some(shared.io_timeout)).is_err()
                {
                    continue;
                }
                let Ok(mut registered) = shared.sockets.lock() else {
                    break;
                };
                if registered.len() >= 32 || shared.stop.load(Ordering::Acquire) {
                    continue;
                }
                registered.insert(id, copy);
                drop(registered);
                let state = Arc::clone(&shared);
                match thread::Builder::new()
                    .name("test-mail-session".into())
                    .spawn(move || {
                        let mut wire = Wire::new(socket);
                        let ready = !implicit || wire.upgrade(Arc::clone(&state.tls)).is_ok();
                        if ready {
                            let result = if imap {
                                crate::imap::serve(&mut wire, &state)
                            } else {
                                crate::smtp::serve(&mut wire, &state)
                            };
                            if let Err(Error::Invalid(reason)) = result {
                                eprintln!("Fixture session ended: {reason}");
                            }
                        }
                        if let Ok(mut sockets) = state.sockets.lock() {
                            sockets.remove(&id);
                        }
                    }) {
                    Ok(worker) => workers.push(worker),
                    Err(_) => {
                        if let Ok(mut sockets) = shared.sockets.lock() {
                            sockets.remove(&id);
                        }
                    },
                }
                let mut index = 0;
                while index < workers.len() {
                    if workers[index].is_finished() {
                        let _ = workers.swap_remove(index).join();
                    } else {
                        index += 1;
                    }
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(10))
            },
            Err(_) => break,
        }
    }
    for worker in workers {
        let _ = worker.join();
    }
}

fn certificates() -> Result<(ServerConfig, Vec<u8>, String)> {
    let mut ca = CertificateParams::new(Vec::<String>::new())?;
    ca.distinguished_name
        .push(rcgen::DnType::CommonName, "Moonmail fixture CA");
    ca.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    ca.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
    let key = KeyPair::generate()?;
    let root = ca.self_signed(&key)?;
    let issuer = Issuer::new(ca, key);
    let mut leaf =
        CertificateParams::new(vec!["localhost".into(), "127.0.0.1".into(), "::1".into()])?;
    leaf.distinguished_name
        .push(rcgen::DnType::CommonName, "localhost");
    leaf.not_before = time::OffsetDateTime::now_utc() - time::Duration::days(1);
    leaf.not_after = time::OffsetDateTime::now_utc() + time::Duration::days(7);
    leaf.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    let key = KeyPair::generate()?;
    let cert = leaf.signed_by(&key, &issuer)?;
    let config = ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()?
    .with_no_client_auth()
    .with_single_cert(
        vec![cert.der().clone()],
        PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
    )?;
    Ok((config, root.der().to_vec(), root.pem()))
}

#[cfg(test)]
mod tests {
    use {
        super::*,
        std::{
            io::{BufRead, BufReader},
            time::Instant,
        },
    };

    #[test]
    fn id_and_malformed_commands_are_answered_without_dropping_the_session() -> Result {
        use std::io::Write;
        let server = Server::start(Config::default())?;
        let mut socket = TcpStream::connect(("127.0.0.1", server.endpoints.imap_starttls))?;
        socket.set_read_timeout(Some(Duration::from_secs(2)))?;
        let mut reader = BufReader::new(socket.try_clone()?);
        let mut read = |line: &mut String| -> Result<String> {
            line.clear();
            reader.read_line(line)?;
            Ok(line.clone())
        };
        let mut line = String::new();
        assert!(read(&mut line)?.starts_with("* OK"));
        socket.write_all(b"a1 CAPABILITY\r\n")?;
        assert!(read(&mut line)?.contains(" ID"));
        assert!(read(&mut line)?.starts_with("a1 OK"));
        // MailMate and Apple Mail identify themselves before logging in.
        socket.write_all(b"a2 ID (\"name\" \"Desktop client\" \"version\" \"2.0\")\r\n")?;
        assert!(read(&mut line)?.starts_with("* ID (\"name\" \"moonmail-test-maild\""));
        assert!(read(&mut line)?.starts_with("a2 OK"));
        socket.write_all(b"a3 XUNKNOWN 1 2\r\n")?;
        assert!(read(&mut line)?.starts_with("a3 BAD"));
        socket.write_all(b"a4 NOOP\r\n")?;
        assert!(read(&mut line)?.starts_with("a4 OK"));
        Ok(())
    }

    #[test]
    fn shutdown_interrupts_idle_sessions_and_releases_all_listeners() -> Result {
        let server = Server::start(Config::default())?;
        let ports = [
            server.endpoints.imap_tls,
            server.endpoints.smtp_tls,
            server.endpoints.imap_starttls,
            server.endpoints.smtp_starttls,
        ];
        let socket = TcpStream::connect(("127.0.0.1", server.endpoints.imap_starttls))?;
        socket.set_read_timeout(Some(Duration::from_secs(2)))?;
        let mut reader = BufReader::new(socket);
        let mut line = String::new();
        reader.read_line(&mut line)?;
        assert!(line.starts_with("* OK"));
        let start = Instant::now();
        drop(server);
        assert!(start.elapsed() < Duration::from_secs(2));
        line.clear();
        assert_eq!(reader.read_line(&mut line)?, 0);
        for port in ports {
            assert!(TcpListener::bind(("127.0.0.1", port)).is_ok());
        }
        Ok(())
    }

    #[test]
    fn seed_corpus_and_no_idle_work_over_imap_tls() -> Result {
        use std::io::Write;
        let server = Server::start(Config {
            disable_idle: true,
            seed_corpus: 300,
            ..Default::default()
        })?;
        assert_eq!(server.corpus_manifest.len(), crate::BENCH_WINDOW);
        let mut root_store = rustls::RootCertStore::empty();
        root_store.add(rustls::pki_types::CertificateDer::from(
            server.ca_der.clone(),
        ))?;
        let client_cfg = Arc::new(
            rustls::ClientConfig::builder_with_provider(Arc::new(
                rustls::crypto::aws_lc_rs::default_provider(),
            ))
            .with_safe_default_protocol_versions()?
            .with_root_certificates(root_store)
            .with_no_client_auth(),
        );
        let socket = TcpStream::connect(("127.0.0.1", server.endpoints.imap_tls))?;
        socket.set_read_timeout(Some(Duration::from_secs(5)))?;
        let server_name = rustls::pki_types::ServerName::try_from("localhost")
            .map_err(|_| Error::Invalid("bad server name"))?;
        let conn = rustls::ClientConnection::new(client_cfg, server_name)?;
        let mut tls = rustls::StreamOwned::new(conn, socket);
        let mut reader = BufReader::new(&mut tls);
        let read_until_tag = |reader: &mut BufReader<
            &mut rustls::StreamOwned<rustls::ClientConnection, TcpStream>,
        >,
                              tag: &str|
         -> Result<String> {
            let mut all = String::new();
            let mut line = String::new();
            loop {
                line.clear();
                let n = reader.read_line(&mut line)?;
                if n == 0 {
                    break;
                }
                all.push_str(&line);
                if line.starts_with(tag) {
                    break;
                }
            }
            Ok(all)
        };
        let mut greeting = String::new();
        reader.read_line(&mut greeting)?;
        assert!(greeting.starts_with("* OK"));

        reader.get_mut().write_all(b"c1 CAPABILITY\r\n")?;
        let cap = read_until_tag(&mut reader, "c1 ")?;
        assert!(!cap.contains(" IDLE"), "IDLE should be omitted: {cap}");
        assert!(cap.contains("CONDSTORE"));

        reader
            .get_mut()
            .write_all(b"c2 LOGIN alice@moonmail.test moonmail-test-only\r\n")?;
        assert!(read_until_tag(&mut reader, "c2 ")?.contains("c2 OK"));

        reader.get_mut().write_all(b"c3 SELECT INBOX\r\n")?;
        let sel = read_until_tag(&mut reader, "c3 ")?;
        assert!(sel.contains("* 300 EXISTS"), "{sel}");

        reader.get_mut().write_all(b"c4 IDLE\r\n")?;
        let idle = read_until_tag(&mut reader, "c4 ")?;
        assert!(idle.contains("c4 NO"), "IDLE should be refused: {idle}");

        reader
            .get_mut()
            .write_all(b"c5 FETCH 1,300 (UID INTERNALDATE MODSEQ ENVELOPE BODYSTRUCTURE)\r\n")?;
        let fetch = read_until_tag(&mut reader, "c5 ")?;
        assert!(fetch.contains("c5 OK"), "{fetch}");
        assert!(fetch.contains("MODSEQ ("), "{fetch}");
        assert!(fetch.contains("INTERNALDATE \""), "{fetch}");
        assert!(
            !fetch.contains("01-Jan-2026"),
            "seeded messages should carry real INTERNALDATEs: {fetch}"
        );

        // Find an unread seeded message, mark it \Seen via non-PEEK FETCH with
        // explicit FLAGS and MODSEQ, and verify both reflect the post-update state.
        reader.get_mut().write_all(b"c6 UID SEARCH UNSEEN\r\n")?;
        let search = read_until_tag(&mut reader, "c6 ")?;
        let unread_uid = search
            .lines()
            .find(|line| line.starts_with("* SEARCH "))
            .and_then(|line| line.split_whitespace().nth(2))
            .ok_or(Error::Invalid(
                "Expected at least one unseen seeded message",
            ))?
            .to_owned();
        reader.get_mut().write_all(
            format!("c7 UID FETCH {unread_uid} (FLAGS MODSEQ INTERNALDATE)\r\n").as_bytes(),
        )?;
        let before = read_until_tag(&mut reader, "c7 ")?;
        let orig_date = before
            .split("INTERNALDATE \"")
            .nth(1)
            .and_then(|rest| rest.split('"').next())
            .ok_or(Error::Invalid("Missing INTERNALDATE before move"))?
            .to_owned();
        assert!(!before.contains("\\Seen"), "{before}");

        reader
            .get_mut()
            .write_all(format!("c8 UID FETCH {unread_uid} (BODY[] FLAGS MODSEQ)\r\n").as_bytes())?;
        let opened = read_until_tag(&mut reader, "c8 ")?;
        assert!(
            opened.contains("\\Seen"),
            "FETCH BODY[] should emit updated \\Seen: {opened}"
        );

        reader
            .get_mut()
            .write_all(format!("c9 UID FETCH {unread_uid} (FLAGS MODSEQ)\r\n").as_bytes())?;
        let after = read_until_tag(&mut reader, "c9 ")?;
        let extract_modseq = |resp: &str| -> Option<String> {
            resp.split("MODSEQ (")
                .nth(1)
                .and_then(|rest| rest.split(')').next())
                .map(str::to_owned)
        };
        let modseq_before = extract_modseq(&before);
        let modseq_opened = extract_modseq(&opened);
        let modseq_after = extract_modseq(&after);
        assert_ne!(
            modseq_before, modseq_opened,
            "MODSEQ must advance on \\Seen"
        );
        assert_eq!(
            modseq_opened, modseq_after,
            "FETCH BODY[] MODSEQ must return the updated MODSEQ"
        );

        // UID COPY and UID MOVE must preserve the source message's INTERNALDATE.
        reader
            .get_mut()
            .write_all(format!("c10 UID COPY {unread_uid} Archive\r\n").as_bytes())?;
        assert!(read_until_tag(&mut reader, "c10 ")?.contains("c10 OK"));
        reader
            .get_mut()
            .write_all(format!("c11 UID MOVE {unread_uid} Trash\r\n").as_bytes())?;
        assert!(read_until_tag(&mut reader, "c11 ")?.contains("c11 OK"));

        for (tag, folder) in [("c12", "Archive"), ("c13", "Trash")] {
            reader
                .get_mut()
                .write_all(format!("{tag}s SELECT {folder}\r\n").as_bytes())?;
            assert!(read_until_tag(&mut reader, &format!("{tag}s "))?.contains("OK"));
            reader
                .get_mut()
                .write_all(format!("{tag}f FETCH 1 (INTERNALDATE)\r\n").as_bytes())?;
            let moved = read_until_tag(&mut reader, &format!("{tag}f "))?;
            assert!(
                moved.contains(&format!("INTERNALDATE \"{orig_date}\"")),
                "{folder} should preserve INTERNALDATE {orig_date}: {moved}"
            );
        }
        Ok(())
    }

    #[test]
    fn opt_in_limits_allow_more_than_default_messages() -> Result {
        let mut store = Store::with_limits(
            false,
            false,
            Limits {
                max_message_bytes: 1024,
                max_bytes: 1024 * 1024,
                max_messages: 400,
            },
        );
        for _ in 0..350 {
            store.append(
                crate::ACCOUNTS[0],
                "INBOX",
                b"Subject: hi\r\n\r\nbody",
                std::collections::BTreeSet::new(),
            )?;
        }
        assert_eq!(
            store.folder(crate::ACCOUNTS[0], "INBOX")?.messages.len(),
            350
        );
        Ok(())
    }
}
