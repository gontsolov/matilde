// Pure ordering and naming shared by the changelog page and its tests. Mac releases keep their
// existing #v0.3.6 anchors; Matilde Beta notes get beta-0.1.4 so the two 0.1.x lines never collide.
export type ChangelogKind = "release" | "beta";

export interface ChangelogKey {
  kind: ChangelogKind;
  version: string;
  date: Date;
  /** Tie-breaker if two entries ever share a date and version across lines. */
  anchor: string;
}

const parts = (version: string) => version.split(".").map(Number);

export function compareVersions(a: string, b: string): number {
  const [x, y] = [parts(a), parts(b)];
  for (let i = 0; i < 3; i++) if ((x[i] ?? 0) !== (y[i] ?? 0)) return (x[i] ?? 0) - (y[i] ?? 0);
  return 0;
}

/** Newest first. On the same day, full releases come before beta notes, and newer versions first. */
export function compareChangelog(a: ChangelogKey, b: ChangelogKey): number {
  const byDate = b.date.getTime() - a.date.getTime();
  if (byDate) return byDate;
  const byKind = Number(a.kind === "beta") - Number(b.kind === "beta");
  if (byKind) return byKind;
  const byVersion = compareVersions(b.version, a.version);
  if (byVersion) return byVersion;
  return a.anchor.localeCompare(b.anchor);
}

/** "v0.3.6" for a Mac release (unchanged), "beta-0.1.4" for a Matilde Beta note. */
export function anchorFor(kind: ChangelogKind, version: string): string {
  return kind === "beta" ? `beta-${version}` : `v${version}`;
}

/** The folder under public/videos for an entry: "0.3.6" or "beta-0.1.4". */
export function videoFolderFor(kind: ChangelogKind, version: string): string {
  return kind === "beta" ? `beta-${version}` : version;
}

/** Which entry a hash (or no hash) selects: the linked anchor if it exists, otherwise the newest. */
export function pickRelease(hash: string, anchors: string[]): string {
  return anchors.includes(hash) ? hash : (anchors[0] ?? "");
}

/** The CSS that selects the sidebar row and page of a linked release without JavaScript. */
export function noScriptStyles(anchors: string[]): string {
  return anchors
    .map((id) => {
      const scope = `[data-changelog]:not([data-live]):has([id="${id}"]:target)`;
      return `${scope} .cl-row[aria-current="true"]{background:transparent}${scope} .cl-row[aria-current="true"] .cl-row-title{font-weight:500}${scope} [data-release-link="${id}"]{background:color-mix(in srgb,var(--ink) 7.5%,transparent)}${scope} [data-release-link="${id}"] .cl-row-title{font-weight:600}`;
    })
    .join("");
}
