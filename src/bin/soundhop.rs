#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
#[path = "../../windows/app.rs"]
mod app;

#[cfg(windows)]
#[path = "../../windows/pairing.rs"]
mod pairing;

fn main() {
    #[cfg(windows)]
    app::run();
}
