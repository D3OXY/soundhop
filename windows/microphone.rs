use cpal::{
    Device, DeviceId, FromSample, SampleFormat, SizedSample, Stream, StreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use sha2::{Digest, Sha256};
use soundhop::{
    FRAMES,
    pairing::Key,
    receiver::{MicCommand, MicLease},
};
use std::{
    net::UdpSocket,
    sync::{Condvar, Mutex},
    time::{Duration, Instant},
};
use windows_registry::CURRENT_USER;

const SETTINGS: &str = r"Software\Soundhop";
const GRANT: &str = "AllowedMicrophone";

#[derive(Default)]
struct Sharing {
    pairing: Option<String>,
    allowed: bool,
    selected: Option<DeviceId>,
    lease: Option<MicLease>,
}

impl Sharing {
    fn load(key: Option<&Key>, path: &str) -> Self {
        let Some(key) = key else {
            return Self::default();
        };
        // A new pairing invalidates the old grant even if the app exits during pairing.
        let fingerprint = Sha256::new()
            .chain_update(b"Soundhop mic v1")
            .chain_update(key)
            .finalize();
        let pairing = format!("{fingerprint:x}");
        let mut state = Self::default();
        if let Ok(saved) = CURRENT_USER.open(path).and_then(|k| k.get_string(GRANT))
            && let Some((owner, input)) = saved.split_once(' ')
            && owner == pairing
        {
            if input == "default" {
                state.allowed = true;
            } else if let Ok(id) = input.parse::<DeviceId>()
                && !id.id().is_empty()
            {
                state.selected = Some(id);
                state.allowed = true;
            }
        }
        state.pairing = Some(pairing);
        state
    }

    fn save(&self, path: &str) -> bool {
        let Some(pairing) = &self.pairing else {
            return false;
        };
        CURRENT_USER
            .create(path)
            .and_then(|k| {
                if self.allowed {
                    let input = self
                        .selected
                        .as_ref()
                        .map_or_else(|| "default".to_owned(), ToString::to_string);
                    k.set_string(GRANT, format!("{pairing} {input}"))
                } else {
                    k.remove_value(GRANT)
                }
            })
            .is_ok()
    }
}

static STATE: Mutex<Sharing> = Mutex::new(Sharing {
    pairing: None,
    allowed: false,
    selected: None,
    lease: None,
});
static READY: Condvar = Condvar::new();

pub fn set_pairing(key: Option<&Key>) {
    let mut state = STATE.lock().unwrap();
    *state = Sharing::load(key, SETTINGS);
    READY.notify_one();
}

pub fn paired() -> bool {
    STATE.lock().unwrap().pairing.is_some()
}

pub fn allowed() -> bool {
    STATE.lock().unwrap().allowed
}

pub fn allow(value: bool) {
    let mut state = STATE.lock().unwrap();
    state.allowed = value;
    state.lease = None;
    READY.notify_one();
    if !state.save(SETTINGS) {
        state.allowed = false;
        drop(state);
        super::tray::error(if value {
            "Could not save microphone permission. Sharing is off."
        } else {
            "Sharing stopped, but the change could not be saved. Sharing may resume after restart."
        });
    }
}

pub fn handle(command: MicCommand, socket: &UdpSocket) {
    let mut state = STATE.lock().unwrap();
    if state.allowed {
        command.apply(&mut state.lease, socket, Instant::now());
        READY.notify_one();
    }
}

pub fn select(id: Option<DeviceId>) {
    let mut state = STATE.lock().unwrap();
    let previous = std::mem::replace(&mut state.selected, id);
    if state.allowed && !state.save(SETTINGS) {
        state.selected = previous;
        drop(state);
        return super::tray::error(
            "Could not save the microphone change. The previous input is still selected.",
        );
    }
    state.lease = None;
    READY.notify_one();
}

pub fn choices() -> Vec<(Option<DeviceId>, String, bool)> {
    let selected = STATE.lock().unwrap().selected.clone();
    let mut items = vec![(None, "Windows default".into(), selected.is_none())];
    if let Ok(devices) = cpal::default_host().input_devices() {
        for device in devices {
            if let (Ok(id), Ok(info)) = (device.id(), device.description()) {
                let checked = selected.as_ref() == Some(&id);
                items.push((Some(id), info.name().replace('&', "&&"), checked));
            }
        }
    }
    if !items.iter().any(|item| item.2) {
        items.push((selected, "Selected input unavailable".into(), true));
    }
    items
}

struct Block {
    samples: [i16; FRAMES],
    captured: Instant,
}

fn open<T: SizedSample>(
    device: &Device,
    config: StreamConfig,
    tx: crossbeam_channel::Sender<Block>,
) -> Option<Stream>
where
    i16: FromSample<T>,
{
    let channels = config.channels as usize;
    let mut samples = [0; FRAMES];
    let mut pos = 0;
    let stream = device
        .build_input_stream(
            config,
            move |data: &[T], _| {
                for frame in data.chunks_exact(channels) {
                    // Use channel one on multi-input interfaces, never a WASAPI output loopback.
                    samples[pos] = frame[0].to_sample::<i16>();
                    pos += 1;
                    if pos == FRAMES {
                        let _ = tx.try_send(Block {
                            samples,
                            captured: Instant::now(),
                        });
                        pos = 0;
                    }
                }
            },
            |_| {},
            None,
        )
        .ok()?;
    stream.play().ok()?;
    Some(stream)
}

fn capture(
    host: &cpal::Host,
    selected: Option<&DeviceId>,
) -> Option<(Stream, DeviceId, u32, crossbeam_channel::Receiver<Block>)> {
    let device = match selected {
        Some(id) => host.device_by_id(id)?,
        None => host.default_input_device()?,
    };
    if !device.supports_input() {
        return None;
    }
    let id = device.id().ok()?;
    let cfg = device.default_input_config().ok()?;
    let build = match cfg.sample_format() {
        SampleFormat::F32 => open::<f32>,
        SampleFormat::I16 => open::<i16>,
        SampleFormat::I32 => open::<i32>,
        _ => return None,
    };
    let rate = cfg.sample_rate();
    let (tx, rx) = crossbeam_channel::bounded(16);
    Some((build(&device, cfg.into(), tx)?, id, rate, rx))
}

// Capture has its own lifetime. Paused Mac playback must not hold or release the mic.
pub fn run(socket: UdpSocket) {
    let host = cpal::default_host();
    let mut seq = 0;
    loop {
        let mut state = STATE.lock().unwrap();
        while !state
            .lease
            .as_ref()
            .is_some_and(|l| l.active(Instant::now()))
        {
            state = READY.wait(state).unwrap();
        }
        let selected = state.selected.clone();
        drop(state);
        let Some((stream, id, rate, rx)) = capture(&host, selected.as_ref()) else {
            super::tray::mic_status("Check input device and microphone access", false);
            std::thread::sleep(Duration::from_secs(1));
            continue;
        };
        super::tray::mic_status("Sharing microphone with Mac", true);
        let mut check = Instant::now();
        let mut last = check;
        loop {
            let packet = rx.recv_timeout(Duration::from_millis(40));
            let mut state = STATE.lock().unwrap();
            let now = Instant::now();
            if state.selected != selected {
                break;
            }
            let Some(lease) = state.lease.as_mut().filter(|l| l.active(now)) else {
                state.lease = None;
                break;
            };
            if let Ok(block) = packet {
                last = now;
                if now.duration_since(block.captured) < Duration::from_millis(80) {
                    seq += 1;
                    lease.send(&socket, seq, rate, block.samples, now);
                }
            } else if packet.is_err_and(|e| e.is_disconnected())
                || now.duration_since(last) > Duration::from_secs(1)
            {
                break;
            }
            drop(state);
            if selected.is_none() && now >= check {
                if host
                    .default_input_device()
                    .and_then(|d| d.id().ok())
                    .as_ref()
                    != Some(&id)
                {
                    break;
                }
                check = now + Duration::from_secs(1);
            }
        }
        drop(stream);
        super::tray::mic_status("Waiting for a Mac app to use the mic", false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn microphone_grant_is_scoped_to_the_pairing_and_input() {
        let path = format!(r"Software\Soundhop-Test-{}", std::process::id());
        let key = [1; 32];
        let restart = || Sharing::load(Some(&key), &path);
        let mut state = restart();
        assert!(!state.allowed);
        state.allowed = true;
        assert!(state.save(&path));
        let mut restored = restart();
        assert!(restored.allowed);
        assert!(restored.selected.is_none());
        assert!(restored.lease.is_none());

        restored.selected = Some("wasapi:test-input".parse().unwrap());
        assert!(restored.save(&path));
        let mut pinned = restart();
        assert!(pinned.allowed);
        assert_eq!(pinned.selected, restored.selected);
        assert!(!Sharing::load(Some(&[2; 32]), &path).allowed);
        assert!(!Sharing::load(None, &path).allowed);

        pinned.allowed = false;
        assert!(pinned.save(&path));
        assert!(!restart().allowed);
        let invalid = format!("{} invalid", pinned.pairing.unwrap());
        CURRENT_USER
            .create(&path)
            .unwrap()
            .set_string(GRANT, invalid)
            .unwrap();
        assert!(!restart().allowed);
        CURRENT_USER.remove_tree(&path).unwrap();
    }
}
