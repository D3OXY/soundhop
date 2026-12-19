use crate::{
    playback::{Packet, Player},
    wire::*,
};
use std::{
    collections::VecDeque,
    net::{SocketAddr, UdpSocket},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

#[derive(Default)]
struct Sequence {
    last: Option<Instant>,
    highest: u64,
    seen: u64,
}

impl Sequence {
    // Track the last 64 sequence numbers so a reordered packet only enters
    // the playback queue once, even if it arrived over both network paths.
    fn accept(&mut self, seq: u64, now: Instant) -> bool {
        if seq == 0 || seq == u64::MAX {
            return false;
        }
        if seq > self.highest {
            let advance = (seq - self.highest).min(64) as u32;
            self.seen = self.seen.checked_shl(advance).unwrap_or(0);
            self.highest = seq;
            self.last = Some(now);
        }
        let age = self.highest - seq;
        if age >= 64 || self.seen & (1 << age) != 0 {
            return false;
        }
        self.seen |= 1 << age;
        true
    }
}

struct Challenge {
    session: Token,
    nonce: Token,
    addr: SocketAddr,
    issued: Instant,
}

pub enum MicCommand {
    Renew(MicLease),
    Repair {
        session: Token,
        addr: SocketAddr,
        first: u64,
        missing: u16,
    },
}

impl MicCommand {
    // Called under the Windows permission lock. Repair can neither open the
    // device nor extend a lease, and replies only go to its verified peer.
    pub fn apply(self, current: &mut Option<MicLease>, socket: &UdpSocket, now: Instant) {
        match self {
            Self::Renew(mut next) => {
                if let Some(prior) = current.take()
                    && prior.session == next.session
                    && prior.addr == next.addr
                    && prior.active(now)
                {
                    next.history = prior.history;
                    next.last_repair = prior.last_repair;
                }
                *current = Some(next);
            }
            Self::Repair {
                session,
                addr,
                first,
                missing,
            } => {
                let Some(lease) = current.as_mut() else {
                    return;
                };
                if !lease.active(now)
                    || lease.addr != addr
                    || lease.session != session
                    || lease
                        .last_repair
                        .is_some_and(|t| now.duration_since(t) < Duration::from_millis(8))
                {
                    return;
                }
                lease.last_repair = Some(now);
                for sent in &lease.history {
                    let bit = sent.seq.wrapping_sub(first);
                    if bit < 16
                        && missing & (1 << bit) != 0
                        && now.duration_since(sent.at) <= MIC_WINDOW
                    {
                        let _ = socket.send_to(&sent.packet, lease.addr);
                    }
                }
            }
        }
    }
}

struct Sent {
    seq: u64,
    at: Instant,
    packet: Vec<u8>,
}

// A fresh round trip to the paired Mac is required for each short renewal.
// Replaying a recorded request alone must never start capture.
pub struct MicLease {
    session: Token,
    addr: SocketAddr,
    expires: Instant,
    history: VecDeque<Sent>,
    last_repair: Option<Instant>,
    codec: Arc<Codec>,
}

impl MicLease {
    pub fn active(&self, now: Instant) -> bool {
        now < self.expires
    }

    pub fn send(&mut self, socket: &UdpSocket, seq: u64, rate: u32, samples: Mono, now: Instant) {
        if self.active(now) {
            let packet = Message::MicAudio {
                session: self.session,
                seq,
                rate,
                samples: Box::new(samples),
            };
            let packet = self.codec.seal(&packet);
            let _ = socket.send_to(&packet, self.addr);
            while self.history.len() >= MIC_HISTORY
                || self
                    .history
                    .front()
                    .is_some_and(|s| now.duration_since(s.at) > MIC_WINDOW)
            {
                self.history.pop_front();
            }
            self.history.push_back(Sent {
                seq,
                at: now,
                packet,
            });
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
    ) -> Option<MicCommand> {
        match self.codec.open(data) {
            Some(Message::Probe(probe)) => {
                let msg = Message::Ready {
                    probe,
                    session: self.session,
                    playing: self.playing(now),
                };
                let _ = socket.send_to(&self.codec.seal(&msg), addr);
            }
            Some(Message::MicRepair {
                session,
                first,
                missing,
            }) if allow_mic => {
                return Some(MicCommand::Repair {
                    session,
                    addr,
                    first,
                    missing,
                });
            }
            Some(Message::MicRequest(session)) if allow_mic => {
                // A retry may overtake the previous response on a slow link.
                // Keep that challenge usable until confirmed or near expiry.
                let nonce = match self.challenge.as_ref() {
                    Some(p)
                        if p.session == session
                            && p.addr == addr
                            && now.duration_since(p.issued) < Duration::from_millis(400) =>
                    {
                        p.nonce
                    }
                    _ => {
                        let nonce = random();
                        self.challenge = Some(Challenge {
                            session,
                            nonce,
                            addr,
                            issued: now,
                        });
                        nonce
                    }
                };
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
                    return Some(MicCommand::Renew(MicLease {
                        history: VecDeque::new(),
                        last_repair: None,
                        session,
                        addr,
                        expires: now + Duration::from_millis(1100),
                        codec: self.codec.clone(),
                    }));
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
        let Some(MicCommand::Renew(lease)) = rx.receive(&pc, addr, &mut confirm(), now, true)
        else {
            panic!("missing lease")
        };
        assert!(lease.active(now));
        assert!(!lease.active(now + Duration::from_secs(2)));
        assert!(rx.receive(&pc, addr, &mut confirm(), now, true).is_none());
        rx.receive(&pc, addr, &mut request(), now, true);
        assert!(rx.receive(&pc, addr, &mut confirm(), now, true).is_none());
    }

    #[test]
    fn repairs_are_scoped_to_the_live_lease_and_cannot_extend_it() {
        let pc = UdpSocket::bind(("127.0.0.1", 0)).unwrap();
        let mac = UdpSocket::bind(("127.0.0.1", 0)).unwrap();
        let addr = mac.local_addr().unwrap();
        let session = random();
        let now = Instant::now();
        let expires = now + Duration::from_secs(1);
        let mut lease = Some(MicLease {
            addr,
            session,
            expires,
            codec: Arc::new(Codec::new(&random())),
            history: VecDeque::new(),
            last_repair: None,
        });
        let repair = |session, addr| MicCommand::Repair {
            session,
            addr,
            first: 1,
            missing: 1,
        };
        repair(random(), addr).apply(&mut lease, &pc, now);
        repair(session, pc.local_addr().unwrap()).apply(&mut lease, &pc, now);
        repair(session, addr).apply(&mut lease, &pc, expires);
        assert!(lease.as_ref().unwrap().last_repair.is_none());
        repair(session, addr).apply(&mut lease, &pc, now);
        assert_eq!(lease.as_ref().unwrap().last_repair, Some(now));
        assert_eq!(lease.as_ref().unwrap().expires, expires);
        lease = None;
        repair(session, addr).apply(&mut lease, &pc, now);
        assert!(lease.is_none());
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
