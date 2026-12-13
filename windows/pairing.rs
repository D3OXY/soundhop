use keyring_core::{Entry, Error};
use soundhop::pairing::{Invitation, Key};
use std::{
    net::{SocketAddr, UdpSocket},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

const ACCESS: &str =
    "Could not access Windows Credential Manager. Check your Windows account and retry.";

fn credential() -> Result<Entry, &'static str> {
    let store: std::sync::Arc<keyring_core::CredentialStore> =
        windows_native_keyring_store::Store::new().map_err(|_| ACCESS)?;
    Entry::new_in_store_with_modifiers(
        &store,
        "dev.d3oxy.Soundhop",
        "pairing-v1",
        &std::collections::HashMap::from([
            ("persistence", "Local"),
            ("target", "Soundhop/Pairing/v1"),
        ]),
    )
    .map_err(|_| ACCESS)
}

pub fn load() -> Result<Option<Key>, &'static str> {
    match credential()?.get_secret() {
        Ok(data) => data
            .try_into()
            .map(Some)
            .map_err(|_| "Invalid Soundhop credential. Check Credential Manager."),
        Err(Error::NoEntry) => Ok(None),
        Err(_) => Err(ACCESS),
    }
}

static INVITE: Mutex<Option<Invitation>> = Mutex::new(None);
pub static DISCOVERABLE: AtomicBool = AtomicBool::new(false);
static FAILED: AtomicBool = AtomicBool::new(false);

pub fn generate() -> String {
    let invite = Invitation::generate();
    let code = invite.code();
    let label = format!("{}   {}", &code[..4], &code[4..]);
    *INVITE.lock().unwrap() = Some(invite);
    FAILED.store(false, Ordering::Relaxed);
    label
}

pub fn cancel() {
    let mut invite = INVITE.lock().unwrap();
    if invite.as_ref().is_some_and(|p| !p.paired()) {
        *invite = None;
    }
}

pub enum Progress {
    Waiting(u64),
    Expired,
    Paired,
    Failed,
}
pub fn progress() -> Progress {
    let invite = INVITE.lock().unwrap();
    match invite.as_ref() {
        Some(p) if p.paired() => Progress::Paired,
        _ if FAILED.load(Ordering::Relaxed) => Progress::Failed,
        Some(p) if !p.remaining().is_zero() => Progress::Waiting(p.remaining().as_secs() + 1),
        _ => Progress::Expired,
    }
}

pub fn receive(socket: &UdpSocket, addr: SocketAddr, packet: &[u8]) -> Option<Key> {
    let mut guard = INVITE.lock().unwrap();
    let invite = guard.as_mut()?;
    if packet.starts_with(b"SHP1?") {
        if DISCOVERABLE.load(Ordering::Relaxed)
            && let Some(reply) =
                invite.discovery_reply(packet, &soundhop::discovery::computer_name())
        {
            let _ = socket.send_to(&reply, addr);
        }
        return None;
    }
    let mut result = None;
    let reply = invite.respond(packet, |key| {
        let ok = credential().is_ok_and(|entry| entry.set_secret(key).is_ok())
            && load() == Ok(Some(*key));
        if ok {
            result = Some(*key);
        } else {
            FAILED.store(true, Ordering::Relaxed);
        }
        ok
    })?;
    let _ = socket.send_to(&reply, addr);
    result
}
