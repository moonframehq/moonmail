//! Apple CMS and an independent OpenSSL peer, with new CA and identities per test.
#![cfg(target_os = "macos")]

use {
    moonmail_crypto::{Gpg, Protection, Protocol, Verdict, analyze, protect, smime::AppleSmime},
    security_framework::{
        certificate::SecCertificate,
        import_export::Pkcs12ImportOptions,
        os::macos::keychain::{CreateOptions, SecKeychain},
    },
    std::{fs, os::unix::fs::PermissionsExt, path::Path, process::Command},
};

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;
#[path = "support/exchange.rs"]
mod sample;
use sample::{ALICE, BOB, ENTITY};

fn command(dir: &Path, program: &str, args: &[&str]) -> Result<Vec<u8>> {
    let result = Command::new(program).current_dir(dir).args(args).output()?;
    if !result.status.success() {
        return Err(format!("{program}: {}", String::from_utf8_lossy(&result.stderr)).into());
    }
    Ok(result.stdout)
}

fn import(dir: &Path, p12: &str, destination: SecKeychain) -> Result {
    Pkcs12ImportOptions::new()
        .passphrase("test-only")
        .keychain(destination)
        .import(&fs::read(dir.join(p12))?)?;
    Ok(())
}

fn exchange(receiver_keychain: Option<&Path>) -> Result {
    let temp = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()?;
    let dir = temp.path();
    command(
        dir,
        "/bin/sh",
        &["-c", include_str!("support/smime-keys.sh")],
    )?;
    let cert = |name| -> Result<SecCertificate> {
        Ok(SecCertificate::from_der(&fs::read(dir.join(name))?)?)
    };
    let sender_keys = CreateOptions::new()
        .password("test-only")
        .prompt_user(false)
        .create(dir.join("sender.keychain"))?;
    import(dir, "alice.p12", sender_keys.clone())?;
    cert("bob.der")?.add_to_keychain(Some(sender_keys.clone()))?;
    let sender = AppleSmime::new()
        .with_keychains(vec![sender_keys])
        .with_anchors(vec![cert("ca.der")?]);
    let receiver = AppleSmime::new().with_anchors(vec![cert("ca.der")?]);
    let pgp = Gpg::new("/nonexistent/gpg");
    let from = [ALICE.to_owned()];
    let raw = sample::message();
    fs::write(dir.join("body.mime"), ENTITY)?;
    for opaque in [false, true] {
        let mut options = vec![
            "cms",
            "-sign",
            "-binary",
            "-in",
            "body.mime",
            "-signer",
            "alice.pem",
            "-inkey",
            "alice.key",
            "-md",
            "sha256",
        ];
        if opaque {
            options.push("-nodetach");
        }
        let signed = command(dir, "openssl", &options)?;
        let checked = analyze(&signed, &from, &receiver, &pgp, false)?;
        assert_eq!(
            checked
                .report
                .signature
                .ok_or("missing peer signature")?
                .verdict,
            Verdict::Valid
        );
        if opaque {
            assert_eq!(checked.content.as_deref(), Some(ENTITY));
        } else {
            let altered = String::from_utf8(signed)?.replace("for Bob.", "for Eve.");
            assert_eq!(
                analyze(altered.as_bytes(), &from, &receiver, &pgp, false)?
                    .report
                    .signature
                    .ok_or("missing tamper verdict")?
                    .verdict,
                Verdict::Invalid
            );
        }
    }

    // The independent peer sends to Bob only. Alice cannot open this envelope.
    let inbound = command(
        dir,
        "openssl",
        &[
            "cms",
            "-encrypt",
            "-binary",
            "-aes256",
            "-in",
            "body.mime",
            "bob.pem",
        ],
    )?;
    let locked = analyze(&inbound, &from, &receiver, &pgp, false)?;
    assert!(locked.report.encrypted && !locked.report.decrypted && locked.content.is_none());
    if let Some(path) = receiver_keychain {
        assert!(matches!(
            analyze(&inbound, &from, &receiver, &pgp, true),
            Err(moonmail_crypto::AnalyzeError::Smime(
                moonmail_crypto::smime::SmimeError::Unopenable
            ))
        ));
        import(dir, "bob.p12", SecKeychain::open(path)?)?;
        let opened = analyze(&inbound, &from, &receiver, &pgp, true)?;
        assert!(opened.report.decrypted && opened.report.signature.is_none());
        assert_eq!(opened.content.as_deref(), Some(ENTITY));
    }

    for (sign, encrypt) in [(true, false), (false, true), (true, true)] {
        let protection = Protection {
            protocol: Some(Protocol::Smime),
            sign,
            encrypt,
        };
        let wire = protect(&raw, ALICE, &[BOB.to_owned()], protection, &sender, &sender)?;
        fs::write(dir.join("mail.eml"), &wire)?;
        let initial = analyze(&wire, &from, &receiver, &pgp, false)?;
        assert_eq!(initial.report.encrypted, encrypt);
        if encrypt {
            assert!(initial.content.is_none() && initial.report.signature.is_none());
            assert!(!wire.windows(10).any(|w| w == b"Caf=C3=A9 "));
        } else {
            assert_eq!(
                initial.report.signature.ok_or("missing signature")?.verdict,
                Verdict::Valid
            );
        }
        let entity = if encrypt {
            let decrypt = |cert, key| {
                command(
                    dir,
                    "openssl",
                    &[
                        "cms", "-decrypt", "-binary", "-in", "mail.eml", "-recip", cert, "-inkey",
                        key,
                    ],
                )
            };
            let bytes = decrypt("bob.pem", "bob.key")?;
            assert_eq!(
                decrypt("alice.pem", "alice.key")?,
                bytes,
                "sender's sent copy"
            );
            if receiver_keychain.is_some() {
                let opened = analyze(&wire, &from, &receiver, &pgp, true)?;
                assert!(opened.report.decrypted);
                assert_eq!(opened.content.as_ref(), Some(&bytes));
                assert_eq!(
                    opened.report.signature.map(|s| s.verdict),
                    sign.then_some(Verdict::Valid)
                );
            }
            bytes
        } else {
            wire
        };
        if sign {
            fs::write(dir.join("signed.eml"), entity)?;
            let verified = command(
                dir,
                "openssl",
                &["cms", "-verify", "-in", "signed.eml", "-CAfile", "ca.pem"],
            )?;
            assert_eq!(verified, ENTITY);
        } else {
            assert_eq!(entity, ENTITY);
        }
    }
    Ok(())
}

#[test]
fn fresh_smime_identities_exchange_with_openssl() -> Result {
    exchange(None)
}

#[test]
#[ignore = "run scripts/test-smime-vm.sh on a disposable virtual Mac"]
fn native_decryption_with_disposable_recipient() -> Result {
    let path = std::env::var_os("MOONMAIL_TEST_RECEIVER_KEYCHAIN")
        .ok_or("run scripts/test-smime-vm.sh")?;
    let path = Path::new(&path).canonicalize()?;
    let parent = path.parent().ok_or("receiver directory missing")?;
    if parent.parent() != Some(std::env::temp_dir().canonicalize()?.as_path())
        || !parent
            .file_name()
            .and_then(|p| p.to_str())
            .is_some_and(|p| p.starts_with("moonmail-smime-vm."))
        || path.file_name().and_then(|p| p.to_str()) != Some("receiver.keychain-db")
    {
        return Err("expected the temporary keychain created by test-smime-vm.sh".into());
    }
    exchange(Some(&path))
}
