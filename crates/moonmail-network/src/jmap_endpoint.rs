//! Session URL policy and account connection for JMAP on any server.
use {
    crate::{
        Account, Error, JmapAuth, LoginSecret, Provider,
        jmap::{Client, Credential},
    },
    url::Url,
};

const WELL_KNOWN: &str = "/.well-known/jmap";

/// HTTPS only. Plain HTTP is accepted solely for the 127.0.0.1 test fixtures,
/// and URLs never carry embedded credentials.
pub(crate) fn allowed(url: &Url) -> bool {
    (url.scheme() == "https" || url.scheme() == "http" && url.host_str() == Some("127.0.0.1"))
        && url.host_str().is_some_and(|host| !host.is_empty())
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
}

/// Normalize what a person typed into the session URL stored on the account.
/// A bare host (`mail.example.com` or `mail.example.com:8443`) and a URL
/// without a path both mean `https://host/.well-known/jmap` (RFC 8620 §2.2).
/// The result is idempotent: a stored URL normalizes to itself.
pub fn session_url(input: &str) -> crate::Result<String> {
    let input = input.trim();
    if input.is_empty() {
        return Err(Error::Invalid("Enter the JMAP server or session URL"));
    }
    let mut url = if input.contains("://") {
        Url::parse(input)
    } else {
        Url::parse(&format!("https://{input}"))
    }
    .map_err(|_| Error::Invalid("Enter a JMAP server hostname or https:// session URL"))?;
    if !allowed(&url) {
        return Err(Error::Invalid(
            "JMAP requires an https:// URL without a username, password or #fragment",
        ));
    }
    if url.path() == "/" && url.query().is_none() {
        url.set_path(WELL_KNOWN);
    }
    Ok(url.into())
}

impl Client {
    /// Connect a registered JMAP account with its stored secret. Fastmail uses
    /// its fixed session and a bearer token; an Other Mail Account uses its
    /// own session URL and its configured authentication.
    pub fn connect(account: &Account, secret: &LoginSecret) -> crate::Result<Self> {
        let credential =
            if account.provider == Provider::Fastmail || account.jmap_auth == JmapAuth::Bearer {
                Credential::Bearer(secret.value.clone())
            } else {
                Credential::Basic {
                    username: account.jmap_login().to_owned(),
                    password: secret.value.clone(),
                }
            };
        let mut client = Self::discover_with(account.jmap_session(), credential)?;
        client.write = account.write_access().ok();
        Ok(client)
    }
}

#[cfg(test)]
mod tests {
    use super::session_url;

    #[test]
    fn hosts_and_urls_normalize_to_a_stable_session_url() -> crate::Result<()> {
        for (input, expected) in [
            (
                "mail.example.org",
                "https://mail.example.org/.well-known/jmap",
            ),
            (
                " mail.example.org:8443 ",
                "https://mail.example.org:8443/.well-known/jmap",
            ),
            (
                "https://mail.example.org",
                "https://mail.example.org/.well-known/jmap",
            ),
            (
                "https://mail.example.org/jmap/session",
                "https://mail.example.org/jmap/session",
            ),
            (
                "http://127.0.0.1:8080/jmap/session",
                "http://127.0.0.1:8080/jmap/session",
            ),
        ] {
            let url = session_url(input)?;
            assert_eq!(url, expected);
            assert_eq!(session_url(&url)?, url);
        }
        Ok(())
    }

    #[test]
    fn cleartext_embedded_credentials_and_junk_are_rejected() {
        for input in [
            "",
            "http://mail.example.org/jmap",
            "http://localhost:8080/jmap",
            "https://user:secret@mail.example.org/jmap",
            "https://mail.example.org/jmap#x",
            "ftp://mail.example.org/jmap",
            "mail example org",
        ] {
            assert!(session_url(input).is_err(), "{input} was accepted");
        }
    }
}
