# Matilde Beta (Rune)

The Rune-based Matilde app, packaged as **Matilde Beta** (`app.matilde.beta`). It runs beside the shipped Mac app, shares its notes folder and SQLite database, and updates from its own pre-release feed.

## Run and test

```sh
export PATH="$HOME/.cargo/bin:$PATH"
cd apps/rune
cargo test      # unit and headless surface tests; never touches real notes
cargo run       # development build; Sparkle is not loaded outside the app bundle
```

Rust 1.99.1 (`rust-toolchain.toml`); Rune comes from its public git dependency pinned in `Cargo.toml`.

## Windows

What differs between systems is in `src/platform.rs`: folders, file names Windows forbids, shortcut labels and modifiers, room for the window buttons, and words such as Recycle Bin. Shortcuts are written the Mac way in the source and translated when shown. Keep new code free of Mac-only paths and names, and put any new difference there.

`.github/workflows/rune-windows.yml` tests and builds every change on x64 and ARM Windows, opens the app, takes screenshots and uploads `MatildeBeta-windows-arm64` (Parallels on an Apple silicon Mac) and `MatildeBeta-windows-x64` to the run. The exe is unsigned and does not update itself.

## Build the app bundle

```sh
cd apps/rune
bash scripts/build-app.sh
```

Produces `apps/rune/build/Matilde Beta.app` (arm64, release build): `Info.plist` from `Config/release.json` (`scripts/write-info.py`), the Mac app's icon, the Newsreader and Sparkle licences, and `Sparkle.framework` pinned in `Config/release.json`. `scripts/sparkle.sh` reuses `apps/macos/.build/artifacts/sparkle/Sparkle` when present (same version; `SPARKLE_SOURCE` overrides) and otherwise downloads the pinned Sparkle tarball and verifies its SHA-256.

Signing follows the Mac app: ad-hoc by default, or pass `CODE_SIGN_IDENTITY` for a real identity (hardened runtime and timestamp), inside-out over Sparkle's parts, the framework and then the app. Check the result with:

```sh
codesign --verify --deep --strict "build/Matilde Beta.app"
plutil -lint "build/Matilde Beta.app/Contents/Info.plist"
```

Packaging the DMG locally (no notarization):

```sh
bash scripts/package-release.sh      # build/releases/<version>/MatildeBeta.dmg and SHA256SUMS
```

## Anonymous usage

`src/usage.rs`: Home asks once; nothing is counted or sent before a yes, and Settings → General has the switch and the last report. On the first use of each UTC day one small report goes to the sync server's `/v1/usage` (fields in `server/PROTOCOL.md`), with the notes started and finished on the last day Matilde was used before. Reports wait up to 13 days for a connection. Only the packaged app sends, never `cargo run`, tests or pictures. `rune-usage.json` beside the preferences holds what this needs. See [docs/stats.md](../../docs/stats.md).

## Updates

`src/updates.rs` loads `Contents/Frameworks/Sparkle.framework` through the Objective-C runtime (`rune-objc`) only when the executable runs from the `@@.app` bundle, then creates `SPUStandardUpdaterController` the same way as the Mac app's `AppUpdater`: manual checks offered, automatic checks on, automatic installation and profile submission off, and the macOS major version appended to Sparkle's user agent. The feed URL and EdDSA public key live in `Info.plist` (`SUFeedURL`, `SUPublicEDKey`): the feed is `https://matilde.page/beta/appcast.xml` with the same public key as Matilde. That address counts the check and redirects to the signed feed on the rune-beta release; betas up to 0.1.5 ask GitHub directly.

- `updates::available()` returns true only in the bundled app once Sparkle is running.
- `updates::check_now()` starts a user-initiated check; the command palette's **Check for Updates…** action only appears when the updater is available.

Sparkle's relaunch terminates through `NSApp terminate:`, which reaches Rune's `applicationShouldTerminate:` / `applicationWillTerminate:` and therefore each window's `on_quit` hook (`flush_on_exit` in `main.rs`), so pending writing is flushed before an update relaunch.

A packaging self-check verifies the wiring without showing a window:

```sh
MATILDE_UPDATE_SELFTEST=1 "build/Matilde Beta.app/Contents/MacOS/Matilde Beta"
```

It loads Sparkle, starts the updater, prints the feed URL, user agent and `canCheck`, then exits.

## Beta release

Before each beta, raise `version` in `Config/release.json` and add `changelog/<version>.md` here: a short, friendly entry in the format of the repo's `changelog/README.md`. The update dialog shows it, and signing fails without it.

`.github/workflows/rune-beta.yml` is manual only (`workflow_dispatch`). It runs the Rust tests, builds the bundle, imports the Apple certificate when `APPLE_SIGNING_ENABLED` is `true`, packages and notarises the DMG, signs the appcast with `SPARKLE_PRIVATE_KEY`, and publishes a GitHub **pre-release** on the fixed `rune-beta` tag. It never creates a `v*` tag, never becomes "latest", and does not trigger `release.yml`. Every run replaces `MatildeBeta.dmg`, `appcast.xml` and `SHA256SUMS` on that release; the tag keeps pointing at the commit of the first run.

### What notarisation needs from the owner

The same repository variables and secrets as the Matilde release:

- variable `APPLE_SIGNING_ENABLED=true`
- variable `CODE_SIGN_IDENTITY` (for example `Developer ID Application: ...`)
- secrets `APPLE_CERTIFICATE_P12`, `APPLE_CERTIFICATE_PASSWORD`
- secrets `APPLE_ID`, `APPLE_TEAM_ID`, `APPLE_APP_PASSWORD`
- secret `SPARKLE_PRIVATE_KEY` (required for every run to sign the update)

With `APPLE_SIGNING_ENABLED` unset or false, the workflow still builds an ad-hoc signed, non-notarized DMG and says so in the release text.

## What's New

`src/whats_new.rs` embeds `changelog/*.md` at build time (`build.rs`) with the same parsing rules as `Changelog.swift` and shows them in a calm in-app dialog (command palette: **What's New in Matilde**). It never opens by itself.
