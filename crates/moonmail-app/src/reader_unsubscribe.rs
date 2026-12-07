//! List-Unsubscribe (RFC 2369) and one-click List-Unsubscribe-Post (RFC 8058).
//! Nothing here runs on its own: the reader offers each method, and only an
//! explicit user action sends the one-click POST or opens a draft. Moonmail does
//! not verify DKIM coverage of these headers, so the UI names the target host.
use {
    crate::{reader_resources::external_url, remote_images::PublicDns},
    anyhow::{Context, Result, ensure},
    reqwest::blocking::Client,
    serde::Serialize,
    std::{sync::Arc, time::Duration},
    url::Url,
};

const MAX_HEADER: usize = 4096;

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct Mailto {
    pub to: String,
    pub subject: String,
    pub body: String,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct Unsubscribe {
    /// HTTPS URL for an RFC 8058 POST; present only with the One-Click header.
    pub one_click: Option<String>,
    /// The host the one-click POST would reach, shown before confirming.
    pub one_click_host: String,
    /// HTTP(S) page to open in the system browser.
    pub web: Option<String>,
    pub mailto: Option<Mailto>,
}

impl Unsubscribe {
    pub fn available(&self) -> bool {
        self.one_click.is_some() || self.web.is_some() || self.mailto.is_some()
    }
}

fn mailto(value: &str) -> Option<Mailto> {
    let url = Url::parse(value).ok()?;
    if url.scheme() != "mailto" {
        return None;
    }
    let to = percent_encoding::percent_decode_str(url.path())
        .decode_utf8()
        .ok()?
        .split(',')
        .next()?
        .trim()
        .to_owned();
    moonmail_network::validate_address(&to).ok()?;
    let mut result = Mailto {
        to,
        subject: "unsubscribe".into(),
        body: String::new(),
    };
    for (key, value) in url.query_pairs() {
        let value: String = value
            .chars()
            .filter(|ch| *ch == '\n' || !ch.is_control())
            .take(2000)
            .collect();
        match key.to_ascii_lowercase().as_str() {
            "subject" => result.subject = value.replace('\n', " "),
            "body" => result.body = value,
            _ => {},
        }
    }
    Some(result)
}

/// A one-click target must be HTTPS to a public host on the default port.
fn one_click_url(value: &str) -> Option<String> {
    let url = crate::remote_images::image_url(value)?;
    url.starts_with("https://").then_some(url)
}

/// Parse decoded header values. Each method keeps the first acceptable URL.
pub fn parse(list_unsubscribe: Option<&str>, post: Option<&str>) -> Unsubscribe {
    let mut result = Unsubscribe::default();
    let Some(header) = list_unsubscribe.filter(|value| value.len() <= MAX_HEADER) else {
        return result;
    };
    let one_click = post.is_some_and(|value| {
        value
            .trim()
            .eq_ignore_ascii_case("List-Unsubscribe=One-Click")
    });
    for entry in header.split('<').skip(1) {
        let Some((value, _)) = entry.split_once('>') else {
            continue;
        };
        let value: String = value.chars().filter(|ch| !ch.is_whitespace()).collect();
        if value
            .get(..7)
            .is_some_and(|scheme| scheme.eq_ignore_ascii_case("mailto:"))
        {
            if result.mailto.is_none() {
                result.mailto = mailto(&value);
            }
        } else if let Some(url) = external_url(&value) {
            if one_click
                && result.one_click.is_none()
                && let Some(target) = one_click_url(&url)
            {
                result.one_click_host = Url::parse(&target)
                    .ok()
                    .and_then(|url| url.host_str().map(str::to_owned))
                    .unwrap_or_default();
                result.one_click = Some(target);
            }
            if result.web.is_none() {
                result.web = Some(url);
            }
        }
    }
    result
}

/// Send the RFC 8058 POST. No cookies, credentials, referrer or redirects; the
/// resolver only connects to public addresses. Returns the HTTP status code.
/// It changes the list's subscription, so it needs the receiving account's
/// [`WriteAccess`]: a read-only account or build has none to pass.
pub fn post(_access: &moonmail_network::WriteAccess, target: &str) -> Result<u16> {
    let url = one_click_url(target).context("One-click unsubscribe needs a public HTTPS URL")?;
    let client = Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .referer(false)
        .https_only(true)
        .dns_resolver(Arc::new(PublicDns))
        .timeout(Duration::from_secs(15))
        .build()?;
    let response = client
        .post(url)
        .header(
            reqwest::header::CONTENT_TYPE,
            "application/x-www-form-urlencoded",
        )
        .body("List-Unsubscribe=One-Click")
        .send()
        .context("The unsubscribe server could not be reached")?;
    let status = response.status();
    ensure!(
        status.is_success(),
        "The unsubscribe server answered HTTP {}",
        status.as_u16()
    );
    Ok(status.as_u16())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_click_needs_the_post_header_and_a_public_https_url() {
        let header = "<mailto:leave@lists.example.org?subject=Remove%20me&body=please>, <https://lists.example.org/u/abc?x=1>";
        let both = parse(Some(header), Some(" List-Unsubscribe=One-Click "));
        assert_eq!(
            both.one_click.as_deref(),
            Some("https://lists.example.org/u/abc?x=1")
        );
        assert_eq!(both.one_click_host, "lists.example.org");
        assert_eq!(
            both.mailto,
            Some(Mailto {
                to: "leave@lists.example.org".into(),
                subject: "Remove me".into(),
                body: "please".into(),
            })
        );
        let no_post = parse(Some(header), None);
        assert!(no_post.one_click.is_none() && no_post.web.is_some());
        for unsafe_target in [
            "<http://lists.example.org/u>",
            "<https://127.0.0.1/u>",
            "<https://intranet/u>",
            "<https://lists.example.org:8443/u>",
            "<https://user:pw@lists.example.org/u>",
            "<javascript:alert(1)>",
        ] {
            let parsed = parse(Some(unsafe_target), Some("List-Unsubscribe=One-Click"));
            assert!(parsed.one_click.is_none(), "{unsafe_target}");
        }
        let injected = parse(
            Some("<mailto:a@example.org%0d%0aBcc:%20x@example.org>"),
            None,
        );
        assert!(injected.mailto.is_none());
        assert!(!parse(None, Some("List-Unsubscribe=One-Click")).available());
        // A read-only build has no permission to try with.
        if let Ok(access) = moonmail_network::Account::fastmail("writer@example.org")
            .and_then(|account| account.write_access())
        {
            assert!(post(&access, "http://lists.example.org/u").is_err());
        }
    }
}
