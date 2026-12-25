#!/bin/bash
# Build signed Zerux apps for macOS and (with --publish) ship a release for every system.
#
# Releases live in this repo; the "latest" one serves the in-app updater feed (latest.json). A
# release is made on GitHub's machines (.github/workflows/release.yml); a plain run builds the
# macOS apps on this Mac. The bundle is signed with the identity below so macOS keychain grants
# survive updates.
#
#   scripts/release.sh             build for macOS and verify into dist/release/
#   scripts/release.sh --publish   tag v<version> and push it: GitHub builds and publishes it
#   scripts/release.sh --compile   GitHub: the macOS programs, unsigned
#   scripts/release.sh --ci        GitHub, for a tag: bundle those, sign every system, publish
#   scripts/release.sh --trial     the same for a branch trial/*, without publishing
#
# Only --ci and --trial see the signing keys on GitHub, and they compile nothing: a dependency's
# build script never runs beside a key.
#
# Version: [workspace.package] version in Cargo.toml; release notes: the "## <version>" bullets in
# CHANGELOG.md, and the same version in ui/apps/web/package.json. Updater signing key: UPDATER_KEY
# and UPDATER_KEY_PASSWORD, else ~/.config/zerux/updater.key with its password in the keychain
# (service net.thezera.zerux.updater-key).
set -euo pipefail
cd "$(dirname "$0")/.."

REPO=zerazyrus/zerux
IDENTITY="Apple Development: zerazyrus@gmail.com (BNNTWJD6GP)"
KEY_FILE="$HOME/.config/zerux/updater.key"
KEY_SERVICE=net.thezera.zerux.updater-key
OUT=dist/release
DESKTOP=dist/desktop
ARCHES="aarch64 x86_64"
TAURI=${TAURI_CLI:-cargo tauri}

mode=${1:-}
case "$mode" in
  "" | --publish | --compile | --ci | --trial) ;;
  *) echo "usage: scripts/release.sh [--publish | --compile | --ci | --trial]" >&2; exit 2 ;;
esac

die() { echo "release: $*" >&2; exit 1; }
step() { printf '\n== %s\n' "$*"; }

# --- checks ---------------------------------------------------------------------------------
[ "$(uname -sm)" = "Darwin arm64" ] || die "build on an Apple Silicon Mac"
v=$(sed -n '/^\[workspace.package\]/,/^\[/{s/^version *= *"\(.*\)"/\1/p;}' Cargo.toml)
[[ "$v" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "workspace version '$v' is not X.Y.Z"
ui_v=$(jq -r .version ui/apps/web/package.json)
[ "$ui_v" = "$v" ] || die "ui/apps/web/package.json is $ui_v, Cargo.toml is $v"
tag="v$v"
if [ -n "$(git status --porcelain)" ]; then
  [[ "$mode" != --publish && "$mode" != --ci ]] || die "working tree not clean (commit first: the build must match the tag)"
  echo "warning: working tree not clean; --publish refuses" >&2
fi
if git rev-parse -q --verify "refs/tags/$tag" >/dev/null; then
  [ "$(git rev-list -n1 "$tag")" = "$(git rev-parse HEAD)" ] || die "tag $tag exists on another commit; bump the version"
fi
notes=$(awk -v h="## $v" '$0 == h {on=1; next} /^## / {on=0} on && /^- /' CHANGELOG.md)
[ -n "$notes" ] || die "CHANGELOG.md has no '- ' bullets under '## $v'"

if [ "$mode" = --publish ]; then
  if gh release view "$tag" --repo "$REPO" >/dev/null 2>&1; then die "$tag is already released; bump the version"; fi
  git rev-parse -q --verify "refs/tags/$tag" >/dev/null || git tag "$tag"
  git push origin HEAD "refs/tags/$tag"
  echo "$tag pushed; GitHub builds and publishes it: gh run watch"
  exit 0
fi
if [ "$mode" = --ci ]; then
  [ "${GITHUB_REF_NAME:-}" = "$tag" ] || die "tag ${GITHUB_REF_NAME:-} does not match version $v"
  gh repo view "$REPO" >/dev/null || die "cannot reach $REPO"
fi

command -v jq >/dev/null || die "jq is required"
echo "Zerux $v ($(git rev-parse --short HEAD)), macOS"

# --- compile --------------------------------------------------------------------------------
compile() {
  step "compile"
  for arch in $ARCHES; do
    # The app cannot be signed around an unsigned `zerux-cli`, and only arm64 links come signed.
    (cd app && CARGO_TARGET_X86_64_APPLE_DARWIN_RUSTFLAGS="-C link-arg=-Wl,-adhoc_codesign" \
      $TAURI build --no-bundle --target "$arch-apple-darwin" --features custom-protocol)
  done
}
if [ "$mode" = --compile ]; then
  compile
  exit 0
fi

updater_key=${UPDATER_KEY:-$(cat "$KEY_FILE")} || die "missing updater key $KEY_FILE"
key_password=${UPDATER_KEY_PASSWORD:-$(security find-generic-password -s "$KEY_SERVICE" -w 2>/dev/null)} ||
  die "no keychain item '$KEY_SERVICE' (updater key password)"
security find-identity -v -p codesigning | grep -qF "\"$IDENTITY\"" || die "signing identity not in keychain: $IDENTITY"
with_updater_key() {
  TAURI_SIGNING_PRIVATE_KEY="$updater_key" TAURI_SIGNING_PRIVATE_KEY_PASSWORD="$key_password" "$@"
}

if [ -z "$mode" ]; then
  step "build the UI"
  (cd ui && pnpm install --frozen-lockfile >/dev/null && cd apps/web && ZERUX_WEB_SOURCEMAP=0 pnpm build >/dev/null)
  scripts/crate-licenses.py
  compile
fi

# --- bundle ---------------------------------------------------------------------------------
step "bundle and sign"
for arch in $ARCHES; do
  # CI=true: lay out the dmg without driving Finder.
  (cd app && CI=true with_updater_key $TAURI bundle --target "$arch-apple-darwin" --config tauri.release.conf.json --features custom-protocol)
done

# --- verify and collect ---------------------------------------------------------------------
rm -rf "$OUT" && mkdir -p "$OUT"
base="https://github.com/$REPO/releases/download/$tag"
platforms='{}'
# An update of system $1 (as the updater names it) is $OUT/$2, whose signature lies beside it.
offer() {
  platforms=$(jq --arg system "$1" --arg url "$base/$2" --rawfile sig "$OUT/$2.sig" '.[$system] = {signature: $sig, url: $url}' <<<"$platforms")
}

for arch in $ARCHES; do
  step "verify and collect macOS $arch"
  bundle="${CARGO_TARGET_DIR:-target}/$arch-apple-darwin/release/bundle"
  app="$bundle/macos/Zerux.app"
  case $arch in aarch64) short=arm64 dmg="$bundle/dmg/Zerux_${v}_aarch64.dmg" ;; *) short=x64 dmg="$bundle/dmg/Zerux_${v}_x64.dmg" ;; esac
  tarball="$bundle/macos/Zerux.app.tar.gz"
  for f in "$app" "$dmg" "$tarball" "$tarball.sig"; do [ -e "$f" ] || die "missing build output $f"; done
  authority=$(codesign -dv --verbose=2 "$app" 2>&1 | sed -n 's/^Authority=//p' | head -1)
  [ "$authority" = "$IDENTITY" ] || die "app signed by '$authority', expected '$IDENTITY'"
  codesign --verify --deep --strict "$app" || die "codesign --verify failed"
  [ "$(lipo -archs "$app/Contents/MacOS/zerux")" = "${short/x64/x86_64}" ] || die "$app is not built for $arch"
  [ -f "$app/Contents/Resources/ui/index.html" ] || die "the UI is missing from the bundle"
  jq -e '[.entries[] | select(.name == "T3 Tools Inc." or .name == "tauri")] | length == 2' \
    "$app/Contents/Resources/ui/third-party-licenses.json" >/dev/null || die "license notices are missing from the bundle"
  app_version=$(/usr/libexec/PlistBuddy -c 'Print CFBundleShortVersionString' "$app/Contents/Info.plist")
  [ "$app_version" = "$v" ] || die "Info.plist version $app_version, expected $v"
  cp "$dmg" "$OUT/Zerux-macos-$short.dmg"
  cp "$tarball" "$OUT/Zerux-macos-$short.app.tar.gz"
  cp "$tarball.sig" "$OUT/Zerux-macos-$short.app.tar.gz.sig"
  offer "darwin-$arch" "Zerux-macos-$short.app.tar.gz"
done

if [ -n "$mode" ]; then
  step "sign the Windows and Linux builds"
  cp "$DESKTOP"/* "$OUT/"
  for pair in windows-x86_64:Zerux-windows-x64-setup.exe linux-x86_64:Zerux-linux-x64.AppImage; do
    file=${pair#*:}
    [ -f "$OUT/$file" ] || die "missing $DESKTOP/$file"
    # The version goes into the signature: the app refuses an update signed for another one.
    with_updater_key $TAURI signer sign --app-version "$v" "$OUT/$file" >/dev/null
    offer "${pair%%:*}" "$file"
  done
fi
unset updater_key key_password
jq -n --arg v "$v" --arg notes "$notes" --arg date "$(date -u +%Y-%m-%dT%H:%M:%SZ)" --argjson platforms "$platforms" \
  '{version: $v, notes: $notes, pub_date: $date, platforms: $platforms}' >"$OUT/latest.json"
(cd "$OUT" && ls -l | awk 'NR > 1 {printf "  %-36s %10s bytes  (%.1f MB)\n", $9, $5, $5 / 1048576}')

# --- publish --------------------------------------------------------------------------------
title="Zerux $v"
body="$notes

| System | Download |
|---|---|
| macOS 13.3 or later, Apple Silicon | Zerux-macos-arm64.dmg |
| macOS 13.3 or later, Intel | Zerux-macos-x64.dmg |
| Windows 10 or 11, x64 | Zerux-windows-x64-setup.exe |
| Linux x64 | Zerux-linux-x64.AppImage (updates itself) or Zerux-linux-x64.deb |

First launch on macOS: the app is not notarized by Apple, so macOS blocks it. Drag it to Applications, open it once, then choose System Settings > Privacy & Security > Open Anyway. On Windows the installer is not signed: in the SmartScreen window choose More info > Run anyway. Updates inside the app need neither."
[ "$mode" = --ci ] || exit 0

step "publish"
gh release create "$tag" "$OUT"/* --repo "$REPO" --title "$title" --notes "$body" --latest --verify-tag
echo "published https://github.com/$REPO/releases/tag/$tag"
