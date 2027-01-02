# Releasing Zerux

releasezera, at `~/Projects/Labzera/releasezera`, builds Zerux in virtual machines on a Mac, signs it on the Mac and publishes it. GitHub only keeps the source and the releases.

```sh
releasezera build .              # build the installers of every system, publish nothing
releasezera try . windows-x64    # install and start Zerux on one clean system, to look at it there
releasezera test . linux-x64     # run the tests on one system
```

None of these is needed for a release. They take the last commit, not unfinished edits. The installers land in `dist/release/`, screenshots of the started app in `dist/shots/`.

## Make a release

1. Write `- ` bullets under `## Unreleased` at the top of `CHANGELOG.md`. The app and the release page show them.
2. Run `releasezera version . X.Y.Z`. It sets the version in `Cargo.toml`, which the UI and the server report too, names the section after it and commits.
3. Push `main`.
4. Run `releasezera publish .`, which builds every system and publishes, and keep the Mac awake until it ends.

The tag `vX.Y.Z` is made at the very end, together with the release. If a step fails, nothing is published: fix the cause and run the command again. It goes on with the systems that are not built yet, unless the commit changed.

`release.toml` says what is built, and `scripts/release-prepare.sh` what a build machine needs first. Change them together with the code that needs something new.

## Signing keys

They are on the Mac and enter no machine. Keep a copy elsewhere.

| Key | Where |
|---|---|
| The Apple Development certificate, valid until 2027-11-24. macOS keeps the permissions a user granted only while updates carry the same one | The login keychain |
| The key that signs updates. Without it, installed apps can never be updated again | `~/.config/zerux/updater.key`, its password in the keychain as `net.thezera.zerux.updater-key` |

Without them `releasezera build` and `try` still work: the apps for macOS are then signed for this Mac only.
