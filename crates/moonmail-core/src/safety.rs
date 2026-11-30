//! Backend-neutral message authentication, routing, and safety inspection
//! report types. Derived purely from immutable message headers, body inspection,
//! and local cryptographic verification.

use serde::{Deserialize, Serialize};

/// Four-state safety outcome rendered with green, amber, red, or neutral marks.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SafetyVerdict {
    #[default]
    Neutral,
    Pass,
    Warn,
    Fail,
}

impl SafetyVerdict {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Warn => "warn",
            Self::Fail => "fail",
            Self::Neutral => "neutral",
        }
    }
}

/// Visual grouping of checks inside the Message Safety Inspector Sheet.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SafetyGroup {
    AuthAndPolicy,
    IdentityAndContent,
}

/// Compact summary badge displayed in the Inspector Sheet header strip.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SafetyPill {
    pub label: String,
    pub status: SafetyVerdict,
}

/// One verifiable safety check (DMARC, DKIM, SPF, ARC, identity, crypto, links).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SafetyCheck {
    pub id: String,
    pub group: SafetyGroup,
    pub name: String,
    pub status: SafetyVerdict,
    pub tag: String,
    pub detail: String,
    pub evidence: String,
}

/// Transport encryption observed on a single SMTP / delivery hop.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HopTransport {
    Tls13,
    Tls12,
    TlsLegacy,
    EncryptedUnknown,
    Plaintext,
    #[default]
    Local,
}

/// Small verification badge shown on a routing hop card.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct HopChip {
    pub label: String,
    pub status: SafetyVerdict,
}

/// One hop along the `Received` delivery chain, ordered from origin (step 1)
/// toward the user's receiving gate.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RouteHop {
    pub step: usize,
    pub role: String,
    pub boundary: bool,
    pub status: SafetyVerdict,
    /// Receiving server hostname (`by` clause of the `Received` header).
    pub host: String,
    /// Sending server hostname (`from` rDNS or HELO) paired with [`Self::ip`].
    pub from_host: Option<String>,
    /// Sending server IP address (`from` clause) paired with [`Self::from_host`].
    pub ip: Option<String>,
    pub claimed_helo: Option<String>,
    pub rdns_match: Option<bool>,
    pub transport: HopTransport,
    pub tls_detail: Option<String>,
    pub timestamp: Option<String>,
    pub delta: Option<String>,
    pub chips: Vec<HopChip>,
    pub note: String,
}

/// Security- or routing-relevant RFC 5322 header shown in the Raw Headers tab.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RawSafetyHeader {
    pub name: String,
    pub value: String,
    pub status: SafetyVerdict,
    pub untrusted: bool,
}

/// Complete authentication, routing, and content safety assessment for one
/// message.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct MessageSafety {
    pub verdict: SafetyVerdict,
    pub badge: String,
    pub title: String,
    pub summary: String,
    pub route_verdict: SafetyVerdict,
    pub route_summary: String,
    pub pills: Vec<SafetyPill>,
    pub checks: Vec<SafetyCheck>,
    pub hops: Vec<RouteHop>,
    pub raw_headers: Vec<RawSafetyHeader>,
}

impl MessageSafety {
    /// Format a plain-text report suitable for copying to the clipboard.
    pub fn plain_report(&self, from: &str, subject: &str) -> String {
        let mut out = String::new();
        out.push_str(&format!("Moonmail Safety Report — {}\n", self.title));
        if !from.is_empty() {
            out.push_str(&format!("From: {from}\n"));
        }
        if !subject.is_empty() {
            out.push_str(&format!("Subject: {subject}\n"));
        }
        out.push_str(&format!(
            "Verdict: {} ({})\n",
            self.verdict.as_str().to_uppercase(),
            self.badge
        ));
        if !self.summary.is_empty() {
            out.push_str(&format!("Summary: {}\n", self.summary));
        }
        if !self.route_summary.is_empty() {
            out.push_str(&format!("Route: {}\n", self.route_summary));
        }
        if !self.checks.is_empty() {
            out.push_str("\nSafety Checks:\n");
            for check in &self.checks {
                out.push_str(&format!(
                    "- [{}] {}: {} — {}\n",
                    check.status.as_str().to_uppercase(),
                    check.name,
                    check.tag,
                    check.detail
                ));
            }
        }
        if !self.hops.is_empty() {
            out.push_str("\nRoute & Gates:\n");
            for hop in &self.hops {
                let sender = match (hop.from_host.as_deref(), hop.ip.as_deref()) {
                    (Some(from), Some(ip)) => format!(" (from {from} [{ip}])"),
                    (Some(from), None) => format!(" (from {from})"),
                    (None, Some(ip)) => format!(" (from [{ip}])"),
                    (None, None) => String::new(),
                };
                let delta = hop
                    .delta
                    .as_deref()
                    .map(|delta| format!(" ({delta})"))
                    .unwrap_or_default();
                out.push_str(&format!(
                    "{}. [{}] {} — {}{}{}: {}\n",
                    hop.step,
                    hop.status.as_str().to_uppercase(),
                    hop.role,
                    hop.host,
                    sender,
                    delta,
                    hop.note
                ));
            }
        }
        out
    }
}
