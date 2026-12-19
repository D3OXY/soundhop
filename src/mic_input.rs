use crate::{
    playback::{Packet, Player, Sequence},
    wire::*,
};
use std::{
    net::{SocketAddr, UdpSocket},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

static REQUESTED: AtomicBool = AtomicBool::new(false);
static RECEIVING: AtomicBool = AtomicBool::new(false);
static PLAYER: Mutex<Option<Player>> = Mutex::new(None);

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
    sequence: Sequence,
    tx: crossbeam_channel::Sender<Packet>,
}

impl Input {
    pub fn new(addr: SocketAddr) -> Self {
        let (tx, rx) = crossbeam_channel::bounded(64);
        *PLAYER.lock().unwrap() = Some(Player::new(rx, Arc::default()));
        Self {
            addr,
            session: random(),
            sequence: Sequence::default(),
            tx,
        }
    }

    pub fn renew(&mut self, socket: &UdpSocket, codec: &Codec, now: Instant) {
        if self
            .sequence
            .last
            .is_some_and(|t| now.duration_since(t) > Duration::from_millis(600))
        {
            RECEIVING.store(false, Ordering::Relaxed);
            self.session = random();
            self.sequence = Sequence::default();
        }
        let _ = socket.send_to(&codec.seal(&Message::MicRequest(self.session)), self.addr);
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
            } if session == self.session && self.sequence.accept(seq, now) => {
                // Use the same jitter buffer and drift compensation as stereo playback.
                let samples = Box::new(samples.map(|v| [v; 2]));
                let _ = self.tx.try_send(Packet {
                    session,
                    seq,
                    rate,
                    samples,
                });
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
