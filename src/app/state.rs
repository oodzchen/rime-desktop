use crate::core::advanced::{
    AdvancedFieldItem, AdvancedFileEntry, AdvancedSaveTarget, FieldControl, PendingAdvancedEdit,
    compile_pending_edits, discover_advanced_files, format_flow_yaml, load_advanced_fields,
    save_advanced_file_edits,
};
use crate::core::config::{
    FrontendStyleState, RimeConfigState, SchemaSwitchesState, load_effective_config_bundle,
    load_frontend_style, load_schema_settings,
};
use crate::core::packages::RecipeInspection;
use crate::core::packages::fetcher::CancelToken;
use crate::core::packages::local_import::LocalImportPreview;
use crate::core::packages::manifest::{InstalledPackage, load_manifest};
use crate::core::packages::registry::{
    CatalogEntry, DetectedPackageScope, builtin_catalog, detect_local_packages,
};
use crate::core::patch::{
    render_custom_yaml, render_frontend_custom_yaml, render_schema_custom_yaml, save_custom_yaml,
    save_yaml_with_backup, update_user_yaml,
};
use crate::core::schema::{SchemaEntry, scan_schemas, schema_file_exists};
use crate::platform::{
    NetworkSettings, RimeProfile, detect_profiles, load_saved_app_config,
    query_active_schema_runtime, resolve_profile_for_dir,
};
use crate::{AdvancedFieldRow, AppTab, ControlKind};
use slint::{ModelRc, SharedString, VecModel};
use std::collections::HashMap;
use std::fs;
use std::rc::Rc;

pub struct PersistResult {
    pub profile: RimeProfile,
    pub reapply_schema: Option<String>,
    pub ascii_mode_override: Option<bool>,
    pub user_yaml_updates: Vec<(String, bool)>,
    pub reset_runtime_switches: bool,
}

pub struct AppState {
    pub detected_profiles: Vec<RimeProfile>,
    pub active_profile: Option<RimeProfile>,
    pub discovered_schemas: Vec<SchemaEntry>,
    pub config: RimeConfigState,
    pub initial_active_schema: String,
    pub initial_spelling_hints: bool,
    pub initial_switches: SchemaSwitchesState,
    pub initial_frontend_style: FrontendStyleState,
    pub existing_custom_raw: Option<String>,
    pub network: NetworkSettings,
    pub catalog: Vec<CatalogEntry>,
    pub installed_packages: Vec<InstalledPackage>,
    pub locally_detected_packages: HashMap<String, DetectedPackageScope>,
    pub remote_versions: HashMap<String, String>,
    pub package_filter: i32,
    pub active_cancel_token: Option<CancelToken>,
    pub custom_inspection: Option<RecipeInspection>,
    pub local_import_preview: Option<LocalImportPreview>,
    pub local_import_ignore_recipe: bool,
    pub local_import_overwrite_user_data: bool,
    pub active_tab: AppTab,
    pub advanced_needs_reload: bool,
    pub advanced_preserve_filename: bool,
    pub advanced_files: Vec<AdvancedFileEntry>,
    pub advanced_file_index: i32,
    pub advanced_fields_all: Vec<AdvancedFieldItem>,
    pub advanced_key_index: HashMap<String, usize>,
    pub advanced_search_haystacks: Vec<String>,
    pub advanced_select_models: Vec<Option<ModelRc<SharedString>>>,
    pub advanced_filter: String,
    pub advanced_pending_edits: HashMap<String, PendingAdvancedEdit>,
    pub advanced_status: Option<(bool, String)>,
    pub advanced_model: Rc<VecModel<AdvancedFieldRow>>,
}

impl AppState {
    pub fn new(force_setup: bool) -> Self {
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
            custom_inspection: None,
            local_import_preview: None,
            local_import_ignore_recipe: false,
            local_import_overwrite_user_data: false,
            active_tab: AppTab::General,
            advanced_needs_reload: false,
            advanced_preserve_filename: false,
            advanced_files: Vec::new(),
            advanced_file_index: 0,
            advanced_fields_all: Vec::new(),
            advanced_key_index: HashMap::new(),
            advanced_search_haystacks: Vec::new(),
            advanced_select_models: Vec::new(),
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

    pub fn reload_active_profile(&mut self) {
        let Some(profile) = self.active_profile.clone() else {
            return;
        };
        let live_schema = query_active_schema_runtime(&profile);
        let bundle = load_effective_config_bundle(
            &profile.user_dir,
            &profile.shared_dirs,
            live_schema.as_deref(),
        );
        self.config = bundle.config;
        self.existing_custom_raw = bundle.existing_custom_raw;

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
        if self.config.active_schema.is_empty()
            && let Some(first) = self.discovered_schemas.first()
        {
            self.config.active_schema = first.schema_id.clone();
            let settings = load_schema_settings(
                &profile.user_dir,
                &profile.shared_dirs,
                &self.config.active_schema,
            );
            self.config.show_spelling_hints = settings.show_spelling_hints;
            self.config.switches = settings.switches;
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
        if self.active_tab == AppTab::Advanced {
            self.refresh_advanced_files(false);
            self.advanced_needs_reload = false;
        } else {
            self.advanced_pending_edits.clear();
            self.advanced_needs_reload = true;
            self.advanced_preserve_filename = false;
        }
    }

    pub fn ensure_advanced_loaded(&mut self) {
        if self.advanced_needs_reload {
            let preserve = self.advanced_preserve_filename;
            self.refresh_advanced_files(preserve);
            self.advanced_needs_reload = false;
            self.advanced_preserve_filename = false;
        }
    }

    pub fn refresh_advanced_files(&mut self, preserve_filename: bool) {
        let Some(profile) = self.active_profile.as_ref() else {
            self.advanced_files.clear();
            self.advanced_file_index = 0;
            self.advanced_fields_all.clear();
            self.advanced_key_index.clear();
            self.advanced_search_haystacks.clear();
            self.advanced_select_models.clear();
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

    pub fn load_selected_advanced_file(&mut self) {
        self.advanced_pending_edits.clear();
        self.advanced_fields_all.clear();
        self.advanced_key_index.clear();
        self.advanced_search_haystacks.clear();
        self.advanced_select_models.clear();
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
                self.advanced_key_index.reserve(fields.len());
                self.advanced_search_haystacks.reserve(fields.len());
                self.advanced_select_models.reserve(fields.len());
                for (idx, item) in fields.iter().enumerate() {
                    self.advanced_key_index.insert(item.yaml_key.clone(), idx);
                    let extra = match &item.control {
                        FieldControl::Radio { options, .. } => {
                            format!("{} {}", options[0].label_zh, options[1].label_zh)
                        }
                        FieldControl::Select { options, .. } => options
                            .iter()
                            .map(|o| o.label_zh.as_str())
                            .collect::<Vec<_>>()
                            .join(" "),
                        FieldControl::Int { value, .. } => value.to_string(),
                        FieldControl::Text { value, .. } => value.clone(),
                    };
                    let hay = format!(
                        "{}\n{}\n{}\n{}",
                        item.label_zh.to_lowercase(),
                        item.yaml_key.to_lowercase(),
                        item.section_zh.to_lowercase(),
                        extra.to_lowercase()
                    );
                    self.advanced_search_haystacks.push(hay);
                    let select_model = match &item.control {
                        FieldControl::Select { options, .. } => {
                            let labels: Vec<SharedString> = options
                                .iter()
                                .map(|opt| SharedString::from(opt.label_zh.as_str()))
                                .collect();
                            Some(ModelRc::new(VecModel::from(labels)))
                        }
                        _ => None,
                    };
                    self.advanced_select_models.push(select_model);
                }
                self.advanced_fields_all = fields;
                self.advanced_status = None;
            }
            Err(err) => {
                self.advanced_status = Some((true, err));
            }
        }
        self.rebuild_advanced_model();
    }

    pub fn advanced_summary_text(&self) -> String {
        let total = self.advanced_fields_all.len();
        let dirty = self.advanced_pending_edits.len();
        if dirty == 0 {
            format!("共 {total} 项字段")
        } else {
            format!("共 {total} 项字段 · {dirty} 项待保存")
        }
    }

    pub fn rebuild_advanced_model(&self) {
        let query = self.advanced_filter.trim().to_lowercase();
        let mut last_section: Option<&str> = None;
        let mut rows = Vec::new();

        for (idx, item) in self.advanced_fields_all.iter().enumerate() {
            let pending = self.advanced_pending_edits.get(&item.yaml_key);
            let modified = pending.is_some();

            if !query.is_empty() {
                let base_hit = self
                    .advanced_search_haystacks
                    .get(idx)
                    .is_some_and(|hay| hay.contains(&query));
                let pending_hit = pending.is_some_and(|p| match p {
                    PendingAdvancedEdit::RawText(s) => s.to_lowercase().contains(&query),
                    PendingAdvancedEdit::Typed(v) => {
                        format_flow_yaml(v).to_lowercase().contains(&query)
                    }
                });
                if !base_hit && !pending_hit {
                    continue;
                }
            }

            let show_section_header = last_section != Some(item.section_zh.as_str());
            last_section = Some(item.section_zh.as_str());

            let mut row = AdvancedFieldRow {
                yaml_key: item.yaml_key.clone().into(),
                label_zh: item.label_zh.clone().into(),
                section_zh: item.section_zh.clone().into(),
                show_section_header,
                control_kind: ControlKind::Text,
                is_complex_yaml: false,
                value_text: SharedString::default(),
                radio_label_a: SharedString::default(),
                radio_label_b: SharedString::default(),
                radio_selected_b: false,
                select_options: ModelRc::default(),
                select_index: 0,
                int_value: 0,
                int_min: 0,
                int_max: 0,
                modified,
            };

            match &item.control {
                FieldControl::Radio {
                    options,
                    selected_b,
                } => {
                    row.control_kind = ControlKind::Radio;
                    row.radio_label_a = options[0].label_zh.clone().into();
                    row.radio_label_b = options[1].label_zh.clone().into();
                    row.radio_selected_b = match pending {
                        Some(PendingAdvancedEdit::Typed(v)) => *v == options[1].value,
                        _ => *selected_b,
                    };
                }
                FieldControl::Select {
                    options,
                    selected_index,
                } => {
                    row.control_kind = ControlKind::Select;
                    row.select_options = self
                        .advanced_select_models
                        .get(idx)
                        .and_then(|m| m.clone())
                        .unwrap_or_default();
                    let cur_idx = match pending {
                        Some(PendingAdvancedEdit::Typed(v)) => options
                            .iter()
                            .position(|opt| opt.value == *v)
                            .unwrap_or(*selected_index),
                        _ => *selected_index,
                    };
                    row.select_index = cur_idx as i32;
                }
                FieldControl::Int { value, min, max } => {
                    row.control_kind = ControlKind::Int;
                    let cur_val = match pending {
                        Some(PendingAdvancedEdit::Typed(v)) => v
                            .as_i64()
                            .and_then(|n| i32::try_from(n).ok())
                            .unwrap_or(*value),
                        _ => *value,
                    };
                    row.int_value = cur_val.clamp(*min, *max);
                    row.int_min = *min;
                    row.int_max = *max;
                }
                FieldControl::Text {
                    value,
                    is_complex_yaml,
                } => {
                    row.control_kind = ControlKind::Text;
                    row.is_complex_yaml = *is_complex_yaml;
                    row.value_text = match pending {
                        Some(PendingAdvancedEdit::RawText(s)) => s.clone().into(),
                        _ => value.clone().into(),
                    };
                }
            }

            rows.push(row);
        }

        self.advanced_model.set_vec(rows);
    }

    pub fn advanced_path_hint(&self) -> String {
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

    pub fn rendered_yaml(&self) -> String {
        render_custom_yaml(self.existing_custom_raw.as_deref(), &self.config)
    }

    pub fn preset_index_for_active(&self) -> i32 {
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

    pub fn is_custom_index(&self, idx: i32) -> bool {
        (idx as usize) >= self.detected_profiles.len()
    }

    pub fn active_schema_index(&self) -> i32 {
        self.discovered_schemas
            .iter()
            .position(|s| s.schema_id == self.config.active_schema)
            .unwrap_or(0) as i32
    }

    pub fn persist_all(&mut self) -> Result<PersistResult, String> {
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

        if !all_switch_updates.is_empty() || schema_changed {
            let schema_arg = if schema_changed {
                Some(active_schema.as_str())
            } else {
                None
            };
            if let Err(e) = update_user_yaml(&profile.user_dir, schema_arg, &all_switch_updates) {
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
            if self.advanced_needs_reload {
                self.ensure_advanced_loaded();
            }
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
        let ascii_mode_override =
            if reapply_schema.is_some() && self.config.switches.ascii_mode.supported {
                Some(self.config.switches.ascii_mode.enabled)
            } else {
                None
            };
        let reset_runtime_switches = switches_changed
            || schema_changed
            || advanced_written
            || !all_switch_updates.is_empty();

        Ok(PersistResult {
            profile,
            reapply_schema,
            ascii_mode_override,
            user_yaml_updates: all_switch_updates,
            reset_runtime_switches,
        })
    }
}
