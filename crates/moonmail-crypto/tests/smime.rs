//! S/MIME against synthetic vectors from scripts/crypto-fixtures.sh (signed by
//! OpenSSL, so Apple's verifier is checked against a second implementation).
#![cfg(target_os = "macos")]

use {
    moonmail_crypto::{
        Gpg, Protection, Protocol, Verdict, analyze, protect,
        smime::AppleSmime,
        structure::{Envelope, envelope},
    },
    security_framework::{
        certificate::SecCertificate, import_export::Pkcs12ImportOptions,
        os::macos::keychain::CreateOptions,
    },
};

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

fn fixture(name: &str) -> Result<Vec<u8>> {
    Ok(std::fs::read(format!(
        "{}/../../fixtures/crypto/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))?)
}

fn certificate(name: &str) -> Result<SecCertificate> {
    let pem = String::from_utf8(fixture(name)?)?;
    let body: String = pem
        .lines()
        .filter(|line| !line.starts_with("-----"))
        .collect();
    use base64::Engine;
    let der = base64::engine::general_purpose::STANDARD.decode(body)?;
    Ok(SecCertificate::from_der(&der)?)
}

fn trusted() -> Result<AppleSmime> {
    Ok(AppleSmime::new().with_anchors(vec![certificate("ca.pem")?]))
}

fn alice() -> Vec<String> {
    vec!["alice@example.test".into()]
}

/// gpg is never called for S/MIME vectors; its path need not exist.
fn no_gpg() -> Gpg {
    Gpg::new("/nonexistent/gpg")
}

fn verdict(engine: &AppleSmime, name: &str, from: &[String]) -> Result<Verdict> {
    let analysis = analyze(&fixture(name)?, from, engine, &no_gpg(), false)?;
    let report = analysis.report;
    assert_eq!(report.protocol, Some(Protocol::Smime));
    Ok(report.signature.ok_or("no signature")?.verdict)
}

#[test]
fn trusted_signature_is_valid() -> Result {
    assert_eq!(
        verdict(&trusted()?, "smime-signed.eml", &alice())?,
        Verdict::Valid
    );
    Ok(())
}

#[test]
fn unknown_authority_is_untrusted_not_invalid() -> Result {
    let report = analyze(
        &fixture("smime-signed.eml")?,
        &alice(),
        &AppleSmime::new(),
        &no_gpg(),
        false,
    )?
    .report;
    let signature = report.signature.as_ref().ok_or("no signature")?;
    assert_eq!(signature.verdict, Verdict::Untrusted);
    assert_eq!(signature.addresses, alice());
    assert!(report.label().contains("not trusted"), "{}", report.label());
    Ok(())
}

#[test]
fn altered_content_is_invalid() -> Result {
    assert_eq!(
        verdict(&trusted()?, "smime-tampered.eml", &alice())?,
        Verdict::Invalid
    );
    Ok(())
}

#[test]
fn signer_must_match_from() -> Result {
    let from = vec!["mallory@example.test".to_owned()];
    assert_eq!(
        verdict(&trusted()?, "smime-mismatch.eml", &from)?,
        Verdict::SignerMismatch
    );
    Ok(())
}

#[test]
fn lf_only_archive_copy_still_verifies() -> Result {
    let raw = fixture("smime-signed.eml")?;
    let lf: Vec<u8> = String::from_utf8(raw)?.replace("\r\n", "\n").into_bytes();
    let analysis = analyze(&lf, &alice(), &trusted()?, &no_gpg(), false)?;
    assert_eq!(
        analysis.report.signature.ok_or("no signature")?.verdict,
        Verdict::Valid
    );
    Ok(())
}

#[test]
fn opaque_signed_content_is_unwrapped_in_memory() -> Result {
    let analysis = analyze(
        &fixture("smime-opaque.eml")?,
        &alice(),
        &trusted()?,
        &no_gpg(),
        false,
    )?;
    assert_eq!(
        analysis.report.signature.ok_or("no signature")?.verdict,
        Verdict::Valid
    );
    assert!(!analysis.report.encrypted);
    let content = String::from_utf8(analysis.content.ok_or("no content")?)?;
    assert!(content.contains("Synthetic signed body."));
    Ok(())
}

#[test]
fn encrypted_mail_waits_for_an_explicit_decrypt() -> Result {
    let raw = fixture("smime-encrypted.eml")?;
    let analysis = analyze(&raw, &[], &AppleSmime::new(), &no_gpg(), false)?;
    assert!(analysis.report.encrypted && !analysis.report.decrypted);
    assert!(analysis.content.is_none());
    assert_eq!(analysis.report.label(), "Encrypted with S/MIME");
    Ok(())
}

/// A throwaway keychain holding the synthetic identity; never the user's.
struct TestKeychain {
    _directory: tempfile::TempDir,
    keychain: security_framework::os::macos::keychain::SecKeychain,
    engine: AppleSmime,
}

fn test_keychain() -> Result<TestKeychain> {
    let directory = tempfile::tempdir()?;
    let keychain = CreateOptions::new()
        .password("moonmail-test")
        .prompt_user(false)
        .create(directory.path().join("test.keychain"))?;
    let mut options = Pkcs12ImportOptions::new();
    options
        .passphrase("moonmail-test")
        .keychain(keychain.clone());
    options.import(&fixture("alice.p12")?)?;
    Ok(TestKeychain {
        _directory: directory,
        keychain: keychain.clone(),
        engine: AppleSmime::new()
            .with_keychains(vec![keychain])
            .with_anchors(vec![certificate("ca.pem")?]),
    })
}

fn outgoing() -> Result<Vec<u8>> {
    Ok(mail_builder::MessageBuilder::new()
        .from(("Alice Example", "alice@example.test"))
        .to("alice@example.test")
        .subject("Round trip")
        .message_id("round-trip@example.test")
        .text_body("Hello from a synthetic signer.\nCafé needs quoted-printable.")
        .write_to_vec()?)
}

#[test]
fn signed_outgoing_mail_verifies_and_keeps_routing_headers() -> Result {
    let keys = test_keychain()?;
    let protection = Protection {
        protocol: Some(Protocol::Smime),
        sign: true,
        encrypt: false,
    };
    let raw = outgoing()?;
    let signed = protect(
        &raw,
        "alice@example.test",
        &alice(),
        protection,
        &keys.engine,
        &keys.engine,
    )?;
    let text = String::from_utf8(signed.clone())?;
    assert!(text.contains("Subject: Round trip\r\n"));
    assert!(text.contains("Message-ID: <round-trip@example.test>\r\n"));
    assert_eq!(text.matches("MIME-Version").count(), 1);
    assert!(text.contains("micalg=sha-256"));
    let analysis = analyze(&signed, &alice(), &keys.engine, &no_gpg(), false)?;
    assert_eq!(
        analysis.report.signature.ok_or("no signature")?.verdict,
        Verdict::Valid
    );
    // The normal reader path still finds the body inside multipart/signed.
    let parsed = mailparse::parse_mail(&signed)?;
    assert!(
        parsed.subparts[0]
            .get_body()?
            .contains("Hello from a synthetic signer.")
    );
    Ok(())
}

#[test]
fn unknown_sender_identity_is_an_error() -> Result {
    let keys = test_keychain()?;
    let protection = Protection {
        protocol: Some(Protocol::Smime),
        sign: true,
        encrypt: false,
    };
    let result = protect(
        &outgoing()?,
        "bob@example.test",
        &alice(),
        protection,
        &keys.engine,
        &keys.engine,
    );
    assert!(result.is_err_and(|error| error.to_string().contains("bob@example.test")));
    Ok(())
}

#[test]
fn encrypted_outgoing_mail_is_enveloped_for_every_recipient() -> Result {
    let keys = test_keychain()?;
    let protection = Protection {
        protocol: Some(Protocol::Smime),
        sign: true,
        encrypt: true,
    };
    let raw = outgoing()?;
    let sealed = protect(
        &raw,
        "alice@example.test",
        &alice(),
        protection,
        &keys.engine,
        &keys.engine,
    )?;
    match envelope(&sealed)? {
        Envelope::Opaque {
            protocol: Protocol::Smime,
            encrypted: true,
            payload,
        } => assert!(!payload.windows(9).any(|w| w == b"synthetic")),
        other => return Err(format!("unexpected envelope {other:?}").into()),
    }
    // Decryption looks for the private key in the default keychain list,
    // which tests must not change, so a key in the test keychain is not found.
    let opened = analyze(&sealed, &alice(), &keys.engine, &no_gpg(), true);
    assert!(opened.is_err_and(|error| error.to_string().contains("no keychain identity")));
    // A recipient without a certificate fails the whole send.
    let missing = protect(
        &raw,
        "alice@example.test",
        &["carol@example.test".to_owned()],
        protection,
        &keys.engine,
        &keys.engine,
    );
    assert!(missing.is_err_and(|error| error.to_string().contains("carol@example.test")));
    // A certificate that matches the address but does not chain to a trusted
    // anchor is refused rather than silently used.
    let unanchored = AppleSmime::new().with_keychains(vec![keys.keychain.clone()]);
    let untrusted = protect(
        &raw,
        "alice@example.test",
        &alice(),
        Protection {
            sign: false,
            ..protection
        },
        &unanchored,
        &unanchored,
    );
    assert!(untrusted.is_err_and(|error| error.to_string().contains("not trusted")));
    Ok(())
}

/// The `smime-type` label is the sender's claim: enveloped data labelled
/// signed-data still waits for Decrypt and never reaches a private key.
#[test]
fn mislabelled_enveloped_data_waits_for_decrypt() -> Result {
    let raw = String::from_utf8(fixture("smime-encrypted.eml")?)?
        .replace("smime-type=enveloped-data", "smime-type=signed-data");
    let analysis = analyze(raw.as_bytes(), &alice(), &trusted()?, &no_gpg(), false)?;
    assert!(analysis.report.encrypted && !analysis.report.decrypted);
    assert!(analysis.content.is_none());
    Ok(())
}
