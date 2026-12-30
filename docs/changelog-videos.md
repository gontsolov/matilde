# Changelog videos

Short, quiet films of new Matilde features, one or more per changelog entry. They are made from
the real Matilde Beta window filmed headlessly through Rune, cropped to the writing page, and
finished with Matilde's own palette, one caption and a small wordmark.

## The house format

Every film is exactly the same format, enforced by `apps/rune/scripts/changelog-videos.py` (a
script that does not fit fails the pipeline; size, length, background, font and colour are not
options):

- **Square 1080 × 1080, 60 fps, exactly 8.0 seconds**, H.264 `yuv420p` with `faststart`, silent,
  at most **2 MB** per film.
- **Light only**, in Matilde's light Paper palette (`apps/rune/src/theme.rs`): warm ivory paper
  `#f9f6ef`, olive-gray ink `#3d4038`, muted `#7a7a6e`, restrained brown accent `#7a523b`, links
  `#b05224`, and the seal's red only when the seal is the subject.
- **The writing page only**: a fixed 720-point square crop of the 1240 × 820 window (x 390, y 90),
  shown at 1080 × 1080. No sidebar, toolbar, traffic lights or window frame unless that is the
  feature.
- **A still, generous page**: the page never scrolls during a film; the top margin is at least the
  54 px side margin, the writing never enters the side margin, and the subject sits near the middle
  of the space above the caption (its centre within 18% of that space's centre). The pipeline
  measures the rendered frames and rejects a film that breaks any of these.
- **The same beats**: a still opening beat (about 1 s), the one action (about 5 s), a calm hold,
  and a final 0.4 s soft dissolve back to the opening frame for a quiet loop. Actions start no
  earlier than 0.9 s and finish by 6.2 s.
- **The same text, always visible from the first frame**: one short Newsreader Italic caption at
  y 906 and a very small, quiet "Matilde" wordmark at y 1030. No other text, no version numbers.
  The first frame already reads as a poster.
- A quiet pointer only when the action needs one. Slow, eased motion; no zoom effects or strong
  shadows; no sound, music or logo sting.

Each film is one idea about one feature. It may show the real app closely or an animation built
from the app's own paper, ink and seal rendering, but never behaviour the feature does not have.
Sample writing must read like real writing, never lorem ipsum. Copy is friendly and speaks to the
person.

## Making a film for a new feature

1. Write the script beside the changelog it belongs to:

   - Matilde Beta notes: `apps/rune/changelog/videos/<version>/<name>.video.json`
   - matilde.page releases: `changelog/videos/<version>/<name>.video.json`

2. Build the beta app once, then render:

   ```sh
   export PATH="$HOME/.cargo/bin:$PATH"
   cd apps/rune && cargo build --locked && cd ../..
   python3 apps/rune/scripts/changelog-videos.py --version 0.1.4     # every film of a version
   python3 apps/rune/scripts/changelog-videos.py note-links          # one named film
   python3 apps/rune/scripts/changelog-videos.py --list
   ```

   Needs Linux (headless, no display), ffmpeg with libx264, Python 3 with Pillow and the
   `matilde-rune` binary (`MATILDE_RUNE_BIN` or `--bin` points elsewhere). Raw frames live in a
   temporary folder and are removed. `--stills 1.0,4.5` writes a few PNG stills to
   `/tmp/changelog-videos-stills/` for checking a frame without encoding the whole film.

3. The pipeline writes exactly two files for each film:

   ```
   apps/web/public/videos/<folder>/<name>/film.mp4
   apps/web/public/videos/<folder>/<name>/poster.png
   ```

   `<folder>` is `beta-<version>` for a beta note (`beta-0.1.4`) and the version for a release
   (`0.3.4`), so the two 0.1.x lines never collide. Commit only those two files: never raw frames,
   intermediates or other renders. The pipeline checks the 2 MB budget and fails if the film is
   heavier.

4. Add the film to the entry's front matter:

   ```markdown
   video: finished-seal, note-links
   video-alt: A finished note receives a red seal below its last line; Typing two brackets links the note to The second year and shows how it begins.
   ```

   `video` is one name or a comma-separated list in entry order. `video-alt` has one sentence per
   film in the same order, separated by `;` (a single sentence for one film). Keep semicolons out
   of the sentences. Both fields are optional; the sites' build checks that each film and poster
   exists, and `changelog.py` checks the same shape for the apps' release scripts.

## The script file

A film is a small JSON file. The reference films are
`apps/rune/changelog/videos/0.1.4/finished-seal.video.json` and `note-links.video.json`.

| Key | Meaning |
| --- | --- |
| `title` | Short working name for the film. |
| `description` | One sentence about what happens; kept for notes and review. |
| `caption` | Required. One short line (at most 70 characters, no numbers, no version numbers) shown under the action in Newsreader. |
| `now` | Fixed date (ISO 8601) so the seal's date and relative labels never change the output from one day to the next. |
| `poster_at` | Which second of the film becomes `poster.png` (default 7.0, during the hold). Pick a frame that shows the feature at rest. |
| `scene` | The sample state: `screen` must be `editor`, `active` note index, and `notes` with `title`, `goal`, `body`, optional `folder` and `edited`. Optional `lead` (0 to 6 blank lines above the writing) places a short sample in the house margins; the composition check still enforces the measure. |
| `pointer.start` | Where the quiet pointer begins, in window points. Put it outside the crop to keep it out of the opening beat; omit `pointer` for no pointer. |
| `actions` | Timed actions in window points: `move` (`to`, `dur`), `click` (`hold`), `type` (`text`, `every`, `jitter`), `key` (such as `Enter` or `cmd+k`), `menu` (a menu id such as `file-finish`, which runs the real menu action with no menu on screen) and `pause` (`dur`). Every action has an `at` in seconds. |

Unknown keys, a caption or action that breaks the house format, actions inside the opening beat
or past 6.2 s, timings that overlap typing, and a rendered film whose page moves, whose top or side
margin is too small, or whose subject sits too far from the middle all fail the pipeline before
they are written. Typing is
deterministic but human: `every` is the average gap, `jitter` varies each key by a fixed seeded
fraction, with small breaths after punctuation. Pointer movement eases with a smooth curve.

## Where the films show up

`matilde.page/changelog` reads both `changelog/*.md` (Mac releases) and
`apps/rune/changelog/*.md` (Matilde Beta notes), newest first by date. On the same day Mac
releases come before beta notes, and newer versions first within each line. Beta notes carry a
small, quiet **Beta** label in the list and on the open note. Mac anchors stay `#v0.3.6`; beta
anchors are `#beta-0.1.4`.

An entry's opening paragraph comes first, then its films one below the other in entry order, then
the rest of the text. An entry without an opening paragraph puts the films after its first
section. They autoplay muted, loop and play inline with a poster and their `video-alt` sentence,
but only the one in view plays; with `prefers-reduced-motion` only the poster shows. Beta notes
stay out of the Mac and iPhone apps' What's New, Sparkle's update dialog and the GitHub release
notes, which read `changelog/` only.

## Why the real app

The window is Matilde Beta itself (`--scene film`, `--script`), so text shaping, spacing, hover
cards, the seal press and its pen line are the real ones. The finished-seal film lets the seal
land below the last line and stay there; the final dissolve returns the page to its opening state,
so the loop never cuts from a seal to a bare page. The `film` scene and the fixed clock
(`apps/rune/src/film.rs`) exist only for headless tooling: normal launches never read the film
script and behave exactly as before.
