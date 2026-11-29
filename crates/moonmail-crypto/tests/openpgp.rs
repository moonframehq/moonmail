//! PGP/MIME through a real gpg with throwaway keys made in temporary GnuPG
//! homes. Skipped, with a note, when gpg is not installed.
use {
    moonmail_crypto::{
        Gpg, Protection, Protocol, Verdict, analyze, protect,
        structure::{Envelope, envelope},
    },
    std::{path::Path, process::Command},
};

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

/// A GnuPG home whose agent is stopped when the test ends. Homes live under
/// /tmp because gpg-agent socket paths must stay short.
struct Home {
    directory: tempfile::TempDir,
    program: std::path::PathBuf,
}

impl Home {
    fn new(program: &Path) -> Result<Self> {
        let directory = tempfile::Builder::new()
            .prefix("mm-gpg")
            .tempdir_in("/tmp")?;
        Ok(Self {
            directory,
            program: program.to_owned(),
        })
    }

    fn gpg(&self, args: &[&str]) -> Result<Vec<u8>> {
        let output = Command::new(&self.program)
            .arg("--homedir")
            .arg(self.directory.path())
            .args(["--batch", "--pinentry-mode", "loopback", "--passphrase", ""])
            .args(args)
            .output()?;
        if !output.status.success() {
            return Err(String::from_utf8_lossy(&output.stderr).into_owned().into());
        }
        Ok(output.stdout)
    }

    fn engine(&self) -> Gpg {
        Gpg::new(&self.program).with_home(self.directory.path())
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = Command::new("gpgconf")
            .arg("--homedir")
            .arg(self.directory.path())
            .args(["--kill", "gpg-agent"])
            .output();
    }
}

struct Keys {
    alice: Home,
    /// Knows nothing about Alice.
    empty: Home,
}

fn keys() -> Result<Option<Keys>> {
    let Ok(gpg) = Gpg::discover() else {
        eprintln!("gpg is not installed; skipping OpenPGP tests");
        return Ok(None);
    };
    let program = gpg.program();
    let alice = Home::new(program)?;
    alice.gpg(&[
        "--quick-gen-key",
        "Alice Example <alice@example.test>",
        "default",
        "default",
        "never",
    ])?;
    let empty = Home::new(program)?;
    empty.gpg(&["--list-keys"])?;
    Ok(Some(Keys { alice, empty }))
}

fn message() -> Result<Vec<u8>> {
    Ok(mail_builder::MessageBuilder::new()
        .from(("Alice Example", "alice@example.test"))
        .to("bob@example.test")
        .subject("OpenPGP round trip")
        .message_id("pgp-round-trip@example.test")
        .text_body("Hello from a synthetic OpenPGP key.\nCafé needs quoted-printable.")
        .write_to_vec()?)
}

fn protection(sign: bool, encrypt: bool) -> Protection {
    Protection {
        protocol: Some(Protocol::OpenPgp),
        sign,
        encrypt,
    }
}

fn alice() -> Vec<String> {
    vec!["alice@example.test".into()]
}

/// S/MIME is never reached by PGP/MIME vectors.
#[cfg(target_os = "macos")]
fn smime() -> moonmail_crypto::smime::AppleSmime {
    moonmail_crypto::smime::AppleSmime::new()
}
#[cfg(not(target_os = "macos"))]
fn smime() -> Gpg {
    Gpg::new("/nonexistent/gpg")
}

fn verdict(raw: &[u8], from: &[String], gpg: &Gpg) -> Result<Verdict> {
    let report = analyze(raw, from, &smime(), gpg, false)?.report;
    assert_eq!(report.protocol, Some(Protocol::OpenPgp));
    Ok(report.signature.ok_or("no signature")?.verdict)
}

#[test]
fn signatures_report_every_state() -> Result {
    let Some(keys) = keys()? else { return Ok(()) };
    let gpg = keys.alice.engine();
    let signed = protect(
        &message()?,
        "alice@example.test",
        &[],
        protection(true, false),
        &gpg,
        &gpg,
    )?;
    let text = String::from_utf8(signed.clone())?;
    assert!(text.contains("protocol=\"application/pgp-signature\"; micalg=pgp-sha"));
    // Generated keys are ultimately trusted in their own home.
    assert_eq!(verdict(&signed, &alice(), &gpg)?, Verdict::Valid);
    assert_eq!(
        verdict(&signed, &["mallory@example.test".to_owned()], &gpg)?,
        Verdict::SignerMismatch
    );
    let tampered = text.replace("synthetic OpenPGP key", "synthetic altered key");
    assert_eq!(
        verdict(tampered.as_bytes(), &alice(), &gpg)?,
        Verdict::Invalid
    );
    assert_eq!(
        verdict(&signed, &alice(), &keys.empty.engine())?,
        Verdict::UnknownKey
    );
    // A known but uncertified key: intact, not trusted.
    let public = keys
        .alice
        .gpg(&["--armor", "--export", "alice@example.test"])?;
    let staged = keys.empty.directory.path().join("alice.asc");
    std::fs::write(&staged, public)?;
    keys.empty.gpg(&["--import", &staged.to_string_lossy()])?;
    assert_eq!(
        verdict(&signed, &alice(), &keys.empty.engine())?,
        Verdict::Untrusted
    );
    Ok(())
}

#[test]
fn signed_and_encrypted_round_trip_decrypts_only_on_request() -> Result {
    let Some(keys) = keys()? else { return Ok(()) };
    let gpg = keys.alice.engine();
    let sealed = protect(
        &message()?,
        "alice@example.test",
        &alice(),
        protection(true, true),
        &gpg,
        &gpg,
    )?;
    let text = String::from_utf8(sealed.clone())?;
    assert!(text.contains("Subject: OpenPGP round trip\r\n"));
    assert!(!text.contains("Hello from a synthetic"));
    assert!(matches!(
        envelope(&sealed)?,
        Envelope::Opaque {
            protocol: Protocol::OpenPgp,
            encrypted: true,
            ..
        }
    ));

    let waiting = analyze(&sealed, &alice(), &smime(), &gpg, false)?;
    assert!(waiting.report.encrypted && !waiting.report.decrypted && waiting.content.is_none());

    let opened = analyze(&sealed, &alice(), &smime(), &gpg, true)?;
    assert!(opened.report.decrypted);
    assert_eq!(
        opened.report.signature.ok_or("no inner signature")?.verdict,
        Verdict::Valid
    );
    let content = opened.content.ok_or("no content")?;
    let parsed = mailparse::parse_mail(&content)?;
    assert_eq!(parsed.ctype.mimetype, "multipart/signed");
    assert!(
        parsed.subparts[0]
            .get_body()?
            .contains("Café needs quoted-printable.")
    );

    // Without Alice's secret key the message stays sealed, with a clear error.
    let failed = analyze(&sealed, &alice(), &smime(), &keys.empty.engine(), true);
    assert!(failed.is_err_and(|error| error.to_string().contains("secret key")));
    Ok(())
}

#[test]
fn missing_recipient_key_fails_the_send() -> Result {
    let Some(keys) = keys()? else { return Ok(()) };
    let gpg = keys.alice.engine();
    let result = protect(
        &message()?,
        "alice@example.test",
        &["carol@example.test".to_owned()],
        protection(false, true),
        &gpg,
        &gpg,
    );
    assert!(result.is_err_and(|error| error.to_string().contains("carol@example.test")));
    let unsigned = protect(
        &message()?,
        "carol@example.test",
        &alice(),
        protection(true, false),
        &gpg,
        &gpg,
    );
    assert!(unsigned.is_err_and(|error| error.to_string().contains("secret key")));
    Ok(())
}

/// An attached signature in the signature part signs its own embedded text,
/// not the MIME part the reader shows, so it must never count as valid.
#[test]
fn attached_signature_in_signature_part_is_invalid() -> Result {
    let Some(keys) = keys()? else { return Ok(()) };
    let embedded = keys.alice.directory.path().join("embedded.txt");
    std::fs::write(&embedded, "Text the signer really signed.\r\n")?;
    let attached = keys.alice.gpg(&[
        "--armor",
        "--local-user",
        "alice@example.test",
        "--output",
        "-",
        "--sign",
        &embedded.to_string_lossy(),
    ])?;
    let raw = [
        b"From: Alice Example <alice@example.test>\r\nTo: bob@example.test\r\nSubject: Forged\r\nMIME-Version: 1.0\r\nContent-Type: multipart/signed; protocol=\"application/pgp-signature\"; micalg=pgp-sha256; boundary=\"b\"\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\nText an attacker substituted.\r\n--b\r\nContent-Type: application/pgp-signature\r\n\r\n".as_slice(),
        &attached,
        b"\r\n--b--\r\n",
    ]
    .concat();
    assert_eq!(
        verdict(&raw, &alice(), &keys.alice.engine())?,
        Verdict::Invalid
    );
    Ok(())
}
