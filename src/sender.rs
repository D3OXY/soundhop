use crate::{mic_input, wire::*};
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, bounded};
use std::{
    net::{Ipv4Addr, SocketAddr, UdpSocket},
    sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering},
    time::{Duration, Instant},
};

const PING: Duration = Duration::from_millis(300);
const LEASE: Duration = Duration::from_millis(1100);
const BLOCK: usize = 512;
struct Block {
    frames: [[f32; 2]; BLOCK],
    len: usize,
    rate: u32,
    captured: Instant,
}

struct Route {
    addr: SocketAddr,
    session: Token,
    heard: Instant,
    playing: bool,
}

#[derive(Default)]
struct Link {
    lan: Option<Route>,
    tail: Option<Route>,
    probe: Token,
    answered: [bool; 2],
}

impl Link {
    fn ping(
        &mut self,
        socket: &UdpSocket,
        codec: &Codec,
        tail: Option<Ipv4Addr>,
        discovery: SocketAddr,
    ) {
        self.probe = random();
        self.answered = [false; 2];
        let packet = codec.seal(&Message::Probe(self.probe));
        if let Some(ip) = tail {
            let _ = socket.send_to(&packet, (ip, PORT));
        }
        let lan = self.lan.as_ref().map_or(discovery, |r| r.addr);
        let _ = socket.send_to(&packet, lan);
    }

    fn accept(&mut self, msg: Message, addr: SocketAddr, tail: Option<Ipv4Addr>, now: Instant) {
        let Message::Ready {
            probe,
            session,
            playing,
        } = msg
        else {
            return;
        };
        let via_tail = link_is_tail(addr, tail);
        if probe != self.probe || self.answered[via_tail as usize] {
            return;
        }
        self.answered[via_tail as usize] = true;
        let slot = if via_tail {
            &mut self.tail
        } else {
            &mut self.lan
        };
        *slot = Some(Route {
            addr,
            session,
            heard: now,
            playing,
        });
    }

    fn current(&mut self, now: Instant) -> Option<&Route> {
        for route in [&mut self.lan, &mut self.tail] {
            if route
                .as_ref()
                .is_some_and(|r| now.duration_since(r.heard) >= LEASE)
            {
                *route = None;
            }
        }
        self.lan.as_ref().or(self.tail.as_ref())
    }
}

static BLOCKS: AtomicU32 = AtomicU32::new(0);

#[unsafe(no_mangle)]
extern "C" fn sh_blocks() -> u32 {
    BLOCKS.load(Ordering::Relaxed)
}

static ENABLED: AtomicBool = AtomicBool::new(true);
static SILENT_FRAMES: AtomicU32 = AtomicU32::new(0);
static STATUS: AtomicU8 = AtomicU8::new(0);
struct Worker {
    input: Sender<Block>,
    thread: std::thread::JoinHandle<()>,
}

static WORKER: std::sync::RwLock<Option<Worker>> = std::sync::RwLock::new(None);

fn stream(
    socket: UdpSocket,
    codec: Codec,
    tail: Option<Ipv4Addr>,
    discovery: SocketAddr,
    input: Receiver<Block>,
) {
    let mut link = Link::default();
    let mut mic: Option<mic_input::Input> = None;
    let mut next_ping = Instant::now();
    let mut discovery_interval = PING;
    let mut packet = [0u8; 1200];
    let mut samples = [[0; 2]; FRAMES];
    let (mut pos, mut seq, mut rate) = (0, 0, 0);
    loop {
        let want_mic = mic_input::requested();
        if !want_mic {
            mic = None;
        }
        if !ENABLED.load(Ordering::Acquire) && !want_mic {
            link = Link::default();
            STATUS.store(0, Ordering::Relaxed);
            pos = 0;
            if input.recv().is_err() {
                return;
            }
            next_ping = Instant::now();
            discovery_interval = PING;
            continue;
        }
        let now = Instant::now();
        let probing = now >= next_ping;
        if probing {
            if link.current(now).is_some() {
                discovery_interval = PING;
            }
            link.ping(&socket, &codec, tail, discovery);
            next_ping = now + discovery_interval;
            discovery_interval = (discovery_interval * 2).min(Duration::from_secs(2));
        }
        for _ in 0..16 {
            let Ok((n, addr)) = socket.recv_from(&mut packet) else {
                break;
            };
            if addr.port() == discovery.port()
                && let Some(msg) = codec.open(&mut packet[..n])
            {
                if matches!(msg, Message::Ready { .. }) {
                    link.accept(msg, addr, tail, now);
                } else if let Some(input) = mic.as_mut().filter(|m| m.addr == addr) {
                    input.receive(msg, &socket, &codec, now);
                }
                if link.current(now).is_some() {
                    next_ping = next_ping.min(now + PING);
                }
            }
        }
        let route = link.current(now);
        let peer = route
            .filter(|_| want_mic)
            .map(|r| r.addr)
            .or_else(|| mic.as_ref().filter(|m| m.recent(now)).map(|m| m.addr));
        let changed = mic.as_ref().map(|m| m.addr) != peer;
        if changed {
            drop(mic.take());
            mic = peer.map(mic_input::Input::new);
        }
        if let Some(input) = &mut mic {
            input.poll(&socket, &codec, now);
        }
        // Bits: reachable, Windows rendered audio recently, saved address.
        let status = route.map_or(0, |r| {
            1 | ((r.playing as u8) << 1) | ((link_is_tail(r.addr, tail) as u8) << 2)
        });
        if route.is_none() {
            pos = 0;
            SILENT_FRAMES.store(0, Ordering::Relaxed);
        }
        STATUS.store(status, Ordering::Relaxed);
        // A mic packet arrives about every 5 ms at 48 kHz. Keep draining the
        // socket during Mac silence, when capture no longer wakes this worker.
        let wait = if mic.is_some() {
            4
        } else if probing {
            50
        } else if route.is_some() {
            150
        } else {
            500
        };
        let block = match input.recv_timeout(
            next_ping
                .saturating_duration_since(now)
                .min(Duration::from_millis(wait)),
        ) {
            Ok(block) => block,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        if block.len == 0 {
            pos = 0;
            next_ping = Instant::now();
            continue;
        }
        let Some(route) = route else {
            pos = 0;
            continue;
        };
        if !ENABLED.load(Ordering::Acquire) || block.captured.elapsed() > Duration::from_millis(80)
        {
            pos = 0;
            continue;
        }
        if block.rate != rate {
            rate = block.rate;
            pos = 0;
        }
        for frame in &block.frames[..block.len] {
            samples[pos] = frame.map(|s| (s * 32768.0).round() as i16);
            pos += 1;
            if pos == FRAMES {
                seq += 1;
                let msg = Message::Audio {
                    session: route.session,
                    seq,
                    rate,
                    samples: Box::new(samples),
                };
                let _ = socket.send_to(&codec.seal(&msg), route.addr);
                pos = 0;
            }
        }
    }
}

fn link_is_tail(addr: SocketAddr, tail: Option<Ipv4Addr>) -> bool {
    tail.is_some_and(|ip| addr.ip() == ip)
}

// Replace the active sender only after opening the new socket. Dropping its
// queue wakes a parked worker as well as a running one.
#[unsafe(no_mangle)]
unsafe extern "C" fn sh_start(key: *const [u8; 32], tail: u32, enabled: bool) -> bool {
    let Ok(socket) = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)) else {
        return false;
    };
    if socket.set_broadcast(true).is_err() || socket.set_nonblocking(true).is_err() {
        return false;
    }
    let codec = Codec::new(unsafe { &*key });
    let (tx, rx) = bounded(12);
    let mut worker = WORKER.write().unwrap();
    if let Some(old) = worker.take() {
        drop(old.input);
        let _ = old.thread.join();
    }
    STATUS.store(0, Ordering::Relaxed);
    SILENT_FRAMES.store(0, Ordering::Relaxed);
    ENABLED.store(enabled, Ordering::Release);
    let thread = std::thread::spawn(move || {
        stream(
            socket,
            codec,
            (tail != 0).then(|| Ipv4Addr::from(tail)),
            (Ipv4Addr::BROADCAST, PORT).into(),
            rx,
        )
    });
    *worker = Some(Worker { input: tx, thread });
    true
}

#[unsafe(no_mangle)]
extern "C" fn sh_status() -> u8 {
    STATUS.load(Ordering::Relaxed)
}

#[unsafe(no_mangle)]
extern "C" fn sh_enable(enabled: bool) {
    ENABLED.store(enabled, Ordering::Release);
    STATUS.store(0, Ordering::Relaxed);
    SILENT_FRAMES.store(0, Ordering::Relaxed);
    wake();
}

pub(super) fn wake() {
    if let Some(worker) = WORKER.read().unwrap().as_ref() {
        // An empty block wakes the worker, including when parked on pause.
        let _ = worker.input.try_send(Block {
            frames: [[0.; 2]; BLOCK],
            len: 0,
            rate: 0,
            captured: Instant::now(),
        });
    }
}

#[unsafe(no_mangle)]
extern "C" fn sh_quiet() -> bool {
    SILENT_FRAMES.load(Ordering::Relaxed) == u32::MAX
}

// Keep a short tail so the receiver can play even a very short sound. Only
// drop samples that would round to zero in both channels on the wire.
fn suppress_silence(left: &[f32], right: &[f32], count: u32, rate: u32, state: &AtomicU32) -> bool {
    if left.iter().chain(right).any(|v| v.abs() >= 0.5 / 32768.) {
        state.store(0, Ordering::Relaxed);
        return false;
    }
    let previous = state.load(Ordering::Relaxed);
    if previous == u32::MAX {
        return true;
    }
    let total = previous.saturating_add(count);
    state.store(
        if total >= rate / 5 { u32::MAX } else { total },
        Ordering::Relaxed,
    );
    false
}

// Core Audio supplies either interleaved stereo or two planar channels.
#[unsafe(no_mangle)]
unsafe extern "C" fn sh_submit(left: *const f32, right: *const f32, count: usize, rate: u32) {
    let Ok(worker) = WORKER.try_read() else {
        return;
    };
    let Some(Worker { input, .. }) = worker.as_ref() else {
        return;
    };
    BLOCKS.fetch_add(1, Ordering::Relaxed);
    let (l, r) = unsafe {
        if right.is_null() {
            (std::slice::from_raw_parts(left, count * 2), &[][..])
        } else {
            (
                std::slice::from_raw_parts(left, count),
                std::slice::from_raw_parts(right, count),
            )
        }
    };
    if suppress_silence(l, r, count as u32, rate, &SILENT_FRAMES) {
        return;
    }
    let captured = Instant::now();
    for start in (0..count).step_by(BLOCK) {
        let len = BLOCK.min(count - start);
        let mut block = Block {
            frames: [[0.; 2]; BLOCK],
            len,
            rate,
            captured,
        };
        for (i, frame) in block.frames[..len].iter_mut().enumerate() {
            let j = start + i;
            *frame = if r.is_empty() {
                [l[2 * j], l[2 * j + 1]]
            } else {
                [l[j], r[j]]
            };
        }
        if input.try_send(block).is_err() {
            break;
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    #[test]
    fn silence_has_a_tail_and_resumes_on_first_quantizable_sample() {
        let state = AtomicU32::new(0);
        let quiet = [0.; 480];
        for _ in 0..20 {
            assert!(!suppress_silence(&quiet, &quiet, 480, 48000, &state));
        }
        assert!(suppress_silence(&quiet, &quiet, 480, 48000, &state));
        let mut right = quiet;
        right[479] = -0.5 / 32768.;
        assert!(!suppress_silence(&quiet, &right, 480, 48000, &state));
        assert!(!suppress_silence(&quiet, &quiet, 480, 48000, &state));
    }

    #[test]
    fn prefers_lan_then_fails_over_and_expires_without_replay() {
        let mut link = Link {
            probe: random(),
            ..Default::default()
        };
        let ip = Ipv4Addr::new(100, 100, 1, 1);
        let tail = Some(ip);
        let lan = SocketAddr::from(([192, 168, 1, 8], PORT));
        let vpn = SocketAddr::from((ip, PORT));
        let probe = link.probe;
        let ack = || Message::Ready {
            probe,
            session: [8; 16],
            playing: true,
        };
        let t = Instant::now();
        link.accept(ack(), lan, tail, t);
        link.accept(ack(), vpn, tail, t + PING);
        link.accept(ack(), lan, tail, t + PING);
        assert_eq!(link.current(t + PING).unwrap().addr, lan);
        assert_eq!(link.current(t + LEASE).unwrap().addr, vpn);
        assert!(link.current(t + LEASE + PING).is_none());
    }

    // Loopback tests share the process-wide Swift bridge.
    pub(crate) static BRIDGE: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn microphone_survives_missing_playback_probes_and_silences_on_stop() {
        let _guard = BRIDGE.lock().unwrap();
        let key = random();
        let (mut receiver, _) = crate::receiver::Receiver::new(&key);
        let sender = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        sender.set_nonblocking(true).unwrap();
        let pc = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        pc.set_read_timeout(Some(Duration::from_millis(50)))
            .unwrap();
        let dest = pc.local_addr().unwrap();
        let (tx, rx) = bounded(12);
        sh_enable(false);
        mic_input::sh_mic(true);
        let thread = std::thread::spawn(move || stream(sender, Codec::new(&key), None, dest, rx));
        let mut data = [0; 1200];
        let mut out = [0.; FRAMES];
        let start = Instant::now();
        let mut seq = 0;
        let mut survived = false;
        let codec = Codec::new(&key);
        while start.elapsed() < Duration::from_secs(3) {
            if let Ok((n, addr)) = pc.recv_from(&mut data)
                && !(seq > 0
                    && matches!(codec.open(&mut data[..n].to_vec()), Some(Message::Probe(_))))
                && let Some(crate::receiver::MicCommand::Renew(mut lease)) =
                    receiver.receive(&pc, addr, &mut data[..n], Instant::now(), true)
            {
                for _ in 0..14 {
                    seq += 1;
                    lease.send(&pc, seq, 44100, [8192; FRAMES], Instant::now());
                }
            }
            unsafe { mic_input::sh_mic_render(out.as_mut_ptr(), out.len()) };
            if out[0] != 0. && sh_status() == 0 && start.elapsed() > LEASE {
                survived = true;
                break;
            }
        }
        let rendered = out;
        mic_input::sh_mic(false);
        unsafe { mic_input::sh_mic_render(out.as_mut_ptr(), out.len()) };
        drop(tx);
        thread.join().unwrap();
        sh_enable(true);
        assert!(survived);
        assert!(!receiver.has_audio());
        assert!(rendered.iter().all(|v| *v == 0.25));
        assert!(out.iter().all(|v| *v == 0.));
    }

    #[test]
    fn duplex_loopback_keeps_mic_separate_from_playback_and_recovers_on_disconnect() {
        let _guard = BRIDGE.lock().unwrap();
        use crate::receiver::Receiver;
        let key = random();
        let (mut receiver, mut player) = Receiver::new(&key);
        let sender = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        sender.set_nonblocking(true).unwrap();
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_millis(20)))
            .unwrap();
        let dest = socket.local_addr().unwrap();
        let (tx, rx) = bounded(12);
        let thread = std::thread::spawn(move || stream(sender, Codec::new(&key), None, dest, rx));
        let start = Instant::now();
        let mut buf = [0; 1200];
        let mut sent = false;
        let mut rendered = false;
        let mut mic_rendered = false;
        let mut seq = 0;
        mic_input::sh_mic(true);
        while start.elapsed() < Duration::from_secs(3) && (sh_status() & 2 == 0 || !mic_rendered) {
            if let Ok((n, addr)) = socket.recv_from(&mut buf) {
                let now = Instant::now();
                receiver.tick(now);
                if let Some(crate::receiver::MicCommand::Renew(mut lease)) =
                    receiver.receive(&socket, addr, &mut buf[..n], now, true)
                {
                    for _ in 0..14 {
                        seq += 1;
                        lease.send(&socket, seq, 48000, [-4096; FRAMES], now);
                    }
                }
            }
            if sh_status() & 1 != 0 && !sent {
                assert_eq!(sh_status(), 1);
                for _ in 0..6 {
                    tx.send(Block {
                        frames: [[0.25, -0.5]; BLOCK],
                        len: FRAMES,
                        rate: 48000,
                        captured: Instant::now(),
                    })
                    .unwrap();
                }
                sent = true;
            }
            let mut mic = [0.; FRAMES];
            unsafe { mic_input::sh_mic_render(mic.as_mut_ptr(), mic.len()) };
            if mic[0] != 0. {
                assert_eq!(mic[0], -0.125);
                mic_rendered = true;
            }
            let mut out = [0.; 480];
            player.render(&mut out, 2, 44100, |v| v);
            if out[0] != 0. {
                assert_eq!(&out[..2], &[0.25, -0.5]);
                rendered = true;
            }
        }
        mic_input::sh_mic(false);
        assert!(rendered && mic_rendered);
        assert_eq!(sh_status(), 3);
        drop(socket);
        std::thread::sleep(LEASE + Duration::from_millis(150));
        assert_eq!(sh_status(), 0);
        drop(tx);
        thread.join().unwrap();
    }
}
