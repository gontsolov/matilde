// Two changelog sources, read at build time:
//  - releases: the shared Matilde changelog (changelog/ at the repo root) for the Mac and iPhone apps
//    and matilde.page/changelog
//  - beta: the Matilde Beta notes (apps/rune/changelog/), shown on matilde.page/changelog with a
//    small Beta label and never bundled into the Mac or iPhone apps.
// See apps/web/README.md and docs/changelog-videos.md for the fields.
import { defineCollection } from "astro:content";
import { glob } from "astro/loaders";
import { z } from "astro/zod";
import { VIDEO_NAME, videoAlts, videoNames } from "./lib/changelog-video";

const releaseSchema = z
  .object({
    version: z.string().regex(/^\d+\.\d+\.\d+$/),
    /** Earlier releases folded into this entry, e.g. "0.1.0 to 0.1.3". */
    covers: z.string().optional(),
    date: z.coerce.date(),
    title: z.string(),
    /** Matilde's one-liner for the margin card. */
    matilde: z.string().optional(),
    /** One film name or a comma-separated list, each in public/videos/<folder>/<name>/. */
    video: z.string().optional(),
    /** One sentence per film, in the same order, separated by `;`. Required with video. */
    "video-alt": z.string().optional(),
  })
  .superRefine((release, ctx) => {
    const names = videoNames(release.video);
    const alts = videoAlts(release["video-alt"]);
    if (release.video && !names.length) {
      ctx.addIssue({ code: "custom", path: ["video"], message: "video names its folder, like finished-seal" });
    }
    for (const name of names) {
      if (!VIDEO_NAME.test(name)) {
        ctx.addIssue({ code: "custom", path: ["video"], message: `${name} is not a video folder name, like finished-seal` });
      }
    }
    if (names.length && alts.length !== names.length) {
      ctx.addIssue({
        code: "custom",
        path: ["video-alt"],
        message: `video-alt needs one sentence per video, separated by ; (${names.length} video, ${alts.length} alt)`,
      });
    }
    if (!names.length && release["video-alt"]) {
      ctx.addIssue({ code: "custom", path: ["video"], message: "video-alt needs a video" });
    }
  });

const releases = defineCollection({
  loader: glob({
    pattern: "[0-9]*.md",
    base: "../../changelog",
    generateId: ({ entry }) => entry.replace(/\.md$/, ""),
  }),
  schema: releaseSchema,
});

const beta = defineCollection({
  loader: glob({
    pattern: "[0-9]*.md",
    base: "../../apps/rune/changelog",
    generateId: ({ entry }) => `beta-${entry.replace(/\.md$/, "")}`,
  }),
  schema: releaseSchema,
});

export const collections = { releases, beta };
