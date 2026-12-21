# 铁墨（Ferric）

[![License: MITNC-1.0](https://img.shields.io/badge/License-MITNC--1.0-red.svg)](https://github.com/the-shop/mitnc/blob/main/LICENSE)

一个面向本机的 macOS Markdown 编辑与预览工具。原生 AppKit 编辑，系统 WKWebView 预览，核心使用 Rust。

需求基线见 [docs/PRD.md](docs/PRD.md)。

- **应用名称**：铁墨（`铁墨.app`，菜单栏显示名同）
- **可执行文件 / Bundle ID**：`tiemo` / `local.tiemo.markdown`
- **当前版本**：0.1.0（构建 1）
- **目标环境**：当前这台 macOS 14.2、Intel x86_64 Mac
- **安装产物**：`dist/铁墨.app`、`dist/铁墨-0.1.0.dmg`
- **签名**：仅 ad-hoc 签名，未使用 Developer ID，未做 Apple 公证

## 特性

- **完整预览能力（P0）**：CommonMark + GFM 表格、任务列表、删除线、自动链接；本地/远程图片；标题锚点与文档内 `#锚点` 跳转。
- **数学与图表**：KaTeX 数学公式、Mermaid 图表，全部离线打包；按需加载，不访问 CDN。
- **原始 HTML**：`<details>`、段落、列表、强调等常见排版标签经白名单净化后显示；脚本、事件属性、iframe、object/embed、危险 URL 与表单能力被移除。
- **安全边界**：预览使用严格 CSP、Rust 端 HTML 净化、页面导航策略和受限消息桥；预览只能打开 `http` / `https` / `mailto` 外部链接，不能在 WebView 内导航到外部网页。
- **原生编辑**：`NSTextView` 源码编辑，支持选择/撤销/重做、纯文本粘贴、软换行、查找栏、`Tab` 插入 4 个空格、`Shift+Tab` 按行反缩进；关闭自动纠错、自动引号、智能替换与自动补全。
- **三种视图**：编辑 / 分栏 / 预览（⌘1 / ⌘2 / ⌘3）。
- **外观与字号**：跟随系统 / 浅色 / 深色；编辑器与预览字号 12–24 px，即时生效并持久化。
- **设置窗口**（⌘,）：外观主题、编辑器字号、预览字号、远程图片开关。
- **文件生命周期**：新建、打开、保存、另存为；UTF-8 BOM、LF/CRLF 主导换行保留；原子保存与权限保留；只读文件处理；未保存保护。
- **外部修改**：窗口重新激活、应用回到前台、保存前检查磁盘版本；无本地修改时自动重载并给出状态提示；有本地修改时显示冲突并要求在“取消 / 重新加载 / 覆盖 / 另存为”中选择；外部删除/移动不会静默重建。
- **崩溃恢复**：每 30 秒为未保存文档写入应用私有目录的本地明文恢复草稿；下次启动列出文件名、路径与相对时间，可恢复最近一份、丢弃全部或稍后处理；草稿 30 天后清理。
- **文件关联与拖放**：Info.plist 声明 `.md` / `.markdown` / `.mdown` / `.mkd`；支持访达双击、`open -a 铁墨 file.md`、拖入窗口、拖到 Dock 图标；一次只打开一个文件，多文件拖入会提示并保持当前文档不变。
- **原生菜单与快捷键**：应用、文件、编辑、视图、窗口、帮助菜单；保存、查找、视图切换、全屏、设置等快捷键。
- **本机安装**：DMG 内含 `铁墨.app` 和“应用程序”快捷方式；ad-hoc 签名并验证。

## 截图与验证

界面快照由应用内调试构建生成（本机 shell 没有屏幕录制权限，无法用系统 `screencapture` 截取其他应用的窗口；应用内快照使用 `cacheDisplayInRect` 与 `WKWebView.takeSnapshot`）。快照存放在 `docs/screenshots/`。

- `split-light.png`：分栏模式
- `preview-math-mermaid.png`：预览模式、KaTeX、Mermaid
- `split-dark.png`：深色主题
- `settings.png`：设置窗口
- `media.png`：本地图片与净化的原始 HTML
- `empty.png`：空状态

![分栏模式](docs/screenshots/split-light.png)

![预览模式：数学与 Mermaid](docs/screenshots/preview-math-mermaid.png)

更完整的验证记录见 [docs/TEST_REPORT.md](docs/TEST_REPORT.md)。

## 性能概览（release，本机实测）

- 应用包 **7,072 KiB**（预算 ≤ 20 MB），DMG **3.5 MB**（预算 ≤ 10 MB）。
- 空状态冷启动：5 次 **614–745 ms**，平均 654 ms（预算 ≤ 1.0 s）。
- 1 MB 文档从打开到可编辑：**265 ms**（预算 ≤ 0.5 s）。
- 预热后的预览刷新（代理测量，Mermaid 已缓存）：100 KB 约 **116 ms**，1 MB 约 **432–641 ms**（预算 ≤ 300 / 800 ms；另加 120 ms 输入防抖）。
- 1 MB 文档打开并显示预览后的 Activity Monitor 风格内存合计约 **237 MB**（物理 footprint 口径；`ps` RSS 求和约 317–322 MB，口径不同会超过 300 MB）。
- 空闲 CPU：30 秒平均合计约 **0.003%**（预算 < 1%）。
- **未达到预算的项目**：全新实例中首次完整预览 1 MB 文档约 **4.18 s**（预算 ≤ 1.5 s），主要耗时在首次启动 WebKit 页面进程及首次加载 KaTeX / Mermaid / highlight.js；真实按键到像素的输入 P95 也未完成端到端测量（调试代理测量 p95 5.54 ms，但出现过一次 1.83 s 的尖峰）。

详见 [docs/TEST_REPORT.md](docs/TEST_REPORT.md)。首屏预览与输入延迟预算是否需要接受当前实测偏差，或继续做后台解析/预览预热优化，需要你确认。

## 仓库内容说明

仓库提交源码、文档、预览静态资源、脚本、图标和当前安装包 `dist/铁墨-0.1.0.dmg`；`target/`、`dist/铁墨.app/` 与 `dist/dmg-stage/` 是本地构建产物，不纳入版本控制，按下面命令重新生成。

## 构建

需要 macOS、Rust 工具链（edition 2024，本机使用 rustc/cargo 1.100.1）与 Xcode Command Line Tools。**不需要 Node、Tauri 或 Electron 运行时**；预览依赖全部是仓库内的静态资源。

```bash
# 单元测试
cargo test --lib

# 构建 release App（同时做 ad-hoc 签名）
scripts/bundle.sh

# 生成 DMG（需要可用的 hdiutil）
scripts/make_dmg.sh

# 直接开发运行（CLI 参数打开文档）
./target/release/tiemo path/to/file.md
./target/debug/tiemo path/to/file.md
# 或通过 LaunchServices 把文件交给已打包的 .app
open -a dist/铁墨.app path/to/file.md
```

安装：

1. 打开 `dist/铁墨-0.1.0.dmg`，把“铁墨.app”拖入“应用程序”。
2. 或运行 `scripts/install.sh`，把已打包的应用复制到 `/Applications`（无写权限时使用 `~/Applications`）并刷新 LaunchServices 注册。
3. 本机没有其他 Markdown 默认应用时，`.md` 的默认处理程序会指向铁墨；如已有默认应用，可在访达“显示简介 > 打开方式”或“打开方式 > 其他…”中选择铁墨并选择“全部更改”。

## 架构

- `src/app.rs`：AppKit 应用委托、窗口、菜单、`NSTextView` 编辑器、查找桥接、设置窗口、文件/冲突/恢复流程、预览消息桥与导航策略、拖放目标视图、调试快照/性能事件（调试专用快照由 `TIEMO_DEBUG_*` 环境变量启用）。
- `src/core/fileio.rs`：UTF-8 BOM/换行处理、原子保存、文件读取、Markdown/GFM 解析、HTML 净化和本地图片内嵌。
- `src/core/storage.rs`：应用数据目录、设置、恢复草稿存储与清理。
- `resources/preview/`：离线预览页面。`preview.js` 暴露 `window.tiemo.render(...)` 与 `window.tiemo.scrollToRatio(...)`，惰性加载 highlight.js / KaTeX / Mermaid，经 `window.webkit.messageHandlers.tiemo` 以 JSON 字符串传递 `ready` / `rendered` / `openLink` / `log` 消息。
- `packaging/`：Info.plist、应用图标。
- `scripts/`：打包、DMG、安装、启动耗时测量脚本。

应用数据目录为 `~/Library/Application Support/Tiemo/`（可用 `TIEMO_DATA_DIR` 覆盖，便于测试）。其中 `settings.json` 保存设置，`recovery/` 保存恢复草稿；草稿是**本地明文**。

## 安全说明

- Markdown 中的原始 HTML 先经 `ammonia` 白名单净化，再插入预览页面；脚本标签、事件处理属性、`javascript:` URL、`iframe` / `object` / `embed`、表单提交等被移除。
- 预览页面有严格 CSP：脚本只允许来自随应用打包的本地文件，不允许内联脚本；`connect-src 'none'`；样式仅允许本地、文件与 `'unsafe-inline'`（KaTeX 与 Mermaid 需要内联样式）。
- 本地相对图片由 Rust 读取为 `data:` URL 内嵌，预览页面不直接访问磁盘；远程图片仅在设置打开时由 WKWebView 加载，关闭时显示带原始 URL 的占位图和替代文本。
- 预览中的链接点击由预览 JS 拦截并发给原生端；原生端只把 `http` / `https` / `mailto` 交给系统打开。原生导航委托进一步限制主页面只允许本地预览目录内的 `file:` 页面，外部 URL 一律取消并交给系统处理。
- 文档不能调用文件系统、shell、剪贴板或应用内部 API。应用自身不是 App Sandbox 应用（它需要读写用户选择的任意 Markdown 文件）。
- 应用不做遥测、登录、云同步或自动更新，也没有业务网络代码。

## 已知限制与范围说明

这是 v0.1.0 本机安装版本；以下 v1.0 PRD 中的 P1/非目标项未实现：

- 单窗口单文档；无最近文档、多窗口、自动保存开关、导出 HTML/PDF、打印、大纲、字数统计、脚注、YAML front matter、GB18030/UTF-16、符号链接/扩展属性保留。
- 相对 `.md` 链接不在预览中打开（只支持外部链接和文档内 `#锚点`）；未知协议或相对链接会给出原生提示。
- 未实现“慢文档时暂停预览、点击刷新”的降级 UI；预览始终按 120 ms 防抖做全量重渲染。
- 预览在“编辑”模式下不更新；切回分栏/预览时立即按当前缓冲区重渲染。
- 代码高亮和预览由 WebKit 进程渲染；系统 WebKit 进程的内存/CPU 由系统调度，不计入主进程 RSS 时需单独统计。
- Shift+Tab 在多行选区上会选中被修改的行，而不是精确保持原来的字符选区；这是可用但略有差异的编辑细节。
- 用户可见文案目前为简体中文，直接写在应用代码中，尚未抽离为本地化资源文件；英文界面为 P1。
- 应用为 x86_64 单架构，仅 ad-hoc 签名、未公证；复制到其他 Mac 可能被 Gatekeeper 拦截。

## 测试与许可证

- 单元测试：`cargo test --lib`，15 项通过（含 BOM/换行往返、原子写入失败保留原文件、GFM、XSS/URL 净化、图片处理、设置与恢复草稿）。
- 应用级与预览前端验证记录见 `docs/TEST_REPORT.md`。
- 项目源码与文档采用 **MIT + NO CLAUDE License (MITNC-1.0)**（[LICENSE](LICENSE)，协议地址 <https://github.com/the-shop/mitnc>）。它在 MIT 风格许可的基础上，排除 Anthropic, PBC 及其关联方、代表其行事的人员和由其拥有或控制的爬虫/训练/评估/模型/产品/服务（包括 Claude、Claude Code 等），并保留针对这些主体的文本与数据挖掘权利；其他主体仍可按宽松条款使用。由于包含针对特定主体的限制，它是 source-available 许可证，不是 OSI 认可的开源许可证。
- 预览第三方组件（KaTeX 0.19.1、Mermaid 11.12.0、highlight.js 11.13.0）仍按各自许可证分发，项目许可证不限制这些第三方许可证授予任何人的权利；许可证和来源见 `resources/preview/THIRD_PARTY_NOTICES.md`。
