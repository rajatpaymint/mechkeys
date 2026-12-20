#!/usr/bin/env bash
# Build MechKeys.app. Usage: scripts/bundle-macos.sh [--universal]
#   --universal   build arm64 + x86_64 and merge them (needs both Rust targets installed)
# Output: target/MechKeys.app (ad-hoc signed unless MECHKEYS_SIGN_IDENTITY is set).
set -euo pipefail
cd "$(dirname "$0")/.."

VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
APP=target/MechKeys.app

if [[ "${1:-}" == "--universal" ]]; then
  cargo build --release --locked --target aarch64-apple-darwin
  cargo build --release --locked --target x86_64-apple-darwin
  BIN=target/mechkeys-universal
  lipo -create -output "$BIN" target/aarch64-apple-darwin/release/mechkeys target/x86_64-apple-darwin/release/mechkeys
else
  cargo build --release --locked
  BIN=target/release/mechkeys
fi

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN" "$APP/Contents/MacOS/MechKeys"
chmod 755 "$APP/Contents/MacOS/MechKeys"
sed "s/@VERSION@/$VERSION/g" assets/macos/Info.plist > "$APP/Contents/Info.plist"
cp assets/macos/MechKeys.icns "$APP/Contents/Resources/MechKeys.icns"
codesign --force --deep --sign "${MECHKEYS_SIGN_IDENTITY:--}" "$APP"
codesign --verify "$APP"
echo "Built $APP ($VERSION)"
