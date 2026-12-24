#!/bin/bash
# Build a signed Zerux release on this Mac and (with --publish) ship it.
#
# Releases live in this repo; the "latest" one serves the in-app updater feed (latest.json). Builds run
# on this Mac, by hand or by its self-hosted runner (.github/workflows/release.yml): the bundle is
# signed with the keychain identity below so macOS keychain grants survive updates.
#
#   scripts/release.sh             build and verify into dist/release/
#   scripts/release.sh --publish   tag v<version> and push it: the runner builds and publishes
#   scripts/release.sh --ci        what the runner does for a tag: build, verify, publish
#
# Version: [workspace.package] version in Cargo.toml; release notes: the "## <version>" bullets in
# CHANGELOG.md, and the same version in ui/apps/web/package.json. Updater signing key:
# ~/.config/zerux/updater.key, its password in the keychain (service net.thezera.zerux.updater-key).
set -euo pipefail
cd "$(dirname "$0")/.."

REPO=zerazyrus/zerux
IDENTITY="Apple Development: zerazyrus@gmail.com (BNNTWJD6GP)"
KEY_FILE="$HOME/.config/zerux/updater.key"
KEY_SERVICE=net.thezera.zerux.updater-key
OUT=dist/release

mode=${1:-}
case "$mode" in
  "" | --publish | --ci) ;;
  *) echo "usage: scripts/release.sh [--publish | --ci]" >&2; exit 2 ;;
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
  [ -z "$mode" ] || die "working tree not clean (commit first: the build must match the tag)"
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
  echo "$tag pushed; the runner builds and publishes it: gh run watch"
  exit 0
fi
if [ "$mode" = --ci ]; then
  [ "${GITHUB_REF_NAME:-}" = "$tag" ] || die "tag ${GITHUB_REF_NAME:-} does not match version $v"
  gh repo view "$REPO" >/dev/null || die "cannot reach $REPO"
fi

[ -f "$KEY_FILE" ] || die "missing updater key $KEY_FILE"
key_password=$(security find-generic-password -s "$KEY_SERVICE" -w 2>/dev/null) ||
  die "no keychain item '$KEY_SERVICE' (updater key password)"
security find-identity -v -p codesigning | grep -qF "\"$IDENTITY\"" || die "signing identity not in keychain: $IDENTITY"
command -v jq >/dev/null || die "jq is required"
echo "Zerux $v ($(git rev-parse --short HEAD)), macOS arm64"

# --- build ----------------------------------------------------------------------------------
step "build"
(cd ui && pnpm install --frozen-lockfile >/dev/null && cd apps/web && ZERUX_WEB_SOURCEMAP=0 pnpm build >/dev/null)
scripts/crate-licenses.py
(
  cd app
  # CI=true: lay out the dmg without driving Finder.
  TAURI_SIGNING_PRIVATE_KEY="$(cat "$KEY_FILE")" TAURI_SIGNING_PRIVATE_KEY_PASSWORD="$key_password" \
    CI=true cargo tauri build --config tauri.release.conf.json --features custom-protocol
)
unset key_password

bundle="${CARGO_TARGET_DIR:-target}/release/bundle"
app="$bundle/macos/Zerux.app"
dmg="$bundle/dmg/Zerux_${v}_aarch64.dmg"
tarball="$bundle/macos/Zerux.app.tar.gz"
for f in "$app" "$dmg" "$tarball" "$tarball.sig"; do [ -e "$f" ] || die "missing build output $f"; done

# --- verify ---------------------------------------------------------------------------------
step "verify"
authority=$(codesign -dv --verbose=2 "$app" 2>&1 | sed -n 's/^Authority=//p' | head -1)
[ "$authority" = "$IDENTITY" ] || die "app signed by '$authority', expected '$IDENTITY'"
codesign --verify --deep --strict "$app" || die "codesign --verify failed"
echo "codesign: Authority=$authority"
[ -f "$app/Contents/Resources/ui/index.html" ] || die "the UI is missing from the bundle"
jq -e '[.entries[] | select(.name == "T3 Tools Inc." or .name == "tauri")] | length == 2' \
  "$app/Contents/Resources/ui/third-party-licenses.json" >/dev/null || die "license notices are missing from the bundle"
app_version=$(/usr/libexec/PlistBuddy -c 'Print CFBundleShortVersionString' "$app/Contents/Info.plist")
[ "$app_version" = "$v" ] || die "Info.plist version $app_version, expected $v"

# --- collect --------------------------------------------------------------------------------
step "collect into $OUT"
rm -rf "$OUT" && mkdir -p "$OUT"
cp "$dmg" "$OUT/Zerux-macos-arm64.dmg"
cp "$tarball" "$OUT/Zerux-macos-arm64.app.tar.gz"
cp "$tarball.sig" "$OUT/Zerux-macos-arm64.app.tar.gz.sig"
base="https://github.com/$REPO/releases/download/$tag"
jq -n --arg v "$v" --arg notes "$notes" --arg date "$(date -u +%Y-%m-%dT%H:%M:%SZ)" \
  --arg url "$base/Zerux-macos-arm64.app.tar.gz" --rawfile sig "$OUT/Zerux-macos-arm64.app.tar.gz.sig" \
  '{version: $v, notes: $notes, pub_date: $date, platforms: {"darwin-aarch64": {signature: $sig, url: $url}}}' \
  >"$OUT/latest.json"
(cd "$OUT" && ls -l | awk 'NR > 1 {printf "  %-36s %10s bytes  (%.1f MB)\n", $9, $5, $5 / 1048576}')

# --- publish --------------------------------------------------------------------------------
title="Zerux $v"
body="Zerux $v for macOS 13.3 or later on Apple Silicon: download Zerux-macos-arm64.dmg.

$notes

First launch: the app is not notarized by Apple, so macOS blocks it. Drag it to Applications, open it once, then choose System Settings > Privacy & Security > Open Anyway. Updates inside the app do not need this."
[ "$mode" = --ci ] || exit 0

step "publish"
gh release create "$tag" "$OUT"/* --repo "$REPO" --title "$title" --notes "$body" --latest --verify-tag
echo "published https://github.com/$REPO/releases/tag/$tag"
