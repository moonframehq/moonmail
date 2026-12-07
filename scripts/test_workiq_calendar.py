"""Synthetic Work IQ pagination, local times and atomic snapshot replacement."""
import sys
import tempfile
import unittest
from datetime import UTC, datetime, timedelta
from pathlib import Path
from types import SimpleNamespace

from icalendar import Calendar
from mcp.server.fastmcp import FastMCP
from mcp.types import CallToolResult
from mcp.shared.memory import create_connected_server_and_client_session

sys.path.insert(0, str(Path(__file__).parent))
from workiq_calendar import SyncError, export


def event(key, *, all_day=False):
    start, end = ("2026-04-30T15:00:00", "2026-05-02T15:00:00") if all_day else (
        "2026-05-01T08:00:00", "2026-05-01T09:00:00")
    return {"id": key, "subject": "Design, review\n第二", "isAllDay": all_day,
            "originalStartTimeZone": "Tokyo Standard Time", "originalEndTimeZone": "Tokyo Standard Time",
            "start": {"dateTime": start, "timeZone": "UTC"}, "end": {"dateTime": end, "timeZone": "UTC"}}


class Session:
    def __init__(self, pages):
        self.pages = iter(pages)
        self.paths = []

    async def list_tools(self):
        return SimpleNamespace(tools=[SimpleNamespace(name="call_function", inputSchema={"properties": {"functionUrl": {}}})])

    async def call_tool(self, name, args):
        assert name == "call_function"
        self.paths.append(args["functionUrl"])
        data = next(self.pages)
        return SimpleNamespace(isError=data is None, structuredContent={"statusCode": 200, "data": data})


class WorkIQTest(unittest.IsolatedAsyncioTestCase):
    async def test_structured_mcp_tool(self):
        server = FastMCP("Synthetic calendar")

        @server.tool()
        def call_function(functionUrl: str) -> CallToolResult:
            assert functionUrl.startswith("/me/calendarView?")
            return CallToolResult(content=[], structuredContent={"statusCode": 200, "data": {"value": [event("meeting")]}})

        now = datetime(2026, 5, 1, tzinfo=UTC)
        with tempfile.TemporaryDirectory() as tmp:
            async with create_connected_server_and_client_session(server) as session:
                await export(session, Path(tmp), now, now + timedelta(days=1))
            meetings = Calendar.from_ical((Path(tmp) / "workiq.ics").read_bytes()).walk("VEVENT")
            self.assertEqual(meetings[0]["DTSTART"].dt, now + timedelta(hours=8))

    async def test_refresh_cycle(self):
        now = datetime(2026, 5, 1, tzinfo=UTC)
        later = now + timedelta(days=10)
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp)
            target = folder / "workiq.ics"
            other = folder / "other.ics"
            other.write_bytes(b"untouched")
            page = {"value": [event("a")], "@odata.nextLink": "https://graph.microsoft.com/v1.0/me/calendarView?$skip=1"}
            source = Session([page, {"value": [event("b", all_day=True), dict(event("c"), isCancelled=True)]}])
            await export(source, folder, now, later)
            self.assertEqual(source.paths[1], "/me/calendarView?$skip=1")
            previous = target.read_bytes()
            rows = Calendar.from_ical(previous).walk("VEVENT")
            self.assertEqual(len(rows), 2)
            self.assertEqual(str(rows[1]["DTSTART"].dt), "2026-05-01")
            self.assertEqual(str(rows[1]["DTEND"].dt), "2026-05-03")
            self.assertEqual(str(rows[0]["SUMMARY"]), "Design, review\n第二")
            for pages in ([page, None], [dict(page, **{"@odata.nextLink": "https://example.test/"})],
                          [page, page], [{"value": [{}]}]):
                with self.assertRaises((SyncError, KeyError)):
                    await export(Session(pages), folder, now, later)
                self.assertEqual(target.read_bytes(), previous)
            await export(Session([{"value": [event("b", all_day=True)]}]), folder, now, later)
            new = Calendar.from_ical(target.read_bytes()).walk("VEVENT")
            self.assertEqual([r["UID"] for r in new], [rows[1]["UID"]])
            await export(Session([{"value": []}]), folder, now, later)
            self.assertFalse(Calendar.from_ical(target.read_bytes()).walk("VEVENT"))
            self.assertEqual(other.read_bytes(), b"untouched")


if __name__ == "__main__":
    unittest.main()
