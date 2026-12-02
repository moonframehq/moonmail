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
    for (start, end, depth) in at_sites {
        if is_optional_quantifier(&branch[end..]) {
            return false;
        }
        if depth > 0 && !enclosing_groups_require_at(branch, start, end) {
            return false;
        }
        let Some(domain_expr) = extract_domain_expr(branch, end) else {
            return false;
        };
        if domain_expr.is_empty() {
            return false;
        }
        let flags = active_flags_at(branch, start);
        if !domain_is_restricted(&format!("^(?:{flags}{domain_expr})$")) {
            return false;
        }
    }
    true
}

/// Collect inline flag directives (`(?x)`, `(?-i)`) and enclosing flag-group
/// headers (`(?x:...)`) that are active at byte index `target`.
fn active_flags_at(s: &str, target: usize) -> String {
    let bytes = s.as_bytes();
    let mut scopes: Vec<String> = vec![String::new()];
    let mut i = 0usize;
    let mut class_depth = 0usize;
    let mut escaped = false;
    while i < target && i < bytes.len() {
        let b = bytes[i];
        if escaped {
            escaped = false;
            i += 1;
            continue;
        }
        if b == b'\\' {
            escaped = true;
            i += 1;
            continue;
        }
        if class_depth > 0 {
            if b == b'[' {
                class_depth += 1;
            } else if b == b']' {
                class_depth -= 1;
            }
            i += 1;
            continue;
        }
        match b {
            b'[' => {
                class_depth = 1;
                i = advance_class_open(bytes, i);
            },
            b'(' if bytes.get(i + 1) == Some(&b'?') => {
                let rest = &s[i + 2..target.min(s.len())];
                let end = rest.find([')', ':']);
                if let Some(pos) = end {
                    let body = &rest[..pos];
                    let valid_flags = !body.is_empty()
                        && body
                            .bytes()
                            .all(|c| matches!(c, b'i' | b'm' | b's' | b'U' | b'x' | b'R' | b'-'));
                    if valid_flags && rest.as_bytes()[pos] == b')' {
                        if let Some(current) = scopes.last_mut() {
                            current.push_str(&format!("(?{body})"));
                        }
                        i += pos + 3;
                        continue;
                    }
                    if valid_flags && rest.as_bytes()[pos] == b':' {
                        scopes.push(format!("(?{body})"));
                        i += pos + 3;
                        continue;
                    }
                }
                scopes.push(String::new());
                i += 1;
            },
            b'(' => {
                scopes.push(String::new());
                i += 1;
            },
            b')' => {
                if scopes.len() > 1 {
                    scopes.pop();
                }
                i += 1;
            },
            _ => i += 1,
        }
    }
    scopes.concat()
}

/// Advance past `[` (plus optional `^` and literal leading `]`) when entering a character class.
fn advance_class_open(bytes: &[u8], open: usize) -> usize {
    let mut i = open + 1;
    if bytes.get(i) == Some(&b'^') {
        i += 1;
    }
    if bytes.get(i) == Some(&b']') {
        i += 1;
    }
    i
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
    let mut class_depth = 0usize;
    let mut escaped = false;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if escaped {
            escaped = false;
            i += 1;
            continue;
        }
        if b == b'\\' {
            escaped = true;
            i += 1;
            continue;
        }
        if class_depth > 0 {
            if b == b'[' {
                class_depth += 1;
            } else if b == b']' {
                class_depth -= 1;
            }
            i += 1;
            continue;
        }
        match b {
            b'[' => {
                class_depth = 1;
                i = advance_class_open(bytes, i);
            },
            b'(' => {
                depth += 1;
                i += 1;
            },
            b')' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 && i != bytes.len() - 1 {
                    return None;
                }
                i += 1;
            },
            _ => i += 1,
        }
    }
    if depth != 0 {
        return None;
    }
    let inner = &s[1..s.len() - 1];
    if let Some(rest) = inner.strip_prefix("?:") {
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
    let mut class_depth = 0usize;
    let mut escaped = false;
    let bytes = s.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if escaped {
            escaped = false;
            i += 1;
            continue;
        }
        if b == b'\\' {
            escaped = true;
            i += 1;
            continue;
        }
        if class_depth > 0 {
            if b == b'[' {
                class_depth += 1;
            } else if b == b']' {
                class_depth -= 1;
            }
            i += 1;
            continue;
        }
        match b {
            b'[' => {
                class_depth = 1;
                i = advance_class_open(bytes, i);
            },
            b'(' => {
                depth += 1;
                i += 1;
            },
            b')' => {
                depth = depth.saturating_sub(1);
                i += 1;
            },
            b'|' if depth == 0 => {
                branches.push(&s[start..i]);
                start = i + 1;
                i += 1;
            },
            _ => i += 1,
        }
    }
    branches.push(&s[start..]);
    branches
}

/// Find every literal `@` separator (`@`, `\@`, `[@]`, `[\@]`) outside general
/// character classes, returning `(start, end, paren_depth)`.
fn find_at_sites(s: &str) -> Vec<(usize, usize, usize)> {
    let mut sites = Vec::new();
    let mut depth = 0usize;
    let mut class_depth = 0usize;
    let mut escaped = false;
    let bytes = s.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if escaped {
            if b == b'@' && class_depth == 0 {
                sites.push((i - 1, i + 1, depth));
            }
            escaped = false;
            i += 1;
            continue;
        }
        if b == b'\\' {
            escaped = true;
            i += 1;
            continue;
        }
        if class_depth > 0 {
            if b == b'[' {
                class_depth += 1;
            } else if b == b']' {
                class_depth -= 1;
            }
            i += 1;
            continue;
        }
        match b {
            b'[' => {
                if bytes[i..].starts_with(b"[@]") {
                    sites.push((i, i + 3, depth));
                    i += 3;
                } else if bytes[i..].starts_with(b"[\\@]") {
                    sites.push((i, i + 4, depth));
                    i += 4;
                } else {
                    class_depth = 1;
                    i = advance_class_open(bytes, i);
                }
            },
            b'(' => {
                depth += 1;
                i += 1;
            },
            b')' => {
                depth = depth.saturating_sub(1);
                i += 1;
            },
            b'@' => {
                sites.push((i, i + 1, depth));
                i += 1;
            },
            _ => i += 1,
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
fn enclosing_groups_require_at(s: &str, start: usize, end: usize) -> bool {
    let mut stack = Vec::new();
    let mut class_depth = 0usize;
    let mut escaped = false;
    let mut enclosing = Vec::new();
    let bytes = s.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if escaped {
            escaped = false;
            i += 1;
            continue;
        }
        if b == b'\\' {
            escaped = true;
            i += 1;
            continue;
        }
        if class_depth > 0 {
            if b == b'[' {
                class_depth += 1;
            } else if b == b']' {
                class_depth -= 1;
            }
            i += 1;
            continue;
        }
        match b {
            b'[' => {
                class_depth = 1;
                i = advance_class_open(bytes, i);
            },
            b'(' => {
                stack.push(i);
                i += 1;
            },
            b')' => {
                if let Some(open) = stack.pop()
                    && open < start
                    && end <= i
                {
                    enclosing.push((open, i));
                }
                i += 1;
            },
            _ => i += 1,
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

/// Extract the domain sub-expression that follows an `@` separator ending at
/// `after_at`, concatenating any outer suffix after enclosing groups
/// (e.g. `(foo@|bar@)pen\.so` -> `pen\.so`).
fn extract_domain_expr(s: &str, after_at: usize) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = String::new();
    let mut i = after_at;
    let mut depth = 0usize;
    let mut class_depth = 0usize;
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
        if b == b'\\' {
            out.push('\\');
            escaped = true;
            i += 1;
            continue;
        }
        if class_depth > 0 {
            if b == b'[' {
                class_depth += 1;
                out.push('[');
                i += 1;
            } else if b == b']' {
                class_depth -= 1;
                out.push(']');
                i += 1;
            } else {
                let ch = s[i..].chars().next()?;
                out.push(ch);
                i += ch.len_utf8();
            }
            continue;
        }
        match b {
            b'[' => {
                class_depth = 1;
                let next = advance_class_open(bytes, i);
                out.push_str(&s[i..next]);
                i = next;
            },
            b'(' => {
                depth += 1;
                out.push('(');
                i += 1;
            },
            b')' => {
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
            b'|' if depth == 0 => {
                // End of this branch inside an enclosing group: skip sibling branches
                // until the matching `)` so we can still collect any shared outer suffix.
                i += 1;
                let mut skip_depth = 0usize;
                let mut skip_class = 0usize;
                let mut skip_escaped = false;
                let mut found_close = false;
                while i < bytes.len() {
                    let sb = bytes[i];
                    if skip_escaped {
                        skip_escaped = false;
                        i += 1;
                        continue;
                    }
                    if sb == b'\\' {
                        skip_escaped = true;
                        i += 1;
                        continue;
                    }
                    if skip_class > 0 {
                        if sb == b'[' {
                            skip_class += 1;
                        } else if sb == b']' {
                            skip_class -= 1;
                        }
                        i += 1;
                        continue;
                    }
                    match sb {
                        b'[' => {
                            skip_class = 1;
                            i = advance_class_open(bytes, i);
                        },
                        b'(' => {
                            skip_depth += 1;
                            i += 1;
                        },
                        b')' => {
                            if skip_depth == 0 {
                                if is_optional_quantifier(&s[i + 1..]) {
                                    return None;
                                }
                                i += 1;
                                found_close = true;
                                break;
                            }
                            skip_depth -= 1;
                            i += 1;
                        },
                        _ => i += 1,
                    }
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
    if class_depth != 0 || escaped || depth != 0 {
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
        for raw in [
            r".*@pen\.so",
            r"*@pen\.so",
            "*@pen.so",
            r"^.+@pen\.so$",
            r".*[\@]pen\.so",
            r".*[@]pen\.so",
            r".*\@pen\.so",
            r"(?-i:.*@pen\.so)",
            r"(?x:.* @ pen\.so)",
        ] {
            let pattern =
                AddressPattern::compile(raw)?.ok_or(Error::Invalid("expected compiled pattern"))?;
            assert!(pattern.matches("fabien@pen.so"), "{raw}");
            assert!(pattern.matches("github@pen.so"), "{raw}");
            if !raw.contains("?-i") {
                assert!(pattern.matches("GitHub+alerts@PEN.SO"), "{raw}");
            }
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
            "[^]@]+",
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
            "support[@].*",
            r"support[\@].*",
            r"(?x)support@ . *",
            r"(?x:support@ . *)",
            r"support@(pen\.so|.*)",
            r"(support@.*)",
            r"fabien@pen\.so|support@.*",
            r"fabien@pen\.so|.*",
            r"^support(@pen\.so|.+)$",
            r"support@?pen\.so",
            r"support[@]?pen\.so",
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
