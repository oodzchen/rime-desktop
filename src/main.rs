mod core;
mod platform;

use crate::core::config::{
    load_effective_config, load_spelling_hints, target_label_zh, targets_for_action_kind,
    KeyBindingRule, RimeConfigState, ASCII_SWITCH_ACTIONS, CAPS_LOCK_ACTIONS,
    KEY_BINDER_ACTION_KINDS, KEY_BINDER_WHEN,
};
use crate::core::patch::{
    render_custom_yaml, render_schema_spelling_hints_yaml, save_custom_yaml,
    save_previously_selected_schema, save_yaml_with_backup,
};
use crate::core::schema::{scan_schemas, SchemaEntry};
use crate::platform::{
    deploy_profile, detect_cjk_font_family, detect_profiles, expand_user_path,
    load_saved_app_config, query_active_schema_runtime, resolve_profile_for_dir, save_app_config,
    select_active_schema_after_deploy, FrontendKind, RimeProfile, SavedAppConfig,
};
use slint::platform::Key;
use slint::{ModelRc, SharedString, VecModel};
use std::cell::RefCell;
use std::fs;
use std::rc::Rc;

slint::include_modules!();

struct PersistResult {
    profile: RimeProfile,
    schema_override: Option<String>,
}

struct AppState {
    detected_profiles: Vec<RimeProfile>,
    active_profile: Option<RimeProfile>,
    discovered_schemas: Vec<SchemaEntry>,
    config: RimeConfigState,
    initial_active_schema: String,
    initial_spelling_hints: bool,
    existing_custom_raw: Option<String>,
}

impl AppState {
    fn new(force_setup: bool) -> Self {
        let detected_profiles = detect_profiles();
        let active_profile = if force_setup {
            None
        } else {
            load_saved_app_config().and_then(|saved| {
                if saved.user_dir.is_dir() {
                    let mut prof = resolve_profile_for_dir(saved.user_dir, &detected_profiles);
                    prof.frontend = saved.frontend;
                    Some(prof)
                } else {
                    None
                }
            })
        };

        let mut state = Self {
            detected_profiles,
            active_profile,
            discovered_schemas: Vec::new(),
            config: RimeConfigState::default(),
            initial_active_schema: String::new(),
            initial_spelling_hints: true,
            existing_custom_raw: None,
        };

        if state.active_profile.is_some() {
            state.reload_active_profile();
        }
        state
    }

    fn reload_active_profile(&mut self) {
        let Some(profile) = self.active_profile.clone() else {
            return;
        };
        self.config = load_effective_config(&profile.user_dir, &profile.shared_dirs);
        if let Some(live_schema) = query_active_schema_runtime(&profile) {
            if self.config.active_schema != live_schema {
                self.config.active_schema = live_schema.clone();
                self.config.show_spelling_hints =
                    load_spelling_hints(&profile.user_dir, &profile.shared_dirs, &live_schema);
            }
        }
        let custom_path = profile.user_dir.join("default.custom.yaml");
        self.existing_custom_raw = fs::read_to_string(custom_path).ok();

        let mut preferred = Vec::new();
        if !self.config.active_schema.is_empty() {
            preferred.push(self.config.active_schema.clone());
        }
        for id in &self.config.schema_list {
            if !preferred.contains(id) {
                preferred.push(id.clone());
            }
        }
        self.discovered_schemas = scan_schemas(&profile.user_dir, &profile.shared_dirs, &preferred);
        if self.config.active_schema.is_empty() {
            if let Some(first) = self.discovered_schemas.first() {
                self.config.active_schema = first.schema_id.clone();
                self.config.show_spelling_hints = load_spelling_hints(
                    &profile.user_dir,
                    &profile.shared_dirs,
                    &self.config.active_schema,
                );
            }
        }
        self.initial_active_schema = self.config.active_schema.clone();
        self.initial_spelling_hints = self.config.show_spelling_hints;
    }

    fn rendered_yaml(&self) -> String {
        render_custom_yaml(self.existing_custom_raw.as_deref(), &self.config)
    }

    fn has_unsaved_changes(&self) -> bool {
        if self.config.active_schema != self.initial_active_schema
            || self.config.show_spelling_hints != self.initial_spelling_hints
        {
            return true;
        }
        let old = self.existing_custom_raw.as_deref().unwrap_or("");
        let new = self.rendered_yaml();
        old.trim() != new.trim()
    }

    fn preset_index_for_active(&self) -> i32 {
        if let Some(active) = &self.active_profile {
            if let Some(idx) = self
                .detected_profiles
                .iter()
                .position(|p| p.user_dir == active.user_dir)
            {
                return idx as i32;
            }
            return self.detected_profiles.len() as i32;
        }
        0
    }

    fn is_custom_index(&self, idx: i32) -> bool {
        (idx as usize) >= self.detected_profiles.len()
    }

    fn active_schema_index(&self) -> i32 {
        self.discovered_schemas
            .iter()
            .position(|s| s.schema_id == self.config.active_schema)
            .unwrap_or(0) as i32
    }

    fn persist_all(&mut self) -> Result<PersistResult, String> {
        let Some(profile) = self.active_profile.clone() else {
            return Err("未选择配置目录".to_string());
        };
        let active_schema = self.config.active_schema.clone();
        let schema_changed = active_schema != self.initial_active_schema;
        let hints_changed = self.config.show_spelling_hints != self.initial_spelling_hints;

        let content = self.rendered_yaml();
        let default_changed =
            self.existing_custom_raw.as_deref().unwrap_or("").trim() != content.trim();
        if default_changed {
            save_custom_yaml(&profile.user_dir, &content)?;
            self.existing_custom_raw = Some(content);
        }

        if hints_changed && !active_schema.is_empty() {
            let schema_custom_name = format!("{active_schema}.custom.yaml");
            let existing_schema_raw =
                fs::read_to_string(profile.user_dir.join(&schema_custom_name)).ok();
            let schema_yaml = render_schema_spelling_hints_yaml(
                existing_schema_raw.as_deref(),
                self.config.show_spelling_hints,
            );
            save_yaml_with_backup(&profile.user_dir, &schema_custom_name, &schema_yaml)?;
        }

        if schema_changed {
            if let Err(e) = save_previously_selected_schema(&profile.user_dir, &active_schema) {
                eprintln!("{e}");
            }
        }

        self.initial_active_schema = active_schema.clone();
        self.initial_spelling_hints = self.config.show_spelling_hints;
        self.config.schema_modified = false;

        Ok(PersistResult {
            profile,
            schema_override: if schema_changed {
                Some(active_schema)
            } else {
                None
            },
        })
    }
}

fn find_option_index(options: &[&str], value: &str) -> i32 {
    options.iter().position(|&o| o == value).unwrap_or(0) as i32
}

fn when_label_zh(when: &str) -> String {
    match when {
        "has_menu" => "有候选菜单时".to_string(),
        "composing" => "输入编码时".to_string(),
        "paging" => "翻页状态时".to_string(),
        "always" => "始终生效".to_string(),
        other => other.to_string(),
    }
}

fn action_label_zh(kind: &str, value: &str) -> String {
    let prefix = match kind {
        "send" => "发送按键",
        "toggle" => "切换开关",
        "select" => "切换方案",
        other => other,
    };
    let target = target_label_zh(kind, value);
    format!("{prefix}：{target}")
}

fn sync_target_dropdown(ui: &MainWindow, kind_index: i32) {
    let kind = KEY_BINDER_ACTION_KINDS
        .get(kind_index as usize)
        .copied()
        .unwrap_or("send");
    let labels: Vec<SharedString> = targets_for_action_kind(kind)
        .iter()
        .map(|&(_, label)| label.into())
        .collect();
    ui.set_target_value_options(ModelRc::new(VecModel::from(labels)));
    ui.set_new_binding_target_index(0);
}

/// Converts a Slint KeyEvent payload into a canonical Rime key name.
fn format_rime_key(
    text: &str,
    control: bool,
    shift: bool,
    alt: bool,
    meta: bool,
) -> Option<String> {
    let mut chars = text.chars();
    let ch = chars.next()?;
    if chars.next().is_some() {
        return None;
    }

    let modifier_chars = [
        char::from(Key::Shift),
        char::from(Key::ShiftR),
        char::from(Key::Control),
        char::from(Key::ControlR),
        char::from(Key::Alt),
        char::from(Key::AltGr),
        char::from(Key::Meta),
        char::from(Key::MetaR),
        char::from(Key::CapsLock),
    ];
    if modifier_chars.contains(&ch) {
        return None;
    }

    let mut effective_shift = shift;
    let key_name: String = if ch == char::from(Key::Backtab) {
        effective_shift = true;
        "Tab".to_string()
    } else if ch == char::from(Key::Backspace) {
        "BackSpace".to_string()
    } else if ch == char::from(Key::Tab) {
        "Tab".to_string()
    } else if ch == char::from(Key::Return) {
        "Return".to_string()
    } else if ch == char::from(Key::Escape) {
        "Escape".to_string()
    } else if ch == char::from(Key::Delete) {
        "Delete".to_string()
    } else if ch == char::from(Key::Space) {
        "space".to_string()
    } else if ch == char::from(Key::UpArrow) {
        "Up".to_string()
    } else if ch == char::from(Key::DownArrow) {
        "Down".to_string()
    } else if ch == char::from(Key::LeftArrow) {
        "Left".to_string()
    } else if ch == char::from(Key::RightArrow) {
        "Right".to_string()
    } else if ch == char::from(Key::PageUp) {
        "Page_Up".to_string()
    } else if ch == char::from(Key::PageDown) {
        "Page_Down".to_string()
    } else if ch == char::from(Key::Home) {
        "Home".to_string()
    } else if ch == char::from(Key::End) {
        "End".to_string()
    } else if ch == char::from(Key::Insert) {
        "Insert".to_string()
    } else if ch == char::from(Key::F1) {
        "F1".to_string()
    } else if ch == char::from(Key::F2) {
        "F2".to_string()
    } else if ch == char::from(Key::F3) {
        "F3".to_string()
    } else if ch == char::from(Key::F4) {
        "F4".to_string()
    } else if ch == char::from(Key::F5) {
        "F5".to_string()
    } else if ch == char::from(Key::F6) {
        "F6".to_string()
    } else if ch == char::from(Key::F7) {
        "F7".to_string()
    } else if ch == char::from(Key::F8) {
        "F8".to_string()
    } else if ch == char::from(Key::F9) {
        "F9".to_string()
    } else if ch == char::from(Key::F10) {
        "F10".to_string()
    } else if ch == char::from(Key::F11) {
        "F11".to_string()
    } else if ch == char::from(Key::F12) {
        "F12".to_string()
    } else {
        match ch {
            'a'..='z' => ch.to_string(),
            'A'..='Z' => {
                if control || alt || meta || effective_shift {
                    ch.to_ascii_lowercase().to_string()
                } else {
                    ch.to_string()
                }
            }
            '0'..='9' => ch.to_string(),
            '-' => "minus".to_string(),
            '=' => "equal".to_string(),
            ',' => "comma".to_string(),
            '.' => "period".to_string(),
            '/' => "slash".to_string(),
            '\\' => "backslash".to_string(),
            ';' => "semicolon".to_string(),
            '\'' => "apostrophe".to_string(),
            '[' => "bracketleft".to_string(),
            ']' => "bracketright".to_string(),
            '`' => "grave".to_string(),
            '!' => "exclam".to_string(),
            '@' => "at".to_string(),
            '#' => "numbersign".to_string(),
            '$' => "dollar".to_string(),
            '%' => "percent".to_string(),
            '^' => "asciicircum".to_string(),
            '&' => "ampersand".to_string(),
            '*' => "asterisk".to_string(),
            '(' => "parenleft".to_string(),
            ')' => "parenright".to_string(),
            '_' => "underscore".to_string(),
            '+' => "plus".to_string(),
            '<' => "less".to_string(),
            '>' => "greater".to_string(),
            '?' => "question".to_string(),
            ':' => "colon".to_string(),
            '"' => "quotedbl".to_string(),
            '{' => "braceleft".to_string(),
            '}' => "braceright".to_string(),
            '|' => "bar".to_string(),
            '~' => "asciitilde".to_string(),
            _ => return None,
        }
    };

    let mut parts = Vec::new();
    if control {
        parts.push("Control");
    }
    if effective_shift {
        parts.push("Shift");
    }
    if alt {
        parts.push("Alt");
    }
    if meta {
        parts.push("Super");
    }
    parts.push(&key_name);
    Some(parts.join("+"))
}

fn sync_all_widgets(ui: &MainWindow, st: &AppState) {
    if let Some(profile) = &st.active_profile {
        let dir_str = profile.user_dir.to_string_lossy().to_string();
        let idx = st.preset_index_for_active();
        ui.set_dir_input(dir_str.into());
        ui.set_selected_preset_index(idx);
        ui.set_is_custom_dir(st.is_custom_index(idx));
        ui.set_directory_configured(true);
    } else {
        ui.set_directory_configured(false);
        if let Some(first) = st.detected_profiles.first() {
            ui.set_selected_preset_index(0);
            ui.set_is_custom_dir(false);
            ui.set_dir_input(first.user_dir.to_string_lossy().to_string().into());
        } else {
            ui.set_selected_preset_index(0);
            ui.set_is_custom_dir(true);
            ui.set_dir_input(SharedString::default());
        }
    }

    let schema_labels: Vec<SharedString> = st
        .discovered_schemas
        .iter()
        .map(|s| s.display_name.clone().into())
        .collect();
    ui.set_schema_options(ModelRc::new(VecModel::from(schema_labels)));
    ui.set_active_schema_index(st.active_schema_index());

    ui.set_page_size(st.config.page_size);
    ui.set_switcher_hotkey(st.config.primary_switcher_hotkey().into());
    ui.set_capturing_switcher_hotkey(false);
    ui.set_opt_digit_separator_ascii(st.config.digit_separator_ascii);
    ui.set_opt_spelling_hints(st.config.show_spelling_hints);

    ui.set_good_old_caps_lock(st.config.good_old_caps_lock);
    ui.set_caps_lock_index(find_option_index(CAPS_LOCK_ACTIONS, &st.config.caps_lock));
    ui.set_shift_l_index(find_option_index(ASCII_SWITCH_ACTIONS, &st.config.shift_l));
    ui.set_shift_r_index(find_option_index(ASCII_SWITCH_ACTIONS, &st.config.shift_r));
    ui.set_control_l_index(find_option_index(ASCII_SWITCH_ACTIONS, &st.config.control_l));
    ui.set_control_r_index(find_option_index(ASCII_SWITCH_ACTIONS, &st.config.control_r));

    sync_bindings_and_dirty(ui, st);
}

fn sync_bindings_and_dirty(ui: &MainWindow, st: &AppState) {
    let binding_rows: Vec<KeyBindingRow> = st
        .config
        .extra_bindings
        .iter()
        .map(|b| KeyBindingRow {
            when_label: when_label_zh(&b.when).into(),
            accept: b.accept.clone().into(),
            action_label: action_label_zh(&b.action_kind, &b.action_value).into(),
        })
        .collect();
    ui.set_key_bindings(ModelRc::new(VecModel::from(binding_rows)));
    ui.set_has_unsaved_changes(st.has_unsaved_changes());
}

fn run_inspect_cli() {
    let detected = detect_profiles();
    if let Some(first) = detected.first() {
        let cfg = load_effective_config(&first.user_dir, &first.shared_dirs);
        println!("当前方案: {}", cfg.active_schema);
        println!("每页候选数: {}", cfg.page_size);
        println!("方案选单快捷键: {}", cfg.primary_switcher_hotkey());
        println!(
            "数字后标点直出: {}, 候选词拼音提示: {}",
            cfg.digit_separator_ascii, cfg.show_spelling_hints
        );
    }
}

fn main() -> Result<(), slint::PlatformError> {
    if std::env::args().any(|a| a == "--inspect") {
        run_inspect_cli();
        return Ok(());
    }
    let force_setup = std::env::args().any(|a| a == "--setup");

    let ui = MainWindow::new()?;
    ui.set_app_font_family(detect_cjk_font_family().into());
    let state = Rc::new(RefCell::new(AppState::new(force_setup)));

    {
        let st = state.borrow();
        let mut labels: Vec<SharedString> = st
            .detected_profiles
            .iter()
            .map(|p| p.label.clone().into())
            .collect();
        labels.push("自定义目录".into());
        ui.set_preset_labels(ModelRc::new(VecModel::from(labels)));
        sync_target_dropdown(&ui, 0);
        sync_all_widgets(&ui, &st);
    }

    // Preset combobox selection
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_preset_selected(move |idx| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let st = state.borrow();
            let is_custom = st.is_custom_index(idx);
            ui.set_is_custom_dir(is_custom);
            if let Some(profile) = st.detected_profiles.get(idx as usize) {
                ui.set_dir_input(profile.user_dir.to_string_lossy().to_string().into());
            }
            ui.set_setup_error(SharedString::default());
        });
    }

    // Native directory picker
    {
        let ui_weak = ui.as_weak();
        ui.on_browse_directory_clicked(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let current_text = ui.get_dir_input().trim().to_string();
            let initial_dir = if !current_text.is_empty() {
                let p = expand_user_path(&current_text);
                if p.is_dir() {
                    Some(p)
                } else {
                    dirs::home_dir()
                }
            } else {
                dirs::home_dir()
            };

            let ui_handle = ui.as_weak();
            std::thread::spawn(move || {
                let mut dialog = rfd::FileDialog::new().set_title("选择 Rime 配置目录");
                if let Some(dir) = initial_dir {
                    dialog = dialog.set_directory(dir);
                }
                if let Some(picked) = dialog.pick_folder() {
                    let path_str = picked.to_string_lossy().to_string();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = ui_handle.upgrade() {
                            ui.set_dir_input(path_str.into());
                            ui.set_setup_error(SharedString::default());
                        }
                    });
                }
            });
        });
    }

    // Save chosen directory & reload
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_apply_directory_clicked(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let raw_dir = ui.get_dir_input().trim().to_string();
            if raw_dir.is_empty() {
                ui.set_setup_error("请输入或选择一个有效的 Rime 配置目录路径。".into());
                return;
            }

            let expanded = expand_user_path(&raw_dir);
            if !expanded.exists() {
                if let Err(e) = fs::create_dir_all(&expanded) {
                    ui.set_setup_error(format!("目录不存在且无法自动创建：{e}").into());
                    return;
                }
            } else if !expanded.is_dir() {
                ui.set_setup_error(format!("指定路径不是文件夹：{}", expanded.display()).into());
                return;
            }

            let mut st = state.borrow_mut();
            let preset_idx = ui.get_selected_preset_index() as usize;
            let mut profile = resolve_profile_for_dir(expanded.clone(), &st.detected_profiles);
            if let Some(preset) = st.detected_profiles.get(preset_idx) {
                if preset.user_dir == expanded {
                    profile.frontend = preset.frontend;
                }
            } else if preset_idx >= st.detected_profiles.len()
                && profile.frontend == FrontendKind::Custom
            {
                profile.frontend = FrontendKind::Custom;
            }

            let saved = SavedAppConfig {
                frontend: profile.frontend,
                user_dir: profile.user_dir.clone(),
            };
            if let Err(e) = save_app_config(&saved) {
                ui.set_setup_error(e.into());
                return;
            }

            st.active_profile = Some(profile);
            st.reload_active_profile();
            ui.set_setup_error(SharedString::default());
            sync_all_widgets(&ui, &st);
        });
    }

    // Reload from disk
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_reload_clicked(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let mut st = state.borrow_mut();
            st.reload_active_profile();
            sync_all_widgets(&ui, &st);
        });
    }

    // Save only
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_save_clicked(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let mut st = state.borrow_mut();
            if let Err(e) = st.persist_all() {
                eprintln!("{e}");
            } else {
                sync_bindings_and_dirty(&ui, &st);
            }
        });
    }

    // Save & Deploy
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_save_and_deploy_clicked(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let mut st = state.borrow_mut();
            match st.persist_all() {
                Ok(res) => {
                    sync_bindings_and_dirty(&ui, &st);
                    if let Err(e) = deploy_profile(&res.profile) {
                        eprintln!("{e}");
                    } else if let Some(schema_id) = res.schema_override {
                        select_active_schema_after_deploy(&res.profile, &schema_id);
                    }
                }
                Err(e) => eprintln!("{e}"),
            }
        });
    }

    // 通用 -> 方案 callbacks
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_active_schema_changed(move |idx| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let mut st = state.borrow_mut();
            if let Some(entry) = st.discovered_schemas.get(idx as usize).cloned() {
                st.config.select_active_schema(entry.schema_id.clone());
                if let Some(profile) = st.active_profile.clone() {
                    let hints = load_spelling_hints(
                        &profile.user_dir,
                        &profile.shared_dirs,
                        &entry.schema_id,
                    );
                    st.config.show_spelling_hints = hints;
                    st.initial_spelling_hints = hints;
                    ui.set_opt_spelling_hints(hints);
                }
                sync_bindings_and_dirty(&ui, &st);
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_page_size_changed(move |v| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let mut st = state.borrow_mut();
            st.config.page_size = v.clamp(1, 10);
            sync_bindings_and_dirty(&ui, &st);
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_switcher_hotkey_captured(move |text, ctrl, shift, alt, meta| {
            let Some(ui) = ui_weak.upgrade() else { return };
            if let Some(rime_key) = format_rime_key(text.as_str(), ctrl, shift, alt, meta) {
                let mut st = state.borrow_mut();
                st.config.switcher_hotkeys = vec![rime_key.clone()];
                ui.set_switcher_hotkey(rime_key.into());
                ui.set_capturing_switcher_hotkey(false);
                sync_bindings_and_dirty(&ui, &st);
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_opt_digit_separator_ascii_changed(move |val| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let mut st = state.borrow_mut();
            st.config.digit_separator_ascii = val;
            ui.set_opt_digit_separator_ascii(val);
            sync_bindings_and_dirty(&ui, &st);
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_opt_spelling_hints_changed(move |val| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let mut st = state.borrow_mut();
            st.config.show_spelling_hints = val;
            ui.set_opt_spelling_hints(val);
            sync_bindings_and_dirty(&ui, &st);
        });
    }

    // 通用 -> 修饰键 callbacks
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_good_old_caps_toggled(move |v| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let mut st = state.borrow_mut();
            st.config.good_old_caps_lock = v;
            sync_bindings_and_dirty(&ui, &st);
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_caps_lock_changed(move |idx| {
            let Some(ui) = ui_weak.upgrade() else { return };
            if let Some(&val) = CAPS_LOCK_ACTIONS.get(idx as usize) {
                let mut st = state.borrow_mut();
                st.config.caps_lock = val.to_string();
                sync_bindings_and_dirty(&ui, &st);
            }
        });
    }

    macro_rules! bind_modifier_cb {
        ($method:ident, $field:ident) => {{
            let ui_weak = ui.as_weak();
            let state = state.clone();
            ui.$method(move |idx| {
                let Some(ui) = ui_weak.upgrade() else { return };
                if let Some(&val) = ASCII_SWITCH_ACTIONS.get(idx as usize) {
                    let mut st = state.borrow_mut();
                    st.config.$field = val.to_string();
                    sync_bindings_and_dirty(&ui, &st);
                }
            });
        }};
    }

    bind_modifier_cb!(on_shift_l_changed, shift_l);
    bind_modifier_cb!(on_shift_r_changed, shift_r);
    bind_modifier_cb!(on_control_l_changed, control_l);
    bind_modifier_cb!(on_control_r_changed, control_r);

    // 快捷键 callbacks
    {
        let ui_weak = ui.as_weak();
        ui.on_key_captured(move |text, ctrl, shift, alt, meta| {
            let Some(ui) = ui_weak.upgrade() else { return };
            if let Some(rime_key) = format_rime_key(text.as_str(), ctrl, shift, alt, meta) {
                ui.set_new_binding_accept(rime_key.into());
                ui.set_capturing_key(false);
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        ui.on_action_kind_changed(move |idx| {
            let Some(ui) = ui_weak.upgrade() else { return };
            sync_target_dropdown(&ui, idx);
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_add_custom_binding(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let when_idx = ui.get_new_binding_when_index() as usize;
            let kind_idx = ui.get_new_binding_action_kind_index() as usize;
            let target_idx = ui.get_new_binding_target_index() as usize;
            let accept = ui.get_new_binding_accept().trim().to_string();

            if accept.is_empty() {
                return;
            }

            let when = KEY_BINDER_WHEN.get(when_idx).copied().unwrap_or("has_menu");
            let kind = KEY_BINDER_ACTION_KINDS
                .get(kind_idx)
                .copied()
                .unwrap_or("send");
            let targets = targets_for_action_kind(kind);
            let Some(&(action_value, _)) = targets.get(target_idx) else {
                return;
            };

            let mut st = state.borrow_mut();
            st.config
                .extra_bindings
                .push(KeyBindingRule::new(when, &accept, kind, action_value));
            ui.set_new_binding_accept(SharedString::default());
            ui.set_capturing_key(false);
            sync_bindings_and_dirty(&ui, &st);
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_remove_binding(move |idx| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let mut st = state.borrow_mut();
            if (idx as usize) < st.config.extra_bindings.len() {
                st.config.extra_bindings.remove(idx as usize);
                sync_bindings_and_dirty(&ui, &st);
            }
        });
    }

    ui.run()
}

#[cfg(test)]
mod key_capture_tests {
    use super::*;

    #[test]
    fn maps_modifiers_and_special_keys_to_rime_names() {
        assert_eq!(format_rime_key("n", true, false, false, false).as_deref(), Some("Control+n"));
        assert_eq!(format_rime_key("-", false, false, false, false).as_deref(), Some("minus"));
        assert_eq!(
            format_rime_key(&char::from(Key::PageDown).to_string(), false, false, false, false)
                .as_deref(),
            Some("Page_Down")
        );
        assert_eq!(
            format_rime_key(&char::from(Key::Control).to_string(), true, false, false, false),
            None
        );
    }
}
