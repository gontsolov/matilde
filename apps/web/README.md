# matilde.page

The landing page and privacy page for Matilde. Static [Astro](https://astro.build) site with Tailwind,
served by a small Cloudflare Worker (`matilde-web`) that redirects `www.matilde.page` to the apex and
answers two counted redirects: `/download` (the latest DMG) and `/appcast.xml` (the Mac app's update
feed). Each adds one anonymous count to Workers Analytics Engine for the stats page; see
[docs/stats.md](../../docs/stats.md).
It's separate from the sync server in `server/` (`sync.matilde.page`).

## Working on it

Needs Node.js 22.12 or newer and pnpm (`corepack enable` once installs the version pinned in the
root `package.json`). The repo is a pnpm workspace (`apps/web` and `server`) with one root
`pnpm-lock.yaml`; `pnpm install` anywhere in the repo installs both.

```sh
cd apps/web
pnpm install
pnpm run dev        # http://localhost:4321, live reload
pnpm run check      # astro check + worker types
pnpm test           # the Worker's redirects and counters (vitest)
pnpm run build      # static files in dist/
pnpm run preview    # the built site through the Worker (wrangler dev, http://localhost:8787)
```

- Copy lives in `src/pages/index.astro` and `src/pages/privacy.astro`.
- `/changelog` (`src/pages/changelog.astro`, `src/components/ChangelogEditor.astro`) renders the repo's
  `changelog/*.md` (Mac releases) and `apps/rune/changelog/*.md` (Matilde Beta notes) through two Astro content
  collections (`src/content.config.ts`, helpers in `src/lib/changelog.ts`). Each folder stays the single source
  for its notes. The two lines are mixed newest first by date; on the same day Mac releases come before beta
  notes, and newer versions first within each line. Beta notes carry a small quiet Beta label in the list and on
  the open note. It reuses the editor mock-up: each entry is a note in the sidebar and opens in the editor pane.
  Mac rows are `#vX.Y.Z` links (unchanged) and beta rows are `#beta-X.Y.Z` links; CSS `:target` picks the linked
  entry without JavaScript, or the newest one. Below 1024 px the entries stack. Edit the notes in `changelog/` or
  `apps/rune/changelog/`, not here.
- An entry can carry one or more short films: set `video` to one name or a comma-separated list and
  `video-alt` to one sentence per film, in the same order, separated by `;`. Commit each film's
  `film.mp4` and `poster.png` under `public/videos/<folder>/<name>/`, where `<folder>` is the
  version for a Mac release and `beta-<version>` for a beta note (for example `beta-0.1.4`).
  `ChangelogVideo.astro` plays them square, muted, loop and playsinline with a poster and text
  alternative; the entry's opening paragraph comes first, then the films, then the rest (without
  an opening paragraph, the films follow the first section). Only the film in view plays, and
  under `prefers-reduced-motion` only the poster shows. The house format and renderer are in
  [docs/changelog-videos.md](../../docs/changelog-videos.md) and `apps/rune/scripts/changelog-videos.py`.
- `/r` and `/r/<shareId>` (`src/pages/r.astro`, built as `dist/r.html` and served by the Worker for both paths) are the
  reader for shared notes ("Margin Links", [docs/margin-links.md](../../docs/margin-links.md)). The page decrypts the
  note in the browser with the key in the URL fragment (`src/lib/reader/crypto.ts`), renders it in the paper palette
  (`src/lib/reader/markdown.ts`, `src/lib/reader/page.ts`), and lets a reader leave a margin note that is encrypted
  before it is sent. Never indexed (`noindex`). Its tests are `test/reader.test.ts`.
- Links and contact address are in `src/lib/site.ts`.
- The page shows no version number, so the build doesn't call GitHub; the button links to `/download`,
  which the Worker redirects to the latest release's `Matilde.dmg`. Once the hero button scrolls out of view, a floating copy
  (`src/components/FloatingDownload.astro`) appears at the bottom centre; it hides while the footer is visible.
- Colours are the app's Paper palette, light and dark, in `src/styles/global.css`. The Download
  button is a dark warm gray (`--button`) in light mode and a warm off-white in dark mode.
- Newsreader is self-hosted through Fontsource; small UI text uses the system sans.

### Link previews and AI agents

- **Link previews.** `public/og-image.png` (home) and `public/og-image-privacy.png` (privacy) are 1200×630
  Open Graph / Twitter card images. They're rendered from an HTML template in `scripts/og-image.mjs` with
  Playwright, using only Newsreader and the app icon, so they look the same on any machine. After changing
  the headline or the design: `pnpm exec playwright install chromium` (once), `pnpm run og-image`, and commit
  the PNGs. `src/layouts/Base.astro` sets the canonical URL, `og:*` and `twitter:*` tags; a page passes
  `image` and `imageAlt` to use its own picture.
- **For LLMs and agents.** `public/llms.txt` is a hand-written guide in the [llms.txt](https://llmstxt.org)
  format; keep its facts in step with the pages and `docs/`. After each build, `integrations/markdown.mjs`
  converts each page's `<main>` into `dist/index.md`, `dist/privacy.md` and `dist/changelog.md` (linked from the pages with
  `rel="alternate"`) and writes `dist/llms-full.txt` (llms.txt followed by the pages). Add new pages to its
  `PAGES` list and to `src/pages/sitemap.xml.ts`.
- `public/robots.txt` allows every crawler, AI crawlers included, and points to `/sitemap.xml`. The home page
  carries schema.org `SoftwareApplication` JSON-LD (in `src/pages/index.astro`).

### Using a real screenshot

The page shows an interactive HTML/CSS mock-up of the editor (`src/components/EditorMockup.astro`):
a sidebar with four sample notes (a row of tabs below 1024 px), each with Matilde margin comments
that open into a thread. Replies are scripted and cycle in order; nothing is generated or sent.
The notes, comments and replies live in `src/lib/mockup-notes.ts`. Without JavaScript it's a static
view of "Letter to Anna". The red pen underline under “yours” is `src/components/PenMark.astro`. To use a
real screenshot instead, save it as `public/screenshot.png` (about 2400 px wide, light mode).
`src/components/AppPreview.astro` picks it up automatically on the next build. Delete the file to
go back to the mock-up.

## Hosting

The Worker serves `dist/` as static assets. `wrangler.jsonc` attaches it to two custom domains,
`matilde.page` and `www.matilde.page`; on deploy, Cloudflare creates their DNS records and
certificates itself. Neither name has A/AAAA/CNAME records today, so nothing conflicts. The
existing MX, SPF and DMARC records for email stay as they are.

### Deploying by hand

The first deploy ran from GitHub Actions when the site was merged (2026-11-21): it created the
`matilde-web` Worker and both custom domains. Every merge to `main` that touches `apps/web/`
deploys automatically through `.github/workflows/web.yml`. To deploy from the Mac instead (e.g.
Actions unavailable):

```sh
corepack enable && pnpm install
cd apps/web
pnpm exec wrangler login   # the Cloudflare account that owns matilde.page
pnpm run deploy            # builds and runs wrangler deploy
```

### Check it's live

```sh
curl -I https://matilde.page                       # 200
curl -I https://www.matilde.page                   # 301 to https://matilde.page/
curl -sIL https://matilde.page/privacy | head -1   # 200
curl -sI https://matilde.page/download | grep -i location     # the latest Matilde.dmg
curl -sI https://matilde.page/appcast.xml | grep -i location  # the latest appcast.xml
curl -sI https://github.com/gontsolov/matilde/releases/latest/download/Matilde.dmg | head -1  # 302
```

### GitHub Actions

`.github/workflows/web.yml` uses the repository secrets `CLOUDFLARE_API_TOKEN` and
`CLOUDFLARE_ACCOUNT_ID` (the same ones the sync server uses). The token needs:

- Account › Workers Scripts › Edit
- Zone › Workers Routes › Edit, for matilde.page
- Zone › DNS › Edit, for matilde.page (custom domains create DNS records)

The current token already deploys the `sync.matilde.page` custom domain, so it should have these.

- **Pull requests** build and check the site, then upload a preview version of the Worker
  (`wrangler versions upload`) and comment its URL on the PR. This doesn't change matilde.page.
  It's skipped for forks and Dependabot.
- **Main** builds and runs `wrangler deploy`, then checks that matilde.page answers 200 and www
  redirects. There's no approval step: it's a static page with no user data, and a bad deploy is
  undone with `pnpm exec wrangler rollback`.
