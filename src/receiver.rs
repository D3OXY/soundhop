use crate::{
    playback::{Packet, Player},
    wire::*,
};
use std::{
    net::{SocketAddr, UdpSocket},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

pub struct Receiver {
    codec: Codec,
    session: Token,
    tx: crossbeam_channel::Sender<Packet>,
    rendered: Arc<AtomicBool>,
    last_play: Option<Instant>,
    last_packet: Option<Instant>,
    highest: u64,
    seen: u64,
}

impl Receiver {
    pub fn new(key: &[u8; 32]) -> (Self, Player) {
        let (tx, rx) = crossbeam_channel::bounded(64);
        let rendered = Arc::default();
        let player = Player::new(rx, Arc::clone(&rendered));
        (
            Self {
                codec: Codec::new(key),
                session: random(),
                tx,
                rendered,
                last_play: None,
                last_packet: None,
                highest: 0,
                seen: 0,
            },
            player,
        )
    }

    pub fn has_audio(&self) -> bool {
        self.last_packet.is_some()
    }

    // Track the last 64 sequence numbers so a reordered packet only enters
    // the playback queue once, even if it arrived over both network paths.
    fn accept_sequence(&mut self, seq: u64, now: Instant) -> bool {
        if seq == 0 || seq == u64::MAX {
            return false;
        }
        if seq > self.highest {
            let advance = (seq - self.highest).min(64) as u32;
            self.seen = self.seen.checked_shl(advance).unwrap_or(0);
            self.highest = seq;
            self.last_packet = Some(now);
        }
        let age = self.highest - seq;
        if age >= 64 || self.seen & (1 << age) != 0 {
            return false;
        }
        self.seen |= 1 << age;
        true
    }

    pub fn playing(&self, now: Instant) -> bool {
        self.last_play
            .is_some_and(|t| now.duration_since(t) < Duration::from_millis(650))
    }

    pub fn tick(&mut self, now: Instant) {
        if self.rendered.swap(false, Ordering::Relaxed) {
            self.last_play = Some(now);
        }
        if self
            .last_packet
            .is_some_and(|t| now.duration_since(t) > Duration::from_millis(1500))
        {
            self.session = random();
            self.last_packet = None;
            self.highest = 0;
            self.seen = 0;
            self.last_play = None;
        }
    }

    pub fn receive(&mut self, socket: &UdpSocket, addr: SocketAddr, data: &mut [u8], now: Instant) {
        match self.codec.open(data) {
            Some(Message::Probe(probe)) => {
                let msg = Message::Ready {
                    probe,
                    session: self.session,
                    playing: self.playing(now),
                };
                let _ = socket.send_to(&self.codec.seal(&msg), addr);
            }
            Some(Message::Audio {
                session,
                seq,
                rate,
                samples,
            }) if session == self.session && self.accept_sequence(seq, now) => {
                let _ = self.tx.try_send(Packet {
                    session,
                    seq,
                    rate,
                    samples,
                });
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_fresh_audio_keeps_the_output_open() {
        let (mut rx, _player) = Receiver::new(&[3; 32]);
        let now = Instant::now();
        let session = rx.session;
        assert!(!rx.has_audio());
        assert!(rx.accept_sequence(100, now));
        assert!(rx.accept_sequence(99, now));
        assert!(!rx.accept_sequence(99, now));
        assert!(!rx.accept_sequence(36, now));
        assert!(!rx.accept_sequence(100, now + Duration::from_secs(1)));
        rx.tick(now + Duration::from_secs(2));
        assert!(!rx.has_audio());
        assert_ne!(rx.session, session);
        assert!(rx.accept_sequence(1, now + Duration::from_secs(2)));
    }
}
