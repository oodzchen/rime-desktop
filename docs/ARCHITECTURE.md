# Rime Desktop — Technical Architecture

## 1. Overview & Motivation

Rime (中州韵 / 小狼毫 / 鼠须管 / Fcitx5-Rime) is a powerful, cross-platform input method engine, but its configuration and schema management experience relies heavily on manually authoring YAML patch files (`default.custom.yaml`, `<schema>.custom.yaml`) and running shell-based CLI tools (`plum`). Frontend settings panels—such as `fcitx5-rime`'s configuration screen—intentionally expose only minimal wrapper options, leaving everyday tasks like switching active schemas, adjusting candidate counts, configuring `ascii_composer` modifier keys, editing `key_binder` shortcuts, and installing/updating community distributions (`rime-ice`, `oh-my-rime`, `rime_wanxiang`) to manual text editing and terminal workflows.

**Rime Desktop** is a lightweight, standalone, cross-platform visual configuration and package manager for Rime built with **Rust** and **Slint**.

### Design Goals
1. **Non-Intrusive & Frontend-Agnostic**: Operates directly on standard Rime user/shared data directories without forking or patching `fcitx5-rime`, `ibus-rime`, `Squirrel`, or `Weasel`.
2. **Clear Layer Boundary (Static Config vs. Runtime State)**: Focuses cleanly on persistent YAML configuration (changes that deterministically take effect upon deployment), avoiding fragile runtime hacks that fight with frontend tray toggles or `librime`'s `save_options` memory. Where official frontend RPCs exist (such as Fcitx5's `/rime` `SetSchema` / `GetCurrentSchema`), Rime Desktop integrates with them directly.
3. **Patch-First & Preset-Safe**: Never mutates upstream `default.yaml` or `*.schema.yaml` files (keeping community configurations like `rime-ice` cleanly updatable). All user edits are persisted via Rime's `patch:` mechanism in `*.custom.yaml`.
4. **True Lightweight Native Desktop UX**: Single native binary with no bundled Chromium/WebView runtime, fast cold startup, low memory footprint, OS-matched Simplified Chinese font family selection, and an integrated live IME test input box in the top header.
5. **Safety by Default**: Preserves unmanaged hand-written keys in `default.custom.yaml` and `<schema>.custom.yaml`, respects Rime's `/+` list-append syntax, and creates automatic timestamped backups under `.rime-desktop-backups/` before writing files.

---

## 2. High-Level Architecture

Rime Desktop follows a four-layer unidirectional architecture separating UI rendering, application state, platform-independent Rime domain logic, and OS/frontend adapters.

```mermaid
flowchart TD
    subgraph UI["Presentation Layer (Slint Declarative UI)"]
        SetupGate["First-Run Directory Onboarding Form"]
        TopBar["Top Bar (Title + Live IME Test Input)"]
        GeneralView["General Tab (Directory / Schema / Modifiers)"]
        KeysView["Key Bindings Tab (Key Capture + Target Dropdown + List)"]
        PackageView["Package Manager Tab (Planned: Browse / Install / Update)"]
        ActionBar["Bottom Action Bar (Reload / Save / Save & Deploy)"]
    end

    subgraph App["Application & State Layer (Rust)"]
        Controller["AppState & Callback Coordinator"]
        ViewModel["Slint Model Bridge (VecModel & Reactive Properties)"]
    end

    subgraph Domain["Core Domain Layer (Platform-Independent Rust)"]
        Scanner["SchemaRegistry (*.schema.yaml Scanner)"]
        Resolver["EffectiveConfigResolver (default.yaml + *.custom.yaml)"]
        Patcher["YamlPatchEngine (Non-Destructive Patch Merge)"]
        Backup["BackupManager (Atomic Write + Timestamped .bak)"]
        PkgMgr["RecipePackageEngine (Planned: plum-Compatible Native Manager)"]
    end

    subgraph Platform["Platform Adapter Layer (OS & Frontend Integrations)"]
        Detector["ProfileDetector (Fcitx5 / IBus / Squirrel / Weasel / Custom)"]
        FontDetect["CJKFontDetector (Fontconfig / CoreText / DirectWrite)"]
        Dialog["Native Directory Picker (rfd / XDG Portal / Cocoa / Win32)"]
        Deployer["DeployTrigger (D-Bus / CLI / Native Executable)"]
    end

    subgraph FS["Local Rime Data & Running IME"]
        UserDir["User Data Dir (default.custom.yaml, <schema>.custom.yaml, user.yaml)"]
        SharedDir["Shared Data Dir (/usr/share/rime-data, etc.)"]
        IME["Running Rime Frontend"]
    end

    UI <--> ViewModel
    ViewModel <--> Controller
    Controller --> Scanner
    Controller --> Resolver
    Controller --> Patcher
    Controller --> Backup
    Controller --> PkgMgr
    Controller --> Detector
    Controller --> FontDetect
    Controller --> Dialog
    Controller --> Deployer

    Scanner --> UserDir
    Scanner --> SharedDir
    Resolver --> UserDir
    Resolver --> SharedDir
    Patcher --> Backup
    PkgMgr --> Backup
    Backup --> UserDir
    Deployer --> IME
```

---

## 3. Core Components & Responsibilities

- **Platform Adapter Layer (`src/platform/`)**: OS-specific directory detection, CJK font matching, application settings persistence, deployment triggers, and Fcitx5 D-Bus integration (`fcitx5.rs`).

Rime shares an identical YAML configuration format across platforms, differing only in **directory paths**, **deployment triggers**, and **preferred CJK UI fonts**.

| OS | Frontend | Default User Data Dir | Shared Data Dir(s) | Deploy Trigger | Runtime Schema Sync |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **Linux** | Fcitx5 (`fcitx5-rime`) | `$XDG_DATA_HOME/fcitx5/rime` | `/usr/share/rime-data`, `/usr/local/share/rime-data` | D-Bus `org.fcitx.Fcitx5` `/controller` `SetConfig("fcitx://config/addon/rime/deploy", "")` | D-Bus `/rime` `GetCurrentSchema` / `SetSchema` |
| **Linux** | IBus (`ibus-rime`) | `$XDG_CONFIG_HOME/ibus/rime` | `/usr/share/rime-data` | `rime_deployer --build` | `user.yaml` |
| **macOS** | Squirrel (鼠须管) | `~/Library/Rime` | `/Library/Input Methods/Squirrel.app/Contents/SharedSupport` | `Squirrel --reload` | `user.yaml` |
| **Windows** | Weasel (小狼毫) | `%APPDATA%\Rime` | `%ProgramFiles(x86)%\Rime\weasel-*\data` | `WeaselDeployer.exe /deploy` | `user.yaml` |

- **First-Run Onboarding & Persistence**: On first launch (when `$XDG_CONFIG_HOME/rime-desktop/settings.yaml` is absent), the UI displays a clean, borderless centered directory selector. Auto-detected frontend paths are strictly read-only to prevent typos; selecting **Custom Directory** unlocks manual editing and exposes a native **Browse** button (`rfd` using XDG Desktop Portal on Linux Wayland, Cocoa on macOS, and Win32 on Windows). Once confirmed, settings are persisted and the full interface loads.
- **CJK Font Family Detection**: To avoid `fontique` falling back to Japanese glyphs under non-`zh` locales (e.g., `LANG=en_DK.UTF-8` with `NotoSansCJK-VF.ttc`), `detect_cjk_font_family()` queries `fc-match -f '%{family}' :lang=zh-cn` on Linux (`PingFang SC` on macOS, `Microsoft YaHei UI` on Windows) and binds it to `MainWindow.default-font-family`.

### 3.2 Schema Registry (`src/core/schema.rs`)

`scan_schemas(user_dir, shared_dirs, preferred_ids)`:
- Scans `*.schema.yaml` in `user_dir` first (higher precedence), then `shared_dirs` (deduplicated by `schema_id`).
- Extracts `schema/schema_id` and `schema/name` resiliently by isolating the `schema:` block, falling back to a built-in table of common Chinese schema names (`rime_ice`, `double_pinyin_flypy`, `double_pinyin`, `luna_pinyin_simp`, `wanxiang`, etc.).
- Orders active/configured schemas first, main user schemas next, shared schemas after, and internal auxiliary schemas (`melt_eng`, `radical_pinyin`, `*_reverse`, `*_abbrev*`) last.
- Strips parenthetical suffixes and disambiguates duplicate names cleanly.

### 3.3 Effective Config Resolver (`src/core/config.rs`)

Mirrors Rime's configuration layering (`default.yaml` baseline + `default.custom.yaml` `patch:` + `<active_schema>.custom.yaml`):

#### Currently Managed Static Settings (MVP)
- **Active Schema**: Resolved from Fcitx5 D-Bus `GetCurrentSchema` (if running) → `user.yaml` `var/previously_selected_schema` → `schema_list[0]`. Changing it promotes the selected `schema_id` to index 0 of `patch/schema_list` without dropping existing schemas, updates `user.yaml`, and polls Fcitx5 D-Bus post-deploy to switch the live session immediately.
- **Menu (`menu/page_size`)**: Candidate count per page (`1..=10`).
- **Switcher (`switcher/hotkeys`)**: Configured via interactive `KeyCaptureButton`.
- **Digit Separator Punctuation (`punctuator/digit_separators` / `digit_separator_action`)**: Controls whether `,`, `.`, `:` entered between digits commit directly as ASCII (e.g., `3.14`, `10:30`).
- **Candidate Pinyin Spelling Hints (`translator/spelling_hints` & `translator/always_show_comments`)**: Stored in `<active_schema>.custom.yaml`, allowing users of `rime-ice` and double-pinyin schemas to cleanly toggle full-pinyin candidate annotations on or off.
- **ASCII Composer (`ascii_composer/good_old_caps_lock`, `ascii_composer/switch_key`)**: Modifier behaviors for `Caps_Lock`, `Shift_L`, `Shift_R`, `Control_L`, `Control_R`.
- **Key Binder Appends (`key_binder/bindings/+`)**: Captured via interactive `KeyCaptureButton` (`FocusScope` translating Slint `Key` events + modifiers into canonical Rime keysyms) with dynamic localized target dropdowns (`send` / `toggle` / `select`).

### 3.4 Non-Destructive YAML Patch Engine (`src/core/patch.rs`)

1. **Preserve Unmanaged Keys**: Any key outside `patch:` or unmanaged key inside `patch:` (e.g., custom `punctuator`, `recognizer`, `emoji_suggestion`) is preserved verbatim.
2. **Never Lock Runtime Switches**: Rime Desktop deliberately avoids writing `switches/@N/reset` entries for runtime tray toggles (`ascii_punct`, `traditionalization`, `full_shape`, `search_single_char`), preserving Rime's native `switcher/save_options` behavior.
3. **Atomic Write with Backup**: Existing files are copied to `<user_dir>/.rime-desktop-backups/<stem>.<YYYYMMDD-HHMMSS>.yaml` before temp-file + atomic `rename()`.

---

## 4. UI & Rendering Architecture (Slint)

- **Declarative Native UI (`ui/`)**: Built with Slint 1.19 (`std-widgets.slint` + modular `ui/types.slint`, `ui/components/common.slint`, and per-tab views under `ui/views/`), using a unified `control-height: 32px` across all buttons, inputs, comboboxes, and spinboxes, and subtle hairline borders (`Palette.border.transparentize(0.6)`).
- **Live IME Test Box**: Right-aligned 30%-width `LineEdit` in the top bar for immediately testing schema, punctuation, candidate count, and keybinding changes right inside the app.
- **Rendering & Binary Footprint**:
  - Default release builds bundle `winit` + `femtovg` + `software` fallback + `accessibility` + `system-tray` with zero Qt/GTK/WebView runtime dependencies (~22 MB unoptimized-for-size, ~14–16 MB with `opt-level = "z"`, `lto = "fat"`, `panic = "abort"`).
  - Optional `--features skia` enables the Skia renderer for enhanced CJK subpixel/hinting fidelity where desired.
- **Licensing**: Licensed under **BSD-3-Clause** (see `Cargo.toml` and `LICENSE`).

---

## 5. Schema & Recipe Package Management (`plum`-Compatible Native Engine)

A core goal for Rime Desktop is providing graphical installation, upgrading, and clean removal of community Rime schemas, dictionaries, and language models (e.g., `rime-ice`, `oh-my-rime`, `rime_wanxiang`, official `rime/*`).

### 5.1 Architectural Decision: Native Rust Engine vs. Wrapping `plum`

**Decision: Implement a native Rust package manager that is protocol-compatible with `plum`'s `recipe.yaml` format, rather than bundling or shelling out to `plum` (`rime-install`).**

| Aspect | Wrapping `plum` Shell Scripts | Native Rust Engine (`recipe.yaml`-Compatible) |
| :--- | :--- | :--- |
| **Cross-Platform Portability** | Depends on `bash`, `git`, `curl`, `sed`, `awk`; broken out-of-the-box on Windows without Git Bash/MSYS2 | Pure Rust HTTP + ZIP/archive extraction; **zero external dependencies** (not even `git`) on Linux, macOS, and Windows |
| **GUI Progress & Network UX** | Hard to extract structured progress, cancellation, or error diagnostics from shell stdout | Native byte-level download progress, instant cancellation, configurable proxy & mirror prefixes |
| **Ecosystem Compatibility** | Native `plum` format | Directly consumes standard `owner/repo` + `recipe.yaml` / `*.recipe.yaml` from existing Rime repositories |
| **Binary Assets (Grammar Models)** | Awkward under git-clone workflow | First-class support for GitHub Release assets (e.g., `.gram` language models) |
| **Lifecycle Safety & Uninstall** | No file ownership tracking; cannot cleanly uninstall or detect modified user files | Local manifest tracks every installed file and its SHA-256 hash, enabling **clean uninstall, safe conflict protection, and rollback** |
| **YAML Patching** | Relies on Perl/sed string hacks | Directly reuses Rime Desktop's non-destructive `YamlPatchEngine` (`src/core/patch.rs`) |

### 5.2 Supported Recipe Protocol

Rime Desktop supports the standard `plum` recipe schema (`recipe.yaml` and `others/recipes/*.recipe.yaml`):

```yaml
recipe:
  Rx: all
  args:
    - schema=rime_ice
  description: Full schema and dictionary bundle
install_files: >-
  cn_dicts/*.*
  en_dicts/*.*
  opencc/*.*
  lua/*.*
  rime_ice.schema.yaml
  default.yaml
patch_files:
  default.custom.yaml:
    schema_list/@next:
      schema: rime_ice
```

In addition, curated registry entries may declare **Release Assets** for large binary artifacts (such as Wanxiang/Rime-Ice `.gram` grammar models) hosted on GitHub Releases:

```yaml
id: rime-ice-grammar
name: 万象语法模型
source:
  type: github_release
  repo: amzxyz/RIME-LMDG
  asset_pattern: "wanxiang-lts-zh-hans.gram"
install_path: "wanxiang-lts-zh-hans.gram"
```

### 5.3 Package Engine Component Design

```mermaid
flowchart LR
    UI["Package Manager UI\n(Catalog / Installed / Updates)"] --> Mgr["PackageManager"]
    Mgr --> Reg["RecipeRegistry\n(Built-in Catalog + Custom owner/repo)"]
    Mgr --> Fetch["ArchiveFetcher\n(HTTP + Mirror/Proxy + ZIP Extract)"]
    Mgr --> Parser["RecipeParser\n(recipe.yaml + glob + patch_files)"]
    Mgr --> Tx["InstallTransaction\n(Hash Check + Backup + Atomic Copy)"]
    Tx --> Manifest[".rime-desktop-packages.yaml\n(Installed Versions & File SHA-256)"]
    Tx --> Patcher["YamlPatchEngine\n(Apply patch_files safely)"]
    Tx --> UserDir["Rime User Directory"]
    Mgr --> Deploy["DeployTrigger\n(Auto-deploy after install/update/uninstall)"]
```

#### Layer 1: `RecipeRegistry` (`src/core/packages/registry.rs`)
- Ships a small, curated built-in catalog of high-quality community distributions (e.g., `iDvel/rime-ice`, `Mintimate/oh-my-rime`, `amzxyz/rime_wanxiang`, grammar language models, and official `rime/*` schemas).
- Supports ad-hoc custom recipes entered by users as `owner/repo` or `owner/repo:path/to/recipe`.

#### Layer 2: `ArchiveFetcher` (`src/core/packages/fetcher.rs`)
- Fetches repository snapshots via GitHub archive URLs (`https://github.com/<owner>/<repo>/archive/refs/heads/<branch>.zip` or tag archives) and Release assets via GitHub Releases API, avoiding any dependency on a local `git` installation.
- Supports configurable **mirror prefix** (critical for Mainland China network reliability) and system/custom HTTP proxy settings.
- Extracts archives into an isolated staging directory (`<cache_dir>/rime-desktop/staging/<pkg>`) with streaming progress callbacks and cooperative cancellation tokens.

#### Layer 3: `InstallTransaction` & Local Package Manifest (`src/core/packages/manifest.rs`)
Persists installed package metadata in `<user_dir>/.rime-desktop-packages.yaml`:

```yaml
packages:
  - id: iDvel/rime-ice
    recipe: all
    version: "2026-03-08"          # release tag or commit SHA
    installed_at: "2026-11-29T14:00:00+08:00"
    files:
      - path: rime_ice.schema.yaml
        sha256: "a1b2c3..."
      - path: custom_phrase.txt
        sha256: "d4e5f6..."
        preserve_if_modified: true
```

#### Safety Invariants for Install / Upgrade / Uninstall
1. **Protect User-Modified Files**: Before overwriting any target file during install/upgrade, compute its current on-disk SHA-256 and compare it against the manifest's recorded hash:
   - Unchanged since last install → safely replace with the new version.
   - Modified by the user (especially `custom_phrase.txt` or `*.custom.yaml`) → back up to `.rime-desktop-backups/` and either skip (preserving user edits by default for user-data files) or prompt before overwriting.
2. **Orphan Cleanup on Upgrade**: Files present in the old manifest's `files` list that are removed in the new recipe version are deleted only if their on-disk hash still matches the old manifest (never deleting user-edited files).
3. **Clean Uninstall**: Removes only files exclusively owned by the uninstalled package whose on-disk hash matches the manifest (or backs up modified ones), cleans empty subdirectories, removes the manifest entry, and triggers Rime deployment.
4. **Atomic Rollback**: If any error occurs mid-transaction (e.g., disk full or invalid YAML), partially copied files are rolled back from the backup directory.

---

## 6. Directory Structure

```text
rime-desktop/
├── Cargo.toml                  # Rust crate manifest & Slint features
├── build.rs                    # Compiles ui/app.slint via slint-build
├── README.md                   # Quickstart & build/run instructions
├── docs/
│   └── ARCHITECTURE.md         # This technical architecture document
├── packaging/
│   ├── rime-desktop.desktop    # Linux Freedesktop desktop launcher
│   └── install.sh              # User-local Linux install script
├── src/
│   ├── main.rs                 # Minimal binary entrypoint (--inspect / --setup / GUI)
│   ├── app/
│   │   ├── mod.rs              # Application bootstrap & CLI inspect runner
│   │   ├── state.rs            # AppState, persistence orchestration & lazy advanced cache
│   │   ├── viewmodel.rs        # Slint global state projection & static option injection
│   │   ├── worker.rs           # Background deploy & package worker tasks
│   │   ├── keymap.rs           # Slint key event -> canonical Rime keysym mapper
│   │   └── controllers/        # Per-view UI callback coordinators (setup/general/keys/packages/advanced)
│   ├── platform/
│   │   ├── mod.rs              # Cross-platform profile/font detection & deploy triggers
│   │   ├── app_settings.rs     # App settings persistence (settings.yaml)
│   │   └── fcitx5.rs           # Fcitx5 D-Bus helper & generation-guarded post-deploy sync
│   └── core/
│       ├── mod.rs              # Core module exports
│       ├── types.rs            # Platform-independent domain value types
│       ├── yaml_io.rs          # Atomic file writes, backup, lenient YAML parser & CustomPatchDoc
│       ├── schema.rs           # Streaming *.schema.yaml discovery & localized name resolver
│       ├── config.rs           # Effective static Rime configuration, frontend style & option truth tables
│       ├── patch.rs            # Non-destructive *.custom.yaml / user.yaml patcher
│       ├── advanced/           # Full-field form discovery, flattening, controls, i18n & save
│       └── packages/           # plum-compatible package registry, fetcher, parser & atomic transaction
└── ui/
    ├── app.slint               # Top-level MainWindow shell & global re-exports
    ├── types.slint             # Shared structs, enums, Theme & per-tab Slint globals
    ├── components/
    │   └── common.slint        # Reusable UI primitives (NavItem, KeyCaptureButton, BinaryRadio, FormRow, ModalDialog)
    └── views/                  # Per-tab views (setup, general, keys, packages, advanced, about)
```

---

## 7. Phased Roadmap

### Phase 1 — Static Config Manager MVP (Completed)
- [x] First-run centered directory onboarding gate with persisted app settings (`settings.yaml`).
- [x] Cross-platform profile detection (Fcitx5, IBus, Squirrel, Weasel) with read-only scanned paths and native folder picker (`rfd`) for custom directories.
- [x] Automatic `*.schema.yaml` discovery and active schema switching (with Fcitx5 D-Bus `SetSchema` verification).
- [x] Visual editors for `menu/page_size`, `switcher/hotkeys` (key capture), `punctuator/digit_separators`, `translator/spelling_hints` (`rime-ice` candidate annotations), and `ascii_composer` modifiers.
- [x] Interactive `KeyCaptureButton` and localized target dropdown for `key_binder/bindings/+`.
- [x] Top-bar live IME test input box and OS-matched Simplified Chinese font family detection.
- [x] Automatic timestamped backups under `.rime-desktop-backups/` and one-click **Save & Deploy**.

### Phase 2 — `plum`-Compatible Package & Recipe Manager (Completed)
- [x] Implement `src/core/packages/` (`RecipeRegistry`, `ArchiveFetcher`, `RecipeParser`, `InstallTransaction`, `.rime-desktop-packages.yaml`).
- [x] Add a **Packages (方案库)** navigation tab with curated distributions (`rime-ice`, `oh-my-rime`, `rime_wanxiang`, language models) and custom `owner/repo` input.
- [x] Support mirror/proxy configuration, download progress bars, cancellation, one-click update checks, and clean uninstall.

### Phase 3 — Frontend Extensions & Ecosystem Polish
- [x] Frontend-specific static config editors: `weasel.custom.yaml`, `squirrel.custom.yaml`, `ibus_rime.custom.yaml`, plus full-field Advanced YAML editor (`src/core/advanced/`).
- [ ] Comment-preserving CST YAML patcher (retaining inline comments in hand-edited `*.custom.yaml`).
- [ ] Personal dictionary (`custom_phrase.txt`, `*.dict.yaml`) search & table editor.
- [x] Release size optimization (`lto = "thin"`, `strip = true`, `codegen-units = 1`) and CI cross-platform builds (Linux, macOS, Windows).
- [ ] Optional upstream D-Bus runtime option API integration for `fcitx5-rime` (`GetOption` / `SetOption` / `OptionChanged`) when available.
