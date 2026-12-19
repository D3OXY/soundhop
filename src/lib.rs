pub mod discovery;
pub mod pairing;
mod wire;
pub use wire::{FRAMES, PORT};

#[cfg(any(target_os = "macos", test))]
mod mic_input;
#[cfg(any(windows, target_os = "macos", test))]
pub mod playback;
#[cfg(any(windows, test))]
pub mod receiver;
#[cfg(any(target_os = "macos", test))]
mod sender;
