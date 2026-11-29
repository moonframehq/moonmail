//! Certificate exceptions against the native fixture, whose throwaway CA no
//! system trusts: probe, connect with the pin, and refuse any other certificate.
use {
    moonmail_network::{
        Account, CertificateError, CertificatePin, Error, LoginSecret, Provider, RustImap,
        SmtpSubmission, TlsMode, certificate_refused, probe_certificates, smtp_certificate_refused,
    },
    moonmail_test_maild::{ACCOUNTS, Config, PASSWORD, Server},
};

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

fn account(server: &Server, mode: TlsMode) -> Result<Account> {
    let mut account = Account::preset(Provider::Other, ACCOUNTS[0])?;
    account.imap_host = "localhost".into();
    account.smtp_host = "localhost".into();
    account.imap_tls = mode;
    account.smtp_tls = mode;
    (account.imap_port, account.smtp_port) = if mode == TlsMode::Implicit {
        (server.endpoints.imap_tls, server.endpoints.smtp_tls)
    } else {
        (
            server.endpoints.imap_starttls,
            server.endpoints.smtp_starttls,
        )
    };
    Ok(account)
}

fn secret() -> LoginSecret {
    LoginSecret {
        bearer: false,
        value: PASSWORD.into(),
    }
}

fn smtp(account: &Account) -> SmtpSubmission {
    SmtpSubmission {
        account: account.clone(),
        secret: secret(),
    }
}

#[test]
fn a_pinned_certificate_connects_and_any_other_is_refused() -> Result {
    let server = Server::start(Config::default())?;
    let impostor = Server::start(Config::default())?;
    for mode in [TlsMode::Implicit, TlsMode::Starttls] {
        let mut account = account(&server, mode)?;

        // Without an exception the fixture's certificate is refused before login.
        let error = RustImap::connect(&account, &secret())
            .err()
            .ok_or("untrusted IMAP connected")?;
        assert!(certificate_refused(&error), "{error:?}");
        let error = smtp(&account)
            .check_connection()
            .err()
            .ok_or("untrusted SMTP connected")?;
        assert!(smtp_certificate_refused(&error), "{error:?}");

        // The probe shows the certificate without signing in.
        let found = probe_certificates(&account)?;
        assert_eq!(found.len(), 2, "IMAP and SMTP use different ports");
        let leaf = &found[0];
        assert!(!leaf.system_trusted);
        assert!(!leaf.system_error.is_empty());
        assert!(leaf.names.iter().any(|name| name == "localhost"));
        assert!(leaf.subject.contains("localhost"));
        assert!(leaf.issuer.contains("Moonmail fixture CA"));
        assert_eq!(leaf.sha256, found[1].sha256, "one fixture leaf");

        account.certificate_pins = vec![CertificatePin {
            host: "localhost".into(),
            sha256: leaf.sha256.clone(),
        }];
        account.validate()?;
        drop(RustImap::connect(&account, &secret())?);
        smtp(&account).check_connection()?;

        // The same pin against a server with another certificate fails.
        let mut moved = self::account(&impostor, mode)?;
        moved.certificate_pins = account.certificate_pins.clone();
        let error = RustImap::connect(&moved, &secret())
            .err()
            .ok_or("changed IMAP certificate connected")?;
        assert!(
            matches!(
                error,
                Error::Certificate(CertificateError::Changed { ref host }) if host == "localhost"
            ),
            "{error:?}"
        );
        let error = smtp(&moved)
            .check_connection()
            .err()
            .ok_or("changed SMTP certificate connected")?;
        assert!(smtp_certificate_refused(&error), "{error:?}");
    }
    Ok(())
}

#[test]
fn a_pin_for_one_host_leaves_other_hosts_on_system_trust() -> Result {
    let server = Server::start(Config::default())?;
    let mut account = account(&server, TlsMode::Implicit)?;
    let sha256 = probe_certificates(&account)?[0].sha256.clone();
    account.certificate_pins = vec![CertificatePin {
        host: "mail.example.org".into(),
        sha256,
    }];
    let error = RustImap::connect(&account, &secret())
        .err()
        .ok_or("pin for another host was applied")?;
    assert!(certificate_refused(&error), "{error:?}");
    Ok(())
}
