import { HttpError, utcDay } from "../util";

/** Apps that report. Only the beta does so far. */
export const USAGE_APPS = ["beta", "mac", "ios"] as const;
/** How long an install has been in use, never since exactly when. "before": older than the counts. */
export const USAGE_AGES = ["new", "days", "weeks", "months", "before"] as const;

export const USAGE_LIMITS = {
  maxRequestBytes: 1024,
  /** A device that was offline reports its days later. */
  maxLateDays: 14,
  /** The day before, for someone who opens Matilde once in a while. */
  maxNotesAgeDays: 90,
  /** More than this in one day isn't someone writing. */
  maxNotesPerDay: 200,
} as const;

const DAY_MS = 24 * 3600 * 1000;
const VERSION_RE = /^(?:0|[1-9]\d{0,3})\.(?:0|[1-9]\d{0,3})\.(?:0|[1-9]\d{0,3})$/;
const SYSTEM_RE = /^(?:(?:macos|ios|windows) [1-9]\d?|macos|ios|windows)$/;

/** One device's report about one day. Everything it can say is here; anything else is refused. */
export interface UsageReport {
  app: (typeof USAGE_APPS)[number];
  /** The UTC day Matilde was used. */
  day: string;
  /** Whether it is the device's first report of that Monday-to-Sunday week, and of that month. */
  firstOfWeek: boolean;
  firstOfMonth: boolean;
  age: (typeof USAGE_AGES)[number];
  version: string;
  system: string;
  /** Counts of the last day before this one on which Matilde was used. */
  notes?: { day: string; created: number; finished: number };
}

function invalid(field: string): HttpError {
  return new HttpError(400, "invalid_request", `${field} is invalid`);
}

function object(value: unknown, name: string, allowed: readonly string[]): Record<string, unknown> {
  if (typeof value !== "object" || value === null || Array.isArray(value)) throw invalid(name);
  // Refused rather than ignored: a report can never carry more than what the privacy page lists.
  if (Object.keys(value).some((key) => !allowed.includes(key))) throw invalid(name);
  return value as Record<string, unknown>;
}

function oneOf<T extends string>(value: unknown, allowed: readonly T[], name: string): T {
  if (!allowed.includes(value as T)) throw invalid(name);
  return value as T;
}

function flag(value: unknown, name: string): boolean {
  if (typeof value !== "boolean") throw invalid(name);
  return value;
}

function matching(value: unknown, pattern: RegExp, name: string): string {
  if (typeof value !== "string" || !pattern.test(value)) throw invalid(name);
  return value;
}

function count(value: unknown, name: string): number {
  if (!Number.isInteger(value) || (value as number) < 0 || (value as number) > USAGE_LIMITS.maxNotesPerDay) throw invalid(name);
  return value as number;
}

/** A real calendar day between two others, both included. */
function dayBetween(value: unknown, first: string, last: string, name: string): string {
  const day = matching(value, /^\d{4}-\d{2}-\d{2}$/, name);
  const ms = Date.parse(`${day}T00:00:00Z`);
  if (Number.isNaN(ms) || utcDay(ms) !== day || day < first || day > last) throw invalid(name);
  return day;
}

export function parseUsage(body: unknown, nowMs = Date.now()): UsageReport {
  const fields = object(body, "body", ["app", "day", "firstOfWeek", "firstOfMonth", "age", "version", "system", "notes"]);
  // A clock that runs a little ahead is fine.
  const day = dayBetween(fields.day, utcDay(nowMs - USAGE_LIMITS.maxLateDays * DAY_MS), utcDay(nowMs + 3600 * 1000), "day");
  const report: UsageReport = {
    app: oneOf(fields.app, USAGE_APPS, "app"),
    day,
    firstOfWeek: flag(fields.firstOfWeek, "firstOfWeek"),
    firstOfMonth: flag(fields.firstOfMonth, "firstOfMonth"),
    age: oneOf(fields.age, USAGE_AGES, "age"),
    version: matching(fields.version, VERSION_RE, "version"),
    system: matching(fields.system, SYSTEM_RE, "system"),
  };
  if (fields.notes !== undefined) {
    const notes = object(fields.notes, "notes", ["day", "created", "finished"]);
    const earlier = utcDay(Date.parse(`${day}T00:00:00Z`) - DAY_MS);
    report.notes = {
      day: dayBetween(notes.day, utcDay(nowMs - USAGE_LIMITS.maxNotesAgeDays * DAY_MS), earlier, "notes.day"),
      created: count(notes.created, "notes.created"),
      finished: count(notes.finished, "notes.finished"),
    };
  }
  return report;
}
