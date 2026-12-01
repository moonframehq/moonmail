//! OpenPGP through the user's own `gpg --batch`. Keys stay in their GnuPG home
//! and gpg-agent; passphrases go to pinentry, never through Moonmail.
//! Results come from machine-readable `--status-file` lines, not exit codes or
//! localized messages.
use {
    crate::{
        DetachedSignature, Encryptor, Opened, Opener, SignatureStatus, Signer, Verification,
        Verifier,
    },
    std::{
        io::Write,
        path::{Path, PathBuf},
        process::{Command, Stdio},
    },
};

#[derive(Debug, thiserror::Error)]
pub enum GpgError {
    #[error("GnuPG (gpg) is not installed; install it to read or send OpenPGP mail")]
    Missing,
    #[error("could not run gpg")]
    Run(#[source] std::io::Error),
    #[error("could not stage the signature for gpg")]
    Stage(#[source] std::io::Error),
    #[error("gpg did not report a signature result")]
    NoResult,
    #[error("no OpenPGP secret key can decrypt this message")]
    NoSecretKey,
    #[error("gpg could not decrypt this message ({0})")]
    Decrypt(String),
    #[error("no usable OpenPGP secret key for the sender")]
    NoSigningKey,
    #[error("no usable OpenPGP key for {0}; import and certify it in GnuPG first")]
    Recipient(String),
    #[error("gpg failed ({0})")]
    Failed(String),
}

#[derive(Clone, Debug)]
pub struct Gpg {
    program: PathBuf,
    home: Option<PathBuf>,
    retrieve: bool,
    keys: std::collections::BTreeMap<String, String>,
}

/// Apps opened from Finder do not inherit a shell PATH, so look in the usual
/// install locations too.
const FALLBACKS: &[&str] = &[
    "/opt/homebrew/bin/gpg",
    "/usr/local/bin/gpg",
    "/usr/local/MacGPG2/bin/gpg2",
    "/opt/local/bin/gpg",
    "/usr/bin/gpg",
];

impl Gpg {
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            home: None,
            retrieve: false,
            keys: Default::default(),
        }
    }

    /// The first `gpg` on PATH, then common install locations.
    pub fn discover() -> Result<Self, GpgError> {
        let on_path = std::env::var_os("PATH")
            .map(|path| {
                std::env::split_paths(&path)
                    .map(|dir| dir.join("gpg"))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        on_path
            .into_iter()
            .chain(FALLBACKS.iter().map(PathBuf::from))
            .find(|candidate| candidate.is_file())
            .map(Self::new)
            .ok_or(GpgError::Missing)
    }

    pub fn program(&self) -> &Path {
        &self.program
    }

    /// Use a separate GnuPG home, as tests do. Production uses the user's.
    pub fn with_home(mut self, home: impl AsRef<Path>) -> Self {
        self.home = Some(home.as_ref().to_owned());
        self
    }

    pub fn with_key_lookup(mut self) -> Self {
        self.retrieve = true;
        self
    }
    pub fn with_keys(mut self, keys: std::collections::BTreeMap<String, String>) -> Self {
        self.keys = keys;
        self
    }
    fn selector(&self, address: &str) -> String {
        self.keys
            .get(&address.to_ascii_lowercase())
            .cloned()
            .unwrap_or_else(|| format!("<{address}>"))
    }

    fn command(&self) -> Command {
        let mut command = Command::new(&self.program);
        if let Some(home) = &self.home {
            command.arg("--homedir").arg(home);
        }
        command.args([
            "--batch",
            "--no-tty",
            if self.retrieve {
                "--auto-key-retrieve"
            } else {
                "--no-auto-key-retrieve"
            },
            "--max-output",
            "67108864",
        ]);
        if self.retrieve {
            command.args(["--auto-key-locate", "local,wkd"]);
        } else {
            command.args(["--auto-key-locate", "clear,local"]);
        }
        command
    }

    /// Run gpg with `input` on stdin; returns stdout and status lines.
    ///
    /// Status lines go to a private file of their own, never to stderr:
    /// human-readable diagnostics there can quote signer- or message-chosen
    /// text (notations, file names, user IDs, verbose options from the user's
    /// gpg.conf), which must never be read as a `[GNUPG:]` result.
    fn run(&self, mut command: Command, input: &[u8]) -> Result<Run, GpgError> {
        let status_file = tempfile::NamedTempFile::new().map_err(GpgError::Stage)?;
        // Global options must precede the command, so rebuild with the file first.
        let mut staged = Command::new(command.get_program());
        staged.arg("--status-file").arg(status_file.path());
        staged.args(command.get_args());
        command = staged;
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| match error.kind() {
                std::io::ErrorKind::NotFound => GpgError::Missing,
                _ => GpgError::Run(error),
            })?;
        let writer = child.stdin.take().map(|mut stdin| {
            let input = input.to_vec();
            std::thread::spawn(move || {
                // gpg may stop reading early, for example on a bad recipient;
                // its status lines then explain the failure.
                let _ = stdin.write_all(&input);
            })
        });
        let output = child.wait_with_output().map_err(GpgError::Run)?;
        if let Some(writer) = writer {
            let _ = writer.join();
        }
        let status_bytes = std::fs::read(status_file.path()).map_err(GpgError::Stage)?;
        let status = String::from_utf8_lossy(&status_bytes)
            .lines()
            .filter_map(|line| line.strip_prefix("[GNUPG:] "))
            .map(str::to_owned)
            .collect();
        Ok(Run {
            stdout: output.stdout,
            status,
            success: output.status.success(),
        })
    }

    /// The key's user IDs that may be shown; see [`bound_user_ids`].
    fn user_ids(&self, fingerprint: &str, valid: bool) -> Result<Vec<String>, GpgError> {
        if fingerprint.len() < 16 || !fingerprint.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Ok(Vec::new());
        }
        let mut command = self.command();
        command.args([
            "--with-colons",
            "--fixed-list-mode",
            "--list-keys",
            "--",
            fingerprint,
        ]);
        let run = self.run(command, &[])?;
        Ok(bound_user_ids(&String::from_utf8_lossy(&run.stdout), valid))
    }

    fn verification(&self, status: &[String]) -> Result<Option<Verification>, GpgError> {
        let Some(signature) = Signature::parse(status) else {
            return Ok(None);
        };
        // The name gpg prints with GOODSIG is the key's primary user ID, which
        // the key holder chooses and nobody need have certified. Show and bind
        // only user IDs from the listing, which for a good signature are the
        // ones GnuPG holds valid.
        let (signer, addresses) = match &signature.fingerprint {
            Some(fingerprint) => {
                let ids = self.user_ids(fingerprint, signature.status == SignatureStatus::Valid)?;
                let addresses = ids.iter().filter_map(|id| email(id)).collect();
                (ids.into_iter().next().unwrap_or_default(), addresses)
            },
            // Without VALIDSIG the user ID cannot be looked up, so a good
            // signature binds no address.
            None if signature.status == SignatureStatus::Valid => (String::new(), Vec::new()),
            None => (
                signature.signer.clone(),
                email(&signature.signer).into_iter().collect(),
            ),
        };
        Ok(Some(Verification {
            certificate: None,
            details: status
                .iter()
                .filter(|s| {
                    matches!(
                        keyword_of(s),
                        "VALIDSIG"
                            | "GOODSIG"
                            | "BADSIG"
                            | "ERRSIG"
                            | "NO_PUBKEY"
                            | "TRUST_FULLY"
                            | "TRUST_MARGINAL"
                            | "TRUST_UNDEFINED"
                            | "TRUST_ULTIMATE"
                            | "EXPKEYSIG"
                            | "REVKEYSIG"
                    )
                })
                .map(|s| {
                    s.chars()
                        .filter(|c| !c.is_control())
                        .take(512)
                        .collect::<String>()
                })
                .take(16)
                .collect::<Vec<_>>()
                .join("\n"),
            status: signature.status,
            signer,
            addresses,
        }))
    }
}

/// User IDs in a `--with-colons` listing. Anyone can add a user ID to their
/// own key, so for a good signature (`valid`) only user IDs that GnuPG holds
/// fully (`f`) or ultimately (`u`) valid count; marginal validity is what gpg
/// itself warns about. An untrusted signature binds nothing either way; its
/// claimed, unrevoked and unexpired user IDs are shown for information only.
fn bound_user_ids(listing: &str, valid: bool) -> Vec<String> {
    listing
        .lines()
        .filter(|line| line.starts_with("uid:"))
        .filter_map(|line| {
            let fields: Vec<&str> = line.split(':').collect();
            let validity = fields.get(1).copied().unwrap_or_default();
            let binds = if valid {
                matches!(validity, "f" | "u")
            } else {
                !matches!(validity, "r" | "e" | "i")
            };
            binds
                .then(|| fields.get(9).map(|uid| unescape(uid)))
                .flatten()
        })
        .collect()
}

#[cfg(test)]
fn bound_addresses(listing: &str, valid: bool) -> Vec<String> {
    bound_user_ids(listing, valid)
        .iter()
        .filter_map(|id| email(id))
        .collect()
}

struct Run {
    stdout: Vec<u8>,
    status: Vec<String>,
    success: bool,
}

impl Run {
    fn has(&self, keyword: &str) -> bool {
        self.status.iter().any(|line| keyword_of(line) == keyword)
    }

    fn keywords(&self) -> String {
        let mut keywords: Vec<&str> = self.status.iter().map(|line| keyword_of(line)).collect();
        keywords.dedup();
        keywords.join(", ")
    }
}

fn keyword_of(line: &str) -> &str {
    line.split(' ').next().unwrap_or_default()
}

/// The outcome of the signatures gpg reported.
struct Signature {
    status: SignatureStatus,
    signer: String,
    fingerprint: Option<String>,
}

impl Signature {
    /// Each signature starts with `NEWSIG`. With several signatures, the
    /// weakest one decides, so an extra good signature cannot mask a bad one.
    fn parse(lines: &[String]) -> Option<Self> {
        let mut blocks: Vec<&[String]> = Vec::new();
        let mut start = 0;
        for (index, line) in lines.iter().enumerate() {
            if keyword_of(line) == "NEWSIG" && index > start {
                blocks.push(&lines[start..index]);
                start = index;
            }
        }
        blocks.push(&lines[start..]);
        let rank = |status: SignatureStatus| match status {
            SignatureStatus::Invalid => 0,
            SignatureStatus::UnknownKey => 1,
            SignatureStatus::Untrusted => 2,
            SignatureStatus::Valid => 3,
        };
        let mut worst: Option<Self> = None;
        for signature in blocks.into_iter().filter_map(Self::parse_one) {
            if worst
                .as_ref()
                .is_none_or(|current| rank(signature.status) < rank(current.status))
            {
                worst = Some(signature);
            }
        }
        worst
    }

    /// One signature's lines. A second result inside one block is malformed.
    fn parse_one(lines: &[String]) -> Option<Self> {
        let mut result: Option<(SignatureStatus, String)> = None;
        let mut fingerprint = None;
        let mut trusted = false;
        for line in lines {
            let mut words = line.splitn(3, ' ');
            let keyword = words.next().unwrap_or_default();
            let _key = words.next();
            let rest = words.next().unwrap_or_default().to_owned();
            let status = match keyword {
                "GOODSIG" => Some(SignatureStatus::Valid),
                "BADSIG" | "REVKEYSIG" => Some(SignatureStatus::Invalid),
                "EXPSIG" | "EXPKEYSIG" => Some(SignatureStatus::Untrusted),
                "ERRSIG" => Some(if line.split(' ').nth(6) == Some("9") {
                    SignatureStatus::UnknownKey
                } else {
                    SignatureStatus::Invalid
                }),
                "VALIDSIG" => {
                    // Per GnuPG doc/DETAILS: field 10 is optional primary-key-fpr,
                    // field 1 is signing key/subkey fingerprint, field 9 is 2-char sig-class.
                    let fields: Vec<&str> = line.split_whitespace().collect();
                    let candidate = fields
                        .get(10)
                        .or_else(|| {
                            fields.get(9).filter(|f| {
                                f.len() != 2 || !f.bytes().all(|b| b.is_ascii_hexdigit())
                            })
                        })
                        .or_else(|| fields.get(1))
                        .copied();
                    fingerprint = candidate.filter(|fpr| !fpr.is_empty()).map(str::to_owned);
                    None
                },
                // TRUST_MARGINAL is the validity gpg warns about ("not
                // certified with sufficiently trusted signatures").
                "TRUST_FULLY" | "TRUST_ULTIMATE" => {
                    trusted = true;
                    None
                },
                _ => None,
            };
            if let Some(status) = status {
                if result.is_some() {
                    return Some(Self {
                        status: SignatureStatus::Invalid,
                        signer: String::new(),
                        fingerprint: None,
                    });
                }
                let signer = if keyword == "ERRSIG" {
                    String::new()
                } else {
                    unpercent(&rest)
                };
                result = Some((status, signer));
            }
        }
        let (mut status, signer) = result?;
        if status == SignatureStatus::Valid && !trusted {
            status = SignatureStatus::Untrusted;
        }
        Some(Self {
            status,
            signer,
            fingerprint,
        })
    }
}

/// Whether gpg checked a detached signature over the bytes it was given. A
/// literal-data packet (`PLAINTEXT`) means the signature part carried its own
/// signed text (an attached or inline signature), so the check covered that
/// text and not the MIME part the reader shows. Current gpg refuses such input
/// itself ("not a detached signature") with `FAILURE` or `NODATA` and no
/// result, which is equally a signature that does not cover the part.
fn is_detached(status: &[String]) -> bool {
    let has = |keyword: &str| status.iter().any(|line| keyword_of(line) == keyword);
    let result = Signature::parse(status).is_some();
    !has("PLAINTEXT") && (result || !(has("FAILURE") || has("NODATA")))
}

/// gpg escapes `:` and control bytes in colon listings as `\xNN`.
fn unescape(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\'
            && bytes.get(i + 1) == Some(&b'x')
            && let Some(hex) = value.get(i + 2..i + 4)
            && let Ok(byte) = u8::from_str_radix(hex, 16)
        {
            out.push(byte);
            i += 4;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Status lines escape `%`, CR, LF and control bytes in user text as `%XX`.
fn unpercent(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(hex) = value.get(i + 1..i + 3)
            && let Ok(byte) = u8::from_str_radix(hex, 16)
        {
            out.push(byte);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The address in `Name <address>`, or a bare address user ID.
fn email(uid: &str) -> Option<String> {
    let address = match (uid.rfind('<'), uid.rfind('>')) {
        (Some(open), Some(close)) if open < close => &uid[open + 1..close],
        _ => uid.trim(),
    };
    address.contains('@').then(|| address.trim().to_owned())
}

impl Verifier for Gpg {
    type Error = GpgError;

    fn verify_detached(&self, content: &[u8], signature: &[u8]) -> Result<Verification, GpgError> {
        let mut staged = tempfile::NamedTempFile::new().map_err(GpgError::Stage)?;
        staged.write_all(signature).map_err(GpgError::Stage)?;
        staged.flush().map_err(GpgError::Stage)?;
        let mut command = self.command();
        command.arg("--verify").arg(staged.path()).arg("-");
        let run = self.run(command, content)?;
        if !is_detached(&run.status) {
            return Ok(Verification {
                certificate: None,
                details: String::new(),
                status: SignatureStatus::Invalid,
                signer: String::new(),
                addresses: Vec::new(),
            });
        }
        self.verification(&run.status)?.ok_or(GpgError::NoResult)
    }
}

impl crate::InlineVerifier for Gpg {
    fn verify_inline(&self, payload: &[u8]) -> Result<Opened, GpgError> {
        let mut command = self.command();
        command.args(["--output", "-", "--verify"]);
        let run = self.run(command, payload)?;
        let signature = self.verification(&run.status)?.ok_or(GpgError::NoResult)?;
        Ok(Opened {
            signature: Some(signature),
            content: run.stdout,
            encrypted: false,
        })
    }
}

impl Opener for Gpg {
    type Error = GpgError;

    fn open(&self, payload: &[u8]) -> Result<Opened, GpgError> {
        let mut command = self.command();
        command.arg("--decrypt");
        let run = self.run(command, payload)?;
        // An armored `PGP MESSAGE` may be signed without being encrypted. gpg
        // then reports literal data and a signature, and no decryption at all.
        if run.success
            && !run.has("BEGIN_DECRYPTION")
            && !run.has("DECRYPTION_OKAY")
            && !run.has("DECRYPTION_FAILED")
            && run.has("PLAINTEXT")
        {
            return Ok(Opened {
                signature: self.verification(&run.status)?,
                content: run.stdout,
                encrypted: false,
            });
        }
        if !run.has("DECRYPTION_OKAY") || run.has("DECRYPTION_FAILED") {
            return Err(if run.has("NO_SECKEY") {
                GpgError::NoSecretKey
            } else {
                GpgError::Decrypt(run.keywords())
            });
        }
        Ok(Opened {
            signature: self.verification(&run.status)?,
            content: run.stdout,
            encrypted: true,
        })
    }
}

impl Signer for Gpg {
    type Error = GpgError;

    fn sign_detached(&self, sender: &str, content: &[u8]) -> Result<DetachedSignature, GpgError> {
        let mut command = self.command();
        command
            .args([
                "--armor",
                "--detach-sign",
                "--digest-algo",
                "SHA256",
                "--local-user",
            ])
            .arg(self.selector(sender));
        let run = self.run(command, content)?;
        let created = run
            .status
            .iter()
            .find(|line| keyword_of(line) == "SIG_CREATED");
        let Some(created) = created.filter(|_| run.success) else {
            return Err(if run.has("INV_SGNR") || run.has("NO_SGNR") {
                GpgError::NoSigningKey
            } else {
                GpgError::Failed(run.keywords())
            });
        };
        let micalg = match created.split(' ').nth(3) {
            Some("2") => "pgp-sha1",
            Some("9") => "pgp-sha384",
            Some("10") => "pgp-sha512",
            Some("11") => "pgp-sha224",
            _ => "pgp-sha256",
        };
        Ok(DetachedSignature {
            bytes: run.stdout,
            micalg: micalg.into(),
        })
    }
}

impl Encryptor for Gpg {
    type Error = GpgError;

    fn encrypt(&self, recipients: &[String], content: &[u8]) -> Result<Vec<u8>, GpgError> {
        let mut command = self.command();
        command.args(["--armor", "--encrypt"]);
        for recipient in recipients {
            command.arg("--recipient").arg(self.selector(recipient));
        }
        let run = self.run(command, content)?;
        if let Some(line) = run
            .status
            .iter()
            .find(|line| keyword_of(line) == "INV_RECP")
        {
            let requested = line.split(' ').nth(2).unwrap_or_default();
            return Err(GpgError::Recipient(
                requested.trim_matches(['<', '>']).to_owned(),
            ));
        }
        if !run.success || !run.has("END_ENCRYPTION") {
            return Err(GpgError::Failed(run.keywords()));
        }
        Ok(run.stdout)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &str) -> Vec<String> {
        text.lines().map(str::to_owned).collect()
    }

    #[test]
    fn good_signature_needs_key_validity() {
        let good = lines(
            "NEWSIG\nGOODSIG 1234 Alice <a@example.test>\nVALIDSIG AA 2026 0 4 0 1 8 00 FPR\nTRUST_UNDEFINED 0 pgp",
        );
        let parsed = Signature::parse(&good);
        assert!(
            parsed
                .as_ref()
                .is_some_and(|s| s.status == SignatureStatus::Untrusted)
        );
        assert_eq!(parsed.and_then(|s| s.fingerprint).as_deref(), Some("FPR"));
        let trusted = lines("GOODSIG 1234 Alice <a@example.test>\nTRUST_ULTIMATE 0 pgp");
        assert!(Signature::parse(&trusted).is_some_and(|s| s.status == SignatureStatus::Valid));
        let marginal = lines("GOODSIG 1234 Alice <a@example.test>\nTRUST_MARGINAL 0 pgp");
        assert!(
            Signature::parse(&marginal).is_some_and(|s| s.status == SignatureStatus::Untrusted)
        );
        let escaped = lines("EXPKEYSIG 1234 Bank 100%25 <a@example.test>");
        assert_eq!(
            Signature::parse(&escaped).map(|s| s.signer).as_deref(),
            Some("Bank 100% <a@example.test>")
        );
    }

    #[test]
    fn a_second_signature_cannot_mask_a_bad_one() {
        let mixed = lines(
            "NEWSIG\nGOODSIG 1 Alice <a@example.test>\nTRUST_ULTIMATE 0 pgp\nNEWSIG\nBADSIG 2 Mallory <m@example.test>",
        );
        assert!(Signature::parse(&mixed).is_some_and(|s| s.status == SignatureStatus::Invalid));
        let doubled = lines(
            "NEWSIG\nGOODSIG 1 Alice <a@example.test>\nGOODSIG 1 Alice <a@example.test>\nTRUST_ULTIMATE 0 pgp",
        );
        assert!(Signature::parse(&doubled).is_some_and(|s| s.status == SignatureStatus::Invalid));
    }

    #[test]
    fn bad_and_missing_keys() {
        let bad = lines("BADSIG 1234 Alice <a@example.test>");
        assert!(Signature::parse(&bad).is_some_and(|s| s.status == SignatureStatus::Invalid));
        let missing = lines("ERRSIG 1234 1 8 00 1700000000 9 FPR\nNO_PUBKEY 1234");
        assert!(
            Signature::parse(&missing).is_some_and(|s| s.status == SignatureStatus::UnknownKey)
        );
        assert!(Signature::parse(&lines("DECRYPTION_OKAY")).is_none());
    }

    #[test]
    fn signatures_carrying_their_own_text_are_not_detached() {
        let good = "NEWSIG\nGOODSIG 1 Alice <a@example.test>\nTRUST_ULTIMATE 0 pgp";
        assert!(is_detached(&lines(good)));
        assert!(!is_detached(&lines(&format!(
            "PLAINTEXT 62 0 embedded.txt\nPLAINTEXT_LENGTH 31\n{good}"
        ))));
        assert!(!is_detached(&lines("FAILURE gpg-exit 33554433")));
        assert!(!is_detached(&lines("NODATA 1")));
    }

    #[test]
    fn only_valid_user_ids_bind_addresses() {
        let listing = "pub:u:255:22:K:1::::::scESC:\nuid:u::::1::H::Alice <alice@example.test>::::::::::0:\nuid:f::::1::H::Work <work@example.test>::::::::::0:\nuid:m::::1::H::m@example.test::::::::::0:\nuid:-::::1::H::Claimed <ceo@example.test>::::::::::0:\nuid:q::::1::H::q@example.test::::::::::0:\nuid:r::::1::H::Old <old@example.test>::::::::::0:\nuid:e::::1::H::e@example.test::::::::::0:";
        assert_eq!(
            bound_addresses(listing, true),
            ["alice@example.test", "work@example.test"]
        );
        assert_eq!(
            bound_addresses(listing, false),
            [
                "alice@example.test",
                "work@example.test",
                "m@example.test",
                "ceo@example.test",
                "q@example.test"
            ]
        );
    }

    #[test]
    fn user_ids() {
        assert_eq!(unescape("A\\x3a B"), "A: B");
        assert_eq!(
            email("Alice <a@example.test>").as_deref(),
            Some("a@example.test")
        );
        assert_eq!(email("b@example.test").as_deref(), Some("b@example.test"));
        assert_eq!(email("No address"), None);
    }
}
