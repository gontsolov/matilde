// A changelog film lives in public/videos/<folder>/<name>/ as film.mp4 and poster.png.
// A release entry names films with `video` (one name or a comma-separated list) and describes
// each in order with `video-alt` (separated by `;`).
export const VIDEO_NAME = /^[a-z0-9]+(?:-[a-z0-9]+)*$/;

/** The names in a `video` front-matter value: "finished-seal" or "finished-seal, note-links". */
export function videoNames(value: string | undefined): string[] {
  return (value ?? "")
    .split(",")
    .map((name) => name.trim())
    .filter(Boolean);
}

/** The descriptions in a `video-alt` value, in the same order as `videoNames`. */
export function videoAlts(value: string | undefined): string[] {
  return (value ?? "")
    .split(";")
    .map((alt) => alt.trim())
    .filter(Boolean);
}

export interface VideoAssets {
  /** Public path prefix, without a trailing slash. */
  base: string;
  film: string;
  poster: string;
}

/** The two public files of one film, in the order the build checks they exist. */
export function videoFiles(folder: string, name: string): string[] {
  return ["film.mp4", "poster.png"].map((file) => `videos/${folder}/${name}/${file}`);
}

export function videoAssets(folder: string, name: string): VideoAssets {
  const base = `/videos/${folder}/${name}`;
  return { base, film: `${base}/film.mp4`, poster: `${base}/poster.png` };
}
