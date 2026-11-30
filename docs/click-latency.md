# Moonmail vs MailMate 2.0 Click-to-Pixels Latency (10,000 Messages)

End-to-end measurement of the question: **from the moment the user selects the next message in a 10,000-message Inbox, how long until the reader displays it**, comparing Moonmail (main checkout's current performance work, release and dev builds) against MailMate 2.0 (r6272, universal) inside the same macOS virtual machine against the same synthetic IMAP server.

## Environment & Hardware Caveats

| Property | Value |
| --- | --- |
| Guest VM | Sheprd macOS VM `default-2` |
| CPU / Memory | 4 virtual CPUs (`Apple M1 Ultra (Virtual)`), 8 GiB RAM |
| Guest OS | macOS 27.2.1 (Build `26B131`, arm64) |
| Display | `2560 × 1440` pixels (`1280 × 720` logical points at 2× Retina), **60 Hz** reported refresh rate (16.67 ms vsync quantization) |
| Window geometry | Identical maximized frame `(0, 30, 1280, 690)` logical points for both apps |
| Moonmail under test | Built from `/Users/penso/code/moonmail` (commit `03f4d52` + uncommitted perf changes) into `/tmp/mm-bench-target` without modifying main; **MailMate layout**, default WebKit reader, offline mode |
| MailMate under test | MailMate 2.0 beta `r6272` (universal arm64; 1.13.2 is x86-only and the VM has no Rosetta), account offline |

> **Honest VM caveat:** Virtualized timings on 4 vCPUs / 8 GiB RAM with a 60 Hz virtual display and a shared host Mac (running a second VM concurrently) differ from bare-metal Apple Silicon (120 Hz ProMotion, native GPU/display pipeline, no hypervisor scheduling contention). Both apps were measured on the same VM, at the same window size, against the exact same 10,000-message corpus, and with no sync running; host load jitter across passes is reported explicitly below rather than hidden.

## Server & Synthetic Corpus

We used Moonmail's own `moonmail-test-maild` rather than falling back to Stalwart 0.15.5. After adding opt-in large-corpus flags (`--seed-corpus 10000 --no-idle --io-timeout 300`), real per-message `INTERNALDATE`, lazy MIME parsing in `FETCH`, and `MODSEQ` fetch-item support:

- Startup seeded 10,000 deterministic synthetic messages into `alice@moonmail.test`'s `INBOX` in <1 second (~143 MiB RSS) and wrote `corpus.json`.
- **MailMate 2.0 r6272** connected directly over IMAP STARTTLS (`localhost:1143`) and synced all 10,000 messages (`102 MiB` `.eml` files + `15 MiB` database) in ~20 seconds.
- **Moonmail** connected over IMAP implicit TLS (`localhost:1993`, using a SHA-256 `certificate_pins` entry in `account.json`) and synced + FTS5-indexed all 10,000 messages (`1,480` unread, matching MailMate's exact unread count).
- Once both clients reached 10,000 messages, `moonmail-test-maild` was stopped, MailMate marked the account unavailable/offline, and Moonmail was set to `offline: true` + `sync_paused: true`, guaranteeing zero background network or sync activity during measurement.

### Corpus Composition (`--seed-corpus 10000`)

- **Bulk (`#80..#9999`, 9,920 messages):** synthetic mix of ~15% multi-message threads with `In-Reply-To`/`References` chains, ~45% plain text, ~30% styled HTML (some with embedded valid `cid:` PNG banners), ~9% medium messages with small PDF/CSV attachments, and ~1% large attachment messages (300 KiB – 1.2 MiB); ~85% `\Seen`, ~15% unread (`1,480` total), ~5% `\Flagged`, ~2% `\Answered`, spanning ~208 days with strictly monotonic 30-minute timestamps.
- **Benchmark window (`#00..#79`, newest 80 messages):** standalone (no `References`/`In-Reply-To`, so threaded and flat views display the exact same newest-first order in both apps), already `\Seen` (so warm runs never trigger read-flag writes), alternating deterministically across three message types:
  - `plain` (`#00, #03, #06, ...`): multi-paragraph plain text with bullet metrics and quoted reply (`~0.9–1.9 KiB`)
  - `html` (`#01, #04, #07, ...`): `multipart/alternative` (and `multipart/related` with valid inline `cid:` PNG on every other HTML message), styled CSS header, 6-row table (`~3.3–10.3 KiB`)
  - `large_attachment` (`#02, #05, #08, ...`): `multipart/mixed` with plain + styled HTML + inline `cid:` PNG + large base64 synthetic PDF (`220–880 KiB` binary) + CSV (`~311 KiB – 1.21 MiB` raw MIME)

## Measurement Method

1. **Tool:** [scripts/click-latency/measure.swift](../scripts/click-latency/measure.swift) uses `ScreenCaptureKit` (`SCStream`, `kCVPixelFormatType_32BGRA`, `showsCursor = false`, requested `120 Hz`, delivering at the display's 60 Hz native cadence) and `CGEvent` keyboard injection (`cghidEventTap`).
2. **Timestamps:** Event post time (`post_host_s`) and frame presentation timestamps (`CMSampleBufferGetPresentationTimeStamp`) both use `CMClockGetHostTimeClock()`, avoiding clock skew. Every step also records wall-clock arrival time (`wall_ms`) and `post_epoch_ms` for correlating Moonmail's `RUST_LOG=moonmail::perf=debug,moonframe::perf=debug` logs.
3. **Metrics:**
   - **List highlight (`list_pts_ms`):** first `.complete` frame after event post where ≥40 pixels in the message-list ROI change by >10/255 on any RGB channel.
   - **Reader first change (`reader_first_pts_ms`):** first `.complete` frame where ≥40 pixels in the reader-pane ROI change relative to the pre-event baseline.
   - **Reader settle (`reader_settle_pts_ms`):** presentation timestamp of the *last* frame where ≥40 pixels in the reader-pane ROI changed relative to the previous committed frame, once the ROI stays unchanged for **100 ms**.
4. **Input & sequence:** Starting from row `#00` at the top of `Inbox (10,000 messages)`, each pass steps through the exact same **60 messages** (`#01..#60`: 20 `plain`, 20 `html`, 20 `large_attachment`) with a 450 ms quiet pause after settle so no frames bleed across steps.
   - **MailMate 2.0:** `Down` arrow (keycode `125`), list ROI `(210, 116, 680, 224)`, reader ROI `(215, 360, 1040, 340)` (header + body). Three clean warm passes after warm-up (`n = 180` warm selections, `0` timeouts).
   - **Moonmail (release & dev):** `Cmd+Down` (`secondary-down`, keycode `125` + `maskCommand`, because bare `Down` is not bound to `Next Message` in `main.luau`), list ROI `(265, 102, 645, 326)`, reader ROI `(660, 462, 600, 253)` (header + toolbar + `WKWebView` body). One cold warm-up pass + two warm passes per build (`n = 120` warm selections per build, `0` timeouts), plus a 12-step `WKWebView` body-only ROI `(665, 600, 585, 112)` sanity check on release to verify WebKit body paint latency matches the full reader ROI.

All raw JSONL outputs, `corpus.json`, and Moonmail perf logs live under `scripts/click-latency/results/` and are analyzed by [scripts/click-latency/analyze.py](../scripts/click-latency/analyze.py).

## Results Summary (Warm Runs, 10,000 Messages)

All figures are `CMSampleBuffer` presentation timestamps in milliseconds (`p50 / p95 / max`).

### Pooled Warm Comparison

| App | Message type | n | List highlight p50 / p95 / max (ms) | Reader first change p50 / p95 / max (ms) | Reader settle p50 / p95 / max (ms) |
| --- | --- | ---: | --- | --- | --- |
| **Moonmail (release)** | **all** | 120 | 96.1 / 157.8 / 161.0 *(n=30†)* | **89.6 / 134.7 / 198.8** | **95.4 / 203.5 / 258.7** |
| Moonmail (release) | plain | 40 | 91.0 / 159.9 / 161.0 *(n=10†)* | 80.8 / 137.0 / 158.7 | 95.8 / 164.1 / 258.7 |
| Moonmail (release) | html | 40 | 100.8 / 138.9 / 140.2 *(n=10†)* | 95.5 / 132.9 / 198.8 | 95.5 / 141.5 / 198.8 |
| Moonmail (release) | large_attachment | 40 | 96.1 / 135.4 / 136.1 *(n=10†)* | 88.8 / 121.9 / 136.1 | 94.5 / 206.6 / 237.9 |
| **Moonmail (dev, `just run`)** | **all** | 120 | 108.3 / 159.8 / 241.6 *(n=30†)* | **95.7 / 124.2 / 241.6** | **102.5 / 207.1 / 246.0** |
| Moonmail (dev) | plain | 40 | 106.1 / 135.7 / 140.8 *(n=10†)* | 92.6 / 118.5 / 129.4 | 100.7 / 123.3 / 140.8 |
| Moonmail (dev) | html | 40 | 103.9 / 188.6 / 241.6 *(n=10†)* | 100.7 / 125.0 / 241.6 | 102.1 / 130.8 / 241.6 |
| Moonmail (dev) | large_attachment | 40 | 120.7 / 159.8 / 162.6 *(n=10†)* | 93.0 / 123.9 / 156.4 | 106.7 / 218.0 / 246.0 |
| **MailMate 2.0 (r6272)** | **all** | 180 | 90.9 / 201.7 / 549.4 | **173.2 / 425.0 / 1398.0** | **210.7 / 457.5 / 1398.0** |
| MailMate 2.0 (r6272) | plain | 60 | 90.4 / 224.0 / 257.6 | 158.5 / 374.4 / 468.3 | 189.8 / 409.5 / 468.3 |
| MailMate 2.0 (r6272) | html | 60 | 88.5 / 176.2 / 268.2 | 156.9 / 384.2 / 496.3 | 205.9 / 441.3 / 596.3 |
| MailMate 2.0 (r6272) | large_attachment | 60 | 102.6 / 241.8 / 549.4 | 199.5 / 477.3 / 1398.0 | 238.4 / 502.2 / 1398.0 |

*† Moonmail's message list viewport holds 15 rows and does not auto-scroll to keep the selected row visible during `Cmd+Down`, so list highlight pixels were observable on rows `#01..#15` (`n=15` per 60-step pass, `n=30` pooled).*

### Per-Pass Raw Breakdown (Showing VM Load Variance)

| Run | n | List p50 / p95 / max (ms) | Reader first p50 / p95 / max (ms) | Reader settle p50 / p95 / max (ms) |
| --- | ---: | --- | --- | --- |
| MailMate 2.0 `warm1` | 60 | 123.7 / 258.1 / 549.4 | 253.4 / 459.3 / 1398.0 | 281.2 / 500.5 / 1398.0 |
| MailMate 2.0 `warm2` *(quietest VM pass)* | 60 | 77.6 / 93.2 / 96.0 | 123.9 / 163.2 / 174.2 | 146.6 / 206.8 / 222.9 |
| MailMate 2.0 `warm3` | 60 | 106.7 / 173.8 / 289.1 | 199.5 / 440.6 / 572.0 | 240.2 / 455.2 / 596.3 |
| Moonmail release `cold` *(first pass)* | 60 | 98.2 / 145.2 / 190.7 *(n=15)* | 96.7 / 174.8 / 301.0 | 106.1 / 249.8 / 434.3 |
| Moonmail release `warm1` | 60 | 132.5 / 159.4 / 161.0 *(n=15)* | 91.5 / 141.0 / 198.8 | 98.1 / 205.8 / 258.7 |
| Moonmail release `warm2` *(quietest VM pass)* | 60 | 90.2 / 107.1 / 116.5 *(n=15)* | 84.5 / 112.6 / 118.8 | 91.0 / 122.7 / 216.6 |
| Moonmail release `body-only` *(WebKit ROI only)* | 12 | 93.6 / 101.4 / 101.8 | 89.4 / 108.9 / 117.5 | 94.3 / 152.8 / 195.8 |
| Moonmail dev `cold` *(first pass)* | 60 | 150.7 / 194.3 / 214.7 *(n=15)* | 110.3 / 220.3 / 1424.0 | 139.8 / 251.0 / 1557.4 |
| Moonmail dev `warm1` | 60 | 100.1 / 135.2 / 162.6 *(n=15)* | 94.9 / 108.6 / 129.3 | 103.8 / 205.2 / 246.0 |
| Moonmail dev `warm2` | 60 | 123.6 / 182.0 / 241.6 *(n=15)* | 97.0 / 129.4 / 241.6 | 100.6 / 213.9 / 241.6 |

Key takeaways from the raw numbers:
- Even comparing Moonmail release's quiet pass (`warm2`: **91.0 ms** p50 settle, **122.7 ms** p95) against MailMate 2.0's quietest pass (`warm2`: **146.6 ms** p50 settle, **206.8 ms** p95), **Moonmail release is ~1.6× faster at p50 and ~1.7× faster at p95** (and ~2.2× faster on pooled warm medians: `95.4 ms` vs `210.7 ms`).
- **MailMate 2.0** highlights the list row slightly faster on its quietest pass (`77.6 ms` vs `90.2 ms`), but then spends another `~70–100 ms` before its WebKit reader settles (and scales more noticeably with large attachments: `179.2 ms` p50 on `warm2`, `238.4 ms` pooled).
- **Moonmail dev** (`just run`) is only **~7 ms slower** than release (`102.5 ms` vs `95.4 ms` p50 warm) because `[profile.dev.package."*"] opt-level = 2` already optimizes `rusqlite`, `mail-parser`, `mlua`, `gpui`, and `moonframe`, leaving only unoptimized `moonmail-app` Rust code (+1.0 ms in `select`, +1.5 ms in `publish`).
- **WebKit body-only verification (`665,600,585,112`)** confirmed that `WKWebView` body pixels themselves settle at `94.3 ms` p50 (plain `93.9 ms`, html `96.6 ms`, large_attachment `94.3 ms` p50 / `195.8 ms` max), matching the full reader ROI (`95.4 ms` p50 / `203.5 ms` p95).

## Where Moonmail's Time Goes (Perf Log Attribution)

Correlating `post_epoch_ms` from `moonmail-release-warm{1,2}.jsonl` with `moonmail-release-perf.log` (lines `1323..3362`, 2,040 tracing lines, `n = 120` warm selections):

### End-to-End Click Waterfall (Moonmail Release, Warm Pooled)

| Step (from `CGEvent` post at `t = 0 ms`) | Stage duration p50 / p95 / max (ms) | Cumulative finish offset p50 / p95 (ms) | Source in perf log |
| --- | --- | --- | --- |
| 1. OS dispatch + `message to shell` (`shell_update` + 1 shell Luau view) | 9.9 / 14.7 / 22.6 | **11.5 / 20.1** | `moonframe::perf: message to shell` |
| 2. Provider `action.move` (`select` + `publish`) | 8.2 / 16.4 / 26.7 | **20.0 / 39.0** | `moonmail::perf: name="action" detail="move"` |
| &nbsp;&nbsp;├─ `select` total | 6.2 / 11.2 / 19.2 | 18.2 / 34.6 | `name="select"` |
| &nbsp;&nbsp;│&nbsp;&nbsp;├─ `refresh.page` (SQLite page query) | **4.8 / 8.2 / 16.9** | 18.1 / 34.5 | `step="refresh.page"` (**79% of `select`!**) |
| &nbsp;&nbsp;│&nbsp;&nbsp;├─ `prepare reader` | 0.4 / 0.8 / 1.7 | — | `select.prepare reader` |
| &nbsp;&nbsp;│&nbsp;&nbsp;├─ `read original` (plain/html vs large_attach) | 0.1 / 0.9 / 1.2 *(0.7 p50 on large)* | — | `select.read original` |
| &nbsp;&nbsp;│&nbsp;&nbsp;├─ `inspect` (plain/html vs large_attach) | 0.1 / 1.6 / 2.2 *(1.0 p50 on large)* | — | `select.inspect` |
| &nbsp;&nbsp;│&nbsp;&nbsp;└─ `detail` + `mark read` + `links` + `security` | 0.3 combined | — | `select.*` |
| &nbsp;&nbsp;└─ `publish` (`snapshot` 1.4 ms + `publish_json` 0.3 ms) | 1.7 / 3.5 / 13.3 | 20.0 / 38.8 | `name="publish"` |
| 3. Moonframe Luau view rerun (`provider mail: published, 5 views`) | **15.9 / 26.9 / 44.8** | **36.3 / 68.0** | `moonframe::perf: provider mail: published, 5 views` |
| 4. GPUI frame build (`frame: built`) | 3.0 / 5.6 / 14.6 | **39.2 / 46.6** | `moonframe::perf: frame: built` |
| 5. `WKWebView` file load + paint + 60 Hz WindowServer scanout | **~50 ms** (first) / **~56 ms** (settle) | **89.6 / 134.7** (first)<br>**95.4 / 203.5** (settle) | Residual (`SCStream` PTS minus `frame: built`) |
| 6. Deferred `tick()` (`0.1 s` interval): picks up `worker.related` (2.3 ms) & `worker.inspect` (2.1 ms on >1 MiB blobs), runs a **second** `publish` (1.7 ms) + **5 Luau views** (15.9 ms) + `frame: built` (3.0 ms) | +20.6 ms CPU work after 100 ms wait | **126.4 / 146.7** (`tick`) → **~206 ms** settle tail on >1 MiB attachments | `step="tick"`, `worker.related`, `worker.inspect` |

### Why `large_attachment` Has a ~207 ms p95 Settle Tail

In the benchmark corpus, 10 of the 40 warm `large_attachment` clicks exceed Moonmail's inline-inspection size threshold (~1 MiB, messages around `1.21 MiB`). For those 10 messages:
1. `worker.inspect` finishes in only **2.1 ms p50** (completing at `t = 15.4 ms` after the keypress!).
2. However, the provider only drains background worker completions on its **`0.1 s` `tick()` interval** (`t_finish:tick = 126.4 ms` p50).
3. At `t ≈ 126 ms`, `tick()` publishes the newly extracted attachment/inline-image state, re-running all 5 Luau views (`~16 ms`), rebuilding the frame (`~3 ms`), and reloading `WKWebView` (`~50 ms`) — pushing final settle for >1 MiB attachments to **~195–217 ms** (clearly visible in both `warm2` p95 `206.6 ms` and `body-only` step 10 `first = 67.7 ms, settle = 195.8 ms`).

## Three Biggest Things That Would Make Moonmail Faster

1. **Avoid full `WKWebView` `loadFileURL` navigation on every click (~35–50 ms p50 savings):**
   Over half of Moonmail's total click-to-pixels latency (~50–56 ms out of 95 ms) happens *after* GPUI finishes building the frame at `t = 39.2 ms`. Each click writes a new `reader-{0,1}.html` file and triggers a full `WKWebView` navigation (`file://...?revision=N`). Keeping one warm persistent page in `WKWebView` and swapping the sanitized fragment via `evaluateJavaScript` / `WKScriptMessageHandler` (or rendering plain-text messages with the native GPUI reader so they appear in the very first GPUI frame at ~40 ms) eliminates disk writes and WebKit navigation overhead.

2. **Eliminate redundant Luau view runs & the 100 ms `tick()` wait (~26 ms p50 + ~100 ms p95 tail savings):**
   - Route `Next Message` / `Previous Message` directly `to = "provider:mail"` in `app/main.luau` (just like `Sync` and `Reader Zoom`), skipping the `message to shell` round-trip that currently re-evaluates the shell Luau view for **9.9 ms p50** before `provider:mail` even runs.
   - Stop re-running **5 Luau views (`15.9 ms` p50, `26.9 ms` p95)** on every `provider:mail` publish (only re-run active/subscribed views, and avoid publishing twice per click).
   - Wake the provider immediately when `worker.related` or `worker.inspect` finishes instead of waiting for the 100 ms `tick()` timer; this collapses the ~207 ms `large_attachment` p95 tail down to ~105 ms and removes the second 15.9 ms Luau view storm 100 ms after every click.

3. **Skip `refresh.page` on ordinary selection moves (~5–8 ms p50, up to 17 ms p95 savings):**
   `refresh.page` takes **4.8 ms p50 / 8.2 ms p95 / 16.9 ms max** — almost **80%** of `provider::select` (`6.2 ms` p50) — because `select_inner` unconditionally calls `self.refresh_page()` on every message selection, re-running the SQLite list page query even when nothing in the visible page changed. Updating the selected row's read flag in memory (when `mark_opened` actually changed a row) and skipping the SQLite page re-query brings `provider::select` under ~1.5 ms.

*(Bonus UX gap observed during benchmarking: bind bare `Down`/`Up` arrow in the focused message list to move selection, and auto-scroll the virtualized message list when keyboard navigation moves past the visible rows.)*

## Reproducing

```sh
# 1. Start the 10,000-message synthetic IMAP/SMTP fixture (fast, IDLE-free):
cargo run --locked --release -p moonmail-test-maild -- \
  --seed-corpus 10000 --no-idle --io-timeout 300 --state /tmp/maild-state

# 2. Re-run analysis on the captured raw data:
python3 scripts/click-latency/analyze.py \
  --manifest scripts/click-latency/results/corpus.json \
  --run "MailMate 2.0 (warm)=scripts/click-latency/results/mailmate-clean-warm1.jsonl,scripts/click-latency/results/mailmate-clean-warm2.jsonl,scripts/click-latency/results/mailmate-clean-warm3.jsonl" \
  --run "Moonmail release (warm)=scripts/click-latency/results/moonmail-release-warm1.jsonl,scripts/click-latency/results/moonmail-release-warm2.jsonl" \
  --run "Moonmail dev (warm)=scripts/click-latency/results/moonmail-dev-warm1.jsonl,scripts/click-latency/results/moonmail-dev-warm2.jsonl" \
  --perf-log "release-warm=scripts/click-latency/results/moonmail-release-perf.log:1323-3362" \
  --correlate "Moonmail release (warm):release-warm"
```
