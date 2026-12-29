import { env } from "cloudflare:test";
import { describe, expect, it } from "vitest";
import { cleanupShares } from "../src/shares/cleanup";
import { authed, call, device } from "./helpers";

function b64url(bytes: Uint8Array): string {
  let s = "";
  for (const b of bytes) s += String.fromCharCode(b);
  return btoa(s).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

function shareId(): string {
  const bytes = new Uint8Array(16);
  crypto.getRandomValues(bytes);
  return b64url(bytes);
}

/** A small opaque envelope: version(1) + nonce(12) + 16 tag bytes. */
function envelope(size = 48): string {
  const bytes = new Uint8Array(size);
  crypto.getRandomValues(bytes);
  bytes[0] = 1;
  return b64url(bytes);
}

const draftId = "11111111-2222-4333-8444-555555555555";

let ipCounter = 0;
/** A fresh /24 per request group so the per-network comment limit doesn't leak between tests. */
function freshIp(): string {
  ipCounter += 1;
  return `10.${Math.floor(ipCounter / 200) % 250}.${(ipCounter % 200) + 1}.7`;
}

function jsonHeaders(extra: Record<string, string> = {}): Record<string, string> {
  return { "Content-Type": "application/json", ...extra };
}

async function createShare(dev: { token: string }, body: Record<string, unknown>, headers: Record<string, string> = {}) {
  return call("/v1/shares", authed(dev, { method: "POST", headers: jsonHeaders(headers), body: JSON.stringify(body) }));
}

function createBody(overrides: Record<string, unknown> = {}) {
  return { id: shareId(), draftId, ciphertext: envelope(), expiresAt: null, ...overrides };
}

describe("POST /v1/shares", () => {
  it("requires a sync session", async () => {
    const res = await call("/v1/shares", { method: "POST", headers: jsonHeaders(), body: JSON.stringify(createBody()) });
    expect(res.status).toBe(401);
  });

  it("stores the encrypted snapshot in R2 and a row in D1", async () => {
    const dev = await device();
    const body = createBody({ expiresAt: Date.now() + 7 * 24 * 3600 * 1000 });
    const res = await createShare(dev, body);
    expect(res.status).toBe(201);
    const share = (await res.json()) as Record<string, unknown>;
    expect(share).toMatchObject({ id: body.id, draftId, expiresAt: body.expiresAt, revokedAt: null, expired: false });
    expect(typeof share.createdAt).toBe("number");

    const row = await env.DB.prepare("SELECT * FROM shares WHERE id = ?").bind(body.id).first<Record<string, unknown>>();
    expect(row).toMatchObject({ id: body.id, user_id: dev.userId, draft_id: draftId, blob_key: `s/${body.id}`, revoked_at: null });
    const blob = await env.BLOBS.get(`s/${body.id}`);
    expect(blob).not.toBeNull();
    const stored = new Uint8Array(await blob!.arrayBuffer());
    expect(b64url(stored)).toBe(body.ciphertext);
  });

  it("rejects malformed bodies and bad ids", async () => {
    const dev = await device();
    for (const overrides of [
      { id: "short" },
      { id: "AAAAAAAAAAAAAAAAAAAAAB" }, // non-zero trailing bits, not canonical
      { draftId: "../escape" },
      { ciphertext: "not base64url!" },
      { ciphertext: b64url(new Uint8Array([1, 2, 3])) },
      { extra: true },
    ]) {
      const res = await createShare(dev, createBody(overrides));
      expect(res.status, JSON.stringify(overrides)).toBe(400);
    }
    // Non-JSON body.
    const raw = await call("/v1/shares", authed(dev, { method: "POST", headers: jsonHeaders(), body: "nope" }));
    expect(raw.status).toBe(400);
    // Ciphertext above the server limit.
    const tooBig = await createShare(dev, createBody({ ciphertext: b64url(new Uint8Array(48).fill(7)) }));
    expect(tooBig.status).toBe(201);
    const overLimit = await call(
      "/v1/shares",
      authed(dev, { method: "POST", headers: jsonHeaders({ "Content-Length": String(4 * 1024 * 1024) }), body: JSON.stringify(createBody()) }),
    );
    expect(overLimit.status).toBe(413);
  });

  it("rejects expired or overly long expiry times", async () => {
    const dev = await device();
    expect((await createShare(dev, createBody({ expiresAt: Date.now() - 1000 }))).status).toBe(400);
    expect((await createShare(dev, createBody({ expiresAt: Date.now() + 800 * 24 * 3600 * 1000 }))).status).toBe(400);
    expect((await createShare(dev, createBody({ expiresAt: "tomorrow" }))).status).toBe(400);
  });

  it("rejects a reused share id with 409", async () => {
    const dev = await device();
    const body = createBody();
    expect((await createShare(dev, body)).status).toBe(201);
    const again = await createShare(dev, body);
    expect(again.status).toBe(409);
    // Another account cannot take the id either.
    expect((await createShare(await device(), body)).status).toBe(409);
  });
});

describe("GET /v1/shares", () => {
  it("lists only the owner's links, newest first, filtered by draft", async () => {
    const dev = await device();
    const other = await device();
    const first = createBody();
    const second = createBody({ draftId: "another-draft" });
    await createShare(dev, first);
    await createShare(dev, second);
    await createShare(other, createBody());

    const all = (await (await call("/v1/shares", authed(dev))).json()) as { shares: Array<{ id: string }> };
    expect(all.shares.map((s) => s.id)).toEqual([second.id, first.id]);

    const filtered = (await (await call(`/v1/shares?draftId=${draftId}`, authed(dev))).json()) as { shares: Array<{ id: string }> };
    expect(filtered.shares.map((s) => s.id)).toEqual([first.id]);

    expect((await call("/v1/shares?draftId=../bad", authed(dev))).status).toBe(400);
    expect((await call("/v1/shares")).status).toBe(401);
  });

  it("leaves out revoked links and flags expired ones", async () => {
    const dev = await device();
    const revoked = createBody();
    const expired = createBody();
    await createShare(dev, revoked);
    await createShare(dev, expired);
    await call(`/v1/shares/${revoked.id}`, authed(dev, { method: "DELETE" }));
    await env.DB.prepare("UPDATE shares SET expires_at = ? WHERE id = ?").bind(Date.now() - 1000, expired.id).run();

    const list = (await (await call("/v1/shares", authed(dev))).json()) as { shares: Array<{ id: string; expired: boolean }> };
    expect(list.shares).toHaveLength(1);
    expect(list.shares[0]).toMatchObject({ id: expired.id, expired: true });
  });
});

describe("DELETE /v1/shares/:id", () => {
  it("revokes the link, deletes the snapshot blob and closes the public URL", async () => {
    const dev = await device();
    const body = createBody();
    await createShare(dev, body);
    expect((await call(`/v1/public/shares/${body.id}`)).status).toBe(200);

    const res = await call(`/v1/shares/${body.id}`, authed(dev, { method: "DELETE" }));
    expect(res.status).toBe(200);
    const json = (await res.json()) as { ok: boolean; revokedAt: number };
    expect(json.ok).toBe(true);
    expect(typeof json.revokedAt).toBe("number");
    expect(await env.BLOBS.get(`s/${body.id}`)).toBeNull();

    const row = await env.DB.prepare("SELECT revoked_at, blob_key FROM shares WHERE id = ?").bind(body.id).first<{ revoked_at: number; blob_key: string }>();
    expect(row!.revoked_at).toBe(json.revokedAt);
    expect(row!.blob_key).toBe("");
    expect((await call(`/v1/public/shares/${body.id}`)).status).toBe(404);

    // Revoking again is harmless and keeps the original timestamp.
    const again = (await (await call(`/v1/shares/${body.id}`, authed(dev, { method: "DELETE" }))).json()) as { revokedAt: number };
    expect(again.revokedAt).toBe(json.revokedAt);
  });

  it("cannot revoke someone else's link", async () => {
    const dev = await device();
    const body = createBody();
    await createShare(dev, body);
    const res = await call(`/v1/shares/${body.id}`, authed(await device(), { method: "DELETE" }));
    expect(res.status).toBe(404);
    expect((await call(`/v1/public/shares/${body.id}`)).status).toBe(200);
  });
});

describe("GET /v1/public/shares/:id", () => {
  it("returns the encrypted snapshot to anyone with the id", async () => {
    const dev = await device();
    const body = createBody();
    await createShare(dev, body);
    const res = await call(`/v1/public/shares/${body.id}`);
    expect(res.status).toBe(200);
    expect(res.headers.get("Cache-Control")).toBe("no-store");
    const json = (await res.json()) as { id: string; ciphertext: string; createdAt: number; expiresAt: number | null };
    expect(json.id).toBe(body.id);
    expect(json.ciphertext).toBe(body.ciphertext);
    expect(json.expiresAt).toBeNull();
  });

  it("returns 404 for unknown, malformed and expired links", async () => {
    const dev = await device();
    expect((await call("/v1/public/shares/" + shareId())).status).toBe(404);
    expect((await call("/v1/public/shares/not-an-id")).status).toBe(404);

    const body = createBody({ expiresAt: Date.now() + 60_000 });
    await createShare(dev, body);
    expect((await call(`/v1/public/shares/${body.id}`)).status).toBe(200);
    await env.DB.prepare("UPDATE shares SET expires_at = ? WHERE id = ?").bind(Date.now() - 1, body.id).run();
    const expired = await call(`/v1/public/shares/${body.id}`);
    expect(expired.status).toBe(404);
    expect(((await expired.json()) as { error: { code: string } }).error.code).toBe("not_found");
  });

  it("answers CORS preflights and tags responses for matilde.page", async () => {
    const dev = await device();
    const body = createBody();
    await createShare(dev, body);
    const origin = "https://matilde.page";

    const res = await call(`/v1/public/shares/${body.id}`, { headers: { Origin: origin } });
    expect(res.status).toBe(200);
    expect(res.headers.get("Access-Control-Allow-Origin")).toBe(origin);
    expect(res.headers.get("Vary")).toBe("Origin");

    const missing = await call("/v1/public/shares/" + shareId(), { headers: { Origin: origin } });
    expect(missing.status).toBe(404);
    expect(missing.headers.get("Access-Control-Allow-Origin")).toBe(origin);

    const preflight = await call(`/v1/public/shares/${body.id}/comments`, {
      method: "OPTIONS",
      headers: { Origin: origin, "Access-Control-Request-Method": "POST", "Access-Control-Request-Headers": "content-type" },
    });
    expect(preflight.status).toBe(204);
    expect(preflight.headers.get("Access-Control-Allow-Origin")).toBe(origin);
    expect(preflight.headers.get("Access-Control-Allow-Methods")).toBe("GET, POST, OPTIONS");
    expect(preflight.headers.get("Access-Control-Allow-Headers")).toBe("Content-Type");

    const stranger = await call(`/v1/public/shares/${body.id}`, { headers: { Origin: "https://example.com" } });
    expect(stranger.headers.get("Access-Control-Allow-Origin")).toBeNull();
  });
});

describe("POST /v1/public/shares/:id/comments", () => {
  const commentId = () => crypto.randomUUID();

  function submit(id: string, body: Record<string, unknown>, headers: Record<string, string> = {}) {
    return call(`/v1/public/shares/${id}/comments`, {
      method: "POST",
      headers: jsonHeaders({ "CF-Connecting-IP": freshIp(), ...headers }),
      body: JSON.stringify(body),
    });
  }

  it("stores an encrypted reader comment and lets the owner read it back", async () => {
    const dev = await device();
    const share = createBody();
    await createShare(dev, share);
    const id = commentId();
    const ciphertext = envelope(120);
    const res = await submit(share.id, { id, ciphertext });
    expect(res.status).toBe(201);
    expect(await res.json()).toEqual({ ok: true, id });

    const row = await env.DB.prepare("SELECT share_id, ciphertext FROM share_comments WHERE id = ?").bind(id).first<{ share_id: string; ciphertext: string }>();
    expect(row).toEqual({ share_id: share.id, ciphertext });

    const owner = await call(`/v1/shares/${share.id}/comments`, authed(dev));
    expect(owner.status).toBe(200);
    const json = (await owner.json()) as { comments: Array<{ id: string; ciphertext: string; createdAt: number }> };
    expect(json.comments).toHaveLength(1);
    expect(json.comments[0]).toMatchObject({ id, ciphertext });
    expect(typeof json.comments[0]!.createdAt).toBe("number");
  });

  it("is idempotent for the same comment id on the same share and rejects reuse across shares", async () => {
    const dev = await device();
    const one = createBody();
    const two = createBody();
    await createShare(dev, one);
    await createShare(dev, two);
    const id = commentId();
    expect((await submit(one.id, { id, ciphertext: envelope() })).status).toBe(201);
    const repeat = await submit(one.id, { id, ciphertext: envelope() });
    expect(repeat.status).toBe(200);
    expect(await repeat.json()).toEqual({ ok: true, id });
    expect((await submit(two.id, { id, ciphertext: envelope() })).status).toBe(409);
  });

  it("validates the comment body", async () => {
    const dev = await device();
    const share = createBody();
    await createShare(dev, share);
    expect((await submit(share.id, { id: "not-a-uuid", ciphertext: envelope() })).status).toBe(400);
    expect((await submit(share.id, { id: "AAAAAAAA-AAAA-AAAA-AAAA-AAAAAAAAAAAA", ciphertext: envelope() })).status).toBe(400);
    expect((await submit(share.id, { id: commentId(), ciphertext: "!" })).status).toBe(400);
    expect((await submit(share.id, { id: commentId(), ciphertext: b64url(new Uint8Array(10)) })).status).toBe(400);
    expect((await submit(share.id, { id: commentId(), ciphertext: envelope(), extra: 1 })).status).toBe(400);
    // Above the per-comment size cap (16 KiB of ciphertext).
    const big = await submit(share.id, { id: commentId(), ciphertext: b64url(new Uint8Array(20 * 1024)) });
    expect(big.status).toBe(413);
    expect((await call("/v1/public/shares/" + share.id + "/comments", { method: "POST", headers: jsonHeaders(), body: "no" })).status).toBe(400);
  });

  it("returns 404 for unknown, expired and revoked links", async () => {
    const dev = await device();
    expect((await submit(shareId(), { id: commentId(), ciphertext: envelope() })).status).toBe(404);

    const expired = createBody({ expiresAt: Date.now() + 60_000 });
    await createShare(dev, expired);
    await env.DB.prepare("UPDATE shares SET expires_at = ? WHERE id = ?").bind(Date.now() - 1, expired.id).run();
    expect((await submit(expired.id, { id: commentId(), ciphertext: envelope() })).status).toBe(404);

    const revoked = createBody();
    await createShare(dev, revoked);
    await call(`/v1/shares/${revoked.id}`, authed(dev, { method: "DELETE" }));
    expect((await submit(revoked.id, { id: commentId(), ciphertext: envelope() })).status).toBe(404);
  });

  it("rate-limits comments per network", async () => {
    const dev = await device();
    const share = createBody();
    await createShare(dev, share);
    const ip = freshIp();
    for (let i = 0; i < 30; i++) {
      const res = await call(`/v1/public/shares/${share.id}/comments`, {
        method: "POST",
        headers: jsonHeaders({ "CF-Connecting-IP": ip }),
        body: JSON.stringify({ id: commentId(), ciphertext: envelope() }),
      });
      expect(res.status).toBe(201);
    }
    const limited = await call(`/v1/public/shares/${share.id}/comments`, {
      method: "POST",
      headers: jsonHeaders({ "CF-Connecting-IP": ip }),
      body: JSON.stringify({ id: commentId(), ciphertext: envelope() }),
    });
    expect(limited.status).toBe(429);
    expect(limited.headers.get("Retry-After")).toBeTruthy();
    // Another network is unaffected.
    expect((await submit(share.id, { id: commentId(), ciphertext: envelope() })).status).toBe(201);
  });

  it("caps the number of notes on one link", async () => {
    const dev = await device();
    const share = createBody();
    await createShare(dev, share);
    const statements = Array.from({ length: 500 }, (_, i) =>
      env.DB.prepare("INSERT INTO share_comments (id, share_id, ciphertext, created_at) VALUES (?, ?, ?, ?)").bind(crypto.randomUUID(), share.id, envelope(), Date.now() + i),
    );
    await env.DB.batch(statements);
    const res = await submit(share.id, { id: commentId(), ciphertext: envelope() });
    expect(res.status).toBe(429);
    expect(((await res.json()) as { error: { code: string } }).error.code).toBe("too_many_comments");
  });
});

describe("GET /v1/shares/:id/comments", () => {
  it("is private to the owner and still readable after the link closes", async () => {
    const dev = await device();
    const share = createBody();
    await createShare(dev, share);
    await call(`/v1/public/shares/${share.id}/comments`, {
      method: "POST",
      headers: jsonHeaders({ "CF-Connecting-IP": freshIp() }),
      body: JSON.stringify({ id: crypto.randomUUID(), ciphertext: envelope() }),
    });

    expect((await call(`/v1/shares/${share.id}/comments`)).status).toBe(401);
    expect((await call(`/v1/shares/${share.id}/comments`, authed(await device()))).status).toBe(404);
    expect((await call("/v1/shares/" + shareId() + "/comments", authed(dev))).status).toBe(404);
    expect((await call("/v1/shares/bad/comments", authed(dev))).status).toBe(404);

    await call(`/v1/shares/${share.id}`, authed(dev, { method: "DELETE" }));
    const after = await call(`/v1/shares/${share.id}/comments`, authed(dev));
    expect(after.status).toBe(200);
    expect(((await after.json()) as { comments: unknown[] }).comments).toHaveLength(1);
  });
});

describe("cleanupShares", () => {
  it("deletes snapshot blobs of expired links and leaves active ones", async () => {
    const dev = await device();
    const expired = createBody();
    const active = createBody();
    await createShare(dev, expired);
    await createShare(dev, active);
    await env.DB.prepare("UPDATE shares SET expires_at = ? WHERE id = ?").bind(Date.now() - 1000, expired.id).run();

    await cleanupShares(env as never, Date.now());
    expect(await env.BLOBS.get(`s/${expired.id}`)).toBeNull();
    expect(await env.BLOBS.get(`s/${active.id}`)).not.toBeNull();
    const row = await env.DB.prepare("SELECT blob_key FROM shares WHERE id = ?").bind(expired.id).first<{ blob_key: string }>();
    expect(row!.blob_key).toBe("");
  });
});

