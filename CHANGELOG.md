# 更新日志 (Changelog)

本项目遵循 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/) 风格记录各版本变更。

在触发 GitHub Release CI 时，发布流程会优先读取本文件中对应版本号的章节作为 Release 页面说明；若对应版本尚未在本文件中补充，则会自动汇总上一标签以来的 Git 提交记录，确保每次发布都有清晰的更新说明。

## [Unreleased]

## [v0.7.0] - 2026-12-25

### 新增
- 原生兼容 Plum 2.0 配方协议（`recipe.toml`、`catalog.toml`、`[params]` 模板参数、传递依赖递归展开与 `[[steps]]` 有序步骤），内置官方 `rime/plum` 名录快照，并支持顶层 `__patch:` 列表幂等追加与旧版 `patch/__include` 无损迁移。
- 新增自定义配方远端轻量解析与交互式子配方/参数选择弹窗，内置集成库支持交互选择子配方与变体；内置推荐目录新增 **魔然（自然码音形）**（`rimeinn/rime-moran`）。
- 方案库新增「本地导入」功能，支持导入本地配置文件夹及 `.zip` 压缩包，自动识别 Plum 2.0 / Plum v1 配方或普通 Rime 配置包，默认保护已有 `.custom.yaml` 与个人短语文件（支持勾选备份后覆盖，始终保护 `user.yaml` 与 `installation.yaml`）。
- macOS 发布包升级为 **Universal 通用架构**（同时支持 Apple Silicon 与 Intel），除 `.dmg` 镜像外同步提供免安装便携 `.zip` 包，并预留可选 Apple 签名与公证环境变量钩子。

### 修复与优化
- 优化纯远端元配方解析路径，跳过不必要的源码分支整包下载（例如魔然 `@main:standard` 跳过约 85 MB 的 `main.zip` 下载），并按 `(repo, ref)` 复用会话解压缓存与已满足 `provides` 的外部依赖。
- 补齐 Plum v1 兼容细节：支持粘贴 GitHub `/tree/<branch>` 链接、空格参数及 `rime install ...` 命令前缀；支持 `recipes/` 目录查找、Git Tag 压缩包回退、递归目录通配并过滤回退扫描中的非 Rime 开发脚本文件；过滤 `*_charset` 辅助方案避免污染 `schema_list`。

## [v0.6.8] - 2026-12-13

### 修复
- 修复在 Fcitx5-Rime（尤其是 Wayland 下 `CanRestart=false` 环境）首次切换输入方案并点击「保存并部署」时，部署完成后输入方案仍停留在旧方案的问题。
- 部署完成检测改为仅以 `user.yaml` 的 `var/last_build_time` 推进（及同秒/首次部署时的维护退出状态）为判据，避免因首方案 `build/<schema>.schema.yaml` 率先生成而提前抢跑触发 `SetSchema`。
- 在触发 Fcitx5-Rime 异步部署前预先对已加载目标方案执行一次 `SetSchema`，确保 `RimeState::snapshot()` 快照记录新方案而不回弹旧方案，并在部署完成后同步回写 `user.yaml` 的 `var/previously_selected_schema` 与开关选项。

## [v0.6.7] - 2026-12-04

### 新增
- 方案库列表新增每个方案对应的原始 GitHub 仓库链接展示，支持直接点击在默认浏览器中查看方案主页。

### 修复与优化
- 重构跨平台外部链接打开机制：Linux 优先对接 XDG Desktop Portal (`org.freedesktop.portal.OpenURI`)，全平台接入 `webbrowser`（macOS `NSWorkspace` / Windows `AssocQueryStringW`）并配备带退出状态校验与子进程回收的多级回退链，改为后台线程异步触发，修复点击「关于」源码仓库链接无反应的问题。
- 完成四层架构模块化重构（拆分 `src/app/`、`src/core/`、`src/platform/` 与 `ui/` 视图组件），优化局部 ViewModel 刷新、YAML 解析缓存与高级配置防抖过滤性能。

## [v0.6.6] - 2026-11-30

### 修复
- 方案库本地已安装检测同步扫描系统共享目录（如 Linux 下的 `/usr/share/rime-data`），修复通过发行版软件包预装的输入方案（如雾凇拼音）在方案库中未显示为已安装的问题。

### 优化
- 方案库区分显示「已安装（本地）」与「已安装（系统预装）」状态标签，并优化未纳管方案在检查更新及 `--inspect` 输出中的提示文案；系统预装方案保持只读不可卸载，点击「重新安装」可安装到用户目录并纳入版本与更新管理。

## [v0.6.5] - 2026-11-30

### 修复
- 修复修改方案默认开关（如简/繁转换、全/半角、标点、Emoji、单字优先）并保存部署后，在 Fcitx5-Rime 下因部署前内存快照恢复及异步部署竞态导致实际输入仍保持旧状态的问题。
- 每次保存并部署时自动将当前方案所有受支持开关同步写入 `user.yaml`，并等待 Fcitx5-Rime 异步部署与会话刷新彻底完成后再重置运行时状态，确保新默认开关立即生效。

## [v0.6.4] - 2026-11-29

### 优化
- 首次启动与目录识别仅展示磁盘上真实存在的 Rime 配置目录，未安装的输入法前端（如未识别到的 IBus / Fcitx5 等）不再列出。
- 未检测到任何 Rime 配置目录时，首次启动界面自动展示对应平台（Linux / macOS / Windows）的 Rime 输入法下载与安装链接，支持一键跳转浏览器下载、重新检测及手动指定自定义目录。

### 文档
- 在 README 中补充应用界面截图展示。

## [v0.6.3] - 2026-11-29

### 界面与调整
- 移除应用内部界面（首次启动页、顶部栏、关于页）的图标展示，图标仅保留用于桌面快捷方式、任务栏与系统托盘。

### 构建与发布
- 更新 GitHub Release CI 流程，每次发布自动生成并展示更新日志（优先读取 `CHANGELOG.md`，自动回退至 Git 提交分类汇总）。

### 文档
- 精简与更新 README 文档说明。

## [v0.6.2] - 2026-11-29

### 新增
- 统一各平台应用图标资源（Linux hicolor 多尺寸 PNG、Windows ICO、macOS ICNS）。
- 配置 Linux 窗口/任务栏图标及多语言本地化应用名称（`裘钟` / `Rime Desktop`）。
- Windows Release 构建启用静态 CRT，消除对 `VCRUNTIME140.dll` 的运行时依赖。

## [v0.6.1] - 2026-11-29

### 新增
- 新增跨平台 CI 检查与 GitHub Release 自动构建发布流程（Linux `x86_64`/`aarch64`、Windows `x86_64`/`aarch64`、macOS Intel/Apple Silicon）。
- 通用设置新增前端外观配置（横排/竖排候选框、配色方案、字体大小等）并优化 Windows GUI 体验。
- 优化「关于」页面布局、左侧导航顺序与中文窗口标题。

## [v0.6.0] - 2026-11-29

### 新增
- 正式定名 **裘钟 (Rime Desktop)**，切换为 BSD 3-Clause 开源协议，新增「关于」页面。
- 新增「高级」YAML 配置页面，支持按官方 Rime 配置项生成类型化表单控件。
- 新增默认方案开关状态控制，简化保存与部署操作栏。
- 实现兼容 plum 的方案库/配置包管理器，支持安装、更新、卸载与网络镜像/代理配置。
- 完成 Rime Desktop 基础架构与 Slint 跨平台桌面界面。
