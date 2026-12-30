//! The kernel's Bluetooth sockets: which devices are connected, on which channel a headset
//! offers Sony's service, and a connection to it. None of it needs root. All `unsafe` code
//! of the crate is in this file.

use std::fmt;
use std::fs::File;
use std::io::{self, Read, Write};
use std::mem::size_of;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::str::FromStr;
use std::time::Duration;

use crate::session::Link;

/// Sony's control service, protocol version 2 (WH-1000XM5 and later).
const SERVICE: [u8; 16] = [
    0x95, 0x6c, 0x7b, 0x26, 0xd4, 0x9a, 0x4b, 0xa8, 0xb0, 0x3f, 0xb1, 0x7d, 0x39, 0x3c, 0xb6, 0xe2,
];

const CONNECT_WAIT: Duration = Duration::from_secs(8);
const SDP_PSM: u16 = 1;

// linux/include/net/bluetooth/{bluetooth,hci_sock}.h
const BTPROTO_L2CAP: libc::c_int = 0;
const BTPROTO_HCI: libc::c_int = 1;
const BTPROTO_RFCOMM: libc::c_int = 3;
const HCIGETDEVLIST: u32 = 0x8004_48d2;
const HCIGETCONNLIST: u32 = 0x8004_48d4;
const ACL_LINK: u8 = 1;
const BT_CONNECTED: u16 = 1;

/// A Bluetooth address, in the order it is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Address([u8; 6]);

impl Address {
    /// The kernel stores addresses back to front.
    fn reversed(self) -> [u8; 6] {
        let mut bytes = self.0;
        bytes.reverse();
        bytes
    }
}

impl FromStr for Address {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let wrong = || format!("`{text}` isn't a Bluetooth address like 00:11:22:33:44:55");
        let mut bytes = [0; 6];
        let mut parts = text.split(':');
        for byte in &mut bytes {
            let part = parts.next().filter(|p| p.len() == 2).ok_or_else(wrong)?;
            *byte = u8::from_str_radix(part, 16).map_err(|_| wrong())?;
        }
        match parts.next() {
            None => Ok(Self(bytes)),
            Some(_) => Err(wrong()),
        }
    }
}

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [a, b, c, d, e, g] = self.0;
        write!(f, "{a:02X}:{b:02X}:{c:02X}:{d:02X}:{e:02X}:{g:02X}")
    }
}

#[repr(C)]
struct L2capAddress {
    family: libc::sa_family_t,
    psm: u16,
    address: [u8; 6],
    cid: u16,
    address_type: u8,
}

#[repr(C)]
struct RfcommAddress {
    family: libc::sa_family_t,
    address: [u8; 6],
    channel: u8,
}

const AF_BLUETOOTH: libc::sa_family_t = libc::AF_BLUETOOTH as libc::sa_family_t;

fn check(result: libc::c_int) -> io::Result<libc::c_int> {
    if result < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(result)
}

fn socket(kind: libc::c_int, protocol: libc::c_int) -> io::Result<OwnedFd> {
    // SAFETY: no pointers; a successful result is a new descriptor that nothing else owns.
    unsafe {
        let fd = check(libc::socket(
            libc::AF_BLUETOOTH,
            kind | libc::SOCK_CLOEXEC,
            protocol,
        ))?;
        Ok(OwnedFd::from_raw_fd(fd))
    }
}

fn set_wait(socket: &impl AsRawFd, option: libc::c_int, wait: Duration) -> io::Result<()> {
    // Zero would mean "wait forever".
    let wait = wait.max(Duration::from_millis(1));
    let value = libc::timeval {
        tv_sec: wait.as_secs() as libc::time_t,
        tv_usec: wait.subsec_micros() as libc::suseconds_t,
    };
    // SAFETY: `value` outlives the call and the length is its size.
    check(unsafe {
        libc::setsockopt(
            socket.as_raw_fd(),
            libc::SOL_SOCKET,
            option,
            (&raw const value).cast(),
            size_of::<libc::timeval>() as libc::socklen_t,
        )
    })?;
    Ok(())
}

/// Connects with a time limit (Linux applies the send timeout to connecting).
///
/// `A` must be the `repr(C)` address struct of the socket's protocol.
fn connect<A>(socket: OwnedFd, address: &A) -> io::Result<File> {
    set_wait(&socket, libc::SO_SNDTIMEO, CONNECT_WAIT)?;
    set_wait(&socket, libc::SO_RCVTIMEO, CONNECT_WAIT)?;
    // SAFETY: `address` outlives the call and the length is its size.
    check(unsafe {
        libc::connect(
            socket.as_raw_fd(),
            std::ptr::from_ref(address).cast(),
            size_of::<A>() as libc::socklen_t,
        )
    })?;
    Ok(File::from(socket))
}

/// The devices connected over Bluetooth Classic, on any adapter.
pub fn connected_devices() -> io::Result<Vec<Address>> {
    const MAX_ADAPTERS: usize = 16;
    const MAX_LINKS: usize = 32;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Adapter {
        id: u16,
        flags: u32,
    }
    #[repr(C)]
    struct Adapters {
        count: u16,
        list: [Adapter; MAX_ADAPTERS],
    }
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Connection {
        handle: u16,
        address: [u8; 6],
        kind: u8,
        outgoing: u8,
        state: u16,
        mode: u32,
    }
    #[repr(C)]
    struct Connections {
        adapter: u16,
        count: u16,
        list: [Connection; MAX_LINKS],
    }

    let hci = socket(libc::SOCK_RAW, BTPROTO_HCI)?;
    let mut adapters = Adapters {
        count: MAX_ADAPTERS as u16,
        list: [Adapter::default(); MAX_ADAPTERS],
    };
    // SAFETY: the kernel writes at most `count` entries, which is the length of `list`.
    check(unsafe { libc::ioctl(hci.as_raw_fd(), HCIGETDEVLIST as _, &raw mut adapters) })?;

    let mut devices = Vec::new();
    for adapter in adapters.list.iter().take(adapters.count.into()) {
        let mut links = Connections {
            adapter: adapter.id,
            count: MAX_LINKS as u16,
            list: [Connection::default(); MAX_LINKS],
        };
        // SAFETY: as above.
        check(unsafe { libc::ioctl(hci.as_raw_fd(), HCIGETCONNLIST as _, &raw mut links) })?;
        for link in links.list.iter().take(links.count.into()) {
            if link.kind == ACL_LINK && link.state == BT_CONNECTED {
                let mut address = link.address;
                address.reverse();
                devices.push(Address(address));
            }
        }
    }
    Ok(devices)
}

/// Asks the device on which RFCOMM channel it has Sony's service. `None`: it doesn't.
pub fn service_channel(device: Address) -> io::Result<Option<u8>> {
    let address = L2capAddress {
        family: AF_BLUETOOTH,
        psm: SDP_PSM.to_le(),
        address: device.reversed(),
        cid: 0,
        address_type: 0,
    };
    let mut sdp = connect(socket(libc::SOCK_SEQPACKET, BTPROTO_L2CAP)?, &address)?;
    sdp.write_all(&sdp_request())?;
    let mut reply = [0; 1024];
    let n = sdp.read(&mut reply)?;
    Ok(parse_sdp_reply(&reply[..n]))
}

/// "Service search attribute request": the protocol list (attribute 4) of Sony's service.
fn sdp_request() -> Vec<u8> {
    let mut body = vec![0x35, 17, 0x1c]; // a sequence of 17 bytes: one 128-bit UUID
    body.extend(SERVICE);
    body.extend([0x03, 0xff]); // the longest attribute list we take
    body.extend([0x35, 3, 0x09, 0x00, 0x04]); // a sequence with one u16: attribute 4
    body.push(0); // not a continuation
    let mut request = vec![0x06, 0, 1, 0, body.len() as u8];
    request.extend(body);
    request
}

/// The channel is in the protocol list as `19 0003` (RFCOMM) followed by `08 <channel>`.
fn parse_sdp_reply(reply: &[u8]) -> Option<u8> {
    if reply.first() != Some(&0x07) {
        return None;
    }
    let found = reply
        .windows(5)
        .find(|w| w.starts_with(&[0x19, 0x00, 0x03, 0x08]))?;
    (1..=30).contains(&found[4]).then_some(found[4])
}

/// A connection to Sony's service.
pub struct Rfcomm(File);

impl Rfcomm {
    pub fn connect(device: Address, channel: u8) -> io::Result<Self> {
        let address = RfcommAddress {
            family: AF_BLUETOOTH,
            address: device.reversed(),
            channel,
        };
        connect(socket(libc::SOCK_STREAM, BTPROTO_RFCOMM)?, &address).map(Self)
    }
}

impl Link for Rfcomm {
    fn send(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.0.write_all(bytes)
    }

    fn receive(&mut self, buffer: &mut [u8], timeout: Duration) -> io::Result<usize> {
        set_wait(&self.0, libc::SO_RCVTIMEO, timeout)?;
        self.0.read(buffer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        let address: Address = "00:11:22:aA:Bb:cc".parse().unwrap();
        assert_eq!(address.to_string(), "00:11:22:AA:BB:CC");
        assert_eq!(address.reversed(), [0xcc, 0xbb, 0xaa, 0x22, 0x11, 0]);
        for wrong in [
            "",
            "00:11:22:33:44",
            "00:11:22:33:44:55:66",
            "0:11:22:33:44:555",
            "xx:11:22:33:44:55",
        ] {
            assert!(wrong.parse::<Address>().is_err(), "{wrong}");
        }
    }

    #[test]
    fn address_structs_have_the_kernels_layout() {
        assert_eq!(size_of::<RfcommAddress>(), 10);
        assert_eq!(size_of::<L2capAddress>(), 14);
    }

    #[test]
    fn finds_the_channel_in_an_sdp_reply() {
        let with = [
            0x07, 0, 1, 0, 0x16, 0, 0x13, 0x35, 0x11, 0x35, 0x0f, 0x09, 0, 4, 0x35, 0x0a, 0x35, 3,
            0x19, 1, 0, 0x35, 5, 0x19, 0, 3, 0x08, 9, 0,
        ];
        assert_eq!(parse_sdp_reply(&with), Some(9));
        let without = [0x07, 0, 1, 0, 5, 0, 2, 0x35, 0, 0];
        assert_eq!(parse_sdp_reply(&without), None);
        assert_eq!(parse_sdp_reply(&[0x01, 0, 1, 0, 2, 0, 3]), None);
        assert_eq!(parse_sdp_reply(&[]), None);
    }
}
