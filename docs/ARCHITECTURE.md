# Rime Desktop — Technical Architecture

## 1. Overview & Motivation

Rime (中州韵 / 小狼毫 / 鼠须管 / Fcitx5-Rime) is a powerful, cross-platform input method engine, but its configuration experience relies heavily on manually authoring YAML patch files (`default.custom.yaml`, `<schema>.custom.yaml`, frontend YAML files) and running CLI tools (`plum`). Frontend settings panels—such as `fcitx5-rime`'s configuration screen—intentionally expose only minimal wrapper options, leaving everyday tasks like selecting/reordering Pinyin schemas, adjusting candidate page sizes, configuring `ascii_composer` modifier keys, and editing `key_binder` shortcuts entirely to manual text editing.

**Rime Desktop** is a lightweight, standalone, cross-platform visual configuration manager for Rime built with **Rust** and **Slint**.

### Design Goals
1. **Non-Intrusive & Frontend-Agnostic**: Operates directly on standard Rime user/shared data directories without forking or patching `fcitx5-rime`, `ibus-rime`, `Squirrel`, or `Weasel`.
2. **Patch-First & Preset-Safe**: Never mutates upstream `default.yaml` or `*.schema.yaml` files (keeping community configurations like `rime-ice` cleanly updatable). All user changes are persisted via Rime's `patch:` mechanism in `*.custom.yaml`.
3. **True Lightweight Native Desktop UX**: Single native binary with no bundled Chromium/WebView runtime, fast cold startup, low memory footprint, and crisp CJK text rendering.
4. **Safety by Default**: Preserves unmanaged hand-written keys in `default.custom.yaml`, understands Rime's `/+` list-append syntax, displays a live YAML preview & diff prior to writing, and creates automatic timestamped backups before modifying files.

---

## 2. High-Level Architecture

Rime Desktop follows a strict four-layer unidirectional architecture that separates UI rendering, application state, Rime domain logic, and OS/frontend integration.

```mermaid
flowchart TD
    subgraph UI["Presentation Layer (Slint Declarative UI)"]
        MainWin["MainWindow (Sidebar + Tab Views)"]
        SchemasView["Schemas Manager (Scan / Toggle / Reorder)"]
        GeneralView["General & ASCII Composer Settings"]
        KeysView["Key Binder Editor & Presets"]
        PreviewView["YAML Preview / Diff / Deploy Bar"]
    end

    subgraph App["Application & State Layer (Rust)"]
        Controller["AppController / State Store"]
        ViewModel["Slint Model Bridge (VecModel & Callbacks)"]
    end

    subgraph Domain["Core Domain Layer (Platform-Independent Rust)"]
        Scanner["SchemaRegistry (*.schema.yaml scanner)"]
        Resolver["EffectiveConfigResolver (default.yaml + default.custom.yaml)"]
        Patcher["YamlPatchEngine (Non-destructive patch merge & diff)"]
        Backup["BackupManager (Atomic write + timestamped .bak)"]
    end

    subgraph Platform["Platform Adapter Layer (OS & Frontend Integrations)"]
        Detector["ProfileDetector (Fcitx5 / IBus / Squirrel / Weasel)"]
        Deployer["DeployTrigger (D-Bus / CLI / Native Executable)"]
    end

    subgraph FS["Local Rime Data & Running IME"]
        UserDir["User Data Dir (default.custom.yaml, custom schemas)"]
        SharedDir["Shared Data Dir (/usr/share/rime-data, etc.)"]
        IME["Running Rime Frontend"]
    end

    UI <--> ViewModel
    ViewModel <--> Controller
    Controller --> Scanner
    Controller --> Resolver
    Controller --> Patcher
    Controller --> Backup
    Controller --> Detector
    Controller --> Deployer

    Scanner --> UserDir
    Scanner --> SharedDir
    Resolver --> UserDir
    Resolver --> SharedDir
    Patcher --> Backup
    Backup --> UserDir
    Deployer --> IME
```

---

## 3. Core Components & Responsibilities

### 3.1 Platform Adapter Layer (`src/platform.rs`)

Rime shares an identical YAML configuration format across platforms, differing only in **directory paths** and **how deployment/sync is triggered**. The platform layer encapsulates these differences behind a `RimeProfile` and `FrontendKind` abstraction:

| OS | Frontend | Default User Data Dir | Shared Data Dir(s) | Deploy Trigger | Sync Trigger |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **Linux** | Fcitx5 (`fcitx5-rime`) | `$XDG_DATA_HOME/fcitx5/rime` (`~/.local/share/fcitx5/rime`) | `/usr/share/rime-data`, `/usr/local/share/rime-data` | D-Bus `org.fcitx.Fcitx5` `/controller` `SetConfig("fcitx://config/addon/rime/deploy", "")` | D-Bus `SetConfig("fcitx://config/addon/rime/sync", "")` |
| **Linux** | IBus (`ibus-rime`) | `$XDG_CONFIG_HOME/ibus/rime` (`~/.config/ibus/rime`) | `/usr/share/rime-data` | `ibus-daemon` / `rime_deployer --build` | `rime_deployer --sync` |
| **macOS** | Squirrel (鼠须管) | `~/Library/Rime` | `/Library/Input Methods/Squirrel.app/Contents/SharedSupport` | `Squirrel --reload` | `Squirrel --sync` |
| **Windows** | Weasel (小狼毫) | `%APPDATA%\Rime` | `%ProgramFiles(x86)%\Rime\weasel-*\data` | `WeaselDeployer.exe /deploy` | `WeaselDeployer.exe /sync` |

Users can also point the application at any custom directory (e.g., a Git-tracked dotfiles repo or a portable Rime directory) for offline editing.

### 3.2 Schema Registry (`src/core/schema.rs`)

Rime schemas are distributed across both the user directory (e.g., `rime-ice` files installed into `~/.local/share/fcitx5/rime/`) and the system shared directory (`/usr/share/rime-data/`).

`SchemaRegistry::scan(user_dir, shared_dirs)`:
- Scans `*.schema.yaml` in user data dir first (higher precedence), then shared data dirs (deduplicating by `schema_id`).
- Parses the `schema:` metadata block (`schema_id`, `name`, `version`, `description`, `dependencies`).
- Marks each schema's origin (`User` vs `Shared`) so users can easily distinguish `rime-ice` schemas (e.g., `rime_ice`, `double_pinyin_flypy`) from bundled system schemas (e.g., `luna_pinyin`, `cangjie5`).

### 3.3 Effective Config Resolver (`src/core/config.rs`)

Rime computes runtime configuration by applying `default.custom.yaml`'s `patch:` map on top of `default.yaml`. The resolver mirrors this lookup semantics for managed fields:

1. Read `default.yaml` from `user_dir` (if present, as in `rime-ice`), falling back to `shared_dir/default.yaml`.
2. Read `default.custom.yaml` from `user_dir` (if present).
3. Resolve each managed setting by checking `patch` first (supporting both slash-delimited patch paths like `menu/page_size` and nested YAML maps like `menu: { page_size: 9 }`), then falling back to `default.yaml`, and finally built-in defaults.

#### Managed Settings in MVP
- **Schema List (`schema_list`)**: Ordered list of enabled `schema_id`s.
- **Menu (`menu/page_size`)**: Number of candidates per page (`1..=10`).
- **Switcher (`switcher/hotkeys`, `switcher/fold_options`)**: Schema switcher menu hotkeys (e.g., `F4`, `Control+grave`) and option-folding toggle.
- **ASCII Composer (`ascii_composer/good_old_caps_lock`, `ascii_composer/switch_key`)**: Behavior for `Caps_Lock`, `Shift_L`, `Shift_R`, `Control_L`, `Control_R` (`commit_code`, `commit_text`, `inline_ascii`, `clear`, `noop`, `set_ascii_mode`, `unset_ascii_mode`).
- **Key Binder Appends (`key_binder/bindings/+`)**: Additional key-binding rules (`when`, `accept`, and action `send` / `toggle` / `select`), preserving all base bindings in `default.yaml` (such as `rime-ice`'s numpad & default rules).

### 3.4 Non-Destructive YAML Patch Engine (`src/core/patch.rs`)

A common failure mode of naive config GUIs is wiping out hand-written custom settings when saving. `YamlPatchEngine` enforces three invariants:

1. **Preserve Unmanaged Keys**: Any top-level key outside `patch:` or any key inside `patch:` not managed by Rime Desktop (e.g., custom `punctuator/...`, `recognizer/...`, or user-defined patches) is preserved verbatim during merge.
2. **Path Normalization**: Supports reading both Rime slash-path notation (`menu/page_size: 9`) and nested maps (`menu: { page_size: 9 }`) while emitting clean, canonical Rime `patch:` YAML (`schema_list`, `menu/page_size`, `switcher/hotkeys`, `ascii_composer/...`, `key_binder/bindings/+`).
3. **Preview Diff & Atomic Backup**:
   - Before writing, the engine renders the target `default.custom.yaml` string and computes a line-level unified diff against the current on-disk file.
   - On save, the existing `default.custom.yaml` is copied to `<user_dir>/.rime-desktop-backups/default.custom.<timestamp>.yaml`, and the new contents are written via temp-file + atomic rename.

---

## 4. UI & Rendering Architecture (Slint)

### 4.1 Why Rust + Slint
- **Minimal Footprint**: Native binary (~3–15 MB depending on backend/renderer) with zero browser runtime overhead.
- **Single-Stack Build**: Rust backend + `.slint` declarative UI compiled directly into Rust via `slint-build` (no Node/npm/bundler toolchain required).
- **Desktop Maturity (Slint 1.19+)**: Built-in support for `TabWidget`, `ListView`, `ComboBox`, `SpinBox`, `Switch`, `CheckBox`, `LineEdit`, `FocusScope` keyboard event capture, `DragArea`/`DropArea`, `Tooltip`, and native theme backends.

### 4.2 Backend & CJK Rendering Strategy
- **Linux (KDE / Qt desktops)**: Slint's `backend-default` automatically uses the **Qt6 backend** when Qt6 is available at build time, providing authentic native widget styling, native Fontconfig CJK rendering, and native Fcitx5 IME integration.
- **Cross-Platform Standalone / Non-Qt Builds**: Uses `winit` paired with the **Skia** renderer (optional `skia` Cargo feature) or `FemtoVG`/`Software` fallback. For distribution builds on Windows/macOS/minimal Linux, **Skia** is recommended over FemtoVG to ensure crisp OS-native CJK font fallback (DirectWrite / CoreText / Fontconfig).
- **Custom Editable Lists**: Rather than forcing complex row interactions into `StandardTableView`, interactive lists (Schema Manager and Key Binder) are composed using `ListView` + custom `HorizontalLayout` row delegates with inline controls (toggles, up/down reorder buttons, action pickers, delete buttons).

### 4.3 Licensing Note
Slint is triple-licensed under **GPL-3.0-only**, **LicenseRef-Slint-Royalty-free-2.0** (free for desktop/mobile/web with attribution), and a commercial license. Rime Desktop adopts **GPL-3.0-or-later** to remain fully compatible with Slint's open-source license as well as the Fcitx5/Rime ecosystem.

---

## 5. Directory Structure

```text
rime-desktop/
├── Cargo.toml                  # Rust crate manifest & Slint features
├── build.rs                    # Compiles ui/*.slint via slint-build
├── README.md                   # Quickstart & build/run instructions
├── docs/
│   └── ARCHITECTURE.md         # This technical architecture document
├── src/
│   ├── main.rs                 # Entry point, Slint window & callback wiring
│   ├── platform.rs             # Cross-platform profile detection & deploy/sync triggers
│   └── core/
│       ├── mod.rs              # Core module exports
│       ├── schema.rs           # *.schema.yaml discovery & metadata parser
│       ├── config.rs           # Effective Rime configuration data model & loader
│       └── patch.rs            # Non-destructive default.custom.yaml merger, diff & atomic backup
└── ui/
    └── app.slint               # Slint declarative UI (Sidebar, Schemas, General, Keys, Preview)
```

---

## 6. Phased Roadmap

### Phase 1 — MVP Prototype (Current Implementation)
- [x] Cross-platform profile auto-detection (Fcitx5, IBus, Squirrel, Weasel) + manual directory switch.
- [x] Schema scanner (`user_dir` + `shared_dir`) with enable/disable toggles, search filter, and priority reordering.
- [x] Visual editor for `menu/page_size`, `switcher/hotkeys`, `switcher/fold_options`, and `ascii_composer` (`good_old_caps_lock` + modifier keys).
- [x] Visual editor for `key_binder/bindings/+` with one-click common presets (`-=`, `,.`, `Ctrl+n/p`, `Ctrl+f/b`, `[]`) and custom rule creation/deletion.
- [x] Live `default.custom.yaml` YAML preview + unified diff view + timestamped atomic backup.
- [x] One-click **Save & Deploy** and **Sync** wired to Fcitx5 D-Bus (Linux), Squirrel CLI (macOS), and WeaselDeployer (Windows).

### Phase 2 — Deep Frontend & Schema Support
- [ ] Frontend-specific config editors: `fcitx5.yaml` (`app_options`), `weasel.custom.yaml`, `squirrel.custom.yaml`.
- [ ] Per-schema `<schema>.custom.yaml` editor (default `switches` states, fuzzy pinyin toggles, translator options).
- [ ] Comment-preserving CST YAML patcher (retaining inline comments in hand-edited `*.custom.yaml`).
- [ ] Interactive key-capture widget inside `FocusScope` to record Rime key names directly from keyboard presses.
- [ ] Native Rust D-Bus transport (`zbus`) on Linux to remove CLI dependency on `gdbus`/`busctl`.

### Phase 3 — Package & Dictionary Ecosystem
- [ ] Built-in recipe manager for popular distributions (`rime-ice`, `oh-my-rime`, `rime-frost`) with Git/release update checks and safe diff upgrades.
- [ ] Personal dictionary (`custom_phrase.txt`, `*.dict.yaml`) search & table editor.
- [ ] Optional system tray integration for instant profile switching & deployment.
