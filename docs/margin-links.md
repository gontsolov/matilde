# Margin Links (E2EE human feedback)

Share a note for feedback at a public reader link whose fragment carries a random 256-bit key. The writer's Mac encrypts the note; the sync server stores only ciphertext; a reader opens the link in the browser, decrypts the note locally, and leaves margin notes that are encrypted in the browser too. The writer's Mac decrypts those notes and puts them in the draft's right-margin comments.

ROADMAP: UI-33. Related: cloud sync (SYNC-06/07), private comments (Review/UserComment.swift).

## Format (v1)

Defined once in Swift (`packages/MatildeKit/Sources/MatildeKit/Sharing/MarginLinkCrypto.swift`) and again for the browser (`apps/web/src/lib/reader/crypto.ts`); both test suites share fixed vectors in `MarginLinkTests` / `reader.test.ts`.

- **Link URL:** `https://matilde.page/r/<shareId>#k=<linkKey>`
  - `shareId`: 16 random bytes as 22 unpadded base64url characters, generated on the writer's device (`MarginLinkID.generate()`).
  - `linkKey`: 32 random bytes, unpadded base64url (43 characters). It lives only in the fragment: browsers never send the fragment to a server, and the page reads it from `location.hash`.
- **Envelope:** `version(1)=0x01 | nonce(12) | ciphertext | tag(16)`, AES-256-GCM, base64url (unpadded) in JSON.
- **Snapshot:** canonical JSON `{version: 1, title, goal?, body, createdAt}` (`createdAt` in milliseconds; `goal` omitted when empty). Encrypted with the link key directly. Associated data: `matilde-share-v1:snapshot:<shareId>` — the ciphertext can't be moved to another share.
- **Reader notes:** canonical JSON `{id, author, body, quote, prefix, suffix, createdAt}`. `id` is a lowercase UUID from the reader's browser; `quote`, `prefix`, `suffix` use the same anchor fields as `UserComment` (up to 40 UTF-16 units of context on each side, taken from the snapshot body). Encrypted with `HKDF-SHA256(linkKey, salt = empty, info = "matilde-share-comment-v1")` (AES-256-GCM). Associated data: `matilde-share-v1:comment:<shareId>:<commentId>`.

## Server (sync.matilde.page)

Full contract in [server/PROTOCOL.md](../server/PROTOCOL.md) ("Margin links"). The server never sees a note title, body, reader name or comment.

- D1 tables (`server/migrations/0006_shares.sql`): `shares` (id, user_id, draft_id, blob_key, expires_at, revoked_at, created_at) and `share_comments` (id, share_id, ciphertext, created_at).
- The encrypted snapshot is in R2 at `s/<shareId>`; revoking deletes the blob at once, and the daily cron removes blobs of expired links.
- Authenticated (sync access token): `POST /v1/shares`, `GET /v1/shares?draftId=…`, `DELETE /v1/shares/:id`, `GET /v1/shares/:id/comments`.
- Public: `GET /v1/public/shares/:id` (404 once expired or revoked) and `POST /v1/public/shares/:id/comments` (size-capped, per-network rate-limited, capped per link). Both answer CORS for `https://matilde.page` and skip the app build check.
- Limits: snapshot 2 MiB, reader note 16 KiB, 500 notes per link, 30 reader notes per network per hour, 200 links per account, lifetime up to 366 days.

## Mac app

- Command: File ▸ **Share for Feedback…** (`AppCommands` id `share-for-feedback`, also in the ⌘K palette and the floating document menu). Opens `MarginLinkSheet` (`apps/macos/Sources/Matilde/MarginLinkSheet.swift`).
- The sheet creates a link (7 days / 30 days / Never), puts it on the clipboard, lists this draft's links, copies or revokes them, and has **Check for Notes**.
- Margin links use Sync's session (`SyncCenter.shareClient()`); when Sync is off or signed out the sheet says so and offers Settings → Sync.
- Each link's key is kept in the workspace database (`state` row `marginLink.key.<shareId>`): device-local, never in the Markdown, never synced. A link created on another device lists without a URL to copy and without comment access.
- **Check for Notes** fetches the encrypted notes for this draft's links, decrypts them with the stored keys, maps each to a `UserComment` (`MarginLinkComment.userComment(draftID:inDraft:)`, `author` = the reader's name, anchored with `CommentAnchor`) and adds only notes this draft doesn't already have, matching by note id (archived and detached comments count). A note whose passage is gone stays detached until it returns. The margin cards show "From <name>" for notes left by a reader (or an AI tool).
- Existing OS clipboard privacy: the created URL goes to the pasteboard; nothing else leaves the Mac.

## Rune app (Matilde Beta)

Same format, server routes, link keys and expiry choices, from File ▸ **Share for Feedback…**, the ⌘K palette and the … menu (`apps/rune/src/margin_links.rs`, checked against the shared vectors). The key is saved before the note is uploaded, revoking first brings in notes left since the last check, and both apps can read or revoke links made in the other on the same Mac.

There is no button for reading notes. While the app is open and signed in, one window asks `GET /v1/shares` for every active link (at launch, every two minutes and when the sheet opens; expired links once per launch), fetches notes for the links whose key is in this workspace, and adds new ones to the margin of whichever note they belong to. It says so once ("1 new note on “Letter”"), stays quiet when there is nothing new or the check fails, and sends nothing when no link was ever made here.

## Reader page (matilde.page/r)

- `apps/web/src/pages/r.astro` builds `dist/r.html`; `apps/web/worker/index.ts` serves it for `/r` and `/r/<shareId>` (the id and key stay in the URL; nothing is counted or logged). The page is `noindex, nofollow` with `referrer: no-referrer`.
- `apps/web/src/lib/reader/crypto.ts`: WebCrypto AES-GCM + HKDF-SHA256, the same format as Swift.
- `apps/web/src/lib/reader/markdown.ts`: a small Markdown renderer (headings, emphasis, links, lists and checklists, quotes, dividers, code) that escapes all HTML and keeps each block's raw source slice. In the wide layout notes float beside the text (`margin.ts` moves overlapping ones apart), so commenting never moves a paragraph; quotes are shown without their Markdown markers while the anchor keeps the source. Selections and whole-block clicks become `quote/prefix/suffix` anchors in the snapshot's Markdown source.
- `apps/web/src/lib/reader/page.ts`: fetches the ciphertext, decrypts, renders the note in Matilde's paper palette (Newsreader, warm ivory, olive-gray ink, brown accent, right-margin note column), shows a "Leave a note" pill beside a selection, a composer in the margin (note + name), encrypts the note in the browser and POSTs the ciphertext. Sent notes stay in `sessionStorage` for the tab; readers never see anyone else's notes.
- Footer: "Encrypted on the sender's device. Only someone with the link can read it." and "Written in Matilde".
- Error states: missing/incomplete link (key missing), link no longer available (404: expired or revoked), couldn't open (decrypt failed), offline.

## Verification

- `packages/MatildeKit`: `swift test --disable-sandbox --filter MarginLinkTests` — key/id/URL, canonical snapshot JSON, shared WebCrypto vectors (snapshot + HKDF comment key + comment envelope), tamper/wrong-key/wrong-share detection, client request shapes, reader note to anchored `UserComment`.
- `server`: `pnpm test` — creation, validation, listing, revocation, expiry 404s, public fetch + CORS preflight, encrypted comment submission (idempotency, size caps, per-network rate limit, per-link cap), owner comment listing, cleanup.
- `apps/web`: `pnpm test` (shared vectors + Markdown rendering + anchoring + worker `/r` route), `pnpm run build`.
- `apps/macos`: `swift test --disable-sandbox --filter "MarginLinkModelTests|CommandRegistryTests"` — create/reload/revoke against a stub server, key in workspace state, reader notes imported once with author and anchor.
- Reader page checked in headless Chromium (light, dark, narrow, expired link, click-a-paragraph composer, selection pill + composer) against the built `dist/`.
- Not yet checked live on a Mac against the deployed server, or in a real browser selection on iOS/iPadOS.

