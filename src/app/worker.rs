use crate::app::state::{AppState, PersistResult};
use crate::app::viewmodel::format_bytes_short;
use crate::core::packages::fetcher::{CancelToken, PackageError, ProgressPhase};
use crate::core::packages::local_import::{
    LocalImportPreview, LocalImportRequest, display_name_for_local_path, inspect_local_import,
};
use crate::core::packages::registry::CatalogEntry;
use crate::core::packages::transaction::{InstallOutcome, UninstallOutcome};
use crate::core::packages::{PackageManager, RecipeInspection};
use crate::core::patch::update_user_yaml;
use crate::platform::{
    capture_deploy_snapshot, deploy_profile, next_deploy_generation, prepare_schema_before_deploy,
    run_post_deploy_sync,
};
use crate::{MainWindow, PackagesState};
use slint::ComponentHandle;
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

pub enum PackageWorkerEvent {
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
    RecipeInspected {
        raw_spec: String,
        auto_install_if_simple: bool,
        result: Box<Result<RecipeInspection, PackageError>>,
    },
    LocalImportInspected {
        result: Result<LocalImportPreview, String>,
    },
}

pub fn push_worker_event(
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
            ui.global::<PackagesState>().invoke_poll_package_events();
        }
    });
}

fn map_progress_event(upd: crate::core::packages::fetcher::ProgressUpdate) -> (String, f32) {
    match upd.phase {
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
    }
}

pub fn spawn_inspect_recipe_task(
    ui: &MainWindow,
    state: &Rc<RefCell<AppState>>,
    events: &Arc<Mutex<VecDeque<PackageWorkerEvent>>>,
    raw_spec: String,
    auto_install_if_simple: bool,
    catalog_override: Option<(String, String)>,
) {
    let (network, cancel) = {
        let mut st = state.borrow_mut();
        if st.active_cancel_token.is_some() {
            return;
        }
        let token = CancelToken::new();
        st.active_cancel_token = Some(token.clone());
        (st.network.clone(), token)
    };

    let pkg_ui = ui.global::<PackagesState>();
    pkg_ui.set_custom_recipe_inspecting(true);
    pkg_ui.set_custom_recipe_error(slint::SharedString::default());

    let ui_weak = ui.as_weak();
    let queue = events.clone();
    std::thread::spawn(move || {
        let res = match PackageManager::new(network) {
            Ok(mgr) => mgr.inspect_custom_spec(&raw_spec, &cancel).map(|mut insp| {
                if let Some((override_id, override_name)) = catalog_override {
                    insp.catalog_override_id = Some(override_id);
                    insp.catalog_override_name = Some(override_name);
                }
                insp
            }),
            Err(e) => Err(PackageError::Message(e)),
        };
        push_worker_event(
            &ui_weak,
            &queue,
            PackageWorkerEvent::RecipeInspected {
                raw_spec,
                auto_install_if_simple,
                result: Box::new(res),
            },
        );
    });
}

pub fn spawn_inspect_local_import_task(
    ui: &MainWindow,
    events: &Arc<Mutex<VecDeque<PackageWorkerEvent>>>,
    source_path: std::path::PathBuf,
    user_dir: std::path::PathBuf,
    ignore_recipe: bool,
) {
    let pkg_ui = ui.global::<PackagesState>();
    pkg_ui.set_local_import_path(source_path.to_string_lossy().to_string().into());
    pkg_ui.set_local_import_inspecting(true);
    pkg_ui.set_local_import_ready(false);
    pkg_ui.set_local_import_error(slint::SharedString::default());

    let ui_weak = ui.as_weak();
    let queue = events.clone();
    std::thread::spawn(move || {
        let res = inspect_local_import(&source_path, &user_dir, ignore_recipe);
        push_worker_event(
            &ui_weak,
            &queue,
            PackageWorkerEvent::LocalImportInspected { result: res },
        );
    });
}

pub fn spawn_local_import_task(
    ui: &MainWindow,
    state: &Rc<RefCell<AppState>>,
    events: &Arc<Mutex<VecDeque<PackageWorkerEvent>>>,
    request: LocalImportRequest,
) {
    let (profile, network, cancel) = {
        let mut st = state.borrow_mut();
        if st.active_cancel_token.is_some() {
            return;
        }
        let Some(prof) = st.active_profile.clone() else {
            let pkg_ui = ui.global::<PackagesState>();
            pkg_ui.set_pkg_status_is_error(true);
            pkg_ui.set_pkg_status_text("请先配置 Rime 用户目录".into());
            return;
        };
        let token = CancelToken::new();
        st.active_cancel_token = Some(token.clone());
        (prof, st.network.clone(), token)
    };

    let pkg_name = display_name_for_local_path(&request.source_path, request.is_zip);
    let pkg_ui = ui.global::<PackagesState>();
    pkg_ui.set_pkg_busy(true);
    pkg_ui.set_pkg_progress(-1.0);
    pkg_ui.set_pkg_status_is_error(false);
    pkg_ui.set_pkg_status_text(format!("准备导入 {pkg_name}...").into());

    let ui_weak = ui.as_weak();
    let queue = events.clone();
    std::thread::spawn(move || {
        let res = match PackageManager::new(network) {
            Ok(mgr) => mgr.install_local_import(
                &profile.user_dir,
                &profile.shared_dirs,
                &request,
                &cancel,
                &mut |upd| {
                    let (text, fraction) = map_progress_event(upd);
                    push_worker_event(
                        &ui_weak,
                        &queue,
                        PackageWorkerEvent::Progress { text, fraction },
                    );
                },
            ),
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
                Err(err) => format!("文件已导入，但自动部署失败：{err}"),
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

pub fn spawn_install_task(
    ui: &MainWindow,
    state: &Rc<RefCell<AppState>>,
    events: &Arc<Mutex<VecDeque<PackageWorkerEvent>>>,
    entry: CatalogEntry,
) {
    let (profile, network, cancel) = {
        let mut st = state.borrow_mut();
        if st.active_cancel_token.is_some() {
            return;
        }
        let Some(prof) = st.active_profile.clone() else {
            let pkg_ui = ui.global::<PackagesState>();
            pkg_ui.set_pkg_status_is_error(true);
            pkg_ui.set_pkg_status_text("请先配置 Rime 用户目录".into());
            return;
        };
        let token = CancelToken::new();
        st.active_cancel_token = Some(token.clone());
        (prof, st.network.clone(), token)
    };

    let pkg_ui = ui.global::<PackagesState>();
    pkg_ui.set_pkg_busy(true);
    pkg_ui.set_pkg_progress(-1.0);
    pkg_ui.set_pkg_status_is_error(false);
    pkg_ui.set_pkg_status_text(format!("准备安装 {}...", entry.name).into());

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
                    let (text, fraction) = map_progress_event(upd);
                    push_worker_event(
                        &ui_weak,
                        &queue,
                        PackageWorkerEvent::Progress { text, fraction },
                    );
                },
            ),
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

pub fn spawn_uninstall_task(
    ui: &MainWindow,
    state: &Rc<RefCell<AppState>>,
    events: &Arc<Mutex<VecDeque<PackageWorkerEvent>>>,
    pkg_id: String,
) {
    let (profile, pkg_name) = {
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
            .find(|p| p.id == pkg_id)
            .map(|p| p.name.clone())
            .unwrap_or_else(|| pkg_id.clone());
        st.active_cancel_token = Some(CancelToken::new());
        (prof, name)
    };

    let pkg_ui = ui.global::<PackagesState>();
    pkg_ui.set_pkg_busy(true);
    pkg_ui.set_pkg_progress(-1.0);
    pkg_ui.set_pkg_status_is_error(false);
    pkg_ui.set_pkg_status_text(format!("正在安全卸载 {pkg_name}...").into());

    let ui_handle = ui.as_weak();
    let queue = events.clone();
    std::thread::spawn(move || {
        let res =
            PackageManager::uninstall_package(&profile.user_dir, &profile.shared_dirs, &pkg_id);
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
}

pub fn spawn_check_updates_task(
    ui: &MainWindow,
    events: &Arc<Mutex<VecDeque<PackageWorkerEvent>>>,
    profile: crate::core::types::RimeProfile,
    network: crate::core::types::NetworkSettings,
    cancel: CancelToken,
) {
    let pkg_ui = ui.global::<PackagesState>();
    pkg_ui.set_pkg_busy(true);
    pkg_ui.set_pkg_progress(-1.0);
    pkg_ui.set_pkg_status_is_error(false);
    pkg_ui.set_pkg_status_text("正在检查已安装配置包的远端更新...".into());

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
}

pub fn spawn_deploy_task(r: PersistResult) {
    let deploy_gen = next_deploy_generation();
    std::thread::spawn(move || {
        if let Some(schema_id) = r.reapply_schema.as_deref() {
            prepare_schema_before_deploy(&r.profile, schema_id);
        }
        let deploy_snapshot = capture_deploy_snapshot(&r.profile.user_dir);
        if let Err(e) = deploy_profile(&r.profile) {
            eprintln!("{e}");
        } else if let Some(schema_id) = r.reapply_schema {
            let user_dir_for_reset = r.profile.user_dir.clone();
            let schema_for_reset = schema_id.clone();
            let updates = r.user_yaml_updates;
            run_post_deploy_sync(
                &r.profile,
                &schema_id,
                r.ascii_mode_override,
                deploy_snapshot,
                r.reset_runtime_switches,
                deploy_gen,
                Box::new(move || {
                    if let Err(e) =
                        update_user_yaml(&user_dir_for_reset, Some(&schema_for_reset), &updates)
                    {
                        eprintln!("{e}");
                    }
                }),
            );
        }
    });
}

pub fn spawn_open_url(url: String) {
    std::thread::spawn(move || {
        if let Err(err) = crate::platform::open_url_in_browser(&url) {
            eprintln!("{err}");
        }
    });
}

pub fn spawn_open_url_task<F>(ui_weak: slint::Weak<MainWindow>, url: String, on_done: F)
where
    F: FnOnce(MainWindow, Result<(), String>) + Send + 'static,
{
    std::thread::spawn(move || {
        let result = crate::platform::open_url_in_browser(&url);
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = ui_weak.upgrade() {
                on_done(ui, result);
            }
        });
    });
}
