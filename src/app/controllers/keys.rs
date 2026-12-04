use crate::app::keymap::format_rime_key;
use crate::app::state::AppState;
use crate::app::viewmodel::{sync_bindings, sync_target_dropdown};
use crate::core::config::{
    KEY_BINDER_ACTION_KIND_SPECS, KEY_BINDER_WHEN_SPECS, KeyBindingRule, targets_for_action_kind,
};
use crate::{KeysState, MainWindow};
use slint::{ComponentHandle, SharedString};
use std::cell::RefCell;
use std::rc::Rc;

pub fn bind(ui: &MainWindow, state: &Rc<RefCell<AppState>>) {
    let keys_ui = ui.global::<KeysState>();

    {
        let ui_weak = ui.as_weak();
        keys_ui.on_key_captured(move |text, ctrl, shift, alt, meta| {
            let Some(ui) = ui_weak.upgrade() else { return };
            if let Some(rime_key) = format_rime_key(text.as_str(), ctrl, shift, alt, meta) {
                let k_ui = ui.global::<KeysState>();
                k_ui.set_new_binding_accept(rime_key.into());
                k_ui.set_capturing_key(false);
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        keys_ui.on_action_kind_changed(move |idx| {
            let Some(ui) = ui_weak.upgrade() else { return };
            sync_target_dropdown(&ui, idx);
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        keys_ui.on_add_custom_binding(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let k_ui = ui.global::<KeysState>();
            let when_idx = k_ui.get_new_binding_when_index() as usize;
            let kind_idx = k_ui.get_new_binding_action_kind_index() as usize;
            let target_idx = k_ui.get_new_binding_target_index() as usize;
            let accept = k_ui.get_new_binding_accept().trim().to_string();

            if accept.is_empty() {
                return;
            }

            let when = KEY_BINDER_WHEN_SPECS
                .get(when_idx)
                .map(|&(code, _)| code)
                .unwrap_or("has_menu");
            let kind = KEY_BINDER_ACTION_KIND_SPECS
                .get(kind_idx)
                .map(|&(code, _)| code)
                .unwrap_or("send");
            let targets = targets_for_action_kind(kind);
            let Some(&(action_value, _)) = targets.get(target_idx) else {
                return;
            };

            let mut st = state.borrow_mut();
            st.config
                .extra_bindings
                .push(KeyBindingRule::new(when, &accept, kind, action_value));
            k_ui.set_new_binding_accept(SharedString::default());
            k_ui.set_capturing_key(false);
            sync_bindings(&ui, &st);
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        keys_ui.on_remove_binding(move |idx| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let mut st = state.borrow_mut();
            if (idx as usize) < st.config.extra_bindings.len() {
                st.config.extra_bindings.remove(idx as usize);
                sync_bindings(&ui, &st);
            }
        });
    }
}
