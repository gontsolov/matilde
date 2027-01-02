import { env } from "cloudflare:test";
import { describe, expect, it } from "vitest";
import { collectStats } from "../src/stats/api";
import { usageCounts } from "../src/usage/routes";
import { parseUsage } from "../src/usage/validate";
import { utcDay } from "../src/util";
import { call } from "./helpers";

const DAY_MS = 24 * 3600 * 1000;
const day = (ago: number) => utcDay(Date.now() - ago * DAY_MS);
const report = (over: Record<string, unknown> = {}) => ({
  app: "beta",
  day: day(0),
  firstOfWeek: true,
  firstOfMonth: false,
  age: "days",
  version: "0.1.6",
  system: "macos 15",
  notes: { day: day(1), created: 3, finished: 1 },
  ...over,
});
const send = (body: unknown, ip = "198.51.100.7") => call("/v1/usage", { method: "POST", body: JSON.stringify(body), headers: { "Content-Type": "application/json", "CF-Connecting-IP": ip } });

describe("usage reports", () => {
  it("adds a report to the daily totals and keeps nothing else", async () => {
    expect((await send(report())).status).toBe(204);
    expect((await send(report({ firstOfWeek: false, notes: undefined }))).status).toBe(204);
    const { daily } = await collectStats(env);
    expect(daily["usage:people"]).toEqual([{ day: day(0), value: 2 }]);
    expect(daily["usage:people:week"]).toEqual([{ day: day(0), value: 1 }]);
    expect(daily["usage:people:month"]).toBeUndefined();
    expect(daily["usage:created"]).toEqual([{ day: day(1), value: 3 }]);
    expect(daily["usage:finished"]).toEqual([{ day: day(1), value: 1 }]);
    expect(daily["usage:version:beta 0.1.6"]).toEqual([{ day: day(0), value: 2 }]);
    expect(daily["usage:system:macos 15"]).toEqual([{ day: day(0), value: 2 }]);
    const counters = await env.DB.prepare("SELECT key FROM rate_counters WHERE key LIKE 'usage:%'").all<{ key: string }>();
    expect(counters.results.length).toBeGreaterThan(0);
    expect(JSON.stringify(counters.results)).not.toContain("198.51.100");
  });

  it("takes late reports, and refuses days that can't be right", () => {
    const now = Date.parse("2027-01-15T12:00:00Z");
    const at = (fields: Record<string, unknown>) => () => parseUsage(report({ notes: undefined, ...fields }), now);
    expect(at({ day: "2027-01-02" })).not.toThrow();
    for (const wrong of ["2026-12-31", "2027-01-16", "2027-02-30", "today", 5]) expect(at({ day: wrong })).toThrow();
    expect(at({ day: "2027-01-15", notes: { day: "2027-01-15", created: 1, finished: 0 } })).toThrow();
    expect(at({ day: "2027-01-15", notes: { day: "2026-12-20", created: 1, finished: 0 } })).not.toThrow();
  });

  it("refuses anything that isn't on the list", async () => {
    for (const wrong of [
      report({ title: "My diary" }),
      report({ id: crypto.randomUUID() }),
      report({ notes: { day: day(1), created: 1, finished: 0, words: 900 } }),
      report({ notes: { day: day(1), created: 100000, finished: 0 } }),
      report({ notes: { day: day(1), created: -1, finished: 0 } }),
      report({ age: "13 days" }),
      report({ version: "0.1.6-filip" }),
      report({ system: "macOS 15.2 (24C101)" }),
      report({ app: "other" }),
      [],
      null,
    ]) {
      expect((await send(wrong)).status).toBe(400);
    }
    expect((await send(report({ version: "1".repeat(2000) }))).status).toBe(413);
  });

  it("stops one network from making up numbers", async () => {
    for (let i = 0; i < 100; i++) expect((await send(report(), "203.0.113.5")).status).toBe(204);
    expect((await send(report(), "203.0.113.200")).status).toBe(429);
    expect((await send(report(), "192.0.2.5")).status).toBe(204);
  });

  it("leaves zeros out", () => {
    const counts = usageCounts(parseUsage(report({ firstOfWeek: false, notes: { day: day(1), created: 0, finished: 0 } })));
    expect(counts.map((count) => count.metric)).toEqual(["usage:people", "usage:age:days", "usage:version:beta 0.1.6", "usage:system:macos 15"]);
  });
});
