//! Account-level address pattern matching (MailMate-style catch-all aliases).
//!
//! Accepts either a regular expression anchored to the full email address
//! (e.g. `.*@pen\.so`, `user\+.*@example\.com`, `.*@(pen\.so|example\.org)`)
//! or a simple `*` wildcard pattern (e.g. `*@pen.so`, `*@pen\.so`,
//! `user+*@example.com`). Patterns are matched ASCII case-insensitively and
//! compiled with bounded memory in guaranteed linear time.

use {
    crate::{Error, Result, validate_address},
    regex::{Regex, RegexBuilder},
};

const MAX_PATTERN_CHARS: usize = 256;
const REGEX_SIZE_LIMIT: usize = 64 * 1024;
const SENTINEL_A: &str = "moonmail-probe@unrelated-domain-a.invalid";
const SENTINEL_B: &str = "moonmail-probe@unrelated-domain-b.example";

/// A compiled account address pattern.
#[derive(Clone, Debug)]
pub struct AddressPattern {
    regex: Regex,
}

impl AddressPattern {
    /// Compile an account's address pattern. Returns `Ok(None)` when empty.
    pub fn compile(pattern: &str) -> Result<Option<Self>> {
        if pattern.is_empty() {
            return Ok(None);
        }
        if pattern.chars().count() > MAX_PATTERN_CHARS || pattern.chars().any(char::is_control) {
            return Err(Error::Invalid(
                "Address pattern is at most 256 characters on one line",
            ));
        }
        if !pattern.contains('@') {
            return Err(Error::Invalid(
                "Address pattern must include @ and a domain, such as *@example.com or .*@example\\.com",
            ));
        }
        let regex = compile_anchored(pattern).ok_or(Error::Invalid(
            "Invalid address pattern; use a pattern like *@example.com or .*@example\\.com",
        ))?;
        if regex.is_match(SENTINEL_A) && regex.is_match(SENTINEL_B) {
            return Err(Error::Invalid(
                "Address pattern must restrict the domain, such as *@example.com or .*@example\\.com",
            ));
        }
        Ok(Some(Self { regex }))
    }

    /// True when `address` is a valid bare email address matching this pattern.
    pub fn matches(&self, address: &str) -> bool {
        validate_address(address).is_ok() && self.regex.is_match(address)
    }
}

pub fn validate(pattern: &str) -> Result<()> {
    let _ = AddressPattern::compile(pattern)?;
    Ok(())
}

fn build_regex(anchored: &str) -> Option<Regex> {
    RegexBuilder::new(anchored)
        .case_insensitive(true)
        .size_limit(REGEX_SIZE_LIMIT)
        .dfa_size_limit(REGEX_SIZE_LIMIT)
        .build()
        .ok()
}

fn compile_anchored(pattern: &str) -> Option<Regex> {
    // Simple `*` wildcard syntax (e.g. `*@pen.so`, `*@pen\.so`, `user+*@pen.so`,
    // `user-*@pen.so`, `*@*.pen.so`) without regex operators or `.*`.
    if is_wildcard_pattern(pattern) {
        let wildcard = wildcard_to_regex(pattern)?;
        return build_regex(&wildcard);
    }
    // Otherwise compile as a MailMate-style full-address regular expression.
    build_regex(&format!("^(?:{pattern})$"))
}

fn is_wildcard_pattern(pattern: &str) -> bool {
    if !pattern.contains('*') {
        return false;
    }
    let mut chars = pattern.chars();
    let mut prev = None;
    while let Some(ch) = chars.next() {
        match ch {
            '\\' => {
                let Some(next) = chars.next() else {
                    return false;
                };
                if next.is_ascii_alphabetic() {
                    return false;
                }
                prev = None;
            },
            '*' => {
                if prev == Some('.') {
                    return false;
                }
                prev = Some(ch);
            },
            '[' | ']' | '(' | ')' | '{' | '}' | '|' | '^' | '$' | '?' => return false,
            other => prev = Some(other),
        }
    }
    true
}

fn wildcard_to_regex(pattern: &str) -> Option<String> {
    let mut out = String::with_capacity(pattern.len() * 2 + 8);
    out.push_str("^(?:");
    let mut chars = pattern.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' => {
                let next = chars.next()?;
                out.push_str(&regex::escape(&next.to_string()));
            },
            '*' => out.push_str("[^@]*"),
            other => out.push_str(&regex::escape(&other.to_string())),
        }
    }
    out.push_str(")$");
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supports_regex_and_wildcard_patterns() -> Result<()> {
        for raw in [r".*@pen\.so", r"*@pen\.so", "*@pen.so", r"^.+@pen\.so$"] {
            let pattern =
                AddressPattern::compile(raw)?.ok_or(Error::Invalid("expected compiled pattern"))?;
            assert!(pattern.matches("fabien@pen.so"), "{raw}");
            assert!(pattern.matches("github@pen.so"), "{raw}");
            assert!(pattern.matches("GitHub+alerts@PEN.SO"), "{raw}");
            assert!(!pattern.matches("github@penXso"), "{raw}");
            assert!(!pattern.matches("github@other.org"), "{raw}");
            assert!(!pattern.matches("not-an-address"), "{raw}");
            assert!(!pattern.matches("github@pen.so\r\nBcc: x@y.z"), "{raw}");
        }

        let alternation = AddressPattern::compile(r".*@(pen\.so|example\.org)")?
            .ok_or(Error::Invalid("expected alternation pattern"))?;
        assert!(alternation.matches("a@pen.so"));
        assert!(alternation.matches("b@example.org"));
        assert!(!alternation.matches("c@other.net"));

        let plus_wildcard = AddressPattern::compile("fabien+*@pen.so")?
            .ok_or(Error::Invalid("expected plus wildcard pattern"))?;
        assert!(plus_wildcard.matches("fabien+news@pen.so"));
        assert!(!plus_wildcard.matches("other@pen.so"));

        let dash_wildcard = AddressPattern::compile("fabien-*@pen.so")?
            .ok_or(Error::Invalid("expected dash wildcard pattern"))?;
        assert!(dash_wildcard.matches("fabien-github@pen.so"));
        assert!(!dash_wildcard.matches("fabie@pen.so"));

        let plus_regex = AddressPattern::compile(r"fabien\+.*@pen\.so")?
            .ok_or(Error::Invalid("expected plus regex pattern"))?;
        assert!(plus_regex.matches("fabien+news@pen.so"));
        assert!(!plus_regex.matches("fabien+news@penXso"));

        let subdomain = AddressPattern::compile("*@*.pen.so")?
            .ok_or(Error::Invalid("expected subdomain wildcard"))?;
        assert!(subdomain.matches("a@mail.pen.so"));
        assert!(!subdomain.matches("a@pen.so"));

        assert!(AddressPattern::compile("")?.is_none());
        Ok(())
    }

    #[test]
    fn rejects_invalid_or_unrestricted_patterns() {
        for bad in [
            "no-at-sign",
            ".*@.*",
            "*@*",
            ".+@.+",
            "(*@pen.so",
            "[unclosed@pen.so",
            "line\nbreak@pen.so",
            &format!("{}@pen.so", "a".repeat(260)),
        ] {
            assert!(
                AddressPattern::compile(bad).is_err(),
                "pattern should fail: {bad}"
            );
        }
    }
}
