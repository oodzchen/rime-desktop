pub mod advanced;
pub mod general;
pub mod keys;
pub mod packages;
pub mod setup;

use crate::app::state::AppState;
use crate::app::viewmodel::sync_advanced_meta_ui;
use crate::app::worker::PackageWorkerEvent;
use crate::platform::open_url_in_browser;
use crate::{AppTab, MainWindow};
use slint::ComponentHandle;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

pub fn bind_all(
    ui: &MainWindow,
    state: &Rc<RefCell<AppState>>,
    events: &Arc<Mutex<VecDeque<PackageWorkerEvent>>>,
) {
    setup::bind(ui, state);
    general::bind(ui, state);
    keys::bind(ui, state);
    packages::bind(ui, state, events);
    advanced::bind(ui, state);

    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_tab_changed(move |tab| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let mut st = state.borrow_mut();
            st.active_tab = tab;
            if tab == AppTab::Advanced && st.advanced_needs_reload {
                st.ensure_advanced_loaded();
                sync_advanced_meta_ui(&ui, &st);
            }
        });
    }

    ui.on_open_source_repo_clicked(move || {
        if let Err(err) = open_url_in_browser("https://github.com/oodzchen/rime-desktop") {
            eprintln!("{err}");
        }
    });
}
