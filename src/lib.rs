pub mod discovery;
pub mod pairing;
mod wire;
pub use wire::PORT;

#[cfg(any(windows, test))]
pub mod playback;
#[cfg(any(windows, test))]
pub mod receiver;
#[cfg(any(target_os = "macos", test))]
mod sender;
