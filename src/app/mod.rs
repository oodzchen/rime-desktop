pub mod controllers;
pub mod keymap;
pub mod state;
pub mod viewmodel;
pub mod worker;

use crate::app::state::AppState;
use crate::app::viewmodel::{
    init_static_options, sync_all_widgets, sync_detected_profiles_ui, sync_target_dropdown,
};
use crate::app::worker::PackageWorkerEvent;
use crate::core::advanced::discover_advanced_files;
use crate::core::config::load_effective_config;
use crate::core::packages::manifest::load_manifest;
use crate::core::packages::registry::{
    DetectedPackageScope, builtin_catalog, detect_local_packages,
};
use crate::platform::{
    detect_cjk_font_family, detect_profiles, platform_display_name, platform_rime_download_links,
};
use crate::{AdvancedState, DownloadLinkRow, MainWindow, SetupState};
use slint::{ComponentHandle, ModelRc, VecModel};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

pub fn run_inspect_cli() {
    let detected = detect_profiles();
    if let Some(first) = detected.first() {
        let cfg = load_effective_config(&first.user_dir, &first.shared_dirs);
        let pkgs = load_manifest(&first.user_dir)
            .map(|m| m.packages.len())
            .unwrap_or(0);
        let catalog = builtin_catalog();
        let local_detected = detect_local_packages(&first.user_dir, &first.shared_dirs, &catalog);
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

pub fn run(force_setup: bool) -> Result<(), slint::PlatformError> {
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
        let setup_ui = ui.global::<SetupState>();
        setup_ui.set_platform_name(platform_display_name().into());
        setup_ui.set_rime_download_links(ModelRc::new(VecModel::from(download_rows)));
        init_static_options(&ui);
        sync_detected_profiles_ui(&ui, &st);
        ui.global::<AdvancedState>()
            .set_advanced_fields(ModelRc::from(st.advanced_model.clone()));
        sync_target_dropdown(&ui, 0);
        sync_all_widgets(&ui, &st);
    }

    controllers::bind_all(&ui, &state, &pkg_events);

    ui.run()
}
