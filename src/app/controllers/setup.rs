use crate::app::state::AppState;
use crate::app::viewmodel::{sync_all_widgets, sync_detected_profiles_ui};
use crate::app::worker::spawn_open_url_task;
use crate::platform::{
    FrontendKind, SavedAppConfig, detect_profiles, expand_user_path, resolve_profile_for_dir,
    save_app_config,
};
use crate::{MainWindow, SetupState};
use slint::{ComponentHandle, SharedString};
use std::cell::RefCell;
use std::fs;
use std::rc::Rc;

pub fn bind(ui: &MainWindow, state: &Rc<RefCell<AppState>>) {
    let setup_ui = ui.global::<SetupState>();

    {
        let ui_weak = ui.as_weak();
        setup_ui.on_open_download_url(move |url| {
            let Some(ui) = ui_weak.upgrade() else { return };
            ui.global::<SetupState>()
                .set_setup_error(SharedString::default());
            spawn_open_url_task(ui.as_weak(), url.to_string(), |ui, res| {
                let s_ui = ui.global::<SetupState>();
                match res {
                    Ok(()) => s_ui.set_setup_error(SharedString::default()),
                    Err(err) => s_ui.set_setup_error(err.into()),
                }
            });
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        setup_ui.on_redetect_profiles_clicked(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let mut st = state.borrow_mut();
            st.detected_profiles = detect_profiles();
            sync_detected_profiles_ui(&ui, &st);
            sync_all_widgets(&ui, &st);
            let s_ui = ui.global::<SetupState>();
            if st.detected_profiles.is_empty() {
                s_ui.set_setup_error(
                    "仍未检测到 Rime 配置目录，请先安装并启用一次 Rime 输入法后再重试。".into(),
                );
            } else {
                s_ui.set_setup_error(SharedString::default());
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        setup_ui.on_preset_selected(move |idx| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let s_ui = ui.global::<SetupState>();
            let st = state.borrow();
            let is_custom = st.is_custom_index(idx);
            s_ui.set_is_custom_dir(is_custom);
            if let Some(profile) = st.detected_profiles.get(idx as usize) {
                s_ui.set_dir_input(profile.user_dir.to_string_lossy().to_string().into());
            }
            s_ui.set_setup_error(SharedString::default());
        });
    }

    {
        let ui_weak = ui.as_weak();
        setup_ui.on_browse_directory_clicked(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let current_text = ui.global::<SetupState>().get_dir_input().trim().to_string();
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
                            let s_ui = ui.global::<SetupState>();
                            s_ui.set_dir_input(path_str.into());
                            s_ui.set_setup_error(SharedString::default());
                        }
                    });
                }
            });
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        setup_ui.on_apply_directory_clicked(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let s_ui = ui.global::<SetupState>();
            let raw_dir = s_ui.get_dir_input().trim().to_string();
            if raw_dir.is_empty() {
                s_ui.set_setup_error("请输入或选择一个有效的 Rime 配置目录路径。".into());
                return;
            }

            let expanded = expand_user_path(&raw_dir);
            if !expanded.exists() {
                if let Err(e) = fs::create_dir_all(&expanded) {
                    s_ui.set_setup_error(format!("目录不存在且无法自动创建：{e}").into());
                    return;
                }
            } else if !expanded.is_dir() {
                s_ui.set_setup_error(format!("指定路径不是文件夹：{}", expanded.display()).into());
                return;
            }

            let mut st = state.borrow_mut();
            let preset_idx = s_ui.get_selected_preset_index() as usize;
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
                s_ui.set_setup_error(e.into());
                return;
            }

            st.active_profile = Some(profile);
            st.reload_active_profile();
            s_ui.set_setup_error(SharedString::default());
            sync_all_widgets(&ui, &st);
        });
    }
}
