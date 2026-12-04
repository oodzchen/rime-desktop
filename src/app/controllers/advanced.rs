use crate::app::state::AppState;
use crate::app::viewmodel::sync_advanced_meta_ui;
use crate::core::advanced::{FieldControl, PendingAdvancedEdit, ensure_openable_file};
use crate::platform::open_file_in_default_editor;
use crate::{AdvancedState, MainWindow};
use slint::{ComponentHandle, Model};
use std::cell::RefCell;
use std::rc::Rc;

pub fn bind(ui: &MainWindow, state: &Rc<RefCell<AppState>>) {
    let adv_ui = ui.global::<AdvancedState>();

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        adv_ui.on_advanced_file_selected(move |idx| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let mut st = state.borrow_mut();
            st.advanced_file_index = idx;
            st.load_selected_advanced_file();
            sync_advanced_meta_ui(&ui, &st);
        });
    }

    {
        let state = state.clone();
        let filter_timer = Rc::new(slint::Timer::default());
        adv_ui.on_advanced_filter_changed(move |text| {
            let new_text = text.to_string();
            let is_empty = new_text.trim().is_empty();
            {
                let mut st = state.borrow_mut();
                st.advanced_filter = new_text;
                if is_empty {
                    filter_timer.stop();
                    st.rebuild_advanced_model();
                    return;
                }
            }
            let state_for_timer = state.clone();
            filter_timer.start(
                slint::TimerMode::SingleShot,
                std::time::Duration::from_millis(80),
                move || {
                    state_for_timer.borrow().rebuild_advanced_model();
                },
            );
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        adv_ui.on_advanced_reload_file_clicked(move || {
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
        adv_ui.on_advanced_open_file_clicked(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let mut st = state.borrow_mut();
            let Some(profile) = st.active_profile.clone() else {
                st.advanced_status = Some((true, "未选择有效的 Rime 配置目录。".to_string()));
                sync_advanced_meta_ui(&ui, &st);
                return;
            };
            let Some(entry) = st
                .advanced_files
                .get(st.advanced_file_index as usize)
                .cloned()
            else {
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
        adv_ui.on_advanced_field_text_edited(move |yaml_key, new_text| {
            let mut st = state.borrow_mut();
            st.advanced_pending_edits.insert(
                yaml_key.to_string(),
                PendingAdvancedEdit::RawText(new_text.to_string()),
            );
            if let Some(ui) = ui_weak.upgrade() {
                ui.global::<AdvancedState>()
                    .set_advanced_summary_text(st.advanced_summary_text().into());
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        adv_ui.on_advanced_field_radio_changed(move |row_idx, yaml_key, sel_b| {
            let mut st = state.borrow_mut();
            let chosen = st
                .advanced_key_index
                .get(yaml_key.as_str())
                .and_then(|&idx| st.advanced_fields_all.get(idx))
                .and_then(|item| match &item.control {
                    FieldControl::Radio { options, .. } => Some(
                        if sel_b {
                            &options[1].value
                        } else {
                            &options[0].value
                        }
                        .clone(),
                    ),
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
                ui.global::<AdvancedState>()
                    .set_advanced_summary_text(st.advanced_summary_text().into());
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        adv_ui.on_advanced_field_select_changed(move |row_idx, yaml_key, chosen_label| {
            let mut st = state.borrow_mut();
            let matched = st
                .advanced_key_index
                .get(yaml_key.as_str())
                .and_then(|&idx| st.advanced_fields_all.get(idx))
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
                ui.global::<AdvancedState>()
                    .set_advanced_summary_text(st.advanced_summary_text().into());
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        adv_ui.on_advanced_field_int_changed(move |yaml_key, new_val| {
            let mut st = state.borrow_mut();
            st.advanced_pending_edits.insert(
                yaml_key.to_string(),
                PendingAdvancedEdit::Typed(serde_yaml_ng::Value::Number(new_val.into())),
            );
            if let Some(ui) = ui_weak.upgrade() {
                ui.global::<AdvancedState>()
                    .set_advanced_summary_text(st.advanced_summary_text().into());
            }
        });
    }
}
