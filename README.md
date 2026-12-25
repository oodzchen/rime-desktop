# 裘钟 · Rime Desktop

![裘钟 · Rime Desktop 界面演示](docs/screenshot.png)

![裘钟 · 方案库管理界面](docs/screenshot-packages.png)

一款轻量、跨平台的 Rime 输入法桌面配置工具，免去复制粘贴和编辑 yaml 文件的麻烦，直接图形化管理，支持 Linux（Fcitx5、IBus）、macOS（鼠须管）与 Windows（小狼毫）。由于"鼠须管"、"小狼毫"等皆为毛笔别称，此工具主要用于管理各输入方案配置，可类比为毛笔笔筒，古时雅称“裘钟”。

> **注意**：本项目**不负责安装 Rime 输入法本身，仅用于可视化管理 Rime 配置**。使用前请先在系统中自行安装对应平台的 Rime 输入法（Windows：小狼毫、macOS：鼠须管、Linux：Fcitx5-Rime 或 IBus-Rime）并启用一次以生成配置目录。

## 特色

- 自动检测系统上 Rime 的安装状态，识别配置目录。支持配置默认输入方案、调整每页候选词数量、中英文、中英文标点、简繁、表情符号、全半角及单字等。
- 内置常用输入方案与词库目录，支持一键从远程下载安装、检查更新与卸载，兼容自定义配方地址，并提供镜像与代理设置。
- 支持可视化配置全部可编辑配置文件与选项，以直观的中文表单展示。
- 使用 Rust 和 Slint 开发，原生界面渲染，小巧轻快。

## 安装

请前往 [GitHub Releases 最新版本](https://github.com/oodzchen/rime-desktop/releases/latest) 下载对应平台的安装包：

- **Windows（`x86_64` / `aarch64`）**：下载 `rime-desktop-v*-windows-*.zip`，解压后直接双击运行 `rime-desktop.exe`（已静态链接运行库，无需额外安装依赖）。
- **macOS（Universal 通用版：Apple Silicon 与 Intel 通用）**：
  - 免安装便携版：下载 `rime-desktop-v*-macos-universal.zip`，解压后直接双击 `RimeDesktop.app` 运行。
  - 磁盘镜像：下载 `rime-desktop-v*-macos-universal.dmg`，打开后将 `RimeDesktop.app` 拖入「应用程序」文件夹即可。
  - 若首次打开提示无法验证开发者，可在终端执行 `xattr -dr com.apple.quarantine /Applications/RimeDesktop.app`（便携版请替换为解压后的 `RimeDesktop.app` 路径）后重试。
- **Linux（`x86_64` / `aarch64`）**：
  - Debian / Ubuntu：下载 `.deb` 包并执行 `sudo apt install ./rime-desktop_*.deb`。
  - Fedora / RHEL / openSUSE：下载 `.rpm` 包并执行 `sudo dnf install ./rime-desktop-*.rpm`。
  - 通用便携版：下载 `.tar.gz` 压缩包，解压后运行 `./install.sh` 安装到用户目录，或直接运行 `./rime-desktop`。

## 开源协议

本项目基于 [BSD 3-Clause 协议](LICENSE) 开源。
