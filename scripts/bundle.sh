#!/bin/bash
# Builds dist/AnyPic.app from the release binary, ad-hoc signs it, and wraps it in a DMG.
#
#   scripts/bundle.sh            build + bundle + sign + DMG
#   scripts/bundle.sh --no-dmg   build + bundle + sign only
#
# Only tools that ship with macOS are used: sips, iconutil, codesign, hdiutil.
# The version comes from Cargo.toml; the icon from assets/icon.png (1024 × 1024 PNG).

set -euo pipefail
cd "$(dirname "$0")/.."

APP_NAME="AnyPic"
BIN_NAME="anypic"
BUNDLE_ID="com.anypic.desktop"
VERSION="$(sed -n 's/^version *= *"\([^"]*\)"/\1/p' Cargo.toml | head -1)"
[ -n "$VERSION" ] || { echo "error: no version in Cargo.toml" >&2; exit 1; }

DIST="$PWD/dist"
APP="$DIST/$APP_NAME.app"
CONTENTS="$APP/Contents"
ICON_SRC="$PWD/assets/icon.png"
MIN_MACOS="13.0"
MAKE_DMG=1
[ "${1:-}" = "--no-dmg" ] && MAKE_DMG=0

echo "==> cargo build --release --locked"
cargo build --release --locked

echo "==> assembling $APP (version $VERSION)"
rm -rf "$APP"
mkdir -p "$CONTENTS/MacOS" "$CONTENTS/Resources"
cp "target/release/$BIN_NAME" "$CONTENTS/MacOS/$BIN_NAME"
printf 'APPL????' > "$CONTENTS/PkgInfo"

# AppIcon.icns: sips renders every size iconutil expects, iconutil packs them.
if [ -f "$ICON_SRC" ]; then
    WORK="$(mktemp -d)"
    ICONSET="$WORK/AppIcon.iconset"
    mkdir -p "$ICONSET"
    for size in 16 32 128 256 512; do
        sips -z "$size" "$size" "$ICON_SRC" --out "$ICONSET/icon_${size}x${size}.png" >/dev/null
        sips -z "$((size * 2))" "$((size * 2))" "$ICON_SRC" --out "$ICONSET/icon_${size}x${size}@2x.png" >/dev/null
    done
    iconutil -c icns "$ICONSET" -o "$CONTENTS/Resources/AppIcon.icns"
    rm -rf "$WORK"
else
    echo "warning: $ICON_SRC missing, bundling without an icon" >&2
fi

cat > "$CONTENTS/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleDevelopmentRegion</key>
	<string>zh-Hans</string>
	<key>CFBundleDisplayName</key>
	<string>$APP_NAME</string>
	<key>CFBundleExecutable</key>
	<string>$BIN_NAME</string>
	<key>CFBundleIconFile</key>
	<string>AppIcon</string>
	<key>CFBundleIdentifier</key>
	<string>$BUNDLE_ID</string>
	<key>CFBundleInfoDictionaryVersion</key>
	<string>6.0</string>
	<key>CFBundleName</key>
	<string>$APP_NAME</string>
	<key>CFBundlePackageType</key>
	<string>APPL</string>
	<key>CFBundleShortVersionString</key>
	<string>$VERSION</string>
	<key>CFBundleVersion</key>
	<string>$VERSION</string>
	<key>LSMinimumSystemVersion</key>
	<string>$MIN_MACOS</string>
	<key>NSHighResolutionCapable</key>
	<true/>
	<key>NSPrincipalClass</key>
	<string>NSApplication</string>
</dict>
</plist>
PLIST
plutil -lint "$CONTENTS/Info.plist" >/dev/null

echo "==> codesign (ad-hoc)"
codesign --force --deep --sign - "$APP"
codesign --verify --strict "$APP"
echo "    $(codesign -dv "$APP" 2>&1 | grep -E '^(Identifier|Signature|Format)=' | tr '\n' ' ')"

if [ "$MAKE_DMG" = 1 ]; then
    DMG="$DIST/$APP_NAME-$VERSION.dmg"
    echo "==> DMG $DMG"
    rm -f "$DMG"
    STAGING="$(mktemp -d)"
    cp -R "$APP" "$STAGING/"
    ln -s /Applications "$STAGING/Applications"
    hdiutil create -volname "$APP_NAME $VERSION" -srcfolder "$STAGING" -ov -format UDZO "$DMG" >/dev/null
    rm -rf "$STAGING"
    echo "    $(du -h "$DMG" | cut -f1) $DMG"
fi

echo "==> done: $APP"
