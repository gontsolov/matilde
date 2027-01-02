// The apps' anonymous reports (server/src/usage), as the sync server summed them up per day.
// Weeks start on Monday and months are calendar months, in UTC: each app says itself whether a
// report is its first of the week or month, so these sums count every device once.
import { DAY_MS, lastDays, series, utcDay } from "./sources";
import type { SyncStats } from "./types";

/** How many weeks the weekly chart goes back; the server keeps 90 days. */
const WEEKS = 12;

const AGES: [string, string][] = [
  ["new", "First day"],
  ["days", "Under a week"],
  ["weeks", "Under a month"],
  ["months", "A month or more"],
  ["before", "From before the counts"],
];

export interface Week {
  /** Its Monday. */
  start: string;
  people: number;
  /** Used it that week, and had it before their first report in it. */
  returning: number;
}

export interface Usage {
  today: number;
  yesterday: number;
  thisWeek: Week;
  thisMonth: number;
  weeks: Week[];
  /** Over the days of the charts. */
  people: number[];
  created: number[];
  finished: number[];
  /** Reports over the last 7 days. */
  ages: [string, number][];
  versions: [string, number][];
  systems: [string, number][];
}

/** The Monday of a day's week. */
export function monday(day: string): string {
  const ms = Date.parse(day + "T00:00:00Z");
  return utcDay(ms - ((new Date(ms).getUTCDay() + 6) % 7) * DAY_MS);
}

/** Null until the first report. */
export function usage(stats: SyncStats, nowMs: number, days: string[]): Usage | null {
  const daily = stats.daily;
  if (!daily["usage:people"]?.length) return null;
  const today = utcDay(nowMs);
  const between = (metric: string, first: string, last: string) =>
    (daily[metric] ?? []).filter((v) => v.day >= first && v.day <= last).reduce((sum, v) => sum + v.value, 0);

  const week = (start: string): Week => {
    const last = utcDay(Date.parse(start) + 6 * DAY_MS);
    const people = between("usage:people:week", start, last);
    return { start, people, returning: Math.max(0, people - between("usage:age:new", start, last)) };
  };
  const thisMonday = monday(today);
  const weeks = Array.from({ length: WEEKS }, (_, i) => week(utcDay(Date.parse(thisMonday) - (WEEKS - 1 - i) * 7 * DAY_MS)));

  const since = lastDays(nowMs, 7)[0]!;
  const tally = (prefix: string): [string, number][] =>
    Object.keys(daily)
      .filter((metric) => metric.startsWith(prefix))
      .map((metric): [string, number] => [metric.slice(prefix.length), between(metric, since, today)])
      .filter(([, n]) => n > 0)
      .sort((a, b) => b[1] - a[1])
      .slice(0, 8);

  return {
    today: between("usage:people", today, today),
    yesterday: between("usage:people", utcDay(nowMs - DAY_MS), utcDay(nowMs - DAY_MS)),
    thisWeek: weeks[WEEKS - 1]!,
    thisMonth: between("usage:people:month", today.slice(0, 8) + "01", today),
    weeks,
    people: series(daily["usage:people"], days),
    created: series(daily["usage:created"] ?? [], days),
    finished: series(daily["usage:finished"] ?? [], days),
    ages: AGES.map(([age, label]): [string, number] => [label, between("usage:age:" + age, since, today)]),
    versions: tally("usage:version:").map(([v, n]) => [v.replace(/^beta /, "Beta ").replace(/^mac /, "Mac ").replace(/^ios /, "iPhone "), n]),
    systems: tally("usage:system:").map(([v, n]) => [v.replace(/^macos/, "macOS").replace(/^ios/, "iOS").replace(/^windows/, "Windows"), n]),
  };
}
