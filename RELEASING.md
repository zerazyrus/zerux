# Releasing Zerux

releasezera, at `~/Projects/Labzera/releasezera`, tests, builds and tries Zerux in virtual machines on a Mac, signs it on the Mac and publishes it. GitHub only keeps the source and the releases.

```sh
releasezera try .                # test, build and try the installers on every system, publish nothing
releasezera try . linux-x64      # the same for one target of release.toml
```

It takes the last commit, not unfinished edits. The installers land in `dist/release/`, screenshots of the started app in `dist/shots/`.

## Make a release

1. Write `- ` bullets under `## Unreleased` at the top of `CHANGELOG.md`. The app and the release page show them.
2. Run `releasezera version . X.Y.Z`. It sets the version in `Cargo.toml`, which the UI and the server report too, names the section after it and commits.
3. Push `main`.
4. Run `releasezera publish .`, and keep the Mac awake until it ends.

The tag `vX.Y.Z` is made at the very end, together with the release. If a step fails, nothing is published: fix the cause and run the command again.

`release.toml` says what is built, and `scripts/release-prepare.sh` what a build machine needs first. Change them together with the code that needs something new.

## Signing keys

They are on the Mac and enter no machine. Keep a copy elsewhere.

| Key | Where |
|---|---|
| The Apple Development certificate, valid until 2027-11-24. macOS keeps the permissions a user granted only while updates carry the same one | The login keychain |
| The key that signs updates. Without it, installed apps can never be updated again | `~/.config/zerux/updater.key`, its password in the keychain as `net.thezera.zerux.updater-key` |

Without them `releasezera try` still works: the apps for macOS are then signed for this trial only.
