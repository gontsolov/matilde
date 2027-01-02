import { Hono } from "hono";
import type { AppEnv } from "../app";
import { enforceLimits, ipPrefix } from "../auth/ratelimit";
import type { Env } from "../env";
import { addDaily } from "../stats/counters";
import { HttpError, hmacHex } from "../util";
import { parseUsage, USAGE_LIMITS, type UsageReport } from "./validate";

/** Against made-up numbers. A whole office shares one network, and each device reports once a day. */
export const USAGE_CAPS = { perNetworkDay: 100, globalDay: 20_000 } as const;

export const usageRoutes = new Hono<AppEnv>();

/**
 * POST /v1/usage: one device's anonymous report about one day, sent only by people who said yes.
 * It is taken apart into daily totals at once; the report itself is never stored or logged, and
 * nothing says which totals came from the same device.
 */
usageRoutes.post("/", async (c) => {
  const declared = Number(c.req.header("Content-Length") ?? 0);
  if (declared > USAGE_LIMITS.maxRequestBytes) throw new HttpError(413, "batch_too_large", "usage body is too large");
  const text = await c.req.text();
  if (text.length > USAGE_LIMITS.maxRequestBytes) throw new HttpError(413, "batch_too_large", "usage body is too large");
  let body: unknown;
  try {
    body = JSON.parse(text);
  } catch {
    throw new HttpError(400, "invalid_request", "body must be JSON");
  }
  const report = parseUsage(body);
  await limit(c.env, c.req.header("CF-Connecting-IP") ?? "unknown");
  await addDaily(c.env.DB, usageCounts(report));
  return c.body(null, 204);
});

/** The network is only ever a keyed hash in the rate counters, which are deleted once they expire. */
async function limit(env: Env, ip: string): Promise<void> {
  if (!env.CODE_PEPPER) throw new Error("CODE_PEPPER is not set");
  const network = await hmacHex(env.CODE_PEPPER, `ip:${ipPrefix(ip)}`);
  await enforceLimits(env.DB, [
    { key: `usage:ip:${network}`, windowSeconds: 86400, max: USAGE_CAPS.perNetworkDay },
    { key: "usage:global:day", windowSeconds: 86400, max: USAGE_CAPS.globalDay },
  ]);
}

/** What a report adds to the totals. */
export function usageCounts(report: UsageReport): { day: string; metric: string; value: number }[] {
  const counts = [
    { day: report.day, metric: "usage:people", value: 1 },
    { day: report.day, metric: "usage:people:week", value: Number(report.firstOfWeek) },
    { day: report.day, metric: "usage:people:month", value: Number(report.firstOfMonth) },
    { day: report.day, metric: `usage:age:${report.age}`, value: 1 },
    { day: report.day, metric: `usage:version:${report.app} ${report.version}`, value: 1 },
    { day: report.day, metric: `usage:system:${report.system}`, value: 1 },
  ];
  if (report.notes) {
    counts.push(
      { day: report.notes.day, metric: "usage:created", value: report.notes.created },
      { day: report.notes.day, metric: "usage:finished", value: report.notes.finished },
    );
  }
  return counts.filter((count) => count.value > 0);
}
