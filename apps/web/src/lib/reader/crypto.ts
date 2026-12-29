// Browser-side crypto for the Matilde reader page (https://matilde.page/r/<id>#k=<key>).
// Matches packages/MatildeKit/Sources/MatildeKit/Sharing/MarginLinkCrypto.swift:
//   envelope     = version(1)=0x01 | nonce(12) | ciphertext | tag(16)   (AES-256-GCM)
//   snapshot AAD = "matilde-share-v1:snapshot:" + shareId
//   comment AAD  = "matilde-share-v1:comment:" + shareId + ":" + commentId
//   comment key  = HKDF-SHA256(link key, salt = empty, info = "matilde-share-comment-v1")
// The link key lives only in the URL fragment: it is never sent to the server.

export interface MarginSnapshot {
  version: number;
  title: string;
  goal?: string;
  body: string;
  createdAt: number;
}

export interface MarginComment {
  id: string;
  author: string;
  body: string;
  quote: string;
  prefix: string;
  suffix: string;
  createdAt: number;
}

const VERSION = 1;
const NONCE_BYTES = 12;
const TAG_BYTES = 16;
const KEY_BYTES = 32;
const SHARE_ID_RE = /^[A-Za-z0-9_-]{22}$/;
const COMMENT_KEY_INFO = "matilde-share-comment-v1";

const encoder = new TextEncoder();
const decoder = new TextDecoder();

export function toArrayBuffer(bytes: Uint8Array): ArrayBuffer {
  const copy = new ArrayBuffer(bytes.byteLength);
  new Uint8Array(copy).set(bytes);
  return copy;
}

export function bytesToBase64url(bytes: Uint8Array): string {
  let binary = "";
  for (let i = 0; i < bytes.length; i++) binary += String.fromCharCode(bytes[i]!);
  return btoa(binary).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

export function base64urlToBytes(text: string): Uint8Array | null {
  if (!/^[A-Za-z0-9_-]*$/.test(text)) return null;
  const padded = text.replace(/-/g, "+").replace(/_/g, "/") + "===".slice((text.length + 3) % 4);
  let binary: string;
  try {
    binary = atob(padded);
  } catch {
    return null;
  }
  const out = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i++) out[i] = binary.charCodeAt(i);
  return out;
}

/** A share id is the canonical base64url of exactly 16 random bytes. */
export function isValidShareId(id: string): boolean {
  if (!SHARE_ID_RE.test(id)) return false;
  const bytes = base64urlToBytes(id);
  return bytes !== null && bytes.length === 16 && bytesToBase64url(bytes) === id;
}

export type ShareLocation = { ok: true; shareId: string; key: Uint8Array } | { ok: false; reason: "path" | "key" };

/** Reads `/r/<shareId>` and `#k=<key>` from a URL's pathname and hash (the fragment never leaves the browser). */
export function parseShareLocation(pathname: string, hash: string): ShareLocation {
  const match = /^\/r\/([^/]+)\/?$/.exec(pathname);
  const shareId = match?.[1] ?? "";
  if (!isValidShareId(shareId)) return { ok: false, reason: "path" };
  const fragment = hash.startsWith("#") ? hash.slice(1) : hash;
  if (!fragment.startsWith("k=")) return { ok: false, reason: "key" };
  const key = base64urlToBytes(fragment.slice(2));
  if (!key || key.length !== KEY_BYTES) return { ok: false, reason: "key" };
  return { ok: true, shareId, key };
}

export function snapshotAssociatedData(shareId: string): string {
  return `matilde-share-v1:snapshot:${shareId}`;
}

export function commentAssociatedData(shareId: string, commentId: string): string {
  return `matilde-share-v1:comment:${shareId}:${commentId}`;
}

async function importAesKey(bytes: Uint8Array, usages: ("encrypt" | "decrypt")[]): Promise<CryptoKey> {
  return crypto.subtle.importKey("raw", toArrayBuffer(bytes), { name: "AES-GCM" }, false, usages);
}

/** HKDF-SHA256(link key, salt = empty, info = "matilde-share-comment-v1"). */
export async function deriveCommentKeyBytes(linkKey: Uint8Array): Promise<Uint8Array> {
  const base = await crypto.subtle.importKey("raw", toArrayBuffer(linkKey), "HKDF", false, ["deriveBits"]);
  const bits = await crypto.subtle.deriveBits(
    { name: "HKDF", hash: "SHA-256", salt: new ArrayBuffer(0), info: toArrayBuffer(encoder.encode(COMMENT_KEY_INFO)) },
    base,
    256,
  );
  return new Uint8Array(bits);
}

/** Seals version(1) | nonce(12) | ciphertext | tag(16). `nonce` is 12 random bytes in production. */
export async function sealEnvelope(plaintext: Uint8Array, keyBytes: Uint8Array, nonce: Uint8Array, aad: string): Promise<Uint8Array> {
  if (keyBytes.length !== KEY_BYTES) throw new Error("malformed");
  if (nonce.length !== NONCE_BYTES) throw new Error("malformed");
  const key = await importAesKey(keyBytes, ["encrypt"]);
  const sealed = new Uint8Array(
    await crypto.subtle.encrypt(
      { name: "AES-GCM", iv: toArrayBuffer(nonce), additionalData: toArrayBuffer(encoder.encode(aad)), tagLength: 128 },
      key,
      toArrayBuffer(plaintext),
    ),
  );
  const out = new Uint8Array(1 + NONCE_BYTES + sealed.length);
  out[0] = VERSION;
  out.set(nonce, 1);
  out.set(sealed, 1 + NONCE_BYTES);
  return out;
}

/** Opens an envelope; throws "malformed", "unsupported" or "authenticationFailed" (tampered or wrong key). */
export async function openEnvelope(envelope: Uint8Array, keyBytes: Uint8Array, aad: string): Promise<Uint8Array> {
  if (keyBytes.length !== KEY_BYTES) throw new Error("malformed");
  if (envelope.length < 1 + NONCE_BYTES + TAG_BYTES) throw new Error("malformed");
  if (envelope[0] !== VERSION) throw new Error("unsupported");
  const nonce = envelope.subarray(1, 1 + NONCE_BYTES);
  const body = envelope.subarray(1 + NONCE_BYTES);
  const key = await importAesKey(keyBytes, ["decrypt"]);
  try {
    const plain = await crypto.subtle.decrypt(
      { name: "AES-GCM", iv: toArrayBuffer(nonce), additionalData: toArrayBuffer(encoder.encode(aad)), tagLength: 128 },
      key,
      toArrayBuffer(body),
    );
    return new Uint8Array(plain);
  } catch {
    throw new Error("authenticationFailed");
  }
}

function parseSnapshot(json: string): MarginSnapshot {
  const raw = JSON.parse(json) as Partial<MarginSnapshot>;
  if (raw.version !== VERSION) throw new Error("unsupported");
  if (typeof raw.title !== "string" || typeof raw.body !== "string" || typeof raw.createdAt !== "number") throw new Error("malformed");
  if (raw.goal !== undefined && raw.goal !== null && typeof raw.goal !== "string") throw new Error("malformed");
  return {
    version: VERSION,
    title: raw.title,
    ...(typeof raw.goal === "string" && raw.goal.length > 0 ? { goal: raw.goal } : {}),
    body: raw.body,
    createdAt: raw.createdAt,
  };
}

/** Decrypts the snapshot (ciphertext is the raw envelope bytes). */
export async function decryptSnapshot(envelope: Uint8Array, shareId: string, linkKey: Uint8Array): Promise<MarginSnapshot> {
  const plain = await openEnvelope(envelope, linkKey, snapshotAssociatedData(shareId));
  return parseSnapshot(decoder.decode(plain));
}

/** Canonical comment JSON: sorted keys, matching Swift's JSONEncoder (.sortedKeys). */
export function canonicalCommentJSON(comment: MarginComment): string {
  return JSON.stringify({
    author: comment.author,
    body: comment.body,
    createdAt: comment.createdAt,
    id: comment.id,
    prefix: comment.prefix,
    quote: comment.quote,
    suffix: comment.suffix,
  });
}

/** Encrypts one reader note with the comment key; returns the envelope as base64url. */
export async function encryptComment(comment: MarginComment, shareId: string, linkKey: Uint8Array): Promise<string> {
  const commentKey = await deriveCommentKeyBytes(linkKey);
  const nonce = crypto.getRandomValues(new Uint8Array(NONCE_BYTES));
  const envelope = await sealEnvelope(
    encoder.encode(canonicalCommentJSON(comment)),
    commentKey,
    nonce,
    commentAssociatedData(shareId, comment.id),
  );
  return bytesToBase64url(envelope);
}

