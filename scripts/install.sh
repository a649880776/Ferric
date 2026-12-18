#!/bin/bash
# Optional one-command local install. The DMG is the primary install path.
set -euo pipefail
cd "$(dirname "$0")/.."

APP="dist/铁墨.app"
if [ ! -d "$APP" ]; then
  scripts/bundle.sh
fi

TARGET_DIR="/Applications"
if [ ! -w "$TARGET_DIR" ]; then
  TARGET_DIR="$HOME/Applications"
  mkdir -p "$TARGET_DIR"
fi
DEST="$TARGET_DIR/铁墨.app"

if pgrep -x tiemo >/dev/null 2>&1; then
  echo "检测到铁墨正在运行。请先退出铁墨（⌘Q）后再安装，以免覆盖正在使用的版本。" >&2
  exit 1
fi

rm -rf "$DEST"
ditto "$APP" "$DEST"
LSREGISTER="/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister"
if [ -x "$LSREGISTER" ]; then
  "$LSREGISTER" -f -R -trusted -domain local -domain user "$DEST" >/dev/null 2>&1 || true
fi
echo "已安装到: $DEST"
echo "可以直接打开“应用程序”中的铁墨，或在访达双击 .md 文件。"
