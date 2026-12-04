use crate::app::keymap::format_rime_key;
use crate::app::state::AppState;
use crate::app::viewmodel::{
    sync_advanced_meta_ui, sync_all_widgets, sync_bindings, sync_schema_switches_ui,
};
use crate::app::worker::spawn_deploy_task;
use crate::core::config::{
    ASCII_SWITCH_OPTION_SPECS, CAPS_LOCK_OPTION_SPECS, load_schema_settings,
};
use crate::{AppTab, GeneralState, MainWindow};
use slint::ComponentHandle;
use std::cell::RefCell;
use std::rc::Rc;

pub fn bind(ui: &MainWindow, state: &Rc<RefCell<AppState>>) {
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

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_save_and_deploy_clicked(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let res = {
                let mut st = state.borrow_mut();
                match st.persist_all() {
                    Ok(r) => {
                        if st.active_tab == AppTab::Advanced {
                            let status = st.advanced_status.clone();
                            st.load_selected_advanced_file();
                            st.advanced_status = status;
                            sync_advanced_meta_ui(&ui, &st);
                        } else {
                            st.advanced_needs_reload = true;
                        }
                        sync_bindings(&ui, &st);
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
                Ok(r) => spawn_deploy_task(r),
                Err(e) => eprintln!("{e}"),
            }
        });
    }

    let gen_ui = ui.global::<GeneralState>();

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        gen_ui.on_active_schema_changed(move |idx| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let mut st = state.borrow_mut();
            if let Some(entry) = st.discovered_schemas.get(idx as usize).cloned() {
                st.config.select_active_schema(entry.schema_id.clone());
                if let Some(profile) = st.active_profile.clone() {
                    let settings = load_schema_settings(
                        &profile.user_dir,
                        &profile.shared_dirs,
                        &entry.schema_id,
                    );
                    st.config.show_spelling_hints = settings.show_spelling_hints;
                    st.initial_spelling_hints = settings.show_spelling_hints;
                    st.config.switches = settings.switches.clone();
                    st.initial_switches = settings.switches;
                    ui.global::<GeneralState>()
                        .set_opt_spelling_hints(settings.show_spelling_hints);
                    sync_schema_switches_ui(&ui, &st.config.switches);
                }
                if st.active_tab == AppTab::Advanced {
                    st.refresh_advanced_files(true);
                    st.advanced_needs_reload = false;
                    sync_advanced_meta_ui(&ui, &st);
                } else {
                    st.advanced_pending_edits.clear();
                    st.advanced_needs_reload = true;
                    st.advanced_preserve_filename = true;
                }
            }
        });
    }

    {
        let state = state.clone();
        gen_ui.on_page_size_changed(move |v| {
            let mut st = state.borrow_mut();
            st.config.page_size = v.clamp(1, 10);
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        gen_ui.on_switcher_hotkey_captured(move |text, ctrl, shift, alt, meta| {
            let Some(ui) = ui_weak.upgrade() else { return };
            if let Some(rime_key) = format_rime_key(text.as_str(), ctrl, shift, alt, meta) {
                let mut st = state.borrow_mut();
                st.config.switcher_hotkeys = vec![rime_key.clone()];
                let g_ui = ui.global::<GeneralState>();
                g_ui.set_switcher_hotkey(rime_key.into());
                g_ui.set_capturing_switcher_hotkey(false);
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        gen_ui.on_opt_digit_separator_ascii_changed(move |val| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let mut st = state.borrow_mut();
            st.config.digit_separator_ascii = val;
            ui.global::<GeneralState>()
                .set_opt_digit_separator_ascii(val);
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        gen_ui.on_opt_spelling_hints_changed(move |val| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let mut st = state.borrow_mut();
            st.config.show_spelling_hints = val;
            ui.global::<GeneralState>().set_opt_spelling_hints(val);
        });
    }

    macro_rules! bind_schema_switch_cb {
        ($method:ident, $setter:ident, $field:ident) => {{
            let ui_weak = ui.as_weak();
            let state = state.clone();
            gen_ui.$method(move |val| {
                let Some(ui) = ui_weak.upgrade() else { return };
                let mut st = state.borrow_mut();
                st.config.switches.$field.enabled = val;
                ui.global::<GeneralState>().$setter(val);
            });
        }};
    }

    bind_schema_switch_cb!(
        on_opt_sw_ascii_mode_changed,
        set_opt_sw_ascii_mode,
        ascii_mode
    );
    bind_schema_switch_cb!(
        on_opt_sw_ascii_punct_changed,
        set_opt_sw_ascii_punct,
        ascii_punct
    );
    bind_schema_switch_cb!(
        on_opt_sw_traditional_changed,
        set_opt_sw_traditional,
        traditional
    );
    bind_schema_switch_cb!(on_opt_sw_emoji_changed, set_opt_sw_emoji, emoji);
    bind_schema_switch_cb!(
        on_opt_sw_full_shape_changed,
        set_opt_sw_full_shape,
        full_shape
    );
    bind_schema_switch_cb!(
        on_opt_sw_single_char_changed,
        set_opt_sw_single_char,
        single_char
    );

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        gen_ui.on_style_horizontal_changed(move |v| {
            let mut st = state.borrow_mut();
            st.config.frontend_style.horizontal = v;
            if let Some(ui) = ui_weak.upgrade() {
                ui.global::<GeneralState>().set_style_horizontal(v);
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        gen_ui.on_style_inline_preedit_changed(move |v| {
            let mut st = state.borrow_mut();
            st.config.frontend_style.inline_preedit = v;
            if let Some(ui) = ui_weak.upgrade() {
                ui.global::<GeneralState>().set_style_inline_preedit(v);
            }
        });
    }
    {
        let state = state.clone();
        gen_ui.on_style_color_scheme_changed(move |idx| {
            let mut st = state.borrow_mut();
            if let Some(opt) = st
                .config
                .frontend_style
                .color_scheme_options
                .get(idx as usize)
            {
                st.config.frontend_style.color_scheme = opt.id.clone();
            }
        });
    }
    {
        let state = state.clone();
        gen_ui.on_style_font_point_changed(move |v| {
            let mut st = state.borrow_mut();
            st.config.frontend_style.font_point = v.clamp(6, 72);
        });
    }
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        gen_ui.on_style_paging_on_scroll_changed(move |v| {
            let mut st = state.borrow_mut();
            st.config.frontend_style.paging_on_scroll = v;
            if let Some(ui) = ui_weak.upgrade() {
                ui.global::<GeneralState>().set_style_paging_on_scroll(v);
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        gen_ui.on_style_display_tray_icon_changed(move |v| {
            let mut st = state.borrow_mut();
            st.config.frontend_style.display_tray_icon = v;
            if let Some(ui) = ui_weak.upgrade() {
                ui.global::<GeneralState>().set_style_display_tray_icon(v);
            }
        });
    }

    {
        let state = state.clone();
        gen_ui.on_good_old_caps_toggled(move |v| {
            let mut st = state.borrow_mut();
            st.config.good_old_caps_lock = v;
        });
    }

    {
        let state = state.clone();
        gen_ui.on_caps_lock_changed(move |idx| {
            if let Some(&(val, _)) = CAPS_LOCK_OPTION_SPECS.get(idx as usize) {
                let mut st = state.borrow_mut();
                st.config.caps_lock = val.to_string();
            }
        });
    }

    macro_rules! bind_modifier_cb {
        ($method:ident, $field:ident) => {{
            let state = state.clone();
            gen_ui.$method(move |idx| {
                if let Some(&(val, _)) = ASCII_SWITCH_OPTION_SPECS.get(idx as usize) {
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
}
