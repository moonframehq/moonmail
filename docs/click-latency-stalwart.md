# Moonmail and MailMate on a 10,000-message IMAP folder

On November 29, 2026, Moonmail showed the first changed reader pixels in a median of 130 ms and MailMate in 135 ms. The median time of the last reader change was 224 ms for Moonmail and 172 ms for MailMate. The two clients had visibly different tail latencies in this run. A second MailMate pass also showed substantial variation on the shared host.

## Measured selections

Each client opened the same 54 messages after a full warm pass. Each cell below gives the median, 95th percentile and maximum in milliseconds. The p95 uses nearest rank. The reader region covered the message area below the header. The probe hashed pixels, so these events can include a loading state or a change in attachment layout. A settled sample required at least 100 ms of subsequent stability within the observation period.

| Client | First change in list | First change in reader | Last change in reader |
|---|---:|---:|---:|
| Moonmail release | 136 / 753 / 753 (15 of 54) | 130 / 274 / 409 (54 of 54) | 224 / 617 / 891 (54 of 54) |
| MailMate 2.0 r6272 | 66 / 449 / 790 (54 of 54) | 135 / 790 / 1,429 (54 of 54) | 172 / 1,024 / 1,496 (54 of 54) |
| MailMate repeat after Moonmail | 82 / 707 / 1,098 (51 of 54) | 181 / 1,098 / 1,839 (51 of 54) | 349 / 1,397 / 1,649 (49 of 54) |

The Moonmail reader followed all 54 selections. Its list stayed on the first visible rows when the selection moved below them. Only the first 15 inputs produced an observable change in the list region. The remaining 39 have missing list timings. MailMate kept scrolling its list. In its repeat pass, three events lacked a detected reader transition and two more failed the settling window. Percentiles use observed events, with missing values encoded as -1 in the CSVs.

| Message opened | Moonmail first reader | MailMate first reader | Moonmail last reader | MailMate last reader |
|---|---:|---:|---:|---:|
| Plain text (18) | 162 / 335 / 335 | 134 / 657 / 657 | 162 / 335 / 335 | 168 / 791 / 791 |
| HTML (18) | 111 / 231 / 231 | 132 / 1,429 / 1,429 | 213 / 891 / 891 | 174 / 1,496 / 1,496 |
| Attachment (18) | 113 / 409 / 409 | 142 / 1,037 / 1,037 | 264 / 746 / 746 | 202 / 1,087 / 1,087 |

## Counter verification

Across the measured 54 selections, Moonmail logged zero list recounts and zero sidebar-folder recounts. The provider's selection handler took 5.15 ms median, 11.99 ms p95 and 16.58 ms maximum. Its mark-read stage took 0.1 ms median and 1.6 ms p95. The same interval contained 108 snapshot publishes and 162 view-update events. Their median durations were 3.72 ms and 19.8 ms respectively. These event durations span different parts of the pipeline and can overlap.

A separate copy of the fully synced synthetic archive started with 18 consecutive target messages explicitly unread. Opening all 18 reduced the folder header and sidebar count from 1,123 to 1,105, which matched SQLite. It triggered zero list or folder recounts. The mark-read stage, including the durable flag update, took 3.4 ms median and 20.3 ms maximum.

## Reproduction

1. Use a reserved Apple silicon Sheprd guest. This guest ran macOS 27.2.1 with four virtual CPUs, 8 GiB RAM and a 1920 × 1080 display at 60 Hz. Each client window occupied the same 1920 × 1050 rectangle below the menu bar.
2. Start a disposable Stalwart 0.15.5 IMAP server. This guest already had both clients configured for its synthetic account. From the repository root, run `python3 scripts/click-latency/seed.py --ca PATH --user ACCOUNT` against the fixture. It creates and subscribes to Benchmark10k. Verify 10,000 server messages, then verify 10,000 in each client before timing.
3. Sort by descending date with threads disabled. Use Moonmail's MailMate layout and WebKit reader. Finish indexing and backfill and pause sync for timing. The measured Moonmail release binary had SHA-256 `0dac0cd9bc1978a1a559664aebd58e9a61b03713ee742b07298bdfd6d0f08f61`. It was built from the working tree based on `03f4d52`.
4. Compile the instrument in the guest with `swiftc -O -parse-as-library scripts/click-latency/ClickProbe.swift -o ClickProbe`. Run through the Sheprd guest channel with screen capture and input permissions. ScreenCaptureKit requests 120 frames per second and uses display presentation timestamps on the macOS host-time clock. The 60 Hz guest and scheduling limit the temporal resolution.
5. Focus the list on synthetic subject `Bench 09999 plain`. For MailMate run `./ClickProbe 54 125 214 118 1400 210 212 448 1120 180`. For Moonmail run `./ClickProbe 54 125 270 103 1400 325 664 600 1120 180 --command`. Use the app's native Next Message input, Down in MailMate and Command-Down in Moonmail. Adjust the list and reader rectangles if the layout changes.
6. Return to the starting row and repeat after warming the same sequence. Both runs ended on `Bench 09945 plain`. The 54 targets include 18 each of plain text, multipart HTML and plain text with an 850,000-byte attachment. All use fixture-local content. The observation interval is nominally 1.8 seconds per input.

These measurements include guest input delivery, rendering and display scheduling. The host was shared and running builds. A fixture copy also ran during part of the repeat MailMate measurement. The comparison covers warm keyboard navigation in these two builds. Cold starts, mouse input and physical-display latency require separate measurements.

The raw results are in [Moonmail](../scripts/click-latency/moonmail-stalwart.csv), [MailMate](../scripts/click-latency/mailmate-stalwart.csv), [MailMate repeat](../scripts/click-latency/mailmate-stalwart-repeat.csv), [Moonmail provider timings](../scripts/click-latency/moonmail-provider.csv) and [Moonmail unread transitions](../scripts/click-latency/moonmail-unread.csv).
