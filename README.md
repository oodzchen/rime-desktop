# 裘钟 · Rime Desktop

A lightweight, cross-platform visual configuration manager for the **Rime** input method engine (Fcitx5-Rime, IBus-Rime, Squirrel, Weasel), built with **Rust** and **Slint**.

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for the full technical architecture and roadmap.

## MVP Features

- **Cross-Platform Profile Detection**: Automatically detects local Rime user & shared data directories across Linux (Fcitx5 / IBus), macOS (Squirrel), and Windows (Weasel), with support for custom directories.
- **Schema Manager**: Scans installed `*.schema.yaml` files across user and shared directories, displays localized names and origins (`User` / `Shared`), and supports enabling/disabling and priority reordering.
- **General & ASCII Composer**: Configures `menu/page_size`, `switcher/hotkeys`, `switcher/fold_options`, `good_old_caps_lock`, and modifier key behaviors (`Caps_Lock`, `Shift_L`, `Shift_R`, `Control_L`, `Control_R`).
- **Key Binder (`key_binder/bindings/+`)**: Manages additional key bindings with one-click presets (e.g., `-`/`=` paging, `,`/`.` paging, `Ctrl+n`/`p`, `Ctrl+f`/`b`) and custom rule editing without overwriting upstream `default.yaml` bindings.
- **Safe YAML Patching & One-Click Deploy**:
  - Preserves unmanaged keys inside `default.custom.yaml`.
  - Shows live generated YAML and a unified diff before saving.
  - Automatically backs up the existing `default.custom.yaml` under `.rime-desktop-backups/`.
  - Triggers immediate deployment (e.g., Fcitx5 D-Bus `fcitx://config/addon/rime/deploy`).

## Building & Running

```bash
cargo run --release
```

To build with the optional Skia renderer (recommended for standalone cross-platform binaries with native CJK font fallback):

```bash
cargo build --release --features skia
```

## License

Licensed under the **BSD 3-Clause License** ([LICENSE](LICENSE)), consistent with [Rime (librime)](https://github.com/rime/librime).
