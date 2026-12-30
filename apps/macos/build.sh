#!/usr/bin/env bash
# Build the Rust core, then the SwiftUI shell, then wrap it in a real
# Chorus.app bundle.
#
#   ./build.sh            debug build + run
#   ./build.sh release    release build + run
#   ./build.sh debug no-run
#
# Why a bundle and not the bare `swift build` binary: a bare Mach-O has no
# bundle identity, so macOS gives it no Dock icon, no app menu with the right
# name, no window restoration, and no place to hang entitlements later. It also
# cannot be double-clicked, which is how anyone other than us would open it.
# The bundle is assembled here rather than checked in so there is exactly one
# source of truth for the version and the identifier.
set -euo pipefail

cd "$(dirname "$0")"
MODE="${1:-debug}"
RUN="${2:-run}"
# Defaults to the latest git tag, never a fixed string: a hardcoded fallback
# goes stale silently (every local build reported 0.1.0 after 0.1.3 shipped).
VERSION="${CHORUS_VERSION:-$(git describe --tags --abbrev=0 2>/dev/null | sed 's/^v//')}"
VERSION="${VERSION:-0.0.0}"
BUNDLE_ID="dev.chorus.app"
FEED_URL="https://github.com/PerthTheIamCat/chorus/releases/latest/download/appcast.xml"
SPARKLE_PUBLIC_KEY="E5axgieMsKgEtIIFf18pp0kcfcR0U3MLahF4QqB0ejc="

# The C in the Rust deps (sqlite, zstd, blake3) is compiled by `cc`, which
# targets the build machine's macOS unless told otherwise — on macOS 27 that
# gave "object file was built for newer 'macOS' version (27.0) than being
# linked (14.0)": a binary that claims 14.0 support but may not load there.
# Match LSMinimumSystemVersion below.
export MACOSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-14.0}"
# blake3's build script does not rerun when the target changes, so an object
# compiled before this line existed keeps the old target forever (seen on CI
# and locally). Rebuild it once whenever the target differs from last time.
STAMP="../../target/.chorus-deployment-target"
if [ "$(cat "$STAMP" 2>/dev/null)" != "$MACOSX_DEPLOYMENT_TARGET" ]; then
    (cd ../.. && cargo clean -q -p blake3)
    mkdir -p ../../target && echo "$MACOSX_DEPLOYMENT_TARGET" > "$STAMP"
fi

echo "── cargo build ($MODE) ──"
if [ "$MODE" = "release" ]; then
    (cd ../.. && cargo build --release -p chorus-ffi --lib && cargo build --release -p chorus-acp --bin antigravity-acp -p chorus-daemon --bin chorusd)
    sed -i '' 's/let target = "debug"/let target = "release"/' Package.swift
else
    (cd ../.. && cargo build -p chorus-ffi --lib && cargo build -p chorus-acp --bin antigravity-acp -p chorus-daemon --bin chorusd)
    sed -i '' 's/let target = "release"/let target = "debug"/' Package.swift
fi

echo "── swift build ──"
if [ "$MODE" = "release" ]; then
    swift build -c release
    BIN="$(swift build -c release --show-bin-path)/Chorus"
else
    swift build
    BIN="$(swift build --show-bin-path)/Chorus"
fi

echo "── bundle ──"
APP="$(dirname "$BIN")/Chorus.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN" "$APP/Contents/MacOS/Chorus"
cp -R "$(dirname "$BIN")/Chorus_Chorus.bundle" "$APP/Contents/Resources/"
# Settings › มีอะไรใหม่ reads this.
cp ../../CHANGELOG.md "$APP/Contents/Resources/CHANGELOG.md"
if [ "$MODE" = "release" ]; then
    cp ../../target/release/antigravity-acp "$APP/Contents/MacOS/antigravity-acp"
    cp ../../target/release/chorusd "$APP/Contents/MacOS/chorusd"
else
    cp ../../target/debug/antigravity-acp "$APP/Contents/MacOS/antigravity-acp"
    cp ../../target/debug/chorusd "$APP/Contents/MacOS/chorusd"
fi

# App icon: build Chorus.icns from the 1024px master. Without CFBundleIconFile
# + this file the Dock and Finder show the generic app icon.
ICONSET="$(mktemp -d)/Chorus.iconset"
mkdir -p "$ICONSET"
for sz in 16 32 128 256 512; do
    sips -z $sz $sz Resources/ChorusIcon-1024.png --out "$ICONSET/icon_${sz}x${sz}.png" >/dev/null
    sips -z $((sz*2)) $((sz*2)) Resources/ChorusIcon-1024.png --out "$ICONSET/icon_${sz}x${sz}@2x.png" >/dev/null
done
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/Chorus.icns"

# Sparkle must live in Contents/Frameworks (the rpath Package.swift sets).
SPARKLE_FW="$(find .build/artifacts -path '*macos-arm64_x86_64/Sparkle.framework' -maxdepth 6 | head -1)"
mkdir -p "$APP/Contents/Frameworks"
cp -R "$SPARKLE_FW" "$APP/Contents/Frameworks/"

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key>              <string>Chorus</string>
    <key>CFBundleDisplayName</key>       <string>Chorus</string>
    <key>CFBundleExecutable</key>        <string>Chorus</string>
    <key>CFBundleIconFile</key>          <string>Chorus</string>
    <key>CFBundleIdentifier</key>        <string>${BUNDLE_ID}</string>
    <key>CFBundlePackageType</key>       <string>APPL</string>
    <key>CFBundleShortVersionString</key><string>${VERSION}</string>
    <key>CFBundleVersion</key>           <string>${VERSION}</string>
    <key>LSMinimumSystemVersion</key>    <string>14.0</string>
    <key>NSHighResolutionCapable</key>   <true/>
    <!-- Voice dictation. Without these TCC kills the app on first use.
         Recognition is on-device only (requiresOnDeviceRecognition). -->
    <key>NSMicrophoneUsageDescription</key>
    <string>Chorus ใช้ไมโครโฟนเพื่อถอดเสียงพูดเป็นข้อความในช่องพิมพ์ เสียงประมวลผลบนเครื่องนี้เท่านั้น</string>
    <key>NSSpeechRecognitionUsageDescription</key>
    <string>Chorus ถอดเสียงพูดเป็นข้อความบนเครื่องนี้ ไม่ส่งเสียงออกไปที่เซิร์ฟเวอร์</string>
    <!-- Paired phones reach this Mac on the same Wi-Fi (PhoneDoor.swift). -->
    <key>NSLocalNetworkUsageDescription</key>
    <string>Chorus ให้มือถือของคุณที่อยู่ Wi-Fi เดียวกันหา Mac เครื่องนี้เจอและเชื่อมต่อได้</string>
    <key>NSBonjourServices</key>         <array><string>_chorus._tcp</string></array>
    <!-- Chorus spawns agent CLIs (claude, codex) as child processes and reads
         the user's repo. Both die under the App Sandbox, so it is off until
         the Seatbelt profile in the design doc is actually written. -->
    <key>LSApplicationCategoryType</key> <string>public.app-category.developer-tools</string>
    <!-- Sparkle auto-update. The public key verifies every update; the private
         half lives only in the maintainer's login Keychain (account "chorus"). -->
    <key>SUFeedURL</key>                 <string>${FEED_URL}</string>
    <key>SUPublicEDKey</key>             <string>${SPARKLE_PUBLIC_KEY}</string>
    <key>SUEnableAutomaticChecks</key>   <true/>
</dict>
</plist>
PLIST

# Ad-hoc signature: without it macOS kills the app on some machines with
# "code has no resources but signature indicates they must be present", and
# TCC prompts (Files & Folders) have no stable identity to attach to.
# Sign nested executables first and fail if signing or verification fails.
for EXECUTABLE in "$APP/Contents/MacOS/antigravity-acp" "$APP/Contents/MacOS/chorusd"; do
    codesign --force --sign - --timestamp=none "$EXECUTABLE"
done
codesign --force --sign - --timestamp=none "$APP"
codesign --verify --deep --strict "$APP"

echo "built: $APP"

if [ -d "$HOME/Applications/Chorus.app" ] || [ -d "$HOME/Applications" ]; then
    mkdir -p "$HOME/Applications"
    rm -rf "$HOME/Applications/Chorus.app"
    cp -R "$APP" "$HOME/Applications/Chorus.app"
    echo "synced: $HOME/Applications/Chorus.app"
fi

if [ "$RUN" = "run" ]; then
    LOG="${TMPDIR:-/tmp}/chorus-app.log"
    : > "$LOG"
    echo "log:   $LOG   (tail -f เพื่อดู stderr)"
    exec open -n --stdout "$LOG" --stderr "$LOG" "$APP"
fi
