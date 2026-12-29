# Releasing Zerux

GitHub Actions builds the Windows and Linux installers. Your Mac runs the tests, builds the macOS apps, signs everything and publishes. One command does both.

## Make a release

1. Raise the version in `Cargo.toml` and `ui/apps/web/package.json`, then run `cargo update -w --offline`.
2. Add `## X.Y.Z` with `- ` bullets at the top of `CHANGELOG.md`. The app and the release page show these bullets.
3. Commit as `chore(release): X.Y.Z` and push `main`.
4. Run `scripts/release.sh publish`, and keep the Mac awake until it ends.

The tag `vX.Y.Z` is made at the very end, together with the release. If a step fails, nothing is published: fix the cause and run the command again. It uses the GitHub run of the same commit when that one is still going or passed. Did only a GitHub job fail for no reason of ours? Use "Re-run failed jobs" there first.

`scripts/release.sh try` does all of it except publishing. `scripts/release.sh local` builds only the macOS apps, from the files as they are, into `dist/release/`.

## What happens where

| Where | Does |
|---|---|
| GitHub, `prepare` | Checks the version and the changelog, builds the UI for all systems |
| GitHub, `build (windows)`, `build (linux)` | Builds the installers, installs them and starts the app |
| Mac | Runs the tests, compiles for Apple Silicon and Intel, signs, publishes |

The Mac works in `target/release-tree`, a clean checkout of the pushed commit, so unfinished edits and your `.build.env` do not get into a release. What it compiled stays in `target/release-build` for the next time; both can be deleted.

This is the only workflow. Pushing code starts nothing.

| File | Holds |
|---|---|
| `scripts/release.sh` | The steps on the Mac |
| `.github/workflows/release.yml` | The jobs on GitHub |
| `scripts/smoke-installed.sh` | Installing and starting the app on Windows and Linux |

## Signing keys

They are on the Mac and GitHub does not need them. Keep a copy elsewhere.

| Key | Where |
|---|---|
| The Apple Development certificate, valid until 2027-11-24 | The login keychain |
| The key that signs updates. Without it, installed apps can never be updated again | `~/.config/zerux/updater.key`, its password in the keychain as `net.thezera.zerux.updater-key` |

## Without GitHub

The Windows installer can be built on a PC with Rust and the Visual Studio build tools: copy a built `ui/apps/web/dist` there, run `cargo tauri build --features custom-protocol` in `app/`, and put `target/release/bundle/nsis/*-setup.exe` into `dist/desktop/` on the Mac as `Zerux-windows-x64-setup.exe`. `scripts/release.sh package` signs what is in `dist/desktop/`.
