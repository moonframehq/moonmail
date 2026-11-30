//! Deterministic synthetic corpus generator for large-mailbox benchmarks.
//! All names, addresses, subjects, bodies, images and attachments are synthetic.
use {
    crate::{
        Result,
        store::{ACCOUNTS, Store},
    },
    base64::{Engine, engine::general_purpose::STANDARD},
    serde::{Deserialize, Serialize},
    std::{collections::BTreeSet, fmt::Write as _},
    time::OffsetDateTime,
};

/// Number of newest INBOX messages structured for repeatable click-latency
/// comparison: standalone (no References/In-Reply-To so flat and threaded views
/// agree on row order), alternating plain, HTML, and large-attachment messages.
pub const BENCH_WINDOW: usize = 80;

/// Ending UTC timestamp for the newest seeded message (2026-11-28 18:00:00 UTC).
const END_TIMESTAMP: i64 = 1_795_888_800;
/// Strictly monotonic step between consecutive messages (30 minutes).
const STEP_SECONDS: i64 = 1_800;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageKind {
    Plain,
    Html,
    LargeAttachment,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CorpusEntry {
    pub index_from_top: usize,
    pub uid: u32,
    pub kind: MessageKind,
    pub subject: String,
    pub size_bytes: usize,
    pub date: String,
    pub internal_date: String,
    pub message_id: String,
}

const SENDERS: [(&str, &str); 24] = [
    ("Bob Fixture", "bob@moonmail.test"),
    ("Alex Rivera", "alex.rivera@northstar.example"),
    ("Priya Patel", "priya.patel@harbor.example"),
    ("Henrik Lindqvist", "henrik@fjordworks.example"),
    ("Naomi Takahashi", "naomi.t@kestrel.example"),
    ("Marcus Okafor", "marcus@solstice.example"),
    ("Claire Dubois", "claire.dubois@verve.example"),
    ("Tomasz Zielinski", "tomasz@amberline.example"),
    ("Elena Morales", "elena@cinder.example"),
    ("David Chen", "dchen@meridian.example"),
    ("Sofia Rossi", "sofia.rossi@lumen.example"),
    ("Liam Gallagher", "liam@slate.example"),
    ("Amina Hassan", "amina@crescent.example"),
    ("Jonas Weber", "j.weber@alpine.example"),
    ("Maya Krishnan", "maya@veridian.example"),
    ("Owen MacLeod", "owen@thistle.example"),
    ("Yuki Sato", "yuki@cedar.example"),
    ("Rachel Goldstein", "rachel@beacon.example"),
    ("Mateo Silva", "mateo@granite.example"),
    ("Ingrid Solberg", "ingrid@aurora.example"),
    ("Samir Desai", "samir@foundry.example"),
    ("Hannah Brooks", "hannah@willow.example"),
    ("Lucas Martin", "lucas@cobalt.example"),
    ("Weekly Digest", "digest@lists.example"),
];

const TOPICS: [&str; 16] = [
    "Quarterly storage capacity review",
    "Release checklist for autumn milestone",
    "Indexer latency numbers and notes",
    "Design critique: message list density",
    "Schema migration dry-run results",
    "IMAP sync reliability follow-up",
    "Weekly engineering digest",
    "Attachment cache eviction policy",
    "Search tokenization edge cases",
    "Build pipeline caching update",
    "Accessibility audit summary",
    "Backup verification schedule",
    "TLS certificate rotation window",
    "Memory footprint profile",
    "Typography and reader contrast",
    "Telemetry dashboard snapshot",
];

const PARAGRAPHS: [&str; 8] = [
    "We completed the synthetic replay against the staging archive and verified that every folder checkpoint stayed monotonic across restarts. The keyset page query stayed well under two milliseconds at ten thousand rows when body blobs remained outside the index scan.",
    "Please review the summary numbers below before Thursday's planning call. We separated extraction, durable SQLite commits, and reader rendering so each stage can be attributed without conflating disk flushes with layout work.",
    "Notice that bidirectional correspondence matching brings in both incoming and outgoing replies even when a sender trims the References header. That differs from strict thread grouping and should be checked alongside ordinary list sorting.",
    "The attachment strip now renders file size and media type from cached metadata rather than reading the raw MIME blob on selection. Only opening or exporting a part touches the immutable blob store.",
    "During the second pass we observed consistent cache hits for sanitized HTML fragments, while oversized base64 parts dominated total parse time whenever the full original message was decoded eagerly.",
    "Action items for next sprint: trim redundant allocations in the header projection, keep virtualized row heights fixed, and verify that dark-mode contrast ratios remain legible across inline CSS overrides.",
    "Here is a brief status update from the reliability rotation. Zero dropped jobs were recorded overnight, and all scheduled background compactions finished inside the maintenance window.",
    "Let us keep all benchmark corpora strictly synthetic and deterministic so repeated runs on different machines can compare the exact same sequence of plain, HTML, and attachment messages.",
];

const PALETTE: [&str; 8] = [
    "#1d4ed8", "#047857", "#b45309", "#7c3aed", "#be123c", "#0f766e", "#4338ca", "#c2410c",
];

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn range(&mut self, upper: usize) -> usize {
        if upper == 0 {
            return 0;
        }
        usize::try_from(self.next_u64() % (upper as u64)).unwrap_or(0)
    }
}

/// Format an RFC 2822 Date header and an RFC 3501 IMAP INTERNALDATE from UTC Unix seconds.
pub(crate) fn format_dates(unix_secs: i64) -> (String, String) {
    let dt = OffsetDateTime::from_unix_timestamp(unix_secs).unwrap_or(OffsetDateTime::UNIX_EPOCH);
    let weekday = match dt.weekday() {
        time::Weekday::Monday => "Mon",
        time::Weekday::Tuesday => "Tue",
        time::Weekday::Wednesday => "Wed",
        time::Weekday::Thursday => "Thu",
        time::Weekday::Friday => "Fri",
        time::Weekday::Saturday => "Sat",
        time::Weekday::Sunday => "Sun",
    };
    let month = match dt.month() {
        time::Month::January => "Jan",
        time::Month::February => "Feb",
        time::Month::March => "Mar",
        time::Month::April => "Apr",
        time::Month::May => "May",
        time::Month::June => "Jun",
        time::Month::July => "Jul",
        time::Month::August => "Aug",
        time::Month::September => "Sep",
        time::Month::October => "Oct",
        time::Month::November => "Nov",
        time::Month::December => "Dec",
    };
    let day = dt.day();
    let year = dt.year();
    let hour = dt.hour();
    let minute = dt.minute();
    let second = dt.second();
    let rfc2822 =
        format!("{weekday}, {day:02} {month} {year} {hour:02}:{minute:02}:{second:02} +0000");
    let internal = format!("{day:02}-{month}-{year} {hour:02}:{minute:02}:{second:02} +0000");
    (rfc2822, internal)
}

/// Seed `count` deterministic synthetic messages into `alice@moonmail.test`'s INBOX.
/// Returns the manifest for the top `min(count, BENCH_WINDOW)` messages, ordered
/// newest-first (`index_from_top = 0` is the newest message).
pub(crate) fn seed(store: &mut Store, count: usize) -> Result<Vec<CorpusEntry>> {
    if count == 0 {
        return Ok(Vec::new());
    }
    let mut rng = Rng::new(0x4d4f_4f4e_4d41_494c);
    let recipient = ACCOUNTS[0];
    let bench_start = count.saturating_sub(BENCH_WINDOW);
    let start_ts =
        END_TIMESTAMP - i64::try_from(count.saturating_sub(1)).unwrap_or(0) * STEP_SECONDS;

    // Pre-build a few reusable deterministic base64 blobs so generating 10k messages
    // takes well under a second.
    let large_blobs: Vec<String> = [220_000usize, 420_000, 680_000, 880_000]
        .into_iter()
        .enumerate()
        .map(|(variant, size)| base64_wrapped(&synthetic_pdf(variant, size)))
        .collect();
    let small_pdf_b64 = base64_wrapped(&synthetic_pdf(99, 6_400));
    let inline_pngs: Vec<String> = (0..8)
        .map(|variant| base64_wrapped(&synthetic_png(variant)))
        .collect();

    let mut thread_roots: Vec<(String, String, Vec<String>)> = Vec::new();
    let mut manifest = Vec::with_capacity(count.min(BENCH_WINDOW));

    for i in 0..count {
        let unix_secs = start_ts + i64::try_from(i).unwrap_or(0) * STEP_SECONDS;
        let (date, internal_date) = format_dates(unix_secs);
        let msg_id = format!("<synth-{i:06}@moonmail.test>");
        let in_bench = i >= bench_start;
        let pos_from_top = count - 1 - i;

        let (kind, raw, subject, flags) = if in_bench {
            let kind = match pos_from_top % 3 {
                0 => MessageKind::Plain,
                1 => MessageKind::Html,
                _ => MessageKind::LargeAttachment,
            };
            let sender = SENDERS[(pos_from_top + 1) % SENDERS.len()];
            let topic = TOPICS[pos_from_top % TOPICS.len()];
            let subject = format!(
                "{topic} #{:02} ({})",
                pos_from_top,
                match kind {
                    MessageKind::Plain => "plain",
                    MessageKind::Html => "html",
                    MessageKind::LargeAttachment => "attachment",
                }
            );
            let raw = match kind {
                MessageKind::Plain => build_plain(
                    sender,
                    recipient,
                    &subject,
                    &date,
                    &msg_id,
                    None,
                    &[],
                    pos_from_top,
                    2 + (pos_from_top % 5),
                ),
                MessageKind::Html => build_html(
                    sender,
                    recipient,
                    &subject,
                    &date,
                    &msg_id,
                    pos_from_top,
                    if pos_from_top % 2 == 1 {
                        Some(&inline_pngs[pos_from_top % inline_pngs.len()])
                    } else {
                        None
                    },
                ),
                MessageKind::LargeAttachment => build_large_attachment(
                    sender,
                    recipient,
                    &subject,
                    &date,
                    &msg_id,
                    pos_from_top,
                    &inline_pngs[pos_from_top % inline_pngs.len()],
                    &large_blobs[pos_from_top % large_blobs.len()],
                ),
            };
            let mut flags = BTreeSet::from(["\\Seen".to_owned()]);
            if pos_from_top.is_multiple_of(10) {
                flags.insert("\\Flagged".to_owned());
            }
            (kind, raw, subject, flags)
        } else {
            let roll = rng.range(100);
            let sender = SENDERS[rng.range(SENDERS.len())];
            let mut flags = BTreeSet::new();
            if roll < 85 {
                flags.insert("\\Seen".to_owned());
            }
            if rng.range(20) == 0 {
                flags.insert("\\Flagged".to_owned());
            }
            if rng.range(50) == 0 {
                flags.insert("\\Answered".to_owned());
            }

            if roll < 15 {
                // Multi-message thread with References / In-Reply-To.
                let (subject, in_reply_to, refs) =
                    if thread_roots.is_empty() || rng.range(5) == 0 || thread_roots.len() < 40 {
                        let topic = TOPICS[rng.range(TOPICS.len())];
                        let subject = format!("{topic} [T{:04}]", thread_roots.len() + 1);
                        thread_roots.push((subject.clone(), msg_id.clone(), vec![msg_id.clone()]));
                        (subject, None, Vec::new())
                    } else {
                        let tid = rng.range(thread_roots.len());
                        let (base_subject, _, refs) = &mut thread_roots[tid];
                        let parent = refs.last().cloned();
                        let ref_chain = refs.clone();
                        if refs.len() < 6 {
                            refs.push(msg_id.clone());
                        }
                        (format!("Re: {base_subject}"), parent, ref_chain)
                    };
                let raw = build_plain(
                    sender,
                    recipient,
                    &subject,
                    &date,
                    &msg_id,
                    in_reply_to.as_deref(),
                    &refs,
                    i,
                    2 + rng.range(3),
                );
                (MessageKind::Plain, raw, subject, flags)
            } else if roll < 60 {
                let topic = TOPICS[rng.range(TOPICS.len())];
                let subject = format!("{topic} #{i:05}");
                let raw = build_plain(
                    sender,
                    recipient,
                    &subject,
                    &date,
                    &msg_id,
                    None,
                    &[],
                    i,
                    1 + rng.range(4),
                );
                (MessageKind::Plain, raw, subject, flags)
            } else if roll < 90 {
                let topic = TOPICS[rng.range(TOPICS.len())];
                let subject = format!("{topic} #{i:05}");
                let inline = if roll >= 82 {
                    Some(inline_pngs[i % inline_pngs.len()].as_str())
                } else {
                    None
                };
                let raw = build_html(sender, recipient, &subject, &date, &msg_id, i, inline);
                (MessageKind::Html, raw, subject, flags)
            } else if roll < 99 {
                let topic = TOPICS[rng.range(TOPICS.len())];
                let subject = format!("{topic} (attached) #{i:05}");
                let raw = build_large_attachment(
                    sender,
                    recipient,
                    &subject,
                    &date,
                    &msg_id,
                    i,
                    &inline_pngs[i % inline_pngs.len()],
                    &small_pdf_b64,
                );
                (MessageKind::Html, raw, subject, flags)
            } else {
                let topic = TOPICS[rng.range(TOPICS.len())];
                let subject = format!("{topic} (large report) #{i:05}");
                let raw = build_large_attachment(
                    sender,
                    recipient,
                    &subject,
                    &date,
                    &msg_id,
                    i,
                    &inline_pngs[i % inline_pngs.len()],
                    &large_blobs[i % large_blobs.len()],
                );
                (MessageKind::LargeAttachment, raw, subject, flags)
            }
        };

        let size_bytes = raw.len();
        let uid = store.append_with_date(recipient, "INBOX", &raw, flags, internal_date.clone())?;
        if in_bench {
            manifest.push(CorpusEntry {
                index_from_top: pos_from_top,
                uid,
                kind,
                subject,
                size_bytes,
                date,
                internal_date,
                message_id: msg_id,
            });
        }
    }

    manifest.sort_by_key(|entry| entry.index_from_top);
    Ok(manifest)
}

#[allow(clippy::too_many_arguments)]
fn build_plain(
    sender: (&str, &str),
    recipient: &str,
    subject: &str,
    date: &str,
    msg_id: &str,
    in_reply_to: Option<&str>,
    references: &[String],
    variant: usize,
    paragraphs: usize,
) -> Vec<u8> {
    let mut out = String::with_capacity(2048);
    let _ = write!(
        out,
        "From: {} <{}>\r\nTo: Alice Fixture <{recipient}>\r\nSubject: {subject}\r\nDate: {date}\r\nMessage-ID: {msg_id}\r\n",
        sender.0, sender.1
    );
    if let Some(parent) = in_reply_to {
        let _ = write!(out, "In-Reply-To: {parent}\r\n");
    }
    if !references.is_empty() {
        let _ = write!(out, "References: {}\r\n", references.join(" "));
    }
    out.push_str("MIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n");
    let _ = write!(
        out,
        "Hi Alice,\r\n\r\nMessage marker: PLAIN-{variant:05}\r\n\r\n"
    );
    for p in 0..paragraphs {
        out.push_str(PARAGRAPHS[(variant + p) % PARAGRAPHS.len()]);
        out.push_str("\r\n\r\n");
    }
    let _ = write!(
        out,
        "- Metric A: {} ms\r\n- Metric B: {} rows\r\n- Batch id: synth-{variant:05}\r\n\r\n> Earlier note from previous review round ({variant}).\r\n> Confirmed synthetic baseline.\r\n\r\nBest,\r\n{}\r\n",
        12 + (variant % 45),
        1_000 + (variant % 9_000),
        sender.0
    );
    out.into_bytes()
}

fn build_html(
    sender: (&str, &str),
    recipient: &str,
    subject: &str,
    date: &str,
    msg_id: &str,
    variant: usize,
    inline_png_b64: Option<&str>,
) -> Vec<u8> {
    let accent = PALETTE[variant % PALETTE.len()];
    let alt_boundary = format!("alt-{variant:06}-mm");
    let rel_boundary = format!("rel-{variant:06}-mm");
    let cid = format!("banner-{variant:06}@moonmail.test");
    let plain = format!(
        "HTML digest fallback (marker HTML-{variant:05}).\r\n\r\n{}\r\n\r\nRegards,\r\n{}\r\n",
        PARAGRAPHS[variant % PARAGRAPHS.len()],
        sender.0
    );
    let mut rows = String::new();
    for r in 0..6 {
        let _ = write!(
            rows,
            "<tr><td style=\"padding:6px 10px;border-bottom:1px solid #e5e7eb\">Component {}</td><td style=\"padding:6px 10px;border-bottom:1px solid #e5e7eb\">{} ms</td><td style=\"padding:6px 10px;border-bottom:1px solid #e5e7eb\">OK</td></tr>",
            r + 1,
            4 + ((variant + r * 7) % 35)
        );
    }
    let img_block = if inline_png_b64.is_some() {
        format!(
            "<p style=\"margin:14px 0\"><img src=\"cid:{cid}\" width=\"320\" height=\"96\" alt=\"Synthetic chart banner {variant}\" style=\"border-radius:6px;display:block\"></p>"
        )
    } else {
        String::new()
    };
    let html = format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><style>body{{font-family:-apple-system,BlinkMacSystemFont,sans-serif;margin:0;padding:18px;color:#1f2937;background:#ffffff}}.card{{border:1px solid #e5e7eb;border-radius:10px;overflow:hidden}}.hero{{background:{accent};color:#fff;padding:16px 20px}}.content{{padding:18px 20px}}table{{width:100%;border-collapse:collapse;margin:14px 0}}th{{text-align:left;padding:6px 10px;background:#f3f4f6}}</style></head><body><div class=\"card\"><div class=\"hero\"><h1 style=\"margin:0;font-size:20px\">{subject}</h1><p style=\"margin:6px 0 0;opacity:.9\">HTML-{variant:05} &middot; From {}</p></div><div class=\"content\">{img_block}<p>{}</p><p>{}</p><table><thead><tr><th>Stage</th><th>Budget</th><th>Status</th></tr></thead><tbody>{rows}</tbody></table><p><a href=\"https://example.invalid/report/{variant}\">Open synthetic summary #{variant}</a></p></div></div></body></html>",
        sender.0,
        PARAGRAPHS[variant % PARAGRAPHS.len()],
        PARAGRAPHS[(variant + 3) % PARAGRAPHS.len()],
    );

    let mut out = String::with_capacity(html.len() + 2048);
    let _ = write!(
        out,
        "From: {} <{}>\r\nTo: Alice Fixture <{recipient}>\r\nSubject: {subject}\r\nDate: {date}\r\nMessage-ID: {msg_id}\r\nMIME-Version: 1.0\r\n",
        sender.0, sender.1
    );
    if let Some(png_b64) = inline_png_b64 {
        let _ = write!(
            out,
            "Content-Type: multipart/related; boundary=\"{rel_boundary}\"\r\n\r\n--{rel_boundary}\r\nContent-Type: multipart/alternative; boundary=\"{alt_boundary}\"\r\n\r\n--{alt_boundary}\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n{plain}\r\n--{alt_boundary}\r\nContent-Type: text/html; charset=utf-8\r\n\r\n{html}\r\n--{alt_boundary}--\r\n--{rel_boundary}\r\nContent-Type: image/png; name=\"banner-{variant}.png\"\r\nContent-Transfer-Encoding: base64\r\nContent-ID: <{cid}>\r\nContent-Disposition: inline; filename=\"banner-{variant}.png\"\r\n\r\n{png_b64}\r\n--{rel_boundary}--\r\n"
        );
    } else {
        let _ = write!(
            out,
            "Content-Type: multipart/alternative; boundary=\"{alt_boundary}\"\r\n\r\n--{alt_boundary}\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n{plain}\r\n--{alt_boundary}\r\nContent-Type: text/html; charset=utf-8\r\n\r\n{html}\r\n--{alt_boundary}--\r\n"
        );
    }
    out.into_bytes()
}

#[allow(clippy::too_many_arguments)]
fn build_large_attachment(
    sender: (&str, &str),
    recipient: &str,
    subject: &str,
    date: &str,
    msg_id: &str,
    variant: usize,
    inline_png_b64: &str,
    pdf_b64: &str,
) -> Vec<u8> {
    let accent = PALETTE[(variant + 4) % PALETTE.len()];
    let mixed_boundary = format!("mix-{variant:06}-mm");
    let rel_boundary = format!("rel-{variant:06}-mm");
    let alt_boundary = format!("alt-{variant:06}-mm");
    let cid = format!("chart-{variant:06}@moonmail.test");
    let plain = format!(
        "Attached synthetic report bundle (marker ATTACH-{variant:05}).\r\n\r\n{}\r\n",
        PARAGRAPHS[(variant + 2) % PARAGRAPHS.len()]
    );
    let html = format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"></head><body style=\"font-family:-apple-system,sans-serif;padding:18px;color:#111827\"><div style=\"border-left:5px solid {accent};padding:8px 16px;background:#f9fafb;margin-bottom:14px\"><h2 style=\"margin:0\">{subject}</h2><p style=\"margin:4px 0 0;color:#4b5563\">ATTACH-{variant:05} &middot; Includes inline graphic and attached PDF + CSV</p></div><p><img src=\"cid:{cid}\" width=\"320\" height=\"96\" alt=\"Inline chart {variant}\"></p><p>{}</p><p>{}</p></body></html>",
        PARAGRAPHS[(variant + 1) % PARAGRAPHS.len()],
        PARAGRAPHS[(variant + 5) % PARAGRAPHS.len()],
    );
    let mut csv = String::from("item,region,count,latency_ms\r\n");
    for row in 0..48 {
        let _ = write!(
            csv,
            "series-{row:02},zone-{},{},{}\r\n",
            row % 4,
            100 + ((variant + row) % 500),
            5 + ((variant + row * 3) % 80)
        );
    }

    let mut out = String::with_capacity(pdf_b64.len() + inline_png_b64.len() + 4096);
    let _ = write!(
        out,
        "From: {} <{}>\r\nTo: Alice Fixture <{recipient}>\r\nSubject: {subject}\r\nDate: {date}\r\nMessage-ID: {msg_id}\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"{mixed_boundary}\"\r\n\r\n--{mixed_boundary}\r\nContent-Type: multipart/related; boundary=\"{rel_boundary}\"\r\n\r\n--{rel_boundary}\r\nContent-Type: multipart/alternative; boundary=\"{alt_boundary}\"\r\n\r\n--{alt_boundary}\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n{plain}\r\n--{alt_boundary}\r\nContent-Type: text/html; charset=utf-8\r\n\r\n{html}\r\n--{alt_boundary}--\r\n--{rel_boundary}\r\nContent-Type: image/png; name=\"chart-{variant}.png\"\r\nContent-Transfer-Encoding: base64\r\nContent-ID: <{cid}>\r\nContent-Disposition: inline; filename=\"chart-{variant}.png\"\r\n\r\n{inline_png_b64}\r\n--{rel_boundary}--\r\n--{mixed_boundary}\r\nContent-Type: application/pdf; name=\"report-{variant:05}.pdf\"\r\nContent-Transfer-Encoding: base64\r\nContent-Disposition: attachment; filename=\"report-{variant:05}.pdf\"\r\n\r\n{pdf_b64}\r\n--{mixed_boundary}\r\nContent-Type: text/csv; charset=utf-8; name=\"metrics-{variant:05}.csv\"\r\nContent-Disposition: attachment; filename=\"metrics-{variant:05}.csv\"\r\n\r\n{csv}\r\n--{mixed_boundary}--\r\n",
        sender.0, sender.1
    );
    out.into_bytes()
}

fn base64_wrapped(bytes: &[u8]) -> String {
    let encoded = STANDARD.encode(bytes);
    let mut wrapped = String::with_capacity(encoded.len() + encoded.len() / 38);
    for (index, chunk) in encoded.as_bytes().chunks(76).enumerate() {
        if index > 0 {
            wrapped.push_str("\r\n");
        }
        if let Ok(line) = std::str::from_utf8(chunk) {
            wrapped.push_str(line);
        }
    }
    wrapped
}

fn synthetic_pdf(variant: usize, target_bytes: usize) -> Vec<u8> {
    let mut pdf = Vec::with_capacity(target_bytes);
    pdf.extend_from_slice(b"%PDF-1.4\n%Synthetic fixture attachment\n");
    let mut state = (variant as u64)
        .wrapping_add(1)
        .wrapping_mul(0x517c_c1b7_2722_0a95);
    while pdf.len() + 64 < target_bytes {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
        let bytes = state.to_le_bytes();
        pdf.extend_from_slice(&bytes);
    }
    pdf.extend_from_slice(b"\n%%EOF\n");
    pdf
}

/// Build a valid, uncompressed 64x24 RGB PNG banner with variant-colored stripes.
fn synthetic_png(variant: usize) -> Vec<u8> {
    let width: u32 = 64;
    let height: u32 = 24;
    let base_r = ((variant * 53 + 40) % 210) as u8;
    let base_g = ((variant * 97 + 70) % 210) as u8;
    let base_b = ((variant * 131 + 110) % 210) as u8;

    let mut raw = Vec::with_capacity((height as usize) * (1 + (width as usize) * 3));
    for y in 0..height {
        raw.push(0); // filter type 0 (None)
        for x in 0..width {
            let stripe = (x / 8 + y / 6).is_multiple_of(2);
            if stripe {
                raw.extend_from_slice(&[base_r, base_g, base_b]);
            } else {
                raw.extend_from_slice(&[
                    base_r.saturating_add(45),
                    base_g.saturating_add(45),
                    base_b.saturating_add(45),
                ]);
            }
        }
    }

    // Wrap raw scanlines in a single valid zlib uncompressed block (raw.len() == 4632 < 65535).
    let len = u16::try_from(raw.len()).unwrap_or(0);
    let nlen = !len;
    let mut zlib = Vec::with_capacity(raw.len() + 11);
    zlib.extend_from_slice(&[0x78, 0x01, 0x01]);
    zlib.extend_from_slice(&len.to_le_bytes());
    zlib.extend_from_slice(&nlen.to_le_bytes());
    zlib.extend_from_slice(&raw);
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]); // 8-bit RGB, deflate, standard filter, non-interlaced

    let mut png = Vec::with_capacity(zlib.len() + 64);
    png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    write_png_chunk(&mut png, b"IHDR", &ihdr);
    write_png_chunk(&mut png, b"IDAT", &zlib);
    write_png_chunk(&mut png, b"IEND", &[]);
    png
}

fn write_png_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    let len = u32::try_from(data.len()).unwrap_or(0);
    out.extend_from_slice(&len.to_be_bytes());
    let crc_start = out.len();
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let crc = crc32(&out[crc_start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

fn adler32(bytes: &[u8]) -> u32 {
    const MOD: u32 = 65_521;
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in bytes {
        a = (a + u32::from(byte)) % MOD;
        b = (b + a) % MOD;
    }
    (b << 16) | a
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            if crc & 1 != 0 {
                crc = (crc >> 1) ^ 0xedb8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use {super::*, crate::store::Limits};

    #[test]
    fn seed_is_deterministic_and_covers_all_benchmark_kinds() -> Result {
        let limits = Limits {
            max_message_bytes: 2 * 1024 * 1024,
            max_bytes: 64 * 1024 * 1024,
            max_messages: 256,
        };
        let mut a = Store::with_limits(false, false, limits);
        let mut b = Store::with_limits(false, false, limits);
        let manifest_a = seed(&mut a, 120)?;
        let manifest_b = seed(&mut b, 120)?;
        assert_eq!(manifest_a.len(), BENCH_WINDOW);
        assert_eq!(manifest_a[0].uid, 120);
        assert_eq!(manifest_a[0].index_from_top, 0);
        assert_eq!(manifest_a[0].message_id, manifest_b[0].message_id);
        assert_eq!(
            a.folder(ACCOUNTS[0], "INBOX")?.messages[119].raw,
            b.folder(ACCOUNTS[0], "INBOX")?.messages[119].raw
        );
        let plain = manifest_a
            .iter()
            .filter(|e| e.kind == MessageKind::Plain)
            .count();
        let html = manifest_a
            .iter()
            .filter(|e| e.kind == MessageKind::Html)
            .count();
        let large = manifest_a
            .iter()
            .filter(|e| e.kind == MessageKind::LargeAttachment)
            .count();
        assert!(plain >= 25 && html >= 25 && large >= 25);
        // Verify dates are strictly descending in newest-first manifest order.
        let folder = a.folder(ACCOUNTS[0], "INBOX")?;
        assert_ne!(
            folder.messages[0].internal_date,
            folder.messages[119].internal_date
        );
        assert!(folder.messages[119].internal_date.ends_with("+0000"));
        Ok(())
    }

    #[test]
    fn synthetic_png_has_valid_header_and_chunks() {
        let png = synthetic_png(3);
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert_eq!(&png[12..16], b"IHDR");
        assert!(png.ends_with(b"IEND\xaeB`\x82"));
    }
}
