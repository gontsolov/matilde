// A small Markdown renderer for the reader page: the subset Matilde writes (headings, emphasis,
// links, lists and checklists, quotes, dividers, fenced code). Every block keeps its raw source
// slice so a reader's selection can be anchored in the draft it was shared from.

export type BlockKind = "heading" | "paragraph" | "listItem" | "quote" | "code" | "rule";

export interface Block {
  kind: BlockKind;
  /** Exact Markdown source of this block (without its trailing newline). */
  raw: string;
  /** UTF-16 offset of `raw` in the snapshot body. */
  start: number;
  /** UTF-16 length of `raw`. */
  length: number;
  /** Heading level 1–6 (headings only). */
  level?: number;
  /** Ordered list item (integer marker). */
  ordered?: boolean;
  /** Task list marker: true (checked), false (unchecked), null (not a task). */
  checked?: boolean | null;
}

interface SourceLine {
  text: string;
  start: number;
  end: number;
}

function splitLines(markdown: string): SourceLine[] {
  const lines: SourceLine[] = [];
  let start = 0;
  for (const part of markdown.split("\n")) {
    const trimmed = part.endsWith("\r") ? part.slice(0, -1) : part;
    lines.push({ text: trimmed, start, end: start + trimmed.length });
    start += part.length + 1;
  }
  return lines;
}

const FENCE_RE = /^\s*(`{3,}|~{3,})/;
const HEADING_RE = /^(#{1,6})\s+(.*)$/;
const RULE_RE = /^\s{0,3}([-*_])(?:\s*\1){2,}\s*$/;
const QUOTE_RE = /^\s{0,3}>\s?/;
const LIST_RE = /^(\s*)([-*+]|(\d+)[.)])\s+(.*)$/;
const TASK_RE = /^\[([ xX])\]\s+(.*)$/;

/** Splits the Markdown body into blocks, keeping every block's exact source range. */
export function parseBlocks(markdown: string): Block[] {
  const lines = splitLines(markdown);
  const blocks: Block[] = [];
  let i = 0;
  const push = (kind: BlockKind, from: number, to: number, extra: Partial<Block> = {}) => {
    const first = lines[from]!;
    const last = lines[to]!;
    const raw = markdown.slice(first.start, last.end);
    if (!raw.trim()) return;
    blocks.push({ kind, raw, start: first.start, length: raw.length, ...extra });
  };
  while (i < lines.length) {
    const line = lines[i]!.text;
    if (!line.trim()) {
      i += 1;
      continue;
    }
    // Fenced code: runs to the closing fence (or the end of the note).
    const fence = FENCE_RE.exec(line);
    if (fence) {
      const marker = fence[1]![0]!;
      const size = fence[1]!.length;
      let j = i + 1;
      while (j < lines.length) {
        const close = lines[j]!.text.trim();
        if (close.length >= size && [...close].every((char) => char === marker)) break;
        j += 1;
      }
      push("code", i, Math.min(j, lines.length - 1));
      i = j + 1;
      continue;
    }
    const heading = HEADING_RE.exec(line);
    if (heading) {
      push("heading", i, i, { level: heading[1]!.length });
      i += 1;
      continue;
    }
    if (RULE_RE.test(line)) {
      push("rule", i, i);
      i += 1;
      continue;
    }
    if (QUOTE_RE.test(line)) {
      let j = i;
      while (j < lines.length && QUOTE_RE.test(lines[j]!.text)) j += 1;
      push("quote", i, j - 1);
      i = j;
      continue;
    }
    const list = LIST_RE.exec(line);
    if (list) {
      // An item may carry indented continuation lines.
      let j = i + 1;
      while (j < lines.length && lines[j]!.text.trim() && /^\s+/.test(lines[j]!.text) && !LIST_RE.exec(lines[j]!.text)) j += 1;
      const content = list[4] ?? "";
      const task = TASK_RE.exec(content);
      const ordered = list[3] !== undefined;
      push("listItem", i, j - 1, { ordered, checked: task ? task[1]!.toLowerCase() === "x" : null });
      i = j;
      continue;
    }
    // Paragraph: until a blank line or the start of another construct.
    let j = i + 1;
    while (j < lines.length) {
      const next = lines[j]!.text;
      if (!next.trim()) break;
      if (FENCE_RE.test(next) || HEADING_RE.test(next) || RULE_RE.test(next) || QUOTE_RE.test(next) || LIST_RE.test(next)) break;
      j += 1;
    }
    push("paragraph", i, j - 1);
    i = j;
  }
  return blocks;
}

// MARK: Inline rendering

function escapeHTML(text: string): string {
  return text.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;").replace(/'/g, "&#39;");
}

const SAFE_URL_RE = /^(https?:\/\/|mailto:)/i;

/** Renders inline Markdown to safe HTML. Raw HTML in the note is shown as text, never interpreted. */
export function renderInline(source: string): string {
  const tokens: string[] = [];
  const hold = (html: string): string => {
    tokens.push(html);
    return `\u0000${tokens.length - 1}\u0000`;
  };
  let text = escapeHTML(source);

  // Inline code first: nothing inside it is formatted.
  text = text.replace(/`([^`]+)`/g, (_, code: string) => hold(`<code>${code}</code>`));

  // Images: shared notes point at local files the reader doesn't have; show the alt text quietly.
  text = text.replace(/!\[([^\]]*)\]\([^)]*\)/g, (_, alt: string) => hold(`<span class="reader-image" title="Image">${alt || "Image"}</span>`));

  // Links: only http(s) and mailto; anything else stays text.
  text = text.replace(/\[([^\]]+)\]\(([^)\s]+)\)/g, (whole: string, label: string, url: string) => {
    if (!SAFE_URL_RE.test(url)) return whole;
    return hold(`<a href="${url}" target="_blank" rel="noopener noreferrer">${label}</a>`);
  });

  text = text.replace(/\*\*([^*]+)\*\*/g, "<strong>$1</strong>");
  text = text.replace(/__([^_]+)__/g, "<strong>$1</strong>");
  text = text.replace(/(^|[^*])\*([^*\n]+)\*/g, "$1<em>$2</em>");
  text = text.replace(/(^|[^_])_([^_\n]+)_/g, "$1<em>$2</em>");

  return text.replace(/\u0000(\d+)\u0000/g, (_, index: string) => tokens[Number(index)] ?? "");
}

/** The rendered text of a block (Markdown markers removed), for task labels and emptiness checks. */
export function blockText(block: Block): string {
  const lines = block.raw.split("\n");
  switch (block.kind) {
    case "heading":
      return lines.map((line) => line.replace(HEADING_RE, "$2")).join(" ");
    case "quote":
      return lines.map((line) => line.replace(QUOTE_RE, "")).join(" ");
    case "listItem": {
      const first = lines[0] ?? "";
      const match = LIST_RE.exec(first);
      const rest = lines.slice(1).map((line) => line.trim());
      const content = (match?.[4] ?? first).replace(TASK_RE, "$2");
      return [content, ...rest].join(" ");
    }
    case "code": {
      const inner = lines.slice(1, lines.length - 1);
      return (lines.length === 1 ? [] : inner).join("\n");
    }
    default:
      return block.raw;
  }
}

/** The block's inner HTML (without its wrapper element). */
export function renderBlockContent(block: Block): string {
  switch (block.kind) {
    case "heading":
      return renderInline(block.raw.replace(HEADING_RE, "$2"));
    case "quote":
      return block.raw
        .split("\n")
        .map((line) => line.replace(QUOTE_RE, ""))
        .join("\n")
        .split(/\n\s*\n/)
        .map((part) => `<p>${renderInline(part.replace(/\n/g, " ").trim())}</p>`)
        .join("");
    case "listItem": {
      const lines = block.raw.split("\n");
      const match = LIST_RE.exec(lines[0] ?? "");
      const content = (match?.[4] ?? lines[0] ?? "").replace(TASK_RE, "$2");
      const rest = lines.slice(1).map((line) => line.trim());
      return renderInline([content, ...rest].join(" "));
    }
    case "code": {
      const lines = block.raw.split("\n");
      const inner = lines.slice(1, lines.length - 1);
      return escapeHTML(lines.length >= 2 ? inner.join("\n") : "");
    }
    default:
      return renderInline(block.raw.replace(/\n/g, " "));
  }
}

/** The block's element HTML: a `data-block` wrapper that selections can be traced back to. */
export function renderBlockHTML(block: Block, index: number): string {
  switch (block.kind) {
    case "heading": {
      const level = Math.min(6, Math.max(1, block.level ?? 1));
      return `<h${level} class="reader-block" data-block="${index}">${renderBlockContent(block)}</h${level}>`;
    }
    case "quote":
      return `<blockquote class="reader-block reader-quote" data-block="${index}">${renderBlockContent(block)}</blockquote>`;
    case "code":
      return `<pre class="reader-block reader-code" data-block="${index}"><code>${renderBlockContent(block)}</code></pre>`;
    case "rule":
      return `<hr class="reader-block reader-rule" data-block="${index}" />`;
    case "listItem": {
      const marker = block.checked !== null && block.checked !== undefined
        ? `<span class="reader-checkbox${block.checked ? " checked" : ""}" aria-hidden="true"></span>`
        : block.ordered
          ? `<span class="reader-marker ordered" aria-hidden="true">${/^(\s*)(\d+)/.exec(block.raw)?.[2] ?? "1"}.</span>`
          : `<span class="reader-marker" aria-hidden="true">•</span>`;
      return `<div class="reader-block reader-list-item" data-block="${index}">${marker}<div class="reader-list-content">${renderBlockContent(block)}</div></div>`;
    }
    default:
      return `<p class="reader-block" data-block="${index}">${renderBlockContent(block)}</p>`;
  }
}

/** A quote for display, without its Markdown markers. The anchor itself keeps the exact source. */
export function displayQuote(quote: string): string {
  const entities: Record<string, string> = { "&lt;": "<", "&gt;": ">", "&quot;": '"', "&#39;": "'", "&amp;": "&" };
  const plain = parseBlocks(quote)
    .map((block) => (block.kind === "code" ? blockText(block) : renderInline(blockText(block)).replace(/<[^>]+>/g, "")))
    .join("\n")
    .replace(/&(?:lt|gt|quot|#39|amp);/g, (entity) => entities[entity] ?? entity)
    .trim();
  return plain || quote;
}

// MARK: Anchors

/** Same context length as CommentAnchor.contextLength in MatildeKit. */
export const ANCHOR_CONTEXT = 40;

export interface SelectionAnchor {
  blockIndex: number;
  quote: string;
  prefix: string;
  suffix: string;
}

function sliceContext(body: string, start: number, length: number): { prefix: string; suffix: string } {
  return {
    prefix: body.slice(Math.max(0, start - ANCHOR_CONTEXT), start),
    suffix: body.slice(start + length, start + length + ANCHOR_CONTEXT),
  };
}

function escapeRegExp(text: string): string {
  return text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

/** Anchor for a whole block (clicking a paragraph): its raw Markdown source. */
export function anchorForBlock(body: string, block: Block, blockIndex: number): SelectionAnchor | null {
  const leading = block.raw.length - block.raw.trimStart().length;
  const quote = block.raw.trim();
  if (!quote) return null;
  const start = block.start + leading;
  return { blockIndex, quote, ...sliceContext(body, start, quote.length) };
}

/**
 * Anchor for a text selection inside a block. Prefers the exact selected text in the block's
 * Markdown source (tolerating soft wraps with whitespace-insensitive matching); falls back to
 * the whole block when formatting hides the exact text.
 */
export function anchorForSelection(body: string, block: Block, blockIndex: number, selected: string): SelectionAnchor | null {
  if (!selected.trim()) return anchorForBlock(body, block, blockIndex);
  let index = block.raw.indexOf(selected);
  let quote = selected;
  if (index < 0) {
    const words = selected.trim().split(/\s+/).filter(Boolean).map(escapeRegExp);
    if (words.length > 0) {
      const match = new RegExp(words.join("\\s+")).exec(block.raw);
      if (match && match[0].length > 0) {
        index = match.index;
        quote = match[0];
      }
    }
  }
  if (index < 0) return anchorForBlock(body, block, blockIndex);
  const start = block.start + index;
  return { blockIndex, quote, ...sliceContext(body, start, quote.length) };
}

