#!/bin/bash
# The steps of a release that are more than one command. RELEASING.md tells how they fit together.
#
#   scripts/release.sh version   check that the version is consistent and print it
#   scripts/release.sh notes     print the text of the GitHub release
#   scripts/release.sh compile   compile the macOS programs, unsigned
#   scripts/release.sh package   bundle and sign the macOS apps, sign the Windows and Linux updates
#                                in dist/desktop/ if there are any, and write latest.json
#   scripts/release.sh local     build the UI, compile and package the macOS apps on this Mac
#   scripts/release.sh publish   release the pushed commit: test, build and sign on this Mac, with the
#                                Windows and Linux installers of a GitHub run
#   scripts/release.sh try       the same without publishing
#
# Signing keys: UPDATER_KEY and UPDATER_KEY_PASSWORD, else ~/.config/zerux/updater.key with its
# password in the keychain (service net.thezera.zerux.updater-key); the certificate is in the keychain.
#
# .build.env, if there is one, sets ZERUX_CONNECT_URL: the account server the app offers at once.
set -euo pipefail
cd "$(dirname "$0")/.."
[ ! -f .build.env ] || . ./.build.env
export ZERUX_CONNECT_URL=${ZERUX_CONNECT_URL:-}

REPO=zerazyrus/zerux
# macOS keeps the permissions a user granted only while updates carry the same identity.
IDENTITY="Apple Development: zerazyrus@gmail.com (BNNTWJD6GP)"
KEY_FILE="$HOME/.config/zerux/updater.key"
KEY_SERVICE=net.thezera.zerux.updater-key
OUT=dist/release
DESKTOP=dist/desktop
ARCHES="aarch64 x86_64"
TAURI=${TAURI_CLI:-cargo tauri}

die() { echo "release: $*" >&2; exit 1; }
step() { printf '\n== %s\n' "$*"; }

v=$(sed -n '/^\[workspace.package\]/,/^\[/{s/^version *= *"\(.*\)"/\1/p;}' Cargo.toml)
[[ "$v" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "workspace version '$v' is not X.Y.Z"
ui_v=$(jq -r .version ui/apps/web/package.json)
[ "$ui_v" = "$v" ] || die "ui/apps/web/package.json is $ui_v, Cargo.toml is $v"
changes=$(awk -v h="## $v" '$0 == h {on=1; next} /^## / {on=0} on && /^- /' CHANGELOG.md)
[ -n "$changes" ] || die "CHANGELOG.md has no '- ' bullets under '## $v'"
base="https://github.com/$REPO/releases/download/v$v"

notes() {
  cat <<EOF
## What's new

$changes

## Download

| System | File |
|---|---|
| macOS 13.3 or later, Apple Silicon | [Zerux-macos-arm64.dmg]($base/Zerux-macos-arm64.dmg) |
| macOS 13.3 or later, Intel | [Zerux-macos-x64.dmg]($base/Zerux-macos-x64.dmg) |
| Windows 10 or 11, x64 | [Zerux-windows-x64-setup.exe]($base/Zerux-windows-x64-setup.exe) |
| Linux x64, updates itself | [Zerux-linux-x64.AppImage]($base/Zerux-linux-x64.AppImage) |
| Debian or Ubuntu x64 | [Zerux-linux-x64.deb]($base/Zerux-linux-x64.deb) |

Already installed? Update from inside the app. The other files below are what it downloads.

## First launch

- **macOS**: the app is not notarized by Apple. Drag it to Applications, open it once, then choose System Settings > Privacy & Security > Open Anyway.
- **Windows**: the installer is not signed. In the SmartScreen window choose More info > Run anyway.
EOF
}

compile() {
  for arch in $ARCHES; do
    step "compile macOS $arch"
    # The app cannot be signed around an unsigned `zerux-cli`, and only arm64 links come signed.
    (cd app && CARGO_TARGET_X86_64_APPLE_DARWIN_RUSTFLAGS="-C link-arg=-Wl,-adhoc_codesign" \
      $TAURI build --no-bundle --target "$arch-apple-darwin" --features custom-protocol)
  done
}

with_updater_key() {
  TAURI_SIGNING_PRIVATE_KEY="$updater_key" TAURI_SIGNING_PRIVATE_KEY_PASSWORD="$key_password" "$@"
}

platforms='{}'
# An update of system $1 (as the updater names it) is $OUT/$2, whose signature is in file $3.
offer() {
  platforms=$(jq --arg system "$1" --arg url "$base/$2" --rawfile sig "$3" '.[$system] = {signature: $sig, url: $url}' <<<"$platforms")
}

package() {
  updater_key=${UPDATER_KEY:-$(cat "$KEY_FILE")} || die "missing updater key $KEY_FILE"
  key_password=${UPDATER_KEY_PASSWORD:-$(security find-generic-password -s "$KEY_SERVICE" -w 2>/dev/null)} ||
    die "no keychain item '$KEY_SERVICE' (updater key password)"
  security find-identity -v -p codesigning | grep -qF "\"$IDENTITY\"" || die "signing identity not in keychain: $IDENTITY"
  rm -rf "$OUT" && mkdir -p "$OUT"

  for arch in $ARCHES; do
    step "bundle and sign macOS $arch"
    # CI=true: lay out the dmg without driving Finder.
    (cd app && CI=true with_updater_key $TAURI bundle --target "$arch-apple-darwin" --config tauri.release.conf.json --features custom-protocol)
    bundle="${CARGO_TARGET_DIR:-target}/$arch-apple-darwin/release/bundle"
    app="$bundle/macos/Zerux.app"
    case $arch in aarch64) short=arm64 dmg="$bundle/dmg/Zerux_${v}_aarch64.dmg" ;; *) short=x64 dmg="$bundle/dmg/Zerux_${v}_x64.dmg" ;; esac
    tarball="$bundle/macos/Zerux.app.tar.gz"
    for f in "$app" "$dmg" "$tarball" "$tarball.sig"; do [ -e "$f" ] || die "missing build output $f"; done
    authority=$(codesign -dv --verbose=2 "$app" 2>&1 | sed -n 's/^Authority=//p' | head -1)
    [ "$authority" = "$IDENTITY" ] || die "app signed by '$authority', expected '$IDENTITY'"
    codesign --verify --deep --strict "$app" || die "codesign --verify failed"
    [ "$(lipo -archs "$app/Contents/MacOS/zerux")" = "${short/x64/x86_64}" ] || die "$app is not built for $arch"
    [ "$(lipo -archs "$app/Contents/MacOS/zerux-apple-speech")" = "${short/x64/x86_64}" ] || die "Apple's dictation is missing from the bundle"
    codesign -d --entitlements - "$app" 2>/dev/null | grep -q com.apple.security.device.audio-input || die "the app may not use the microphone"
    [ -f "$app/Contents/Resources/ui/index.html" ] || die "the UI is missing from the bundle"
    jq -e '[.entries[] | select(.name == "T3 Tools Inc." or .name == "tauri")] | length == 2' \
      "$app/Contents/Resources/ui/third-party-licenses.json" >/dev/null || die "license notices are missing from the bundle"
    app_version=$(/usr/libexec/PlistBuddy -c 'Print CFBundleShortVersionString' "$app/Contents/Info.plist")
    [ "$app_version" = "$v" ] || die "Info.plist version $app_version, expected $v"
    cp "$dmg" "$OUT/Zerux-macos-$short.dmg"
    cp "$tarball" "$OUT/Zerux-macos-$short.app.tar.gz"
    offer "darwin-$arch" "Zerux-macos-$short.app.tar.gz" "$tarball.sig"
  done

  if [ -d "$DESKTOP" ]; then
    step "sign the Windows and Linux updates"
    cp "$DESKTOP"/* "$OUT/"
    for pair in windows-x86_64:Zerux-windows-x64-setup.exe linux-x86_64:Zerux-linux-x64.AppImage; do
      file=${pair#*:}
      [ -f "$OUT/$file" ] || die "missing $DESKTOP/$file"
      # The version goes into the signature: the app refuses an update signed for another one.
      with_updater_key $TAURI signer sign --app-version "$v" "$OUT/$file" >/dev/null
      offer "${pair%%:*}" "$file" "$OUT/$file.sig"
      rm "$OUT/$file.sig"
    done
  fi

  jq -n --arg v "$v" --arg notes "$changes" --arg date "$(date -u +%Y-%m-%dT%H:%M:%SZ)" --argjson platforms "$platforms" \
    '{version: $v, notes: $notes, pub_date: $date, platforms: $platforms}' >"$OUT/latest.json"
  step "Zerux $v"
  (cd "$OUT" && ls -l | awk 'NR > 1 {printf "  %-36s %6.1f MB\n", $9, $5 / 1048576}')
}

# Prints the GitHub run that builds this commit; starts one unless there is a good one already.
github_run() {
  local found
  found=$(gh run list -R $REPO --workflow release.yml --commit "$commit" --json databaseId,status,conclusion \
    --jq 'map(select(.status != "completed" or .conclusion == "success"))[0].databaseId // empty')
  if [ -z "$found" ]; then
    found=$(gh workflow run release.yml -R $REPO --ref main | grep -oE '[0-9]+$') || die "the GitHub run did not start"
    [ "$(gh run view "$found" -R $REPO --json headSha --jq .headSha)" = "$commit" ] || die "main moved, run $found builds another commit"
  fi
  echo "$found"
}

# Waits for artifact $1 of the GitHub run and puts its files into directory $2. A download the network
# cut off goes on where it stopped, which `gh run download` cannot.
fetch() {
  local api=https://api.github.com/repos/$REPO/actions found ended cuts=0
  rm -rf "$2" "$2.zip"
  mkdir -p "$2"
  while :; do
    ended=$(gh run view "$run" -R $REPO --json status --jq .status 2>/dev/null || true)
    if found=$(gh api "$api/runs/$run/artifacts?name=$1" --jq '[.artifacts[].id] | max // "none"' 2>/dev/null); then
      if [ "$found" != none ]; then
        curl -sSfL -C - --connect-timeout 20 --speed-limit 1000 --speed-time 20 -o "$2.zip" \
          -H @<(echo "Authorization: Bearer $(gh auth token)") "$api/artifacts/$found/zip" && break
        cuts=$((cuts + 1))
        [ $cuts -lt 30 ] || die "$1 did not download"
      elif [ "$ended" = completed ]; then
        die "run $run has no '$1': https://github.com/$REPO/actions/runs/$run"
      fi
    fi
    sleep 10
  done
  unzip -q "$2.zip" -d "$2"
  rm "$2.zip"
}

# Tests, builds and signs the pushed commit in $tree, a clean checkout: no .build.env, no unfinished
# edits. It stays in target/, so the next release compiles only what changed.
build_release() {
  commit=$(git rev-parse HEAD)
  git fetch -q origin main
  [ "$commit" = "$(git rev-parse origin/main)" ] || die "HEAD is not the pushed main"
  run=$(github_run)
  step "Zerux $v, $commit, https://github.com/$REPO/actions/runs/$run"

  tree=$PWD/target/release-tree
  git worktree prune
  [ -e "$tree/.git" ] || git worktree add -q --detach "$tree"
  git -C "$tree" checkout -q --detach --force "$commit"
  git -C "$tree" clean -fdxq
  export CARGO_TARGET_DIR=$PWD/target/release-build
  unset ZERUX_CONNECT_URL
  fetch ui "$tree/ui/apps/web/dist"
  # The installers are large, so they download while this Mac compiles.
  trap 'kill $(jobs -p) 2>/dev/null || true' EXIT
  fetch build-windows "$tree/dist/windows" & windows=$!
  fetch build-linux "$tree/$DESKTOP" & linux=$!

  step "test"
  # A server started inside a Zerux thread counts as that thread's own, which one test would trip over.
  (cd "$tree" && env -u ZERUX_THREAD_ID cargo test --workspace --quiet)
  "$tree/scripts/release.sh" compile
  step "wait for Windows and Linux"
  wait $windows
  wait $linux
  mv "$tree"/dist/windows/* "$tree/$DESKTOP/"
  "$tree/scripts/release.sh" package
}

# Whether the release of this version is a draft: true, false, or nothing without a release.
is_draft() { gh release view "v$v" -R $REPO --json isDraft --jq .isDraft 2>/dev/null || true; }

publish() {
  [ "$(is_draft)" != false ] || die "Zerux $v is already released"
  build_release
  notes >"$tree/dist/notes.md"
  for attempt in 1 2 3; do
    step "publish, attempt $attempt"
    # An upload that failed leaves a draft.
    case "$(is_draft)" in
      true) gh release delete "v$v" -R $REPO --yes || continue ;;
      false) return ;;
    esac
    gh release create "v$v" "$tree/$OUT"/* -R $REPO --target "$commit" --title "Zerux $v" --notes-file "$tree/dist/notes.md" --latest && return
    sleep 20
  done
  die "Zerux $v is not published"
}

case "${1:-}" in
  version) echo "$v" ;;
  notes) notes ;;
  compile) compile ;;
  package) package ;;
  publish) publish ;;
  try) build_release ;;
  local)
    step "build the UI"
    (cd ui && pnpm install --frozen-lockfile >/dev/null && cd apps/web && ZERUX_WEB_SOURCEMAP=0 pnpm build >/dev/null)
    scripts/crate-licenses.py
    rm -rf "$DESKTOP"
    compile
    package
    ;;
  *) echo "usage: scripts/release.sh version | notes | compile | package | local | publish | try" >&2; exit 2 ;;
esac
