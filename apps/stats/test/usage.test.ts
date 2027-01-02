import { describe, expect, it } from "vitest";
import { renderPage } from "../src/page";
import { lastDays } from "../src/sources";
import type { SyncStats } from "../src/types";
import { monday, usage } from "../src/usage";

// A Wednesday.
const NOW = Date.parse("2027-02-03T12:00:00Z");

function stats(daily: SyncStats["daily"]): SyncStats {
  return {
    generatedAt: "",
    environment: "production",
    current: { accounts: 0, active7d: 0, active30d: 0, devices: {}, recordsLive: 0, draftsLive: 0 },
    newAccounts: [],
    feedback: [],
    daily,
  };
}

const reports = stats({
  "usage:people": [{ day: "2027-01-31", value: 9 }, { day: "2027-02-02", value: 6 }, { day: "2027-02-03", value: 4 }],
  "usage:people:week": [{ day: "2027-01-31", value: 2 }, { day: "2027-02-01", value: 5 }, { day: "2027-02-03", value: 3 }],
  "usage:people:month": [{ day: "2027-01-31", value: 1 }, { day: "2027-02-01", value: 5 }, { day: "2027-02-03", value: 3 }],
  "usage:age:new": [{ day: "2027-01-31", value: 1 }, { day: "2027-02-03", value: 2 }],
  "usage:created": [{ day: "2027-02-02", value: 11 }],
  "usage:finished": [{ day: "2027-02-02", value: 3 }],
  "usage:version:beta 0.1.6": [{ day: "2027-02-03", value: 4 }, { day: "2027-01-01", value: 90 }],
  "usage:system:macos 26": [{ day: "2027-02-03", value: 4 }],
});

describe("people and notes", () => {
  it("counts every device once a week and once a month, from Monday and from the 1st", () => {
    expect([monday("2027-02-03"), monday("2027-02-01"), monday("2027-01-31")]).toEqual(["2027-02-01", "2027-02-01", "2027-01-25"]);
    const u = usage(reports, NOW, lastDays(NOW))!;
    expect([u.today, u.yesterday, u.thisMonth]).toEqual([4, 6, 8]);
    expect(u.thisWeek).toEqual({ start: "2027-02-01", people: 8, returning: 6 });
    expect(u.weeks).toHaveLength(12);
    expect(u.weeks[10]).toEqual({ start: "2027-01-25", people: 2, returning: 1 });
    expect(u.created.at(-2)).toBe(11);
    expect(u.versions).toEqual([["Beta 0.1.6", 4]]);
    expect(u.systems).toEqual([["macOS 26", 4]]);
  });

  it("puts them at the top of the page, and says so before the first report", () => {
    const page = (sync: SyncStats) =>
      renderPage({ nowMs: NOW, events: { ok: true, value: [{ day: "2027-02-03", event: "beta", version: "", os: "", count: 2 }] }, visits: null, releases: { ok: true, value: [{ tag: "rune-beta", publishedAt: "2027-01-01", dmg: 0, appcast: 5, beta: 17 }] }, sync: { ok: true, value: sync } });
    const html = page(reports);
    for (const text of ["Came back this week", "6 <small>75%</small>", "<h3>Started", "<h3>Finished", "Notes started and finished", "Beta clicks", "17 downloads of the current beta"]) expect(html).toContain(text);
    expect(html.indexOf("<h2>People")).toBeLessThan(html.indexOf("<h2>Website"));
    expect(html).not.toContain("<td>rune-beta");
    expect(page(stats({}))).toContain("No reports yet");
  });
});
