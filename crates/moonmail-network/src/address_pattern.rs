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
const DOMAIN_PROBES: [&str; 3] = [
    "unrelated-domain-a.invalid",
    "other-site.org",
    "xyz-987.test",
];
const SENTINEL_A: &str = "moonmail-probe@unrelated-domain-a.invalid";
const SENTINEL_B: &str = "moonmail-probe@other-site.org";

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
        let wildcard = is_wildcard_pattern(pattern);
        let regex = if wildcard {
            wildcard_to_regex(pattern).and_then(|expr| build_regex(&expr))
        } else {
            build_regex(&format!("^(?:{pattern})$"))
        }
        .ok_or(Error::Invalid(
            "Invalid address pattern; use a pattern like *@example.com or .*@example\\.com",
        ))?;
        let domain_ok = if wildcard {
            wildcard_restricts_domain(pattern)
        } else {
            regex_restricts_domains(pattern)
        };
        if !domain_ok || (regex.is_match(SENTINEL_A) && regex.is_match(SENTINEL_B)) {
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

fn domain_is_restricted(domain_anchored: &str) -> bool {
    let Some(regex) = build_regex(domain_anchored) else {
        return false;
    };
    DOMAIN_PROBES
        .iter()
        .filter(|domain| regex.is_match(domain))
        .count()
        < 2
}

fn wildcard_restricts_domain(pattern: &str) -> bool {
    let Some((local, domain)) = pattern.split_once('@') else {
        return false;
    };
    if local.is_empty() || domain.is_empty() || domain.contains('@') {
        return false;
    }
    wildcard_to_regex(domain).is_some_and(|expr| domain_is_restricted(&expr))
}

/// Verify that every alternation branch and every `@` site in a regex address
/// pattern restricts the domain rather than allowing arbitrary domains (e.g.
/// `support@.*`, `fabien@.+`, `a@pen\.so|b@.*`, or `^support(@pen\.so|.+)$`).
fn regex_restricts_domains(pattern: &str) -> bool {
    let inner = strip_outer_anchors_and_groups(pattern);
    let branches = split_top_level_branches(inner);
    if branches.len() > 1 {
        return branches
            .iter()
            .all(|branch| regex_restricts_domains(branch));
    }
    let Some(&branch) = branches.first() else {
        return false;
    };
    let at_sites = find_at_sites(branch);
    if at_sites.is_empty() {
        return false;
    }
    for (at, depth) in at_sites {
        if is_optional_quantifier(&branch[at + 1..]) {
            return false;
        }
        if depth > 0 && !enclosing_groups_require_at(branch, at) {
            return false;
        }
        let Some(domain_expr) = extract_domain_expr(branch, at) else {
            return false;
        };
        if domain_expr.is_empty() || !domain_is_restricted(&format!("^(?:{domain_expr})$")) {
            return false;
        }
    }
    true
}

/// Strip balanced outer `^`/`$` anchors and non-capturing/capturing wrapper groups.
fn strip_outer_anchors_and_groups(mut s: &str) -> &str {
    loop {
        let before = s;
        if let Some(rest) = s.strip_prefix('^') {
            s = rest;
        }
        if ends_with_unescaped(s, '$') {
            s = &s[..s.len() - 1];
        }
        if let Some(unwrapped) = unwrap_single_outer_group(s) {
            s = unwrapped;
        }
        if s == before {
            return s;
        }
    }
}

fn ends_with_unescaped(s: &str, ch: char) -> bool {
    if !s.ends_with(ch) {
        return false;
    }
    let backslashes = s[..s.len() - ch.len_utf8()]
        .bytes()
        .rev()
        .take_while(|&b| b == b'\\')
        .count();
    backslashes % 2 == 0
}

fn unwrap_single_outer_group(s: &str) -> Option<&str> {
    if !s.starts_with('(') || !ends_with_unescaped(s, ')') {
        return None;
    }
    let bytes = s.as_bytes();
    let mut depth = 0usize;
    let mut in_class = false;
    let mut escaped = false;
    for (i, &b) in bytes.iter().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        match b {
            b'\\' => escaped = true,
            b'[' if !in_class => in_class = true,
            b']' if in_class => in_class = false,
            b'(' if !in_class => depth += 1,
            b')' if !in_class => {
                depth = depth.checked_sub(1)?;
                if depth == 0 && i != bytes.len() - 1 {
                    return None;
                }
            },
            _ => {},
        }
    }
    if depth != 0 {
        return None;
    }
    let inner = &s[1..s.len() - 1];
    if let Some(rest) = inner.strip_prefix("?:") {
        Some(rest)
    } else if let Some(rest) = inner.strip_prefix("?i:") {
        Some(rest)
    } else if inner.starts_with('?') {
        None
    } else {
        Some(inner)
    }
}

fn split_top_level_branches(s: &str) -> Vec<&str> {
    let mut branches = Vec::new();
    let mut start = 0usize;
    let mut depth = 0usize;
    let mut in_class = false;
    let mut escaped = false;
    for (i, b) in s.bytes().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        match b {
            b'\\' => escaped = true,
            b'[' if !in_class => in_class = true,
            b']' if in_class => in_class = false,
            b'(' if !in_class => depth += 1,
            b')' if !in_class => depth = depth.saturating_sub(1),
            b'|' if !in_class && depth == 0 => {
                branches.push(&s[start..i]);
                start = i + 1;
            },
            _ => {},
        }
    }
    branches.push(&s[start..]);
    branches
}

/// Find every literal `@` outside `[...]` character classes along with its paren depth.
fn find_at_sites(s: &str) -> Vec<(usize, usize)> {
    let mut sites = Vec::new();
    let mut depth = 0usize;
    let mut in_class = false;
    let mut escaped = false;
    for (i, b) in s.bytes().enumerate() {
        if escaped {
            if b == b'@' && !in_class {
                sites.push((i, depth));
            }
            escaped = false;
            continue;
        }
        match b {
            b'\\' => escaped = true,
            b'[' if !in_class => in_class = true,
            b']' if in_class => in_class = false,
            b'(' if !in_class => depth += 1,
            b')' if !in_class => depth = depth.saturating_sub(1),
            b'@' if !in_class => sites.push((i, depth)),
            _ => {},
        }
    }
    sites
}

fn is_optional_quantifier(after: &str) -> bool {
    after.starts_with('?') || after.starts_with('*') || after.starts_with("{0")
}

/// When an `@` sits inside one or more groups, ensure none of those enclosing
/// groups is optional or has a sibling alternation branch that omits `@`
/// (unless another `@` appears outside the group).
fn enclosing_groups_require_at(s: &str, at: usize) -> bool {
    let mut stack = Vec::new();
    let mut in_class = false;
    let mut escaped = false;
    let mut enclosing = Vec::new();
    for (i, b) in s.bytes().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        match b {
            b'\\' => escaped = true,
            b'[' if !in_class => in_class = true,
            b']' if in_class => in_class = false,
            b'(' if !in_class => stack.push(i),
            b')' if !in_class => {
                if let Some(open) = stack.pop()
                    && open < at
                    && at < i
                {
                    enclosing.push((open, i));
                }
            },
            _ => {},
        }
    }
    for (open, close) in enclosing {
        if is_optional_quantifier(&s[close + 1..]) {
            return false;
        }
        let body = group_body(&s[open + 1..close]);
        let branches = split_top_level_branches(body);
        if branches.len() > 1
            && find_at_sites(&s[..open]).is_empty()
            && find_at_sites(&s[close + 1..]).is_empty()
            && branches.iter().any(|b| find_at_sites(b).is_empty())
        {
            return false;
        }
    }
    true
}

fn group_body(inner: &str) -> &str {
    if let Some(rest) = inner.strip_prefix("?:") {
        rest
    } else if let Some(rest) = inner.strip_prefix('?')
        && let Some((_, body)) = rest.split_once(':')
    {
        body
    } else {
        inner
    }
}

/// Extract the domain sub-expression that follows `@` at `at`, concatenating
/// any outer suffix after enclosing groups (e.g. `(foo@|bar@)pen\.so` -> `pen\.so`).
fn extract_domain_expr(s: &str, at: usize) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = String::new();
    let mut i = at + 1;
    let mut depth = 0usize;
    let mut in_class = false;
    let mut escaped = false;
    while i < bytes.len() {
        let b = bytes[i];
        if escaped {
            let ch = s[i..].chars().next()?;
            out.push(ch);
            escaped = false;
            i += ch.len_utf8();
            continue;
        }
        match b {
            b'\\' => {
                out.push('\\');
                escaped = true;
                i += 1;
            },
            b'[' if !in_class => {
                in_class = true;
                out.push('[');
                i += 1;
            },
            b']' if in_class => {
                in_class = false;
                out.push(']');
                i += 1;
            },
            b'(' if !in_class => {
                depth += 1;
                out.push('(');
                i += 1;
            },
            b')' if !in_class => {
                if depth > 0 {
                    depth -= 1;
                    out.push(')');
                    i += 1;
                } else {
                    // Exited an enclosing group that contained `@`; continue collecting
                    // the shared suffix outside the group.
                    if is_optional_quantifier(&s[i + 1..]) {
                        return None;
                    }
                    i += 1;
                }
            },
            b'|' if !in_class && depth == 0 => {
                // End of this branch inside an enclosing group: skip sibling branches
                // until the matching `)` so we can still collect any shared outer suffix.
                i += 1;
                let mut skip_depth = 0usize;
                let mut skip_class = false;
                let mut skip_escaped = false;
                let mut found_close = false;
                while i < bytes.len() {
                    let sb = bytes[i];
                    if skip_escaped {
                        skip_escaped = false;
                        i += 1;
                        continue;
                    }
                    match sb {
                        b'\\' => skip_escaped = true,
                        b'[' if !skip_class => skip_class = true,
                        b']' if skip_class => skip_class = false,
                        b'(' if !skip_class => skip_depth += 1,
                        b')' if !skip_class => {
                            if skip_depth == 0 {
                                if is_optional_quantifier(&s[i + 1..]) {
                                    return None;
                                }
                                i += 1;
                                found_close = true;
                                break;
                            }
                            skip_depth -= 1;
                        },
                        _ => {},
                    }
                    i += 1;
                }
                if !found_close {
                    break;
                }
            },
            _ => {
                let ch = s[i..].chars().next()?;
                out.push(ch);
                i += ch.len_utf8();
            },
        }
    }
    if in_class || escaped || depth != 0 {
        return None;
    }
    Some(out)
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

        let shared_domain = AddressPattern::compile(r"(fabien@|work@)pen\.so")?
            .ok_or(Error::Invalid("expected shared-domain pattern"))?;
        assert!(shared_domain.matches("fabien@pen.so"));
        assert!(shared_domain.matches("work@pen.so"));
        assert!(!shared_domain.matches("other@pen.so"));

        let multi_branch = AddressPattern::compile(r"fabien@pen\.so|work@example\.org")?
            .ok_or(Error::Invalid("expected multi-branch pattern"))?;
        assert!(multi_branch.matches("fabien@pen.so"));
        assert!(multi_branch.matches("work@example.org"));
        assert!(!multi_branch.matches("work@pen.so"));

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
            "[^@]+",
            ".*@.*",
            "*@*",
            ".+@.+",
            // Fixed local part with unrestricted domain:
            "support@.*",
            "^support@.*$",
            "support@.+",
            "support@*",
            "support@*.*",
            "support@[a-z0-9.-]+",
            "support@[^a]+",
            r"support@\S+",
            r"support\@.*",
            r"support@(pen\.so|.*)",
            r"(support@.*)",
            r"fabien@pen\.so|support@.*",
            r"fabien@pen\.so|.*",
            r"^support(@pen\.so|.+)$",
            r"support@?pen\.so",
            r"support(@pen\.so)?",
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
