// The changelog body is simple Markdown (paragraphs and `- ` bullets, bold, italics and links; see
// changelog/README.md). Entries with films split it so the opening paragraph stays above the films;
// entries without films keep Astro's own Markdown rendering. Same block rules as changelog.py.
export type ChangelogBlock = { kind: "p"; text: string } | { kind: "ul"; items: string[] };

export function parseChangelogBody(body: string): ChangelogBlock[] {
  const blocks: (ChangelogBlock & { closed?: boolean })[] = [];
  for (const chunk of body.trim().split(/\n\s*\n/)) {
    for (const raw of chunk.split("\n")) {
      const line = raw.trim();
      if (!line) continue;
      if (line.startsWith("- ")) {
        const last = blocks.at(-1);
        if (!last || last.kind !== "ul" || last.closed) blocks.push({ kind: "ul", items: [], closed: false });
        const list = blocks.at(-1) as { kind: "ul"; items: string[]; closed?: boolean };
        list.items.push(line.slice(2).trim());
      } else if (blocks.length && !blocks.at(-1)!.closed) {
        const last = blocks.at(-1)!;
        if (last.kind === "ul") last.items[last.items.length - 1] += " " + line;
        else last.text += " " + line;
      } else {
        blocks.push({ kind: "p", text: line, closed: false });
      }
    }
    if (blocks.length) blocks.at(-1)!.closed = true;
  }
  return blocks.map(({ closed: _closed, ...block }) => block as ChangelogBlock);
}

const escapeHtml = (text: string) => text.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");

/** Inline Markdown for the small subset the changelog format allows. */
export function inlineHtml(text: string): string {
  let html = escapeHtml(text).replace(/(\w)'(\w)/g, "$1\u2019$2");
  html = html.replace(/\[([^\]]+)\]\((https?:\/\/[^)\s]+)\)/g, '<a href="$2">$1</a>');
  html = html.replace(/\*\*(.+?)\*\*/g, "<strong>$1</strong>");
  html = html.replace(/(?<![\w*])\*(?!\s)(.+?)(?<!\s)\*(?![\w*])/g, "<em>$1</em>");
  return html;
}

export function blockHtml(block: ChangelogBlock): string {
  if (block.kind === "p") return `<p>${inlineHtml(block.text)}</p>`;
  return `<ul>${block.items.map((item) => `<li>${inlineHtml(item)}</li>`).join("")}</ul>`;
}

/** The opening block (index 0) and the remaining blocks; the films sit between them. */
export function splitBody(blocks: ChangelogBlock[]): { opening?: ChangelogBlock; rest: ChangelogBlock[] } {
  return { opening: blocks[0], rest: blocks.slice(1) };
}
