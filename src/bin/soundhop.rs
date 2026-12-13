#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
#[path = "../../windows/app.rs"]
mod app;

fn main() {
    #[cfg(windows)]
    app::run();
}
