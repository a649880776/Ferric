#!/bin/bash
# Build and ad-hoc sign 铁墨.app. No Apple Developer account is needed.
set -euo pipefail
cd "$(dirname "$0")/.."

PROFILE="release"
BUILD=1
for arg in "$@"; do
  case "$arg" in
    --debug) PROFILE="debug" ;;
    --release) PROFILE="release" ;;
    --no-build) BUILD=0 ;;
    *) echo "未知参数: $arg" >&2; exit 2 ;;
  esac
done

case "$PROFILE" in
  release) TARGET_DIR="target/release" ;;
  debug)   TARGET_DIR="target/debug" ;;
esac

if [ "$BUILD" = 1 ]; then
  # shellcheck disable=SC1090
  [ -f "$HOME/.cargo/env" ] && . "$HOME/.cargo/env"
  if [ "$PROFILE" = "release" ]; then
    CARGO_HTTP_MULTIPLEXING=false cargo build --release
  else
    CARGO_HTTP_MULTIPLEXING=false cargo build
  fi
fi

APP="dist/铁墨.app"
BIN="$TARGET_DIR/tiemo"
if [ ! -x "$BIN" ]; then
  echo "找不到已构建的可执行文件: $BIN" >&2
  exit 1
fi
if [ ! -f resources/preview/index.html ]; then
  echo "缺少 resources/preview/index.html" >&2
  exit 1
fi

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN" "$APP/Contents/MacOS/tiemo"
chmod 755 "$APP/Contents/MacOS/tiemo"
cp packaging/Info.plist "$APP/Contents/Info.plist"
printf 'APPL????' > "$APP/Contents/PkgInfo"
# Ship only runtime assets; the standalone demo is a development aid.
rsync -a --delete --exclude 'dev/' resources/preview/ "$APP/Contents/Resources/preview/"
if [ -f packaging/AppIcon.icns ]; then
  cp packaging/AppIcon.icns "$APP/Contents/Resources/AppIcon.icns"
fi
if [ -f LICENSE ]; then
  cp LICENSE "$APP/Contents/Resources/LICENSE"
fi

# Document metadata is UTF-8; normalize and validate the plist.
plutil -lint "$APP/Contents/Info.plist" >/dev/null

codesign --force --sign - --identifier local.tiemo.markdown "$APP" >/dev/null
codesign --verify --deep --strict --verbose=2 "$APP" 2>&1 | tail -2

/usr/bin/du -sh "$APP"
echo "已生成: $APP"
