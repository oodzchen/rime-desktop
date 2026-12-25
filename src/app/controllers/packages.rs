use crate::app::state::AppState;
use crate::app::viewmodel::{
    mirror_preset_index_for, sync_all_widgets, sync_custom_inspection_ui, sync_local_import_ui,
    sync_packages_ui, unmanaged_detected_hint,
};
use crate::app::worker::{
    PackageWorkerEvent, spawn_check_updates_task, spawn_inspect_local_import_task,
    spawn_inspect_recipe_task, spawn_install_task, spawn_local_import_task, spawn_open_url,
    spawn_uninstall_task,
};
use crate::core::config::MIRROR_PRESET_SPECS;
use crate::core::packages::build_entry_from_inspection;
use crate::core::packages::fetcher::{CancelToken, PackageError};
use crate::core::packages::local_import::LocalImportRequest;
use crate::core::packages::registry::{
    CatalogEntry, PackageSource, parse_custom_spec, source_from_spec,
};
use crate::platform::{NetworkSettings, SavedAppConfig, save_app_config};
use crate::{MainWindow, PackagesState};
use slint::{ComponentHandle, SharedString};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

pub fn bind(
    ui: &MainWindow,
    state: &Rc<RefCell<AppState>>,
    events: &Arc<Mutex<VecDeque<PackageWorkerEvent>>>,
) {
    let pkg_ui = ui.global::<PackagesState>();

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        pkg_ui.on_package_filter_changed(move |filter| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let mut st = state.borrow_mut();
            st.package_filter = filter;
            sync_packages_ui(&ui, &st);
        });
    }

    {
        let ui_weak = ui.as_weak();
        pkg_ui.on_mirror_preset_selected(move |idx| {
            let Some(ui) = ui_weak.upgrade() else { return };
            if let Some(&(url, _)) = MIRROR_PRESET_SPECS.get(idx as usize) {
                ui.global::<PackagesState>()
                    .set_mirror_prefix_input(url.into());
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        pkg_ui.on_open_network_dialog(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let p_ui = ui.global::<PackagesState>();
            let st = state.borrow();
            p_ui.set_mirror_prefix_input(st.network.mirror_prefix.clone().into());
            p_ui.set_mirror_preset_index(mirror_preset_index_for(&st.network.mirror_prefix));
            p_ui.set_proxy_url_input(st.network.proxy_url.clone().into());
            p_ui.set_show_network_dialog(true);
        });
    }

    {
        let ui_weak = ui.as_weak();
        pkg_ui.on_dismiss_pkg_status(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let p_ui = ui.global::<PackagesState>();
            if !p_ui.get_pkg_busy() {
                p_ui.set_pkg_status_text(SharedString::default());
                p_ui.set_pkg_status_is_error(false);
            }
        });
    }

    pkg_ui.on_open_package_repo(move |url| {
        let trimmed = url.trim().to_string();
        if !trimmed.is_empty() {
            spawn_open_url(trimmed);
        }
    });

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        pkg_ui.on_save_network_settings(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let p_ui = ui.global::<PackagesState>();
            let mut st = state.borrow_mut();
            let mirror = p_ui.get_mirror_prefix_input().trim().to_string();
            let proxy = p_ui.get_proxy_url_input().trim().to_string();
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
                        p_ui.set_show_network_dialog(false);
                        p_ui.set_pkg_status_is_error(false);
                        p_ui.set_pkg_status_text("已保存网络镜像与代理设置。".into());
                    }
                    Err(e) => {
                        p_ui.set_pkg_status_is_error(true);
                        p_ui.set_pkg_status_text(e.into());
                    }
                }
            } else {
                p_ui.set_show_network_dialog(false);
                p_ui.set_pkg_status_is_error(false);
                p_ui.set_pkg_status_text("已在当前会话应用网络设置。".into());
            }
            sync_packages_ui(&ui, &st);
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        pkg_ui.on_custom_recipe_input_edited(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let mut st = state.borrow_mut();
            if st.custom_inspection.is_some() {
                st.custom_inspection = None;
                sync_custom_inspection_ui(&ui, &st);
            }
            ui.global::<PackagesState>()
                .set_custom_recipe_error(SharedString::default());
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        let events = events.clone();
        pkg_ui.on_inspect_custom_recipe(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let p_ui = ui.global::<PackagesState>();
            let raw = p_ui.get_custom_recipe_input().trim().to_string();
            if let Err(e) = parse_custom_spec(&raw) {
                p_ui.set_custom_recipe_error(e.into());
                return;
            }
            spawn_inspect_recipe_task(&ui, &state, &events, raw, false, None);
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        pkg_ui.on_custom_recipe_sub_selected(move |idx| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let mut st = state.borrow_mut();
            if let Some(insp) = st.custom_inspection.as_mut()
                && idx >= 0
                && (idx as usize) < insp.sub_recipes.len()
            {
                insp.selected_recipe_index = idx as usize;
            }
            sync_custom_inspection_ui(&ui, &st);
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        pkg_ui.on_custom_recipe_param_changed(move |param_idx, val| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let mut st = state.borrow_mut();
            if let Some(insp) = st.custom_inspection.as_mut()
                && let Some(sub) = insp.sub_recipes.get_mut(insp.selected_recipe_index)
                && let Some(p) = sub.params.get_mut(param_idx as usize)
            {
                p.value = val.to_string();
            }
            ui.global::<PackagesState>()
                .set_custom_recipe_error(SharedString::default());
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        let events = events.clone();
        pkg_ui.on_install_custom_recipe(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let p_ui = ui.global::<PackagesState>();
            let raw = p_ui.get_custom_recipe_input().trim().to_string();
            if let Err(e) = parse_custom_spec(&raw) {
                p_ui.set_custom_recipe_error(e.into());
                return;
            }

            let ready_entry = {
                let st = state.borrow();
                st.custom_inspection
                    .as_ref()
                    .filter(|insp| insp.raw_spec == raw)
                    .map(|insp| {
                        let params = insp
                            .sub_recipes
                            .get(insp.selected_recipe_index)
                            .map(|s| s.params.as_slice())
                            .unwrap_or(&[]);
                        build_entry_from_inspection(insp, insp.selected_recipe_index, params)
                    })
            };

            match ready_entry {
                Some(Ok(entry)) => {
                    p_ui.set_custom_recipe_error(SharedString::default());
                    p_ui.set_show_custom_recipe_dialog(false);
                    spawn_install_task(&ui, &state, &events, entry);
                }
                Some(Err(err)) => {
                    p_ui.set_custom_recipe_error(err.into());
                }
                None => {
                    spawn_inspect_recipe_task(&ui, &state, &events, raw, true, None);
                }
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        pkg_ui.on_open_local_import_dialog(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let mut st = state.borrow_mut();
            st.local_import_preview = None;
            st.local_import_ignore_recipe = false;
            st.local_import_overwrite_user_data = false;
            let p_ui = ui.global::<PackagesState>();
            p_ui.set_local_import_path(SharedString::default());
            p_ui.set_local_import_error(SharedString::default());
            p_ui.set_local_import_inspecting(false);
            sync_local_import_ui(&ui, &st);
            p_ui.set_show_local_import_dialog(true);
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        let events = events.clone();
        pkg_ui.on_pick_local_import_folder(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let user_dir = {
                let st = state.borrow();
                let Some(prof) = st.active_profile.as_ref() else {
                    ui.global::<PackagesState>()
                        .set_local_import_error("请先配置 Rime 用户目录".into());
                    return;
                };
                prof.user_dir.clone()
            };
            let ui_handle = ui.as_weak();
            let queue = events.clone();
            std::thread::spawn(move || {
                let mut dialog = rfd::FileDialog::new().set_title("选择要导入的 Rime 配置文件夹");
                if let Some(home) = dirs::home_dir() {
                    dialog = dialog.set_directory(home);
                }
                if let Some(picked) = dialog.pick_folder() {
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = ui_handle.upgrade() {
                            let ignore = ui
                                .global::<PackagesState>()
                                .get_local_import_ignore_recipe();
                            spawn_inspect_local_import_task(&ui, &queue, picked, user_dir, ignore);
                        }
                    });
                }
            });
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        let events = events.clone();
        pkg_ui.on_pick_local_import_zip(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let user_dir = {
                let st = state.borrow();
                let Some(prof) = st.active_profile.as_ref() else {
                    ui.global::<PackagesState>()
                        .set_local_import_error("请先配置 Rime 用户目录".into());
                    return;
                };
                prof.user_dir.clone()
            };
            let ui_handle = ui.as_weak();
            let queue = events.clone();
            std::thread::spawn(move || {
                let mut dialog = rfd::FileDialog::new()
                    .set_title("选择要导入的 Rime 配置 ZIP 压缩包")
                    .add_filter("ZIP 压缩包", &["zip"]);
                if let Some(home) = dirs::home_dir() {
                    dialog = dialog.set_directory(home);
                }
                if let Some(picked) = dialog.pick_file() {
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = ui_handle.upgrade() {
                            let ignore = ui
                                .global::<PackagesState>()
                                .get_local_import_ignore_recipe();
                            spawn_inspect_local_import_task(&ui, &queue, picked, user_dir, ignore);
                        }
                    });
                }
            });
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        let events = events.clone();
        pkg_ui.on_local_import_ignore_recipe_toggled(move |checked| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let re_inspect = {
                let mut st = state.borrow_mut();
                st.local_import_ignore_recipe = checked;
                let user_dir = st.active_profile.as_ref().map(|p| p.user_dir.clone());
                let src_path = st
                    .local_import_preview
                    .as_ref()
                    .map(|p| p.source_path.clone());
                sync_local_import_ui(&ui, &st);
                user_dir.zip(src_path)
            };
            if let Some((user_dir, src_path)) = re_inspect {
                spawn_inspect_local_import_task(&ui, &events, src_path, user_dir, checked);
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        pkg_ui.on_local_import_sub_selected(move |idx| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let mut st = state.borrow_mut();
            if let Some(preview) = st.local_import_preview.as_mut()
                && idx >= 0
                && (idx as usize) < preview.sub_recipes.len()
            {
                preview.selected_recipe_index = idx as usize;
            }
            sync_local_import_ui(&ui, &st);
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        pkg_ui.on_local_import_param_changed(move |param_idx, val| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let mut st = state.borrow_mut();
            if let Some(preview) = st.local_import_preview.as_mut()
                && let Some(sub) = preview.sub_recipes.get_mut(preview.selected_recipe_index)
                && let Some(p) = sub.params.get_mut(param_idx as usize)
            {
                p.value = val.to_string();
            }
            ui.global::<PackagesState>()
                .set_local_import_error(SharedString::default());
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        pkg_ui.on_local_import_overwrite_toggled(move |checked| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let mut st = state.borrow_mut();
            st.local_import_overwrite_user_data = checked;
            ui.global::<PackagesState>()
                .set_local_import_overwrite_user_data(checked);
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        let events = events.clone();
        pkg_ui.on_start_local_import(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let p_ui = ui.global::<PackagesState>();
            let req_res: Result<LocalImportRequest, String> = {
                let st = state.borrow();
                let Some(preview) = &st.local_import_preview else {
                    p_ui.set_local_import_error("请先选择要导入的文件夹或 ZIP 压缩包。".into());
                    return;
                };
                let mut recipe_id = None;
                let mut args = Vec::new();
                if !st.local_import_ignore_recipe
                    && preview.has_recipe()
                    && let Some(sub) = preview.sub_recipes.get(preview.selected_recipe_index)
                {
                    recipe_id = Some(sub.id.clone());
                    for p in &sub.params {
                        let val = p.value.trim();
                        if p.required && val.is_empty() {
                            p_ui.set_local_import_error(
                                format!("请填写必填参数 `{}`", p.name).into(),
                            );
                            return;
                        }
                        if !val.is_empty() {
                            args.push((p.name.clone(), val.to_string()));
                        }
                    }
                }
                Ok(LocalImportRequest {
                    source_path: preview.source_path.clone(),
                    is_zip: preview.is_zip,
                    recipe_id,
                    args,
                    ignore_recipe_plain_import: st.local_import_ignore_recipe,
                    overwrite_user_data: st.local_import_overwrite_user_data,
                })
            };

            match req_res {
                Ok(req) => {
                    p_ui.set_local_import_error(SharedString::default());
                    p_ui.set_show_local_import_dialog(false);
                    spawn_local_import_task(&ui, &state, &events, req);
                }
                Err(err) => {
                    p_ui.set_local_import_error(err.into());
                }
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        let events = events.clone();
        pkg_ui.on_install_package(move |pkg_id| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let entry = {
                let st = state.borrow();
                st.catalog.iter().find(|e| e.id == pkg_id.as_str()).cloned()
            };
            if let Some(entry) = entry {
                if entry.interactive_inspect {
                    let spec = entry.source.to_source_spec();
                    {
                        let mut st = state.borrow_mut();
                        st.custom_inspection = None;
                        sync_custom_inspection_ui(&ui, &st);
                    }
                    let p_ui = ui.global::<PackagesState>();
                    p_ui.set_custom_recipe_input(spec.clone().into());
                    p_ui.set_custom_recipe_error(SharedString::default());
                    p_ui.set_show_custom_recipe_dialog(true);
                    spawn_inspect_recipe_task(
                        &ui,
                        &state,
                        &events,
                        spec,
                        true,
                        Some((entry.id, entry.name)),
                    );
                } else {
                    spawn_install_task(&ui, &state, &events, entry);
                }
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        let events = events.clone();
        pkg_ui.on_update_package(move |pkg_id| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let p_ui = ui.global::<PackagesState>();
            let (entry_opt, local_req_opt, inspect_opt) = {
                let st = state.borrow();
                let cat_entry = st.catalog.iter().find(|e| e.id == pkg_id.as_str());
                let inst_pkg = st
                    .installed_packages
                    .iter()
                    .find(|p| p.id == pkg_id.as_str());

                if let Some(p) = inst_pkg {
                    match source_from_spec(&p.source_spec) {
                        Ok(PackageSource::LocalImport {
                            path,
                            is_zip,
                            recipe_path,
                            args,
                            ignore_recipe,
                            overwrite_user_data,
                        }) => (
                            None,
                            Some(LocalImportRequest {
                                source_path: path,
                                is_zip,
                                recipe_id: recipe_path,
                                args,
                                ignore_recipe_plain_import: ignore_recipe,
                                overwrite_user_data,
                            }),
                            None,
                        ),
                        Ok(src) => {
                            let (name, category) = match cat_entry {
                                Some(ce) => (ce.name.clone(), ce.category.clone()),
                                None => (p.name.clone(), "自定义配方".to_string()),
                            };
                            (
                                Some(CatalogEntry {
                                    id: p.id.clone(),
                                    name,
                                    category,
                                    description: String::new(),
                                    source: src,
                                    detect_markers: &[],
                                    dependencies: &[],
                                    is_base_distribution: cat_entry
                                        .is_some_and(|ce| ce.is_base_distribution),
                                    interactive_inspect: false,
                                }),
                                None,
                                None,
                            )
                        }
                        Err(_) => (None, None, None),
                    }
                } else if let Some(ce) = cat_entry {
                    if ce.interactive_inspect {
                        (None, None, Some(ce.clone()))
                    } else {
                        (Some(ce.clone()), None, None)
                    }
                } else {
                    (None, None, None)
                }
            };
            if let Some(req) = local_req_opt {
                if !req.source_path.exists() {
                    p_ui.set_pkg_status_is_error(true);
                    p_ui.set_pkg_status_text(
                        format!("本地导入源已移动或不存在：{}", req.source_path.display()).into(),
                    );
                    return;
                }
                spawn_local_import_task(&ui, &state, &events, req);
            } else if let Some(ce) = inspect_opt {
                let spec = ce.source.to_source_spec();
                {
                    let mut st = state.borrow_mut();
                    st.custom_inspection = None;
                    sync_custom_inspection_ui(&ui, &st);
                }
                p_ui.set_custom_recipe_input(spec.clone().into());
                p_ui.set_custom_recipe_error(SharedString::default());
                p_ui.set_show_custom_recipe_dialog(true);
                spawn_inspect_recipe_task(&ui, &state, &events, spec, true, Some((ce.id, ce.name)));
            } else if let Some(entry) = entry_opt {
                spawn_install_task(&ui, &state, &events, entry);
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        let events = events.clone();
        pkg_ui.on_uninstall_package(move |pkg_id| {
            let Some(ui) = ui_weak.upgrade() else { return };
            spawn_uninstall_task(&ui, &state, &events, pkg_id.to_string());
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        let events = events.clone();
        pkg_ui.on_check_package_updates(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let p_ui = ui.global::<PackagesState>();
            let (profile, network, cancel) = {
                let mut st = state.borrow_mut();
                if st.active_cancel_token.is_some() {
                    return;
                }
                let Some(prof) = st.active_profile.clone() else {
                    p_ui.set_pkg_status_is_error(true);
                    p_ui.set_pkg_status_text("请先配置 Rime 用户目录".into());
                    return;
                };
                if st.installed_packages.is_empty() {
                    p_ui.set_pkg_status_is_error(false);
                    if st.locally_detected_packages.is_empty() {
                        p_ui.set_pkg_status_text("当前尚未安装任何可检查更新的配置包。".into());
                    } else {
                        p_ui.set_pkg_status_text(
                            unmanaged_detected_hint(&st.locally_detected_packages).into(),
                        );
                    }
                    return;
                }
                let token = CancelToken::new();
                st.active_cancel_token = Some(token.clone());
                (prof, st.network.clone(), token)
            };
            spawn_check_updates_task(&ui, &events, profile, network, cancel);
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        pkg_ui.on_cancel_package_task(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let st = state.borrow();
            if let Some(token) = &st.active_cancel_token {
                token.cancel();
                let p_ui = ui.global::<PackagesState>();
                p_ui.set_pkg_status_is_error(false);
                p_ui.set_pkg_status_text("正在取消当前任务...".into());
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        let events = events.clone();
        pkg_ui.on_poll_package_events(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let p_ui = ui.global::<PackagesState>();
            let drained: Vec<PackageWorkerEvent> = match events.lock() {
                Ok(mut q) => q.drain(..).collect(),
                Err(_) => return,
            };
            for ev in drained {
                match ev {
                    PackageWorkerEvent::Progress { text, fraction } => {
                        p_ui.set_pkg_status_is_error(false);
                        p_ui.set_pkg_status_text(text.into());
                        p_ui.set_pkg_progress(fraction);
                    }
                    PackageWorkerEvent::RecipeInspected {
                        raw_spec,
                        auto_install_if_simple,
                        result,
                    } => {
                        let maybe_install = {
                            let mut st = state.borrow_mut();
                            st.active_cancel_token = None;
                            p_ui.set_custom_recipe_inspecting(false);
                            match *result {
                                Ok(insp) => {
                                    if auto_install_if_simple && !insp.needs_user_selection {
                                        let params = insp
                                            .sub_recipes
                                            .get(insp.selected_recipe_index)
                                            .map(|s| s.params.as_slice())
                                            .unwrap_or(&[]);
                                        if let Ok(entry) = build_entry_from_inspection(
                                            &insp,
                                            insp.selected_recipe_index,
                                            params,
                                        ) {
                                            st.custom_inspection = None;
                                            sync_custom_inspection_ui(&ui, &st);
                                            p_ui.set_show_custom_recipe_dialog(false);
                                            p_ui.set_custom_recipe_error(SharedString::default());
                                            Some(entry)
                                        } else {
                                            st.custom_inspection = Some(insp);
                                            sync_custom_inspection_ui(&ui, &st);
                                            None
                                        }
                                    } else {
                                        st.custom_inspection = Some(insp);
                                        sync_custom_inspection_ui(&ui, &st);
                                        p_ui.set_custom_recipe_error(SharedString::default());
                                        None
                                    }
                                }
                                Err(PackageError::Cancelled) => {
                                    p_ui.set_custom_recipe_error("已取消解析。".into());
                                    None
                                }
                                Err(PackageError::Message(err)) => {
                                    st.custom_inspection = None;
                                    sync_custom_inspection_ui(&ui, &st);
                                    p_ui.set_custom_recipe_error(
                                        format!("解析 `{raw_spec}` 失败：{err}").into(),
                                    );
                                    None
                                }
                            }
                        };
                        if let Some(entry) = maybe_install {
                            spawn_install_task(&ui, &state, &events, entry);
                        }
                    }
                    PackageWorkerEvent::LocalImportInspected { result } => {
                        let mut st = state.borrow_mut();
                        p_ui.set_local_import_inspecting(false);
                        match result {
                            Ok(preview) => {
                                st.local_import_preview = Some(preview);
                                p_ui.set_local_import_error(SharedString::default());
                                sync_local_import_ui(&ui, &st);
                            }
                            Err(err) => {
                                st.local_import_preview = None;
                                sync_local_import_ui(&ui, &st);
                                p_ui.set_local_import_error(err.into());
                            }
                        }
                    }
                    PackageWorkerEvent::InstallFinished {
                        pkg_name,
                        result,
                        deploy_msg,
                    } => {
                        let mut st = state.borrow_mut();
                        st.active_cancel_token = None;
                        p_ui.set_pkg_busy(false);
                        p_ui.set_pkg_progress(0.0);
                        match result {
                            Ok(out) => {
                                st.remote_versions.clear();
                                st.custom_inspection = None;
                                sync_custom_inspection_ui(&ui, &st);
                                st.reload_active_profile();
                                sync_all_widgets(&ui, &st);
                                p_ui.set_custom_recipe_input(SharedString::default());
                                p_ui.set_pkg_status_is_error(false);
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
                                p_ui.set_pkg_status_text(summary.into());
                            }
                            Err(PackageError::Cancelled) => {
                                p_ui.set_pkg_status_is_error(false);
                                p_ui.set_pkg_status_text(format!("已取消安装 {pkg_name}。").into());
                            }
                            Err(PackageError::Message(err)) => {
                                p_ui.set_pkg_status_is_error(true);
                                p_ui.set_pkg_status_text(
                                    format!("安装 {pkg_name} 失败：{err}").into(),
                                );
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
                        p_ui.set_pkg_busy(false);
                        p_ui.set_pkg_progress(0.0);
                        match result {
                            Ok(out) => {
                                st.reload_active_profile();
                                sync_all_widgets(&ui, &st);
                                p_ui.set_pkg_status_is_error(false);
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
                                p_ui.set_pkg_status_text(summary.into());
                            }
                            Err(err) => {
                                p_ui.set_pkg_status_is_error(true);
                                p_ui.set_pkg_status_text(
                                    format!("卸载 {pkg_name} 失败：{err}").into(),
                                );
                            }
                        }
                    }
                    PackageWorkerEvent::UpdatesChecked { result } => {
                        let mut st = state.borrow_mut();
                        st.active_cancel_token = None;
                        p_ui.set_pkg_busy(false);
                        p_ui.set_pkg_progress(0.0);
                        match result {
                            Ok(map) => {
                                let mut updates_found = 0usize;
                                for pkg in &st.installed_packages {
                                    if let Some(remote) = map.get(&pkg.id)
                                        && remote != &pkg.version
                                    {
                                        updates_found += 1;
                                    }
                                }
                                st.remote_versions = map;
                                sync_packages_ui(&ui, &st);
                                p_ui.set_pkg_status_is_error(false);
                                if st.installed_packages.is_empty() {
                                    if st.locally_detected_packages.is_empty() {
                                        p_ui.set_pkg_status_text(
                                            "当前尚未通过方案库安装任何配置包。".into(),
                                        );
                                    } else {
                                        p_ui.set_pkg_status_text(
                                            unmanaged_detected_hint(&st.locally_detected_packages)
                                                .into(),
                                        );
                                    }
                                } else if updates_found > 0 {
                                    p_ui.set_pkg_status_text(
                                        format!(
                                            "检查完成：发现 {updates_found} 个配置包有可用更新。"
                                        )
                                        .into(),
                                    );
                                } else {
                                    p_ui.set_pkg_status_text(
                                        "检查完成：所有已安装配置包均为最新版本。".into(),
                                    );
                                }
                            }
                            Err(PackageError::Cancelled) => {
                                p_ui.set_pkg_status_is_error(false);
                                p_ui.set_pkg_status_text("已取消更新检查。".into());
                            }
                            Err(PackageError::Message(err)) => {
                                p_ui.set_pkg_status_is_error(true);
                                p_ui.set_pkg_status_text(format!("检查更新失败：{err}").into());
                            }
                        }
                    }
                }
            }
        });
    }
}
