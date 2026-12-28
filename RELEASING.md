# Releasing Zerux

Everything is built, signed and published by GitHub Actions. The last section tells how to do it on your own computers instead.

## Make a release

1. Raise the version in `Cargo.toml` and `ui/apps/web/package.json`, then run `cargo update -w --offline`.
2. Add `## X.Y.Z` with `- ` bullets at the top of `CHANGELOG.md`. The app and the release page show these bullets.
3. Commit as `chore(release): X.Y.Z` and push `main`.
4. Open Actions > release > **Run workflow**, or run `gh workflow run release.yml`.

The tag `vX.Y.Z` is made at the very end, together with the release. If a step fails, nothing is published: use "Re-run failed jobs", or fix the cause, push and run the workflow again.

GitHub sometimes has no free Mac and cancels a job after 15 minutes of waiting. "Re-run failed jobs" is the fix; finished jobs are kept.

To only try the build, untick "Publish", or run `gh workflow run release.yml -f publish=false`. The files are then in the run's artifact `release`.

## What the workflow does

| Job | Does |
|---|---|
| `prepare` | Checks the version and the changelog, builds the UI |
| `build (macos)` | Compiles the programs for Apple Silicon and Intel |
| `build (windows)`, `build (linux)` | Builds the installers, installs them and starts the app |
| `test (windows)`, `test (linux)` | Runs the server's tests |
| `publish` | Only when all of the above passed: signs everything, publishes the release |

This is the only workflow, and it runs only when you start it. Pushing code starts nothing.

| File | Holds |
|---|---|
| `.github/workflows/release.yml` | The order of the jobs |
| `scripts/release.sh` | The steps: version, release notes, compile, package and sign |
| `scripts/smoke-installed.sh` | Installing and starting the app on Windows and Linux |

## Signing keys

They are secrets of the GitHub environment `release`, which only `main` can read. GitHub never shows a secret again, so keep the originals.

| Secret | Is |
|---|---|
| `MACOS_CERTIFICATE`, `MACOS_CERTIFICATE_PASSWORD` | The Apple Development certificate as a .p12 in base64, valid until 2027-11-24 |
| `UPDATER_KEY`, `UPDATER_KEY_PASSWORD` | The key that signs updates. Without it, installed apps can never be updated again |

## Build on your Mac

`scripts/release.sh local` builds and signs both macOS apps into `dist/release/`. It needs the certificate and the updater key on that Mac, and publishes nothing.

When GitHub has no free Mac for `publish`, finish the release there, in a clean worktree of the released commit, so that your `.build.env` does not get into it:

1. Download the run's artifacts. Put `ui` into `ui/apps/web/dist`, and the files of `build-windows` and `build-linux` into `dist/desktop/`. Unpack `macos-programs.tgz` of `build-macos` at the root, or run `scripts/release.sh compile`.
2. Run `scripts/release.sh package`, then `scripts/release.sh notes > dist/notes.md`.
3. Cancel the run, then run `gh release create vX.Y.Z dist/release/* --target <commit> --title "Zerux X.Y.Z" --notes-file dist/notes.md --latest`.

The Windows installer can be built on a PC with Rust and the Visual Studio build tools: copy the built `ui/apps/web/dist` there, run `cargo tauri build --features custom-protocol` in `app/`, and put `target/release/bundle/nsis/*-setup.exe` into `dist/desktop/` as `Zerux-windows-x64-setup.exe`. `gh release create --target` needs the full commit hash.
