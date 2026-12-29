import type { Env } from "../env";

/**
 * Daily cleanup for margin links: deletes the R2 snapshot blobs of links that have expired or
 * were revoked (a revoked link's blob is already deleted at revoke time). Rows and comments
 * stay: the owner can still read the notes left on a link after it closed.
 */
export async function cleanupShares(env: Env, nowMs = Date.now()): Promise<void> {
  const rows = await env.DB.prepare(
    "SELECT id, blob_key FROM shares WHERE blob_key <> '' AND (revoked_at IS NOT NULL OR (expires_at IS NOT NULL AND expires_at <= ?))",
  )
    .bind(nowMs)
    .all<{ id: string; blob_key: string }>();
  for (const row of rows.results) {
    try {
      await env.BLOBS.delete(row.blob_key);
      await env.DB.prepare("UPDATE shares SET blob_key = '' WHERE id = ?").bind(row.id).run();
    } catch {
      // Try again on the next daily run; the link already returns 404.
    }
  }
}
