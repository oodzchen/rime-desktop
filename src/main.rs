#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod core;
mod platform;

slint::include_modules!();

fn main() -> Result<(), slint::PlatformError> {
    if std::env::args().any(|a| a == "--inspect") {
        app::run_inspect_cli();
        return Ok(());
    }
    let force_setup = std::env::args().any(|a| a == "--setup");
    app::run(force_setup)
}
