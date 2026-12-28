#!/bin/bash
# Builds the iPhone app and installs it on the iPhone connected to this Mac.
#
#   scripts/iphone.sh            build, sign and install
#   scripts/iphone.sh build      build and sign only
#
# A free Apple ID signs an app for 7 days: run this again when it stops opening. The pairing and
# the settings stay. TEAM picks the signing team; without it, the one signed in to Xcode is used.
#
# .build.env, if there is one, sets ZERUX_CONNECT_URL: the account server the app offers at once.
set -euo pipefail
cd "$(dirname "$0")/.."
[ ! -f .build.env ] || . ./.build.env

die() { echo "iphone: $*" >&2; exit 1; }

command -v xcodegen >/dev/null || die "xcodegen is missing: brew install xcodegen"
TEAM=${TEAM:-$(defaults read com.apple.dt.Xcode IDEProvisioningTeamByIdentifier 2>/dev/null | sed -n 's/.*teamID = "*\([A-Z0-9]*\)"*;.*/\1/p' | sed -n 1p)}
[ -n "$TEAM" ] || die "no Apple ID in Xcode: add one in Xcode > Settings > Accounts"
VERSION=$(sed -n '/^\[workspace.package\]/,/^\[/{s/^version *= *"\(.*\)"/\1/p;}' Cargo.toml)
OUT=$PWD/target/iphone

(cd ios && xcodegen generate --quiet)
xcodebuild -project ios/Zerux.xcodeproj -scheme Zerux -configuration Release -destination 'generic/platform=iOS' \
  -derivedDataPath "$OUT" -allowProvisioningUpdates -quiet \
  DEVELOPMENT_TEAM="$TEAM" MARKETING_VERSION="$VERSION" CURRENT_PROJECT_VERSION="$(git rev-list --count HEAD)" \
  ZERUX_CONNECT_URL="${ZERUX_CONNECT_URL:-}" build
APP=$OUT/Build/Products/Release-iphoneos/Zerux.app
echo "Built $APP"
END=$(security cms -D -i "$APP/embedded.mobileprovision" 2>/dev/null | plutil -extract ExpirationDate raw -o - -)
echo "It opens until $END"
[ "${1:-}" = build ] && exit 0

PHONE=$(xcrun devicectl list devices 2>/dev/null | awk '/iPhone/ && /physical/ && !/unavailable/' | grep -oE '[0-9A-F]{8}-[0-9A-F]{16}' | sed -n 1p)
[ -n "$PHONE" ] || die "no iPhone found: connect it with a cable, unlock it and choose Trust, then run this again"
xcrun devicectl device install app --device "$PHONE" "$APP"
