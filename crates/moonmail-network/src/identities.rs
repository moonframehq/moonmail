use {
    crate::{Account, AddressPattern, Result, recipients::address_key, validate_address},
    moonmail_core::ReplyHeaders,
    moonmail_store::{Draft, Identity},
};

const PATTERN_IDENTITY_PREFIX: &str = "pattern:";

pub fn validate_identity(identity: &Identity) -> Result<()> {
    identity.validate()?;
    validate_address(&identity.account)?;
    validate_address(&identity.address)?;
    if !identity.reply_to.is_empty() {
        validate_address(&identity.reply_to)?;
    }
    Ok(())
}

/// True when `identity` was synthesized from an account's address pattern
/// rather than loaded from the saved identities table.
pub fn is_pattern_identity(identity: &Identity) -> bool {
    identity.id.starts_with(PATTERN_IDENTITY_PREFIX)
}

/// Build a frozen sender identity for `address` when it matches `account`'s
/// address pattern (and is not the account's primary address itself).
pub fn pattern_identity(account: &Account, address: &str) -> Result<Option<Identity>> {
    let Some(pattern) = AddressPattern::compile(&account.address_pattern)? else {
        return Ok(None);
    };
    if address_key(address) == address_key(&account.email) || !pattern.matches(address) {
        return Ok(None);
    }
    Ok(Some(build_pattern_identity(account, address, None)))
}

pub(crate) fn build_pattern_identity(
    account: &Account,
    address: &str,
    name_override: Option<&str>,
) -> Identity {
    let normalized = address_key(address);
    let name = name_override
        .filter(|name| !name.is_empty() && !name.chars().any(char::is_control) && name.len() <= 998)
        .map_or_else(|| account.name.clone(), str::to_owned);
    Identity {
        id: format!("{PATTERN_IDENTITY_PREFIX}{normalized}"),
        account: account.email.clone(),
        name,
        address: normalized,
        reply_to: String::new(),
        signature: String::new(),
        is_default: false,
    }
}

/// Prefer the original From for one's own sent message, otherwise the first
/// configured identity addressed in To then Cc; fall back to an explicit default.
/// Never infer aliases by plus/dot stripping or local-part case folding.
pub fn choose_identity(
    identities: &[Identity],
    account: &str,
    headers: Option<&ReplyHeaders>,
) -> Option<Identity> {
    let find = |address: &str| {
        identities
            .iter()
            .find(|identity| {
                identity.account == account
                    && address_key(&identity.address) == address_key(address)
            })
            .cloned()
    };
    if let Some(headers) = headers {
        let from = &headers.addresses.from;
        if !from.is_empty()
            && from.iter().all(|address| {
                address_key(&address.address) == address_key(account)
                    || find(&address.address).is_some()
            })
            && let Some(identity) = from.iter().find_map(|address| find(&address.address))
        {
            return Some(identity);
        }
        if let Some(identity) = headers
            .addresses
            .to
            .iter()
            .chain(&headers.addresses.cc)
            .find_map(|address| find(&address.address))
        {
            return Some(identity);
        }
    }
    identities
        .iter()
        .find(|identity| identity.account == account && identity.is_default)
        .cloned()
}

/// Account-aware sender selection supporting explicit identities, an account's
/// `address_pattern`, and envelope delivery headers (`X-Delivered-To`,
/// `X-Original-To`, `Envelope-To`, `Delivered-To`) for Bcc/mailing-list replies.
///
/// Explicit identities take precedence over `address_pattern`. When `address_pattern`
/// is configured, the account's primary address resolves to `None` (the primary
/// account sender) rather than synthesizing a duplicate pattern identity or
/// skipping ahead to a later Cc address.
pub fn choose_identity_for_account(
    account: &Account,
    identities: &[Identity],
    headers: Option<&ReplyHeaders>,
    delivered_to: &[String],
) -> Option<Identity> {
    let pattern = AddressPattern::compile(&account.address_pattern)
        .ok()
        .flatten();
    let find_explicit = |address: &str| {
        identities
            .iter()
            .find(|identity| {
                identity.account == account.email
                    && address_key(&identity.address) == address_key(address)
            })
            .cloned()
    };
    let is_primary = |address: &str| address_key(address) == address_key(&account.email);
    let is_owned = |address: &str| {
        is_primary(address)
            || find_explicit(address).is_some()
            || pattern.as_ref().is_some_and(|p| p.matches(address))
    };
    let resolve = |address: &str| -> Option<Option<Identity>> {
        if let Some(identity) = find_explicit(address) {
            return Some(Some(identity));
        }
        if pattern.is_some() && is_primary(address) {
            return Some(None);
        }
        if let Some(pattern) = &pattern
            && pattern.matches(address)
        {
            return Some(Some(build_pattern_identity(account, address, None)));
        }
        None
    };
    if let Some(headers) = headers {
        let from = &headers.addresses.from;
        if !from.is_empty()
            && from.iter().all(|address| is_owned(&address.address))
            && let Some(choice) = from.iter().find_map(|address| resolve(&address.address))
        {
            return choice;
        }
        if let Some(choice) = headers
            .addresses
            .to
            .iter()
            .chain(&headers.addresses.cc)
            .find_map(|address| resolve(&address.address))
        {
            return choice;
        }
        if let Some(choice) = delivered_to.iter().find_map(|address| resolve(address)) {
            return choice;
        }
    }
    identities
        .iter()
        .find(|identity| identity.account == account.email && identity.is_default)
        .cloned()
}

/// Explicit insertion never removes or rewrites an existing user's signature.
/// New drafts call this once; reopened drafts retain their exact saved body.
pub fn insert_signature(draft: &mut Draft) {
    if let Some(identity) = &draft.identity
        && !identity.signature.is_empty()
    {
        draft.body = format!("\n\n-- \n{}\n{}", identity.signature, draft.body);
    }
}
