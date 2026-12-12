//! One discovery request per local subnet, sent only on user request.
//! Replies locate a peer; authentication remains the TCP channel's job.

use crate::i18n::t;
use if_addrs::{IfAddr, Ifv4Addr};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket},
    thread,
    time::{Duration, Instant},
};

const PORT: u16 = 42763;
const FIND: &[u8; 8] = b"FSK1FIND";
const HERE: &[u8; 8] = b"FSK1HERE";
const NONCE_LEN: usize = 16;
const HEADER: usize = FIND.len() + NONCE_LEN;
const NAME_LIMIT: usize = 96;
const REPLY_HEADER: usize = HEADER + 2 + 8; // TCP port and ephemeral listener ID
const MAX_PACKET: usize = REPLY_HEADER + NAME_LIMIT;
const MAX_PEERS: usize = 32;

fn interfaces() -> Vec<Ifv4Addr> {
    let mut local = Vec::new();
    for interface in if_addrs::get_if_addrs().unwrap_or_default() {
        if let IfAddr::V4(addr) = interface.addr {
            if addr.ip.is_private() && !local.iter().any(|a: &Ifv4Addr| a.ip == addr.ip) {
                local.push(addr);
            }
        }
    }
    local
}

pub(super) fn ips() -> Vec<Ipv4Addr> {
    interfaces().into_iter().map(|addr| addr.ip).collect()
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Subnet {
    network: Ipv4Addr,
    broadcast: Ipv4Addr,
}

impl Subnet {
    fn local(addr: &Ifv4Addr) -> Option<Self> {
        // A /31 or host route supports manual addressing, not broadcasts.
        if !(8..=30).contains(&addr.prefixlen) {
            return None;
        }
        let mask = u32::MAX << (32 - addr.prefixlen);
        let network = Ipv4Addr::from(u32::from(addr.ip) & mask);
        let broadcast = Ipv4Addr::from(u32::from(addr.ip) | !mask);
        if !network.is_private() || !broadcast.is_private() {
            return None;
        }
        let subnet = Self { network, broadcast };
        subnet.contains(addr.ip).then_some(subnet)
    }

    fn contains(self, ip: Ipv4Addr) -> bool {
        self.network < ip && ip < self.broadcast
    }
}

fn valid_name(name: &str) -> bool {
    !name.trim().is_empty()
        && name.len() <= NAME_LIMIT
        && !name.chars().any(|c| {
            c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

pub(super) struct Beacon {
    socket: UdpSocket,
    subnets: Vec<Subnet>,
    port: u16,
    name: String,
    id: u64,
}

impl Beacon {
    pub(super) fn new(port: u16, name: &str, bound_ips: &[Ipv4Addr]) -> Option<Self> {
        let subnets: Vec<_> = interfaces()
            .iter()
            .filter(|interface| bound_ips.contains(&interface.ip))
            .filter_map(Subnet::local)
            .collect();
        if port == 0 || subnets.is_empty() {
            return None;
        }
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, PORT)).ok()?;
        socket.set_nonblocking(true).ok()?;
        let name = if valid_name(name) {
            name.trim()
        } else {
            "FileSkiff"
        };
        Some(Self {
            socket,
            subnets,
            port,
            name: name.to_owned(),
            id: getrandom::u64().ok()?,
        })
    }

    pub(super) fn poll(&self) {
        // Bound every poll to keep the receiver responsive to accept/cancel.
        let mut packet = [0u8; MAX_PACKET + 1];
        for _ in 0..8 {
            let Ok((n, SocketAddr::V4(source))) = self.socket.recv_from(&mut packet) else {
                break;
            };
            if n != HEADER
                || !packet.starts_with(FIND)
                || source.port() == 0
                || packet[FIND.len()..HEADER].iter().all(|byte| *byte == 0)
                || !self.subnets.iter().any(|net| net.contains(*source.ip()))
            {
                continue;
            }
            // Preserve the nonce. Never advertise the code or any file data.
            packet[..HERE.len()].copy_from_slice(HERE);
            packet[HEADER..HEADER + 2].copy_from_slice(&self.port.to_be_bytes());
            packet[HEADER + 2..REPLY_HEADER].copy_from_slice(&self.id.to_be_bytes());
            let end = REPLY_HEADER + self.name.len();
            packet[REPLY_HEADER..end].copy_from_slice(self.name.as_bytes());
            let _ = self.socket.send_to(&packet[..end], source);
        }
    }
}

fn parse_reply<'a>(packet: &'a [u8], nonce: &[u8; NONCE_LEN]) -> Option<(u16, u64, &'a str)> {
    if !(REPLY_HEADER + 1..=MAX_PACKET).contains(&packet.len())
        || !packet.starts_with(HERE)
        || &packet[HERE.len()..HEADER] != nonce
    {
        return None;
    }
    let port = u16::from_be_bytes([packet[HEADER], packet[HEADER + 1]]);
    let id = u64::from_be_bytes(packet[HEADER + 2..REPLY_HEADER].try_into().ok()?);
    let name = std::str::from_utf8(&packet[REPLY_HEADER..]).ok()?;
    (port != 0 && valid_name(name)).then_some((port, id, name.trim()))
}

// A receiver can answer on both wired and wireless interfaces. Never infer
// identity from a device name, or use this short-lived ID for authentication.
#[derive(Default)]
struct Replies {
    seen: BTreeSet<SocketAddrV4>,
    devices: Vec<(u64, String, Vec<SocketAddrV4>)>,
}

impl Replies {
    fn record(&mut self, address: SocketAddrV4, id: u64, name: &str) {
        if !self.seen.insert(address) {
            return;
        }
        if let Some((_, _, addresses)) = self
            .devices
            .iter_mut()
            .find(|(key, label, _)| *key == id && label == name)
        {
            addresses.push(address);
        } else {
            self.devices.push((id, name.to_owned(), vec![address]));
        }
    }

    fn into_json(self) -> Value {
        Value::Array(self.devices.into_iter().map(|(_, name, addresses)| {
            json!({"name":name,"address":addresses[0],"addresses":addresses})
        }).collect())
    }
}

pub(super) fn discover() -> Result<Value, String> {
    let mut nonce = [0u8; NONCE_LEN];
    getrandom::fill(&mut nonce).map_err(|_| {
        t(
            "无法生成本次搜索标识。",
            "Could not create a discovery nonce.",
        )
    })?;
    let mut query = [0u8; HEADER];
    query[..FIND.len()].copy_from_slice(FIND);
    query[FIND.len()..].copy_from_slice(&nonce);
    let mut searches = Vec::new();
    for addr in interfaces() {
        let Some(net) = Subnet::local(&addr) else {
            continue;
        };
        if searches.iter().any(|(_, subnet)| net == *subnet) {
            continue;
        }
        let Ok(socket) = UdpSocket::bind((addr.ip, 0)) else {
            continue;
        };
        if socket.set_broadcast(true).is_ok()
            && socket.set_ttl(1).is_ok()
            && socket.set_nonblocking(true).is_ok()
            && socket.send_to(&query, (net.broadcast, PORT)).is_ok()
        {
            searches.push((socket, net));
        }
    }
    if searches.is_empty() {
        return Err(t(
            "此网络无法搜索设备，请手动输入接收地址。",
            "Discovery is unavailable here. Enter the receiver address manually.",
        )
        .into());
    }

    let deadline = Instant::now() + Duration::from_millis(1150);
    let mut peers = Replies::default();
    let mut packet = [0u8; MAX_PACKET + 1];
    'search: while Instant::now() < deadline {
        for (socket, subnet) in &searches {
            for _ in 0..8 {
                let Ok((n, SocketAddr::V4(source))) = socket.recv_from(&mut packet) else {
                    break;
                };
                if source.port() != PORT || !subnet.contains(*source.ip()) {
                    continue;
                }
                if let Some((port, id, name)) = parse_reply(&packet[..n], &nonce) {
                    // Derive the destination IP solely from the reply's source.
                    peers.record(SocketAddrV4::new(*source.ip(), port), id, name);
                    if peers.seen.len() == MAX_PEERS {
                        break 'search;
                    }
                }
            }
        }
        thread::sleep(Duration::from_millis(20));
    }
    Ok(peers.into_json())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restrict_discovery_to_local_unicast_hosts() {
        let addr = Ifv4Addr {
            ip: Ipv4Addr::new(172, 20, 9, 70),
            prefixlen: 26,
            netmask: Ipv4Addr::new(255, 255, 255, 192),
            broadcast: None,
        };
        let net = Subnet::local(&addr).unwrap();
        assert_eq!(net.broadcast, Ipv4Addr::new(172, 20, 9, 127));
        assert!(net.contains(Ipv4Addr::new(172, 20, 9, 126)));
        assert!(!net.contains(net.network));
        assert!(!net.contains(net.broadcast));
        assert!(!net.contains(Ipv4Addr::new(172, 20, 9, 128)));
        for prefixlen in [0, 8, 11, 31, 32] {
            assert!(Subnet::local(&Ifv4Addr { prefixlen, ..addr }).is_none());
        }
    }

    #[test]
    fn multi_interface_receivers_retain_alternate_addresses_but_not_duplicate_rows() {
        let mut peers = Replies::default();
        let first = "192.168.1.21:43000".parse().unwrap();
        let second = "10.0.0.15:43000".parse().unwrap();
        peers.record(first, 1, "PC");
        peers.record(first, 1, "PC");
        peers.record(second, 1, "PC");
        peers.record("10.0.0.17:43700".parse().unwrap(), 2, "PC");
        let list = peers.into_json();
        assert_eq!(list.as_array().unwrap().len(), 2);
        assert_eq!(list[0]["address"], "192.168.1.21:43000");
        assert_eq!(
            list[0]["addresses"],
            json!(["192.168.1.21:43000", "10.0.0.15:43000"])
        );
        assert_eq!(list[1]["address"], "10.0.0.17:43700");
    }

    #[test]
    fn respond_only_to_matching_discovery_requests() {
        // Loopback unicast exercises the actual socket code without broadcasting.
        let address = (Ipv4Addr::LOCALHOST, 0);
        let socket = UdpSocket::bind(address).unwrap();
        socket.set_nonblocking(true).unwrap();
        let beacon = Beacon {
            socket,
            subnets: vec![Subnet {
                network: Ipv4Addr::new(127, 0, 0, 0),
                broadcast: Ipv4Addr::new(127, 0, 0, 255),
            }],
            port: 43127,
            name: "测试电脑".into(),
            id: 209,
        };
        let client = UdpSocket::bind(address).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let endpoint = beacon.socket.local_addr().unwrap();
        let nonce = [8; NONCE_LEN];
        let mut request = [0u8; HEADER];
        request[..FIND.len()].copy_from_slice(FIND);
        client.send_to(&request, endpoint).unwrap();
        request[FIND.len()..].copy_from_slice(&nonce);
        client.send_to(&request[..HEADER - 1], endpoint).unwrap();
        client.send_to(&request, endpoint).unwrap();
        beacon.poll();
        let mut packet = [0u8; MAX_PACKET + 1];
        let (n, from) = client.recv_from(&mut packet).unwrap();
        assert_eq!(from, endpoint);
        assert_eq!(
            parse_reply(&packet[..n], &nonce),
            Some((43127, 209, "测试电脑"))
        );
        assert_eq!(parse_reply(&packet[..n], &[9; NONCE_LEN]), None);
        packet[REPLY_HEADER] = 0;
        assert!(parse_reply(&packet[..n], &nonce).is_none());
    }
}
