const ICONS = {
  shieldCheck:
    "M12 3l7 3v5c0 4.5-3 8.2-7 10-4-1.8-7-5.5-7-10V6l7-3z M9 12l2 2 4-4",
  shieldAlert:
    "M12 3l7 3v5c0 4.5-3 8.2-7 10-4-1.8-7-5.5-7-10V6l7-3z M12 8v4 M12 16h.01",
  shieldX:
    "M12 3l7 3v5c0 4.5-3 8.2-7 10-4-1.8-7-5.5-7-10V6l7-3z M9.5 9.5l5 5 M14.5 9.5l-5 5",
  check: "M5 12.5l4.2 4.2L19 7",
  x: "M6 6l12 12 M18 6l-12 12",
  warn: "M12 4L3 19h18L12 4z M12 10v4 M12 17h.01",
  minus: "M6 12h12",
  lock: "M6 11h12v9H6z M8 11V8a4 4 0 0 1 8 0v3",
  unlock: "M6 11h12v9H6z M8 11V8a4 4 0 0 1 7.6-1.6",
  chevron: "M9 6l6 6-6 6",
  close: "M6 6l12 12 M18 6l-12 12",
  copy: "M9 9h10v10H9z M5 15H4a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1h10a1 1 0 0 1 1 1v1",
  route: "M6 6h.01 M6 18h.01 M18 6h.01 M6 9v6 M9 6h6",
  server: "M4 5h16v5H4z M4 14h16v5H4z M7 7.5h.01 M7 16.5h.01",
  key: "M15 7a4 4 0 1 1-7.5 2H3v3h2v2h3v-2h.5A4 4 0 0 1 15 7z",
  eyeOff: "M3 3l18 18 M10.6 10.6a2 2 0 0 0 2.8 2.8 M6.5 6.5C4.5 8 3 10 2 12c1.8 3.6 5.5 6 10 6 1.7 0 3.3-.4 4.7-1.1",
};

function ico(name, cls = "") {
  return `<svg class="ico ${cls}" viewBox="0 0 24 24" aria-hidden="true"><path d="${ICONS[name]}"/></svg>`;
}

function statusMark(status) {
  const map = { pass: "check", warn: "warn", fail: "x", neutral: "minus" };
  return `<span class="mark ${status}" aria-label="${status}">${ico(map[status] || "minus", "sm")}</span>`;
}

function verdictIcon(status) {
  if (status === "pass") return ico("shieldCheck", "lg");
  if (status === "warn") return ico("shieldAlert", "lg");
  return ico("shieldX", "lg");
}

const DIRECTIONS = {
  sheet: {
    number: "01 / INSPECTOR SHEET",
    title: "Calm verdict first. Gates one tab over.",
    body: "A focused macOS sheet over the dimmed message. The header summarizes DMARC, DKIM, SPF, TLS, and Identity in one green/red strip; tabs separate the safety scorecard, the hop-by-hop routing gates, and raw headers.",
    label: "01 — Inspector Sheet",
  },
  split: {
    number: "02 / SCORECARD + ROUTE MAP",
    title: "Checks on the left. Every host gate on the right.",
    body: "A two-pane diagnostic modal built for power users. Every authentication check sits alongside the live MTA hop map so you can see both whether DMARC passed and exactly which hosts and TLS tunnels carried the message.",
    label: "02 — Scorecard + Route Map",
  },
  popover: {
    number: "03 / ANCHORED POPOVER",
    title: "Anchored right where you read. Zero visual disruption.",
    body: "Clicking the safety pill in Moonmail's reader bar opens a compact popover with a green/red 2×2 gate grid and an inline expandable route trace—keeping the email visible underneath.",
    label: "03 — Anchored Popover",
  },
};

const SCENARIOS = {
  safe: {
    id: "safe",
    tone: "pass",
    badge: "Verified · DMARC",
    shortVerdict: "Authenticated & Encrypted",
    summary:
      "Verified by your receiving gate (messagingengine.com). DMARC passed with strict p=reject alignment, all 3 hops used TLS 1.3, and the S/MIME signature is valid.",
    fromName: "Stripe Billing",
    fromAddr: "billing@stripe.com",
    toAddr: "alex@example.com",
    subject: "Receipt for Invoice #INV-2026-8419 ($48.00)",
    date: "Today, 09:14 AM",
    listTag: "DMARC ✓ · TLS 1.3",
    bodyHTML: `<p>Hi Alex,</p>
      <p>Thanks for your payment of <b>$48.00</b> for November API usage. Your receipt is attached and archived in your billing portal.</p>
      <p>View invoice: <span class="fake-link">https://dashboard.stripe.com/invoices/inv_8419</span></p>
      <div class="sig-block">Stripe, Inc. · 354 Oyster Point Blvd, South San Francisco, CA</div>`,
    pills: [
      { label: "DMARC Pass", tone: "pass" },
      { label: "DKIM Pass", tone: "pass" },
      { label: "SPF Pass", tone: "pass" },
      { label: "TLS 1.3 All Hops", tone: "pass" },
      { label: "S/MIME Valid", tone: "pass" },
    ],
    groups: [
      {
        title: "Sender Authentication & Policy Gates",
        checks: [
          {
            id: "dmarc",
            name: "DMARC Alignment & Policy",
            status: "pass",
            tag: "pass · p=reject",
            desc: "Header From (stripe.com) aligned with both SPF and DKIM. Domain enforces p=reject against spoofing.",
            evidence:
              "dmarc=pass (p=reject sp=reject dis=none) header.from=stripe.com",
          },
          {
            id: "dkim",
            name: "DKIM Cryptographic Signature",
            status: "pass",
            tag: "pass · d=stripe.com",
            desc: "Signed by stripe.com (selector 2024q3, RSA-SHA256). Body and key headers unchanged since leaving Stripe.",
            evidence:
              "dkim=pass header.d=stripe.com header.s=2024q3 header.a=rsa-sha256",
          },
          {
            id: "spf",
            name: "SPF Authorized Sending Host",
            status: "pass",
            tag: "pass · 54.240.14.92",
            desc: "Originating IP 54.240.14.92 is explicitly permitted by stripe.com's SPF record.",
            evidence:
              "spf=pass smtp.mailfrom=bounce@stripe.com smtp.helo=a14-92.smtp-out.stripe.com",
          },
          {
            id: "arc",
            name: "ARC Forwarding Chain",
            status: "neutral",
            tag: "none · direct",
            desc: "Delivered directly without intermediate forwarding relays; no ARC seal required.",
            evidence: "No ARC-Seal headers present (direct MX-to-MX delivery)",
          },
          {
            id: "bimi",
            name: "BIMI Verified Brand Certificate",
            status: "pass",
            tag: "pass · VMC",
            desc: "Verified Mark Certificate issued by DigiCert matches stripe.com.",
            evidence:
              "bimi=pass header.d=stripe.com header.selector=default vmc=valid",
          },
        ],
      },
      {
        title: "Identity, Encryption & Content Safety",
        checks: [
          {
            id: "identity",
            name: "Header Identity Consistency",
            status: "pass",
            tag: "aligned",
            desc: "From, Return-Path (bounce@stripe.com), and Reply-To all belong to stripe.com. No lookalike characters.",
            evidence:
              "From: billing@stripe.com | Return-Path: <bounce@stripe.com> | Reply-To: support@stripe.com",
          },
          {
            id: "crypto",
            name: "End-to-End Signature (S/MIME)",
            status: "pass",
            tag: "valid · Keychain",
            desc: "Valid S/MIME certificate verified via macOS Security framework. Signer matches billing@stripe.com.",
            evidence:
              "CMS SignedData · SHA-256 · CN=billing@stripe.com · Trusted root",
          },
          {
            id: "content",
            name: "Links & Remote Trackers",
            status: "pass",
            tag: "0 risks · 2 blocked",
            desc: "All links match their visible domain (dashboard.stripe.com). Moonmail blocked 2 remote tracking images.",
            evidence:
              "Links inspected: 1 (all aligned) · Remote images blocked locally: 2",
          },
        ],
      },
    ],
    routeSummary: {
      tone: "pass",
      text: "3 hops · 1.4s total transit · End-to-end TLS 1.3 · MTA-STS enforced",
    },
    hops: [
      {
        step: 1,
        role: "Origin Sender MTA",
        status: "pass",
        host: "a14-92.smtp-out.stripe.com",
        ip: "54.240.14.92",
        time: "09:14:01 UTC",
        delta: "origin",
        pipe: "tls",
        chips: [
          { text: "rDNS ✓ match", tone: "pass" },
          { text: "SPF authorized", tone: "pass" },
          { text: "DKIM signed here", tone: "pass" },
        ],
        note: "Outbound Stripe mail cluster signed the message before handing off to your provider.",
      },
      {
        step: 2,
        role: "Your Trusted Receiving Gate · Auth Boundary",
        boundary: true,
        status: "pass",
        host: "in2-smtp.messagingengine.com",
        ip: "103.168.172.51",
        time: "09:14:02 UTC",
        delta: "+0.9s",
        pipe: "tls",
        chips: [
          { text: "ESMTPS · TLSv1.3", tone: "pass" },
          { text: "MTA-STS ✓", tone: "pass" },
          { text: "Stamped Auth-Results", tone: "pass" },
        ],
        note: "Fastmail edge MX verified SPF, DKIM, and DMARC at ingress over TLS 1.3 (TLS_AES_256_GCM_SHA384).",
      },
      {
        step: 3,
        role: "Mailbox Delivery → Moonmail",
        status: "pass",
        host: "imap.fastmail.com → Local Archive",
        ip: "103.168.172.60",
        time: "09:14:02 UTC",
        delta: "+0.5s",
        pipe: null,
        chips: [
          { text: "IMAP TLSv1.3", tone: "pass" },
          { text: "Verified Blob SHA-256", tone: "pass" },
        ],
        note: "Fetched over pinned implicit TLS and stored immutably in Moonmail.",
      },
    ],
    rawHeaders: [
      {
        tone: "pass",
        key: "Authentication-Results",
        val: "in2-smtp.messagingengine.com; dmarc=pass (p=reject) header.from=stripe.com; dkim=pass header.d=stripe.com header.s=2024q3; spf=pass smtp.mailfrom=bounce@stripe.com; bimi=pass header.d=stripe.com",
      },
      {
        tone: "pass",
        key: "Received",
        val: "from a14-92.smtp-out.stripe.com (a14-92.smtp-out.stripe.com [54.240.14.92]) by in2-smtp.messagingengine.com (Postfix) with ESMTPS (TLSv1.3 TLS_AES_256_GCM_SHA384); Mon, 30 Nov 2026 09:14:02 +0000",
      },
      {
        tone: "pass",
        key: "DKIM-Signature",
        val: "v=1; a=rsa-sha256; d=stripe.com; s=2024q3; h=from:to:subject:date:message-id; bh=8xP9...; b=Q7mK...",
      },
      {
        tone: "",
        key: "Return-Path",
        val: "<bounce@stripe.com>",
      },
    ],
  },

  warn: {
    id: "warn",
    tone: "warn",
    badge: "Caution · Forwarded",
    shortVerdict: "Delivered via Mailing List Relay",
    summary:
      "SPF broke during forwarding, but DMARC still passed via Nora's intact DKIM signature and a valid ARC chain. One intermediate hop used older TLS 1.2.",
    fromName: "Nora Reed",
    fromAddr: "nora@studio.example",
    toAddr: "design-guild@lists.example.org",
    subject: "[Design Guild] Notes from Friday's typography critique",
    date: "Today, 08:42 AM",
    listTag: "ARC ✓ · SPF softfail",
    bodyHTML: `<p>Hey everyone,</p>
      <p>I uploaded the revised kerning sheets and optical-sizing comparisons from Friday's session.</p>
      <p>Shared folder: <span class="fake-link">https://studio.example/guild/2026-type-notes</span></p>
      <div class="sig-block">— Nora · Sent via design-guild@lists.example.org</div>`,
    pills: [
      { label: "DMARC Pass (DKIM)", tone: "pass" },
      { label: "DKIM Pass", tone: "pass" },
      { label: "SPF Softfail", tone: "warn" },
      { label: "ARC Pass (i=1)", tone: "pass" },
      { label: "TLS 1.2 Relay", tone: "warn" },
    ],
    groups: [
      {
        title: "Sender Authentication & Policy Gates",
        checks: [
          {
            id: "dmarc",
            name: "DMARC Alignment & Policy",
            status: "pass",
            tag: "pass · via DKIM",
            desc: "Passed because DKIM remained valid and aligned with studio.example, even though SPF broke on forward.",
            evidence:
              "dmarc=pass (p=quarantine) header.from=studio.example (dkim-aligned)",
          },
          {
            id: "dkim",
            name: "DKIM Cryptographic Signature",
            status: "pass",
            tag: "pass · d=studio.example",
            desc: "Original signature from studio.example survived list forwarding intact.",
            evidence:
              "dkim=pass header.d=studio.example header.s=fm1 header.a=ed25519-sha256",
          },
          {
            id: "spf",
            name: "SPF Authorized Sending Host",
            status: "warn",
            tag: "softfail · relay IP",
            desc: "Sending IP 198.51.100.24 belongs to lists.example.org, not studio.example. Expected for non-SRS forwards.",
            evidence:
              "spf=softfail smtp.mailfrom=design-guild-bounces@lists.example.org (unaligned)",
          },
          {
            id: "arc",
            name: "ARC Forwarding Chain",
            status: "pass",
            tag: "pass · cv=pass (i=1)",
            desc: "lists.example.org cryptographically attested that SPF and DKIM passed before it relayed the message.",
            evidence:
              "arc=pass (i=1) arc.d=lists.example.org cv=pass (orig spf=pass dkim=pass)",
          },
        ],
      },
      {
        title: "Identity, Encryption & Content Safety",
        checks: [
          {
            id: "identity",
            name: "Header Identity Consistency",
            status: "warn",
            tag: "list bounce differs",
            desc: "Return-Path points to lists.example.org (normal for mailing lists). Reply-To goes to the list, not Nora directly.",
            evidence:
              "From: nora@studio.example | Return-Path: <design-guild-bounces@lists.example.org> | List-Id: <design-guild.lists.example.org>",
          },
          {
            id: "crypto",
            name: "End-to-End Signature (S/MIME / PGP)",
            status: "neutral",
            tag: "unsigned",
            desc: "Message is not S/MIME or OpenPGP signed. Integrity relies on DKIM & ARC.",
            evidence: "No CMS or OpenPGP signature part present",
          },
          {
            id: "content",
            name: "Links & Remote Trackers",
            status: "pass",
            tag: "0 risks · 0 trackers",
            desc: "Visible links match their target domain (studio.example). No remote images found.",
            evidence: "Links inspected: 1 · Remote images: 0",
          },
        ],
      },
    ],
    routeSummary: {
      tone: "warn",
      text: "4 hops · 44.2s total transit · 1 relay used TLS 1.2 · ARC sealed",
    },
    hops: [
      {
        step: 1,
        role: "Origin Sender MTA",
        status: "pass",
        host: "out3-smtp.studio.example",
        ip: "203.0.113.18",
        time: "08:41:18 UTC",
        delta: "origin",
        pipe: "tls",
        chips: [
          { text: "rDNS ✓ match", tone: "pass" },
          { text: "DKIM Ed25519", tone: "pass" },
        ],
        note: "Signed by Nora's mail server before submitting to the mailing list.",
      },
      {
        step: 2,
        role: "Mailing List Relay (Forwarder)",
        status: "warn",
        host: "mx.lists.example.org",
        ip: "198.51.100.24",
        time: "08:42:00 UTC",
        delta: "+42.0s queue",
        pipe: "warn",
        chips: [
          { text: "ESMTPS · TLSv1.2", tone: "warn" },
          { text: "ARC-Seal i=1 ✓", tone: "pass" },
          { text: "Re-routed list", tone: "warn" },
        ],
        note: "Queued 42s for list expansion, sealed pre-forward auth with ARC, and forwarded via TLS 1.2.",
      },
      {
        step: 3,
        role: "Your Trusted Receiving Gate · Auth Boundary",
        boundary: true,
        status: "pass",
        host: "in1-smtp.messagingengine.com",
        ip: "103.168.172.50",
        time: "08:42:02 UTC",
        delta: "+1.7s",
        pipe: "tls",
        chips: [
          { text: "ESMTPS · TLSv1.3", tone: "pass" },
          { text: "Stamped Auth-Results", tone: "pass" },
        ],
        note: "Verified DKIM alignment + ARC chain (cv=pass) despite expected SPF mismatch from list relay.",
      },
      {
        step: 4,
        role: "Mailbox Delivery → Moonmail",
        status: "pass",
        host: "imap.fastmail.com → Local Archive",
        ip: "103.168.172.60",
        time: "08:42:02 UTC",
        delta: "+0.5s",
        pipe: null,
        chips: [{ text: "IMAP TLSv1.3", tone: "pass" }],
        note: "Delivered cleanly to your local Moonmail store.",
      },
    ],
    rawHeaders: [
      {
        tone: "warn",
        key: "Authentication-Results",
        val: "in1-smtp.messagingengine.com; dmarc=pass header.from=studio.example; dkim=pass header.d=studio.example; spf=softfail smtp.mailfrom=design-guild-bounces@lists.example.org; arc=pass (i=1)",
      },
      {
        tone: "pass",
        key: "ARC-Seal",
        val: "i=1; a=rsa-sha256; d=lists.example.org; s=arc2025; cv=pass; b=M92v...",
      },
      {
        tone: "warn",
        key: "Received",
        val: "from mx.lists.example.org ([198.51.100.24]) by in1-smtp.messagingengine.com with ESMTPS (TLSv1.2 ECDHE-RSA-AES128-GCM); Mon, 30 Nov 2026 08:42:02 +0000",
      },
      {
        tone: "",
        key: "List-Id",
        val: "Design Guild <design-guild.lists.example.org>",
      },
    ],
  },

  danger: {
    id: "danger",
    tone: "fail",
    badge: "Unsafe · DMARC Failed",
    shortVerdict: "Do Not Trust — Spoofing & Unencrypted Hop",
    summary:
      "DMARC, DKIM, and SPF all failed. Message crossed an unencrypted SMTP hop from an unverified VPS, forged an upstream Authentication-Results header, and hides mismatched links.",
    fromName: "PayPal Account Security",
    fromAddr: "service@paypal.com",
    toAddr: "alex@example.com",
    subject: "Urgent: Unusual login detected — verify within 2 hours",
    date: "Today, 07:19 AM",
    listTag: "DMARC ✕ · No TLS · Spoof",
    bodyHTML: `<p>Dear Customer,</p>
      <p>We noticed an unauthorized sign-in attempt on your account. Your balance has been temporarily restricted.</p>
      <p>Confirm your identity immediately: <span class="fake-link">https://www.paypal.com/security/verify</span></p>
      <div class="sig-block">PayPal Security Team (Do not reply directly — automated notice)</div>`,
    pills: [
      { label: "DMARC Fail", tone: "fail" },
      { label: "DKIM Tampered", tone: "fail" },
      { label: "SPF Fail", tone: "fail" },
      { label: "Plaintext Hop", tone: "fail" },
      { label: "Deceptive Link", tone: "fail" },
    ],
    groups: [
      {
        title: "Sender Authentication & Policy Gates",
        checks: [
          {
            id: "dmarc",
            name: "DMARC Alignment & Policy",
            status: "fail",
            tag: "fail · p=reject",
            desc: "Header From claims paypal.com, but neither SPF nor DKIM passed or aligned. High spoofing likelihood.",
            evidence:
              "dmarc=fail (p=reject dis=quarantine) header.from=paypal.com",
          },
          {
            id: "dkim",
            name: "DKIM Cryptographic Signature",
            status: "fail",
            tag: "fail · body altered",
            desc: "DKIM signature failed verification (body hash mismatch) and signing domain (bulk-send.example) does not match paypal.com.",
            evidence:
              "dkim=fail (body hash did not verify) header.d=bulk-send.example",
          },
          {
            id: "spf",
            name: "SPF Authorized Sending Host",
            status: "fail",
            tag: "fail · 185.220.101.44",
            desc: "Host 185.220.101.44 is NOT authorized to send mail for paypal.com.",
            evidence:
              "spf=fail smtp.mailfrom=bounce@paypal.com client-ip=185.220.101.44",
          },
          {
            id: "forged-auth",
            name: "Upstream Header Forgery Check",
            status: "fail",
            tag: "forged header detected",
            desc: "Sender injected a fake Authentication-Results header claiming 'dmarc=pass' before reaching your MX. Ignored by Moonmail.",
            evidence:
              "Untrusted upstream header: Authentication-Results: mail.paypal.com; dmarc=pass (injected prior to trusted gate)",
          },
        ],
      },
      {
        title: "Identity, Encryption & Content Safety",
        checks: [
          {
            id: "identity",
            name: "Header Identity & Reply-To Trap",
            status: "fail",
            tag: "Reply-To mismatch",
            desc: "From claims service@paypal.com, but Reply-To silently redirects replies to collect@drop-box.example.",
            evidence:
              "From: service@paypal.com | Reply-To: collect@drop-box.example | Return-Path: <x88@vps-9914.unknown-host.example>",
          },
          {
            id: "content",
            name: "Deceptive Links & Trackers",
            status: "fail",
            tag: "1 spoofed link · 3 trackers",
            desc: "Link text says paypal.com/security/verify, but actually points to https://paypa1-verify.example/login. 3 tracking pixels blocked.",
            evidence:
              'Visible: "paypal.com/security/verify" → Actual href: "https://paypa1-verify.example/login"',
          },
          {
            id: "crypto",
            name: "End-to-End Signature (S/MIME / PGP)",
            status: "neutral",
            tag: "unsigned",
            desc: "No cryptographic sender signature attached.",
            evidence: "Unsigned RFC 5322 message",
          },
        ],
      },
    ],
    routeSummary: {
      tone: "fail",
      text: "3 hops · Plaintext SMTP detected · Forged HELO hostname · Unverified VPS",
    },
    hops: [
      {
        step: 1,
        role: "Unverified Origin Host",
        status: "fail",
        host: "vps-9914.unknown-host.example",
        ip: "185.220.101.44",
        time: "07:19:04 UTC",
        delta: "origin",
        pipe: "plain",
        chips: [
          { text: "rDNS ✕ mismatch", tone: "fail" },
          { text: "Claimed HELO: mail.paypal.com", tone: "fail" },
          { text: "No TLS (Plain SMTP)", tone: "fail" },
        ],
        note: "Host claimed to be mail.paypal.com in HELO, but reverse DNS resolved to an unrelated VPS. Transmitted in plaintext!",
      },
      {
        step: 2,
        role: "Your Trusted Receiving Gate · Auth Boundary",
        boundary: true,
        status: "fail",
        host: "in3-smtp.messagingengine.com",
        ip: "103.168.172.52",
        time: "07:19:09 UTC",
        delta: "+5.1s",
        pipe: "tls",
        chips: [
          { text: "Received over SMTP (NO TLS)", tone: "fail" },
          { text: "DMARC=FAIL stamped here", tone: "fail" },
          { text: "Flagged forged header", tone: "fail" },
        ],
        note: "Your provider rejected the forged upstream auth header and recorded SPF/DKIM/DMARC failures.",
      },
      {
        step: 3,
        role: "Mailbox Delivery → Moonmail",
        status: "pass",
        host: "imap.fastmail.com → Local Archive",
        ip: "103.168.172.60",
        time: "07:19:10 UTC",
        delta: "+0.6s",
        pipe: null,
        chips: [
          { text: "IMAP TLSv1.3", tone: "pass" },
          { text: "Remote images blocked", tone: "pass" },
        ],
        note: "Connection from your provider to Moonmail was encrypted; remote images remain blocked.",
      },
    ],
    rawHeaders: [
      {
        tone: "fail",
        key: "Authentication-Results",
        val: "in3-smtp.messagingengine.com; dmarc=fail (p=reject) header.from=paypal.com; dkim=fail (body hash did not verify) header.d=bulk-send.example; spf=fail client-ip=185.220.101.44",
      },
      {
        tone: "fail",
        key: "Received",
        val: "from mail.paypal.com (vps-9914.unknown-host.example [185.220.101.44]) by in3-smtp.messagingengine.com with SMTP (NO TLS); Mon, 30 Nov 2026 07:19:09 +0000",
      },
      {
        tone: "fail",
        key: "Authentication-Results [UNTRUSTED]",
        val: "mail.paypal.com; dmarc=pass; spf=pass   ← injected before your receiving gate",
      },
      {
        tone: "fail",
        key: "Reply-To",
        val: "collect@drop-box.example",
      },
    ],
  },
};

const state = {
  direction: "sheet",
  scenario: "safe",
  modalOpen: true,
  sheetTab: "overview",
  expandedCheck: "dmarc",
  splitSelectedCheck: "dmarc",
  popoverRouteOpen: true,
};

function getScenario() {
  return SCENARIOS[state.scenario];
}

function allChecks(s) {
  return s.groups.flatMap((g) => g.checks);
}

function renderHops(s, compact = false) {
  return `
    <div class="route-summary">
      <div style="display:flex;align-items:center;gap:8px;min-width:0;">
        ${statusMark(s.routeSummary.tone)}
        <span><strong>Route summary:</strong> ${s.routeSummary.text}</span>
      </div>
    </div>
    <div class="route-chain">
      ${s.hops
        .map(
          (hop, idx) => `
        <div class="hop-item">
          <div class="hop-rail">
            <div class="hop-node ${hop.status}">${hop.step}</div>
            ${
              hop.pipe
                ? `<div class="hop-pipe ${hop.pipe}" title="${
                    hop.pipe === "plain"
                      ? "Unencrypted plaintext SMTP"
                      : hop.pipe === "warn"
                        ? "Older TLS 1.2"
                        : "Encrypted TLS 1.3"
                  }"></div>`
                : ""
            }
          </div>
          <div class="hop-card ${hop.boundary ? "boundary" : ""} ${hop.status}">
            <div class="hop-top">
              <span class="hop-role ${hop.boundary ? "boundary" : ""}">${hop.role}</span>
              <span class="hop-time">${hop.delta} · ${hop.time}</span>
            </div>
            <div class="hop-host">${hop.host} <span style="font-weight:400;color:var(--muted)">[${hop.ip}]</span></div>
            <div class="hop-meta">
              ${hop.chips
                .map((c) => `<span class="hop-chip ${c.tone}">${c.text}</span>`)
                .join("")}
            </div>
            ${
              !compact
                ? `<div class="hop-note ${hop.status === "fail" ? "fail" : ""}">${hop.note}</div>`
                : ""
            }
          </div>
        </div>
      `,
        )
        .join("")}
    </div>
  `;
}

function renderRawHeaders(s) {
  return `
    <div class="group-label">
      <span>Authenticated &amp; Routing Headers (Read-only)</span>
      <span>Highlighted by trust boundary</span>
    </div>
    <pre class="raw-box">${s.rawHeaders
      .map(
        (h) =>
          `<span class="raw-line ${h.tone}"><span class="raw-k">${h.key}:</span> ${escapeHTML(h.val)}</span>`,
      )
      .join("\n")}</pre>
  `;
}

function escapeHTML(str) {
  return str
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;");
}

function renderSheetModal(s) {
  const tab = state.sheetTab;
  let body = "";
  if (tab === "overview") {
    body = s.groups
      .map(
        (g) => `
      <div>
        <div class="group-label"><span>${g.title}</span></div>
        <div class="check-card">
          ${g.checks
            .map((c) => {
              const open = state.expandedCheck === c.id;
              return `
              <button class="check-row ${open ? "open" : ""}" data-toggle-check="${c.id}">
                ${statusMark(c.status)}
                <div class="check-main">
                  <div class="check-head">
                    <span class="check-name">${c.name}</span>
                    <span class="check-tag">${c.tag}</span>
                  </div>
                  <div class="check-desc">${c.desc}</div>
                  ${open ? `<div class="check-evidence">${escapeHTML(c.evidence)}</div>` : ""}
                </div>
                <span class="check-chevron">${ico("chevron", "sm")}</span>
              </button>
            `;
            })
            .join("")}
        </div>
      </div>
    `,
      )
      .join("");
  } else if (tab === "route") {
    body = renderHops(s, false);
  } else {
    body = renderRawHeaders(s);
  }

  return `
    <div class="modal-backdrop" ${state.modalOpen ? "" : "hidden"} data-backdrop>
      <div class="modal-sheet" role="dialog" aria-modal="true" aria-label="Message safety details">
        <div class="verdict-head ${s.tone}">
          <div class="verdict-top">
            <div class="verdict-shield ${s.tone}">${verdictIcon(s.tone)}</div>
            <div class="verdict-copy">
              <div class="verdict-title-row">
                <h3 class="verdict-title">${s.shortVerdict}</h3>
              </div>
              <p class="verdict-subtitle">${s.summary}</p>
            </div>
            <button class="close-btn" data-close-modal aria-label="Close modal">${ico("close")}</button>
          </div>
          <div class="pill-strip">
            ${s.pills
              .map(
                (p) =>
                  `<span class="pill ${p.tone}"><i class="dot ${p.tone}"></i>${p.label}</span>`,
              )
              .join("")}
          </div>
        </div>

        <div class="sheet-tabs" role="tablist">
          <button class="sheet-tab ${tab === "overview" ? "active" : ""}" data-tab="overview">
            Safety Checks <span class="tab-badge">${allChecks(s).length}</span>
          </button>
          <button class="sheet-tab ${tab === "route" ? "active" : ""}" data-tab="route">
            Route &amp; Gates <span class="tab-badge">${s.hops.length} hops</span>
          </button>
          <button class="sheet-tab ${tab === "headers" ? "active" : ""}" data-tab="headers">
            Raw Headers
          </button>
        </div>

        <div class="sheet-scroll">${body}</div>

        <div class="modal-footer">
          <div class="footer-left">
            <button class="btn-ghost" data-copy-report>Copy safety report</button>
            <button class="btn-ghost" data-tab="headers">Inspect raw headers</button>
          </div>
          <button class="btn-primary" data-close-modal>Done</button>
        </div>
      </div>
    </div>
  `;
}

function renderSplitModal(s) {
  const checks = allChecks(s);
  const selected =
    checks.find((c) => c.id === state.splitSelectedCheck) || checks[0];

  return `
    <div class="modal-backdrop" ${state.modalOpen ? "" : "hidden"} data-backdrop>
      <div class="modal-sheet wide" role="dialog" aria-modal="true" aria-label="Message safety and route diagnostic">
        <div class="verdict-head ${s.tone}">
          <div class="verdict-top">
            <div class="verdict-shield ${s.tone}">${verdictIcon(s.tone)}</div>
            <div class="verdict-copy">
              <div class="verdict-title-row">
                <h3 class="verdict-title">${s.shortVerdict}</h3>
              </div>
              <p class="verdict-subtitle">${s.summary}</p>
            </div>
            <button class="close-btn" data-close-modal aria-label="Close modal">${ico("close")}</button>
          </div>
          <div class="pill-strip">
            ${s.pills
              .map(
                (p) =>
                  `<span class="pill ${p.tone}"><i class="dot ${p.tone}"></i>${p.label}</span>`,
              )
              .join("")}
          </div>
        </div>

        <div class="split-grid">
          <div class="split-pane">
            ${s.groups
              .map(
                (g) => `
              <div>
                <div class="group-label"><span>${g.title}</span></div>
                <div class="check-card">
                  ${g.checks
                    .map(
                      (c) => `
                    <button class="check-row ${selected.id === c.id ? "selected" : ""}" data-select-check="${c.id}">
                      ${statusMark(c.status)}
                      <div class="check-main">
                        <div class="check-head">
                          <span class="check-name">${c.name}</span>
                          <span class="check-tag">${c.tag}</span>
                        </div>
                        <div class="check-desc">${c.desc}</div>
                      </div>
                    </button>
                  `,
                    )
                    .join("")}
                </div>
              </div>
            `,
              )
              .join("")}
          </div>

          <div class="split-pane">
            <div class="group-label">
              <span>Routing Path &amp; Host Gates</span>
              <span>Origin → Receiving MX</span>
            </div>
            ${renderHops(s, false)}
          </div>
        </div>

        <div class="evidence-drawer">
          <div style="display:flex;justify-content:space-between;align-items:center;">
            <span><b>Header evidence — ${selected.name}</b></span>
            <span class="check-tag">${selected.tag}</span>
          </div>
          <code>${escapeHTML(selected.evidence)}</code>
        </div>

        <div class="modal-footer">
          <div class="footer-left">
            <button class="btn-ghost" data-copy-report>Copy safety report</button>
          </div>
          <button class="btn-primary" data-close-modal>Done</button>
        </div>
      </div>
    </div>
  `;
}

function renderPopover(s) {
  const core = allChecks(s).slice(0, 4);
  const rest = allChecks(s).slice(4);
  return `
    <div class="safety-popover" ${state.modalOpen ? "" : "hidden"}>
      <div class="popover-caret" aria-hidden="true"></div>
      <div class="pop-head ${s.tone}">
        <div class="verdict-shield ${s.tone}" style="width:30px;height:30px;border-radius:8px;">${verdictIcon(s.tone)}</div>
        <div style="flex:1;min-width:0;">
          <div style="font-size:13px;font-weight:650;">${s.shortVerdict}</div>
          <div style="font-size:11px;color:var(--muted);">${s.fromAddr}</div>
        </div>
        <button class="close-btn" data-close-modal aria-label="Close popover">${ico("close")}</button>
      </div>
      <div class="pop-body">
        <div class="pop-matrix">
          ${core
            .map(
              (c) => `
            <div class="pop-tile">
              ${statusMark(c.status)}
              <div style="min-width:0;">
                <div class="pop-tile-title">${c.name.split(" ")[0]}</div>
                <div class="pop-tile-sub">${c.tag}</div>
              </div>
            </div>
          `,
            )
            .join("")}
        </div>

        <div class="check-card">
          ${rest
            .map(
              (c) => `
            <div class="check-row" style="cursor:default;padding:7px 10px;">
              ${statusMark(c.status)}
              <div class="check-main">
                <div class="check-head">
                  <span class="check-name" style="font-size:12px;">${c.name}</span>
                  <span class="check-tag">${c.tag}</span>
                </div>
                <div class="check-desc">${c.desc}</div>
              </div>
            </div>
          `,
            )
            .join("")}
        </div>

        <button class="pop-drawer-toggle" data-toggle-pop-route>
          <span style="display:inline-flex;align-items:center;gap:6px;">
            ${ico("server", "sm")} Route &amp; Host Gates (${s.hops.length} hops)
          </span>
          <span style="display:inline-flex;align-items:center;gap:6px;font-size:11px;color:var(--muted);">
            <i class="dot ${s.routeSummary.tone}"></i>
            ${state.popoverRouteOpen ? "Hide" : "Show"}
          </span>
        </button>

        ${state.popoverRouteOpen ? renderHops(s, true) : ""}
      </div>
      <div class="modal-footer" style="padding:8px 12px;">
        <button class="btn-ghost" data-copy-report style="font-size:11.5px;padding:5px 9px;">Copy report</button>
        <button class="btn-ghost" data-open-full-sheet style="font-size:11.5px;padding:5px 9px;">Open full inspector ↗</button>
      </div>
    </div>
  `;
}

function renderApp() {
  const s = getScenario();
  const listItems = Object.values(SCENARIOS)
    .map(
      (item) => `
      <button class="list-item ${item.id === state.scenario ? "selected" : ""}" data-select-scenario="${item.id}">
        <div class="list-item-top">
          <span class="list-item-sender">${item.fromName}</span>
          <span class="list-item-time">${item.date.replace("Today, ", "")}</span>
        </div>
        <div class="list-item-subject">${item.subject}</div>
        <div class="list-item-tag ${item.tone}">
          <i class="dot ${item.tone}"></i>${item.listTag}
        </div>
      </button>
    `,
    )
    .join("");

  const safetyButton = `
    <button class="safety-trigger ${s.tone}" data-toggle-modal aria-expanded="${state.modalOpen}">
      ${ico(s.tone === "pass" ? "shieldCheck" : s.tone === "warn" ? "shieldAlert" : "shieldX", "sm")}
      <span>${s.badge}</span>
    </button>
  `;

  const noticeLeft =
    state.direction === "popover"
      ? `<div class="popover-anchor-wrap">${safetyButton}${renderPopover(s)}</div>`
      : safetyButton;

  const modalOverlay =
    state.direction === "sheet"
      ? renderSheetModal(s)
      : state.direction === "split"
        ? renderSplitModal(s)
        : "";

  document.getElementById("canvas").innerHTML = `
    <div class="app-window">
      <div class="app-titlebar">
        <div class="lights" aria-hidden="true"><i></i><i></i><i></i></div>
        <div class="toolbar-group">
          <span class="toolbar-pill">Inbox · 3</span>
          <span class="toolbar-pill">Reply</span>
          <span class="toolbar-pill">Archive</span>
        </div>
        <div class="toolbar-spacer"></div>
        <div class="toolbar-group">
          <span class="toolbar-pill">Search mail…</span>
        </div>
      </div>

      <div class="app-body">
        <aside class="msg-list" aria-label="Sample inbox messages">
          <div class="list-header"><span>INBOX</span><span>3</span></div>
          ${listItems}
        </aside>

        <section class="reader-pane" aria-label="Message reader">
          <div class="reader-head">
            <div class="hdr-row"><span class="hdr-label">From</span><span class="hdr-val"><b>${s.fromName}</b> <span class="muted">&lt;${s.fromAddr}&gt;</span></span></div>
            <div class="hdr-row"><span class="hdr-label">To</span><span class="hdr-val">${s.toAddr}</span></div>
            <div class="hdr-row"><span class="hdr-label">Subject</span><span class="hdr-val subject">${s.subject}</span></div>
            <div class="hdr-row"><span class="hdr-label">Date</span><span class="hdr-val muted">${s.date}</span></div>
          </div>

          <div class="reader-notice">
            ${noticeLeft}
            <span class="notice-meta">${s.routeSummary.text}</span>
            <div class="notice-actions">
              <span class="notice-btn">Links…</span>
              <span class="notice-btn">Raw</span>
              <span class="notice-btn">HTML</span>
            </div>
          </div>

          <div class="reader-body">
            ${s.bodyHTML}
          </div>
        </section>
      </div>

      ${modalOverlay}
    </div>
  `;

  // Update design notes
  const meta = DIRECTIONS[state.direction];
  document.getElementById("note-number").textContent = meta.number;
  document.getElementById("note-title").textContent = meta.title;
  document.getElementById("note-body").textContent = meta.body;

  // Sync top controls
  document.querySelectorAll("[data-direction]").forEach((btn) => {
    btn.classList.toggle("active", btn.dataset.direction === state.direction);
  });
  document.querySelectorAll("[data-scenario]").forEach((btn) => {
    btn.classList.toggle("active", btn.dataset.scenario === state.scenario);
  });
}

let toastTimer;
function notify(msg) {
  const el = document.getElementById("feedback");
  el.textContent = msg;
  el.classList.add("visible");
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => el.classList.remove("visible"), 4000);
}

// Top controls
document.querySelectorAll("[data-direction]").forEach((btn) => {
  btn.addEventListener("click", () => {
    state.direction = btn.dataset.direction;
    state.modalOpen = true;
    renderApp();
  });
});

document.querySelectorAll("[data-scenario]").forEach((btn) => {
  btn.addEventListener("click", () => {
    state.scenario = btn.dataset.scenario;
    state.expandedCheck = "dmarc";
    state.splitSelectedCheck = "dmarc";
    state.modalOpen = true;
    renderApp();
  });
});

document.getElementById("theme").addEventListener("click", (e) => {
  const dark = document.body.classList.toggle("dark");
  e.target.textContent = dark ? "Light appearance" : "Dark appearance";
});

document.getElementById("pick").addEventListener("click", async () => {
  const meta = DIRECTIONS[state.direction];
  const summary = `Moonmail Safety Modal: I choose ${meta.label}.`;
  const data = {
    direction: state.direction,
    scenario: state.scenario,
    appearance: document.body.classList.contains("dark") ? "dark" : "light",
  };
  if (window.herdr?.send) {
    window.herdr.send(summary, data);
    notify("Choice ready in the notes panel — press Send to agent.");
  } else {
    try {
      await navigator.clipboard.writeText(summary);
      notify("Choice copied to clipboard.");
    } catch {
      notify(summary);
    }
  }
});

// Delegated interactions inside canvas
document.getElementById("canvas").addEventListener("click", (e) => {
  const scenarioBtn = e.target.closest("[data-select-scenario]");
  if (scenarioBtn) {
    state.scenario = scenarioBtn.dataset.selectScenario;
    state.expandedCheck = "dmarc";
    state.splitSelectedCheck = "dmarc";
    state.modalOpen = true;
    renderApp();
    return;
  }

  if (e.target.closest("[data-toggle-modal]")) {
    state.modalOpen = !state.modalOpen;
    renderApp();
    return;
  }

  if (
    e.target.closest("[data-close-modal]") ||
    (e.target.matches("[data-backdrop]") && state.modalOpen)
  ) {
    state.modalOpen = false;
    renderApp();
    return;
  }

  const tabBtn = e.target.closest("[data-tab]");
  if (tabBtn) {
    state.sheetTab = tabBtn.dataset.tab;
    renderApp();
    return;
  }

  const toggleCheck = e.target.closest("[data-toggle-check]");
  if (toggleCheck) {
    const id = toggleCheck.dataset.toggleCheck;
    state.expandedCheck = state.expandedCheck === id ? null : id;
    renderApp();
    return;
  }

  const selectCheck = e.target.closest("[data-select-check]");
  if (selectCheck) {
    state.splitSelectedCheck = selectCheck.dataset.selectCheck;
    renderApp();
    return;
  }

  if (e.target.closest("[data-toggle-pop-route]")) {
    state.popoverRouteOpen = !state.popoverRouteOpen;
    renderApp();
    return;
  }

  if (e.target.closest("[data-open-full-sheet]")) {
    state.direction = "sheet";
    state.sheetTab = "route";
    state.modalOpen = true;
    renderApp();
    return;
  }

  if (e.target.closest("[data-copy-report]")) {
    const s = getScenario();
    const lines = [
      `Moonmail Safety Report — ${s.shortVerdict}`,
      `From: ${s.fromName} <${s.fromAddr}>`,
      `Subject: ${s.subject}`,
      `Route: ${s.routeSummary.text}`,
      ...allChecks(s).map(
        (c) => `[${c.status.toUpperCase()}] ${c.name}: ${c.tag} — ${c.desc}`,
      ),
    ].join("\n");
    navigator.clipboard?.writeText(lines).catch(() => {});
    notify("Copied plain-text safety report.");
  }
});

document.addEventListener("keydown", (e) => {
  if (e.key === "Escape" && state.modalOpen) {
    state.modalOpen = false;
    renderApp();
  }
});

renderApp();
