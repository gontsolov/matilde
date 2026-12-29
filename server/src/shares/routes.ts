import { Hono } from "hono";
import type { AppEnv } from "../app";
import { requireAuth } from "../auth/middleware";
import { enforceLimits, ipPrefix } from "../auth/ratelimit";
import type { Env } from "../env";
import { LIMITS } from "../limits";
import { base64UrlToBytes, bytesToBase64Url, hmacHex, HttpError, UUID_RE } from "../util";

// Margin links (E2EE human feedback). See PROTOCOL.md, "Margin links", and docs/margin-links.md.
// The server never sees a note or a comment: the snapshot and every reader comment arrive
// encrypted with a key that lives only in the link's URL fragment (#k=...).

/** Share ids are 16 random bytes as 22 unpadded base64url characters (MarginLinkID.generate in MatildeKit). */
const SHARE_ID_RE = /^[A-Za-z0-9_-]{22}$/;

/** Canonical share id: the base64url of exactly 16 bytes, with no trailing bits set. */
function isValidShareId(id: string): boolean {
  if (!SHARE_ID_RE.test(id)) return false;
  const bytes = base64UrlToBytes(id);
  return bytes !== null && bytes.length === 16 && bytesToBase64Url(bytes) === id;
}
/** Draft ids are the apps' opaque ids (UUID strings); conservative charset, never a path. */
const DRAFT_ID_RE = /^[A-Za-z0-9][A-Za-z0-9_-]{0,127}$/;

interface ShareRow {
  id: string;
  user_id: string;
  draft_id: string;
  blob_key: string;
  expires_at: number | null;
  revoked_at: number | null;
  created_at: number;
}

interface CommentRow {
  id: string;
  ciphertext: string;
  created_at: number;
}

function presentShare(row: ShareRow, now: number) {
  return {
    id: row.id,
    draftId: row.draft_id,
    expiresAt: row.expires_at,
    createdAt: row.created_at,
    revokedAt: row.revoked_at,
    expired: row.expires_at !== null && row.expires_at <= now,
  };
}

const invalid = (message: string) => new HttpError(400, "invalid_request", message);

function parseCreate(body: unknown, now: number): { id: string; draftId: string; ciphertext: Uint8Array; expiresAt: number | null } {
  if (typeof body !== "object" || body === null || Array.isArray(body)) throw invalid("body must be an object");
  const raw = body as Record<string, unknown>;
  for (const key of Object.keys(raw)) {
    if (!["id", "draftId", "ciphertext", "expiresAt"].includes(key)) throw invalid(`unknown field ${key}`);
  }
  if (typeof raw.id !== "string" || !isValidShareId(raw.id)) throw invalid("id must be 22 base64url characters");
  if (typeof raw.draftId !== "string" || !DRAFT_ID_RE.test(raw.draftId)) throw invalid("draftId is malformed");
  if (typeof raw.ciphertext !== "string" || raw.ciphertext.length === 0 || raw.ciphertext.length > Math.ceil((LIMITS.shareMaxCiphertextBytes * 4) / 3) + 4) {
    throw new HttpError(413, "record_too_large", "ciphertext is too large or malformed");
  }
  const ciphertext = base64UrlToBytes(raw.ciphertext);
  if (!ciphertext || ciphertext.length < 1 + 12 + 16) throw invalid("ciphertext must be base64url");
  if (ciphertext.length > LIMITS.shareMaxCiphertextBytes) throw new HttpError(413, "record_too_large", "ciphertext is too large");

  let expiresAt: number | null = null;
  if (raw.expiresAt !== undefined && raw.expiresAt !== null) {
    if (typeof raw.expiresAt !== "number" || !Number.isSafeInteger(raw.expiresAt)) throw invalid("expiresAt must be a millisecond timestamp or null");
    if (raw.expiresAt <= now) throw invalid("expiresAt must be in the future");
    if (raw.expiresAt > now + LIMITS.shareMaxLifetimeMs) throw invalid("expiresAt is too far in the future");
    expiresAt = raw.expiresAt;
  }
  return { id: raw.id, draftId: raw.draftId, ciphertext, expiresAt };
}

function parseComment(body: unknown): { id: string; ciphertext: string } {
  if (typeof body !== "object" || body === null || Array.isArray(body)) throw invalid("body must be an object");
  const raw = body as Record<string, unknown>;
  for (const key of Object.keys(raw)) {
    if (!["id", "ciphertext"].includes(key)) throw invalid(`unknown field ${key}`);
  }
  if (typeof raw.id !== "string" || !UUID_RE.test(raw.id)) throw invalid("id must be a lowercase UUID");
  if (typeof raw.ciphertext !== "string" || raw.ciphertext.length === 0 || raw.ciphertext.length > Math.ceil((LIMITS.shareCommentMaxBytes * 4) / 3) + 4) {
    throw new HttpError(413, "record_too_large", "ciphertext is too large or malformed");
  }
  const bytes = base64UrlToBytes(raw.ciphertext);
  if (!bytes || bytes.length < 1 + 12 + 16) throw invalid("ciphertext must be base64url");
  if (bytes.length > LIMITS.shareCommentMaxBytes) throw new HttpError(413, "record_too_large", "ciphertext is too large");
  return { id: raw.id, ciphertext: raw.ciphertext };
}

/** A share that the public link may still open: exists, not revoked, not expired. */
async function activeShare(env: Env, id: string, now: number): Promise<ShareRow | null> {
  if (!isValidShareId(id)) return null;
  const row = await env.DB.prepare("SELECT id, user_id, draft_id, blob_key, expires_at, revoked_at, created_at FROM shares WHERE id = ?").bind(id).first<ShareRow>();
  if (!row || row.revoked_at !== null) return null;
  if (row.expires_at !== null && row.expires_at <= now) return null;
  return row;
}

// MARK: - Owner endpoints (sync session), mounted at /v1/shares

export const shareRoutes = new Hono<AppEnv>();

shareRoutes.use("*", requireAuth);

/**
 * POST /v1/shares: upload one encrypted snapshot for a share id generated on the device.
 * The ciphertext is stored in R2 under a server-side key; the row only names it.
 */
shareRoutes.post("/", async (c) => {
  const { userId } = c.get("auth");
  const declared = Number(c.req.header("Content-Length") ?? 0);
  if (declared > LIMITS.shareMaxRequestBytes) throw new HttpError(413, "batch_too_large", "share body is too large");
  const text = await c.req.text();
  if (new TextEncoder().encode(text).length > LIMITS.shareMaxRequestBytes) throw new HttpError(413, "batch_too_large", "share body is too large");
  let body: unknown;
  try {
    body = JSON.parse(text);
  } catch {
    throw invalid("body must be JSON");
  }
  const now = Date.now();
  const input = parseCreate(body, now);

  const count = await c.env.DB.prepare("SELECT COUNT(*) AS n FROM shares WHERE user_id = ? AND revoked_at IS NULL").bind(userId).first<{ n: number }>();
  if ((count?.n ?? 0) >= LIMITS.shareMaxPerUser) throw new HttpError(429, "too_many_shares", "too many active links");

  const existing = await c.env.DB.prepare("SELECT id FROM shares WHERE id = ?").bind(input.id).first<{ id: string }>();
  if (existing) throw new HttpError(409, "conflict", "share id already exists");

  const blobKey = `s/${input.id}`;
  await c.env.BLOBS.put(blobKey, input.ciphertext);
  try {
    await c.env.DB.prepare(
      "INSERT INTO shares (id, user_id, draft_id, blob_key, expires_at, revoked_at, created_at) VALUES (?, ?, ?, ?, ?, NULL, ?)",
    )
      .bind(input.id, userId, input.draftId, blobKey, input.expiresAt, now)
      .run();
  } catch (error) {
    await c.env.BLOBS.delete(blobKey).catch(() => undefined);
    throw error;
  }
  const row: ShareRow = {
    id: input.id,
    user_id: userId,
    draft_id: input.draftId,
    blob_key: blobKey,
    expires_at: input.expiresAt,
    revoked_at: null,
    created_at: now,
  };
  return c.json(presentShare(row, now), 201);
});

/**
 * GET /v1/shares?draftId=…: the writer's links, newest first. Revoked links are omitted;
 * links whose expiry has passed are kept (with `expired: true`) so their notes can still be read.
 */
shareRoutes.get("/", async (c) => {
  const { userId } = c.get("auth");
  const draftId = c.req.query("draftId");
  if (draftId !== undefined && !DRAFT_ID_RE.test(draftId)) throw invalid("draftId is malformed");
  const now = Date.now();
  const statement = draftId
    ? c.env.DB.prepare(
        "SELECT id, user_id, draft_id, blob_key, expires_at, revoked_at, created_at FROM shares WHERE user_id = ? AND draft_id = ? AND revoked_at IS NULL ORDER BY created_at DESC, id DESC",
      ).bind(userId, draftId)
    : c.env.DB.prepare(
        "SELECT id, user_id, draft_id, blob_key, expires_at, revoked_at, created_at FROM shares WHERE user_id = ? AND revoked_at IS NULL ORDER BY created_at DESC, id DESC",
      ).bind(userId);
  const rows = await statement.all<ShareRow>();
  return c.json({ shares: rows.results.map((row) => presentShare(row, now)) });
});

/** DELETE /v1/shares/:id: revoke a link. The snapshot blob is deleted right away; comments stay for the owner. */
shareRoutes.delete("/:id", async (c) => {
  const { userId } = c.get("auth");
  const id = c.req.param("id");
  if (!isValidShareId(id)) throw new HttpError(404, "not_found");
  const row = await c.env.DB.prepare("SELECT id, user_id, blob_key, revoked_at FROM shares WHERE id = ?").bind(id).first<Pick<ShareRow, "id" | "user_id" | "blob_key" | "revoked_at">>();
  if (!row || row.user_id !== userId) throw new HttpError(404, "not_found");
  let revokedAt = row.revoked_at;
  if (revokedAt === null) {
    revokedAt = Date.now();
    await c.env.DB.prepare("UPDATE shares SET revoked_at = ? WHERE id = ? AND user_id = ?").bind(revokedAt, id, userId).run();
    if (row.blob_key) {
      await c.env.BLOBS.delete(row.blob_key).catch(() => undefined);
      await c.env.DB.prepare("UPDATE shares SET blob_key = '' WHERE id = ?").bind(id).run();
    }
  }
  return c.json({ ok: true, id, revokedAt });
});

/** GET /v1/shares/:id/comments: the owner's encrypted reader comments (decrypted on the device). */
shareRoutes.get("/:id/comments", async (c) => {
  const { userId } = c.get("auth");
  const id = c.req.param("id");
  if (!isValidShareId(id)) throw new HttpError(404, "not_found");
  const share = await c.env.DB.prepare("SELECT user_id FROM shares WHERE id = ?").bind(id).first<{ user_id: string }>();
  if (!share || share.user_id !== userId) throw new HttpError(404, "not_found");
  const rows = await c.env.DB.prepare("SELECT id, ciphertext, created_at FROM share_comments WHERE share_id = ? ORDER BY created_at, id").bind(id).all<CommentRow>();
  return c.json({ comments: rows.results.map((row) => ({ id: row.id, ciphertext: row.ciphertext, createdAt: row.created_at })) });
});

// MARK: - Public reader endpoints (no account), mounted at /v1/public/shares

/** Origins allowed to call the public reader endpoints from a browser (the matilde.page reader). */
export function publicOrigins(env: Env): string[] {
  if (env.ENVIRONMENT === "production") return ["https://matilde.page", "https://www.matilde.page"];
  return ["https://matilde.page", "https://www.matilde.page", "http://localhost:4321", "http://127.0.0.1:4321"];
}

export const publicShareRoutes = new Hono<AppEnv>();

publicShareRoutes.use("*", async (c, next) => {
  const origin = c.req.header("Origin");
  const allowed = origin !== undefined && publicOrigins(c.env).includes(origin) ? origin : null;
  c.header("Vary", "Origin");
  if (allowed) c.header("Access-Control-Allow-Origin", allowed);
  if (c.req.method === "OPTIONS") {
    if (allowed) {
      c.header("Access-Control-Allow-Methods", "GET, POST, OPTIONS");
      c.header("Access-Control-Allow-Headers", "Content-Type");
      c.header("Access-Control-Max-Age", "86400");
    }
    return c.body(null, 204);
  }
  await next();
  // Errors become responses in the app's onError, which has no CORS headers: add them after
  // the handler (this runs for error responses too, since next() resolves once onError ran).
  c.header("Vary", "Origin");
  if (allowed) c.header("Access-Control-Allow-Origin", allowed);
});

/** GET /v1/public/shares/:id: the encrypted snapshot, or 404 once the link expired or was revoked. */
publicShareRoutes.get("/:id", async (c) => {
  const id = c.req.param("id");
  const now = Date.now();
  const share = await activeShare(c.env, id, now);
  if (!share || !share.blob_key) throw new HttpError(404, "not_found");
  const object = await c.env.BLOBS.get(share.blob_key);
  if (!object) throw new HttpError(404, "not_found");
  const bytes = new Uint8Array(await object.arrayBuffer());
  return c.json(
    { id: share.id, ciphertext: bytesToBase64Url(bytes), createdAt: share.created_at, expiresAt: share.expires_at },
    200,
    { "Cache-Control": "no-store" },
  );
});

/**
 * POST /v1/public/shares/:id/comments: store one encrypted reader note. Size-capped,
 * rate-limited per network, and capped per share. Submitting the same comment id twice to the
 * same share is idempotent (returns 200 instead of creating a duplicate).
 */
publicShareRoutes.post("/:id/comments", async (c) => {
  const id = c.req.param("id");
  const declared = Number(c.req.header("Content-Length") ?? 0);
  if (declared > LIMITS.shareCommentRequestBytes) throw new HttpError(413, "batch_too_large", "comment is too large");
  const text = await c.req.text();
  if (new TextEncoder().encode(text).length > LIMITS.shareCommentRequestBytes) throw new HttpError(413, "batch_too_large", "comment is too large");
  let body: unknown;
  try {
    body = JSON.parse(text);
  } catch {
    throw invalid("body must be JSON");
  }
  const now = Date.now();
  const input = parseComment(body);
  const share = await activeShare(c.env, id, now);
  if (!share) throw new HttpError(404, "not_found");

  // Per-network rate limit; the key is hashed, never the raw address.
  if (!c.env.CODE_PEPPER) throw new Error("CODE_PEPPER is not set");
  const network = await hmacHex(c.env.CODE_PEPPER, `ip:${ipPrefix(c.req.header("CF-Connecting-IP") ?? "unknown")}`);
  await enforceLimits(c.env.DB, [{ key: `share-comment:ip:${network}`, windowSeconds: 3600, max: LIMITS.shareCommentsPerIpHour }], now);

  const existing = await c.env.DB.prepare("SELECT share_id FROM share_comments WHERE id = ?").bind(input.id).first<{ share_id: string }>();
  if (existing) {
    if (existing.share_id === id) return c.json({ ok: true, id: input.id }, 200);
    throw new HttpError(409, "conflict", "comment id already used");
  }
  const count = await c.env.DB.prepare("SELECT COUNT(*) AS n FROM share_comments WHERE share_id = ?").bind(id).first<{ n: number }>();
  if ((count?.n ?? 0) >= LIMITS.shareMaxCommentsPerShare) throw new HttpError(429, "too_many_comments", "this link has reached its note limit");

  await c.env.DB.prepare("INSERT INTO share_comments (id, share_id, ciphertext, created_at) VALUES (?, ?, ?, ?)")
    .bind(input.id, id, input.ciphertext, now)
    .run();
  return c.json({ ok: true, id: input.id }, 201);
});

