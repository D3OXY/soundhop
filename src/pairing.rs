// Pair on the same UDP port as audio. The temporary code never goes on the
// wire. Each side proves knowledge of the SPAKE2 secret before saving a key.
#[cfg(target_os = "macos")]
use crate::wire::PORT;
use hkdf::Hkdf;
use sha2::Sha256;
use spake2::{Ed25519Group, Identity, Password, Spake2};
#[cfg(any(target_os = "macos", test))]
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::time::{Duration, Instant};
use subtle::ConstantTimeEq;

pub type Key = [u8; 32];
const MAC: &[u8] = b"Soundhop/1/Mac";
const PC: &[u8] = b"Soundhop/1/Windows";
const HELLO: &[u8] = b"SHP1A";
const REPLY: &[u8] = b"SHP1B";
const CONFIRM: &[u8] = b"SHP1C";
const SAVED: &[u8] = b"SHP1D";
const LIMIT: usize = 5;
const LIFETIME: Duration = Duration::from_secs(120);

struct Secrets {
    audio: Key,
    mac: Key,
    pc: Key,
    saved: Key,
}

fn finish(state: Spake2<Ed25519Group>, peer: &[u8]) -> Option<Secrets> {
    let secret = state.finish(peer).ok()?;
    let kdf = Hkdf::<Sha256>::new(Some(b"Soundhop/pair/v1"), &secret);
    let derive = |label: &[u8]| {
        let mut key = [0; 32];
        kdf.expand(label, &mut key).expect("32-byte HKDF output");
        key
    };
    Some(Secrets {
        audio: derive(b"audio"),
        mac: derive(b"mac proof"),
        pc: derive(b"pc proof"),
        saved: derive(b"saved"),
    })
}

struct Attempt {
    hello: Vec<u8>,
    response: Vec<u8>,
    secrets: Secrets,
}

pub struct Invitation {
    code: String,
    expires: Instant,
    attempts: Vec<Attempt>,
    // Keep only the confirmation receipt to handle lost UDP acknowledgements.
    receipt: Option<(Key, Key)>,
}

impl Invitation {
    pub fn generate() -> Self {
        let value = loop {
            let n = getrandom::u32().expect("system RNG");
            if n < 4_200_000_000 {
                break n % 100_000_000;
            }
        };
        Self {
            code: format!("{value:08}"),
            expires: Instant::now() + LIFETIME,
            attempts: Vec::new(),
            receipt: None,
        }
    }

    pub fn code(&self) -> &str {
        &self.code
    }
    pub fn remaining(&self) -> Duration {
        self.expires.saturating_duration_since(Instant::now())
    }
    pub fn paired(&self) -> bool {
        self.receipt.is_some()
    }

    pub fn respond(&mut self, packet: &[u8], save: impl FnOnce(&Key) -> bool) -> Option<Vec<u8>> {
        if self.remaining().is_zero() {
            return None;
        }
        if let Some(proof) = packet.strip_prefix(CONFIRM) {
            if let Some((expected, ack)) = &self.receipt {
                return bool::from(expected.ct_eq(proof)).then(|| [SAVED, ack].concat());
            }
            let keys = &self
                .attempts
                .iter()
                .find(|a| bool::from(a.secrets.mac.ct_eq(proof)))?
                .secrets;
            if !save(&keys.audio) {
                return None;
            }
            let reply = [SAVED, &keys.saved].concat();
            self.receipt = Some((keys.mac, keys.saved));
            self.attempts.clear();
            self.code.clear();
            self.expires = Instant::now() + Duration::from_secs(10);
            return Some(reply);
        }
        let hello = packet.strip_prefix(HELLO)?;
        if self.paired() || hello.len() != 33 {
            return None;
        }
        if let Some(old) = self.attempts.iter().find(|a| a.hello == hello) {
            return Some(old.response.clone());
        }
        if self.attempts.len() >= LIMIT {
            return None;
        }
        let (state, out) = Spake2::<Ed25519Group>::start_b(
            &Password::new(self.code.as_bytes()),
            &Identity::new(MAC),
            &Identity::new(PC),
        );
        let secrets = finish(state, hello)?;
        let response = [REPLY, &out, &secrets.pc].concat();
        self.attempts.push(Attempt {
            hello: hello.to_vec(),
            response: response.clone(),
            secrets,
        });
        Some(response)
    }
}

#[derive(Debug, PartialEq)]
pub enum Failure {
    Network = 1,
    NoReceiver = 2,
    WrongCode = 3,
    NotSaved = 4,
}

#[cfg(any(target_os = "macos", test))]
fn exchange(
    socket: &UdpSocket,
    destination: SocketAddr,
    fallback: Option<SocketAddr>,
    packet: &[u8],
    prefix: &[u8],
    length: usize,
) -> Option<(Vec<u8>, SocketAddr)> {
    let mut bytes = [0; 128];
    for attempt in 0..10 {
        let _ = socket.send_to(packet, destination);
        // Give the selected PC a head start on LANs with multiple invitations.
        // Reuse the same hello so both paths consume just one attempt on the PC.
        let lan = fallback.filter(|_| attempt >= 2);
        if let Some(addr) = lan {
            let _ = socket.send_to(packet, addr);
        }
        let end = Instant::now() + Duration::from_millis(350);
        while Instant::now() < end {
            let Ok((n, peer)) = socket.recv_from(&mut bytes) else {
                break;
            };
            if n == length + prefix.len()
                && bytes[..n].starts_with(prefix)
                && [Some(destination), lan].into_iter().flatten().any(|addr| {
                    peer == addr || (addr.ip() == Ipv4Addr::BROADCAST && peer.port() == addr.port())
                })
            {
                return Some((bytes[prefix.len()..n].to_vec(), peer));
            }
        }
    }
    None
}

#[cfg(any(target_os = "macos", test))]
fn pair(
    code: &[u8],
    destination: SocketAddr,
    fallback: Option<SocketAddr>,
) -> Result<Key, Failure> {
    if code.len() != 8 || !code.iter().all(u8::is_ascii_digit) {
        return Err(Failure::WrongCode);
    }
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).map_err(|_| Failure::Network)?;
    socket.set_broadcast(true).map_err(|_| Failure::Network)?;
    socket
        .set_read_timeout(Some(Duration::from_millis(350)))
        .map_err(|_| Failure::Network)?;
    let (state, out) = Spake2::<Ed25519Group>::start_a(
        &Password::new(code),
        &Identity::new(MAC),
        &Identity::new(PC),
    );
    let (response, peer) = exchange(
        &socket,
        destination,
        fallback,
        &[HELLO, &out].concat(),
        REPLY,
        65,
    )
    .ok_or(Failure::NoReceiver)?;
    let keys = finish(state, &response[..33]).ok_or(Failure::WrongCode)?;
    if !bool::from(keys.pc.ct_eq(&response[33..])) {
        return Err(Failure::WrongCode);
    }
    let (ack, _) = exchange(
        &socket,
        peer,
        None,
        &[CONFIRM, &keys.mac].concat(),
        SAVED,
        32,
    )
    .ok_or(Failure::NotSaved)?;
    if !bool::from(keys.saved.ct_eq(&ack)) {
        return Err(Failure::NotSaved);
    }
    Ok(keys.audio)
}

#[cfg(target_os = "macos")]
#[unsafe(no_mangle)]
unsafe extern "C" fn sh_pair(code: *const [u8; 8], ip: u32, selected: bool, key: *mut Key) -> i32 {
    let lan = (Ipv4Addr::BROADCAST, PORT).into();
    let destination = if ip == 0 {
        lan
    } else {
        (Ipv4Addr::from(ip), PORT).into()
    };
    let fallback = (ip != 0 && !selected).then_some(lan);
    match pair(unsafe { &*code }, destination, fallback) {
        Ok(new_key) => {
            unsafe {
                *key = new_key;
            }
            0
        }
        Err(e) => e as i32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn loopback_pair(direct: Option<SocketAddr>, drop_receipt: bool) {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let dest = socket.local_addr().unwrap();
        let mut invite = Invitation::generate();
        let code = invite.code.clone();
        let worker = std::thread::spawn(move || {
            let mut saved = None;
            let mut dropped = false;
            loop {
                let mut data = [0; 128];
                let (n, addr) = socket.recv_from(&mut data).unwrap();
                let response = invite
                    .respond(&data[..n], |key| {
                        assert!(saved.replace(*key).is_none());
                        true
                    })
                    .unwrap();
                if invite.paired() && drop_receipt && !dropped {
                    dropped = true;
                    continue;
                }
                socket.send_to(&response, addr).unwrap();
                if invite.paired() {
                    return saved.unwrap();
                }
            }
        });
        let mac = pair(
            code.as_bytes(),
            direct.unwrap_or(dest),
            direct.map(|_| dest),
        )
        .unwrap();
        assert_eq!(worker.join().unwrap(), mac);
    }

    #[test]
    fn paired_after_dropped_receipt_without_writing_twice() {
        loopback_pair(None, true);
    }

    #[test]
    fn offline_address_falls_back_to_lan_and_only_confirms_with_responder() {
        let silent = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        loopback_pair(Some(silent.local_addr().unwrap()), false);
        silent.set_nonblocking(true).unwrap();
        let mut data = [0; 128];
        let mut count = 0;
        while let Ok((n, _)) = silent.recv_from(&mut data) {
            assert!(data[..n].starts_with(HELLO));
            count += 1;
        }
        assert!(count > 0);
    }

    #[test]
    fn wrong_code_cannot_confirm_a_pairing() {
        let mut invite = Invitation::generate();
        let mut wrong = invite.code.as_bytes().to_vec();
        wrong[0] = if wrong[0] == b'0' { b'1' } else { b'0' };
        let (mac, hello) = Spake2::<Ed25519Group>::start_a(
            &Password::new(&wrong),
            &Identity::new(MAC),
            &Identity::new(PC),
        );
        let reply = invite
            .respond(&[HELLO, &hello].concat(), |_| panic!())
            .unwrap();
        let reply = reply.strip_prefix(REPLY).unwrap();
        let keys = finish(mac, &reply[..33]).unwrap();
        assert_ne!(keys.pc, reply[33..]);
        assert!(
            invite
                .respond(&[CONFIRM, &keys.mac].concat(), |_| panic!())
                .is_none()
        );
        assert!(!invite.paired());
    }

    #[test]
    fn invalid_confirmation_expiry_and_retry_limit_preserve_existing_pair() {
        let mut invite = Invitation::generate();
        for i in 0..=LIMIT {
            let (_, out) = Spake2::<Ed25519Group>::start_a(
                &Password::new(b"12345678"),
                &Identity::new(MAC),
                &Identity::new(PC),
            );
            let hello = [HELLO, &out].concat();
            let response = invite.respond(&hello, |_| panic!());
            assert_eq!(response.is_some(), i < LIMIT);
            assert_eq!(response, invite.respond(&hello, |_| panic!()));
        }
        assert!(
            invite
                .respond(&[CONFIRM, &[0; 32]].concat(), |_| panic!())
                .is_none()
        );
        invite.expires = Instant::now();
        assert!(
            invite
                .respond(&[HELLO, &invite.attempts[0].hello].concat(), |_| panic!())
                .is_none()
        );
    }
}
