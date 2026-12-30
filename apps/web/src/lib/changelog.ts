// The changelog page reads the Mac releases (changelog/*.md) and the Matilde Beta notes
// (apps/rune/changelog/*.md), newest first by date. The homepage continues to use `releases()`,
// which is the Mac app's shared changelog only.
import { getCollection, type CollectionEntry } from "astro:content";
import { compareChangelog, compareVersions, anchorFor, videoFolderFor } from "./changelog-order";
import { videoAlts, videoNames } from "./changelog-video";

export type Release = CollectionEntry<"releases">;
export type BetaRelease = CollectionEntry<"beta">;
export type ChangelogEntry = Release | BetaRelease;

export const isBeta = (release: ChangelogEntry): release is BetaRelease => release.collection === "beta";

export async function releases(): Promise<Release[]> {
  const all = await getCollection("releases");
  for (const release of all) {
    if (release.id !== release.data.version) {
      throw new Error(`changelog/${release.id}.md says version ${release.data.version}; the file name must match`);
    }
  }
  return all.sort((a, b) => compareVersions(b.data.version, a.data.version));
}

export async function betaReleases(): Promise<BetaRelease[]> {
  const all = await getCollection("beta");
  for (const release of all) {
    if (release.id !== `beta-${release.data.version}`) {
      throw new Error(`apps/rune/changelog/${release.id}.md must say version ${release.id.replace(/^beta-/, "")}`);
    }
  }
  return all.sort((a, b) => compareVersions(b.data.version, a.data.version));
}

/** Both lines mixed by date for matilde.page/changelog: newest first, Mac releases before beta on the same day. */
export async function changelogEntries(): Promise<ChangelogEntry[]> {
  const [mac, beta] = await Promise.all([releases(), betaReleases()]);
  return [...mac, ...beta].sort((a, b) =>
    compareChangelog(
      { kind: isBeta(a) ? "beta" : "release", version: a.data.version, date: a.data.date, anchor: anchor(a) },
      { kind: isBeta(b) ? "beta" : "release", version: b.data.version, date: b.data.date, anchor: anchor(b) },
    ),
  );
}

/** "0.3.3", or "0.1.0 to 0.1.3" for an entry that covers several small releases. */
export const versionLabel = (release: ChangelogEntry) => release.data.covers ?? release.data.version;

/** The anchor of an entry on /changelog: "v0.3.3" for a Mac release, "beta-0.1.4" for a beta note. */
export const anchor = (release: ChangelogEntry) =>
  anchorFor(isBeta(release) ? "beta" : "release", release.data.version);

/** Where this entry's films live under public/videos: "0.3.3" or "beta-0.1.4". */
export const videoFolder = (release: ChangelogEntry) =>
  videoFolderFor(isBeta(release) ? "beta" : "release", release.data.version);

/** The films of an entry, in entry order, each with its own sentence. */
export function entryVideos(release: ChangelogEntry): { name: string; alt: string }[] {
  const names = videoNames(release.data.video);
  const alts = videoAlts(release.data["video-alt"]);
  return names.map((name, index) => ({ name, alt: alts[index] ?? "" }));
}

const format = (options: Intl.DateTimeFormatOptions) => new Intl.DateTimeFormat("en-GB", { ...options, timeZone: "UTC" });
export const longDate = (date: Date) => format({ day: "numeric", month: "long", year: "numeric" }).format(date);
export const shortDate = (date: Date) => format({ day: "numeric", month: "short", year: "numeric" }).format(date);
