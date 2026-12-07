# /// script
# requires-python = ">=3.11"
# dependencies = ["azure-identity>=1.17,<2", "babel>=2.15,<3", "httpx>=0.27,<1", "icalendar>=6,<8", "mcp>=1.25,<2", "tzdata"]
# ///
"""Publish the signed-in user's expanded Work IQ calendar as a read-only snapshot."""
import argparse
import asyncio
import hashlib
import os
import sys
import tempfile
from datetime import UTC, datetime, timedelta
from pathlib import Path
from urllib.parse import urlencode, urlsplit
from zoneinfo import ZoneInfo

import httpx
from azure.identity import DeviceCodeCredential
from babel.core import get_global
from icalendar import Calendar, Event
from mcp import ClientSession
from mcp.client.streamable_http import streamable_http_client

ENDPOINT = "https://workiq.svc.cloud.microsoft/mcp"
SCOPE = "api://workiq.svc.cloud.microsoft/WorkIQ.Read"


class SyncError(Exception):
    """A message suitable for a terminal without exposing calendar or token data."""


def zone(name):
    return ZoneInfo(get_global("windows_zone_mapping").get(name, name))


def timestamp(point, all_day, original):
    when = datetime.fromisoformat(point["dateTime"])
    if when.tzinfo is None:
        when = when.replace(tzinfo=zone(point["timeZone"]))
    if all_day:
        return when.astimezone(zone(original)).date() if original else when.date()
    return when.astimezone(UTC)


def snapshot(entries, stamp):
    calendar = Calendar()
    calendar.add("prodid", "-//Moonmail//Work IQ//EN")
    calendar.add("version", "2.0")
    for key, entry in sorted(entries.items()):
        if entry.get("isCancelled"):
            continue
        all_day = entry["isAllDay"]
        start = timestamp(entry["start"], all_day, entry.get("originalStartTimeZone"))
        end = timestamp(entry["end"], all_day, entry.get("originalEndTimeZone"))
        if end <= start:
            raise SyncError("Work IQ returned an invalid event interval")
        event = Event()
        event.add("uid", hashlib.sha256(key.encode()).hexdigest() + "@workiq.moonmail")
        event.add("summary", entry.get("subject") or "(Untitled event)")
        event.add("dtstamp", stamp)
        event.add("dtstart", start)
        event.add("dtend", end)
        calendar.add_component(event)
    return calendar.to_ical()


def next_page(link):
    url = urlsplit(link)
    if (url.scheme, url.netloc, url.path.lower()) != (
        "https", "graph.microsoft.com", "/v1.0/me/calendarview"
    ) or not url.query or url.fragment:
        raise SyncError("Work IQ returned an unexpected continuation URL")
    return "/me/calendarView?" + url.query


async def export(session, folder, start, end):
    listing = await session.list_tools()
    tool = next((t for t in listing.tools if t.name == "call_function"), None)
    props = tool.inputSchema.get("properties", {}) if tool else {}
    field = next((name for name in ("functionUrl", "parentUrl") if name in props), None)
    if not field:
        raise SyncError("This Work IQ server does not advertise calendar function reads")
    path = "/me/calendarView?" + urlencode({
        "startDateTime": start.isoformat(), "endDateTime": end.isoformat(), "$top": 250,
        "$select": "id,subject,start,end,isAllDay,isCancelled,originalStartTimeZone,originalEndTimeZone",
    })
    events = {}
    seen = set()
    for _ in range(128):
        if path in seen:
            raise SyncError("Work IQ repeated a page")
        seen.add(path)
        result = await session.call_tool(tool.name, {field: path})
        payload = result.structuredContent or {}
        if result.isError or payload.get("statusCode") != 200:
            raise SyncError("Work IQ calendar read failed. Check tenant consent and calendar access.")
        data = payload["data"]
        if not isinstance(data["value"], list):
            raise SyncError("Work IQ returned an incomplete calendar page")
        for entry in data["value"]:
            events[entry["id"]] = entry
            if len(events) > 10000:
                raise SyncError("Export exceeds 10,000 events. Reduce the date window.")
        if "@odata.nextLink" not in data:
            break
        path = next_page(data["@odata.nextLink"])
    else:
        raise SyncError("Export exceeds 128 pages")
    content = snapshot(events, datetime.now(UTC))
    if len(content) > 32 * 1024 * 1024:
        raise SyncError("Snapshot exceeds Moonmail's 32 MiB folder limit")
    folder.mkdir(parents=True, exist_ok=True)
    out = tempfile.NamedTemporaryFile(dir=folder, delete=False)
    name = Path(out.name)
    try:
        with out:
            out.write(content)
            out.flush()
            os.fsync(out.fileno())
        os.replace(name, folder / "workiq.ics")
    finally:
        name.unlink(missing_ok=True)


async def run(args):
    with DeviceCodeCredential(tenant_id=args.tenant, client_id=args.client_id) as credential:
        while True:
            try:
                token = credential.get_token(SCOPE)
                async with httpx.AsyncClient(headers={"Authorization": "Bearer " + token.token}, timeout=60) as http:
                    async with streamable_http_client(ENDPOINT, http_client=http) as (read, write, _):
                        async with ClientSession(read, write) as session:
                            await session.initialize()
                            now = datetime.now(UTC)
                            await export(session, args.folder, now - timedelta(days=args.past_days),
                                         now + timedelta(days=args.future_days))
                print("Updated workiq.ics", flush=True)
            except Exception as exc:
                errors = [exc]
                while errors:
                    error = errors.pop()
                    if isinstance(error, BaseExceptionGroup):
                        errors.extend(error.exceptions)
                    else:
                        print(str(error) if isinstance(error, SyncError) else
                              f"Calendar sync failed ({type(error).__name__})", file=sys.stderr)
                if not args.interval:
                    return 1
            if not args.interval:
                return 0
            await asyncio.sleep(args.interval)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path)
    parser.add_argument("--tenant", required=True, help="Microsoft Entra tenant ID")
    parser.add_argument("--client-id", required=True, help="Entra public client application ID")
    parser.add_argument("--past-days", type=int, default=90)
    parser.add_argument("--future-days", type=int, default=365)
    parser.add_argument("--interval", type=int, default=0, help="Seconds between refreshes (default: run once)")
    args = parser.parse_args()
    if args.past_days < 0 or args.future_days < 1 or args.interval < 0 or 0 < args.interval < 60:
        parser.error("Use a nonnegative history, a positive future window, and an interval of 0 or at least 60 seconds")
    return asyncio.run(run(args))


if __name__ == "__main__":
    sys.exit(main())
