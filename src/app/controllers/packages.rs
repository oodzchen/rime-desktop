use crate::app::state::AppState;
use crate::app::viewmodel::{
    mirror_preset_index_for, sync_all_widgets, sync_packages_ui, unmanaged_detected_hint,
};
use crate::app::worker::{
    PackageWorkerEvent, spawn_check_updates_task, spawn_install_task, spawn_open_url,
    spawn_uninstall_task,
};
use crate::core::config::MIRROR_PRESET_SPECS;
use crate::core::packages::fetcher::{CancelToken, PackageError};
use crate::core::packages::registry::{CatalogEntry, parse_custom_spec, source_from_spec};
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
        let events = events.clone();
        pkg_ui.on_install_custom_recipe(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let p_ui = ui.global::<PackagesState>();
            let raw = p_ui.get_custom_recipe_input().trim().to_string();
            match parse_custom_spec(&raw) {
                Ok(entry) => {
                    p_ui.set_custom_recipe_error(SharedString::default());
                    p_ui.set_show_custom_recipe_dialog(false);
                    spawn_install_task(&ui, &state, &events, entry);
                }
                Err(e) => {
                    p_ui.set_custom_recipe_error(e.into());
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
                spawn_install_task(&ui, &state, &events, entry);
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        let events = events.clone();
        pkg_ui.on_update_package(move |pkg_id| {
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
                                source_from_spec(&p.source_spec)
                                    .ok()
                                    .map(|src| CatalogEntry {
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
