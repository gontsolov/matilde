-- Margin links (E2EE human feedback). A writer shares a note at a public reader URL
-- whose fragment carries a random 256-bit link key; the server only holds ciphertext.
-- `shares` is one link; the encrypted note snapshot lives in R2 under `blob_key`.
-- `share_comments` holds encrypted reader margin notes (small, inline in D1).

CREATE TABLE shares (
  id TEXT PRIMARY KEY,                 -- 22 base64url characters (16 random bytes), generated on the writer's device
  user_id TEXT NOT NULL,               -- owning account id
  draft_id TEXT NOT NULL,              -- the writer's draft id (opaque here), for grouping links per note
  blob_key TEXT NOT NULL,              -- R2 object key of the encrypted snapshot; '' once the blob is gone
  expires_at INTEGER,                  -- ms since epoch; NULL = never expires
  revoked_at INTEGER,                  -- ms since epoch; NULL = not revoked
  created_at INTEGER NOT NULL
);
CREATE INDEX shares_user ON shares(user_id, draft_id, created_at);
CREATE INDEX shares_expiry ON shares(expires_at);

CREATE TABLE share_comments (
  id TEXT PRIMARY KEY,                 -- lowercase UUID from the reader's device (also encrypted inside)
  share_id TEXT NOT NULL REFERENCES shares(id) ON DELETE CASCADE,
  ciphertext TEXT NOT NULL,            -- base64url AES-256-GCM envelope; opaque
  created_at INTEGER NOT NULL
);
CREATE INDEX share_comments_share ON share_comments(share_id, created_at);

