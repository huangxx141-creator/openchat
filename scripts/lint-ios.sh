#!/bin/bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
PROJECT="$ROOT/apps/openchat_ios/OpenChatIOS.xcodeproj"
PLIST="$ROOT/apps/openchat_ios/Info.plist"

command -v plutil >/dev/null 2>&1 || { echo "lint-ios: plutil is required" >&2; exit 64; }
plutil -lint "$PLIST"
test -f "$PROJECT/project.pbxproj"
test -f "$ROOT/apps/openchat_ios/build-rust.sh"
test -f "$ROOT/apps/openchat_ios/Sources/CoreSession.swift"
test -f "$ROOT/apps/openchat_ios/Sources/QRScanner.swift"
test -f "$ROOT/apps/openchat_ios/Sources/AppDelegate.swift"
test -f "$ROOT/apps/openchat_ios/Sources/ChatViewController.swift"

if ! command -v xcodebuild >/dev/null 2>&1; then
  echo "lint-ios: xcodebuild is unavailable; install Xcode." >&2
  exit 86
fi
if ! xcrun --sdk iphoneos --show-sdk-path >/dev/null 2>&1; then
  echo "lint-ios: missing iphoneos SDK; reproduce with: xcrun --sdk iphoneos --show-sdk-path" >&2
  exit 86
fi
xcodebuild -project "$PROJECT" -scheme OpenChatIOS -configuration Debug -destination 'generic/platform=iOS' -showBuildSettings >/dev/null
echo "lint-ios: project and iPhoneOS SDK are available"
