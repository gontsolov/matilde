import { describe, expect, it } from "vitest";
import {
  base64urlToBytes,
  bytesToBase64url,
  canonicalCommentJSON,
  commentAssociatedData,
  decryptSnapshot,
  deriveCommentKeyBytes,
  encryptComment,
  isValidShareId,
  openEnvelope,
  parseShareLocation,
  sealEnvelope,
  snapshotAssociatedData,
  type MarginComment,
} from "../src/lib/reader/crypto";
import {
  anchorForBlock,
  anchorForSelection,
  displayQuote,
  renderBlockHTML,
  renderInline,
  parseBlocks,
} from "../src/lib/reader/markdown";
import { CARD_GAP, placeCards } from "../src/lib/reader/margin";

const encoder = new TextEncoder();
const decoder = new TextDecoder();

// Shared with packages/MatildeKit/Tests/MatildeKitTests/MarginLinkTests.swift:
// key = bytes 1...32, nonce = 0xa0...0xab, share id = bytes 0x10...0x1f.
const VECTOR_KEY = "AQIDBAUGBwgJCgsMDQ4PEBESExQVFhcYGRobHB0eHyA";
const VECTOR_SHARE_ID = "EBESExQVFhcYGRobHB0eHw";
const VECTOR_COMMENT_KEY_HEX = "5af2f801cf14c6819c5a414ca5ebb9ce36153978c917c8f7369cf56b0ce3216a";
const VECTOR_SNAPSHOT_JSON =
  '{"body":"A line — with ünicode / and **bold**.","createdAt":1766966400000,"goal":"A quiet test","title":"Test Note","version":1}';
const VECTOR_SNAPSHOT_ENVELOPE =
  "AaChoqOkpaanqKmqq8LzXwmZzHg-XU-CB5jrRaS1VyQ5LwEU7AeYaZM7LbdRVPG26I681BQHXKL2ylJkDTeUXOav6Zu0PIHnsbYUPVmbdJXdmB14weqgdsQu-JywrPM0cVq3cge8m6NOx7Mw0nD8Ln81iCzFwat0VCcDj7LBnDYDtPLw87KEOsWDKFz3wLw7Wkr-ollvW4TNRahE-yCs3w";
const VECTOR_COMMENT_ID = "3f1d2c4a-5b6e-4a7c-8d9e-0f1a2b3c4d5e";
const VECTOR_COMMENT_JSON =
  '{"author":"Anna","body":"Lovely.","createdAt":1766966500000,"id":"3f1d2c4a-5b6e-4a7c-8d9e-0f1a2b3c4d5e","prefix":"Start. ","quote":"bold","suffix":" End."}';
const VECTOR_COMMENT_ENVELOPE =
  "AaChoqOkpaanqKmqqxNMnKJxE0D07ZTmnHGf8IavWfcqMy4_zjOZuQj9rHfurjjk8-JCnmeK5Vh8_CSLOthE_dfQhjvBYNw1LQQtm4qnntoikghst-blv9i-sZdQJ_s6GdkY3NA8HEuu4cmGTP698NEo45qrfJVZkNqfVbvtopaVKki_En1dtqt99Q-_q8Y_rLqaFbQQXUKMGLj7HMeD4tGdh3QIwG1DT4DyCV8BFp6HFhqKuZ6_kw";

const vectorKey = base64urlToBytes(VECTOR_KEY)!;
const vectorNonce = new Uint8Array(12).map((_, i) => 0xa0 + i);

function hex(bytes: Uint8Array): string {
  return Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
}

describe("base64url", () => {
  it("round-trips bytes without padding", () => {
    const bytes = new Uint8Array(32).map((_, i) => i * 7 + 3);
    const text = bytesToBase64url(bytes);
    expect(text).not.toContain("=");
    expect(text).not.toContain("+");
    expect(text).not.toContain("/");
    expect(Array.from(base64urlToBytes(text)!)).toEqual(Array.from(bytes));
    expect(base64urlToBytes("not base64url!")).toBeNull();
  });

  it("accepts only canonical 16-byte share ids", () => {
    expect(isValidShareId(VECTOR_SHARE_ID)).toBe(true);
    expect(isValidShareId("short")).toBe(false);
    expect(isValidShareId(VECTOR_SHARE_ID.slice(0, 21) + "B")).toBe(false); // trailing bits set
    expect(isValidShareId(VECTOR_SHARE_ID + "A")).toBe(false);
  });
});

describe("parseShareLocation", () => {
  it("reads the share id from the path and the link key from the fragment", () => {
    const location = parseShareLocation(`/r/${VECTOR_SHARE_ID}`, `#k=${VECTOR_KEY}`);
    expect(location.ok).toBe(true);
    if (!location.ok) return;
    expect(location.shareId).toBe(VECTOR_SHARE_ID);
    expect(Array.from(location.key)).toEqual(Array.from(vectorKey));
  });

  it("reports a missing or malformed key separately from a bad path", () => {
    expect(parseShareLocation(`/r/${VECTOR_SHARE_ID}`, "")).toEqual({ ok: false, reason: "key" });
    expect(parseShareLocation(`/r/${VECTOR_SHARE_ID}`, "#k=short")).toEqual({ ok: false, reason: "key" });
    expect(parseShareLocation(`/r/${VECTOR_SHARE_ID}`, "#other=1")).toEqual({ ok: false, reason: "key" });
    expect(parseShareLocation("/r/nope", `#k=${VECTOR_KEY}`)).toEqual({ ok: false, reason: "path" });
    expect(parseShareLocation("/elsewhere/" + VECTOR_SHARE_ID, `#k=${VECTOR_KEY}`)).toEqual({ ok: false, reason: "path" });
  });
});

describe("snapshot encryption", () => {
  it("matches the shared vector that MatildeKit seals", async () => {
    const sealed = await sealEnvelope(
      encoder.encode(VECTOR_SNAPSHOT_JSON),
      vectorKey,
      vectorNonce,
      snapshotAssociatedData(VECTOR_SHARE_ID),
    );
    expect(bytesToBase64url(sealed)).toBe(VECTOR_SNAPSHOT_ENVELOPE);

    const snapshot = await decryptSnapshot(sealed, VECTOR_SHARE_ID, vectorKey);
    expect(snapshot).toEqual({
      version: 1,
      title: "Test Note",
      goal: "A quiet test",
      body: "A line — with ünicode / and **bold**.",
      createdAt: 1766966400000,
    });
  });

  it("detects tampering, wrong keys and a moved ciphertext", async () => {
    const envelope = base64urlToBytes(VECTOR_SNAPSHOT_ENVELOPE)!;
    for (const index of [0, 1, 8, envelope.length - 1]) {
      const tampered = envelope.slice();
      tampered[index] = tampered[index]! ^ 0x01;
      await expect(decryptSnapshot(tampered, VECTOR_SHARE_ID, vectorKey)).rejects.toThrow();
    }
    const otherKey = new Uint8Array(32).fill(9);
    await expect(decryptSnapshot(envelope, VECTOR_SHARE_ID, otherKey)).rejects.toThrow("authenticationFailed");
    // The share id is part of the associated data.
    const otherShare = base64urlToBytes("AQIDBAUGBwgJCgsMDQ4PEA")!;
    const otherId = bytesToBase64url(otherShare.slice(0, 16));
    await expect(decryptSnapshot(envelope, otherId, vectorKey)).rejects.toThrow("authenticationFailed");
    await expect(decryptSnapshot(envelope.slice(0, 10), VECTOR_SHARE_ID, vectorKey)).rejects.toThrow("malformed");
    const wrongVersion = envelope.slice();
    wrongVersion[0] = 2;
    await expect(decryptSnapshot(wrongVersion, VECTOR_SHARE_ID, vectorKey)).rejects.toThrow("unsupported");
  });

  it("omits an empty goal", async () => {
    const json = '{"body":"text","createdAt":1,"title":"Note","version":1}';
    const sealed = await sealEnvelope(encoder.encode(json), vectorKey, vectorNonce, snapshotAssociatedData(VECTOR_SHARE_ID));
    const snapshot = await decryptSnapshot(sealed, VECTOR_SHARE_ID, vectorKey);
    expect(snapshot.goal).toBeUndefined();
  });
});

describe("reader comments", () => {
  it("derives the comment key with HKDF-SHA256 and matches the shared vector", async () => {
    const commentKey = await deriveCommentKeyBytes(vectorKey);
    expect(hex(commentKey)).toBe(VECTOR_COMMENT_KEY_HEX);
    expect(Array.from(commentKey)).not.toEqual(Array.from(vectorKey));

    const sealed = await sealEnvelope(
      encoder.encode(VECTOR_COMMENT_JSON),
      commentKey,
      vectorNonce,
      commentAssociatedData(VECTOR_SHARE_ID, VECTOR_COMMENT_ID),
    );
    expect(bytesToBase64url(sealed)).toBe(VECTOR_COMMENT_ENVELOPE);

    // A comment sealed with the snapshot key directly would not open: comments use the derived key.
    await expect(
      openEnvelope(sealed, vectorKey, commentAssociatedData(VECTOR_SHARE_ID, VECTOR_COMMENT_ID)),
    ).rejects.toThrow("authenticationFailed");
    // Or moved to another comment id.
    await expect(
      openEnvelope(sealed, commentKey, commentAssociatedData(VECTOR_SHARE_ID, "00000000-0000-4000-8000-000000000000")),
    ).rejects.toThrow("authenticationFailed");

    const plain = await openEnvelope(sealed, commentKey, commentAssociatedData(VECTOR_SHARE_ID, VECTOR_COMMENT_ID));
    expect(JSON.parse(decoder.decode(plain))).toEqual(JSON.parse(VECTOR_COMMENT_JSON));
  });

  it("formats the canonical comment JSON in sorted key order", () => {
    const comment: MarginComment = JSON.parse(VECTOR_COMMENT_JSON) as MarginComment;
    expect(canonicalCommentJSON(comment)).toBe(VECTOR_COMMENT_JSON);
  });

  it("encrypts a new note with a fresh nonce so it decrypts with the reader's key", async () => {
    const comment: MarginComment = {
      id: "6a5d4c3b-2a19-4f8e-9d7c-6b5a49382716",
      author: "Anna",
      body: "Maybe cut this sentence?",
      quote: "a long sentence",
      prefix: "Before. ",
      suffix: " After.",
      createdAt: 1766966600000,
    };
    const ciphertext = await encryptComment(comment, VECTOR_SHARE_ID, vectorKey);
    const envelope = base64urlToBytes(ciphertext)!;
    const commentKey = await deriveCommentKeyBytes(vectorKey);
    const plain = await openEnvelope(envelope, commentKey, commentAssociatedData(VECTOR_SHARE_ID, comment.id));
    expect(JSON.parse(decoder.decode(plain))).toEqual(comment);

    // Two encryptions of the same note differ (random nonce).
    const again = await encryptComment(comment, VECTOR_SHARE_ID, vectorKey);
    expect(again).not.toBe(ciphertext);
  });
});

describe("markdown reading", () => {
  const body = [
    "# A heading",
    "",
    "A paragraph with **bold**, *italic*, `code` and a [link](https://example.com).",
    "",
    "- first item",
    "- [x] done item",
    "",
    "> A quote line",
    "> with two lines",
    "",
    "```",
    "let x = 1;",
    "```",
    "",
    "---",
  ].join("\n");

  it("splits blocks and keeps each block's exact source slice", () => {
    const blocks = parseBlocks(body);
    expect(blocks.map((block) => block.kind)).toEqual([
      "heading",
      "paragraph",
      "listItem",
      "listItem",
      "quote",
      "code",
      "rule",
    ]);
    for (const block of blocks) expect(body.slice(block.start, block.start + block.length)).toBe(block.raw);
    expect(blocks[0]).toMatchObject({ level: 1, raw: "# A heading" });
    expect(blocks[2]).toMatchObject({ ordered: false, checked: null, raw: "- first item" });
    expect(blocks[3]).toMatchObject({ ordered: false, checked: true, raw: "- [x] done item" });
    expect(blocks[5]!.raw).toBe("```\nlet x = 1;\n```");
  });

  it("renders inline Markdown and never lets HTML through", () => {
    expect(renderInline("**bold** and *italic* and `code`")).toBe("<strong>bold</strong> and <em>italic</em> and <code>code</code>");
    expect(renderInline("[site](https://example.com)")).toBe('<a href="https://example.com" target="_blank" rel="noopener noreferrer">site</a>');
    expect(renderInline("[bad](javascript:alert(1))")).toBe("[bad](javascript:alert(1))");
    expect(renderInline("<script>alert(1)</script>")).toBe("&lt;script&gt;alert(1)&lt;/script&gt;");
    expect(renderInline("![alt](.assets/image.png)")).toBe('<span class="reader-image" title="Image">alt</span>');
  });

  it("wraps every block in a data-block element", () => {
    const blocks = parseBlocks(body);
    expect(renderBlockHTML(blocks[0]!, 0)).toBe('<h1 class="reader-block" data-block="0">A heading</h1>');
    expect(renderBlockHTML(blocks[1]!, 1)).toContain('data-block="1"');
    expect(renderBlockHTML(blocks[3]!, 3)).toContain('class="reader-checkbox checked"');
    expect(renderBlockHTML(blocks[5]!, 5)).toBe('<pre class="reader-block reader-code" data-block="5"><code>let x = 1;</code></pre>');
    expect(renderBlockHTML(blocks[6]!, 6)).toBe('<hr class="reader-block reader-rule" data-block="6" />');
  });

  it("anchors a selection with the quote and 40-unit context that CommentAnchor expects", () => {
    const note = "Before this sentence there is some text. A long sentence follows it here. After words continue.";
    const blocks = parseBlocks(note);
    const block = blocks[0]!;
    const anchor = anchorForSelection(note, block, 0, "A long sentence");
    expect(anchor).not.toBeNull();
    expect(anchor!.quote).toBe("A long sentence");
    const at = note.indexOf("A long sentence");
    expect(anchor!.prefix).toBe(note.slice(Math.max(0, at - 40), at));
    expect(anchor!.suffix).toBe(note.slice(at + "A long sentence".length, at + "A long sentence".length + 40));

    // A soft wrap in the source still matches the selection's text.
    const wrapped = "A first line\nthat continues here after the break.";
    const wrappedBlocks = parseBlocks(wrapped);
    const soft = anchorForSelection(wrapped, wrappedBlocks[0]!, 0, "line that continues");
    expect(soft!.quote).toBe("line\nthat continues");

    // Formatting in the source falls back to the whole block.
    const formatted = "A **bold** word and the rest.";
    const formattedBlocks = parseBlocks(formatted);
    const fallback = anchorForSelection(formatted, formattedBlocks[0]!, 0, "bold word");
    expect(fallback!.quote).toBe(formatted);

    // Clicking a paragraph anchors its whole text.
    const whole = anchorForBlock(note, block, 0);
    expect(whole!.quote).toBe(note);
    expect(whole!.prefix).toBe("");
    expect(whole!.suffix).toBe("");
  });

  it("shows a quote without its Markdown markers", () => {
    expect(displayQuote("- hide scrollbars everywhere")).toBe("hide scrollbars everywhere");
    expect(displayQuote("- [x] **done** & `dusted`")).toBe("done & dusted");
    expect(displayQuote("## A <b>heading</b>")).toBe("A <b>heading</b>");
    expect(displayQuote("plain words - with a dash")).toBe("plain words - with a dash");
  });
});

describe("margin notes", () => {
  const card = (top: number, height = 100) => ({ top, height });

  it("keeps each note beside its passage when there is room", () => {
    expect(placeCards([card(0), card(300)], null)).toEqual([0, 300]);
  });

  it("moves notes that would overlap below each other", () => {
    expect(placeCards([card(0), card(40), card(500)], null)).toEqual([0, 100 + CARD_GAP, 500]);
  });

  it("keeps the note being written beside its passage", () => {
    expect(placeCards([card(200), card(240), card(260)], 1)).toEqual([240 - CARD_GAP - 100, 240, 240 + 100 + CARD_GAP]);
    // Near the top there is no room above, so nothing leaves the page.
    expect(placeCards([card(0), card(20)], 1)).toEqual([0, 100 + CARD_GAP]);
  });
});
