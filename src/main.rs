#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod core;
mod platform;

use crate::core::advanced::{
    compile_pending_edits, discover_advanced_files, ensure_openable_file, format_flow_yaml,
    load_advanced_fields, save_advanced_file_edits, AdvancedFieldItem, AdvancedFileEntry,
    AdvancedSaveTarget, FieldControl, PendingAdvancedEdit,
};
use crate::core::config::{
    load_effective_config, load_frontend_style, load_schema_switches, load_spelling_hints,
    target_label_zh, targets_for_action_kind, FrontendStyleState, KeyBindingRule, RimeConfigState,
    SchemaSwitchesState, ASCII_SWITCH_ACTIONS, CAPS_LOCK_ACTIONS, KEY_BINDER_ACTION_KINDS,
    KEY_BINDER_WHEN,
};
use crate::core::packages::fetcher::{CancelToken, PackageError, ProgressPhase};
use crate::core::packages::manifest::{load_manifest, InstalledPackage};
use crate::core::packages::registry::{
    builtin_catalog, detect_local_packages, parse_custom_spec, source_from_spec, CatalogEntry,
    DetectedPackageScope,
};
use crate::core::packages::transaction::{InstallOutcome, UninstallOutcome};
use crate::core::packages::PackageManager;
use crate::core::patch::{
    render_custom_yaml, render_frontend_custom_yaml, render_schema_custom_yaml, save_custom_yaml,
    save_previously_selected_schema, save_user_yaml_options, save_yaml_with_backup,
};
use crate::core::schema::{scan_schemas, schema_file_exists, SchemaEntry};
use crate::platform::{
    apply_schema_after_deploy, capture_deploy_snapshot, deploy_profile, detect_cjk_font_family,
    detect_profiles, expand_user_path, load_saved_app_config, open_file_in_default_editor,
    open_url_in_browser, platform_display_name, platform_rime_download_links,
    query_active_schema_runtime, resolve_profile_for_dir, save_app_config, FrontendKind,
    NetworkSettings, RimeProfile, SavedAppConfig,
};
use slint::platform::Key;
use slint::{Model, ModelRc, SharedString, VecModel};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

slint::include_modules!();

struct PersistResult {
    profile: RimeProfile,
    reapply_schema: Option<String>,
    ascii_mode_override: Option<bool>,
    user_yaml_updates: Vec<(String, bool)>,
    reset_runtime_switches: bool,
}

enum PackageWorkerEvent {
    Progress {
        text: String,
        fraction: f32,
    },
    InstallFinished {
        pkg_name: String,
        result: Result<InstallOutcome, PackageError>,
        deploy_msg: Option<String>,
    },
    UninstallFinished {
        pkg_name: String,
        result: Result<UninstallOutcome, String>,
        deploy_msg: Option<String>,
    },
    UpdatesChecked {
        result: Result<HashMap<String, String>, PackageError>,
    },
}

struct AppState {
    detected_profiles: Vec<RimeProfile>,
    active_profile: Option<RimeProfile>,
    discovered_schemas: Vec<SchemaEntry>,
    config: RimeConfigState,
    initial_active_schema: String,
    initial_spelling_hints: bool,
    initial_switches: SchemaSwitchesState,
    initial_frontend_style: FrontendStyleState,
    existing_custom_raw: Option<String>,
    network: NetworkSettings,
    catalog: Vec<CatalogEntry>,
    installed_packages: Vec<InstalledPackage>,
    locally_detected_packages: HashMap<String, DetectedPackageScope>,
    remote_versions: HashMap<String, String>,
    package_filter: i32,
    active_cancel_token: Option<CancelToken>,
    advanced_files: Vec<AdvancedFileEntry>,
    advanced_file_index: i32,
    advanced_fields_all: Vec<AdvancedFieldItem>,
    advanced_filter: String,
    advanced_pending_edits: HashMap<String, PendingAdvancedEdit>,
    advanced_status: Option<(bool, String)>,
    advanced_model: Rc<VecModel<AdvancedFieldRow>>,
}

impl AppState {
    fn new(force_setup: bool) -> Self {
        let detected_profiles = detect_profiles();
        let saved_cfg = load_saved_app_config();
        let network = saved_cfg
            .as_ref()
            .map(|c| c.network.clone())
            .unwrap_or_default();
        let active_profile = if force_setup {
            None
        } else {
            saved_cfg.and_then(|saved| {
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
            initial_switches: SchemaSwitchesState::default(),
            initial_frontend_style: FrontendStyleState::default(),
            existing_custom_raw: None,
            network,
            catalog: builtin_catalog(),
            installed_packages: Vec::new(),
            locally_detected_packages: HashMap::new(),
            remote_versions: HashMap::new(),
            package_filter: 0,
            active_cancel_token: None,
            advanced_files: Vec::new(),
            advanced_file_index: 0,
            advanced_fields_all: Vec::new(),
            advanced_filter: String::new(),
            advanced_pending_edits: HashMap::new(),
            advanced_status: None,
            advanced_model: Rc::new(VecModel::default()),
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
                self.config.switches =
                    load_schema_switches(&profile.user_dir, &profile.shared_dirs, &live_schema);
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
        if !self.config.active_schema.is_empty()
            && !schema_file_exists(
                &profile.user_dir,
                &profile.shared_dirs,
                &self.config.active_schema,
            )
        {
            self.config.active_schema.clear();
        }
        if self.config.active_schema.is_empty() {
            if let Some(first) = self.discovered_schemas.first() {
                self.config.active_schema = first.schema_id.clone();
                self.config.show_spelling_hints = load_spelling_hints(
                    &profile.user_dir,
                    &profile.shared_dirs,
                    &self.config.active_schema,
                );
                self.config.switches = load_schema_switches(
                    &profile.user_dir,
                    &profile.shared_dirs,
                    &self.config.active_schema,
                );
            }
        }
        self.initial_active_schema = self.config.active_schema.clone();
        self.initial_spelling_hints = self.config.show_spelling_hints;
        self.initial_switches = self.config.switches.clone();
        let frontend_style = load_frontend_style(&profile);
        self.config.frontend_style = frontend_style.clone();
        self.initial_frontend_style = frontend_style;
        self.installed_packages = load_manifest(&profile.user_dir)
            .map(|m| m.packages)
            .unwrap_or_default();
        self.locally_detected_packages =
            detect_local_packages(&profile.user_dir, &profile.shared_dirs, &self.catalog);
        self.refresh_advanced_files(false);
    }

    fn refresh_advanced_files(&mut self, preserve_filename: bool) {
        let Some(profile) = self.active_profile.as_ref() else {
            self.advanced_files.clear();
            self.advanced_file_index = 0;
            self.advanced_fields_all.clear();
            self.advanced_pending_edits.clear();
            self.advanced_model.set_vec(Vec::new());
            return;
        };

        let prev_name = if preserve_filename {
            self.advanced_files
                .get(self.advanced_file_index as usize)
                .map(|f| f.filename.clone())
        } else {
            None
        };

        self.advanced_files = discover_advanced_files(profile, &self.config.active_schema);
        self.advanced_file_index = prev_name
            .and_then(|name| self.advanced_files.iter().position(|f| f.filename == name))
            .unwrap_or(0) as i32;
        self.load_selected_advanced_file();
    }

    fn load_selected_advanced_file(&mut self) {
        self.advanced_pending_edits.clear();
        self.advanced_fields_all.clear();
        let (Some(profile), Some(entry)) = (
            self.active_profile.as_ref(),
            self.advanced_files.get(self.advanced_file_index as usize),
        ) else {
            self.advanced_status = None;
            self.rebuild_advanced_model();
            return;
        };
        match load_advanced_fields(profile, entry, &self.discovered_schemas) {
            Ok(fields) => {
                self.advanced_fields_all = fields;
                self.advanced_status = None;
            }
            Err(err) => {
                self.advanced_status = Some((true, err));
            }
        }
        self.rebuild_advanced_model();
    }

    fn advanced_summary_text(&self) -> String {
        let total = self.advanced_fields_all.len();
        let dirty = self.advanced_pending_edits.len();
        if dirty == 0 {
            format!("共 {total} 项字段")
        } else {
            format!("共 {total} 项字段 · {dirty} 项待保存")
        }
    }

    fn rebuild_advanced_model(&self) {
        let query = self.advanced_filter.trim().to_lowercase();
        let mut last_section: Option<&str> = None;
        let mut rows = Vec::new();

        for item in &self.advanced_fields_all {
            let pending = self.advanced_pending_edits.get(&item.yaml_key);
            let modified = pending.is_some();

            let (
                control_kind,
                is_complex_yaml,
                value_text,
                radio_label_a,
                radio_label_b,
                radio_selected_b,
                select_options_vec,
                select_index,
                int_value,
                int_min,
                int_max,
                search_hay_extra,
            ) = match &item.control {
                FieldControl::Radio {
                    options,
                    selected_b,
                } => {
                    let cur_sel_b = match pending {
                        Some(PendingAdvancedEdit::Typed(v)) => *v == options[1].value,
                        _ => *selected_b,
                    };
                    let extra = format!(
                        "{} {} {}",
                        options[0].label_zh,
                        options[1].label_zh,
                        format_flow_yaml(if cur_sel_b {
                            &options[1].value
                        } else {
                            &options[0].value
                        })
                    );
                    (
                        1,
                        false,
                        String::new(),
                        options[0].label_zh.clone(),
                        options[1].label_zh.clone(),
                        cur_sel_b,
                        Vec::new(),
                        0,
                        0,
                        0,
                        0,
                        extra,
                    )
                }
                FieldControl::Select {
                    options,
                    selected_index,
                } => {
                    let cur_idx = match pending {
                        Some(PendingAdvancedEdit::Typed(v)) => options
                            .iter()
                            .position(|opt| opt.value == *v)
                            .unwrap_or(*selected_index),
                        _ => *selected_index,
                    };
                    let labels: Vec<String> =
                        options.iter().map(|opt| opt.label_zh.clone()).collect();
                    let extra = labels.join(" ");
                    (
                        2,
                        false,
                        String::new(),
                        String::new(),
                        String::new(),
                        false,
                        labels,
                        cur_idx as i32,
                        0,
                        0,
                        0,
                        extra,
                    )
                }
                FieldControl::Int { value, min, max } => {
                    let cur_val = match pending {
                        Some(PendingAdvancedEdit::Typed(v)) => v
                            .as_i64()
                            .and_then(|n| i32::try_from(n).ok())
                            .unwrap_or(*value),
                        _ => *value,
                    };
                    (
                        3,
                        false,
                        String::new(),
                        String::new(),
                        String::new(),
                        false,
                        Vec::new(),
                        0,
                        cur_val.clamp(*min, *max),
                        *min,
                        *max,
                        cur_val.to_string(),
                    )
                }
                FieldControl::Text {
                    value,
                    is_complex_yaml,
                } => {
                    let cur_text = match pending {
                        Some(PendingAdvancedEdit::RawText(s)) => s.clone(),
                        _ => value.clone(),
                    };
                    (
                        0,
                        *is_complex_yaml,
                        cur_text.clone(),
                        String::new(),
                        String::new(),
                        false,
                        Vec::new(),
                        0,
                        0,
                        0,
                        0,
                        cur_text,
                    )
                }
            };

            if !query.is_empty() {
                let hay_label = item.label_zh.to_lowercase();
                let hay_key = item.yaml_key.to_lowercase();
                let hay_sec = item.section_zh.to_lowercase();
                let hay_val = search_hay_extra.to_lowercase();
                if !hay_label.contains(&query)
                    && !hay_key.contains(&query)
                    && !hay_sec.contains(&query)
                    && !hay_val.contains(&query)
                {
                    continue;
                }
            }

            let show_section_header = last_section != Some(item.section_zh.as_str());
            last_section = Some(item.section_zh.as_str());

            let shared_select: Vec<SharedString> = select_options_vec
                .into_iter()
                .map(SharedString::from)
                .collect();

            rows.push(AdvancedFieldRow {
                yaml_key: item.yaml_key.clone().into(),
                label_zh: item.label_zh.clone().into(),
                section_zh: item.section_zh.clone().into(),
                show_section_header,
                control_kind,
                is_complex_yaml,
                value_text: value_text.into(),
                radio_label_a: radio_label_a.into(),
                radio_label_b: radio_label_b.into(),
                radio_selected_b,
                select_options: ModelRc::new(VecModel::from(shared_select)),
                select_index,
                int_value,
                int_min,
                int_max,
                modified,
            });
        }

        self.advanced_model.set_vec(rows);
    }

    fn advanced_path_hint(&self) -> String {
        let Some(entry) = self.advanced_files.get(self.advanced_file_index as usize) else {
            return String::new();
        };
        let src_desc = entry
            .source_path
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| format!("{}（尚未创建）", entry.open_path.display()));
        match &entry.save_target {
            AdvancedSaveTarget::DirectPatchFile(target) => {
                format!("当前文件：{src_desc} · 保存写入用户补丁文件：{target} (patch:)")
            }
            AdvancedSaveTarget::DirectPlainFile(target) => {
                format!("当前文件：{src_desc} · 保存写入：{target}")
            }
            AdvancedSaveTarget::RouteToCustomPatch(target) => {
                format!("只读源预设：{src_desc} · 修改将在保存时安全写入：{target} (patch:)")
            }
        }
    }

    fn rendered_yaml(&self) -> String {
        render_custom_yaml(self.existing_custom_raw.as_deref(), &self.config)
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

        let compiled_advanced = if !self.advanced_pending_edits.is_empty() {
            Some(compile_pending_edits(&self.advanced_pending_edits)?)
        } else {
            None
        };

        let active_schema = self.config.active_schema.clone();
        let schema_changed = active_schema != self.initial_active_schema;
        let hints_changed = self.config.show_spelling_hints != self.initial_spelling_hints;
        let modified_switches = self.config.switches.diff_modified(&self.initial_switches);
        let switches_changed = !modified_switches.is_empty();

        if self
            .config
            .schema_list
            .iter()
            .any(|id| !schema_file_exists(&profile.user_dir, &profile.shared_dirs, id))
        {
            self.config
                .schema_list
                .retain(|id| schema_file_exists(&profile.user_dir, &profile.shared_dirs, id));
            if !active_schema.is_empty()
                && schema_file_exists(&profile.user_dir, &profile.shared_dirs, &active_schema)
                && !self.config.schema_list.contains(&active_schema)
            {
                self.config.schema_list.insert(0, active_schema.clone());
            }
            if !self.config.schema_list.is_empty() {
                self.config.schema_modified = true;
            }
        }

        let content = self.rendered_yaml();
        let default_changed =
            self.existing_custom_raw.as_deref().unwrap_or("").trim() != content.trim();
        if default_changed {
            save_custom_yaml(&profile.user_dir, &content)?;
            self.existing_custom_raw = Some(content);
        }

        let all_switch_updates = if !active_schema.is_empty() {
            self.config.switches.all_user_yaml_updates()
        } else {
            Vec::new()
        };

        if (hints_changed || switches_changed) && !active_schema.is_empty() {
            let schema_custom_name = format!("{active_schema}.custom.yaml");
            let existing_schema_raw =
                fs::read_to_string(profile.user_dir.join(&schema_custom_name)).ok();
            let switch_resets: Vec<(usize, i32)> = modified_switches
                .iter()
                .map(|(binding, enabled)| (binding.index, binding.reset_value_for(*enabled)))
                .collect();
            let schema_yaml = render_schema_custom_yaml(
                existing_schema_raw.as_deref(),
                if hints_changed {
                    Some(self.config.show_spelling_hints)
                } else {
                    None
                },
                &switch_resets,
            );
            save_yaml_with_backup(&profile.user_dir, &schema_custom_name, &schema_yaml)?;
        }

        if !all_switch_updates.is_empty() {
            if let Err(e) = save_user_yaml_options(&profile.user_dir, &all_switch_updates) {
                eprintln!("{e}");
            }
        }

        if schema_changed {
            if let Err(e) = save_previously_selected_schema(&profile.user_dir, &active_schema) {
                eprintln!("{e}");
            }
        }

        let style_entries = self
            .config
            .frontend_style
            .diff_patch_entries(&self.initial_frontend_style);
        if !style_entries.is_empty() && !self.config.frontend_style.custom_filename.is_empty() {
            let custom_name = self.config.frontend_style.custom_filename.clone();
            let existing_raw = fs::read_to_string(profile.user_dir.join(&custom_name)).ok();
            let rendered = render_frontend_custom_yaml(existing_raw.as_deref(), &style_entries);
            save_yaml_with_backup(&profile.user_dir, &custom_name, &rendered)?;
            self.initial_frontend_style = self.config.frontend_style.clone();
        }

        let mut advanced_written = false;
        if let Some(adv_edits) = compiled_advanced {
            if let Some(entry) = self
                .advanced_files
                .get(self.advanced_file_index as usize)
                .cloned()
            {
                save_advanced_file_edits(&profile, &entry, &adv_edits)?;
                self.advanced_pending_edits.clear();
                self.existing_custom_raw =
                    fs::read_to_string(profile.user_dir.join("default.custom.yaml")).ok();
                self.advanced_status = Some((
                    false,
                    format!(
                        "已保存 {} 项修改到 {}。",
                        adv_edits.len(),
                        entry.patch_target_filename
                    ),
                ));
                advanced_written = true;
            }
        }

        self.initial_active_schema = active_schema.clone();
        self.initial_spelling_hints = self.config.show_spelling_hints;
        self.initial_switches = self.config.switches.clone();
        self.config.schema_modified = false;

        let reapply_schema = if !active_schema.is_empty() {
            Some(active_schema)
        } else {
            None
        };
        let ascii_mode_override = if reapply_schema.is_some()
            && self.config.switches.ascii_mode.supported
        {
            Some(self.config.switches.ascii_mode.enabled)
        } else {
            None
        };
        let reset_runtime_switches =
            switches_changed || schema_changed || advanced_written || !all_switch_updates.is_empty();

        Ok(PersistResult {
            profile,
            reapply_schema,
            ascii_mode_override,
            user_yaml_updates: all_switch_updates,
            reset_runtime_switches,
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

fn sync_detected_profiles_ui(ui: &MainWindow, st: &AppState) {
    let mut labels: Vec<SharedString> = st
        .detected_profiles
        .iter()
        .map(|p| p.label.clone().into())
        .collect();
    labels.push("自定义目录".into());
    ui.set_preset_labels(ModelRc::new(VecModel::from(labels)));
    let has_detected = !st.detected_profiles.is_empty();
    ui.set_has_detected_profiles(has_detected);
    if has_detected {
        ui.set_setup_manual_mode(false);
    }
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
    sync_schema_switches_ui(ui, &st.config.switches);
    sync_frontend_style_ui(ui, &st.config.frontend_style);

    ui.set_good_old_caps_lock(st.config.good_old_caps_lock);
    ui.set_caps_lock_index(find_option_index(CAPS_LOCK_ACTIONS, &st.config.caps_lock));
    ui.set_shift_l_index(find_option_index(ASCII_SWITCH_ACTIONS, &st.config.shift_l));
    ui.set_shift_r_index(find_option_index(ASCII_SWITCH_ACTIONS, &st.config.shift_r));
    ui.set_control_l_index(find_option_index(ASCII_SWITCH_ACTIONS, &st.config.control_l));
    ui.set_control_r_index(find_option_index(ASCII_SWITCH_ACTIONS, &st.config.control_r));

    sync_bindings(ui, st);
    sync_packages_ui(ui, st);
    sync_advanced_meta_ui(ui, st);
}

fn sync_advanced_meta_ui(ui: &MainWindow, st: &AppState) {
    let options: Vec<SharedString> = st
        .advanced_files
        .iter()
        .map(|f| f.display_label.clone().into())
        .collect();
    ui.set_advanced_file_options(ModelRc::new(VecModel::from(options)));
    ui.set_advanced_selected_file_index(st.advanced_file_index);
    ui.set_advanced_file_path_hint(st.advanced_path_hint().into());
    ui.set_advanced_summary_text(st.advanced_summary_text().into());
    ui.set_advanced_filter_text(st.advanced_filter.clone().into());
    if let Some((is_err, ref msg)) = st.advanced_status {
        ui.set_advanced_status_is_error(is_err);
        ui.set_advanced_status_text(msg.clone().into());
    } else {
        ui.set_advanced_status_is_error(false);
        ui.set_advanced_status_text(SharedString::default());
    }
}

fn sync_schema_switches_ui(ui: &MainWindow, sw: &SchemaSwitchesState) {
    ui.set_has_sw_ascii_mode(sw.ascii_mode.supported);
    ui.set_opt_sw_ascii_mode(sw.ascii_mode.enabled);
    ui.set_has_sw_ascii_punct(sw.ascii_punct.supported);
    ui.set_opt_sw_ascii_punct(sw.ascii_punct.enabled);
    ui.set_has_sw_traditional(sw.traditional.supported);
    ui.set_opt_sw_traditional(sw.traditional.enabled);
    ui.set_has_sw_emoji(sw.emoji.supported);
    ui.set_opt_sw_emoji(sw.emoji.enabled);
    ui.set_has_sw_full_shape(sw.full_shape.supported);
    ui.set_opt_sw_full_shape(sw.full_shape.enabled);
    ui.set_has_sw_single_char(sw.single_char.supported);
    ui.set_opt_sw_single_char(sw.single_char.enabled);
}

fn sync_frontend_style_ui(ui: &MainWindow, fs_state: &FrontendStyleState) {
    ui.set_has_frontend_style(fs_state.supported);
    ui.set_style_horizontal(fs_state.horizontal);
    ui.set_style_inline_preedit(fs_state.inline_preedit);
    let labels: Vec<SharedString> = fs_state
        .color_scheme_options
        .iter()
        .map(|o| o.label_zh.clone().into())
        .collect();
    ui.set_style_color_scheme_options(ModelRc::new(VecModel::from(labels)));
    let scheme_idx = fs_state
        .color_scheme_options
        .iter()
        .position(|o| o.id == fs_state.color_scheme)
        .unwrap_or(0) as i32;
    ui.set_style_color_scheme_index(scheme_idx);
    ui.set_style_supports_font_point(fs_state.supports_font_point);
    ui.set_style_font_point(fs_state.font_point);
    ui.set_style_is_weasel(fs_state.is_weasel);
    ui.set_style_paging_on_scroll(fs_state.paging_on_scroll);
    ui.set_style_display_tray_icon(fs_state.display_tray_icon);
}

fn mirror_preset_index_for(prefix: &str) -> i32 {
    match prefix.trim().trim_end_matches('/') {
        "" => 0,
        "https://ghfast.top" => 1,
        "https://gh-proxy.com" => 2,
        _ => 3,
    }
}

fn unmanaged_detected_hint(detected: &HashMap<String, DetectedPackageScope>) -> String {
    let total = detected.len();
    let shared_count = detected
        .values()
        .filter(|s| **s == DetectedPackageScope::SharedDir)
        .count();
    let user_count = total.saturating_sub(shared_count);
    if shared_count > 0 && user_count == 0 {
        format!(
            "检测到 {total} 个系统预装方案，尚未纳入方案库管理；点击「重新安装」可安装到用户目录并开启版本更新管理。"
        )
    } else if shared_count > 0 {
        format!(
            "检测到 {total} 个本地/系统预装方案，尚未通过方案库记录版本；点击「重新安装」可纳入版本与更新管理。"
        )
    } else {
        format!(
            "当前目录检测到 {total} 个本地已安装方案，尚未通过方案库记录版本；点击「重新安装」可纳入版本与更新管理。"
        )
    }
}

fn sync_packages_ui(ui: &MainWindow, st: &AppState) {
    let installed_map: HashMap<&str, &InstalledPackage> = st
        .installed_packages
        .iter()
        .map(|p| (p.id.as_str(), p))
        .collect();

    let mut rows: Vec<PackageItemRow> = Vec::new();
    let mut seen_ids = HashSet::new();
    let mut installed_union_ids: HashSet<&str> = HashSet::new();

    for pkg in &st.installed_packages {
        installed_union_ids.insert(pkg.id.as_str());
    }
    for local_id in st.locally_detected_packages.keys() {
        installed_union_ids.insert(local_id.as_str());
    }

    for entry in &st.catalog {
        seen_ids.insert(entry.id.as_str());
        let inst = installed_map.get(entry.id.as_str()).copied();
        let managed = inst.is_some();
        let detected_scope = st.locally_detected_packages.get(&entry.id).copied();
        let installed = managed || detected_scope.is_some();
        if st.package_filter == 1 && !installed {
            continue;
        }
        let remote_ver = st
            .remote_versions
            .get(&entry.id)
            .cloned()
            .unwrap_or_default();
        let has_update = match (inst, remote_ver.is_empty()) {
            (Some(pkg), false) => pkg.version != remote_ver,
            _ => false,
        };
        let status_label = if let Some(pkg) = inst {
            if has_update {
                format!("已安装 {} · 有新版本 {}", pkg.version, remote_ver)
            } else {
                format!("已安装 {} ({} 文件)", pkg.version, pkg.files.len())
            }
        } else if let Some(scope) = detected_scope {
            match scope {
                DetectedPackageScope::UserDir => "已安装（本地）".to_string(),
                DetectedPackageScope::SharedDir => "已安装（系统预装）".to_string(),
            }
        } else {
            String::new()
        };
        rows.push(PackageItemRow {
            id: entry.id.clone().into(),
            name: entry.name.clone().into(),
            repo: entry.source.repo().into(),
            category: entry.category.clone().into(),
            description: entry.description.clone().into(),
            installed,
            can_uninstall: managed && !entry.is_base_distribution,
            status_label: status_label.into(),
            has_update,
        });
    }

    // Also include custom installed packages not in the built-in catalog.
    for pkg in &st.installed_packages {
        if seen_ids.contains(pkg.id.as_str()) {
            continue;
        }
        let remote_ver = st
            .remote_versions
            .get(&pkg.id)
            .cloned()
            .unwrap_or_default();
        let has_update = !remote_ver.is_empty() && pkg.version != remote_ver;
        let status_label = if has_update {
            format!("已安装 {} · 有新版本 {}", pkg.version, remote_ver)
        } else {
            format!("已安装 {} ({} 文件)", pkg.version, pkg.files.len())
        };
        let repo_label = source_from_spec(&pkg.source_spec)
            .map(|s| s.repo().to_string())
            .unwrap_or_else(|_| pkg.id.clone());
        rows.push(PackageItemRow {
            id: pkg.id.clone().into(),
            name: pkg.name.clone().into(),
            repo: repo_label.into(),
            category: "自定义配方".into(),
            description: format!("来源标识：{}", pkg.source_spec).into(),
            installed: true,
            can_uninstall: true,
            status_label: status_label.into(),
            has_update,
        });
    }

    ui.set_package_items(ModelRc::new(VecModel::from(rows)));
    ui.set_installed_package_count(installed_union_ids.len() as i32);
    ui.set_package_filter(st.package_filter);
    ui.set_mirror_prefix_input(st.network.mirror_prefix.clone().into());
    ui.set_mirror_preset_index(mirror_preset_index_for(&st.network.mirror_prefix));
    ui.set_proxy_url_input(st.network.proxy_url.clone().into());
}

fn push_worker_event(
    ui_weak: &slint::Weak<MainWindow>,
    queue: &Arc<Mutex<VecDeque<PackageWorkerEvent>>>,
    event: PackageWorkerEvent,
) {
    if let Ok(mut q) = queue.lock() {
        q.push_back(event);
    }
    let handle = ui_weak.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(ui) = handle.upgrade() {
            ui.invoke_poll_package_events();
        }
    });
}

fn format_bytes_short(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.0} KB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

fn spawn_install_task(
    ui: &MainWindow,
    state: &Rc<RefCell<AppState>>,
    events: &Arc<Mutex<VecDeque<PackageWorkerEvent>>>,
    entry: CatalogEntry,
) {
    let (profile, network) = {
        let mut st = state.borrow_mut();
        if st.active_cancel_token.is_some() {
            return;
        }
        let Some(prof) = st.active_profile.clone() else {
            ui.set_pkg_status_is_error(true);
            ui.set_pkg_status_text("请先配置 Rime 用户目录".into());
            return;
        };
        let token = CancelToken::new();
        st.active_cancel_token = Some(token.clone());
        let net = st.network.clone();
        (prof, net)
    };

    let cancel = state
        .borrow()
        .active_cancel_token
        .clone()
        .unwrap_or_else(CancelToken::new);

    ui.set_pkg_busy(true);
    ui.set_pkg_progress(-1.0);
    ui.set_pkg_status_is_error(false);
    ui.set_pkg_status_text(format!("准备安装 {}...", entry.name).into());

    let ui_weak = ui.as_weak();
    let queue = events.clone();
    std::thread::spawn(move || {
        let pkg_name = entry.name.clone();
        let res = match PackageManager::new(network) {
            Ok(mgr) => mgr.install_or_update(
                &profile.user_dir,
                &profile.shared_dirs,
                &entry,
                &cancel,
                &mut |upd| {
                let (text, fraction) = match upd.phase {
                    ProgressPhase::Downloading => {
                        if let Some(total) = upd.total_bytes.filter(|&t| t > 0) {
                            let frac = (upd.downloaded_bytes as f32 / total as f32).clamp(0.0, 1.0);
                            (
                                format!(
                                    "{} ({} / {})",
                                    upd.message,
                                    format_bytes_short(upd.downloaded_bytes),
                                    format_bytes_short(total)
                                ),
                                frac,
                            )
                        } else {
                            (
                                format!(
                                    "{} ({})",
                                    upd.message,
                                    format_bytes_short(upd.downloaded_bytes)
                                ),
                                -1.0,
                            )
                        }
                    }
                    ProgressPhase::Extracting => {
                        let frac = upd
                            .total_bytes
                            .filter(|&t| t > 0)
                            .map(|t| (upd.downloaded_bytes as f32 / t as f32).clamp(0.0, 1.0))
                            .unwrap_or(-1.0);
                        (upd.message, frac)
                    }
                    _ => (upd.message, -1.0),
                };
                push_worker_event(
                    &ui_weak,
                    &queue,
                    PackageWorkerEvent::Progress { text, fraction },
                );
            }),
            Err(e) => Err(PackageError::Message(e)),
        };

        let deploy_msg = if res.is_ok() {
            push_worker_event(
                &ui_weak,
                &queue,
                PackageWorkerEvent::Progress {
                    text: format!("正在重新部署以应用 {pkg_name}..."),
                    fraction: 1.0,
                },
            );
            Some(match deploy_profile(&profile) {
                Ok(msg) => msg,
                Err(err) => format!("文件已安装，但自动部署失败：{err}"),
            })
        } else {
            None
        };

        push_worker_event(
            &ui_weak,
            &queue,
            PackageWorkerEvent::InstallFinished {
                pkg_name,
                result: res,
                deploy_msg,
            },
        );
    });
}

fn sync_bindings(ui: &MainWindow, st: &AppState) {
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
}

fn run_inspect_cli() {
    let detected = detect_profiles();
    if let Some(first) = detected.first() {
        let cfg = load_effective_config(&first.user_dir, &first.shared_dirs);
        let pkgs = load_manifest(&first.user_dir)
            .map(|m| m.packages.len())
            .unwrap_or(0);
        let catalog = builtin_catalog();
        let local_detected =
            detect_local_packages(&first.user_dir, &first.shared_dirs, &catalog);
        let user_detected = local_detected
            .values()
            .filter(|s| **s == DetectedPackageScope::UserDir)
            .count();
        let shared_detected = local_detected.len().saturating_sub(user_detected);
        println!("当前方案: {}", cfg.active_schema);
        println!("每页候选数: {}", cfg.page_size);
        println!("方案选单快捷键: {}", cfg.primary_switcher_hotkey());
        println!(
            "数字后标点直出: {}, 候选词拼音提示: {}",
            cfg.digit_separator_ascii, cfg.show_spelling_hints
        );
        println!(
            "方案库已纳管包: {pkgs}, 本地/系统预装自动探测方案: {} (用户目录 {user_detected}, 系统共享 {shared_detected})",
            local_detected.len()
        );
        let adv_files = discover_advanced_files(first, &cfg.active_schema);
        println!("高级可编辑配置文件: {}", adv_files.len());
    }
}

fn main() -> Result<(), slint::PlatformError> {
    if std::env::args().any(|a| a == "--inspect") {
        run_inspect_cli();
        return Ok(());
    }
    let force_setup = std::env::args().any(|a| a == "--setup");

    let ui = MainWindow::new()?;
    let _ = slint::set_xdg_app_id("rime-desktop");
    ui.set_app_font_family(detect_cjk_font_family().into());
    ui.set_app_version(concat!("v", env!("CARGO_PKG_VERSION")).into());
    let state = Rc::new(RefCell::new(AppState::new(force_setup)));
    let pkg_events: Arc<Mutex<VecDeque<PackageWorkerEvent>>> =
        Arc::new(Mutex::new(VecDeque::new()));

    {
        let st = state.borrow();
        let download_rows: Vec<DownloadLinkRow> = platform_rime_download_links()
            .into_iter()
            .map(|link| DownloadLinkRow {
                name: link.name.into(),
                description: link.description.into(),
                url: link.url.into(),
            })
            .collect();
        ui.set_platform_name(platform_display_name().into());
        ui.set_rime_download_links(ModelRc::new(VecModel::from(download_rows)));
        sync_detected_profiles_ui(&ui, &st);
        ui.set_advanced_fields(ModelRc::from(st.advanced_model.clone()));
        sync_target_dropdown(&ui, 0);
        sync_all_widgets(&ui, &st);
    }

    // Open platform Rime download URL in system browser
    {
        let ui_weak = ui.as_weak();
        ui.on_open_download_url(move |url| {
            let Some(ui) = ui_weak.upgrade() else { return };
            if let Err(err) = open_url_in_browser(url.as_str()) {
                ui.set_setup_error(err.into());
            } else {
                ui.set_setup_error(SharedString::default());
            }
        });
    }

    // Re-scan local Rime directories on the onboarding screen
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_redetect_profiles_clicked(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let mut st = state.borrow_mut();
            st.detected_profiles = detect_profiles();
            sync_detected_profiles_ui(&ui, &st);
            sync_all_widgets(&ui, &st);
            if st.detected_profiles.is_empty() {
                ui.set_setup_error(
                    "仍未检测到 Rime 配置目录，请先安装并启用一次 Rime 输入法后再重试。".into(),
                );
            } else {
                ui.set_setup_error(SharedString::default());
            }
        });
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
                network: st.network.clone(),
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

    // Save & Deploy
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_save_and_deploy_clicked(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let res = {
                let mut st = state.borrow_mut();
                match st.persist_all() {
                    Ok(r) => {
                        let status = st.advanced_status.clone();
                        st.load_selected_advanced_file();
                        st.advanced_status = status;
                        sync_bindings(&ui, &st);
                        sync_advanced_meta_ui(&ui, &st);
                        Ok(r)
                    }
                    Err(err) => {
                        st.advanced_status = Some((true, err.clone()));
                        sync_advanced_meta_ui(&ui, &st);
                        Err(err)
                    }
                }
            };
            match res {
                Ok(r) => {
                    let deploy_snapshot = r
                        .reapply_schema
                        .as_deref()
                        .map(|s| capture_deploy_snapshot(&r.profile.user_dir, s))
                        .unwrap_or_default();
                    if let Err(e) = deploy_profile(&r.profile) {
                        eprintln!("{e}");
                    } else if let Some(schema_id) = r.reapply_schema {
                        apply_schema_after_deploy(
                            &r.profile,
                            &schema_id,
                            r.ascii_mode_override,
                            deploy_snapshot,
                            r.user_yaml_updates,
                            r.reset_runtime_switches,
                        );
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
                    let switches = load_schema_switches(
                        &profile.user_dir,
                        &profile.shared_dirs,
                        &entry.schema_id,
                    );
                    st.config.show_spelling_hints = hints;
                    st.initial_spelling_hints = hints;
                    st.config.switches = switches.clone();
                    st.initial_switches = switches;
                    ui.set_opt_spelling_hints(hints);
                    sync_schema_switches_ui(&ui, &st.config.switches);
                }
                st.refresh_advanced_files(true);
                sync_advanced_meta_ui(&ui, &st);
            }
        });
    }

    {
        let state = state.clone();
        ui.on_page_size_changed(move |v| {
            let mut st = state.borrow_mut();
            st.config.page_size = v.clamp(1, 10);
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
        });
    }

    macro_rules! bind_schema_switch_cb {
        ($method:ident, $setter:ident, $field:ident) => {{
            let ui_weak = ui.as_weak();
            let state = state.clone();
            ui.$method(move |val| {
                let Some(ui) = ui_weak.upgrade() else { return };
                let mut st = state.borrow_mut();
                st.config.switches.$field.enabled = val;
                ui.$setter(val);
            });
        }};
    }

    bind_schema_switch_cb!(on_opt_sw_ascii_mode_changed, set_opt_sw_ascii_mode, ascii_mode);
    bind_schema_switch_cb!(on_opt_sw_ascii_punct_changed, set_opt_sw_ascii_punct, ascii_punct);
    bind_schema_switch_cb!(on_opt_sw_traditional_changed, set_opt_sw_traditional, traditional);
    bind_schema_switch_cb!(on_opt_sw_emoji_changed, set_opt_sw_emoji, emoji);
    bind_schema_switch_cb!(on_opt_sw_full_shape_changed, set_opt_sw_full_shape, full_shape);
    bind_schema_switch_cb!(on_opt_sw_single_char_changed, set_opt_sw_single_char, single_char);

    // 通用 -> 外观与候选框 callbacks
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_style_horizontal_changed(move |v| {
            let mut st = state.borrow_mut();
            st.config.frontend_style.horizontal = v;
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_style_horizontal(v);
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_style_inline_preedit_changed(move |v| {
            let mut st = state.borrow_mut();
            st.config.frontend_style.inline_preedit = v;
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_style_inline_preedit(v);
            }
        });
    }
    {
        let state = state.clone();
        ui.on_style_color_scheme_changed(move |idx| {
            let mut st = state.borrow_mut();
            if let Some(opt) = st.config.frontend_style.color_scheme_options.get(idx as usize) {
                st.config.frontend_style.color_scheme = opt.id.clone();
            }
        });
    }
    {
        let state = state.clone();
        ui.on_style_font_point_changed(move |v| {
            let mut st = state.borrow_mut();
            st.config.frontend_style.font_point = v.clamp(6, 72);
        });
    }
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_style_paging_on_scroll_changed(move |v| {
            let mut st = state.borrow_mut();
            st.config.frontend_style.paging_on_scroll = v;
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_style_paging_on_scroll(v);
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_style_display_tray_icon_changed(move |v| {
            let mut st = state.borrow_mut();
            st.config.frontend_style.display_tray_icon = v;
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_style_display_tray_icon(v);
            }
        });
    }

    // 通用 -> 修饰键 callbacks
    {
        let state = state.clone();
        ui.on_good_old_caps_toggled(move |v| {
            let mut st = state.borrow_mut();
            st.config.good_old_caps_lock = v;
        });
    }

    {
        let state = state.clone();
        ui.on_caps_lock_changed(move |idx| {
            if let Some(&val) = CAPS_LOCK_ACTIONS.get(idx as usize) {
                let mut st = state.borrow_mut();
                st.config.caps_lock = val.to_string();
            }
        });
    }

    macro_rules! bind_modifier_cb {
        ($method:ident, $field:ident) => {{
            let state = state.clone();
            ui.$method(move |idx| {
                if let Some(&val) = ASCII_SWITCH_ACTIONS.get(idx as usize) {
                    let mut st = state.borrow_mut();
                    st.config.$field = val.to_string();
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
            sync_bindings(&ui, &st);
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
                sync_bindings(&ui, &st);
            }
        });
    }

    // 方案库 callbacks
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_package_filter_changed(move |filter| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let mut st = state.borrow_mut();
            st.package_filter = filter;
            sync_packages_ui(&ui, &st);
        });
    }

    {
        let ui_weak = ui.as_weak();
        ui.on_mirror_preset_selected(move |idx| {
            let Some(ui) = ui_weak.upgrade() else { return };
            match idx {
                0 => ui.set_mirror_prefix_input(SharedString::default()),
                1 => ui.set_mirror_prefix_input("https://ghfast.top/".into()),
                2 => ui.set_mirror_prefix_input("https://gh-proxy.com/".into()),
                _ => {}
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_open_network_dialog(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let st = state.borrow();
            ui.set_mirror_prefix_input(st.network.mirror_prefix.clone().into());
            ui.set_mirror_preset_index(mirror_preset_index_for(&st.network.mirror_prefix));
            ui.set_proxy_url_input(st.network.proxy_url.clone().into());
            ui.set_show_network_dialog(true);
        });
    }

    {
        let ui_weak = ui.as_weak();
        ui.on_dismiss_pkg_status(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            if !ui.get_pkg_busy() {
                ui.set_pkg_status_text(SharedString::default());
                ui.set_pkg_status_is_error(false);
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_save_network_settings(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let mut st = state.borrow_mut();
            let mirror = ui.get_mirror_prefix_input().trim().to_string();
            let proxy = ui.get_proxy_url_input().trim().to_string();
            st.network = NetworkSettings {
                mirror_prefix: mirror,
                proxy_url: proxy,
            };
            if let Some(prof) = &st.active_profile {
                let saved = SavedAppConfig {
                    frontend: prof.frontend,
                    user_dir: prof.user_dir.clone(),
                    network: st.network.clone(),
                };
                match save_app_config(&saved) {
                    Ok(()) => {
                        ui.set_show_network_dialog(false);
                        ui.set_pkg_status_is_error(false);
                        ui.set_pkg_status_text("已保存网络镜像与代理设置。".into());
                    }
                    Err(e) => {
                        ui.set_pkg_status_is_error(true);
                        ui.set_pkg_status_text(e.into());
                    }
                }
            } else {
                ui.set_show_network_dialog(false);
                ui.set_pkg_status_is_error(false);
                ui.set_pkg_status_text("已在当前会话应用网络设置。".into());
            }
            sync_packages_ui(&ui, &st);
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        let events = pkg_events.clone();
        ui.on_install_custom_recipe(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let raw = ui.get_custom_recipe_input().trim().to_string();
            match parse_custom_spec(&raw) {
                Ok(entry) => {
                    ui.set_custom_recipe_error(SharedString::default());
                    ui.set_show_custom_recipe_dialog(false);
                    spawn_install_task(&ui, &state, &events, entry);
                }
                Err(e) => {
                    ui.set_custom_recipe_error(e.into());
                }
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        let events = pkg_events.clone();
        ui.on_install_package(move |pkg_id| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let entry = {
                let st = state.borrow();
                st.catalog
                    .iter()
                    .find(|e| e.id == pkg_id.as_str())
                    .cloned()
            };
            if let Some(entry) = entry {
                spawn_install_task(&ui, &state, &events, entry);
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        let events = pkg_events.clone();
        ui.on_update_package(move |pkg_id| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let entry_opt = {
                let st = state.borrow();
                st.catalog
                    .iter()
                    .find(|e| e.id == pkg_id.as_str())
                    .cloned()
                    .or_else(|| {
                        st.installed_packages
                            .iter()
                            .find(|p| p.id == pkg_id.as_str())
                            .and_then(|p| {
                                source_from_spec(&p.source_spec).ok().map(|src| CatalogEntry {
                                    id: p.id.clone(),
                                    name: p.name.clone(),
                                    category: "自定义配方".to_string(),
                                    description: String::new(),
                                    source: src,
                                    detect_markers: &[],
                                    dependencies: &[],
                                    is_base_distribution: false,
                                })
                            })
                    })
            };
            if let Some(entry) = entry_opt {
                spawn_install_task(&ui, &state, &events, entry);
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        let events = pkg_events.clone();
        ui.on_uninstall_package(move |pkg_id| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let (profile, network, pkg_name) = {
                let mut st = state.borrow_mut();
                if st.active_cancel_token.is_some() {
                    return;
                }
                let Some(prof) = st.active_profile.clone() else {
                    return;
                };
                let name = st
                    .installed_packages
                    .iter()
                    .find(|p| p.id == pkg_id.as_str())
                    .map(|p| p.name.clone())
                    .unwrap_or_else(|| pkg_id.to_string());
                st.active_cancel_token = Some(CancelToken::new());
                (prof, st.network.clone(), name)
            };

            ui.set_pkg_busy(true);
            ui.set_pkg_progress(-1.0);
            ui.set_pkg_status_is_error(false);
            ui.set_pkg_status_text(format!("正在安全卸载 {pkg_name}...").into());

            let ui_handle = ui.as_weak();
            let queue = events.clone();
            let pkg_id_str = pkg_id.to_string();
            std::thread::spawn(move || {
                let res = PackageManager::new(network).and_then(|mgr| {
                    mgr.uninstall(&profile.user_dir, &profile.shared_dirs, &pkg_id_str)
                });
                let deploy_msg = if res.is_ok() {
                    Some(match deploy_profile(&profile) {
                        Ok(msg) => msg,
                        Err(err) => format!("文件已卸载，但自动部署失败：{err}"),
                    })
                } else {
                    None
                };
                push_worker_event(
                    &ui_handle,
                    &queue,
                    PackageWorkerEvent::UninstallFinished {
                        pkg_name,
                        result: res,
                        deploy_msg,
                    },
                );
            });
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        let events = pkg_events.clone();
        ui.on_check_package_updates(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let (profile, network, cancel) = {
                let mut st = state.borrow_mut();
                if st.active_cancel_token.is_some() {
                    return;
                }
                let Some(prof) = st.active_profile.clone() else {
                    ui.set_pkg_status_is_error(true);
                    ui.set_pkg_status_text("请先配置 Rime 用户目录".into());
                    return;
                };
                if st.installed_packages.is_empty() {
                    ui.set_pkg_status_is_error(false);
                    if st.locally_detected_packages.is_empty() {
                        ui.set_pkg_status_text("当前尚未安装任何可检查更新的配置包。".into());
                    } else {
                        ui.set_pkg_status_text(
                            unmanaged_detected_hint(&st.locally_detected_packages).into(),
                        );
                    }
                    return;
                }
                let token = CancelToken::new();
                st.active_cancel_token = Some(token.clone());
                (prof, st.network.clone(), token)
            };

            ui.set_pkg_busy(true);
            ui.set_pkg_progress(-1.0);
            ui.set_pkg_status_is_error(false);
            ui.set_pkg_status_text("正在检查已安装配置包的远端更新...".into());

            let ui_handle = ui.as_weak();
            let queue = events.clone();
            std::thread::spawn(move || {
                let res = match PackageManager::new(network) {
                    Ok(mgr) => mgr.check_updates(&profile.user_dir, &cancel),
                    Err(e) => Err(PackageError::Message(e)),
                };
                push_worker_event(
                    &ui_handle,
                    &queue,
                    PackageWorkerEvent::UpdatesChecked { result: res },
                );
            });
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_cancel_package_task(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let st = state.borrow();
            if let Some(token) = &st.active_cancel_token {
                token.cancel();
                ui.set_pkg_status_is_error(false);
                ui.set_pkg_status_text("正在取消当前任务...".into());
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        let events = pkg_events.clone();
        ui.on_poll_package_events(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let drained: Vec<PackageWorkerEvent> = match events.lock() {
                Ok(mut q) => q.drain(..).collect(),
                Err(_) => return,
            };
            for ev in drained {
                match ev {
                    PackageWorkerEvent::Progress { text, fraction } => {
                        ui.set_pkg_status_is_error(false);
                        ui.set_pkg_status_text(text.into());
                        ui.set_pkg_progress(fraction);
                    }
                    PackageWorkerEvent::InstallFinished {
                        pkg_name,
                        result,
                        deploy_msg,
                    } => {
                        let mut st = state.borrow_mut();
                        st.active_cancel_token = None;
                        ui.set_pkg_busy(false);
                        ui.set_pkg_progress(0.0);
                        match result {
                            Ok(out) => {
                                st.remote_versions.clear();
                                st.reload_active_profile();
                                sync_all_widgets(&ui, &st);
                                ui.set_custom_recipe_input(SharedString::default());
                                ui.set_pkg_status_is_error(false);
                                let mut summary = format!(
                                    "{pkg_name} 安装/更新完成（版本 {}）：新增 {} 个，更新 {} 个",
                                    out.version, out.installed_count, out.updated_count
                                );
                                if !out.preserved_files.is_empty() {
                                    summary.push_str(&format!(
                                        "，保留用户修改文件 {} 个",
                                        out.preserved_files.len()
                                    ));
                                }
                                if !out.removed_orphans.is_empty() {
                                    summary.push_str(&format!(
                                        "，清理旧版冗余 {} 个",
                                        out.removed_orphans.len()
                                    ));
                                }
                                if let Some(msg) = deploy_msg {
                                    summary.push_str(&format!("；{msg}"));
                                }
                                ui.set_pkg_status_text(summary.into());
                            }
                            Err(PackageError::Cancelled) => {
                                ui.set_pkg_status_is_error(false);
                                ui.set_pkg_status_text(format!("已取消安装 {pkg_name}。").into());
                            }
                            Err(PackageError::Message(err)) => {
                                ui.set_pkg_status_is_error(true);
                                ui.set_pkg_status_text(format!("安装 {pkg_name} 失败：{err}").into());
                            }
                        }
                    }
                    PackageWorkerEvent::UninstallFinished {
                        pkg_name,
                        result,
                        deploy_msg,
                    } => {
                        let mut st = state.borrow_mut();
                        st.active_cancel_token = None;
                        ui.set_pkg_busy(false);
                        ui.set_pkg_progress(0.0);
                        match result {
                            Ok(out) => {
                                st.reload_active_profile();
                                sync_all_widgets(&ui, &st);
                                ui.set_pkg_status_is_error(false);
                                let mut summary = format!(
                                    "已卸载 {pkg_name}：移除 {} 个独占文件",
                                    out.removed_count
                                );
                                if !out.preserved_files.is_empty() {
                                    summary.push_str(&format!(
                                        "，备份并保留 {} 个已修改文件",
                                        out.preserved_files.len()
                                    ));
                                }
                                if let Some(msg) = deploy_msg {
                                    summary.push_str(&format!("；{msg}"));
                                }
                                ui.set_pkg_status_text(summary.into());
                            }
                            Err(err) => {
                                ui.set_pkg_status_is_error(true);
                                ui.set_pkg_status_text(format!("卸载 {pkg_name} 失败：{err}").into());
                            }
                        }
                    }
                    PackageWorkerEvent::UpdatesChecked { result } => {
                        let mut st = state.borrow_mut();
                        st.active_cancel_token = None;
                        ui.set_pkg_busy(false);
                        ui.set_pkg_progress(0.0);
                        match result {
                            Ok(map) => {
                                let mut updates_found = 0usize;
                                for pkg in &st.installed_packages {
                                    if let Some(remote) = map.get(&pkg.id) {
                                        if remote != &pkg.version {
                                            updates_found += 1;
                                        }
                                    }
                                }
                                st.remote_versions = map;
                                sync_packages_ui(&ui, &st);
                                ui.set_pkg_status_is_error(false);
                                if st.installed_packages.is_empty() {
                                    if st.locally_detected_packages.is_empty() {
                                        ui.set_pkg_status_text("当前尚未通过方案库安装任何配置包。".into());
                                    } else {
                                        ui.set_pkg_status_text(
                                            unmanaged_detected_hint(&st.locally_detected_packages)
                                                .into(),
                                        );
                                    }
                                } else if updates_found > 0 {
                                    ui.set_pkg_status_text(
                                        format!("检查完成：发现 {updates_found} 个配置包有可用更新。").into(),
                                    );
                                } else {
                                    ui.set_pkg_status_text("检查完成：所有已安装配置包均为最新版本。".into());
                                }
                            }
                            Err(PackageError::Cancelled) => {
                                ui.set_pkg_status_is_error(false);
                                ui.set_pkg_status_text("已取消更新检查。".into());
                            }
                            Err(PackageError::Message(err)) => {
                                ui.set_pkg_status_is_error(true);
                                ui.set_pkg_status_text(format!("检查更新失败：{err}").into());
                            }
                        }
                    }
                }
            }
        });
    }

    // 高级配置表单与文件编辑器打开 callbacks
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_advanced_file_selected(move |idx| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let mut st = state.borrow_mut();
            st.advanced_file_index = idx;
            st.load_selected_advanced_file();
            sync_advanced_meta_ui(&ui, &st);
        });
    }

    {
        let state = state.clone();
        ui.on_advanced_filter_changed(move |text| {
            let mut st = state.borrow_mut();
            st.advanced_filter = text.to_string();
            st.rebuild_advanced_model();
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_advanced_reload_file_clicked(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let mut st = state.borrow_mut();
            st.load_selected_advanced_file();
            if st.advanced_status.is_none() {
                st.advanced_status = Some((false, "已重新读取文件最新字段。".to_string()));
            }
            sync_advanced_meta_ui(&ui, &st);
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_advanced_open_file_clicked(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let mut st = state.borrow_mut();
            let Some(profile) = st.active_profile.clone() else {
                st.advanced_status = Some((true, "未选择有效的 Rime 配置目录。".to_string()));
                sync_advanced_meta_ui(&ui, &st);
                return;
            };
            let Some(entry) = st.advanced_files.get(st.advanced_file_index as usize).cloned() else {
                st.advanced_status = Some((true, "当前没有可打开的配置文件。".to_string()));
                sync_advanced_meta_ui(&ui, &st);
                return;
            };
            match ensure_openable_file(&profile, &entry)
                .and_then(|path| open_file_in_default_editor(&path).map(|()| path))
            {
                Ok(path) => {
                    st.advanced_status = Some((
                        false,
                        format!(
                            "已使用系统默认编辑器打开：{}（修改保存后可点击“重新读取”）",
                            path.display()
                        ),
                    ));
                    if !entry.exists_on_disk {
                        st.refresh_advanced_files(true);
                    }
                }
                Err(err) => {
                    st.advanced_status = Some((true, err));
                }
            }
            sync_advanced_meta_ui(&ui, &st);
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_advanced_field_text_edited(move |yaml_key, new_text| {
            let mut st = state.borrow_mut();
            st.advanced_pending_edits.insert(
                yaml_key.to_string(),
                PendingAdvancedEdit::RawText(new_text.to_string()),
            );
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_advanced_summary_text(st.advanced_summary_text().into());
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_advanced_field_radio_changed(move |row_idx, yaml_key, sel_b| {
            let mut st = state.borrow_mut();
            let chosen = st
                .advanced_fields_all
                .iter()
                .find(|item| item.yaml_key == yaml_key.as_str())
                .and_then(|item| match &item.control {
                    FieldControl::Radio { options, .. } => {
                        Some(if sel_b { &options[1].value } else { &options[0].value }.clone())
                    }
                    _ => None,
                });
            let Some(val) = chosen else { return };
            st.advanced_pending_edits
                .insert(yaml_key.to_string(), PendingAdvancedEdit::Typed(val));
            let idx = row_idx as usize;
            if let Some(mut row) = st.advanced_model.row_data(idx) {
                row.radio_selected_b = sel_b;
                row.modified = true;
                st.advanced_model.set_row_data(idx, row);
            }
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_advanced_summary_text(st.advanced_summary_text().into());
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_advanced_field_select_changed(move |row_idx, yaml_key, chosen_label| {
            let mut st = state.borrow_mut();
            let matched = st
                .advanced_fields_all
                .iter()
                .find(|item| item.yaml_key == yaml_key.as_str())
                .and_then(|item| match &item.control {
                    FieldControl::Select { options, .. } => options
                        .iter()
                        .enumerate()
                        .find(|(_, opt)| opt.label_zh == chosen_label.as_str())
                        .map(|(i, opt)| (i, opt.value.clone())),
                    _ => None,
                });
            let Some((opt_idx, val)) = matched else {
                return;
            };
            st.advanced_pending_edits
                .insert(yaml_key.to_string(), PendingAdvancedEdit::Typed(val));
            let idx = row_idx as usize;
            if let Some(mut row) = st.advanced_model.row_data(idx) {
                row.select_index = opt_idx as i32;
                row.modified = true;
                st.advanced_model.set_row_data(idx, row);
            }
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_advanced_summary_text(st.advanced_summary_text().into());
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_advanced_field_int_changed(move |yaml_key, new_val| {
            let mut st = state.borrow_mut();
            st.advanced_pending_edits.insert(
                yaml_key.to_string(),
                PendingAdvancedEdit::Typed(serde_yaml_ng::Value::Number(new_val.into())),
            );
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_advanced_summary_text(st.advanced_summary_text().into());
            }
        });
    }

    {
        ui.on_open_source_repo_clicked(move || {
            if let Err(err) = open_url_in_browser("https://github.com/oodzchen/rime-desktop") {
                eprintln!("{err}");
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
