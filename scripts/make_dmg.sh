#!/bin/bash
# Build a drag-to-install DMG from the already bundled and signed app.
set -euo pipefail
cd "$(dirname "$0")/.."

APP="dist/铁墨.app"
VERSION="$(awk -F '\"' '/^version = / {print $2; exit}' Cargo.toml)"
DMG="dist/铁墨-${VERSION}.dmg"
STAGE="dist/dmg-stage"

if [ ! -d "$APP" ]; then
  echo "找不到 $APP。请先运行 scripts/bundle.sh。" >&2
  exit 1
fi

rm -rf "$STAGE"
mkdir -p "$STAGE"
ditto "$APP" "$STAGE/铁墨.app"
ln -sfn /Applications "$STAGE/应用程序"
cat > "$STAGE/安装说明.txt" <<'TXT'
铁墨 · 本地 Markdown 编辑与预览

安装：
  把左侧的“铁墨.app”拖到右侧“应用程序”文件夹。
  首次打开时若系统提示“来自未识别的开发者”，因为本应用仅使用本机 ad-hoc
  签名、未经 Apple 公证；在“系统设置 > 隐私与安全性”中仍可只对“铁墨”选择
  “仍要打开”。本机自行构建的副本通常不会出现该提示。

使用：
  启动后点击“新建文档”或“打开文件…”，也可把 .md 文件从访达拖入窗口。
  · ⌘N 新建　⌘O 打开　⌘S 保存　⇧⌘S 另存为
  · ⌘1 编辑　⌘2 分栏　⌘3 预览　⌃⌘F 全屏
  · ⌘F 查找　⌘G 下一个　⇧⌘G 上一个　⌘, 设置

数据安全：
  保存先写同目录临时文件再原子替换；文档目录不会产生配置文件。
  未保存内容每 30 秒写入应用数据目录的恢复草稿（本地明文）。
  外部修改、文件删除和关闭/退出前的未保存修改会先询问，不会静默覆盖。
TXT

rm -f "$DMG"
hdiutil create -quiet -volname "铁墨 ${VERSION}" -srcfolder "$STAGE" -ov -format UDZO "$DMG"
hdiutil verify -quiet "$DMG"
echo "已生成: $DMG"
ls -lh "$DMG"
