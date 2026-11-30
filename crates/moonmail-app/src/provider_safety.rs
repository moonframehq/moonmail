//! Enriched message safety inspection snapshot and clipboard export.
//! Combines RFC 5322 header/route analysis (`moonmail_mime::inspect_safety`),
//! end-to-end S/MIME & OpenPGP verification (`moonmail_crypto`), deceptive
//! HTML link detection, and local remote-image blocking into one report for
//! the Message Safety Inspector Sheet.

use {
    super::*,
    moonmail_core::{MessageSafety, SafetyCheck, SafetyGroup, SafetyVerdict},
    moonmail_crypto::Verdict as CryptoVerdict,
    std::io::Write,
};

impl Mail {
    /// Build the full enriched [`MessageSafety`] report for the currently
    /// selected message, merging header/route analysis with local crypto and
    /// link/tracker checks.
    pub(super) fn current_safety(&self) -> Option<MessageSafety> {
        let selected = self.selected.as_ref()?;
        let id = selected.summary.id;
        let mut safety = self.view.message().safety.clone();

        // Append end-to-end cryptographic protection check (S/MIME / OpenPGP).
        safety.checks.push(self.crypto_safety_check(id));

        // Append link & remote-tracker safety check.
        safety.checks.push(self.content_safety_check());

        moonmail_mime::recompute_summary(&mut safety, None);
        Some(safety)
    }

    fn crypto_safety_check(&self, id: MessageId) -> SafetyCheck {
        let same_msg = self.security.message() == Some(id);
        let report = if same_msg {
            Some(self.security.report())
        } else {
            None
        };
        let error = if same_msg { self.security.error() } else { "" };

        if !error.is_empty() {
            return SafetyCheck {
                id: "crypto".into(),
                group: SafetyGroup::IdentityAndContent,
                name: "End-to-End Signature (S/MIME / OpenPGP)".into(),
                status: SafetyVerdict::Fail,
                tag: "check error".into(),
                detail: format!("Could not verify cryptographic protection: {error}"),
                evidence: error.to_string(),
            };
        }

        let Some(report) = report else {
            return SafetyCheck {
                id: "crypto".into(),
                group: SafetyGroup::IdentityAndContent,
                name: "End-to-End Signature (S/MIME / OpenPGP)".into(),
                status: SafetyVerdict::Neutral,
                tag: "unsigned".into(),
                detail: "Message is not S/MIME or OpenPGP signed. Authenticity relies on DMARC, DKIM, and SPF.".into(),
                evidence: "No CMS or OpenPGP protection detected".into(),
            };
        };

        if let Some(unsupported) = &report.unsupported {
            return SafetyCheck {
                id: "crypto".into(),
                group: SafetyGroup::IdentityAndContent,
                name: "End-to-End Signature (S/MIME / OpenPGP)".into(),
                status: SafetyVerdict::Warn,
                tag: "unsupported".into(),
                detail: format!("Unsupported cryptographic wrapper ({unsupported}); not verified."),
                evidence: format!("Unsupported protection: {unsupported}"),
            };
        }

        if let Some(sig) = &report.signature {
            let proto = report
                .protocol
                .map_or("Signature", moonmail_crypto::Protocol::label);
            let (status, tag, detail) = match sig.verdict {
                CryptoVerdict::Valid => (
                    SafetyVerdict::Pass,
                    format!("{proto} Valid"),
                    format!(
                        "Valid {proto} signature by {} matching the From address.",
                        sig.signer
                    ),
                ),
                CryptoVerdict::Invalid => (
                    SafetyVerdict::Fail,
                    format!("{proto} Invalid"),
                    format!(
                        "{proto} signature failed cryptographic verification; message bytes may be tampered."
                    ),
                ),
                CryptoVerdict::SignerMismatch => (
                    SafetyVerdict::Fail,
                    format!("{proto} Mismatch"),
                    format!(
                        "Valid {proto} signature by {}, but its bound addresses do not cover the From header.",
                        sig.signer
                    ),
                ),
                CryptoVerdict::UnknownKey => (
                    SafetyVerdict::Warn,
                    format!("{proto} Unknown Key"),
                    format!(
                        "Signed with {proto}, but no matching public key or certificate is installed locally."
                    ),
                ),
                CryptoVerdict::Untrusted => (
                    SafetyVerdict::Warn,
                    format!("{proto} Untrusted"),
                    format!(
                        "{proto} signature matches bytes for {}, but the key or certificate chain is not trusted.",
                        sig.signer
                    ),
                ),
            };
            let addrs = if sig.addresses.is_empty() {
                "none".into()
            } else {
                sig.addresses.join(", ")
            };
            return SafetyCheck {
                id: "crypto".into(),
                group: SafetyGroup::IdentityAndContent,
                name: format!("End-to-End Signature ({proto})"),
                status,
                tag,
                detail,
                evidence: format!(
                    "Protocol: {proto} | Signer: {} | Bound addresses: {addrs}",
                    sig.signer
                ),
            };
        }

        if report.encrypted {
            let proto = report
                .protocol
                .map_or("Encrypted", moonmail_crypto::Protocol::label);
            return SafetyCheck {
                id: "crypto".into(),
                group: SafetyGroup::IdentityAndContent,
                name: format!("End-to-End Encryption ({proto})"),
                status: SafetyVerdict::Pass,
                tag: if report.decrypted {
                    format!("{proto} Decrypted")
                } else {
                    format!("{proto} Encrypted")
                },
                detail: if report.decrypted {
                    format!(
                        "{proto} encrypted message decrypted in memory only; nothing written to disk."
                    )
                } else {
                    format!("{proto} encrypted message; decrypt in memory to read.")
                },
                evidence: format!("Protocol: {proto} | Encrypted: true"),
            };
        }

        SafetyCheck {
            id: "crypto".into(),
            group: SafetyGroup::IdentityAndContent,
            name: "End-to-End Signature (S/MIME / OpenPGP)".into(),
            status: SafetyVerdict::Neutral,
            tag: "unsigned".into(),
            detail:
                "Message is not S/MIME or OpenPGP signed. Integrity relies on DMARC, DKIM, and SPF."
                    .into(),
            evidence: "No CMS or OpenPGP signature part present".into(),
        }
    }

    fn content_safety_check(&self) -> SafetyCheck {
        let deceptive = &self.reader_links.deceptive;
        let link_count = self.reader_links.items.len();
        let remote_images = self.reader_links.image_urls.len();
        let images_loaded = self
            .image_state
            .notice(&self.reader_links.image_urls, self.demo)
            .get("status")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|s| s.contains("loaded"));

        if !deceptive.is_empty() {
            let first = &deceptive[0];
            let count = deceptive.len();
            let tracker_part = if remote_images > 0 && !images_loaded {
                format!(" · {remote_images} trackers blocked")
            } else {
                String::new()
            };
            return SafetyCheck {
                id: "content".into(),
                group: SafetyGroup::IdentityAndContent,
                name: "Deceptive Links & Trackers".into(),
                status: SafetyVerdict::Fail,
                tag: format!(
                    "{count} spoofed {}{tracker_part}",
                    if count == 1 { "link" } else { "links" }
                ),
                detail: format!(
                    "Link text displays \"{}\" but actually navigates to {}.",
                    first.visible, first.target
                ),
                evidence: deceptive
                    .iter()
                    .map(|d| {
                        format!(
                            "Visible: \"{}\" -> Actual href: \"{}\"",
                            d.visible, d.target
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n"),
            };
        }

        let tracker_note = if remote_images == 0 {
            "No remote images found.".to_string()
        } else if images_loaded {
            format!(
                "{remote_images} remote {} loaded by user.",
                if remote_images == 1 {
                    "image"
                } else {
                    "images"
                }
            )
        } else {
            format!(
                "Moonmail blocked {remote_images} remote {}.",
                if remote_images == 1 {
                    "image / tracker"
                } else {
                    "images / trackers"
                }
            )
        };

        let tag = if remote_images > 0 && !images_loaded {
            format!("0 risks · {remote_images} blocked")
        } else {
            format!("0 risks · {link_count} checked")
        };

        SafetyCheck {
            id: "content".into(),
            group: SafetyGroup::IdentityAndContent,
            name: "Links & Remote Trackers".into(),
            status: SafetyVerdict::Pass,
            tag,
            detail: format!(
                "{} {tracker_note}",
                if link_count == 0 {
                    "No external links found.".into()
                } else {
                    format!(
                        "All {link_count} external {} match their visible domain.",
                        if link_count == 1 { "link" } else { "links" }
                    )
                }
            ),
            evidence: format!(
                "Links inspected: {link_count} (0 deceptive) · Remote images: {remote_images} ({})",
                if remote_images == 0 {
                    "none"
                } else if images_loaded {
                    "loaded"
                } else {
                    "blocked locally"
                }
            ),
        }
    }

    pub(super) fn safety_snapshot(&self) -> serde_json::Value {
        let Some(selected) = &self.selected else {
            return serde_json::Value::Null;
        };
        let Some(safety) = self.current_safety() else {
            return serde_json::Value::Null;
        };
        let from = if selected.summary.sender.is_empty()
            || selected.summary.sender == selected.summary.address
        {
            selected.summary.address.clone()
        } else {
            format!("{} <{}>", selected.summary.sender, selected.summary.address)
        };
        json!({
            "message": selected.summary.id,
            "from": from,
            "subject": selected.summary.subject,
            "verdict": safety.verdict,
            "badge": safety.badge,
            "title": safety.title,
            "summary": safety.summary,
            "route_verdict": safety.route_verdict,
            "route_summary": safety.route_summary,
            "pills": safety.pills,
            "checks": safety.checks,
            "hops": safety.hops,
            "raw_headers": safety.raw_headers,
        })
    }

    pub(super) fn copy_safety_report(&mut self) -> Result<()> {
        let selected = self.selected.as_ref().context("No message selected")?;
        let safety = self.current_safety().context("Safety report unavailable")?;
        let from = format!("{} <{}>", selected.summary.sender, selected.summary.address);
        let report = safety.plain_report(&from, &selected.summary.subject);
        copy_to_clipboard(&report)?;
        self.status = "Safety report copied".into();
        Ok(())
    }
}

#[cfg(target_os = "macos")]
fn copy_to_clipboard(text: &str) -> Result<()> {
    let mut child = std::process::Command::new("pbcopy")
        .stdin(std::process::Stdio::piped())
        .spawn()
        .context("Could not start pbcopy")?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(text.as_bytes())?;
    }
    let status = child.wait()?;
    anyhow::ensure!(status.success(), "pbcopy failed");
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn copy_to_clipboard(_text: &str) -> Result<()> {
    anyhow::bail!("Clipboard copy is only supported on macOS")
}

#[cfg(test)]
mod tests {
    use super::{
        super::tests::{bundled_workspace, data},
        *,
    };

    fn ingest_and_select(raw: &[u8]) -> Result<(tempfile::TempDir, Mail, MessageId)> {
        let dir = tempfile::tempdir()?;
        let mut mail = Mail::new(dir.path().to_owned(), true);
        let mut archive = Archive::open(dir.path())?;
        let inbox = archive.mailbox("alex@example.com", "INBOX")?;
        let id = archive.ingest(
            &moonmail_mime::StalwartParser::default(),
            &FileBlobs::new(dir.path()),
            moonmail_store::IncomingMessage {
                account: "alex@example.com",
                mailbox: inbox,
                origin: "safety-test",
                epoch: 0,
                uid: None,
                seen: true,
                starred: false,
                received_at: 1_796_030_042,
                raw,
            },
        )?;
        mail.index = Some(crate::local::open_index(dir.path(), &archive)?);
        mail.attach_test_archive(archive)?;
        mail.reader_dir = Some(tempfile::tempdir_in(dir.path())?);
        mail.refresh()?;
        mail.select(id, true)?;
        Ok((dir, mail, id))
    }

    #[test]
    fn verified_message_snapshot_reports_green_dmarc_tls13_and_blocked_trackers() -> Result<()> {
        let raw = concat!(
            "Return-Path: <bounce@stripe.com>\r\n",
            "Authentication-Results: in2-smtp.messagingengine.com;\r\n",
            "    dmarc=pass (p=reject) header.from=stripe.com;\r\n",
            "    dkim=pass header.d=stripe.com header.s=2024q3;\r\n",
            "    spf=pass smtp.mailfrom=bounce@stripe.com client-ip=54.240.14.92\r\n",
            "Received: from a14-92.smtp-out.stripe.com (a14-92.smtp-out.stripe.com [54.240.14.92])\r\n",
            "    by in2-smtp.messagingengine.com with ESMTPS (TLSv1.3);\r\n",
            "    Mon, 30 Nov 2026 09:14:02 +0000\r\n",
            "From: Stripe Billing <billing@stripe.com>\r\n",
            "To: alex@example.com\r\n",
            "Subject: Invoice receipt\r\n",
            "Content-Type: text/html\r\n\r\n",
            "<p>View <a href=\"https://dashboard.stripe.com/inv/1\">https://dashboard.stripe.com/inv/1</a>",
            "<img src=\"https://pixel.stripe.com/open.png\"></p>\r\n",
        )
        .as_bytes();

        let (_dir, mail, id) = ingest_and_select(raw)?;
        let snapshot = mail.snapshot()?;
        let safety = &snapshot["safety"];
        assert_eq!(safety["message"], json!(id));
        assert_eq!(safety["verdict"], json!("pass"));
        assert_eq!(safety["badge"], json!("Verified · DMARC"));
        assert_eq!(safety["route_verdict"], json!("pass"));
        let checks = safety["checks"].as_array().context("checks array")?;
        assert!(checks.iter().any(|c| c["id"] == "content"
            && c["status"] == "pass"
            && c["tag"] == "0 risks · 1 blocked"));
        let report = mail
            .current_safety()
            .context("current_safety")?
            .plain_report("Stripe Billing <billing@stripe.com>", "Invoice receipt");
        assert!(report.contains("Verdict: PASS"));
        assert!(report.contains("Route & Gates:"));
        Ok(())
    }

    #[test]
    fn deceptive_html_link_escalates_message_to_fail_even_when_headers_pass() -> Result<()> {
        let raw = concat!(
            "Return-Path: <bounce@paypal.com>\r\n",
            "Authentication-Results: in2-smtp.messagingengine.com;\r\n",
            "    dmarc=pass (p=reject) header.from=paypal.com;\r\n",
            "    dkim=pass header.d=paypal.com;\r\n",
            "    spf=pass client-ip=198.51.100.10\r\n",
            "Received: from mx.paypal.com (mx.paypal.com [198.51.100.10])\r\n",
            "    by in2-smtp.messagingengine.com with ESMTPS (TLSv1.3);\r\n",
            "    Mon, 30 Nov 2026 09:14:02 +0000\r\n",
            "From: PayPal <service@paypal.com>\r\n",
            "To: alex@example.com\r\n",
            "Subject: Verify\r\n",
            "Content-Type: text/html\r\n\r\n",
            "<p><a href=\"https://paypa1-verify.example/login\">https://www.paypal.com/security/verify</a></p>\r\n",
        )
        .as_bytes();

        let (_dir, mail, _id) = ingest_and_select(raw)?;
        let snapshot = mail.snapshot()?;
        let safety = &snapshot["safety"];
        assert_eq!(safety["verdict"], json!("fail"));
        assert_eq!(safety["badge"], json!("Unsafe · Deceptive Link"));
        let checks = safety["checks"].as_array().context("checks array")?;
        assert!(
            checks
                .iter()
                .any(|c| c["id"] == "content" && c["status"] == "fail")
        );

        // Verify the message-safety Luau mod renders all three tabs without
        // Moonframe runtime problems.
        let mut workspace = bundled_workspace()?;
        workspace.set_host("mail", data(snapshot));
        for tab in ["overview", "route", "headers"] {
            workspace.send(
                "message-safety",
                "message-safety",
                data(json!({"tab": tab})),
            );
            assert!(
                workspace.problems().is_empty(),
                "message-safety tab {tab} problems: {:?}",
                workspace.problems()
            );
        }
        Ok(())
    }
}
