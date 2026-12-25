use crate::app::state::AppState;
use crate::core::config::{
    ASCII_SWITCH_OPTION_SPECS, CAPS_LOCK_OPTION_SPECS, FrontendStyleState,
    KEY_BINDER_ACTION_KIND_SPECS, KEY_BINDER_WHEN_SPECS, MIRROR_PRESET_SPECS, SchemaSwitchesState,
    target_label_zh, targets_for_action_kind,
};
use crate::core::packages::catalog::InspectParamOption;
use crate::core::packages::manifest::InstalledPackage;
use crate::core::packages::registry::{DetectedPackageScope, PackageSource, source_from_spec};
use crate::{
    AdvancedState, GeneralState, KeyBindingRow, KeysState, MainWindow, PackageItemRow,
    PackagesState, RecipeParamRow, SetupState,
};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::collections::{HashMap, HashSet};

fn labels_model(specs: &[(&str, &str)]) -> ModelRc<SharedString> {
    let labels: Vec<SharedString> = specs.iter().map(|&(_, label)| label.into()).collect();
    ModelRc::new(VecModel::from(labels))
}

pub fn find_spec_index(specs: &[(&str, &str)], value: &str) -> i32 {
    specs
        .iter()
        .position(|&(code, _)| code == value)
        .unwrap_or(0) as i32
}

pub fn init_static_options(ui: &MainWindow) {
    let gen_ui = ui.global::<GeneralState>();
    gen_ui.set_caps_lock_options(labels_model(CAPS_LOCK_OPTION_SPECS));
    gen_ui.set_modifier_options(labels_model(ASCII_SWITCH_OPTION_SPECS));

    let keys_ui = ui.global::<KeysState>();
    keys_ui.set_when_options(labels_model(KEY_BINDER_WHEN_SPECS));
    keys_ui.set_action_kind_options(labels_model(KEY_BINDER_ACTION_KIND_SPECS));

    let pkg_ui = ui.global::<PackagesState>();
    let mut mirror_labels: Vec<SharedString> = MIRROR_PRESET_SPECS
        .iter()
        .map(|&(_, label)| label.into())
        .collect();
    mirror_labels.push("自定义".into());
    pkg_ui.set_mirror_preset_options(ModelRc::new(VecModel::from(mirror_labels)));
}

pub fn when_label_zh(when: &str) -> String {
    KEY_BINDER_WHEN_SPECS
        .iter()
        .find(|&&(code, _)| code == when)
        .map(|&(_, label)| label.to_string())
        .unwrap_or_else(|| when.to_string())
}

pub fn action_label_zh(kind: &str, value: &str) -> String {
    let prefix = KEY_BINDER_ACTION_KIND_SPECS
        .iter()
        .find(|&&(code, _)| code == kind)
        .map(|&(_, label)| label)
        .unwrap_or(kind);
    let target = target_label_zh(kind, value);
    format!("{prefix}：{target}")
}

pub fn sync_target_dropdown(ui: &MainWindow, kind_index: i32) {
    let kind = KEY_BINDER_ACTION_KIND_SPECS
        .get(kind_index as usize)
        .map(|&(code, _)| code)
        .unwrap_or("send");
    let keys_ui = ui.global::<KeysState>();
    keys_ui.set_target_value_options(labels_model(targets_for_action_kind(kind)));
    keys_ui.set_new_binding_target_index(0);
}

pub fn sync_detected_profiles_ui(ui: &MainWindow, st: &AppState) {
    let mut labels: Vec<SharedString> = st
        .detected_profiles
        .iter()
        .map(|p| p.label.clone().into())
        .collect();
    labels.push("自定义目录".into());
    let setup_ui = ui.global::<SetupState>();
    setup_ui.set_preset_labels(ModelRc::new(VecModel::from(labels)));
    let has_detected = !st.detected_profiles.is_empty();
    setup_ui.set_has_detected_profiles(has_detected);
    if has_detected {
        setup_ui.set_setup_manual_mode(false);
    }
}

pub fn sync_all_widgets(ui: &MainWindow, st: &AppState) {
    let setup_ui = ui.global::<SetupState>();
    if let Some(profile) = &st.active_profile {
        let dir_str = profile.user_dir.to_string_lossy().to_string();
        let idx = st.preset_index_for_active();
        setup_ui.set_dir_input(dir_str.into());
        setup_ui.set_selected_preset_index(idx);
        setup_ui.set_is_custom_dir(st.is_custom_index(idx));
        setup_ui.set_directory_configured(true);
    } else {
        setup_ui.set_directory_configured(false);
        if let Some(first) = st.detected_profiles.first() {
            setup_ui.set_selected_preset_index(0);
            setup_ui.set_is_custom_dir(false);
            setup_ui.set_dir_input(first.user_dir.to_string_lossy().to_string().into());
        } else {
            setup_ui.set_selected_preset_index(0);
            setup_ui.set_is_custom_dir(true);
            setup_ui.set_dir_input(SharedString::default());
        }
    }

    let schema_labels: Vec<SharedString> = st
        .discovered_schemas
        .iter()
        .map(|s| s.display_name.clone().into())
        .collect();
    let gen_ui = ui.global::<GeneralState>();
    gen_ui.set_schema_options(ModelRc::new(VecModel::from(schema_labels)));
    gen_ui.set_active_schema_index(st.active_schema_index());

    gen_ui.set_page_size(st.config.page_size);
    gen_ui.set_switcher_hotkey(st.config.primary_switcher_hotkey().into());
    gen_ui.set_capturing_switcher_hotkey(false);
    gen_ui.set_opt_digit_separator_ascii(st.config.digit_separator_ascii);
    gen_ui.set_opt_spelling_hints(st.config.show_spelling_hints);
    sync_schema_switches_ui(ui, &st.config.switches);
    sync_frontend_style_ui(ui, &st.config.frontend_style);

    gen_ui.set_good_old_caps_lock(st.config.good_old_caps_lock);
    gen_ui.set_caps_lock_index(find_spec_index(
        CAPS_LOCK_OPTION_SPECS,
        &st.config.caps_lock,
    ));
    gen_ui.set_shift_l_index(find_spec_index(
        ASCII_SWITCH_OPTION_SPECS,
        &st.config.shift_l,
    ));
    gen_ui.set_shift_r_index(find_spec_index(
        ASCII_SWITCH_OPTION_SPECS,
        &st.config.shift_r,
    ));
    gen_ui.set_control_l_index(find_spec_index(
        ASCII_SWITCH_OPTION_SPECS,
        &st.config.control_l,
    ));
    gen_ui.set_control_r_index(find_spec_index(
        ASCII_SWITCH_OPTION_SPECS,
        &st.config.control_r,
    ));

    sync_bindings(ui, st);
    sync_packages_ui(ui, st);
    sync_advanced_meta_ui(ui, st);
}

pub fn sync_advanced_meta_ui(ui: &MainWindow, st: &AppState) {
    let options: Vec<SharedString> = st
        .advanced_files
        .iter()
        .map(|f| f.display_label.clone().into())
        .collect();
    let adv_ui = ui.global::<AdvancedState>();
    adv_ui.set_advanced_file_options(ModelRc::new(VecModel::from(options)));
    adv_ui.set_advanced_selected_file_index(st.advanced_file_index);
    adv_ui.set_advanced_file_path_hint(st.advanced_path_hint().into());
    adv_ui.set_advanced_summary_text(st.advanced_summary_text().into());
    adv_ui.set_advanced_filter_text(st.advanced_filter.clone().into());
    if let Some((is_err, ref msg)) = st.advanced_status {
        adv_ui.set_advanced_status_is_error(is_err);
        adv_ui.set_advanced_status_text(msg.clone().into());
    } else {
        adv_ui.set_advanced_status_is_error(false);
        adv_ui.set_advanced_status_text(SharedString::default());
    }
}

pub fn sync_schema_switches_ui(ui: &MainWindow, sw: &SchemaSwitchesState) {
    let gen_ui = ui.global::<GeneralState>();
    gen_ui.set_has_sw_ascii_mode(sw.ascii_mode.supported);
    gen_ui.set_opt_sw_ascii_mode(sw.ascii_mode.enabled);
    gen_ui.set_has_sw_ascii_punct(sw.ascii_punct.supported);
    gen_ui.set_opt_sw_ascii_punct(sw.ascii_punct.enabled);
    gen_ui.set_has_sw_traditional(sw.traditional.supported);
    gen_ui.set_opt_sw_traditional(sw.traditional.enabled);
    gen_ui.set_has_sw_emoji(sw.emoji.supported);
    gen_ui.set_opt_sw_emoji(sw.emoji.enabled);
    gen_ui.set_has_sw_full_shape(sw.full_shape.supported);
    gen_ui.set_opt_sw_full_shape(sw.full_shape.enabled);
    gen_ui.set_has_sw_single_char(sw.single_char.supported);
    gen_ui.set_opt_sw_single_char(sw.single_char.enabled);
}

pub fn sync_frontend_style_ui(ui: &MainWindow, fs_state: &FrontendStyleState) {
    let gen_ui = ui.global::<GeneralState>();
    gen_ui.set_has_frontend_style(fs_state.supported);
    gen_ui.set_style_horizontal(fs_state.horizontal);
    gen_ui.set_style_inline_preedit(fs_state.inline_preedit);
    let labels: Vec<SharedString> = fs_state
        .color_scheme_options
        .iter()
        .map(|o| o.label_zh.clone().into())
        .collect();
    gen_ui.set_style_color_scheme_options(ModelRc::new(VecModel::from(labels)));
    let scheme_idx = fs_state
        .color_scheme_options
        .iter()
        .position(|o| o.id == fs_state.color_scheme)
        .unwrap_or(0) as i32;
    gen_ui.set_style_color_scheme_index(scheme_idx);
    gen_ui.set_style_supports_font_point(fs_state.supports_font_point);
    gen_ui.set_style_font_point(fs_state.font_point);
    gen_ui.set_style_is_weasel(fs_state.is_weasel);
    gen_ui.set_style_paging_on_scroll(fs_state.paging_on_scroll);
    gen_ui.set_style_display_tray_icon(fs_state.display_tray_icon);
}

pub fn mirror_preset_index_for(prefix: &str) -> i32 {
    let normalized = prefix.trim().trim_end_matches('/');
    MIRROR_PRESET_SPECS
        .iter()
        .position(|&(url, _)| url.trim_end_matches('/') == normalized)
        .unwrap_or(MIRROR_PRESET_SPECS.len()) as i32
}

pub fn unmanaged_detected_hint(detected: &HashMap<String, DetectedPackageScope>) -> String {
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

pub fn sync_packages_ui(ui: &MainWindow, st: &AppState) {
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
            repo_url: entry.source.repo_url().into(),
            category: entry.category.clone().into(),
            description: entry.description.clone().into(),
            installed,
            can_uninstall: managed && !entry.is_base_distribution,
            status_label: status_label.into(),
            has_update,
        });
    }

    for pkg in &st.installed_packages {
        if seen_ids.contains(pkg.id.as_str()) {
            continue;
        }
        let remote_ver = st.remote_versions.get(&pkg.id).cloned().unwrap_or_default();
        let has_update = !remote_ver.is_empty() && pkg.version != remote_ver;
        let status_label = if has_update {
            format!("已安装 {} · 有新版本 {}", pkg.version, remote_ver)
        } else {
            format!("已安装 {} ({} 文件)", pkg.version, pkg.files.len())
        };
        let (repo_label, repo_url, category) = match source_from_spec(&pkg.source_spec) {
            Ok(PackageSource::LocalImport { path, .. }) => {
                (path.display().to_string(), String::new(), "本地导入")
            }
            Ok(src) => (src.repo().to_string(), src.repo_url(), "自定义配方"),
            Err(_) => (pkg.id.clone(), String::new(), "自定义配方"),
        };
        rows.push(PackageItemRow {
            id: pkg.id.clone().into(),
            name: pkg.name.clone().into(),
            repo: repo_label.into(),
            repo_url: repo_url.into(),
            category: category.into(),
            description: format!("来源标识：{}", pkg.source_spec).into(),
            installed: true,
            can_uninstall: true,
            status_label: status_label.into(),
            has_update,
        });
    }

    let pkg_ui = ui.global::<PackagesState>();
    pkg_ui.set_package_items(ModelRc::new(VecModel::from(rows)));
    pkg_ui.set_installed_package_count(installed_union_ids.len() as i32);
    pkg_ui.set_package_filter(st.package_filter);
    pkg_ui.set_mirror_prefix_input(st.network.mirror_prefix.clone().into());
    pkg_ui.set_mirror_preset_index(mirror_preset_index_for(&st.network.mirror_prefix));
    pkg_ui.set_proxy_url_input(st.network.proxy_url.clone().into());
}

pub fn sync_bindings(ui: &MainWindow, st: &AppState) {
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
    ui.global::<KeysState>()
        .set_key_bindings(ModelRc::new(VecModel::from(binding_rows)));
}

fn params_to_model(params: &[InspectParamOption]) -> ModelRc<RecipeParamRow> {
    let rows: Vec<RecipeParamRow> = params
        .iter()
        .map(|p| {
            let options: Vec<SharedString> = p.options.iter().map(|s| s.clone().into()).collect();
            let selected_index = p
                .options
                .iter()
                .position(|opt| opt == &p.value)
                .unwrap_or(0) as i32;
            RecipeParamRow {
                name: p.name.clone().into(),
                description: p.description.clone().into(),
                required: p.required,
                value: p.value.clone().into(),
                options: ModelRc::new(VecModel::from(options)),
                selected_index,
            }
        })
        .collect();
    ModelRc::new(VecModel::from(rows))
}

pub fn sync_custom_inspection_ui(ui: &MainWindow, st: &AppState) {
    let pkg_ui = ui.global::<PackagesState>();
    let Some(insp) = &st.custom_inspection else {
        pkg_ui.set_custom_recipe_has_inspection(false);
        pkg_ui.set_custom_recipe_summary(SharedString::default());
        pkg_ui.set_custom_recipe_sub_options(ModelRc::default());
        pkg_ui.set_custom_recipe_sub_index(0);
        pkg_ui.set_custom_recipe_sub_desc(SharedString::default());
        pkg_ui.set_custom_recipe_params(ModelRc::default());
        pkg_ui.set_custom_recipe_deps_hint(SharedString::default());
        return;
    };

    pkg_ui.set_custom_recipe_has_inspection(true);
    pkg_ui.set_custom_recipe_summary(insp.summary.clone().into());
    let sub_labels: Vec<SharedString> = insp
        .sub_recipes
        .iter()
        .map(|r| r.label.clone().into())
        .collect();
    pkg_ui.set_custom_recipe_sub_options(ModelRc::new(VecModel::from(sub_labels)));
    pkg_ui.set_custom_recipe_sub_index(insp.selected_recipe_index as i32);

    if let Some(sub) = insp.sub_recipes.get(insp.selected_recipe_index) {
        pkg_ui.set_custom_recipe_sub_desc(sub.description.clone().into());
        pkg_ui.set_custom_recipe_params(params_to_model(&sub.params));
        let deps_hint = if sub.dependencies.is_empty() {
            String::new()
        } else {
            format!("自动依赖：{}", sub.dependencies.join("、"))
        };
        pkg_ui.set_custom_recipe_deps_hint(deps_hint.into());
    } else {
        pkg_ui.set_custom_recipe_sub_desc(SharedString::default());
        pkg_ui.set_custom_recipe_params(ModelRc::default());
        pkg_ui.set_custom_recipe_deps_hint(SharedString::default());
    }
}

pub fn sync_local_import_ui(ui: &MainWindow, st: &AppState) {
    let pkg_ui = ui.global::<PackagesState>();
    pkg_ui.set_local_import_ignore_recipe(st.local_import_ignore_recipe);
    pkg_ui.set_local_import_overwrite_user_data(st.local_import_overwrite_user_data);

    let Some(preview) = &st.local_import_preview else {
        pkg_ui.set_local_import_ready(false);
        pkg_ui.set_local_import_kind_label(SharedString::default());
        pkg_ui.set_local_import_summary(SharedString::default());
        pkg_ui.set_local_import_has_recipe(false);
        pkg_ui.set_local_import_sub_options(ModelRc::default());
        pkg_ui.set_local_import_sub_index(0);
        pkg_ui.set_local_import_sub_desc(SharedString::default());
        pkg_ui.set_local_import_params(ModelRc::default());
        return;
    };

    pkg_ui.set_local_import_ready(true);
    pkg_ui.set_local_import_path(preview.source_path.to_string_lossy().to_string().into());
    pkg_ui.set_local_import_is_zip(preview.is_zip);
    pkg_ui.set_local_import_kind_label(preview.kind.label_zh().into());
    pkg_ui.set_local_import_summary(preview.summary.clone().into());
    pkg_ui.set_local_import_has_recipe(preview.has_recipe());

    let sub_labels: Vec<SharedString> = preview
        .sub_recipes
        .iter()
        .map(|r| r.label.clone().into())
        .collect();
    pkg_ui.set_local_import_sub_options(ModelRc::new(VecModel::from(sub_labels)));
    pkg_ui.set_local_import_sub_index(preview.selected_recipe_index as i32);

    if let Some(sub) = preview.sub_recipes.get(preview.selected_recipe_index) {
        pkg_ui.set_local_import_sub_desc(sub.description.clone().into());
        pkg_ui.set_local_import_params(params_to_model(&sub.params));
    } else {
        pkg_ui.set_local_import_sub_desc(SharedString::default());
        pkg_ui.set_local_import_params(ModelRc::default());
    }
}

pub fn format_bytes_short(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.0} KB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}
