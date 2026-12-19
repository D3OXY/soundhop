mod microphone;
mod tray;

use cpal::{
    Device, FromSample, OutputCallbackInfo, SampleFormat, SizedSample, Stream, StreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use soundhop::{PORT, playback::Player, receiver::Receiver};
use std::{
    net::UdpSocket,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

pub fn run() {
    let Ok(socket) = UdpSocket::bind(("0.0.0.0", PORT)) else {
        return tray::error("Could not open UDP port 48573. Soundhop may already be running.");
    };
    let key = match crate::pairing::load() {
        Ok(key) => key,
        Err(message) => return tray::error(message),
    };
    let Ok(mic_socket) = socket.try_clone() else {
        return tray::error("Could not open the microphone connection.");
    };
    microphone::set_pairing(key.as_ref());
    std::thread::spawn(move || microphone::run(mic_socket));
    std::thread::spawn(move || listen(socket, key));
    tray::run(key.is_none());
}

fn receive(
    socket: &UdpSocket,
    mut receiver: Option<&mut Receiver>,
    buf: &mut [u8],
) -> Option<[u8; 32]> {
    let result = socket.recv_from(buf);
    let now = Instant::now();
    if let Some(rx) = receiver.as_mut() {
        rx.tick(now);
    }
    match result {
        Ok((len, addr)) if buf[..len].starts_with(b"SHP1") => {
            let key = crate::pairing::receive(socket, addr, &buf[..len]);
            if let Some(ref key) = key {
                microphone::set_pairing(Some(key));
            }
            return key;
        }
        Ok((len, addr)) => {
            if let Some(rx) = receiver
                && let Some(command) =
                    rx.receive(socket, addr, &mut buf[..len], now, microphone::allowed())
            {
                microphone::handle(command, socket);
            }
        }
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::WouldBlock
                    | std::io::ErrorKind::TimedOut
                    | std::io::ErrorKind::ConnectionReset
            ) => {}
        Err(_) => std::thread::sleep(Duration::from_millis(100)),
    }
    None
}

fn listen(socket: UdpSocket, mut key: Option<[u8; 32]>) {
    let host = cpal::default_host();
    let mut buf = [0u8; 1200];
    'sessions: loop {
        // Keep the audio device free until the first authenticated audio packet.
        tray::status("Waiting for Mac");
        if socket.set_read_timeout(None).is_err() {
            return tray::error("Could not configure the network socket.");
        }
        let Some(current) = key else {
            tray::status("Pair with a Mac to start");
            while key.is_none() {
                key = receive(&socket, None, &mut buf);
            }
            continue;
        };
        let (mut receiver, player) = Receiver::new(&current);
        while !receiver.has_audio() {
            if let Some(new_key) = receive(&socket, Some(&mut receiver), &mut buf) {
                key = Some(new_key);
                continue 'sessions;
            }
        }
        if socket
            .set_read_timeout(Some(Duration::from_millis(250)))
            .is_err()
        {
            return tray::error("Could not configure the network socket.");
        }
        let failed = Arc::new(AtomicBool::new(false));
        let heartbeat = Arc::new(AtomicBool::new(false));
        let output = host.default_output_device().and_then(|device| {
            let id = device.id().ok()?;
            let cfg = device.default_output_config().ok()?;
            let build = match cfg.sample_format() {
                SampleFormat::F32 => open::<f32>,
                SampleFormat::I16 => open::<i16>,
                SampleFormat::I32 => open::<i32>,
                _ => return None,
            };
            let stream = build(
                &device,
                cfg.into(),
                player,
                failed.clone(),
                heartbeat.clone(),
            )?;
            Some((id, stream))
        });
        let Some((device_id, _stream)) = output else {
            tray::status("No audio output · Retrying");
            let retry = Instant::now() + Duration::from_secs(2);
            while Instant::now() < retry {
                if let Some(new_key) = receive(&socket, Some(&mut receiver), &mut buf) {
                    key = Some(new_key);
                    break;
                }
            }
            continue;
        };
        let mut check = Instant::now();
        let mut last_callback = check;
        while !failed.load(Ordering::Relaxed) {
            if let Some(new_key) = receive(&socket, Some(&mut receiver), &mut buf) {
                key = Some(new_key);
                continue 'sessions;
            }
            let now = Instant::now();
            if !receiver.has_audio() {
                break;
            }
            if now >= check {
                if heartbeat.swap(false, Ordering::Relaxed) {
                    last_callback = now;
                } else if now.duration_since(last_callback) > Duration::from_secs(2) {
                    break;
                }
                if host
                    .default_output_device()
                    .and_then(|d| d.id().ok())
                    .as_ref()
                    != Some(&device_id)
                {
                    break;
                }
                tray::status(if receiver.playing(now) {
                    "Playing Mac audio"
                } else {
                    "Waiting for Mac"
                });
                check = now + Duration::from_secs(1);
            }
        }
    }
}

fn open<T: SizedSample + FromSample<f32>>(
    device: &Device,
    cfg: StreamConfig,
    mut player: Player,
    failed: Arc<AtomicBool>,
    heartbeat: Arc<AtomicBool>,
) -> Option<Stream> {
    let channels = cfg.channels as usize;
    let rate = cfg.sample_rate;
    let stream = device
        .build_output_stream(
            cfg,
            move |out: &mut [T], _: &OutputCallbackInfo| {
                heartbeat.store(true, Ordering::Relaxed);
                player.render(out, channels, rate, T::from_sample)
            },
            move |err| {
                if !matches!(
                    err.kind(),
                    cpal::ErrorKind::Xrun | cpal::ErrorKind::RealtimeDenied
                ) {
                    failed.store(true, Ordering::Relaxed);
                }
            },
            None,
        )
        .ok()?;
    stream.play().ok()?;
    Some(stream)
}
