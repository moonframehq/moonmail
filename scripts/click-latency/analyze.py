#!/usr/bin/env python3
"""Analyze click-latency JSONL runs, corpus manifests, and Moonmail perf logs.

Produces summary statistics (p50, p95, max, mean, count) overall and per
message type (plain, html, large_attachment), for:
  - list highlight latency (list_pts_ms)
  - reader first-change latency (reader_first_pts_ms)
  - reader settle latency (reader_settle_pts_ms)

Also strips ANSI escapes and parses Moonmail's RUST_LOG=moonmail::perf=debug,
moonframe::perf=debug output (including Laps breakdowns and timestamp-aligned
per-click waterfalls) to attribute end-to-end click latency across shell,
provider, Luau views, GPUI frame build, background workers, and WebKit/compositor.
"""
import argparse
import datetime
import json
import math
import re
import statistics
from collections import defaultdict
from pathlib import Path

ANSI_RE = re.compile(r"\x1b\[[0-9;]*m")
TS_RE = re.compile(r"^(\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d+Z)\s+")
STEP_RE = re.compile(r'step="([^"]+)"\s+ms=([0-9.]+)')
NAME_RE = re.compile(r'name="([^"]+)"\s+detail="([^"]*)"\s+ms=([0-9.]+)\s+laps="([^"]*)"')
LAP_ITEM_RE = re.compile(r"([a-zA-Z0-9_+.\- ]+?)\s+([0-9.]+)(?:,|$)")
VIEWS_RE = re.compile(r"provider mail: published,\s+(\d+)\s+views ran in\s+([0-9.]+)(ms|µs|us)")
SHELL_RE = re.compile(
    r"message to shell: updated in\s+([0-9.]+)(ms|µs|us),\s+(\d+)\s+views ran in\s+([0-9.]+)(ms|µs|us)"
)
FRAME_RE = re.compile(r"frame: built in\s+([0-9.]+)(ms|µs|us)")


def to_ms(val_s, unit):
    v = float(val_s)
    return v / 1000.0 if unit in ("us", "µs") else v


def percentile(values, p):
    if not values:
        return None
    s = sorted(values)
    k = (len(s) - 1) * (p / 100.0)
    f = math.floor(k)
    c = math.ceil(k)
    if f == c:
        return s[int(k)]
    return s[f] * (c - k) + s[c] * (k - f)


def summarize(values):
    clean = [v for v in values if v is not None]
    if not clean:
        return {"n": 0, "p50": None, "p95": None, "max": None, "mean": None}
    return {
        "n": len(clean),
        "p50": round(percentile(clean, 50), 2),
        "p95": round(percentile(clean, 95), 2),
        "max": round(max(clean), 2),
        "mean": round(statistics.mean(clean), 2),
    }


def load_jsonl(path):
    header = None
    steps = []
    with open(path, "r", encoding="utf-8") as fh:
        for line in fh:
            line = line.strip()
            if not line:
                continue
            obj = json.loads(line)
            if obj.get("type") == "header":
                header = obj
            else:
                steps.append(obj)
    return header, steps


def load_manifest(path):
    with open(path, "r", encoding="utf-8") as fh:
        entries = json.load(fh)
    return {entry["index_from_top"]: entry for entry in entries}


def analyze_paths(paths, manifest):
    all_steps = []
    by_kind = defaultdict(list)
    timeouts = 0
    headers = []
    for path in paths:
        header, steps = load_jsonl(path)
        headers.append(header)
        for s in steps:
            if s.get("timed_out"):
                timeouts += 1
            idx = s["index_from_top"]
            meta = manifest.get(idx, {})
            kind = meta.get("kind", "unknown")
            enriched = dict(s)
            enriched["kind"] = kind
            enriched["size_bytes"] = meta.get("size_bytes")
            enriched["subject"] = meta.get("subject")
            by_kind[kind].append(enriched)
            all_steps.append(enriched)

    def metrics_for(rows):
        settled = [r for r in rows if not r.get("timed_out")]
        return {
            "list_pts_ms": summarize([r.get("list_pts_ms") for r in rows]),
            "list_wall_ms": summarize([r.get("list_wall_ms") for r in rows]),
            "reader_first_pts_ms": summarize([r.get("reader_first_pts_ms") for r in rows]),
            "reader_first_wall_ms": summarize([r.get("reader_first_wall_ms") for r in rows]),
            "reader_settle_pts_ms": summarize([r.get("reader_settle_pts_ms") for r in settled]),
            "reader_settle_wall_ms": summarize([r.get("reader_settle_wall_ms") for r in settled]),
            "frames_changed": summarize([r.get("reader_frames_changed") for r in rows]),
        }

    return {
        "headers": headers,
        "total_steps": len(all_steps),
        "timeouts": timeouts,
        "overall": metrics_for(all_steps),
        "by_kind": {k: metrics_for(v) for k, v in sorted(by_kind.items())},
        "steps": all_steps,
    }


def parse_ts_ms(iso_str):
    dt = datetime.datetime.fromisoformat(iso_str.replace("Z", "+00:00"))
    return dt.timestamp() * 1000.0


def parse_moonmail_perf(log_path, line_range=None):
    """Parse moonmail::perf and moonframe::perf events, optionally sliced to 1-based [start, end]."""
    buckets = defaultdict(list)
    events = []
    matched = 0
    with open(log_path, "r", encoding="utf-8", errors="replace") as fh:
        for lineno, raw in enumerate(fh, start=1):
            if line_range is not None:
                lo, hi = line_range
                if lineno < lo or lineno > hi:
                    continue
            line = ANSI_RE.sub("", raw).strip()
            if "moonmail::perf" not in line and "moonframe::perf" not in line:
                continue
            matched += 1
            ts_m = TS_RE.match(line)
            ts_ms = parse_ts_ms(ts_m.group(1)) if ts_m else None

            m_name = NAME_RE.search(line)
            if m_name:
                name, detail, ms_s, laps_s = m_name.groups()
                ms = float(ms_s)
                key = f"moonmail:{name}"
                if name == "action" and detail:
                    key = f"moonmail:action.{detail}"
                buckets[key].append(ms)
                events.append((ts_ms, key, ms, detail, laps_s))
                for lm in LAP_ITEM_RE.finditer(laps_s):
                    lap_label = lm.group(1).strip()
                    lap_ms = float(lm.group(2))
                    buckets[f"moonmail:{name}.{lap_label}"].append(lap_ms)
                continue

            m_step = STEP_RE.search(line)
            if m_step:
                step, ms_s = m_step.groups()
                ms = float(ms_s)
                key = f"moonmail:{step}"
                buckets[key].append(ms)
                events.append((ts_ms, key, ms, "", ""))
                continue

            m_views = VIEWS_RE.search(line)
            if m_views:
                n_views, val_s, unit = m_views.groups()
                ms = to_ms(val_s, unit)
                key = f"moonframe:provider_views(n={n_views})"
                buckets[key].append(ms)
                buckets["moonframe:provider_views_all"].append(ms)
                events.append((ts_ms, key, ms, "", ""))
                continue

            m_shell = SHELL_RE.search(line)
            if m_shell:
                upd_s, upd_u, n_views, vw_s, vw_u = m_shell.groups()
                upd_ms = to_ms(upd_s, upd_u)
                vw_ms = to_ms(vw_s, vw_u)
                buckets["moonframe:shell_update"].append(upd_ms)
                buckets["moonframe:shell_views"].append(vw_ms)
                events.append((ts_ms, "moonframe:shell_views", vw_ms, "", ""))
                continue

            m_frame = FRAME_RE.search(line)
            if m_frame:
                val_s, unit = m_frame.groups()
                ms = to_ms(val_s, unit)
                buckets["moonframe:frame_build"].append(ms)
                events.append((ts_ms, "moonframe:frame_build", ms, "", ""))
                continue

    return {
        "matched_lines": matched,
        "stages": {k: summarize(v) for k, v in sorted(buckets.items())},
        "events": events,
    }


def correlate_waterfall(steps, events):
    """For each step, find perf events within [post_epoch_ms - 5, post_epoch_ms + 300]."""
    deltas = defaultdict(list)
    per_kind_select = defaultdict(list)
    per_kind_inspect_bg = defaultdict(list)
    per_kind_read_orig = defaultdict(list)
    per_kind_prep_reader = defaultdict(list)
    per_kind_inspect_fg = defaultdict(list)

    for s in steps:
        t0 = s["post_epoch_ms"]
        kind = s["kind"]
        win = [e for e in events if e[0] is not None and (t0 - 2.0) <= e[0] <= (t0 + 300.0)]
        first_seen = {}
        for ts, key, ms, detail, laps_s in win:
            dt = ts - t0
            if key not in first_seen:
                first_seen[key] = dt
                deltas[f"t_finish:{key}"].append(dt)
            if key == "moonmail:select":
                per_kind_select[kind].append(ms)
                for lm in LAP_ITEM_RE.finditer(laps_s):
                    ll = lm.group(1).strip()
                    lv = float(lm.group(2))
                    if ll == "read original":
                        per_kind_read_orig[kind].append(lv)
                    elif ll == "prepare reader":
                        per_kind_prep_reader[kind].append(lv)
                    elif ll == "inspect":
                        per_kind_inspect_fg[kind].append(lv)
            elif key == "moonmail:worker.inspect":
                per_kind_inspect_bg[kind].append(ms)

    return {
        "finish_offsets_ms": {k: summarize(v) for k, v in sorted(deltas.items())},
        "select_by_kind_ms": {k: summarize(v) for k, v in sorted(per_kind_select.items())},
        "read_original_by_kind_ms": {k: summarize(v) for k, v in sorted(per_kind_read_orig.items())},
        "inspect_fg_by_kind_ms": {k: summarize(v) for k, v in sorted(per_kind_inspect_fg.items())},
        "prepare_reader_by_kind_ms": {k: summarize(v) for k, v in sorted(per_kind_prep_reader.items())},
        "worker_inspect_by_kind_ms": {k: summarize(v) for k, v in sorted(per_kind_inspect_bg.items())},
    }


def fmt(stat):
    if not stat or stat["n"] == 0:
        return "-"
    return f"{stat['p50']:.1f} / {stat['p95']:.1f} / {stat['max']:.1f} (n={stat['n']})"


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--manifest", required=True, help="Path to corpus.json")
    ap.add_argument(
        "--run",
        action="append",
        default=[],
        help="LABEL=PATH[,PATH...] to one or more JSONL runs to pool",
    )
    ap.add_argument(
        "--perf-log",
        action="append",
        default=[],
        help="LABEL=PATH[:START-END] to Moonmail perf log (optional 1-based line slice)",
    )
    ap.add_argument(
        "--correlate",
        action="append",
        default=[],
        help="RUN_LABEL:PERF_LABEL pair for timestamp waterfall correlation",
    )
    ap.add_argument("--json-out", help="Optional path to write full JSON summary")
    args = ap.parse_args()

    manifest = load_manifest(args.manifest)
    runs = {}
    perf_logs = {}
    correlations = {}

    for item in args.run:
        label, paths_s = item.split("=", 1)
        paths = paths_s.split(",")
        runs[label] = analyze_paths(paths, manifest)

    for item in args.perf_log:
        label, rest = item.split("=", 1)
        line_range = None
        if ":" in rest:
            path, rng = rest.rsplit(":", 1)
            lo, hi = rng.split("-", 1)
            line_range = (int(lo), int(hi))
        else:
            path = rest
        perf_logs[label] = parse_moonmail_perf(path, line_range=line_range)

    for pair in args.correlate:
        rlabel, plabel = pair.split(":", 1)
        correlations[pair] = correlate_waterfall(runs[rlabel]["steps"], perf_logs[plabel]["events"])

    print(
        "| App / Run | Type | List highlight p50/p95/max (ms) | Reader first change p50/p95/max (ms) | Reader settle p50/p95/max (ms) |"
    )
    print("| --- | --- | --- | --- | --- |")
    for label, res in runs.items():
        ov = res["overall"]
        print(
            f"| {label} | all | {fmt(ov['list_pts_ms'])} | {fmt(ov['reader_first_pts_ms'])} | {fmt(ov['reader_settle_pts_ms'])} |"
        )
        for kind in ("plain", "html", "large_attachment"):
            if kind in res["by_kind"]:
                bk = res["by_kind"][kind]
                print(
                    f"| {label} | {kind} | {fmt(bk['list_pts_ms'])} | {fmt(bk['reader_first_pts_ms'])} | {fmt(bk['reader_settle_pts_ms'])} |"
                )

    for label, perf in perf_logs.items():
        print(f"\n## Perf Log: {label} ({perf['matched_lines']} lines)")
        print("| Stage | p50 / p95 / max (ms) |")
        print("| --- | --- |")
        for stage, stat in perf["stages"].items():
            print(f"| `{stage}` | {fmt(stat)} |")

    for pair, corr in correlations.items():
        print(f"\n## Timestamp-Correlated Waterfall: {pair}")
        print("### Stage finish offsets from CGEvent post (ms)")
        for k, stat in corr["finish_offsets_ms"].items():
            print(f"- `{k}`: {fmt(stat)}")
        print("### Provider `select` & sub-laps by message type (ms)")
        for sec in (
            "select_by_kind_ms",
            "read_original_by_kind_ms",
            "inspect_fg_by_kind_ms",
            "prepare_reader_by_kind_ms",
            "worker_inspect_by_kind_ms",
        ):
            print(f"- **{sec}**:")
            for kind, stat in corr[sec].items():
                print(f"  - `{kind}`: {fmt(stat)}")

    if args.json_out:
        out_summary = {
            "runs": {
                k: {kk: vv for kk, vv in v.items() if kk != "steps"}
                for k, v in runs.items()
            },
            "perf_logs": {
                k: {"matched_lines": v["matched_lines"], "stages": v["stages"]}
                for k, v in perf_logs.items()
            },
            "correlations": correlations,
        }
        Path(args.json_out).write_text(json.dumps(out_summary, indent=2), encoding="utf-8")


if __name__ == "__main__":
    main()
