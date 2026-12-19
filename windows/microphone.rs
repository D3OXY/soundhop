use cpal::{
    Device, DeviceId, FromSample, SampleFormat, SizedSample, Stream, StreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use soundhop::{
    FRAMES,
    receiver::{MicCommand, MicLease},
};
use std::{
    net::UdpSocket,
    sync::{Condvar, Mutex},
    time::{Duration, Instant},
};

struct Sharing {
    allowed: bool,
    selected: Option<DeviceId>,
    lease: Option<MicLease>,
}

static STATE: Mutex<Sharing> = Mutex::new(Sharing {
    allowed: false,
    selected: None,
    lease: None,
});
static READY: Condvar = Condvar::new();

pub fn allowed() -> bool {
    STATE.lock().unwrap().allowed
}

pub fn allow(value: bool) {
    let mut state = STATE.lock().unwrap();
    state.allowed = value;
    state.lease = None;
    READY.notify_one();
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
    state.selected = id;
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
