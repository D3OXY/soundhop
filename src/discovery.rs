// A name is a hint for the picker. Only the pairing proof authenticates a PC.
// Pad requests so a discovery reply is never larger than the request.
use crate::pairing::Invitation;
#[cfg(any(target_os = "macos", test))]
use std::{
    net::{Ipv4Addr, SocketAddr, UdpSocket},
    time::{Duration, Instant},
};

const QUERY: &[u8; 5] = b"SHP1?";
const FOUND: &[u8; 5] = b"SHP1!";
const HEADER: usize = 5 + 16;
const SIZE: usize = HEADER + 15;

fn valid_name(name: &[u8]) -> bool {
    (1..=15).contains(&name.len())
        && name
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(b))
}

pub fn computer_name() -> String {
    std::env::var("COMPUTERNAME")
        .ok()
        .filter(|name| valid_name(name.as_bytes()))
        .unwrap_or_else(|| "Windows-PC".into())
}

impl Invitation {
    pub fn discovery_reply(&self, packet: &[u8], name: &str) -> Option<Vec<u8>> {
        if self.paired()
            || self.remaining().is_zero()
            || packet.len() != SIZE
            || !packet.starts_with(QUERY)
            || !valid_name(name.as_bytes())
        {
            return None;
        }
        Some([FOUND.as_slice(), &packet[5..HEADER], name.as_bytes()].concat())
    }
}

#[cfg(any(target_os = "macos", test))]
#[repr(C)]
#[derive(Clone, Copy)]
struct NearbyPC {
    ip: u32,
    name: [u8; 16],
}

#[cfg(any(target_os = "macos", test))]
fn discover(destination: SocketAddr, output: &mut [NearbyPC]) -> std::io::Result<usize> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
    socket.set_broadcast(true)?;
    let mut query = [0; SIZE];
    query[..5].copy_from_slice(QUERY);
    query[5..HEADER].copy_from_slice(&crate::wire::random::<16>());
    socket.send_to(&query, destination)?;
    let deadline = Instant::now() + Duration::from_millis(400);
    let mut bytes = [0; SIZE + 1];
    let mut count = 0;
    while count < output.len() {
        let timeout = deadline.saturating_duration_since(Instant::now());
        if timeout.is_zero() {
            break;
        }
        socket.set_read_timeout(Some(timeout))?;
        let Ok((n, SocketAddr::V4(peer))) = socket.recv_from(&mut bytes) else {
            break;
        };
        let ip = u32::from(*peer.ip());
        if peer.port() != destination.port()
            || n <= HEADER
            || n > SIZE
            || !bytes.starts_with(FOUND)
            || bytes[5..HEADER] != query[5..HEADER]
            || !valid_name(&bytes[HEADER..n])
            || output[..count].iter().any(|pc| pc.ip == ip)
        {
            continue;
        }
        let mut name = [0; 16];
        name[..n - HEADER].copy_from_slice(&bytes[HEADER..n]);
        output[count] = NearbyPC { ip, name };
        count += 1;
    }
    Ok(count)
}

#[cfg(target_os = "macos")]
#[unsafe(no_mangle)]
unsafe extern "C" fn sh_discover(pcs: *mut NearbyPC, capacity: usize) -> usize {
    let output = unsafe { std::slice::from_raw_parts_mut(pcs, capacity) };
    discover((Ipv4Addr::BROADCAST, crate::PORT).into(), output).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovery_rejects_stale_replies_and_deduplicates_devices() {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let addr = socket.local_addr().unwrap();
        let pc = std::thread::spawn(move || {
            let mut query = [0; SIZE];
            let (n, peer) = socket.recv_from(&mut query).unwrap();
            let invite = Invitation::generate();
            let reply = invite.discovery_reply(&query[..n], "Studio-PC").unwrap();
            query[5] ^= 1;
            let stale = invite.discovery_reply(&query[..n], "Other-PC").unwrap();
            for packet in [&stale, &reply, &reply] {
                socket.send_to(packet, peer).unwrap();
            }
        });
        let mut output = [NearbyPC {
            ip: 0,
            name: [0; 16],
        }; 4];
        assert_eq!(discover(addr, &mut output).unwrap(), 1);
        pc.join().unwrap();
        assert_eq!(output[0].ip, u32::from(Ipv4Addr::LOCALHOST));
        assert_eq!(&output[0].name[..10], b"Studio-PC\0");
    }
}
