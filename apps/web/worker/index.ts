// Serves the static site from ./dist, sends www.matilde.page to the apex domain, and answers the
// counted redirects: /download (the latest DMG), /appcast.xml (Sparkle's update feed), and the beta's
// own pair, /beta (its page on GitHub) and /beta/appcast.xml. Each of
// those adds one anonymous data point (worker/events.ts); nothing else about the request is kept.
import { isBot, parseUpdateCheck, record, type WebEvent } from "./events";

export interface Env {
  ASSETS: Fetcher;
  /** Analytics Engine dataset matilde_web_events (absent in local dev without it). */
  EVENTS?: AnalyticsEngineDataset;
}

const REPO = "gontsolov/matilde";
/** Stable link to the newest DMG; the Release workflow always uploads it as Matilde.dmg. */
export const DMG_URL = `https://github.com/${REPO}/releases/latest/download/Matilde.dmg`;
/** The signed Sparkle feed of the newest release. Signatures are inside the file, so a redirect is safe. */
export const APPCAST_URL = `https://github.com/${REPO}/releases/latest/download/appcast.xml`;

/** The beta's page on GitHub: what it is, how to open it, and its DMG. Every beta replaces the one before. */
export const BETA_PAGE_URL = `https://github.com/${REPO}/releases/tag/rune-beta`;
export const BETA_APPCAST_URL = `https://github.com/${REPO}/releases/download/rune-beta/appcast.xml`;

const DOWNLOADS: Record<string, { event: WebEvent; to: string }> = {
  "/download": { event: "download", to: DMG_URL },
  "/beta": { event: "beta", to: BETA_PAGE_URL },
};
const FEEDS: Record<string, { event: WebEvent; to: string }> = {
  "/appcast.xml": { event: "appcast", to: APPCAST_URL },
  "/beta/appcast.xml": { event: "beta-appcast", to: BETA_APPCAST_URL },
};

function redirect(location: string): Response {
  // No caching: every click and every update check reaches the Worker and is counted once.
  return new Response(null, { status: 302, headers: { Location: location, "Cache-Control": "no-store" } });
}

export async function handle(request: Request, env: Env): Promise<Response> {
  const url = new URL(request.url);
  if (url.hostname === "www.matilde.page") {
    url.hostname = "matilde.page";
    return Response.redirect(url.toString(), 301);
  }
  const counted = request.method === "GET";
  const download = DOWNLOADS[url.pathname];
  if (download) {
    if (counted && !isBot(request.headers.get("User-Agent"))) record(env.EVENTS, { event: download.event, version: "", os: "" });
    return redirect(download.to);
  }
  const feed = FEEDS[url.pathname];
  if (feed) {
    if (counted) record(env.EVENTS, { event: feed.event, ...parseUpdateCheck(request.headers.get("User-Agent")) });
    return redirect(feed.to);
  }
  // Shared notes: /r/<shareId> all serve the static reader page (dist/r.html). The share id and
  // key stay in the URL and are read in the browser; nothing here sees them.
  if (url.pathname === "/r" || url.pathname.startsWith("/r/")) {
    url.pathname = "/r";
    url.search = "";
    return env.ASSETS.fetch(new Request(url.toString(), request));
  }
  return env.ASSETS.fetch(request);
}

export default { fetch: handle } satisfies ExportedHandler<Env>;
