# AGENTS.md

面向本仓库（`rime-desktop`，Rust + Slint）的协作与开发约定。原则是**保持清晰边界、安全修改用户配置、不过度设计**。

## 1. 架构与模块边界

保持四层单向依赖：`ui/` → `src/app/` → `src/core/` & `src/platform/`。

- `src/main.rs`：保持极简入口（CLI 参数分发与启动 `app::run`），不堆积业务逻辑。
- `src/app/`：状态（`state.rs`）、ViewModel 映射（`viewmodel.rs`）、后台任务桥接（`worker.rs`）与按功能拆分的控制器（`controllers/*.rs`）。新增页面或交互按功能归入对应 controller，不重新堆成单文件。
- `src/core/`：平台无关的 Rime 领域逻辑，**不依赖 Slint UI，不直接耦合特定 OS/输入法前端**。共享类型放 `types.rs`，YAML 读写与备份统一走 `yaml_io.rs`，patch 合并走 `patch.rs`。
- `src/platform/`：OS 路径探测、字体匹配、应用设置与 Fcitx5 D-Bus 等平台适配。
- `ui/`：数据结构放 `ui/types.slint`，公共控件放 `ui/components/common.slint`，各标签页拆分在 `ui/views/`，视图层只负责展示与回调透传。

## 2. 配置安全与性能原则

- **Patch 优先、无损写入**：绝不修改上游 `default.yaml` 或 `*.schema.yaml`。所有配置变更通过 `*.custom.yaml` 的 `patch:` 写入，必须保留用户手写的未管理键；写文件统一使用带备份的原子写入（`src/core/yaml_io.rs`）。
- **不阻塞 UI 线程**：磁盘扫描、网络请求、压缩包解压、部署与 D-Bus 轮询在后台线程执行，通过 `src/app/worker.rs` 回到主事件循环更新 UI。
- **按需刷新与避免多余开销**：状态变化时优先做局部 ViewModel 刷新，避免全量重建列表或重复解析同一 YAML；热路径与循环中优先借用，减少无意义的 `.clone()` 与临时分配。
- **不锁死运行时开关**：避免替用户写入 `switches/@N/reset` 这类会与前端托盘切换冲突的配置。

## 3. 常规 Rust 开发约束

- **错误处理**：业务路径用 `Result` / `Option` 传播错误并保留上下文；非测试代码避免无根据的 `.unwrap()` / `.expect()`。
- **代码质量**：保持 `rustfmt` 格式一致与 `cargo clippy --all-targets` 零告警；删除无用代码与重复逻辑，优先抽小而清晰的 helper，避免过度抽象。
- **依赖管理**：不随意新增 crate；确需增减依赖时说明理由并保持 `Cargo.lock` 同步。
- **测试**：改动 `src/core/`（配置解析、patch、schema 扫描、高级配置、包管理等）时，同步补充或更新单元测试。

## 4. 改动后验证

提交或交付前至少执行：

```bash
cargo clippy --all-targets --locked
cargo test --locked
```

涉及 UI 或入口改动时顺带检查：

```bash
cargo build --locked && ./target/debug/rime-desktop --inspect
```

> 提示：在 Fedora 等 `lib64` 发行版上若 `pkg-config` 找不到 `fontconfig` 或 `xkbcommon`，可临时附加 `PKG_CONFIG_PATH=/usr/lib64/pkgconfig:/usr/lib/pkgconfig:/usr/local/lib/pkgconfig`。
