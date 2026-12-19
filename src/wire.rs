use chacha20poly1305::{KeyInit, XChaCha20Poly1305, aead::AeadInPlace};

pub const PORT: u16 = 48573;
pub const FRAMES: usize = 240;
// Two seconds of encrypted microphone history at 48 kHz, with a hard packet cap.
pub const MIC_HISTORY: usize = 512;
pub const MIC_WINDOW: std::time::Duration = std::time::Duration::from_secs(2);
pub type Token = [u8; 16];
pub type Mono = [i16; FRAMES];
pub type Stereo = [i16; 2];
pub type Samples = [Stereo; FRAMES];

pub fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).expect("system RNG");
    bytes
}

pub enum Message {
    Probe(Token),
    Ready {
        probe: Token,
        session: Token,
        playing: bool,
    },
    MicRequest(Token),
    MicRepair {
        session: Token,
        first: u64,
        missing: u16,
    },
    MicChallenge {
        session: Token,
        challenge: Token,
    },
    MicConfirm {
        session: Token,
        challenge: Token,
    },
    MicAudio {
        session: Token,
        seq: u64,
        rate: u32,
        samples: Box<Mono>,
    },
    Audio {
        session: Token,
        seq: u64,
        rate: u32,
        samples: Box<Samples>,
    },
}

pub struct Codec(XChaCha20Poly1305);

impl Codec {
    pub fn new(key: &[u8; 32]) -> Self {
        Self(XChaCha20Poly1305::new(key.into()))
    }

    pub fn seal(&self, message: &Message) -> Vec<u8> {
        let mut body = Vec::with_capacity(1060);
        match message {
            Message::Probe(token) => {
                body.push(1);
                body.extend(token);
            }
            Message::Ready {
                probe,
                session,
                playing,
            } => {
                body.push(2);
                body.extend(probe);
                body.extend(session);
                body.push(*playing as u8);
            }
            Message::MicRepair {
                session,
                first,
                missing,
            } => {
                body.push(8);
                body.extend(session);
                body.extend(first.to_le_bytes());
                body.extend(missing.to_le_bytes());
            }
            Message::MicRequest(session) => {
                body.push(4);
                body.extend(session);
            }
            Message::MicChallenge { session, challenge }
            | Message::MicConfirm { session, challenge } => {
                body.push(if matches!(message, Message::MicChallenge { .. }) {
                    5
                } else {
                    6
                });
                body.extend(session);
                body.extend(challenge);
            }
            Message::MicAudio {
                session,
                seq,
                rate,
                samples,
            } => {
                body.push(7);
                body.extend(session);
                body.extend(seq.to_le_bytes());
                body.extend(rate.to_le_bytes());
                for value in samples.iter() {
                    body.extend(value.to_le_bytes());
                }
            }
            Message::Audio {
                session,
                seq,
                rate,
                samples,
            } => {
                body.push(3);
                body.extend(session);
                body.extend(seq.to_le_bytes());
                body.extend(rate.to_le_bytes());
                for value in samples.iter().flatten() {
                    body.extend(value.to_le_bytes());
                }
            }
        }
        let nonce: [u8; 24] = random();
        self.0
            .encrypt_in_place((&nonce).into(), b"Soundhop/1", &mut body)
            .unwrap();
        body.extend(nonce);
        body
    }

    pub fn open(&self, packet: &mut [u8]) -> Option<Message> {
        if !(57..=1060).contains(&packet.len()) {
            return None;
        }
        let (sealed, nonce) = packet.split_at_mut(packet.len() - 24);
        let (body, tag) = sealed.split_at_mut(sealed.len() - 16);
        self.0
            .decrypt_in_place_detached((&*nonce).into(), b"Soundhop/1", body, (&*tag).into())
            .ok()?;
        let token = body[1..17].try_into().ok()?;
        const STEREO_BYTES: usize = 29 + size_of::<Samples>();
        const MONO_BYTES: usize = 29 + size_of::<Mono>();
        match (body[0], body.len()) {
            (1, 17) => Some(Message::Probe(token)),
            (2, 34) => Some(Message::Ready {
                probe: token,
                session: body[17..33].try_into().ok()?,
                playing: body[33] == 1,
            }),
            (8, 27) => Some(Message::MicRepair {
                session: token,
                first: u64::from_le_bytes(body[17..25].try_into().ok()?),
                missing: u16::from_le_bytes(body[25..27].try_into().ok()?),
            }),
            (4, 17) => Some(Message::MicRequest(token)),
            (5, 33) => Some(Message::MicChallenge {
                session: token,
                challenge: body[17..33].try_into().ok()?,
            }),
            (6, 33) => Some(Message::MicConfirm {
                session: token,
                challenge: body[17..33].try_into().ok()?,
            }),
            (3, STEREO_BYTES) | (7, MONO_BYTES) => {
                let rate = u32::from_le_bytes(body[25..29].try_into().ok()?);
                if !(8000..=384000).contains(&rate) {
                    return None;
                }
                let seq = u64::from_le_bytes(body[17..25].try_into().ok()?);
                let (pcm, _) = body[29..].as_chunks::<2>();
                if body[0] == 7 {
                    let mut samples = Box::new([0; FRAMES]);
                    for (out, &bytes) in samples.iter_mut().zip(pcm) {
                        *out = i16::from_le_bytes(bytes);
                    }
                    return Some(Message::MicAudio {
                        session: token,
                        seq,
                        rate,
                        samples,
                    });
                }
                let mut samples = Box::new([[0; 2]; FRAMES]);
                for (out, &bytes) in samples.iter_mut().flatten().zip(pcm) {
                    *out = i16::from_le_bytes(bytes);
                }
                Some(Message::Audio {
                    session: token,
                    seq,
                    rate,
                    samples,
                })
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_corruption_and_wrong_key() {
        let codec = Codec::new(&[1; 32]);
        let mut packet = codec.seal(&Message::Probe([0; 16]));
        assert!(Codec::new(&[2; 32]).open(&mut packet.clone()).is_none());
        packet[2] ^= 1;
        assert!(codec.open(&mut packet).is_none());
        for n in 0..57 {
            assert!(codec.open(&mut vec![0; n]).is_none());
        }
    }
}
