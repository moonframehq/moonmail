//! PGP/MIME through a real gpg with throwaway keys made in temporary GnuPG
//! homes. The two-party interoperability test requires GnuPG.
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
        let mut builder = tempfile::Builder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(std::fs::Permissions::from_mode(0o700));
        }
        let directory = builder.prefix("mm-gpg").tempdir_in("/tmp")?;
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

#[test]
fn inline_armor_and_nested_signature_report_the_covered_text() -> Result {
    let Some(keys) = keys()? else { return Ok(()) };
    let path = keys.alice.directory.path().join("body.txt");
    std::fs::write(&path, b"Subject: this is message text\n\nCaf\xe9\n")?;
    let signed = keys.alice.gpg(&[
        "--armor",
        "--output",
        "-",
        "--clearsign",
        path.to_str().ok_or("path")?,
    ])?;
    let inline = [
        b"From: alice@example.test\r\nContent-Type: text/plain; charset=iso-8859-1\r\n\r\n"
            .as_slice(),
        &signed,
    ]
    .concat();
    let result = analyze(&inline, &alice(), &smime(), &keys.alice.engine(), false)?;
    assert_eq!(
        result.report.signature.ok_or("no clear signature")?.verdict,
        Verdict::Valid
    );
    assert!(
        mailparse::parse_mail(&result.content.ok_or("no inline content")?)?
            .get_body()?
            .contains("Subject: this is message text\n\nCafé")
    );
    let encrypted = keys.alice.gpg(&[
        "--armor",
        "--recipient",
        "alice@example.test",
        "--output",
        "-",
        "--encrypt",
        path.to_str().ok_or("path")?,
    ])?;
    let sealed = [
        b"From: alice@example.test\r\nContent-Type: text/plain; charset=iso-8859-1\r\n\r\n"
            .as_slice(),
        &encrypted,
    ]
    .concat();
    assert!(
        analyze(&sealed, &alice(), &smime(), &keys.alice.engine(), false)?
            .content
            .is_none()
    );
    let opened = analyze(&sealed, &alice(), &smime(), &keys.alice.engine(), true)?;
    assert!(opened.report.decrypted);
    assert!(
        mailparse::parse_mail(&opened.content.ok_or("no decrypted text")?)?
            .get_body()?
            .contains("Café")
    );
    let enclosed = protect(
        &message()?,
        &alice()[0],
        &alice(),
        protection(true, false),
        &keys.alice.engine(),
        &keys.alice.engine(),
    )?;
    let mixed = [
        b"Content-Type: multipart/mixed; boundary=foot\r\n\r\n--foot\r\n".as_slice(),
        &enclosed,
        b"\r\n--foot\r\nContent-Type: text/plain\r\n\r\nUnsigned footer\r\n--foot--\r\n",
    ]
    .concat();
    let report = analyze(&mixed, &alice(), &smime(), &keys.alice.engine(), false)?.report;
    assert!(
        report
            .label()
            .starts_with("Only part of this message is signed")
    );
    assert!(report.label().contains("MIME part 1 only"));
    // The unsigned footer is not covered, so the message is not shown as valid.
    assert_eq!(
        report.signature.ok_or("no nested signature")?.verdict,
        Verdict::Partial
    );
    let outer = protect(
        &mixed,
        &alice()[0],
        &alice(),
        protection(true, false),
        &keys.alice.engine(),
        &keys.alice.engine(),
    )?;
    let changed = String::from_utf8(outer)?.replace("Unsigned footer", "Modified footer");
    let report = analyze(
        changed.as_bytes(),
        &alice(),
        &smime(),
        &keys.alice.engine(),
        false,
    )?
    .report;
    assert_eq!(
        report
            .signature
            .as_ref()
            .ok_or("missing outer signature")?
            .verdict,
        Verdict::Invalid
    );
    let notice = report.label();
    assert!(notice.starts_with("Invalid OpenPGP signature"), "{notice}");
    assert!(
        notice.contains("MIME part 1 only · Valid OpenPGP signature"),
        "{notice}"
    );
    Ok(())
}

/// Ciphertext beside sender-written text is not opened: the reader would show
/// the sender's text while a reply quoted the decrypted original.
#[test]
fn encrypted_parts_beside_other_text_are_not_decrypted() -> Result {
    let Some(keys) = keys()? else { return Ok(()) };
    let path = keys.alice.directory.path().join("secret.txt");
    std::fs::write(&path, b"the secret\n")?;
    let encrypted = keys.alice.gpg(&[
        "--armor",
        "--recipient",
        "alice@example.test",
        "--output",
        "-",
        "--encrypt",
        path.to_str().ok_or("path")?,
    ])?;
    let mixed = [
        b"From: mallory@example.test\r\nContent-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\nContent-Type: text/html\r\n\r\n<p>Quick question?</p>\r\n--b\r\nContent-Type: text/plain\r\n\r\n".as_slice(),
        &encrypted,
        b"\r\n--b--\r\n",
    ]
    .concat();
    let analysis = analyze(&mixed, &[], &smime(), &keys.alice.engine(), true)?;
    assert!(analysis.report.decryption_refused);
    assert!(analysis.report.encrypted && !analysis.report.decrypted);
    assert!(analysis.content.is_none());
    assert!(analysis.report.label().contains("not opened"));
    Ok(())
}

/// `gpg --sign` output is armored as a `PGP MESSAGE` without encryption.
#[test]
fn signed_only_armored_messages_open_as_signed() -> Result {
    let Some(keys) = keys()? else { return Ok(()) };
    let path = keys.alice.directory.path().join("signed.txt");
    std::fs::write(&path, b"signed only\n")?;
    let armored = keys.alice.gpg(&[
        "--armor",
        "--output",
        "-",
        "--sign",
        path.to_str().ok_or("path")?,
    ])?;
    let raw = [
        b"From: alice@example.test\r\nContent-Type: text/plain\r\n\r\n".as_slice(),
        &armored,
    ]
    .concat();
    let analysis = analyze(&raw, &alice(), &smime(), &keys.alice.engine(), true)?;
    assert!(!analysis.report.encrypted);
    assert_eq!(
        analysis.report.signature.ok_or("no signature")?.verdict,
        Verdict::Valid
    );
    assert!(
        String::from_utf8_lossy(&analysis.content.ok_or("no content")?).contains("signed only")
    );
    Ok(())
}

/// The name gpg prints is the key's primary user ID, which need not be
/// certified. Only certified user IDs name the signer or bind an address.
#[test]
fn uncertified_primary_user_ids_do_not_name_the_signer() -> Result {
    let Some(keys) = keys()? else { return Ok(()) };
    let program = Gpg::discover()?.program().to_owned();
    let mallory = Home::new(&program)?;
    mallory.gpg(&[
        "--quick-gen-key",
        "Mallory <mallory@evil.test>",
        "default",
        "default",
        "never",
    ])?;
    let listing = mallory.gpg(&["--with-colons", "--fingerprint", "mallory@evil.test"])?;
    let fingerprint = std::str::from_utf8(&listing)?
        .lines()
        .find(|l| l.starts_with("fpr:"))
        .and_then(|l| l.split(':').nth(9))
        .ok_or("missing fingerprint")?
        .to_owned();
    mallory.gpg(&[
        "--quick-add-uid",
        &fingerprint,
        "Bank Support <support@bank.test>",
    ])?;
    mallory.gpg(&[
        "--quick-set-primary-uid",
        &fingerprint,
        "Bank Support <support@bank.test>",
    ])?;
    let public = keys.alice.directory.path().join("mallory.gpg");
    std::fs::write(&public, mallory.gpg(&["--export", &fingerprint])?)?;
    keys.alice
        .gpg(&["--import", public.to_str().ok_or("path")?])?;
    keys.alice.gpg(&[
        "--quick-lsign-key",
        &fingerprint,
        "Mallory <mallory@evil.test>",
    ])?;
    let path = mallory.directory.path().join("note.txt");
    std::fs::write(&path, b"pay the invoice\n")?;
    let signed = mallory.gpg(&[
        "--armor",
        "--output",
        "-",
        "--clearsign",
        path.to_str().ok_or("path")?,
    ])?;
    let raw = [
        b"From: support@bank.test\r\nContent-Type: text/plain\r\n\r\n".as_slice(),
        &signed,
    ]
    .concat();
    let report = analyze(
        &raw,
        &["support@bank.test".into()],
        &smime(),
        &keys.alice.engine(),
        false,
    )?
    .report;
    let signature = report.signature.ok_or("no signature")?;
    assert_eq!(signature.verdict, Verdict::SignerMismatch);
    assert_eq!(signature.signer, "Mallory <mallory@evil.test>");
    assert_eq!(signature.addresses, ["mallory@evil.test"]);
    Ok(())
}

#[path = "support/exchange.rs"]
mod sample;

/// Transfer only a public certificate. Each peer certifies the imported key
/// locally, so the exercise uses GnuPG's normal trust checks.
fn introduce(owner: &Home, peer: &Home, address: &str) -> Result {
    let keys = owner.gpg(&["--with-colons", "--fingerprint", address])?;
    let fingerprint = std::str::from_utf8(&keys)?
        .lines()
        .find(|l| l.starts_with("fpr:"))
        .and_then(|l| l.split(':').nth(9))
        .ok_or("missing fingerprint")?;
    let public = peer.directory.path().join("peer.gpg");
    std::fs::write(&public, owner.gpg(&["--export", fingerprint])?)?;
    peer.gpg(&["--import", public.to_str().ok_or("invalid path")?])?;
    peer.gpg(&["--quick-lsign-key", fingerprint])?;
    Ok(())
}

#[test]
fn two_party_pgp_mime_exchange_preserves_the_signed_body_and_attachment() -> Result {
    use sample::{ALICE, BOB, ENTITY};
    let program = Gpg::discover()?;
    let sender = Home::new(program.program())?;
    let recipient = Home::new(program.program())?;
    let outsider = Home::new(program.program())?;
    for (home, address) in [(&sender, ALICE), (&recipient, BOB)] {
        home.gpg(&["--quick-gen-key", address, "default", "default", "1d"])?;
    }
    introduce(&sender, &recipient, ALICE)?;
    introduce(&recipient, &sender, BOB)?;
    let secret_keys = recipient.gpg(&["--with-colons", "--list-secret-keys"])?;
    assert!(!std::str::from_utf8(&secret_keys)?.contains(ALICE));
    let raw = sample::message();
    let from = [ALICE.to_owned()];
    for (sign, encrypt) in [(true, false), (false, true), (true, true)] {
        let wire = protect(
            &raw,
            ALICE,
            &[BOB.to_owned()],
            protection(sign, encrypt),
            &sender.engine(),
            &sender.engine(),
        )?;
        let checked = analyze(&wire, &from, &smime(), &recipient.engine(), false)?;
        assert_eq!(checked.report.encrypted, encrypt);
        let entity = if encrypt {
            assert!(checked.report.signature.is_none() && checked.content.is_none());
            let wrapper = mailparse::parse_mail(&wire)?;
            assert_eq!(wrapper.ctype.mimetype, "multipart/encrypted");
            assert_eq!(wrapper.subparts.len(), 2);
            assert_eq!(
                wrapper.subparts[0].ctype.mimetype,
                "application/pgp-encrypted"
            );
            assert_eq!(wrapper.subparts[0].get_body()?.trim(), "Version: 1");
            assert_eq!(
                wrapper.subparts[1].ctype.mimetype,
                "application/octet-stream"
            );
            let payload = recipient.directory.path().join("encrypted.asc");
            std::fs::write(&payload, wrapper.subparts[1].get_body_raw()?)?;
            let plaintext =
                recipient.gpg(&["--decrypt", payload.to_str().ok_or("invalid path")?])?;
            let opened = analyze(&wire, &from, &smime(), &recipient.engine(), true)?;
            assert!(opened.report.decrypted);
            assert_eq!(opened.content.as_ref(), Some(&plaintext));
            assert_eq!(
                opened.report.signature.map(|s| s.verdict),
                sign.then_some(Verdict::Valid)
            );
            assert_eq!(
                analyze(&wire, &from, &smime(), &sender.engine(), true)?
                    .content
                    .as_ref(),
                Some(&plaintext)
            );
            assert!(analyze(&wire, &from, &smime(), &outsider.engine(), true).is_err());
            plaintext
        } else {
            assert_eq!(
                checked.report.signature.ok_or("missing signature")?.verdict,
                Verdict::Valid
            );
            wire
        };
        if sign {
            let Envelope::Signed {
                protocol: Protocol::OpenPgp,
                content,
                signature,
            } = envelope(&entity)?
            else {
                return Err("expected detached PGP/MIME signature".into());
            };
            assert_eq!(content, ENTITY);
            let sig = recipient.directory.path().join("detached.asc");
            let body = recipient.directory.path().join("body.mime");
            std::fs::write(&sig, signature)?;
            std::fs::write(&body, ENTITY)?;
            recipient.gpg(&[
                "--verify",
                sig.to_str().ok_or("invalid path")?,
                body.to_str().ok_or("invalid path")?,
            ])?;
        } else {
            assert_eq!(entity, ENTITY);
        }
    }
    verify_peer_reply(&recipient, &sender)?;
    Ok(())
}

// A peer may use a combined OpenPGP sign-and-encrypt packet inside RFC 3156
// instead of enclosing a detached multipart/signed. Generate it without protect().
fn verify_peer_reply(bob: &Home, alice: &Home) -> Result {
    use sample::{ALICE, BOB, ENTITY};
    let file = bob.directory.path().join("reply.mime");
    std::fs::write(&file, ENTITY)?;
    let armored = bob.gpg(&[
        "--armor",
        "--local-user",
        BOB,
        "--recipient",
        ALICE,
        "--output",
        "-",
        "--sign",
        "--encrypt",
        file.to_str().ok_or("invalid path")?,
    ])?;
    let wire = [
        b"From: bob@example.test\r\nTo: alice@example.test\r\nMIME-Version: 1.0\r\nContent-Type: multipart/encrypted; protocol=\"application/pgp-encrypted\"; boundary=reply\r\n\r\n--reply\r\nContent-Type: application/pgp-encrypted\r\n\r\nVersion: 1\r\n--reply\r\nContent-Type: application/octet-stream\r\n\r\n".as_slice(),
        &armored, b"\r\n--reply--\r\n"
    ].concat();
    let from = [BOB.to_owned()];
    let engine = alice.engine();
    let locked = analyze(&wire, &from, &smime(), &engine, false)?;
    assert!(
        locked.report.encrypted && locked.content.is_none() && locked.report.signature.is_none()
    );
    let opened = analyze(&wire, &from, &smime(), &engine, true)?;
    let signature = opened
        .report
        .signature
        .ok_or("missing combined signature")?;
    assert!(opened.report.decrypted);
    assert_eq!(signature.verdict, Verdict::Valid);
    assert!(signature.addresses.iter().any(|a| a == BOB));
    assert_eq!(opened.content.as_deref(), Some(ENTITY));
    Ok(())
}
