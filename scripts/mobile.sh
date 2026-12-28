#!/bin/bash
# Builds the native iPhone app (ui/apps/mobile) and installs it on the iPhone connected to this Mac.
#
#   scripts/mobile.sh            build, sign and install
#   scripts/mobile.sh build      build and sign only
#
# A free Apple ID signs an app for 7 days: run this again when it stops opening. The pairing and
# the settings stay. TEAM picks the signing team; without it, the one signed in to Xcode is used.
# ZERUX_IOS_BUNDLE_ID and ZERUX_IOS_NAME install a second copy next to the usual one.
#
# .build.env, if there is one, sets ZERUX_CONNECT_URL: the account server the app offers at once.
set -euo pipefail
cd "$(dirname "$0")/.."
[ ! -f .build.env ] || . ./.build.env

die() { echo "mobile: $*" >&2; exit 1; }

command -v pod >/dev/null || die "CocoaPods is missing: brew install cocoapods"
TEAM=${TEAM:-$(defaults read com.apple.dt.Xcode IDEProvisioningTeamByIdentifier 2>/dev/null | sed -n 's/.*teamID = "*\([A-Z0-9]*\)"*;.*/\1/p' | sed -n 1p)}
[ -n "$TEAM" ] || die "no Apple ID in Xcode: add one in Xcode > Settings > Accounts"
PHONE=$(xcrun devicectl list devices 2>/dev/null | awk '/iPhone/ && /physical/ && !/unavailable/' | sed -nE 's/.*([0-9A-F]{8}-[0-9A-F]{16}).*/\1/p' | sed -n 1p)
# Naming the iPhone puts it in the signing profile; a profile made without it does not install.
DEST=${PHONE:+id=$PHONE}
DEST=${DEST:-generic/platform=iOS}
OUT=$PWD/target/mobile

export CI=1 ZERUX_CONNECT_URL="${ZERUX_CONNECT_URL:-}"
ZERUX_VERSION=$(sed -n '/^\[workspace.package\]/,/^\[/{s/^version *= *"\(.*\)"/\1/p;}' Cargo.toml)
ZERUX_BUILD_NUMBER=$(git rev-list --count HEAD)
export ZERUX_VERSION ZERUX_BUILD_NUMBER

cd ui/apps/mobile
npx expo prebuild --platform ios --clean
WORKSPACE=$(echo ios/*.xcworkspace)
SCHEME=$(basename "$WORKSPACE" .xcworkspace)
xcodebuild -workspace "$WORKSPACE" -scheme "$SCHEME" -configuration Release -destination "$DEST" \
  -derivedDataPath "$OUT" -allowProvisioningUpdates -allowProvisioningDeviceRegistration -quiet DEVELOPMENT_TEAM="$TEAM" build
APP=$OUT/Build/Products/Release-iphoneos/$SCHEME.app
echo "Built $APP"
END=$(security cms -D -i "$APP/embedded.mobileprovision" 2>/dev/null | plutil -extract ExpirationDate raw -o - -)
echo "It opens until $END"
[ "${1:-}" = build ] && exit 0

[ -n "$PHONE" ] || die "no iPhone found: connect it with a cable, unlock it and choose Trust, then run this again"
xcrun devicectl device install app --device "$PHONE" "$APP"
