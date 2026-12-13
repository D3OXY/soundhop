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
            },
            player,
        )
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
            }) if session == self.session => {
                if seq > self.highest {
                    self.last_packet = Some(now);
                    self.highest = seq;
                }
                if seq.saturating_add(64) > self.highest {
                    let _ = self.tx.try_send(Packet {
                        session,
                        seq,
                        rate,
                        samples,
                    });
                }
            }
            _ => {}
        }
    }
}
