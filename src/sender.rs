use crate::wire::*;
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, bounded};
use std::{
    net::{Ipv4Addr, SocketAddr, UdpSocket},
    sync::atomic::{AtomicU8, AtomicU32, Ordering},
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

static STATUS: AtomicU8 = AtomicU8::new(0);
static INPUT: std::sync::OnceLock<Sender<Block>> = std::sync::OnceLock::new();

fn stream(
    socket: UdpSocket,
    codec: Codec,
    tail: Option<Ipv4Addr>,
    discovery: SocketAddr,
    input: Receiver<Block>,
) {
    let mut link = Link::default();
    let mut next_ping = Instant::now();
    let mut packet = [0u8; 1200];
    let mut samples = [[0; 2]; FRAMES];
    let (mut pos, mut seq, mut rate) = (0, 0, 0);
    loop {
        let now = Instant::now();
        if now >= next_ping {
            link.current(now);
            link.ping(&socket, &codec, tail, discovery);
            next_ping = now + PING;
        }
        for _ in 0..16 {
            let Ok((n, addr)) = socket.recv_from(&mut packet) else {
                break;
            };
            if addr.port() == discovery.port()
                && let Some(msg) = codec.open(&mut packet[..n])
            {
                link.accept(msg, addr, tail, now);
            }
        }
        let route = link.current(now);
        // Bits: reachable, Windows rendered audio recently, Tailscale path.
        let status = route.map_or(0, |r| {
            1 | ((r.playing as u8) << 1) | ((link_is_tail(r.addr, tail) as u8) << 2)
        });
        STATUS.store(status, Ordering::Relaxed);
        let block =
            match input.recv_timeout(Duration::from_millis(if route.is_some() { 5 } else { 40 })) {
                Ok(block) => block,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return,
            };
        let Some(route) = route else {
            pos = 0;
            continue;
        };
        if block.captured.elapsed() > Duration::from_millis(80) {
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

// The process owns one sender, which lives until the menu bar app exits.
#[unsafe(no_mangle)]
unsafe extern "C" fn sh_start(key: *const [u8; 32], tail: u32) -> bool {
    let Ok(socket) = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)) else {
        return false;
    };
    if socket.set_broadcast(true).is_err() || socket.set_nonblocking(true).is_err() {
        return false;
    }
    let codec = Codec::new(unsafe { &*key });
    let (tx, rx) = bounded(12);
    if INPUT.set(tx).is_err() {
        return false;
    }
    std::thread::spawn(move || {
        stream(
            socket,
            codec,
            (tail != 0).then(|| Ipv4Addr::from(tail)),
            (Ipv4Addr::BROADCAST, PORT).into(),
            rx,
        )
    });
    true
}

#[unsafe(no_mangle)]
extern "C" fn sh_status() -> u8 {
    STATUS.load(Ordering::Relaxed)
}

// Core Audio supplies either interleaved stereo or two planar channels.
#[unsafe(no_mangle)]
unsafe extern "C" fn sh_submit(left: *const f32, right: *const f32, count: usize, rate: u32) {
    let Some(input) = INPUT.get() else { return };
    BLOCKS.fetch_add(1, Ordering::Relaxed);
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
            unsafe {
                *frame = if right.is_null() {
                    [*left.add(2 * j), *left.add(2 * j + 1)]
                } else {
                    [*left.add(j), *right.add(j)]
                };
            }
        }
        if input.try_send(block).is_err() {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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

    #[test]
    fn loopback_requires_playback_before_muting_and_recovers_on_disconnect() {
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
        while start.elapsed() < Duration::from_secs(3) && sh_status() & 2 == 0 {
            if let Ok((n, addr)) = socket.recv_from(&mut buf) {
                let now = Instant::now();
                receiver.tick(now);
                receiver.receive(&socket, addr, &mut buf[..n], now);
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
            let mut out = [0.; 480];
            player.render(&mut out, 2, 44100, |v| v);
            if out[0] != 0. {
                assert_eq!(&out[..2], &[0.25, -0.5]);
                rendered = true;
            }
        }
        assert!(rendered);
        assert_eq!(sh_status(), 3);
        drop(socket);
        std::thread::sleep(LEASE + Duration::from_millis(150));
        assert_eq!(sh_status(), 0);
        drop(tx);
        thread.join().unwrap();
    }
}
