use crate::{
    playback::{Packet, Player},
    wire::*,
};
use std::{
    collections::BTreeMap,
    net::{SocketAddr, UdpSocket},
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};

static REQUESTED: AtomicBool = AtomicBool::new(false);
static RECEIVING: AtomicBool = AtomicBool::new(false);
static PLAYER: Mutex<Option<Player>> = Mutex::new(None);

// Aggregate counts only. Read once when Core Audio closes the microphone.
static REPAIRS: AtomicU32 = AtomicU32::new(0);
static SKIPPED: AtomicU32 = AtomicU32::new(0);
static MAX_GAP_MS: AtomicU32 = AtomicU32::new(0);
pub(super) static UNDERRUNS: AtomicU32 = AtomicU32::new(0);

#[repr(C)]
struct MicStats {
    repairs: u32,
    skipped: u32,
    underruns: u32,
    max_gap_ms: u32,
}

#[unsafe(no_mangle)]
extern "C" fn sh_mic_take_stats() -> MicStats {
    MicStats {
        repairs: REPAIRS.swap(0, Ordering::Relaxed),
        skipped: SKIPPED.swap(0, Ordering::Relaxed),
        underruns: UNDERRUNS.swap(0, Ordering::Relaxed),
        max_gap_ms: MAX_GAP_MS.swap(0, Ordering::Relaxed),
    }
}

pub fn requested() -> bool {
    REQUESTED.load(Ordering::Acquire)
}

#[unsafe(no_mangle)]
pub(super) extern "C" fn sh_mic(request: bool) {
    if REQUESTED.swap(request, Ordering::AcqRel) != request {
        super::sender::wake();
    }
}

#[unsafe(no_mangle)]
extern "C" fn sh_mic_receiving() -> bool {
    RECEIVING.load(Ordering::Relaxed)
}

// Called by the hidden Core Audio output. Never wait for a route change.
#[unsafe(no_mangle)]
pub(super) unsafe extern "C" fn sh_mic_render(out: *mut f32, frames: usize) {
    let buf = unsafe { std::slice::from_raw_parts_mut(out, frames) };
    if requested()
        && let Ok(mut slot) = PLAYER.try_lock()
        && let Some(player) = slot.as_mut()
    {
        player.render(buf, 1, 48000, |v| v);
    } else {
        buf.fill(0.);
    }
}

pub struct Input {
    pub addr: SocketAddr,
    session: Token,
    next: Option<u64>,
    output_seq: u64,
    pending: BTreeMap<u64, Packet>,
    last_audio: Option<Instant>,
    last_request: Option<Instant>,
    last_repair: Option<Instant>,
    waiting_since: Option<Instant>,
    tx: crossbeam_channel::Sender<Packet>,
}

impl Input {
    pub fn new(addr: SocketAddr) -> Self {
        let (tx, rx) = crossbeam_channel::bounded(MIC_HISTORY);
        *PLAYER.lock().unwrap() = Some(Player::microphone(rx));
        Self {
            addr,
            session: random(),
            next: None,
            output_seq: 0,
            pending: BTreeMap::new(),
            last_audio: None,
            last_request: None,
            last_repair: None,
            waiting_since: None,
            tx,
        }
    }

    pub fn recent(&self, now: Instant) -> bool {
        self.last_audio
            .is_some_and(|t| now.duration_since(t) < MIC_WINDOW)
    }

    // Renew independently of the stereo probes. A missed Ready reply must not
    // tear down a microphone that is still delivering authenticated audio.
    pub fn poll(&mut self, socket: &UdpSocket, codec: &Codec, now: Instant) {
        if self
            .last_audio
            .is_some_and(|t| now.duration_since(t) >= MIC_WINDOW)
        {
            self.session = random();
            self.last_audio = None;
            self.next = None;
            self.pending.clear();
            self.waiting_since = None;
            self.last_request = None;
            RECEIVING.store(false, Ordering::Relaxed);
        }
        let stalled = self
            .last_audio
            .is_some_and(|t| now.duration_since(t) >= Duration::from_millis(100));
        let interval = Duration::from_millis(if stalled { 40 } else { 100 });
        if self
            .last_request
            .is_none_or(|t| now.duration_since(t) >= interval)
        {
            self.last_request = Some(now);
            let _ = socket.send_to(&codec.seal(&Message::MicRequest(self.session)), self.addr);
        }
        self.drain(socket, codec, now);
    }

    // Reorder on the network thread so Core Audio only sees contiguous speech.
    // Bound head-of-line blocking if the PC is old or the missing data expired.
    fn drain(&mut self, socket: &UdpSocket, codec: &Codec, now: Instant) {
        while let Some((&first, _)) = self.pending.first_key_value() {
            let next = self.next.unwrap_or(first);
            if first == next {
                // The repair wait already elapsed in real time. Do not render
                // a second gap for expired packets with missing wire numbers.
                let (_, mut packet) = self.pending.pop_first().unwrap();
                packet.seq = self.output_seq + 1;
                if self.tx.try_send(packet).is_ok() {
                    self.output_seq += 1;
                } else {
                    SKIPPED.fetch_add(1, Ordering::Relaxed);
                }
                self.next = Some(first + 1);
                self.waiting_since = None;
                continue;
            }
            let waited = now.duration_since(*self.waiting_since.get_or_insert(now));
            // An occasional surviving packet during an outage is not a restart.
            // Give a sparse burst the history window, but do not stall an
            // otherwise healthy stream on one unrepairable packet.
            let (&newest, latest) = self.pending.last_key_value().unwrap();
            let span = newest - next;
            let history =
                (latest.rate as u64 * MIC_WINDOW.as_secs() / FRAMES as u64).min(MIC_HISTORY as u64);
            let flowing = self.pending.len() as u64 * 2 >= span;
            if span >= history
                || waited >= MIC_WINDOW
                || (flowing && waited >= Duration::from_millis(120))
            {
                SKIPPED.fetch_add(
                    (first - next).min(u32::MAX as u64) as u32,
                    Ordering::Relaxed,
                );
                self.next = Some(first);
                continue;
            }
            if self
                .last_repair
                .is_none_or(|t| now.duration_since(t) >= Duration::from_millis(12))
            {
                let mut missing = 0;
                for bit in 0..16 {
                    if bit < newest - next && !self.pending.contains_key(&(next + bit)) {
                        missing |= 1 << bit;
                    }
                }
                let req = Message::MicRepair {
                    session: self.session,
                    first: next,
                    missing,
                };
                let _ = socket.send_to(&codec.seal(&req), self.addr);
                REPAIRS.fetch_add(1, Ordering::Relaxed);
                self.last_repair = Some(now);
            }
            break;
        }
    }

    pub fn receive(&mut self, msg: Message, socket: &UdpSocket, codec: &Codec, now: Instant) {
        match msg {
            Message::MicChallenge { session, challenge } if session == self.session => {
                let reply = Message::MicConfirm { session, challenge };
                let _ = socket.send_to(&codec.seal(&reply), self.addr);
            }
            Message::MicAudio {
                session,
                seq,
                rate,
                samples,
            } if session == self.session
                && seq != 0
                && seq != u64::MAX
                && self.next.is_none_or(|next| seq >= next)
                && !self.pending.contains_key(&seq) =>
            {
                if let Some(previous) = self.last_audio.replace(now) {
                    MAX_GAP_MS.fetch_max(
                        now.duration_since(previous).as_millis() as u32,
                        Ordering::Relaxed,
                    );
                }
                // Use the same jitter buffer and drift compensation as stereo playback.
                let samples = Box::new(samples.map(|v| [v; 2]));
                self.pending.insert(
                    seq,
                    Packet {
                        session,
                        seq,
                        rate,
                        samples,
                    },
                );
                RECEIVING.store(true, Ordering::Relaxed);
            }
            _ => {}
        }
    }
}

impl Drop for Input {
    fn drop(&mut self) {
        RECEIVING.store(false, Ordering::Relaxed);
        *PLAYER.lock().unwrap() = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::receiver::Receiver;

    // Deliberately discard encrypted datagrams between the real Windows sender
    // and Mac input. Drive the clocks explicitly, with no live audio devices.
    #[test]
    fn recovers_lost_speech_in_order_after_a_burst() {
        let _guard = crate::sender::tests::BRIDGE.lock().unwrap();
        let pc = UdpSocket::bind(("127.0.0.1", 0)).unwrap();
        let mac = UdpSocket::bind(("127.0.0.1", 0)).unwrap();
        for s in [&mac, &pc] {
            s.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        }
        let key = random();
        let codec = Codec::new(&key);
        let (mut receiver, _) = Receiver::new(&key);
        let mut input = Input::new(pc.local_addr().unwrap());
        let mut buf = [0; 1200];
        let start = Instant::now();
        input.poll(&mac, &codec, start);
        let (n, addr) = pc.recv_from(&mut buf).unwrap();
        receiver.receive(&pc, addr, &mut buf[..n], start, true);
        let n = mac.recv(&mut buf).unwrap();
        input.receive(codec.open(&mut buf[..n]).unwrap(), &mac, &codec, start);
        let n = pc.recv(&mut buf).unwrap();
        let mut lease = None;
        receiver
            .receive(&pc, addr, &mut buf[..n], start, true)
            .unwrap()
            .apply(&mut lease, &pc, start);
        for s in [&mac, &pc] {
            s.set_nonblocking(true).unwrap();
        }
        sh_mic_take_stats();
        let mut heard = Vec::new();
        sh_mic(true);
        // First a short loss, then ~940 ms of isolated 5 ms fragments,
        // followed by a 930 ms blackout that also loses control traffic.
        for tick in 0..1100 {
            let now = start + Duration::from_millis(tick * 5);
            input.poll(&mac, &codec, now);
            for _ in 0..3 {
                while let Ok((n, addr)) = pc.recv_from(&mut buf) {
                    if matches!(tick, 40..=44 | 310..=495) {
                        continue;
                    }
                    if let Some(next) = receiver.receive(&pc, addr, &mut buf[..n], now, true) {
                        next.apply(&mut lease, &pc, now);
                    }
                }
                while let Ok((n, _)) = mac.recv_from(&mut buf) {
                    let msg = codec.open(&mut buf[..n]).unwrap();
                    if matches!(tick, 40..=44 | 310..=495) {
                        continue;
                    }
                    if matches!(msg, Message::MicAudio { .. })
                        && (122..310).contains(&tick)
                        && tick % 20 != 0
                    {
                        continue;
                    }
                    input.receive(msg, &mac, &codec, now);
                }
            }
            if tick < 550 {
                assert!(
                    lease.as_ref().unwrap().active(now),
                    "mic permission expired at {tick}"
                );
                let seq = tick + 1;
                lease
                    .as_mut()
                    .unwrap()
                    .send(&pc, seq, 48000, [seq as i16 * 48; FRAMES], now);
            }
            let mut out = [0.; FRAMES];
            unsafe { sh_mic_render(out.as_mut_ptr(), out.len()) };
            heard.extend(
                out.iter()
                    .step_by(32)
                    .map(|sample| (sample * 32768. / 48.).round() as u64),
            );
        }
        sh_mic(false);
        let missing: Vec<_> = (1..=550).filter(|seq| !heard.contains(seq)).collect();
        assert!(
            missing.is_empty(),
            "lost {} speech packets, first {:?}",
            missing.len(),
            missing.first()
        );
        let stats = sh_mic_take_stats();
        assert!(stats.repairs > 0 && stats.max_gap_ms >= 930 && stats.underruns > 0);
        assert_eq!(stats.skipped, 0);
        assert!(heard.into_iter().filter(|v| *v != 0).is_sorted());
    }
}
