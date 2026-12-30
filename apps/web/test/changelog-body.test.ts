import { describe, expect, it } from "vitest";
import { blockHtml, inlineHtml, parseChangelogBody, splitBody } from "../src/lib/changelog-body";

const SAMPLE = `A little ceremony for the moment a piece is done, and a way for your notes to point to each other.

- Finished something? Choose **Mark as Finished** and a red seal is pressed below your last line.
- Type **[[** to **link to another note**, or start a new one without leaving the page.
- Links have a warm terracotta color, so they're easy to spot in light and dark.`;

describe("changelog body blocks", () => {
  it("reads the opening paragraph, then the bullet list", () => {
    const blocks = parseChangelogBody(SAMPLE);
    expect(blocks.map((b) => b.kind)).toEqual(["p", "ul"]);
    expect(blocks[0]).toEqual({
      kind: "p",
      text: "A little ceremony for the moment a piece is done, and a way for your notes to point to each other.",
    });
    expect(blocks[1].kind === "ul" && blocks[1].items.length).toBe(3);
  });

  it("keeps the opening paragraph before the films and the rest after them", () => {
    const { opening, rest } = splitBody(parseChangelogBody(SAMPLE));
    expect(opening?.kind).toBe("p");
    expect(rest.map((b) => b.kind)).toEqual(["ul"]);
  });

  it("puts the films after the first section when there is no opening paragraph", () => {
    const { opening, rest } = splitBody(parseChangelogBody("- One thing.\n- Another thing.\n\nA closing paragraph."));
    expect(opening?.kind).toBe("ul");
    expect(rest.map((b) => b.kind)).toEqual(["p"]);
  });

  it("renders the small inline markdown the format allows, escaped", () => {
    expect(inlineHtml("Choose **Mark as Finished** and **[[** to link.")).toBe(
      "Choose <strong>Mark as Finished</strong> and <strong>[[</strong> to link.",
    );
    expect(inlineHtml("See [matilde.page](https://matilde.page) and it's fine.")).toBe(
      'See <a href="https://matilde.page">matilde.page</a> and it\u2019s fine.',
    );
    expect(inlineHtml("<b>not raw</b>")).toBe("&lt;b&gt;not raw&lt;/b&gt;");
    expect(blockHtml({ kind: "ul", items: ["One", "Two"] })).toBe("<ul><li>One</li><li>Two</li></ul>");
  });
});
