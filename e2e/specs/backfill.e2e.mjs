import { browser, expect } from "@wdio/globals";
import fs from "node:fs";
import { calendar, claudeRecords, event, hourFromNow, invoke, refreshCalendar, root, scenario } from "../helpers.mjs";

// Back after 3 days away (run.mjs seeds calendar-seen.json then): the first good refresh catches up on the meetings
// that ended meanwhile, one search per day, and each gets its folder and an attempt.
const missed = event(1, "Missed while away", hourFromNow(-30));
const upcoming = event(2, "Still to come", hourFromNow(5));
const meetingOf = async (e) => (await invoke("list_meetings")).find((m) => m.eventId === e.id);
const runLog = () => fs.readFileSync(root("data", "runs.jsonl"), "utf8").trim().split("\n").map((l) => JSON.parse(l));

describe("catch-up after a gap", () => {
  it("the first good refresh after 3 days away searches the gap day by day and the missed meeting gets its attempt", async () => {
    scenario(calendar([missed, upcoming], ["https://teams.example/l/meetup-join/missed", "https://teams.example/l/meetup-join/upcoming"]));
    await refreshCalendar();
    // The catch-up makes its folder at once; the scheduler's next fetch makes its one attempt.
    await browser.waitUntil(async () => (await meetingOf(missed))?.attempts >= 1, { timeout: 60000 });
    const m = await meetingOf(missed);
    expect(m.attempts).toBe(1);
    expect(JSON.parse(fs.readFileSync(root("library", m.id, "meeting.json"), "utf8")).attempts).toBe(1);
    expect((await meetingOf(upcoming)).state).toBe("scheduled");

    const backfill = runLog().filter((r) => r.kind === "backfill");
    expect(backfill.length).toBeGreaterThanOrEqual(3); // a run per local day of the gap
    const searches = () => claudeRecords().filter((r) => r.argv.some((a) => a.includes("outlook_calendar_search with query"))).length;

    // Caught up: the next refresh searches only its own window.
    const before = searches();
    await refreshCalendar();
    expect(searches()).toBe(before + 1);
    expect(runLog().filter((r) => r.kind === "backfill").length).toBe(backfill.length);
  });
});
