# 铁墨（Ferric）

[![License: MITNC-1.0](https://img.shields.io/badge/License-MITNC--1.0-red.svg)](https://github.com/the-shop/mitnc/blob/main/LICENSE)

铁墨是一款面向 macOS 的本地 Markdown 编辑与预览工具。编辑器基于原生 AppKit，预览使用系统 WKWebView，核心逻辑由 Rust 实现；KaTeX、Mermaid、highlight.js 等预览资源随应用离线打包。

- **发布版本**：0.1.0
- **应用名称**：铁墨（`铁墨.app`）
- **可执行文件 / Bundle ID**：`tiemo` / `local.tiemo.markdown`
- **系统要求**：macOS 14 及以上；当前发布包为 Intel x86_64
- **安装包**：`dist/铁墨-0.1.0.dmg`
- **签名**：ad-hoc 本地签名，未使用 Developer ID，未经过 Apple 公证

## 功能

- **Markdown 预览**：支持 CommonMark 与 GFM（表格、任务列表、删除线、自动链接）、本地及远程图片、标题锚点和文档内跳转。
- **数学与图表**：内置 KaTeX 与 Mermaid，支持行内/块级公式及多种图表；资源离线加载，不访问 CDN。
- **原始 HTML**：常见排版标签经白名单净化后渲染；脚本、事件属性、iframe、object/embed、危险 URL 与表单提交能力被移除。
- **原生编辑**：基于 NSTextView，支持撤销/重做、纯文本粘贴、软换行、查找、Tab 缩进与 Shift+Tab 反缩进；自动纠错、自动引号、智能替换和自动补全默认关闭。
- **视图与外观**：编辑、分栏、预览三种模式（⌘1 / ⌘2 / ⌘3）；支持跟随系统、浅色、深色主题及 12–24 px 字号。
- **文件操作**：新建、打开、保存、另存为；保留 UTF-8 BOM 与换行风格；原子保存并保留文件权限；支持只读文件与未保存修改保护。
- **外部修改与恢复**：监测磁盘上的外部修改，根据是否存在本地修改自动重载或提示处理；每 30 秒为未保存文档保存恢复草稿，下次启动可恢复。
- **系统集成**：支持 `.md`、`.markdown`、`.mdown`、`.mkd` 文件关联、访达双击、拖入窗口或 Dock 图标。
- **预览安全**：HTML 净化、严格 CSP、受限导航策略与消息桥；外部链接仅通过系统打开。
- **安装**：DMG 包含 `铁墨.app` 与“应用程序”快捷方式。

## 界面

![分栏模式](docs/screenshots/split-light.png)

![数学与 Mermaid 预览](docs/screenshots/preview-math-mermaid.png)

![深色主题](docs/screenshots/split-dark.png)

![设置窗口](docs/screenshots/settings.png)

更多界面截图位于 [docs/screenshots/](docs/screenshots/)。

## 性能

在 2019 款 MacBook Pro（Intel Core i7-9750H、16 GB 内存、macOS 14.2）上使用 release 构建实测：空状态启动约 0.65 秒；1 MB 文档打开至可编辑约 0.27 秒；预热后的预览刷新 100 KB 约 0.12 秒、1 MB 约 0.43–0.64 秒；空闲 CPU 约 0.003%。应用包约 6.9 MB，DMG 约 3.5 MB。

首次完整预览内容较多的文档时，WebKit 页面进程与 KaTeX、Mermaid 等离线库的首次加载会增加耗时，具体取决于文档内容。

## 从源码构建

需要 macOS 14 及以上、支持 edition 2024 的 Rust 工具链，以及 Xcode Command Line Tools。预览端资源已包含在仓库中，无需 Node 运行时。

```bash
# 构建 release 应用并完成 ad-hoc 签名
scripts/bundle.sh

# 生成 DMG
scripts/make_dmg.sh

# 使用构建产物打开文档
./target/release/tiemo path/to/file.md
```

安装方式：

1. 打开 `dist/铁墨-0.1.0.dmg`，将“铁墨.app”拖入“应用程序”。
2. 或运行 `scripts/install.sh`，将应用复制到 `/Applications`（无写权限时使用 `~/Applications`）。
3. 若系统已有其他 Markdown 默认应用，可在访达的“显示简介 > 打开方式”中选择铁墨并设为默认。

## 项目结构

- `src/app.rs`：AppKit 应用委托、窗口、菜单、编辑器、设置窗口、文件与恢复流程、预览消息桥、导航策略和拖放。
- `src/core/fileio.rs`：UTF-8 BOM 与换行处理、原子保存、文件读取、Markdown/GFM 解析、HTML 净化及本地图片内嵌。
- `src/core/storage.rs`：应用数据目录、设置、恢复草稿的存储与清理。
- `resources/preview/`：离线预览页面。`preview.js` 暴露预览渲染与滚动同步接口，按需加载 highlight.js、KaTeX、Mermaid，并通过消息桥回传页面事件。
- `packaging/`：`Info.plist` 与应用图标。
- `scripts/`：构建、签名、DMG、安装与启动耗时测量脚本。

应用数据位于 `~/Library/Application Support/Tiemo/`：`settings.json` 保存设置，`recovery/` 保存本地明文恢复草稿。

## 安全设计

- Markdown 中的原始 HTML 先经 `ammonia` 白名单净化，再插入预览页面；脚本、事件处理属性、`javascript:` URL、iframe/object/embed 与表单提交等均被过滤。
- 预览页面启用严格 CSP：脚本仅允许加载随应用打包的本地文件，禁止内联脚本；禁止网络连接；样式仅允许本地文件及为满足 KaTeX/Mermaid 所需的 `'unsafe-inline'`。
- 本地相对图片由 Rust 读取并以 `data:` URL 内嵌，预览页面不直接访问磁盘；远程图片仅在设置启用时由 WKWebView 加载，关闭时显示占位图与替代文本。
- 预览中的链接由 JS 拦截并发送给原生端，仅将 `http`、`https`、`mailto` 交给系统打开；原生导航委托进一步限制主页面只能停留在本地预览资源范围内。
- 文档不能访问文件系统、Shell、剪贴板或应用内部 API。应用未启用 App Sandbox，以支持读写用户选择的任意 Markdown 文件。
- 应用不提供遥测、登录、云同步或自动更新，也不包含业务网络请求代码。

## 已知限制

- 当前版本为单窗口单文档；未提供最近文档、多窗口、自动保存开关、导出 HTML/PDF、打印、大纲、字数统计、脚注、YAML front matter、UTF-16/GB18030 编码及符号链接/扩展属性保留。
- 预览暂不支持相对 Markdown 链接跳转，仅支持外部链接和文档内锚点。
- 预览采用 120 ms 防抖的全量刷新，尚未提供超长文档的降级刷新策略；编辑模式下预览不更新，切换至分栏或预览模式时按当前内容刷新。
- Shift+Tab 处理多行选区时会选中被修改的行，而非精确保持原来的字符选区。
- 界面文案目前仅提供简体中文。
- 当前发布包为 Intel x86_64 架构，采用 ad-hoc 签名且未经 Apple 公证；在其他 Mac 上首次运行时可能需要在 Finder 中手动确认。

## 仓库内容

仓库包含源代码、预览资源、打包脚本、文档、界面截图及最新安装包 `dist/铁墨-0.1.0.dmg`。`target/`、`dist/铁墨.app/` 与 `dist/dmg-stage/` 为本地构建产物，不纳入版本控制，可通过上述脚本重新生成。

## 许可证

本项目源码与文档采用 **MIT + NO CLAUDE License (MITNC-1.0)**，许可证全文见 [LICENSE](LICENSE)（协议来源：<https://github.com/the-shop/mitnc>）。该许可证在 MIT 风格条款的基础上，明确排除 Anthropic, PBC 及其关联方、代表其行事的人员，以及由其拥有或控制的爬虫、训练与评估流程、模型、产品和服务（包括 Claude、Claude Code 等）；其他主体可按许可证条款使用与分发。由于包含针对特定主体的限制，该许可证属于 source-available，不是 OSI 认可的开源许可证。

预览使用的 KaTeX、Mermaid、highlight.js 等第三方组件保留各自许可证，详情见 [resources/preview/THIRD_PARTY_NOTICES.md](resources/preview/THIRD_PARTY_NOTICES.md)。
