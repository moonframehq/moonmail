//! RFC 5322 / RFC 8601 / RFC 8617 message authentication, routing gate, and
//! sender-identity analysis. Operates strictly on the immutable root header
//! block without decoding message bodies or making network/DNS requests.

use {
    crate::AttachmentError,
    mailparse::{MailAddr, MailHeader},
    moonmail_core::{
        HopChip, HopTransport, MailboxAddress, MessageSafety, RawSafetyHeader, RouteHop,
        SafetyCheck, SafetyGroup, SafetyPill, SafetyVerdict,
    },
};

const MAX_RAW_HEADERS: usize = 24;
const MAX_HOPS: usize = 32;

/// Multi-tenant hosting and private public-suffix domains where separate
/// subdomains are independently controlled by unrelated parties.
const PRIVATE_MULTI_TENANT_SUFFIXES: &[&str] = &[
    "github.io",
    "gitlab.io",
    "pages.dev",
    "workers.dev",
    "r2.dev",
    "vercel.app",
    "netlify.app",
    "web.app",
    "firebaseapp.com",
    "appspot.com",
    "herokuapp.com",
    "fly.dev",
    "onrender.com",
    "railway.app",
    "azurewebsites.net",
    "cloudapp.net",
    "cloudfront.net",
    "amazonaws.com",
    "googleapis.com",
    "blogspot.com",
    "wordpress.com",
    "substack.com",
    "notion.site",
    "myshopify.com",
    "squarespace.com",
    "wixsite.com",
    "webflow.io",
    "surge.sh",
    "ngrok.io",
    "ngrok-free.app",
    "trycloudflare.com",
    "deno.dev",
    "glitch.me",
    "replit.dev",
    "repl.co",
    "pythonanywhere.com",
    "fastly.net",
    "akamaized.net",
    "edgekey.net",
    "eu.org",
    "uk.com",
    "us.com",
    "de.com",
    "co.com",
    "ru.com",
    "za.com",
    "ddns.net",
    "duckdns.org",
    "hopto.org",
    "zapto.org",
    "no-ip.org",
    "sytes.net",
    "b-cdn.net",
    "zendesk.com",
    "force.com",
    "mailgun.org",
    "sendgrid.net",
    "amazonses.com",
    "postmarkapp.com",
    "sparkpostmail.com",
    "mandrillapp.com",
];

const THREE_LABEL_SUFFIXES: &[&str] = &["s3.amazonaws.com", "storage.googleapis.com"];

/// Inspect a message's root headers with no trusted receiving server domains.
/// Any `Authentication-Results` header is treated as unverified so sender-
/// supplied headers on imported mail never appear verified.
pub fn inspect_safety(raw: &[u8]) -> Result<MessageSafety, AttachmentError> {
    inspect_safety_with_trust(raw, &[])
}

/// Inspect a message's root headers for DMARC, DKIM, SPF, ARC, BIMI,
/// hop-by-hop routing & TLS encryption, receiving gate boundary, and header
/// identity consistency.
///
/// Only `Authentication-Results` (and `Received-SPF`) headers placed above the
/// first untrusted external `Received` hop by a server matching
/// `trusted_auth_domains` are treated as authoritative.
pub fn inspect_safety_with_trust(
    raw: &[u8],
    trusted_auth_domains: &[String],
) -> Result<MessageSafety, AttachmentError> {
    let (headers, _) = mailparse::parse_headers(raw)?;

    let from_addrs = last_addresses(&headers, "From");
    let reply_to_addrs = last_addresses(&headers, "Reply-To");
    let return_path =
        first_header_value(&headers, "Return-Path").and_then(|v| extract_bracket_or_email(&v));
    let list_id = first_header_value(&headers, "List-Id");
    let sender_header = last_addresses(&headers, "Sender");

    let primary_from = from_addrs.first();
    let from_domain = primary_from
        .and_then(|addr| email_domain(&addr.address))
        .map(str::to_ascii_lowercase);

    // 1. Walk headers top-to-bottom to separate trusted receiving-boundary
    //    auth headers from anything added below an untrusted hop or by a server
    //    not in `trusted_auth_domains`.
    let mut trusted_auth: Option<(usize, AuthResultsHeader)> = None;
    let mut untrusted_auth_indices = Vec::new();
    let mut untrusted_auth_claim: Option<String> = None;
    let mut trusted_received_spf: Option<SpfFallback> = None;
    let mut seen_untrusted_hop = false;
    let mut auth_idx = 0usize;

    for header in &headers {
        let key = header.get_key_ref();
        if key.eq_ignore_ascii_case("Received") {
            let val = header.get_value();
            let parsed_hop = parse_single_received(&val);
            let by_trusted = parsed_hop
                .by_host
                .as_deref()
                .is_some_and(|by| host_matches_trusted(by, trusted_auth_domains));
            if !by_trusted && !parsed_hop.is_local {
                seen_untrusted_hop = true;
            }
        } else if key.eq_ignore_ascii_case("Authentication-Results") {
            let idx = auth_idx;
            auth_idx += 1;
            let val = header.get_value();
            let parsed = parse_auth_results(&val);
            let is_trusted_server = !seen_untrusted_hop
                && parsed
                    .authserv_id
                    .as_deref()
                    .is_some_and(|aid| host_matches_trusted(aid, trusted_auth_domains));
            if is_trusted_server && trusted_auth.is_none() {
                trusted_auth = Some((idx, parsed));
            } else {
                if untrusted_auth_claim.is_none() {
                    untrusted_auth_claim = parsed.authserv_id.clone();
                }
                untrusted_auth_indices.push(idx);
            }
        } else if key.eq_ignore_ascii_case("Received-SPF")
            && !seen_untrusted_hop
            && !trusted_auth_domains.is_empty()
            && trusted_received_spf.is_none()
        {
            let val = header.get_value();
            let verifier_matches = first_paren_content(&val)
                .and_then(|c| c.split(':').next())
                .map(str::trim)
                .filter(|v| !v.is_empty() && v.contains('.'))
                .is_none_or(|v| host_matches_trusted(v, trusted_auth_domains));
            if verifier_matches {
                trusted_received_spf = parse_received_spf(&val);
            }
        }
    }

    let primary_auth = trusted_auth.as_ref().map(|(_, auth)| auth);
    let authserv_id = primary_auth.and_then(|a| a.authserv_id.clone());

    // 2. Parse DKIM-Signature, ARC-Seal, BIMI headers.
    let dkim_sigs = collect_header_values(&headers, "DKIM-Signature");
    let arc_seals = collect_header_values(&headers, "ARC-Seal");
    let bimi_location = first_header_value(&headers, "BIMI-Location");

    // 3. Parse Received hop chain (bottom-to-top = delivery order).
    let received_headers = collect_header_values(&headers, "Received");
    let hops = parse_route_hops(
        &received_headers,
        authserv_id.as_deref(),
        trusted_auth_domains,
    );

    // 4. Determine DMARC / DKIM / SPF / ARC / BIMI checks strictly from the
    //    authoritative trusted Authentication-Results header.
    let mut checks = Vec::new();
    let dmarc_entry = primary_auth.and_then(|a| a.find_method("dmarc"));
    let dkim_entries: Vec<&AuthMethod> = primary_auth
        .map(|a| a.find_methods("dkim"))
        .unwrap_or_default();
    let spf_entry = primary_auth.and_then(|a| a.find_method("spf"));
    let arc_entry = primary_auth.and_then(|a| a.find_method("arc"));
    let bimi_entry = primary_auth.and_then(|a| a.find_method("bimi"));

    let arc_seal_top = arc_seals
        .iter()
        .filter_map(|v| parse_arc_seal(v))
        .max_by_key(|seal| seal.instance);

    // Only a trusted receiving server's `arc=pass` counts as a verified ARC pass.
    // Raw `ARC-Seal` headers from senders/relays are never trusted on their own.
    let arc_verified_pass = arc_entry.is_some_and(|e| e.result == "pass");

    let dkim_aligned_pass = dkim_entries.iter().any(|m| {
        m.result == "pass"
            && m.prop("header.d").is_some_and(|d| {
                from_domain
                    .as_deref()
                    .is_some_and(|f| domains_aligned(f, d))
            })
    });

    let spf_result = spf_entry
        .map(|e| e.result.as_str())
        .or_else(|| trusted_received_spf.as_ref().map(|f| f.result.as_str()));
    let spf_mailfrom = spf_entry
        .and_then(|e| e.prop("smtp.mailfrom"))
        .or_else(|| {
            trusted_received_spf
                .as_ref()
                .and_then(|f| f.mailfrom.as_deref())
        })
        .or(return_path.as_deref());
    let spf_aligned_pass = spf_result == Some("pass")
        && spf_mailfrom.and_then(email_domain).is_some_and(|m| {
            from_domain
                .as_deref()
                .is_some_and(|f| domains_aligned(f, m))
        });

    let dmarc_passed =
        dmarc_entry.is_some_and(|e| matches!(e.result.as_str(), "pass" | "bestguesspass"));
    let dmarc_failed = dmarc_entry.is_some_and(|e| e.result == "fail");

    // DMARC check
    checks.push(build_dmarc_check(
        dmarc_entry,
        from_domain.as_deref(),
        dkim_aligned_pass,
        spf_aligned_pass,
        untrusted_auth_claim.as_deref(),
        !received_headers.is_empty(),
    ));

    // DKIM check (evaluates all DKIM results, preferring aligned passing sigs)
    checks.push(build_dkim_check(
        &dkim_entries,
        &dkim_sigs,
        from_domain.as_deref(),
    ));

    // SPF check: only a trusted receiving-server ARC pass or aligned DMARC+DKIM
    // pass may downgrade a forwarding SPF failure; List-Id or raw ARC-Seal alone
    // never weakens a failed check.
    let trusted_forward_salvage = arc_verified_pass || (dmarc_passed && dkim_aligned_pass);
    checks.push(build_spf_check(
        spf_entry,
        trusted_received_spf.as_ref(),
        return_path.as_deref(),
        from_domain.as_deref(),
        trusted_forward_salvage,
    ));

    // ARC check
    if arc_entry.is_some() || arc_seal_top.is_some() || primary_auth.is_some() {
        checks.push(build_arc_check(arc_entry, arc_seal_top.as_ref()));
    }

    // BIMI check (only trusted receiving server result can pass)
    if bimi_entry.is_some() || bimi_location.is_some() {
        checks.push(build_bimi_check(bimi_entry, bimi_location.as_deref()));
    }

    // 5. Identity & spoofing checks.
    checks.push(build_identity_check(
        primary_from,
        &reply_to_addrs,
        return_path.as_deref(),
        list_id.as_deref(),
        sender_header.first(),
        dmarc_failed,
    ));

    if let Some(spoof_check) = build_lookalike_check(primary_from, &reply_to_addrs) {
        checks.push(spoof_check);
    }

    // 6. Build Raw Headers list highlighted by trust status.
    let raw_headers = build_raw_headers(&headers, &untrusted_auth_indices, &hops);

    // 7. Synthesize route summary, pills, and overall verdict.
    let (route_verdict, route_summary) =
        summarize_route(&hops, authserv_id.as_deref(), arc_verified_pass);
    let mut safety = MessageSafety {
        verdict: SafetyVerdict::Neutral,
        badge: String::new(),
        title: String::new(),
        summary: String::new(),
        route_verdict,
        route_summary,
        pills: Vec::new(),
        checks,
        hops,
        raw_headers,
    };
    recompute_summary(&mut safety, authserv_id.as_deref(), false);
    Ok(safety)
}

/// Recompute the top-level verdict, badge, title, summary, and pill strip
/// after optional app-level enrichments (S/MIME / OpenPGP, deceptive links,
/// blocked remote images) have been appended to `safety.checks`.
///
/// When `pending_crypto` is `true`, a completed `Pass` verdict is withheld
/// until end-to-end signature verification finishes.
pub fn recompute_summary(
    safety: &mut MessageSafety,
    receiving_gate: Option<&str>,
    pending_crypto: bool,
) {
    let mut pills = Vec::new();
    for id in ["dmarc", "dkim", "spf", "arc"] {
        if let Some(check) = safety.checks.iter().find(|c| c.id == id) {
            if id == "arc" && check.status == SafetyVerdict::Neutral {
                continue;
            }
            let short = match id {
                "dmarc" => format!("DMARC {}", short_status(check.status, &check.tag)),
                "dkim" => format!("DKIM {}", short_status(check.status, &check.tag)),
                "spf" => format!("SPF {}", short_status(check.status, &check.tag)),
                "arc" => format!("ARC {}", short_status(check.status, &check.tag)),
                _ => check.tag.clone(),
            };
            pills.push(SafetyPill {
                label: short,
                status: check.status,
            });
        }
    }

    if !safety.hops.is_empty() {
        let transport_pill = if safety
            .hops
            .iter()
            .any(|h| h.transport == HopTransport::Plaintext)
        {
            SafetyPill {
                label: "Plaintext Hop".into(),
                status: SafetyVerdict::Fail,
            }
        } else if safety
            .hops
            .iter()
            .any(|h| h.transport == HopTransport::TlsLegacy)
        {
            SafetyPill {
                label: "Legacy TLS".into(),
                status: SafetyVerdict::Fail,
            }
        } else if safety
            .hops
            .iter()
            .any(|h| h.transport == HopTransport::Tls12)
        {
            SafetyPill {
                label: "TLS 1.2 Hop".into(),
                status: SafetyVerdict::Warn,
            }
        } else if safety
            .hops
            .iter()
            .any(|h| h.transport == HopTransport::Tls13)
        {
            SafetyPill {
                label: "TLS 1.3".into(),
                status: SafetyVerdict::Pass,
            }
        } else if safety
            .hops
            .iter()
            .any(|h| h.transport == HopTransport::EncryptedUnknown)
        {
            SafetyPill {
                label: "TLS Encrypted".into(),
                status: SafetyVerdict::Pass,
            }
        } else {
            SafetyPill {
                label: "Local Route".into(),
                status: SafetyVerdict::Neutral,
            }
        };
        pills.push(transport_pill);
    }

    if let Some(crypto) = safety.checks.iter().find(|c| c.id == "crypto")
        && (crypto.status != SafetyVerdict::Neutral || pending_crypto)
    {
        pills.push(SafetyPill {
            label: crypto.tag.clone(),
            status: crypto.status,
        });
    }

    if let Some(links) = safety.checks.iter().find(|c| c.id == "content")
        && links.status == SafetyVerdict::Fail
    {
        pills.push(SafetyPill {
            label: "Deceptive Link".into(),
            status: SafetyVerdict::Fail,
        });
    }

    safety.pills = pills;

    let any_fail = safety
        .checks
        .iter()
        .any(|c| c.status == SafetyVerdict::Fail)
        || safety.route_verdict == SafetyVerdict::Fail;
    let any_warn = safety
        .checks
        .iter()
        .any(|c| c.status == SafetyVerdict::Warn)
        || safety.route_verdict == SafetyVerdict::Warn;
    let dmarc_pass = safety
        .checks
        .iter()
        .any(|c| c.id == "dmarc" && c.status == SafetyVerdict::Pass);
    let any_auth_pass = safety.checks.iter().any(|c| {
        matches!(c.id.as_str(), "dmarc" | "dkim" | "spf" | "crypto")
            && c.status == SafetyVerdict::Pass
    });
    let arc_pass = safety
        .checks
        .iter()
        .any(|c| c.id == "arc" && c.status == SafetyVerdict::Pass);

    let gate = receiving_gate
        .or_else(|| {
            safety
                .hops
                .iter()
                .find(|h| h.boundary)
                .map(|h| h.host.as_str())
        })
        .unwrap_or("your receiving gate");

    if any_fail {
        safety.verdict = SafetyVerdict::Fail;
        let dmarc_failed = safety
            .checks
            .iter()
            .any(|c| c.id == "dmarc" && c.status == SafetyVerdict::Fail);
        let plaintext = safety
            .hops
            .iter()
            .any(|h| h.transport == HopTransport::Plaintext);
        let spoof_link = safety
            .checks
            .iter()
            .any(|c| c.id == "content" && c.status == SafetyVerdict::Fail);
        let crypto_fail = safety
            .checks
            .iter()
            .any(|c| c.id == "crypto" && c.status == SafetyVerdict::Fail);

        safety.badge = if dmarc_failed {
            "Unsafe · DMARC Failed".into()
        } else if crypto_fail {
            "Unsafe · Invalid Signature".into()
        } else if spoof_link {
            "Unsafe · Deceptive Link".into()
        } else if plaintext {
            "Unsafe · Plaintext Hop".into()
        } else {
            "Unsafe · Checks Failed".into()
        };
        safety.title = "Do Not Trust — Security Checks Failed".into();
        let mut reasons = Vec::new();
        if dmarc_failed {
            reasons.push("DMARC failed");
        }
        if plaintext {
            reasons.push("message crossed an unencrypted SMTP hop");
        }
        if spoof_link {
            reasons.push("deceptive mismatched links were found");
        }
        if crypto_fail {
            reasons.push("end-to-end signature failed verification");
        }
        if reasons.is_empty() {
            reasons.push("one or more authentication or identity checks failed");
        }
        safety.summary = format!(
            "High risk: {}. Inspect checks and routing gates before trusting or replying.",
            reasons.join(", ")
        );
    } else if pending_crypto {
        safety.verdict = SafetyVerdict::Neutral;
        safety.badge = "Checking signature…".into();
        safety.title = "Verifying Message Safety…".into();
        safety.summary = "Waiting for end-to-end S/MIME or OpenPGP signature verification to complete before finalizing the verdict.".into();
    } else if any_warn {
        safety.verdict = SafetyVerdict::Warn;
        if arc_pass && dmarc_pass {
            safety.badge = "Caution · Forwarded".into();
            safety.title = "Delivered via Relay with Caution".into();
            safety.summary = format!(
                "DMARC passed at {gate} via DKIM/ARC alignment, though forwarding or transport checks raised minor cautions."
            );
        } else if dmarc_pass {
            safety.badge = "Caution · Review Checks".into();
            safety.title = "Authenticated with Cautions".into();
            safety.summary = format!(
                "DMARC passed at {gate}, but one or more identity, relay, scan, or transport checks need review."
            );
        } else {
            safety.badge = "Caution · Partial Auth".into();
            safety.title = "Partially Verified Delivery".into();
            safety.summary = "Some authentication or routing signals are incomplete or softfailed. Review the checks and route below.".into();
        }
    } else if dmarc_pass || any_auth_pass {
        safety.verdict = SafetyVerdict::Pass;
        safety.badge = if dmarc_pass {
            "Verified · DMARC".into()
        } else {
            "Verified".into()
        };
        safety.title = if safety.route_verdict == SafetyVerdict::Pass {
            "Authenticated & Encrypted".into()
        } else {
            "Authenticated Sender".into()
        };
        safety.summary = format!(
            "Verified by {gate}. Sender authentication aligned cleanly with no spoofing or transport risks detected."
        );
    } else {
        safety.verdict = SafetyVerdict::Neutral;
        safety.badge = "Unverified".into();
        safety.title = "No Verified Authentication Headers".into();
        safety.summary = "No trusted receiving server verified DMARC, DKIM, or SPF for this message (typical for local copies, drafts, or imported mail).".into();
    }
}

fn short_status(status: SafetyVerdict, tag: &str) -> &'static str {
    let lower = tag.to_ascii_lowercase();
    if lower.contains("softfail") {
        return "Softfail";
    }
    if lower.contains("unverified") {
        return "Unverified";
    }
    match status {
        SafetyVerdict::Pass => "Pass",
        SafetyVerdict::Warn => "Caution",
        SafetyVerdict::Fail => "Fail",
        SafetyVerdict::Neutral => "None",
    }
}

// ---------------------------------------------------------------------------
// Authentication-Results (RFC 8601) parsing
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct AuthMethod {
    method: String,
    result: String,
    comment: Option<String>,
    props: Vec<(String, String)>,
    raw: String,
}

impl AuthMethod {
    fn prop(&self, key: &str) -> Option<&str> {
        self.props
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v.as_str())
    }

    fn policy(&self, key: &str) -> Option<String> {
        let comment = self.comment.as_deref()?;
        for token in comment.split(|c: char| c.is_whitespace() || c == ';') {
            if let Some((k, v)) = token.split_once('=')
                && k.eq_ignore_ascii_case(key)
            {
                return Some(v.trim_matches(|c: char| c == ')' || c == '(').to_string());
            }
        }
        None
    }
}

#[derive(Clone, Debug)]
struct AuthResultsHeader {
    authserv_id: Option<String>,
    methods: Vec<AuthMethod>,
}

impl AuthResultsHeader {
    fn find_method(&self, name: &str) -> Option<&AuthMethod> {
        self.methods
            .iter()
            .find(|m| m.method.eq_ignore_ascii_case(name))
    }

    fn find_methods(&self, name: &str) -> Vec<&AuthMethod> {
        self.methods
            .iter()
            .filter(|m| m.method.eq_ignore_ascii_case(name))
            .collect()
    }
}

fn parse_auth_results(value: &str) -> AuthResultsHeader {
    let parts = split_outside_parens(value, ';');
    let mut authserv_id = None;
    let mut methods = Vec::new();

    for (index, raw_part) in parts.into_iter().enumerate() {
        let part = raw_part.trim();
        if part.is_empty() {
            continue;
        }
        if index == 0 && !part.contains('=') {
            let host = strip_parens(part)
                .split_whitespace()
                .next()
                .unwrap_or_default()
                .trim()
                .to_string();
            if !host.is_empty() {
                authserv_id = Some(host);
            }
            continue;
        }
        if let Some(method) = parse_auth_method(part) {
            methods.push(method);
        }
    }

    AuthResultsHeader {
        authserv_id,
        methods,
    }
}

fn parse_auth_method(clause: &str) -> Option<AuthMethod> {
    let comment = first_paren_content(clause).map(str::to_string);
    let cleaned = strip_parens(clause);
    let mut tokens = cleaned.split_whitespace();
    let first = tokens.next()?;
    let (method, result) = first.split_once('=')?;
    let method = method.trim().to_ascii_lowercase();
    let result = result.trim().trim_matches('"').to_ascii_lowercase();
    if method.is_empty() || result.is_empty() {
        return None;
    }

    let mut props = Vec::new();
    for token in tokens {
        if let Some((k, v)) = token.split_once('=') {
            let v = v.trim_matches(|c: char| c == '"' || c == '<' || c == '>');
            props.push((k.trim().to_ascii_lowercase(), v.to_string()));
        }
    }

    Some(AuthMethod {
        method,
        result,
        comment,
        props,
        raw: clause.trim().to_string(),
    })
}

struct SpfFallback {
    result: String,
    client_ip: Option<String>,
    mailfrom: Option<String>,
    raw: String,
}

fn parse_received_spf(value: &str) -> Option<SpfFallback> {
    let trimmed = value.trim();
    let result = trimmed
        .split(|c: char| c.is_whitespace() || c == '(')
        .next()?
        .to_ascii_lowercase();
    if !matches!(
        result.as_str(),
        "pass" | "fail" | "softfail" | "neutral" | "none" | "temperror" | "permerror"
    ) {
        return None;
    }
    let cleaned = strip_parens(trimmed);
    let mut client_ip = None;
    let mut mailfrom = None;
    for part in cleaned.split([';', ' ']) {
        if let Some((k, v)) = part.trim().split_once('=') {
            let v = v.trim_matches(|c: char| c == '"' || c == '<' || c == '>');
            if k.eq_ignore_ascii_case("client-ip") {
                client_ip = Some(v.to_string());
            } else if k.eq_ignore_ascii_case("envelope-from")
                || k.eq_ignore_ascii_case("smtp.mailfrom")
            {
                mailfrom = Some(v.to_string());
            }
        }
    }
    Some(SpfFallback {
        result,
        client_ip,
        mailfrom,
        raw: trimmed.to_string(),
    })
}

struct ArcSealInfo {
    instance: u32,
    cv: String,
    domain: Option<String>,
    raw: String,
}

fn parse_arc_seal(value: &str) -> Option<ArcSealInfo> {
    let mut instance = None;
    let mut cv = None;
    let mut domain = None;
    for part in value.split(';') {
        if let Some((k, v)) = part.trim().split_once('=') {
            let k = k.trim();
            let v = v.trim();
            if k.eq_ignore_ascii_case("i") {
                instance = v.parse::<u32>().ok();
            } else if k.eq_ignore_ascii_case("cv") {
                cv = Some(v.to_ascii_lowercase());
            } else if k.eq_ignore_ascii_case("d") {
                domain = Some(v.to_string());
            }
        }
    }
    Some(ArcSealInfo {
        instance: instance?,
        cv: cv.unwrap_or_else(|| "none".into()),
        domain,
        raw: value.trim().to_string(),
    })
}

fn parse_dkim_tag(sig: &str, key: &str) -> Option<String> {
    for part in sig.split(';') {
        if let Some((k, v)) = part.trim().split_once('=')
            && k.trim().eq_ignore_ascii_case(key)
        {
            return Some(v.trim().to_string());
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Check builders
// ---------------------------------------------------------------------------

fn build_dmarc_check(
    entry: Option<&AuthMethod>,
    from_domain: Option<&str>,
    dkim_aligned_pass: bool,
    spf_aligned_pass: bool,
    untrusted_authserv: Option<&str>,
    has_received: bool,
) -> SafetyCheck {
    let domain = from_domain.unwrap_or("sender domain");
    match entry {
        Some(m) => {
            let policy = m.policy("p");
            let tag = match &policy {
                Some(p) => format!("{} · p={p}", m.result),
                None => m.result.clone(),
            };
            let (status, detail) = match m.result.as_str() {
                "pass" | "bestguesspass" => {
                    let policy_note = match policy.as_deref() {
                        Some("reject") => "Domain enforces strict p=reject against spoofing.",
                        Some("quarantine") => "Domain enforces p=quarantine for unaligned mail.",
                        Some("none") => "Domain publishes a monitoring-only policy (p=none).",
                        _ => "Receiving gate recorded a passing DMARC result.",
                    };
                    let via = if dkim_aligned_pass && spf_aligned_pass {
                        "aligned with both SPF and DKIM"
                    } else if dkim_aligned_pass {
                        "aligned via DKIM"
                    } else if spf_aligned_pass {
                        "aligned via SPF"
                    } else {
                        "passed receiving-gate DMARC verification"
                    };
                    (
                        SafetyVerdict::Pass,
                        format!("Header From ({domain}) {via}. {policy_note}"),
                    )
                },
                "fail" => (
                    SafetyVerdict::Fail,
                    format!(
                        "Header From claims {domain}, but neither SPF nor DKIM passed with domain alignment. High spoofing likelihood."
                    ),
                ),
                "none" => (
                    SafetyVerdict::Warn,
                    format!(
                        "{domain} has no DMARC policy record; receiving gate could not enforce domain alignment."
                    ),
                ),
                other => (
                    SafetyVerdict::Warn,
                    format!("DMARC returned '{other}' for {domain}."),
                ),
            };
            SafetyCheck {
                id: "dmarc".into(),
                group: SafetyGroup::AuthAndPolicy,
                name: "DMARC Alignment & Policy".into(),
                status,
                tag,
                detail,
                evidence: m.raw.clone(),
            }
        },
        None => {
            if let Some(untrusted) = untrusted_authserv {
                return SafetyCheck {
                    id: "dmarc".into(),
                    group: SafetyGroup::AuthAndPolicy,
                    name: "DMARC Alignment & Policy".into(),
                    status: SafetyVerdict::Neutral,
                    tag: "unverified".into(),
                    detail: format!(
                        "Authentication-Results header came from an unverified server ({untrusted}) and was not trusted as your receiving gate."
                    ),
                    evidence: format!("Untrusted authserv-id: {untrusted}"),
                };
            }
            SafetyCheck {
                id: "dmarc".into(),
                group: SafetyGroup::AuthAndPolicy,
                name: "DMARC Alignment & Policy".into(),
                status: if has_received {
                    SafetyVerdict::Warn
                } else {
                    SafetyVerdict::Neutral
                },
                tag: "not recorded".into(),
                detail: if has_received {
                    "No Authentication-Results DMARC verdict was stamped by a trusted receiving mail server.".into()
                } else {
                    "No DMARC header present on this local message.".into()
                },
                evidence: "No trusted dmarc= clause in Authentication-Results".into(),
            }
        },
    }
}

fn build_dkim_check(
    entries: &[&AuthMethod],
    sigs: &[String],
    from_domain: Option<&str>,
) -> SafetyCheck {
    let sig_d = sigs.first().and_then(|s| parse_dkim_tag(s, "d"));
    let sig_s = sigs.first().and_then(|s| parse_dkim_tag(s, "s"));

    if entries.is_empty() {
        return if let Some(first_sig) = sigs.first() {
            let d = sig_d.unwrap_or_else(|| "unknown".into());
            SafetyCheck {
                id: "dkim".into(),
                group: SafetyGroup::AuthAndPolicy,
                name: "DKIM Cryptographic Signature".into(),
                status: SafetyVerdict::Neutral,
                tag: format!("present · d={d}"),
                detail: format!(
                    "DKIM-Signature header present for {d}, but no trusted receiving server verified it."
                ),
                evidence: truncate(first_sig, 240),
            }
        } else {
            SafetyCheck {
                id: "dkim".into(),
                group: SafetyGroup::AuthAndPolicy,
                name: "DKIM Cryptographic Signature".into(),
                status: SafetyVerdict::Neutral,
                tag: "none".into(),
                detail: "No DKIM-Signature header found on this message.".into(),
                evidence: "No trusted dkim= result or DKIM-Signature present".into(),
            }
        };
    }

    let is_aligned = |m: &AuthMethod| -> bool {
        m.prop("header.d")
            .is_some_and(|d| from_domain.is_some_and(|f| domains_aligned(f, d)))
    };

    // Prefer an aligned passing DKIM signature, then any passing DKIM
    // signature, before falling back to a failed/other result.
    let chosen = entries
        .iter()
        .copied()
        .find(|m| m.result == "pass" && is_aligned(m))
        .or_else(|| entries.iter().copied().find(|m| m.result == "pass"))
        .unwrap_or(entries[0]);

    let other_failed_count = entries
        .iter()
        .copied()
        .filter(|m| m.result == "fail" && !std::ptr::eq(*m, chosen))
        .count();

    let signing_domain = chosen
        .prop("header.d")
        .map(str::to_string)
        .or(sig_d)
        .unwrap_or_default();
    let selector = chosen.prop("header.s").map(str::to_string).or(sig_s);
    let aligned = from_domain
        .is_some_and(|from| !signing_domain.is_empty() && domains_aligned(from, &signing_domain));
    let tag = if !signing_domain.is_empty() {
        format!("{} · d={signing_domain}", chosen.result)
    } else {
        chosen.result.clone()
    };

    let (status, detail) = match chosen.result.as_str() {
        "pass" => {
            let sel = selector
                .map(|s| format!(" (selector {s})"))
                .unwrap_or_default();
            let align_note = if aligned {
                "Aligned with header From."
            } else if !signing_domain.is_empty() {
                "Signed by a third-party domain (unaligned with header From)."
            } else {
                "Body and signed headers verified unchanged."
            };
            let extra_fail = if other_failed_count > 0 {
                format!(
                    " ({other_failed_count} additional DKIM {} failed.)",
                    if other_failed_count == 1 {
                        "signature"
                    } else {
                        "signatures"
                    }
                )
            } else {
                String::new()
            };
            (
                if aligned || signing_domain.is_empty() {
                    SafetyVerdict::Pass
                } else {
                    SafetyVerdict::Warn
                },
                format!(
                    "Valid DKIM signature by {}{sel}. {align_note}{extra_fail}",
                    if signing_domain.is_empty() {
                        "sender"
                    } else {
                        &signing_domain
                    }
                ),
            )
        },
        "fail" => (
            SafetyVerdict::Fail,
            format!(
                "DKIM signature failed verification{}. Message headers or body may have been altered in transit.",
                chosen
                    .comment
                    .as_deref()
                    .map(|c| format!(" ({c})"))
                    .unwrap_or_default()
            ),
        ),
        "none" => (
            SafetyVerdict::Warn,
            "Message was not DKIM-signed by the sending server.".into(),
        ),
        other => (
            SafetyVerdict::Warn,
            format!("DKIM verification returned '{other}'."),
        ),
    };

    let evidence = entries
        .iter()
        .map(|m| m.raw.as_str())
        .collect::<Vec<_>>()
        .join(" ; ");

    SafetyCheck {
        id: "dkim".into(),
        group: SafetyGroup::AuthAndPolicy,
        name: "DKIM Cryptographic Signature".into(),
        status,
        tag,
        detail,
        evidence,
    }
}

fn build_spf_check(
    entry: Option<&AuthMethod>,
    fallback: Option<&SpfFallback>,
    return_path: Option<&str>,
    from_domain: Option<&str>,
    trusted_forward_salvage: bool,
) -> SafetyCheck {
    let result = entry
        .map(|m| m.result.as_str())
        .or_else(|| fallback.map(|f| f.result.as_str()));
    let mailfrom = entry
        .and_then(|m| m.prop("smtp.mailfrom"))
        .or_else(|| fallback.and_then(|f| f.mailfrom.as_deref()))
        .or(return_path);
    let client_ip = entry
        .and_then(|m| m.prop("client-ip"))
        .or_else(|| fallback.and_then(|f| f.client_ip.as_deref()));
    let evidence = entry
        .map(|m| m.raw.clone())
        .or_else(|| fallback.map(|f| f.raw.clone()))
        .unwrap_or_else(|| "No trusted spf= or Received-SPF header present".into());

    match result {
        Some(res) => {
            let tag = match client_ip {
                Some(ip) => format!("{res} · {ip}"),
                None => res.to_string(),
            };
            let (status, detail) = match res {
                "pass" => {
                    let ip_note = client_ip
                        .map(|ip| format!("Sending IP {ip}"))
                        .unwrap_or_else(|| "The sending server".into());
                    let mf_domain = mailfrom.and_then(email_domain);
                    let align_note = match (from_domain, mf_domain) {
                        (Some(f), Some(m)) if !domains_aligned(f, m) => {
                            format!(" Authorized for envelope domain {m} (differs from From: {f}).")
                        },
                        _ => " Authorized by sender domain's SPF policy.".into(),
                    };
                    (
                        SafetyVerdict::Pass,
                        format!("{ip_note} passed SPF.{align_note}"),
                    )
                },
                "softfail" => (
                    SafetyVerdict::Warn,
                    if trusted_forward_salvage {
                        "SPF softfailed because a forwarding relay sent the message, while trusted DKIM or ARC verification passed.".into()
                    } else {
                        "Sending host is not listed in the sender domain's SPF policy (~all softfail).".into()
                    },
                ),
                "fail" => {
                    if trusted_forward_salvage {
                        (
                            SafetyVerdict::Warn,
                            "SPF failed at the forwarding relay IP, but your receiving gate verified DKIM or ARC authenticity.".into(),
                        )
                    } else {
                        (
                            SafetyVerdict::Fail,
                            format!(
                                "Sending host{} is NOT authorized to send mail for this domain.",
                                client_ip.map(|ip| format!(" ({ip})")).unwrap_or_default()
                            ),
                        )
                    }
                },
                "neutral" | "none" => (
                    SafetyVerdict::Warn,
                    format!(
                        "SPF returned '{res}'; the sending domain does not restrict sending IPs."
                    ),
                ),
                other => (
                    SafetyVerdict::Warn,
                    format!("SPF check returned '{other}'."),
                ),
            };
            SafetyCheck {
                id: "spf".into(),
                group: SafetyGroup::AuthAndPolicy,
                name: "SPF Authorized Sending Host".into(),
                status,
                tag,
                detail,
                evidence,
            }
        },
        None => SafetyCheck {
            id: "spf".into(),
            group: SafetyGroup::AuthAndPolicy,
            name: "SPF Authorized Sending Host".into(),
            status: SafetyVerdict::Neutral,
            tag: "not recorded".into(),
            detail: "No trusted SPF verification result was recorded in the message headers."
                .into(),
            evidence,
        },
    }
}

fn build_arc_check(entry: Option<&AuthMethod>, seal: Option<&ArcSealInfo>) -> SafetyCheck {
    let inst = seal.map(|s| s.instance);
    let domain = seal.and_then(|s| s.domain.as_deref());

    match entry {
        Some(m) => match m.result.as_str() {
            "pass" => {
                let tag = match inst {
                    Some(i) => format!("pass · i={i}"),
                    None => "pass".into(),
                };
                let relay = domain
                    .map(|d| format!("{d} "))
                    .unwrap_or_else(|| "An intermediate relay ".into());
                SafetyCheck {
                    id: "arc".into(),
                    group: SafetyGroup::AuthAndPolicy,
                    name: "ARC Forwarding Chain".into(),
                    status: SafetyVerdict::Pass,
                    tag,
                    detail: format!(
                        "{relay}sealed the pre-forward authentication chain and your receiving gate verified arc=pass."
                    ),
                    evidence: m.raw.clone(),
                }
            },
            "fail" => SafetyCheck {
                id: "arc".into(),
                group: SafetyGroup::AuthAndPolicy,
                name: "ARC Forwarding Chain".into(),
                status: SafetyVerdict::Fail,
                tag: "fail · broken chain".into(),
                detail: "ARC seal chain failed cryptographic validation at your receiving gate."
                    .into(),
                evidence: m.raw.clone(),
            },
            _ => SafetyCheck {
                id: "arc".into(),
                group: SafetyGroup::AuthAndPolicy,
                name: "ARC Forwarding Chain".into(),
                status: SafetyVerdict::Neutral,
                tag: "none · direct".into(),
                detail: "Delivered directly without intermediate ARC-sealing relays.".into(),
                evidence: m.raw.clone(),
            },
        },
        None => {
            if let Some(s) = seal {
                SafetyCheck {
                    id: "arc".into(),
                    group: SafetyGroup::AuthAndPolicy,
                    name: "ARC Forwarding Chain".into(),
                    status: SafetyVerdict::Neutral,
                    tag: format!("unverified · i={}", s.instance),
                    detail: format!(
                        "ARC-Seal header (cv={}) is present, but no trusted receiving server validated the chain.",
                        s.cv
                    ),
                    evidence: truncate(&s.raw, 240),
                }
            } else {
                SafetyCheck {
                    id: "arc".into(),
                    group: SafetyGroup::AuthAndPolicy,
                    name: "ARC Forwarding Chain".into(),
                    status: SafetyVerdict::Neutral,
                    tag: "none · direct".into(),
                    detail: "Delivered directly without intermediate ARC-sealing relays.".into(),
                    evidence: "No ARC-Seal headers present (direct delivery)".into(),
                }
            }
        },
    }
}

fn build_bimi_check(entry: Option<&AuthMethod>, location: Option<&str>) -> SafetyCheck {
    match entry {
        Some(m) => {
            let status = match m.result.as_str() {
                "pass" => SafetyVerdict::Pass,
                "fail" => SafetyVerdict::Fail,
                _ => SafetyVerdict::Neutral,
            };
            let detail = match m.result.as_str() {
                "pass" => {
                    "Verified Brand Indicator / Mark Certificate (BIMI) passed at your receiving gate."
                        .into()
                },
                "fail" => "BIMI brand indicator verification failed.".into(),
                other => format!("BIMI check returned '{other}'."),
            };
            SafetyCheck {
                id: "bimi".into(),
                group: SafetyGroup::AuthAndPolicy,
                name: "BIMI Verified Brand Certificate".into(),
                status,
                tag: m.result.clone(),
                detail,
                evidence: m.raw.clone(),
            }
        },
        None => SafetyCheck {
            id: "bimi".into(),
            group: SafetyGroup::AuthAndPolicy,
            name: "BIMI Verified Brand Certificate".into(),
            status: SafetyVerdict::Neutral,
            tag: "unverified".into(),
            detail: "BIMI-Location header present, but not verified by a trusted receiving server."
                .into(),
            evidence: location
                .map(|l| format!("BIMI-Location: {l}"))
                .unwrap_or_default(),
        },
    }
}

fn build_identity_check(
    from: Option<&MailboxAddress>,
    reply_to: &[MailboxAddress],
    return_path: Option<&str>,
    list_id: Option<&str>,
    sender: Option<&MailboxAddress>,
    dmarc_failed: bool,
) -> SafetyCheck {
    let from_addr = from.map(|a| a.address.as_str()).unwrap_or_default();
    let from_dom = email_domain(from_addr);
    let rp_dom = return_path.and_then(email_domain);
    let rt_addr = reply_to.first().map(|a| a.address.as_str());
    let rt_dom = rt_addr.and_then(email_domain);

    let rp_differs = matches!((from_dom, rp_dom), (Some(f), Some(r)) if !domains_aligned(f, r));
    let rt_differs = matches!((from_dom, rt_dom), (Some(f), Some(r)) if !domains_aligned(f, r));

    let mut ev_parts = Vec::new();
    if !from_addr.is_empty() {
        ev_parts.push(format!("From: {from_addr}"));
    }
    if let Some(rp) = return_path {
        ev_parts.push(format!("Return-Path: <{rp}>"));
    }
    if let Some(rt) = rt_addr {
        ev_parts.push(format!("Reply-To: {rt}"));
    }
    if let Some(lid) = list_id {
        ev_parts.push(format!("List-Id: {}", lid.trim()));
    }
    if let Some(s) = sender {
        ev_parts.push(format!("Sender: {}", s.address));
    }
    let evidence = if ev_parts.is_empty() {
        "No address headers found".into()
    } else {
        ev_parts.join(" | ")
    };

    if rt_differs && list_id.is_none() {
        let rt_display = rt_addr.unwrap_or("another address");
        let status = if dmarc_failed {
            SafetyVerdict::Fail
        } else {
            SafetyVerdict::Warn
        };
        return SafetyCheck {
            id: "identity".into(),
            group: SafetyGroup::IdentityAndContent,
            name: "Header Identity & Reply-To".into(),
            status,
            tag: "Reply-To mismatch".into(),
            detail: format!(
                "From is {from_addr}, but replies silently go to {rt_display} on a different domain."
            ),
            evidence,
        };
    }

    if rp_differs {
        let rp_display = return_path.unwrap_or("different domain");
        if list_id.is_some() || sender.is_some() {
            return SafetyCheck {
                id: "identity".into(),
                group: SafetyGroup::IdentityAndContent,
                name: "Header Identity Consistency".into(),
                status: SafetyVerdict::Warn,
                tag: "relay/list bounce".into(),
                detail: format!(
                    "Envelope Return-Path ({rp_display}) belongs to a mailing list or relay rather than {from_addr}."
                ),
                evidence,
            };
        }
        return SafetyCheck {
            id: "identity".into(),
            group: SafetyGroup::IdentityAndContent,
            name: "Header Identity Consistency".into(),
            status: if dmarc_failed {
                SafetyVerdict::Fail
            } else {
                SafetyVerdict::Warn
            },
            tag: "Return-Path differs".into(),
            detail: format!(
                "Envelope Return-Path ({rp_display}) is on a different domain than From ({from_addr})."
            ),
            evidence,
        };
    }

    SafetyCheck {
        id: "identity".into(),
        group: SafetyGroup::IdentityAndContent,
        name: "Header Identity Consistency".into(),
        status: if from_dom.is_some() {
            SafetyVerdict::Pass
        } else {
            SafetyVerdict::Neutral
        },
        tag: if from_dom.is_some() {
            "aligned".into()
        } else {
            "none".into()
        },
        detail: if from_dom.is_some() {
            "From, Return-Path, and Reply-To domains are consistent with no hidden redirect.".into()
        } else {
            "No sender address to compare.".into()
        },
        evidence,
    }
}

fn build_lookalike_check(
    from: Option<&MailboxAddress>,
    reply_to: &[MailboxAddress],
) -> Option<SafetyCheck> {
    let from = from?;
    let from_dom = email_domain(&from.address).unwrap_or_default();

    let punycode = from_dom.to_ascii_lowercase().contains("xn--")
        || reply_to.iter().any(|a| {
            email_domain(&a.address).is_some_and(|d| d.to_ascii_lowercase().contains("xn--"))
        });
    if punycode {
        return Some(SafetyCheck {
            id: "lookalike".into(),
            group: SafetyGroup::IdentityAndContent,
            name: "Lookalike & Punycode Check".into(),
            status: SafetyVerdict::Fail,
            tag: "xn-- IDN domain".into(),
            detail: "Sender or Reply-To uses an encoded internationalized (punycode xn--) domain, a common lookalike spoofing technique.".into(),
            evidence: format!("From: {}", from.address),
        });
    }

    if let Some(display) = from.name.as_deref()
        && let Some(embedded) = find_embedded_email(display)
        && let Some(embedded_dom) = email_domain(embedded)
        && !from_dom.is_empty()
        && !domains_aligned(from_dom, embedded_dom)
    {
        return Some(SafetyCheck {
            id: "lookalike".into(),
            group: SafetyGroup::IdentityAndContent,
            name: "Display Name Spoofing Check".into(),
            status: SafetyVerdict::Fail,
            tag: "impersonated address".into(),
            detail: format!(
                "Display name pretends to be {embedded}, while the real sending address is {}.",
                from.address
            ),
            evidence: format!("Display name: \"{display}\" <{}>", from.address),
        });
    }

    None
}

// ---------------------------------------------------------------------------
// Received hop chain parsing (delivery order: Origin -> Receiving Gate)
// ---------------------------------------------------------------------------

struct RawHop {
    from_helo: Option<String>,
    from_rdns: Option<String>,
    from_ip: Option<String>,
    by_host: Option<String>,
    protocol: Option<String>,
    transport: HopTransport,
    tls_label: Option<String>,
    timestamp_text: Option<String>,
    timestamp_unix: Option<i64>,
    is_local: bool,
}

fn parse_route_hops(
    received_top_down: &[String],
    authserv_id: Option<&str>,
    trusted_auth_domains: &[String],
) -> Vec<RouteHop> {
    let raw_hops: Vec<RawHop> = received_top_down
        .iter()
        .take(MAX_HOPS)
        .rev()
        .map(|raw| parse_single_received(raw))
        .collect();

    if raw_hops.is_empty() {
        return Vec::new();
    }

    let boundary_idx = authserv_id
        .and_then(|aid| {
            let aid_reg = registrable_domain(aid);
            raw_hops.iter().rposition(|h| {
                h.by_host.as_deref().is_some_and(|by| {
                    by.eq_ignore_ascii_case(aid)
                        || (!aid_reg.is_empty() && registrable_domain(by) == aid_reg)
                })
            })
        })
        .or_else(|| {
            if trusted_auth_domains.is_empty() {
                None
            } else {
                raw_hops.iter().rposition(|h| {
                    h.by_host
                        .as_deref()
                        .is_some_and(|by| host_matches_trusted(by, trusted_auth_domains))
                })
            }
        });

    let total = raw_hops.len();
    let mut hops = Vec::with_capacity(total);
    let mut prev_ts: Option<i64> = None;

    for (idx, hop) in raw_hops.into_iter().enumerate() {
        let step = idx + 1;
        let boundary = boundary_idx == Some(idx);

        let delta = match (prev_ts, hop.timestamp_unix) {
            (None, Some(_)) => Some("origin".into()),
            (Some(prev), Some(curr)) => Some(format_delta(curr - prev)),
            _ => None,
        };
        if hop.timestamp_unix.is_some() {
            prev_ts = hop.timestamp_unix;
        }

        let rdns_match = evaluate_rdns_match(
            hop.from_helo.as_deref(),
            hop.from_rdns.as_deref(),
            hop.is_local,
        );

        let mut chips = Vec::new();
        let mut status = SafetyVerdict::Pass;

        match hop.transport {
            HopTransport::Tls13 => chips.push(HopChip {
                label: hop
                    .tls_label
                    .clone()
                    .unwrap_or_else(|| "ESMTPS · TLSv1.3".into()),
                status: SafetyVerdict::Pass,
            }),
            HopTransport::Tls12 => {
                chips.push(HopChip {
                    label: hop
                        .tls_label
                        .clone()
                        .unwrap_or_else(|| "ESMTPS · TLSv1.2".into()),
                    status: SafetyVerdict::Warn,
                });
                if status < SafetyVerdict::Warn {
                    status = SafetyVerdict::Warn;
                }
            },
            HopTransport::TlsLegacy => {
                chips.push(HopChip {
                    label: hop
                        .tls_label
                        .clone()
                        .unwrap_or_else(|| "Legacy TLS (unsafe)".into()),
                    status: SafetyVerdict::Fail,
                });
                status = SafetyVerdict::Fail;
            },
            HopTransport::EncryptedUnknown => chips.push(HopChip {
                label: hop
                    .tls_label
                    .clone()
                    .unwrap_or_else(|| "ESMTPS · Encrypted".into()),
                status: SafetyVerdict::Pass,
            }),
            HopTransport::Plaintext => {
                chips.push(HopChip {
                    label: "Plain SMTP (NO TLS)".into(),
                    status: SafetyVerdict::Fail,
                });
                status = SafetyVerdict::Fail;
            },
            HopTransport::Local => chips.push(HopChip {
                label: hop
                    .protocol
                    .clone()
                    .unwrap_or_else(|| "Local / Internal".into()),
                status: SafetyVerdict::Neutral,
            }),
        }

        match rdns_match {
            Some(true) => chips.push(HopChip {
                label: "rDNS ✓ match".into(),
                status: SafetyVerdict::Pass,
            }),
            Some(false) => {
                let helo_chip = hop
                    .from_helo
                    .as_deref()
                    .map(|h| format!("HELO mismatch ({h})"))
                    .unwrap_or_else(|| "rDNS ✕ unverified".into());
                chips.push(HopChip {
                    label: helo_chip,
                    status: if hop.transport == HopTransport::Plaintext {
                        SafetyVerdict::Fail
                    } else {
                        SafetyVerdict::Warn
                    },
                });
                if hop.transport == HopTransport::Plaintext {
                    status = SafetyVerdict::Fail;
                } else if status < SafetyVerdict::Warn {
                    status = SafetyVerdict::Warn;
                }
            },
            None => {},
        }

        if boundary && authserv_id.is_some() {
            chips.push(HopChip {
                label: "Stamped Auth-Results".into(),
                status: SafetyVerdict::Pass,
            });
        }

        let role = if boundary {
            "Receiving Gate · Auth Boundary".into()
        } else if idx == 0 {
            "Origin Sender MTA".into()
        } else if hop.is_local && idx == total - 1 {
            "Internal Mailbox Delivery".into()
        } else {
            "Transit Relay".into()
        };

        // Keep receiver (`host`) and sender (`from_host` + `ip`) strictly
        // separate so a card never pairs one server's name with another's IP.
        let host = hop
            .by_host
            .clone()
            .unwrap_or_else(|| "Unknown receiving server".into());
        let from_host = hop.from_rdns.clone().or_else(|| hop.from_helo.clone());

        let from_desc = from_host.as_deref().unwrap_or("upstream host");

        let note = match hop.transport {
            HopTransport::Plaintext => format!(
                "Received from {from_desc} over unencrypted SMTP without TLS — traffic could be read or modified in transit."
            ),
            HopTransport::TlsLegacy => {
                format!("Received from {from_desc} using deprecated TLS/SSL protocol.")
            },
            HopTransport::Tls13 => {
                if boundary {
                    format!(
                        "Receiving MX accepted mail from {from_desc} over TLS 1.3 and stamped authentication results."
                    )
                } else {
                    format!("Encrypted handoff from {from_desc} over TLS 1.3.")
                }
            },
            HopTransport::Tls12 => {
                format!("Encrypted handoff from {from_desc} over older TLS 1.2.")
            },
            HopTransport::EncryptedUnknown => format!(
                "Encrypted handoff from {from_desc} ({}).",
                hop.protocol.as_deref().unwrap_or("ESMTPS")
            ),
            HopTransport::Local => format!("Internal provider handoff from {from_desc}."),
        };

        hops.push(RouteHop {
            step,
            role,
            boundary,
            status,
            host,
            from_host,
            ip: hop.from_ip,
            claimed_helo: hop.from_helo,
            rdns_match,
            transport: hop.transport,
            tls_detail: hop.tls_label,
            timestamp: hop.timestamp_text,
            delta,
            chips,
            note,
        });
    }

    hops
}

fn parse_single_received(raw: &str) -> RawHop {
    let (body, ts_part) = match raw.rsplit_once(';') {
        Some((left, right)) => (left.trim(), Some(right.trim())),
        None => (raw.trim(), None),
    };

    let timestamp_text = ts_part.filter(|s| !s.is_empty()).map(str::to_string);
    let timestamp_unix = ts_part.and_then(|s| mailparse::dateparse(s).ok());

    let (from_helo, from_rdns, from_ip) = parse_received_from(body);
    let by_host = parse_received_by(body);
    let protocol = parse_received_with(body);
    let receiver_transport_section = extract_receiver_transport_section(body);

    let is_local = is_internal_hop(
        from_ip.as_deref(),
        from_helo.as_deref(),
        from_rdns.as_deref(),
        by_host.as_deref(),
        protocol.as_deref(),
    );

    let (transport, tls_label) =
        detect_hop_transport(&receiver_transport_section, protocol.as_deref(), is_local);

    RawHop {
        from_helo,
        from_rdns,
        from_ip,
        by_host,
        protocol,
        transport,
        tls_label,
        timestamp_text,
        timestamp_unix,
        is_local,
    }
}

/// Extract ONLY the receiver-generated transport metadata after `by <host>`
/// (narrowing to `with ...` when present after `by`), stopping before any
/// `for <...>` clause. Strictly excludes sender-controlled `from` HELO/rDNS
/// names so a sender cannot spoof TLS via its hostname.
fn extract_receiver_transport_section(body: &str) -> String {
    let lower = body.to_ascii_lowercase();
    let base = if let Some(by_pos) = find_keyword(&lower, "by") {
        let after_by = &body[by_pos + 2..].trim_start();
        // Skip the `by` hostname token itself so only receiver metadata remains.
        let host_end = after_by
            .find(|c: char| c.is_whitespace() || c == '(' || c == ';')
            .unwrap_or(after_by.len());
        let after_host = after_by[host_end..].trim_start();
        let after_host_lower = after_host.to_ascii_lowercase();
        if let Some(with_pos) = find_keyword(&after_host_lower, "with") {
            &after_host[with_pos..]
        } else {
            after_host
        }
    } else if let Some(with_pos) = find_keyword(&lower, "with") {
        &body[with_pos..]
    } else {
        return String::new();
    };
    let base_lower = base.to_ascii_lowercase();
    let end = find_keyword(&base_lower, "for").unwrap_or(base.len());
    base[..end].trim().to_string()
}

fn parse_received_from(body: &str) -> (Option<String>, Option<String>, Option<String>) {
    let lower = body.to_ascii_lowercase();
    let Some(start) = find_keyword(&lower, "from") else {
        return (None, None, None);
    };
    let rest = body[start + 4..].trim_start();
    let end = find_keyword(&rest.to_ascii_lowercase(), "by")
        .or_else(|| find_keyword(&rest.to_ascii_lowercase(), "with"))
        .unwrap_or(rest.len());
    let segment = rest[..end].trim();

    let helo = segment
        .split(|c: char| c.is_whitespace() || c == '(')
        .next()
        .filter(|s| !s.is_empty())
        .map(|s| s.trim_matches(|c: char| c == '[' || c == ']').to_string());

    let paren = first_paren_content(segment);
    let ip = paren
        .and_then(extract_bracket_ip)
        .or_else(|| extract_bracket_ip(segment));

    let rdns = paren.and_then(|p| {
        let before_bracket = p.split('[').next().unwrap_or(p).trim();
        let tok = before_bracket
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .trim_matches(|c: char| c == ',' || c == ';');
        if tok.is_empty() || tok.contains('=') {
            None
        } else {
            Some(tok.to_string())
        }
    });

    (helo, rdns, ip)
}

fn parse_received_by(body: &str) -> Option<String> {
    let lower = body.to_ascii_lowercase();
    let start = find_keyword(&lower, "by")?;
    let rest = body[start + 2..].trim_start();
    let host = rest
        .split(|c: char| c.is_whitespace() || c == '(' || c == ';')
        .next()?
        .trim();
    if host.is_empty() {
        None
    } else {
        Some(host.to_string())
    }
}

fn parse_received_with(body: &str) -> Option<String> {
    let lower = body.to_ascii_lowercase();
    let search_region = match find_keyword(&lower, "by") {
        Some(by_pos) => &body[by_pos..],
        None => body,
    };
    let region_lower = search_region.to_ascii_lowercase();
    let start = find_keyword(&region_lower, "with")?;
    let rest = search_region[start + 4..].trim_start();
    let proto = rest
        .split(|c: char| c.is_whitespace() || c == '(' || c == ';')
        .next()?
        .trim();
    if proto.is_empty() {
        None
    } else {
        Some(proto.to_string())
    }
}

fn format_tls_label(proto_upper: &str, tls_version: &str) -> String {
    let standard_proto = matches!(
        proto_upper,
        "ESMTPS"
            | "ESMTP"
            | "ESMTPSA"
            | "SMTPS"
            | "SMTP"
            | "UTF8SMTPS"
            | "UTF8SMTPSA"
            | "HTTPS"
            | "LMTPS"
            | "LMTP+TLS"
    );
    if standard_proto {
        format!("{proto_upper} · {tls_version}")
    } else {
        tls_version.to_string()
    }
}

fn detect_hop_transport(
    receiver_section: &str,
    protocol: Option<&str>,
    is_local: bool,
) -> (HopTransport, Option<String>) {
    let lower = receiver_section.to_ascii_lowercase();
    let proto_upper = protocol.unwrap_or_default().to_ascii_uppercase();

    // Read explicit TLS details from the receiver-only transport section first
    // so headers such as `with Microsoft SMTP Server (version=TLS1_2, ...)` or
    // `with ESMTP (version=TLS1_3, ...)` are recognized accurately while still
    // excluding sender-controlled hostnames.
    if lower.contains("tlsv1.3") || lower.contains("tls1_3") || lower.contains("tls 1.3") {
        return (
            HopTransport::Tls13,
            Some(format_tls_label(&proto_upper, "TLSv1.3")),
        );
    }
    if lower.contains("tlsv1.2") || lower.contains("tls1_2") || lower.contains("tls 1.2") {
        return (
            HopTransport::Tls12,
            Some(format_tls_label(&proto_upper, "TLSv1.2")),
        );
    }
    if lower.contains("tlsv1.1")
        || lower.contains("tlsv1.0")
        || lower.contains("tls1_0")
        || lower.contains("tls1_1")
        || lower.contains("sslv3")
        || lower.contains("sslv2")
    {
        return (HopTransport::TlsLegacy, Some("Legacy TLS/SSL".into()));
    }

    let encrypted_proto = matches!(
        proto_upper.as_str(),
        "ESMTPS"
            | "ESMTPSA"
            | "SMTPS"
            | "UTF8SMTPS"
            | "UTF8SMTPSA"
            | "HTTPS"
            | "LMTP+TLS"
            | "LMTPS"
    );
    if encrypted_proto || has_receiver_tls_marker(&lower) {
        return (
            HopTransport::EncryptedUnknown,
            Some(format_tls_label(&proto_upper, "TLS")),
        );
    }

    if is_local {
        return (
            HopTransport::Local,
            if proto_upper.is_empty() {
                Some("Local".into())
            } else {
                Some(proto_upper)
            },
        );
    }

    let explicit_plaintext = matches!(
        proto_upper.as_str(),
        "SMTP" | "ESMTP" | "ESMTPA" | "UTF8SMTP" | "UTF8SMTPA" | "HTTP"
    );
    if explicit_plaintext || lower.contains("no tls") {
        return (HopTransport::Plaintext, Some("Plain SMTP (NO TLS)".into()));
    }

    (HopTransport::Local, protocol.map(str::to_string))
}

fn has_receiver_tls_marker(lower_receiver_section: &str) -> bool {
    lower_receiver_section.contains("using tls")
        || lower_receiver_section.contains("version=tls")
        || lower_receiver_section.contains("cipher=")
}

fn is_internal_hop(
    ip: Option<&str>,
    helo: Option<&str>,
    rdns: Option<&str>,
    by: Option<&str>,
    protocol: Option<&str>,
) -> bool {
    if let Some(proto) = protocol {
        let up = proto.to_ascii_uppercase();
        if matches!(up.as_str(), "LMTP" | "LOCAL" | "IMAP" | "INTERNAL" | "MAPI") {
            return true;
        }
    }
    if let Some(ip) = ip
        && is_private_or_loopback_ip(ip)
    {
        return true;
    }
    if let (Some(from_host), Some(by_host)) = (rdns.or(helo), by)
        && from_host.contains('.')
        && by_host.contains('.')
    {
        let f = registrable_domain(from_host);
        let b = registrable_domain(by_host);
        if !f.is_empty() && f == b {
            return true;
        }
    }
    false
}

fn is_private_or_loopback_ip(ip: &str) -> bool {
    let clean = ip.strip_prefix("IPv6:").unwrap_or(ip);
    clean == "::1"
        || clean.starts_with("127.")
        || clean.starts_with("10.")
        || clean.starts_with("192.168.")
        || clean.starts_with("fe80:")
        || clean.starts_with("fc")
        || clean.starts_with("fd")
        || clean.strip_prefix("172.").is_some_and(|rest| {
            rest.split('.')
                .next()
                .and_then(|o| o.parse::<u8>().ok())
                .is_some_and(|o| (16..=31).contains(&o))
        })
}

fn evaluate_rdns_match(helo: Option<&str>, rdns: Option<&str>, is_local: bool) -> Option<bool> {
    if is_local {
        return None;
    }
    let helo = helo?;
    if !helo.contains('.')
        || helo
            .chars()
            .all(|c| c.is_ascii_digit() || c == '.' || c == ':')
    {
        return None;
    }
    let rdns = rdns?;
    if rdns.eq_ignore_ascii_case("unknown") {
        return Some(false);
    }
    if !rdns.contains('.') {
        return None;
    }
    Some(domains_aligned(helo, rdns))
}

fn summarize_route(
    hops: &[RouteHop],
    authserv_id: Option<&str>,
    arc_passed: bool,
) -> (SafetyVerdict, String) {
    if hops.is_empty() {
        return (
            SafetyVerdict::Neutral,
            "No Received routing headers found on this message".into(),
        );
    }
    let count = hops.len();
    let hop_word = if count == 1 { "hop" } else { "hops" };

    let has_plain = hops.iter().any(|h| h.transport == HopTransport::Plaintext);
    let has_legacy = hops.iter().any(|h| h.transport == HopTransport::TlsLegacy);
    let has_tls12 = hops.iter().any(|h| h.transport == HopTransport::Tls12);
    let has_rdns_fail = hops.iter().any(|h| h.rdns_match == Some(false));
    let all_tls13_or_local = hops
        .iter()
        .all(|h| matches!(h.transport, HopTransport::Tls13 | HopTransport::Local))
        && hops.iter().any(|h| h.transport == HopTransport::Tls13);

    let verdict = if has_plain || has_legacy {
        SafetyVerdict::Fail
    } else if has_tls12 || has_rdns_fail {
        SafetyVerdict::Warn
    } else if hops.iter().any(|h| {
        matches!(
            h.transport,
            HopTransport::Tls13 | HopTransport::EncryptedUnknown
        )
    }) {
        SafetyVerdict::Pass
    } else {
        SafetyVerdict::Neutral
    };

    let mut notes = vec![format!("{count} {hop_word}")];
    if has_plain {
        notes.push("Plaintext SMTP detected".into());
    } else if has_legacy {
        notes.push("Deprecated TLS/SSL detected".into());
    } else if all_tls13_or_local {
        notes.push("End-to-end TLS 1.3".into());
    } else if has_tls12 {
        notes.push("Encrypted (includes TLS 1.2 hop)".into());
    } else if verdict == SafetyVerdict::Pass {
        notes.push("Encrypted transit".into());
    } else {
        notes.push("Internal / local delivery".into());
    }

    if has_rdns_fail {
        notes.push("rDNS/HELO mismatch".into());
    }
    if arc_passed {
        notes.push("ARC sealed".into());
    }
    if let Some(gate) = authserv_id {
        notes.push(format!("Gate: {gate}"));
    }

    (verdict, notes.join(" · "))
}

fn build_raw_headers(
    headers: &[MailHeader<'_>],
    untrusted_auth_indices: &[usize],
    hops: &[RouteHop],
) -> Vec<RawSafetyHeader> {
    let interesting = [
        "authentication-results",
        "arc-authentication-results",
        "arc-seal",
        "received-spf",
        "dkim-signature",
        "bimi-location",
        "received",
        "return-path",
        "reply-to",
        "list-id",
    ];
    let mut auth_idx = 0usize;
    let mut recv_idx = 0usize;
    let mut out = Vec::new();

    for header in headers {
        if out.len() >= MAX_RAW_HEADERS {
            break;
        }
        let key = header.get_key_ref();
        let lower = key.to_ascii_lowercase();
        if !interesting.contains(&lower.as_str()) {
            continue;
        }
        let val = header.get_value();
        let (status, untrusted) = if lower == "authentication-results" {
            let idx = auth_idx;
            auth_idx += 1;
            if untrusted_auth_indices.contains(&idx) {
                (SafetyVerdict::Neutral, true)
            } else if val.to_ascii_lowercase().contains("dmarc=fail")
                || val.to_ascii_lowercase().contains("dkim=fail")
                || val.to_ascii_lowercase().contains("spf=fail")
            {
                (SafetyVerdict::Fail, false)
            } else if val.to_ascii_lowercase().contains("softfail") {
                (SafetyVerdict::Warn, false)
            } else if val.to_ascii_lowercase().contains("dmarc=pass") {
                (SafetyVerdict::Pass, false)
            } else {
                (SafetyVerdict::Neutral, false)
            }
        } else if lower == "received" {
            let status = hops
                .len()
                .checked_sub(recv_idx + 1)
                .and_then(|i| hops.get(i))
                .map_or(SafetyVerdict::Neutral, |h| h.status);
            recv_idx += 1;
            (status, false)
        } else {
            (SafetyVerdict::Neutral, false)
        };

        out.push(RawSafetyHeader {
            name: key.to_string(),
            value: truncate(&val, 600),
            status,
            untrusted,
        });
    }

    out
}

// ---------------------------------------------------------------------------
// Low-level string, host-trust, and public-suffix helpers
// ---------------------------------------------------------------------------

fn host_matches_trusted(host: &str, trusted_domains: &[String]) -> bool {
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() {
        return false;
    }
    trusted_domains.iter().any(|trusted| {
        let trusted = trusted.trim().trim_end_matches('.').to_ascii_lowercase();
        if trusted.is_empty() {
            return false;
        }
        host == trusted
            || host
                .strip_suffix(&trusted)
                .is_some_and(|prefix| prefix.ends_with('.'))
    })
}

fn first_header_value(headers: &[MailHeader<'_>], name: &str) -> Option<String> {
    headers
        .iter()
        .find(|h| h.get_key_ref().eq_ignore_ascii_case(name))
        .map(MailHeader::get_value)
}

fn collect_header_values(headers: &[MailHeader<'_>], name: &str) -> Vec<String> {
    headers
        .iter()
        .filter(|h| h.get_key_ref().eq_ignore_ascii_case(name))
        .map(MailHeader::get_value)
        .collect()
}

fn last_addresses(headers: &[MailHeader<'_>], name: &str) -> Vec<MailboxAddress> {
    let Some(header) = headers
        .iter()
        .rev()
        .find(|h| h.get_key_ref().eq_ignore_ascii_case(name))
    else {
        return Vec::new();
    };
    let Ok(parsed) = mailparse::addrparse_header(header) else {
        return Vec::new();
    };
    parsed
        .iter()
        .flat_map(|addr| match addr {
            MailAddr::Single(single) => vec![single.clone()],
            MailAddr::Group(group) => group.addrs.clone(),
        })
        .map(|single| MailboxAddress {
            name: single.display_name,
            address: single.addr,
        })
        .collect()
}

fn email_domain(addr: &str) -> Option<&str> {
    let (_, domain) = addr.trim().rsplit_once('@')?;
    let domain = domain.trim().trim_matches(|c: char| c == '>' || c == '<');
    if domain.is_empty() {
        None
    } else {
        Some(domain)
    }
}

fn extract_bracket_or_email(value: &str) -> Option<String> {
    if let Some(start) = value.find('<')
        && let Some(end) = value[start + 1..].find('>')
    {
        let inner = value[start + 1..start + 1 + end].trim();
        if !inner.is_empty() {
            return Some(inner.to_string());
        }
    }
    let trimmed = value.trim();
    if trimmed.contains('@') {
        Some(trimmed.to_string())
    } else {
        None
    }
}

fn find_embedded_email(text: &str) -> Option<&str> {
    for token in text.split(|c: char| {
        c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\'' | '(' | ')' | ',' | ';')
    }) {
        if let Some((local, dom)) = token.split_once('@')
            && !local.is_empty()
            && dom.contains('.')
            && !dom.starts_with('.')
            && !dom.ends_with('.')
        {
            return Some(token);
        }
    }
    None
}

/// Public-suffix-aware registrable domain helper. Preserves tenant labels under
/// multi-tenant hosting suffixes (such as `github.io`, `pages.dev`,
/// `vercel.app`, `s3.amazonaws.com`) and common multi-label ccTLD suffixes so
/// independently controlled subdomains are never collapsed into one owner.
pub fn registrable_domain(host: &str) -> String {
    let lower = host.trim().trim_end_matches('.').to_ascii_lowercase();
    let labels: Vec<&str> = lower.split('.').filter(|s| !s.is_empty()).collect();
    if labels.len() <= 2 {
        return labels.join(".");
    }

    // 3-label private suffixes (e.g. `s3.amazonaws.com`, `storage.googleapis.com`).
    if labels.len() >= 4 {
        let last_three = labels[labels.len() - 3..].join(".");
        if THREE_LABEL_SUFFIXES.contains(&last_three.as_str()) {
            return labels[labels.len() - 4..].join(".");
        }
        // Regional S3 endpoints like `<bucket>.s3.us-east-1.amazonaws.com`.
        if labels[labels.len() - 2] == "amazonaws"
            && labels[labels.len() - 1] == "com"
            && labels.len() >= 5
            && labels[labels.len() - 4] == "s3"
        {
            return labels[labels.len() - 5..].join(".");
        }
    }

    // 2-label private / multi-tenant hosting suffixes (e.g. `github.io`).
    let last_two = labels[labels.len() - 2..].join(".");
    if PRIVATE_MULTI_TENANT_SUFFIXES.contains(&last_two.as_str()) {
        return labels[labels.len() - 3..].join(".");
    }

    // Standard 2-label ccTLD public suffixes (e.g. `co.uk`, `com.au`, `co.jp`).
    let second_last = labels[labels.len() - 2];
    let last = labels[labels.len() - 1];
    if last.len() == 2
        && matches!(
            second_last,
            "co" | "com"
                | "org"
                | "net"
                | "gov"
                | "govt"
                | "edu"
                | "ac"
                | "or"
                | "ne"
                | "go"
                | "me"
        )
    {
        return labels[labels.len() - 3..].join(".");
    }

    last_two
}

fn domains_aligned(left: &str, right: &str) -> bool {
    let a = registrable_domain(left);
    let b = registrable_domain(right);
    !a.is_empty() && a == b
}

fn split_outside_parens(input: &str, sep: char) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    for (idx, ch) in input.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            c if c == sep && depth == 0 => {
                parts.push(&input[start..idx]);
                start = idx + c.len_utf8();
            },
            _ => {},
        }
    }
    parts.push(&input[start..]);
    parts
}

fn strip_parens(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut depth = 0usize;
    for ch in input.chars() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth = depth.saturating_sub(1);
                out.push(' ');
            },
            c if depth == 0 => out.push(c),
            _ => {},
        }
    }
    out
}

fn first_paren_content(input: &str) -> Option<&str> {
    let start = input.find('(')?;
    let mut depth = 0usize;
    for (offset, ch) in input[start..].char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(input[start + 1..start + offset].trim());
                }
            },
            _ => {},
        }
    }
    None
}

fn extract_bracket_ip(text: &str) -> Option<String> {
    let start = text.find('[')?;
    let end = text[start + 1..].find(']')?;
    let inner = text[start + 1..start + 1 + end].trim();
    if inner.is_empty() {
        None
    } else {
        Some(inner.to_string())
    }
}

fn find_keyword(lower: &str, kw: &str) -> Option<usize> {
    let bytes = lower.as_bytes();
    let kw_len = kw.len();
    let mut pos = 0;
    while let Some(rel) = lower[pos..].find(kw) {
        let idx = pos + rel;
        let before_ok = idx == 0 || bytes[idx - 1].is_ascii_whitespace();
        let after_ok = idx + kw_len < bytes.len() && bytes[idx + kw_len].is_ascii_whitespace();
        if before_ok && after_ok {
            return Some(idx);
        }
        pos = idx + kw_len;
    }
    None
}

fn format_delta(secs: i64) -> String {
    if secs < 0 {
        return format!("{secs}s skew");
    }
    if secs < 60 {
        return format!("+{secs}s");
    }
    let mins = secs / 60;
    let rem = secs % 60;
    if mins < 60 {
        return format!("+{mins}m {rem}s");
    }
    let hours = mins / 60;
    let rem_m = mins % 60;
    format!("+{hours}h {rem_m}m")
}

fn truncate(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let end = s.floor_char_boundary(max_bytes);
    format!("{}…", &s[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fastmail_trust() -> Vec<String> {
        vec!["messagingengine.com".into(), "fastmail.com".into()]
    }

    #[test]
    fn verified_dmarc_and_tls13_route_passes_with_trusted_gate() -> Result<(), AttachmentError> {
        let raw = concat!(
            "Return-Path: <bounce@stripe.com>\r\n",
            "Authentication-Results: in2-smtp.messagingengine.com;\r\n",
            "    dmarc=pass (p=reject sp=reject dis=none) header.from=stripe.com;\r\n",
            "    dkim=pass header.d=stripe.com header.s=2024q3;\r\n",
            "    spf=pass smtp.mailfrom=bounce@stripe.com client-ip=54.240.14.92;\r\n",
            "    bimi=pass header.d=stripe.com\r\n",
            "Received: from a14-92.smtp-out.stripe.com (a14-92.smtp-out.stripe.com [54.240.14.92])\r\n",
            "    by in2-smtp.messagingengine.com (Postfix) with ESMTPS (TLSv1.3 TLS_AES_256_GCM_SHA384);\r\n",
            "    Mon, 30 Nov 2026 09:14:02 +0000\r\n",
            "DKIM-Signature: v=1; a=rsa-sha256; d=stripe.com; s=2024q3; b=abc\r\n",
            "From: Stripe Billing <billing@stripe.com>\r\n",
            "To: alex@example.com\r\n",
            "Subject: Receipt\r\n\r\nPaid.\r\n",
        )
        .as_bytes();

        let safety = inspect_safety_with_trust(raw, &fastmail_trust())?;
        assert_eq!(safety.verdict, SafetyVerdict::Pass);
        assert_eq!(safety.badge, "Verified · DMARC");
        assert_eq!(safety.route_verdict, SafetyVerdict::Pass);
        assert_eq!(safety.hops.len(), 1);
        assert_eq!(safety.hops[0].host, "in2-smtp.messagingengine.com");
        assert_eq!(
            safety.hops[0].from_host.as_deref(),
            Some("a14-92.smtp-out.stripe.com")
        );
        assert_eq!(safety.hops[0].ip.as_deref(), Some("54.240.14.92"));
        assert_eq!(safety.hops[0].transport, HopTransport::Tls13);
        assert!(safety.hops[0].boundary);
        assert_eq!(safety.hops[0].rdns_match, Some(true));
        assert!(
            safety
                .checks
                .iter()
                .any(|c| c.id == "bimi" && c.status == SafetyVerdict::Pass)
        );
        Ok(())
    }

    #[test]
    fn untrusted_sender_injected_auth_results_never_appear_verified() -> Result<(), AttachmentError>
    {
        let raw = concat!(
            "Authentication-Results: fake.example; dmarc=pass (p=reject); spf=pass; dkim=pass header.d=bank.example\r\n",
            "From: Bank <security@bank.example>\r\n",
            "To: alex@example.com\r\n",
            "Subject: Reset\r\n\r\nHi.\r\n",
        )
        .as_bytes();

        let no_trust = inspect_safety(raw)?;
        assert_eq!(no_trust.verdict, SafetyVerdict::Neutral);
        assert_eq!(no_trust.badge, "Unverified");
        assert!(no_trust.raw_headers.iter().all(|h| h.untrusted));

        let with_fastmail = inspect_safety_with_trust(raw, &fastmail_trust())?;
        assert_eq!(with_fastmail.verdict, SafetyVerdict::Neutral);
        assert_eq!(with_fastmail.badge, "Unverified");
        Ok(())
    }

    #[test]
    fn plaintext_helo_spoofing_tlsv13_still_reports_plaintext() -> Result<(), AttachmentError> {
        let raw = concat!(
            "Received: from tlsv1.3.attacker.example (with tlsv1.3 [198.51.100.44])\r\n",
            "    by in2-smtp.messagingengine.com with ESMTP for <tlsv1.3@example.com>;\r\n",
            "    Mon, 30 Nov 2026 09:14:02 +0000\r\n",
            "From: Test <a@attacker.example>\r\n",
            "To: alex@example.com\r\n",
            "Subject: Hi\r\n\r\nBody.\r\n",
        )
        .as_bytes();

        let safety = inspect_safety_with_trust(raw, &fastmail_trust())?;
        assert_eq!(safety.hops[0].transport, HopTransport::Plaintext);
        assert_eq!(safety.route_verdict, SafetyVerdict::Fail);
        assert_eq!(safety.verdict, SafetyVerdict::Fail);
        Ok(())
    }

    #[test]
    fn microsoft_smtp_and_esmtp_with_explicit_receiver_tls_are_recognized()
    -> Result<(), AttachmentError> {
        let raw = concat!(
            "Received: from out.sender.example (out.sender.example [203.0.113.20])\r\n",
            "    by mx.protection.outlook.com with Microsoft SMTP Server (version=TLS1_2, cipher=TLS_ECDHE_RSA_WITH_AES_256_GCM_SHA384);\r\n",
            "    Mon, 30 Nov 2026 09:14:02 +0000\r\n",
            "Received: from app.sender.example (app.sender.example [198.51.100.20])\r\n",
            "    by out.sender.example with ESMTP (version=TLS1_3, cipher=TLS_AES_256_GCM_SHA384);\r\n",
            "    Mon, 30 Nov 2026 09:14:00 +0000\r\n",
            "From: Sender <hi@sender.example>\r\n",
            "To: alex@example.com\r\n",
            "Subject: Update\r\n\r\nBody.\r\n",
        )
        .as_bytes();

        let safety = inspect_safety(raw)?;
        assert_eq!(safety.hops.len(), 2);
        assert_eq!(safety.hops[0].transport, HopTransport::Tls13);
        assert_eq!(
            safety.hops[0].tls_detail.as_deref(),
            Some("ESMTP · TLSv1.3")
        );
        assert_eq!(safety.hops[1].transport, HopTransport::Tls12);
        assert_eq!(safety.hops[1].tls_detail.as_deref(), Some("TLSv1.2"));
        Ok(())
    }

    #[test]
    fn multi_tenant_public_suffix_subdomains_never_align() {
        assert_ne!(
            registrable_domain("trusted-project.github.io"),
            registrable_domain("attacker-project.github.io")
        );
        assert!(!domains_aligned(
            "trusted-project.github.io",
            "attacker-project.github.io"
        ));
        assert!(!domains_aligned(
            "good.s3.amazonaws.com",
            "evil.s3.amazonaws.com"
        ));
        assert!(domains_aligned("mail.stripe.com", "stripe.com"));
    }

    #[test]
    fn fake_arc_seal_and_list_id_cannot_weaken_spf_fail() -> Result<(), AttachmentError> {
        let raw = concat!(
            "Authentication-Results: in2-smtp.messagingengine.com;\r\n",
            "    spf=fail client-ip=198.51.100.99\r\n",
            "ARC-Seal: i=2; a=rsa-sha256; d=attacker.example; cv=pass; b=forged\r\n",
            "List-Id: Fake List <fake.attacker.example>\r\n",
            "From: Victim <ceo@company.example>\r\n",
            "To: alex@example.com\r\n",
            "Subject: Wire\r\n\r\nNow.\r\n",
        )
        .as_bytes();

        let safety = inspect_safety_with_trust(raw, &fastmail_trust())?;
        assert!(
            safety
                .checks
                .iter()
                .any(|c| c.id == "spf" && c.status == SafetyVerdict::Fail)
        );
        assert!(
            safety
                .checks
                .iter()
                .any(|c| c.id == "arc" && c.status == SafetyVerdict::Neutral)
        );
        assert_eq!(safety.verdict, SafetyVerdict::Fail);
        Ok(())
    }

    #[test]
    fn forwarded_mail_with_prior_provider_auth_header_is_not_labeled_forged()
    -> Result<(), AttachmentError> {
        let raw = concat!(
            "Return-Path: <design-guild-bounces@lists.example.org>\r\n",
            "Authentication-Results: in1-smtp.messagingengine.com;\r\n",
            "    dmarc=pass header.from=studio.example;\r\n",
            "    dkim=pass header.d=studio.example;\r\n",
            "    spf=fail smtp.mailfrom=design-guild-bounces@lists.example.org;\r\n",
            "    arc=pass (i=1)\r\n",
            "Received: from mx.lists.example.org (mx.lists.example.org [198.51.100.24])\r\n",
            "    by in1-smtp.messagingengine.com with ESMTPS (TLSv1.2);\r\n",
            "    Mon, 30 Nov 2026 08:42:02 +0000\r\n",
            "Authentication-Results: mx.lists.example.org; dmarc=pass; spf=pass\r\n",
            "List-Id: Design Guild <design-guild.lists.example.org>\r\n",
            "From: Nora Reed <nora@studio.example>\r\n",
            "To: design-guild@lists.example.org\r\n",
            "Subject: Notes\r\n\r\nHi.\r\n",
        )
        .as_bytes();

        let safety = inspect_safety_with_trust(raw, &fastmail_trust())?;
        assert_eq!(safety.verdict, SafetyVerdict::Warn);
        assert_eq!(safety.badge, "Caution · Forwarded");
        assert!(
            safety
                .raw_headers
                .iter()
                .any(|h| h.untrusted && h.value.contains("mx.lists.example.org"))
        );
        Ok(())
    }

    #[test]
    fn aligned_passing_dkim_signature_is_preferred_over_earlier_failed_dkim()
    -> Result<(), AttachmentError> {
        let raw = concat!(
            "Return-Path: <bounce@esp.example>\r\n",
            "Authentication-Results: in2-smtp.messagingengine.com;\r\n",
            "    dmarc=pass (p=reject) header.from=brand.example;\r\n",
            "    dkim=fail header.d=esp.example;\r\n",
            "    dkim=pass header.d=brand.example header.s=s1;\r\n",
            "    spf=pass smtp.mailfrom=bounce@esp.example\r\n",
            "From: Brand <hello@brand.example>\r\n",
            "To: alex@example.com\r\n",
            "Subject: Update\r\n\r\nNews.\r\n",
        )
        .as_bytes();

        let safety = inspect_safety_with_trust(raw, &fastmail_trust())?;
        assert!(safety.checks.iter().any(|c| {
            c.id == "dkim" && c.status == SafetyVerdict::Pass && c.tag.contains("d=brand.example")
        }));

        // SPF passed for unrelated `esp.example`, so DMARC must report DKIM
        // alignment only, not "both SPF and DKIM".
        assert!(safety.checks.iter().any(|c| {
            c.id == "dmarc"
                && c.detail.contains("aligned via DKIM")
                && !c.detail.contains("both SPF and DKIM")
        }));
        Ok(())
    }

    #[test]
    fn punycode_and_display_name_impersonation_fail() -> Result<(), AttachmentError> {
        let raw = b"From: \"ceo@bank.example\" <attacker@evil.example>\r\n\
To: alex@example.com\r\n\
Subject: Wire transfer\r\n\r\nSend funds.\r\n";
        let safety = inspect_safety(raw)?;
        assert_eq!(safety.verdict, SafetyVerdict::Fail);
        assert!(
            safety
                .checks
                .iter()
                .any(|c| c.id == "lookalike" && c.status == SafetyVerdict::Fail)
        );

        let puny = b"From: Support <help@xn--pypal-4ve.example>\r\n\
To: alex@example.com\r\n\
Subject: Account\r\n\r\nCheck.\r\n";
        let safety_puny = inspect_safety(puny)?;
        assert_eq!(safety_puny.verdict, SafetyVerdict::Fail);
        assert!(
            safety_puny
                .checks
                .iter()
                .any(|c| c.id == "lookalike" && c.tag.contains("xn--"))
        );
        Ok(())
    }

    #[test]
    fn minimal_local_message_is_honestly_neutral() -> Result<(), AttachmentError> {
        let raw = b"From: Alex <alex@example.com>\r\nTo: Nora <nora@example.com>\r\nSubject: Draft\r\n\r\nHi.\r\n";
        let safety = inspect_safety(raw)?;
        assert_eq!(safety.verdict, SafetyVerdict::Neutral);
        assert_eq!(safety.badge, "Unverified");
        assert!(safety.hops.is_empty());
        Ok(())
    }
}
