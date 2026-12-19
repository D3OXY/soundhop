use crate::{
    playback::{Packet, Player, Sequence},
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

struct Challenge {
    session: Token,
    nonce: Token,
    addr: SocketAddr,
    issued: Instant,
}

// A fresh round trip to the paired Mac is required for each short renewal.
// Replaying a recorded request alone must never start capture.
pub struct MicLease {
    session: Token,
    addr: SocketAddr,
    expires: Instant,
    codec: Arc<Codec>,
}

impl MicLease {
    pub fn active(&self, now: Instant) -> bool {
        now < self.expires
    }

    pub fn send(&self, socket: &UdpSocket, seq: u64, rate: u32, samples: Mono) {
        if self.active(Instant::now()) {
            let packet = Message::MicAudio {
                session: self.session,
                seq,
                rate,
                samples: Box::new(samples),
            };
            let _ = socket.send_to(&self.codec.seal(&packet), self.addr);
        }
    }
}

pub struct Receiver {
    codec: Arc<Codec>,
    session: Token,
    tx: crossbeam_channel::Sender<Packet>,
    rendered: Arc<AtomicBool>,
    last_play: Option<Instant>,
    sequence: Sequence,
    challenge: Option<Challenge>,
}

impl Receiver {
    pub fn new(key: &[u8; 32]) -> (Self, Player) {
        let (tx, rx) = crossbeam_channel::bounded(64);
        let rendered = Arc::default();
        let player = Player::new(rx, Arc::clone(&rendered));
        (
            Self {
                codec: Arc::new(Codec::new(key)),
                session: random(),
                tx,
                rendered,
                last_play: None,
                sequence: Sequence::default(),
                challenge: None,
            },
            player,
        )
    }

    pub fn has_audio(&self) -> bool {
        self.sequence.last.is_some()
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
            .sequence
            .last
            .is_some_and(|t| now.duration_since(t) > Duration::from_millis(1500))
        {
            self.session = random();
            self.sequence = Sequence::default();
            self.last_play = None;
        }
    }

    pub fn receive(
        &mut self,
        socket: &UdpSocket,
        addr: SocketAddr,
        data: &mut [u8],
        now: Instant,
        allow_mic: bool,
    ) -> Option<MicLease> {
        match self.codec.open(data) {
            Some(Message::Probe(probe)) => {
                let msg = Message::Ready {
                    probe,
                    session: self.session,
                    playing: self.playing(now),
                };
                let _ = socket.send_to(&self.codec.seal(&msg), addr);
            }
            Some(Message::MicRequest(session)) if allow_mic => {
                let nonce = random();
                self.challenge = Some(Challenge {
                    session,
                    nonce,
                    addr,
                    issued: now,
                });
                let reply = Message::MicChallenge {
                    session,
                    challenge: nonce,
                };
                let _ = socket.send_to(&self.codec.seal(&reply), addr);
            }
            Some(Message::MicConfirm { session, challenge }) if allow_mic => {
                let pending = self.challenge.as_ref()?;
                if pending.addr == addr
                    && pending.session == session
                    && pending.nonce == challenge
                    && now.duration_since(pending.issued) < Duration::from_millis(600)
                {
                    self.challenge = None;
                    return Some(MicLease {
                        session,
                        addr,
                        expires: now + Duration::from_millis(1100),
                        codec: self.codec.clone(),
                    });
                }
            }
            Some(Message::Audio {
                session,
                seq,
                rate,
                samples,
            }) if session == self.session && self.sequence.accept(seq, now) => {
                let _ = self.tx.try_send(Packet {
                    session,
                    seq,
                    rate,
                    samples,
                });
            }
            _ => {}
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn microphone_needs_permission_and_a_fresh_reply_from_the_requesting_address() {
        let key = random();
        let (mut rx, _) = Receiver::new(&key);
        let codec = Codec::new(&key);
        let pc = UdpSocket::bind(("127.0.0.1", 0)).unwrap();
        let mac = UdpSocket::bind(("127.0.0.1", 0)).unwrap();
        let addr = mac.local_addr().unwrap();
        let session = random();
        let now = Instant::now();
        let request = || codec.seal(&Message::MicRequest(session));
        rx.receive(&pc, addr, &mut request(), now, false);
        assert!(rx.challenge.is_none());
        rx.receive(&pc, addr, &mut request(), now, true);
        let challenge = rx.challenge.as_ref().unwrap().nonce;
        let confirm = || codec.seal(&Message::MicConfirm { session, challenge });
        assert!(
            rx.receive(&pc, pc.local_addr().unwrap(), &mut confirm(), now, true)
                .is_none()
        );
        assert!(rx.receive(&pc, addr, &mut confirm(), now, false).is_none());
        let lease = rx.receive(&pc, addr, &mut confirm(), now, true).unwrap();
        assert!(lease.active(now));
        assert!(!lease.active(now + Duration::from_secs(2)));
        assert!(rx.receive(&pc, addr, &mut confirm(), now, true).is_none());
        rx.receive(&pc, addr, &mut request(), now, true);
        assert!(rx.receive(&pc, addr, &mut confirm(), now, true).is_none());
    }

    #[test]
    fn only_fresh_audio_keeps_the_output_open() {
        let (mut rx, _player) = Receiver::new(&[3; 32]);
        let now = Instant::now();
        let session = rx.session;
        assert!(!rx.has_audio());
        assert!(rx.sequence.accept(100, now));
        assert!(rx.sequence.accept(99, now));
        assert!(!rx.sequence.accept(99, now));
        assert!(!rx.sequence.accept(36, now));
        assert!(!rx.sequence.accept(100, now + Duration::from_secs(1)));
        rx.tick(now + Duration::from_secs(2));
        assert!(!rx.has_audio());
        assert_ne!(rx.session, session);
        assert!(rx.sequence.accept(1, now + Duration::from_secs(2)));
    }
}
