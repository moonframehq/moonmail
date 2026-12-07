//! Message-IDs for mail Moonmail writes. The right side is the sending
//! address's domain, as RFC 5322 recommends; the left side is a random v4 UUID,
//! so two messages never share an ID, whatever the domain.

/// The domain used when an address has none Moonmail can write as a dot-atom.
const FALLBACK: &str = "moonmail.invalid";

/// A new Message-ID, without angle brackets, for mail sent from `address`.
pub fn message_id(address: &str) -> String {
    let domain = address
        .rsplit_once('@')
        .map(|(_, domain)| domain.to_ascii_lowercase())
        .filter(|domain| crate::account::valid_host(domain))
        .unwrap_or_else(|| FALLBACK.to_owned());
    format!("{}@{domain}", uuid::Uuid::new_v4())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uses_the_sending_domain_and_never_repeats() {
        let first = message_id("alice@Stal.Test");
        let (local, domain) = first.split_once('@').unwrap_or_default();
        assert_eq!(domain, "stal.test");
        assert_eq!(local.len(), 36);
        assert_ne!(first, message_id("alice@stal.test"));
    }

    #[test]
    fn falls_back_for_a_domain_that_is_not_a_hostname() {
        for address in [
            "alice",
            "alice@[127.0.0.1]",
            "alice@exa mple.org",
            "a@-bad.test",
        ] {
            assert!(
                message_id(address).ends_with("@moonmail.invalid"),
                "{address}"
            );
        }
    }
}
