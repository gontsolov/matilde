import { describe, expect, it } from "vitest";
import { anchorFor, compareChangelog, noScriptStyles, pickRelease, videoFolderFor } from "../src/lib/changelog-order";
import { VIDEO_NAME, videoAlts, videoAssets, videoFiles, videoNames } from "../src/lib/changelog-video";

describe("changelog films", () => {
  it("points at the film and poster in the entry's folder", () => {
    expect(videoAssets("beta-0.1.4", "finished-seal")).toEqual({
      base: "/videos/beta-0.1.4/finished-seal",
      film: "/videos/beta-0.1.4/finished-seal/film.mp4",
      poster: "/videos/beta-0.1.4/finished-seal/poster.png",
    });
  });

  it("checks the film and poster the renderer writes", () => {
    expect(videoFiles("0.3.4", "note-links")).toEqual(["videos/0.3.4/note-links/film.mp4", "videos/0.3.4/note-links/poster.png"]);
    expect(videoFiles("beta-0.1.4", "note-links")).toEqual([
      "videos/beta-0.1.4/note-links/film.mp4",
      "videos/beta-0.1.4/note-links/poster.png",
    ]);
  });

  it("reads a comma-separated video list and a matching alt list", () => {
    expect(videoNames("finished-seal")).toEqual(["finished-seal"]);
    expect(videoNames("finished-seal, note-links")).toEqual(["finished-seal", "note-links"]);
    expect(videoAlts("A seal is pressed. ; Type [[ to link a note.")).toEqual(["A seal is pressed.", "Type [[ to link a note."]);
    expect(videoNames(undefined)).toEqual([]);
  });

  it("names are short lowercase folder names", () => {
    expect(VIDEO_NAME.test("finished-seal")).toBe(true);
    expect(VIDEO_NAME.test("note-links")).toBe(true);
    for (const bad of ["Finished", "finished_seal", "-seal", "seal-", "seal/video"]) expect(VIDEO_NAME.test(bad)).toBe(false);
  });
});

describe("changelog entries and anchors", () => {
  it("keeps Mac anchors and separates beta ids and video folders", () => {
    expect(anchorFor("release", "0.3.6")).toBe("v0.3.6");
    expect(anchorFor("beta", "0.1.4")).toBe("beta-0.1.4");
    expect(videoFolderFor("release", "0.3.6")).toBe("0.3.6");
    expect(videoFolderFor("beta", "0.1.4")).toBe("beta-0.1.4");
  });

  const entry = (kind: "release" | "beta", version: string, day: string) => ({
    kind,
    version,
    date: new Date(`${day}T00:00:00Z`),
    anchor: anchorFor(kind, version),
  });

  it("mixes both lines by date, newest first", () => {
    const order = [
      entry("release", "0.3.6", "2026-12-29"),
      entry("beta", "0.1.4", "2026-12-30"),
      entry("beta", "0.1.3", "2026-12-29"),
      entry("release", "0.3.5", "2026-12-29"),
    ].sort(compareChangelog);
    expect(order.map((item) => item.anchor)).toEqual(["beta-0.1.4", "v0.3.6", "v0.3.5", "beta-0.1.3"]);
  });

  it("orders the same day stably: Mac releases first, then beta, newer versions first", () => {
    const order = [
      entry("beta", "0.1.4", "2026-12-30"),
      entry("release", "0.1.4", "2026-12-30"),
      entry("beta", "0.1.5", "2026-12-30"),
      entry("release", "0.3.6", "2026-12-30"),
    ].sort(compareChangelog);
    expect(order.map((item) => item.anchor)).toEqual(["v0.3.6", "v0.1.4", "beta-0.1.5", "beta-0.1.4"]);
  });
});

describe("changelog selection, direct links and the no-JavaScript view", () => {
  const anchors = ["beta-0.1.4", "v0.3.6", "v0.3.5", "beta-0.1.3"];

  it("selects a linked Mac or beta entry, and the newest one without a hash", () => {
    expect(pickRelease("v0.3.6", anchors)).toBe("v0.3.6");
    expect(pickRelease("beta-0.1.4", anchors)).toBe("beta-0.1.4");
    expect(pickRelease("beta-0.1.3", anchors)).toBe("beta-0.1.3");
    expect(pickRelease("", anchors)).toBe("beta-0.1.4");
    expect(pickRelease("missing", anchors)).toBe("beta-0.1.4");
  });

  it("generates :target rules for every Mac and beta anchor, keeping Mac v-links intact", () => {
    const css = noScriptStyles(anchors);
    for (const id of anchors) {
      expect(css).toContain(`[id="${id}"]:target`);
      expect(css).toContain(`[data-release-link="${id}"]`);
    }
    expect(css).toContain('[id="v0.3.6"]:target');
    expect(css).toContain('[id="beta-0.1.4"]:target');
  });
});
