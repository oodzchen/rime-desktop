# 更新日志 (Changelog)

本项目遵循 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/) 风格记录各版本变更。

在触发 GitHub Release CI 时，发布流程会优先读取本文件中对应版本号的章节作为 Release 页面说明；若对应版本尚未在本文件中补充，则会自动汇总上一标签以来的 Git 提交记录，确保每次发布都有清晰的更新说明。

## [Unreleased]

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
