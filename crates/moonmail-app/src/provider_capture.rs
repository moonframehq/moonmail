use super::*;

impl Mail {
    /// Prepare actual provider state synchronously before the native scene timer.
    /// The harness owns this synthetic archive and the exported reader files.
    pub(crate) fn capture_snapshot(
        root: &std::path::Path,
        view: &str,
    ) -> Result<serde_json::Value> {
        anyhow::ensure!(
            std::env::var_os("MOONMAIL_DEMO").is_some(),
            "Capture requires synthetic demo mode"
        );
        let mut mail = Self::new(root.to_owned(), true);
        mail.initialize()?;
        if let Some(name) = view.strip_prefix("layout-") {
            mail.handle(Data::map([
                ("action", Data::String("layout".into())),
                ("value", Data::String(name.into())),
            ]))?;
        }
        if let Some(mode) = view.strip_prefix("calendars") {
            let captured = calendar::capture(root, mode.trim_start_matches('-'))?;
            mail.calendar_slot.with(|cal| cal.view = Some(captured));
        }
        if view == "inbox" {
            let account = "studio@example.net";
            let mailbox = mail.write_high("capture_mailbox", move |archive| {
                archive.mailbox(account, "INBOX")
            })?;
            let stored = moonmail_store::StoredMime::prepare(
                &moonmail_mime::StalwartParser::default(),
                &FileBlobs::new(root),
                b"From: Mira Lane <mira@example.net>\r\nTo: studio@example.net\r\nSubject: Thursday studio review\r\nDate: Wed, 4 Nov 2026 10:15:00 +0000\r\n\r\nCan we review the revised drawings on Thursday morning?\r\n",
            )?;
            let id = mail.write_high("capture_ingest", move |archive| {
                archive.ingest_stored_with_keywords(
                    moonmail_store::IncomingMessage {
                        account,
                        mailbox,
                        origin: "studio-review",
                        epoch: 0,
                        uid: None,
                        seen: false,
                        starred: false,
                        received_at: 0,
                        raw: stored,
                    },
                    &[],
                )
            })?;
            mail.handle(Data::map([("action", Data::from("inbox"))]))?;
            mail.select(id, true)?;
        }
        if matches!(
            view,
            "safety-verified" | "safety-route" | "safety-unsafe" | "safety-reader"
        ) {
            let account = "you@example.com";
            Account::fastmail(account)?.save(root)?;
            let mailbox = mail.write_high("capture_safety_mailbox", move |archive| {
                archive.mailbox(account, "INBOX")
            })?;
            let raw: &[u8] = match view {
                "safety-route" => concat!(
                    "Return-Path: <design-guild-bounces@lists.example.org>\r\n",
                    "Authentication-Results: in1-smtp.messagingengine.com;\r\n",
                    "    dmarc=pass (p=quarantine) header.from=studio.example;\r\n",
                    "    dkim=pass header.d=studio.example header.s=fm1;\r\n",
                    "    spf=softfail smtp.mailfrom=design-guild-bounces@lists.example.org;\r\n",
                    "    arc=pass (i=1)\r\n",
                    "ARC-Seal: i=1; a=rsa-sha256; d=lists.example.org; s=arc2025; cv=pass; b=M92v...\r\n",
                    "Received: from mx.lists.example.org (mx.lists.example.org [198.51.100.24])\r\n",
                    "    by in1-smtp.messagingengine.com with ESMTPS (TLSv1.2 ECDHE-RSA-AES128-GCM);\r\n",
                    "    Mon, 30 Nov 2026 08:42:02 +0000\r\n",
                    "Received: from out3-smtp.studio.example (out3-smtp.studio.example [203.0.113.18])\r\n",
                    "    by mx.lists.example.org with ESMTPS (TLSv1.3 TLS_AES_256_GCM_SHA384);\r\n",
                    "    Mon, 30 Nov 2026 08:41:20 +0000\r\n",
                    "List-Id: Design Guild <design-guild.lists.example.org>\r\n",
                    "From: Nora Reed <nora@studio.example>\r\n",
                    "To: design-guild@lists.example.org\r\n",
                    "Subject: [Design Guild] Notes from Friday's typography critique\r\n",
                    "Date: Mon, 30 Nov 2026 08:41:18 +0000\r\n\r\n",
                    "Hey everyone,\r\n\r\nUploaded the revised kerning sheets and optical-sizing notes.\r\n",
                )
                .as_bytes(),
                "safety-unsafe" => concat!(
                    "Return-Path: <x88@vps-9914.unknown-host.example>\r\n",
                    "Authentication-Results: in3-smtp.messagingengine.com;\r\n",
                    "    dmarc=fail (p=reject) header.from=paypal.com;\r\n",
                    "    dkim=fail (body hash did not verify) header.d=bulk-send.example;\r\n",
                    "    spf=fail client-ip=185.220.101.44\r\n",
                    "Received: from mail.paypal.com (vps-9914.unknown-host.example [185.220.101.44])\r\n",
                    "    by in3-smtp.messagingengine.com with SMTP;\r\n",
                    "    Mon, 30 Nov 2026 07:19:09 +0000\r\n",
                    "Authentication-Results: mail.paypal.com; dmarc=pass; spf=pass\r\n",
                    "From: PayPal Account Security <service@paypal.com>\r\n",
                    "Reply-To: collect@drop-box.example\r\n",
                    "To: you@example.com\r\n",
                    "Subject: Urgent: Unusual login detected - verify within 2 hours\r\n",
                    "Date: Mon, 30 Nov 2026 07:19:04 +0000\r\n",
                    "Content-Type: text/html; charset=utf-8\r\n\r\n",
                    "<p>Confirm immediately: <a href=\"https://paypa1-verify.example/login\">https://www.paypal.com/security/verify</a></p>\r\n",
                    "<img src=\"https://track.drop-box.example/px.gif\" width=\"1\" height=\"1\">\r\n",
                )
                .as_bytes(),
                _ => concat!(
                    "Return-Path: <bounce@stripe.com>\r\n",
                    "Authentication-Results: in2-smtp.messagingengine.com;\r\n",
                    "    dmarc=pass (p=reject sp=reject dis=none) header.from=stripe.com;\r\n",
                    "    dkim=pass header.d=stripe.com header.s=2024q3;\r\n",
                    "    spf=pass smtp.mailfrom=bounce@stripe.com client-ip=54.240.14.92;\r\n",
                    "    bimi=pass header.d=stripe.com\r\n",
                    "Received: from a14-92.smtp-out.stripe.com (a14-92.smtp-out.stripe.com [54.240.14.92])\r\n",
                    "    by in2-smtp.messagingengine.com (Postfix) with ESMTPS (TLSv1.3 TLS_AES_256_GCM_SHA384);\r\n",
                    "    Mon, 30 Nov 2026 09:14:02 +0000\r\n",
                    "DKIM-Signature: v=1; a=rsa-sha256; d=stripe.com; s=2024q3; b=Q7mK...\r\n",
                    "From: Stripe Billing <billing@stripe.com>\r\n",
                    "To: you@example.com\r\n",
                    "Subject: Receipt for Invoice #INV-2026-8419 ($48.00)\r\n",
                    "Date: Mon, 30 Nov 2026 09:14:01 +0000\r\n",
                    "Content-Type: text/html; charset=utf-8\r\n\r\n",
                    "<p>Hi Alex,</p><p>Thanks for your payment of <b>$48.00</b> for November API usage. Your receipt is archived in your billing portal.</p>",
                    "<p>View invoice: <a href=\"https://dashboard.stripe.com/invoices/inv_8419\">https://dashboard.stripe.com/invoices/inv_8419</a></p>",
                    "<img src=\"https://pixel.stripe.com/open.png\" width=\"1\" height=\"1\">\r\n",
                )
                .as_bytes(),
            };
            let stored = moonmail_store::StoredMime::prepare(
                &moonmail_mime::StalwartParser::default(),
                &FileBlobs::new(root),
                raw,
            )?;
            let id = mail.write_high("capture_safety_ingest", move |archive| {
                archive.ingest_stored_with_keywords(
                    moonmail_store::IncomingMessage {
                        account,
                        mailbox,
                        origin: "safety-capture",
                        epoch: 0,
                        uid: None,
                        seen: true,
                        starred: false,
                        received_at: 1_796_030_042,
                        raw: stored,
                    },
                    &[],
                )
            })?;
            mail.reader_worker = None;
            mail.refresh()?;
            mail.select(id, true)?;
        }
        if view == "scrambled" {
            mail.handle(Data::map([("action", Data::from("toggle_scramble"))]))?;
        }
        if view == "accounts" {
            for (provider, email) in [
                (moonmail_network::Provider::Google, "you@gmail.com"),
                (moonmail_network::Provider::Fastmail, "work@example.org"),
                (moonmail_network::Provider::Microsoft, "studio@outlook.com"),
            ] {
                Account::preset(provider, email)?.save(root)?;
            }
        }
        if view == "address-pattern-settings" {
            let mut primary = Account::fastmail("alex@example.org")?;
            primary.name = "Alex Example".into();
            primary.label = "FM".into();
            primary.address_pattern = r"*@example\.org".into();
            primary.save(root)?;
            Account::preset(moonmail_network::Provider::Google, "alex@gmail.com")?.save(root)?;
        }
        if view == "address-pattern-reply" {
            let mut primary = Account::fastmail("alex@example.org")?;
            primary.name = "Alex Example".into();
            primary.label = "FM".into();
            primary.address_pattern = r"*@example\.org".into();
            primary.save(root)?;
            let stored = moonmail_store::StoredMime::prepare(
                &moonmail_mime::StalwartParser::default(),
                &FileBlobs::new(root),
                concat!(
                    "From: Clara Chen <clara@example.net>\r\n",
                    "To: github@example.org, carol@example.net\r\n",
                    "Cc: ops@example.org, design@example.net\r\n",
                    "Message-ID: <pr-review@example.net>\r\n",
                    "Subject: Pull request #42 ready for review\r\n",
                    "Date: Tue, 1 Dec 2026 09:30:00 +0000\r\n\r\n",
                    "Could you take a look at the address pattern changes before we merge?\r\n",
                )
                .as_bytes(),
            )?;
            let id = mail.write_high("capture_pattern_ingest", move |archive| {
                let inbox = archive.mailbox("alex@example.org", "INBOX")?;
                archive.ingest_stored_with_keywords(
                    moonmail_store::IncomingMessage {
                        account: "alex@example.org",
                        mailbox: inbox,
                        origin: "pattern-capture",
                        epoch: 0,
                        uid: None,
                        seen: true,
                        starred: false,
                        received_at: 1_796_114_400,
                        raw: stored,
                    },
                    &[],
                )
            })?;
            mail.refresh()?;
            mail.select(id, false)?;
            mail.handle(Data::map([("action", Data::from("reply_all"))]))?;
        }
        if view == "from-menu" {
            for email in ["you@example.com", "work@example.org", "studio@example.net"] {
                Account::fastmail(email)?.save(root)?;
            }
            mail.write_high("capture_identity", |archive| {
                archive.save_identity(&moonmail_store::Identity {
                    id: "studio-alias".into(),
                    account: "studio@example.net".into(),
                    name: "Design team".into(),
                    address: "design@example.net".into(),
                    ..Default::default()
                })
            })?;
        }
        if view == "search-results" {
            while mail.index_pending()? {}
            for (name, source) in [
                ("Unread mail", "is:unread"),
                ("Clara history", "(from:clara OR to:clara) NOT in:Trash"),
            ] {
                mail.handle(Data::map([
                    ("action", Data::String("search".into())),
                    ("value", Data::String(source.into())),
                ]))?;
                mail.handle(Data::map([
                    ("action", Data::String("search_save".into())),
                    ("name", Data::String(name.into())),
                ]))?;
            }
            let parent = mail
                .archive()?
                .saved_searches()?
                .into_iter()
                .find(|search| search.name == "Clara history")
                .context("Missing source search")?
                .id;
            mail.handle(Data::map([
                ("action", Data::String("search".into())),
                ("value", Data::String("is:unread".into())),
            ]))?;
            mail.handle(Data::map([
                ("action", Data::String("search_save".into())),
                ("name", Data::String("Unread Clara".into())),
                ("sources", Data::List(vec![Data::Integer(parent)])),
            ]))?;
            mail.handle(Data::map([
                ("action", Data::String("search_open".into())),
                ("id", Data::Integer(parent)),
            ]))?;
            if let Some(row) = mail.page.rows.first() {
                mail.select(row.id, true)?;
            }
        }
        if view.starts_with("outbox") {
            mail.handle_outbox("outbox_open", &Data::Nil)?;
            mail.write_high("capture_reconcile_sent", |archive| {
                archive.reconcile_sent("you@example.com")
            })?;
        }
        if view == "unread-navigation" {
            mail.selected = None;
            mail.seek_message(false, true)?;
        }
        if matches!(
            view,
            "selection-shift-table" | "selection-cmd-card" | "selection-all-table"
        ) {
            mail.background = None;
            mail.reader_worker = None;
            mail.count_scope()?;
            let ids = mail.visible_message_ids()?;
            match view {
                "selection-shift-table" => {
                    if ids.len() >= 5 {
                        mail.handle(Data::map([
                            ("action", Data::from("select")),
                            ("id", Data::Integer(ids[0].0 as i64)),
                        ]))?;
                        mail.handle(Data::map([
                            ("action", Data::from("select")),
                            ("id", Data::Integer(ids[4].0 as i64)),
                            ("shift", Data::Bool(true)),
                        ]))?;
                    }
                },
                "selection-cmd-card" => {
                    if ids.len() >= 5 {
                        mail.handle(Data::map([
                            ("action", Data::from("select")),
                            ("id", Data::Integer(ids[0].0 as i64)),
                        ]))?;
                        for idx in [2usize, 4] {
                            mail.handle(Data::map([
                                ("action", Data::from("select")),
                                ("id", Data::Integer(ids[idx].0 as i64)),
                                ("secondary", Data::Bool(true)),
                            ]))?;
                        }
                    }
                },
                "selection-all-table" => {
                    if let Some(first) = ids.first() {
                        mail.handle(Data::map([
                            ("action", Data::from("select")),
                            ("id", Data::Integer(first.0 as i64)),
                        ]))?;
                    }
                    mail.handle(Data::map([("action", Data::from("select_all"))]))?;
                },
                _ => {},
            }
        }
        let selected = mail
            .selected
            .as_ref()
            .context("Capture needs a selected message")?
            .summary
            .id;
        let action = match view {
            "identity-compose" => Some("compose"),
            "correspondence" => Some("related_next"),
            "forward" => Some("forward"),
            "attachments" => Some("attachments"),
            "images" => Some("reader_images"),
            "people" => Some("people"),
            "threads" | "columns" => Some("expand"),
            _ => None,
        };
        if view == "tags" {
            let account = mail.archive()?.message_account(selected)?;
            mail.write_high("capture_tags", move |archive| {
                archive.set_keywords(&[selected], "project-work", true)?;
                archive.set_keyword_label(&account, "project-work", "Work projects")?;
                archive.set_keyword_label(&account, "$label1", "Follow up")
            })?;
        }
        if view == "toolbar-custom" {
            mail.write_high("capture_mute", move |archive| {
                archive.set_thread_muted(selected, true)
            })?;
        }
        if view == "rules" {
            let folder = mail
                .archive()?
                .mailboxes()?
                .into_iter()
                .find(|b| b.name == "INBOX")
                .context("Rule source folder")?;
            let rule = moonmail_store::KeywordRule {
                id: 0,
                revision: 0,
                mailbox: folder.id,
                name: "Follow up on new mail".into(),
                source: "NOT keyword:finished".into(),
                destination: None,
                predicate: moonmail_core::MailPredicate::Not(Box::new(
                    moonmail_core::MailPredicate::Keyword("finished".into()),
                )),
                keyword: "followup".into(),
                value: true,
                enabled: true,
            };
            mail.write_high("capture_rule", move |archive| {
                let id = archive.save_keyword_rule(&rule)?;
                archive.apply_keyword_rule(id, 1, &[selected])
            })?;
        }
        if view == "partitions" {
            let predicate = moonmail_core::MailPredicate::Account("you@example.com".into());
            let id = mail.write_high("capture_partition", move |archive| {
                let id = archive.save_search(
                    "All demo senders",
                    "account:you@example.com",
                    &predicate,
                )?;
                archive.set_search_partition(id, Some(moonmail_store::PartitionField::Sender))?;
                Ok(id)
            })?;
            mail.handle(Data::map([
                ("action", Data::String("partition_open".into())),
                ("id", Data::Integer(id)),
            ]))?;
        }
        if let Some(action) = action {
            mail.handle(Data::map([
                ("action", Data::String(action.into())),
                ("message", Data::Integer(selected.0 as i64)),
                ("id", Data::Integer(selected.0 as i64)),
                ("anchor", Data::Integer(selected.0 as i64)),
            ]))?;
        }
        if view == "security-details" {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while mail.security.snapshot()["verdict"].is_null() {
                anyhow::ensure!(
                    std::time::Instant::now() < deadline,
                    "Timed out verifying the capture fixture"
                );
                mail.poll_reader()?;
                mail.poll_security()?;
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            mail.handle(Data::map([
                ("action", Data::from("security_details")),
                ("message", Data::Integer(selected.0 as i64)),
            ]))?;
        }
        let mut snapshot = mail.snapshot()?;
        if mail.scrambled {
            return Ok(snapshot);
        }
        for key in ["html_url", "plain_url"] {
            if let Some(source) = snapshot[key].as_str().filter(|url| !url.is_empty()) {
                let mut url = url::Url::parse(source)?;
                url.set_query(None);
                let path = url
                    .to_file_path()
                    .map_err(|_| anyhow::anyhow!("Invalid reader URL"))?;
                let destination = root.join(format!("capture-{key}.html"));
                std::fs::copy(path, &destination)?;
                snapshot[key] = json!(
                    url::Url::from_file_path(destination)
                        .map_err(|_| anyhow::anyhow!("Invalid capture path"))?
                        .to_string()
                );
            }
        }
        Ok(snapshot)
    }
}
