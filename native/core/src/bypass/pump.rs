//! QEMU's network card on the wire: frames between its `dgram` netdev (UDP on 127.0.0.1) and a physical card opened with
//! Npcap. Wi-Fi access points and Hyper-V's switches drop frames from a MAC they do not know, so the VM's frames leave
//! with the card's own MAC, and what comes back to that MAC is the VM's when it is for the VM's address (as Hyper-V
//! does it on Wi-Fi). Windows ignores those: the address is not its own. IPv4 and ARP only: an answer over IPv6 could not
//! be told apart before the VM's address is known, and the VM must not think it has IPv6.

use super::npcap::Card;
use std::net::{Ipv4Addr, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};

pub type Mac = [u8; 6];

/// "02-00-5E-10-20-30" (or with ':')
pub fn parse_mac(s: &str) -> Option<Mac> {
    let mut out = [0; 6];
    let mut parts = s.trim().split(['-', ':']);
    for b in &mut out {
        *b = u8::from_str_radix(parts.next().filter(|p| p.len() == 2)?, 16).ok()?;
    }
    parts.next().is_none().then_some(out)
}

const IPV4: [u8; 2] = [8, 0];
const ARP: [u8; 2] = [8, 6];

fn ip_at(f: &[u8], at: usize) -> Ipv4Addr {
    Ipv4Addr::new(f[at], f[at + 1], f[at + 2], f[at + 3])
}

/// the VM's link to the host (`qemu.rs`), never an address on the wire
fn on_the_host(ip: Ipv4Addr) -> bool {
    ip.octets()[..3] == [192, 0, 2]
}

/// A frame of the VM made ready for the wire, and the VM's address when it tells it; None = not to be sent.
fn to_wire(f: &mut [u8], card: Mac) -> Option<Option<Ipv4Addr>> {
    if f.len() < 34 {
        return None;
    }
    let from = match [f[12], f[13]] {
        IPV4 => ip_at(f, 26),
        ARP if f.len() >= 42 => {
            f[22..28].copy_from_slice(&card);
            ip_at(f, 28)
        }
        _ => return None,
    };
    f[6..12].copy_from_slice(&card);
    if on_the_host(from) { None } else { Some((!from.is_unspecified()).then_some(from)) }
}

/// A frame from the wire made the VM's; false = not for the VM.
fn to_vm(f: &mut [u8], card: Mac, vm: Mac, address: Ipv4Addr) -> bool {
    if f.len() < 34 || f[6..12] == card {
        return false;
    }
    let kind = [f[12], f[13]];
    if kind != IPV4 && (kind != ARP || f.len() < 42) {
        return false;
    }
    if f[0] & 1 == 1 {
        // (broadcasts and multicasts are everybody's)
        return true;
    }
    let to = ip_at(f, if kind == ARP { 38 } else { 30 });
    if f[..6] != card || address.is_unspecified() || to != address {
        return false;
    }
    f[..6].copy_from_slice(&vm);
    if kind == ARP {
        f[32..38].copy_from_slice(&vm);
    }
    true
}

/// At most so much a second: what is over it is dropped, and TCP slows down.
struct Bucket {
    left: f64,
    at: Instant,
}

impl Bucket {
    fn new() -> Bucket {
        Bucket { left: 0.0, at: Instant::now() }
    }

    fn allows(&mut self, bytes: usize, mbps: u32, now: Instant) -> bool {
        if mbps == 0 {
            return true;
        }
        let rate = mbps as f64 * 125_000.0;
        // (a tenth of a second at once, and never less than one large read)
        let most = (rate / 10.0).max(128.0 * 1024.0);
        self.left = (self.left + now.duration_since(self.at).as_secs_f64() * rate).min(most);
        self.at = now;
        if self.left < bytes as f64 {
            return false;
        }
        self.left -= bytes as f64;
        true
    }
}

/// Runs until dropped.
pub struct Pump {
    stop: Arc<AtomicBool>,
    mbps: Arc<AtomicU32>,
    /// where QEMU sends its frames
    pub port: u16,
}

impl Pump {
    /// `guid`, `card`: the adapter and its MAC; `qemu`: the UDP port QEMU gets its frames on.
    pub fn start(guid: &str, card: Mac, vm: Mac, qemu: u16, mbps: u32) -> Result<Pump, String> {
        // (opened here, so that a card that cannot be is told at once)
        let (rx, tx) = (Card::open(guid)?, Card::open(guid)?);
        let sock = UdpSocket::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
        sock.connect(("127.0.0.1", qemu)).map_err(|e| e.to_string())?;
        let port = sock.local_addr().map_err(|e| e.to_string())?.port();
        sock.set_read_timeout(Some(Duration::from_millis(200))).map_err(|e| e.to_string())?;
        let out = sock.try_clone().map_err(|e| e.to_string())?;
        let stop = Arc::new(AtomicBool::new(false));
        let limit = Arc::new(AtomicU32::new(mbps));
        let address = Arc::new(AtomicU32::new(0));

        let (st, li, ad, g) = (stop.clone(), limit.clone(), address.clone(), guid.to_string());
        std::thread::spawn(move || {
            let (mut tx, mut buf, mut bucket) = (Some(tx), vec![0u8; 65536], Bucket::new());
            while !st.load(Ordering::Relaxed) {
                // (nothing sent for a while, or QEMU does not listen yet)
                let Ok(n) = sock.recv(&mut buf) else { continue };
                let Some(from) = to_wire(&mut buf[..n], card) else { continue };
                if let Some(ip) = from {
                    ad.store(ip.into(), Ordering::Relaxed);
                }
                // (the shortest an Ethernet frame may be)
                let n = if n < 60 {
                    buf[n..60].fill(0);
                    60
                } else {
                    n
                };
                if !bucket.allows(n, li.load(Ordering::Relaxed), Instant::now()) {
                    continue;
                }
                if tx.as_mut().is_none_or(|c| c.write(&buf[..n]).is_err()) {
                    drop(tx.take());
                    tx = reopen(&g, &st);
                }
            }
        });

        let (st, li, g) = (stop.clone(), limit.clone(), guid.to_string());
        std::thread::spawn(move || {
            let (mut rx, mut buf, mut bucket) = (Some(rx), vec![], Bucket::new());
            while !st.load(Ordering::Relaxed) {
                let read = rx.as_mut().map_or(Err(String::new()), |c| c.read(&mut buf));
                match read {
                    Ok(0) => {}
                    Ok(n) => {
                        let ip = Ipv4Addr::from(address.load(Ordering::Relaxed));
                        if to_vm(&mut buf, card, vm, ip) && bucket.allows(n, li.load(Ordering::Relaxed), Instant::now())
                        {
                            let _ = out.send(&buf);
                        }
                    }
                    Err(_) => {
                        drop(rx.take());
                        rx = reopen(&g, &st);
                    }
                }
            }
        });
        Ok(Pump { stop, mbps: limit, port })
    }

    pub fn limit(&self, mbps: u32) {
        self.mbps.store(mbps, Ordering::Relaxed);
    }

    pub fn limited(&self) -> u32 {
        self.mbps.load(Ordering::Relaxed)
    }
}

/// The card went away (sleep, a driver restarting, unplugged): tried again every second.
fn reopen(guid: &str, stop: &AtomicBool) -> Option<Card> {
    while !stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_secs(1));
        if let Ok(c) = Card::open(guid) {
            return Some(c);
        }
    }
    None
}

impl Drop for Pump {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CARD: Mac = [0x02, 0x00, 0x5e, 1, 2, 3];
    const VM: Mac = [2, 0x52, 0x44, 1, 2, 3];
    const ROUTER: Mac = [0, 1, 2, 3, 4, 5];
    const IP: Ipv4Addr = Ipv4Addr::new(192, 168, 0, 50);

    fn ipv4(to: Mac, from: Mac, src: Ipv4Addr, dst: Ipv4Addr) -> Vec<u8> {
        let mut f = [&to[..], &from, &IPV4].concat();
        f.resize(60, 0);
        f[26..30].copy_from_slice(&src.octets());
        f[30..34].copy_from_slice(&dst.octets());
        f
    }

    fn arp(to: Mac, from: Mac, sender: Ipv4Addr, target: (Mac, Ipv4Addr)) -> Vec<u8> {
        let mut f = [&to[..], &from, &ARP, &[0, 1, 8, 0, 6, 4, 0, 1], &from, &sender.octets()].concat();
        f.extend_from_slice(&target.0);
        f.extend_from_slice(&target.1.octets());
        f.resize(60, 0);
        f
    }

    #[test]
    fn macs() {
        assert_eq!(parse_mac("02-00-5E-01-02-03"), Some(CARD));
        assert_eq!(parse_mac("02:00:5e:01:02:03"), Some(CARD));
        for bad in ["", "02-00-5E-01-02", "02-00-5E-01-02-03-04", "xx-00-5E-01-02-03"] {
            assert_eq!(parse_mac(bad), None);
        }
    }

    #[test]
    fn the_vm_leaves_with_the_cards_mac() {
        let gw = Ipv4Addr::new(192, 168, 0, 1);
        let mut f = ipv4(ROUTER, VM, IP, gw);
        assert_eq!(to_wire(&mut f, CARD), Some(Some(IP)));
        assert_eq!(f, ipv4(ROUTER, CARD, IP, gw));
        let mut f = arp([255; 6], VM, IP, ([0; 6], gw));
        assert_eq!(to_wire(&mut f, CARD), Some(Some(IP)));
        assert_eq!(f, arp([255; 6], CARD, IP, ([0; 6], gw)));
        // DHCP before it has an address: sent, no address learned
        let mut f = ipv4([255; 6], VM, Ipv4Addr::UNSPECIFIED, Ipv4Addr::BROADCAST);
        assert_eq!(to_wire(&mut f, CARD), Some(None));
        // IPv6, the link to the host and scraps stay
        let mut v6 = ipv4(ROUTER, VM, IP, gw);
        v6[12..14].copy_from_slice(&[0x86, 0xdd]);
        assert_eq!(to_wire(&mut v6, CARD), None);
        assert_eq!(to_wire(&mut ipv4(ROUTER, VM, Ipv4Addr::new(192, 0, 2, 15), gw), CARD), None);
        assert_eq!(to_wire(&mut [0; 20], CARD), None);
    }

    #[test]
    fn only_what_is_for_the_vm_reaches_it() {
        let gw = Ipv4Addr::new(192, 168, 0, 1);
        let mut f = ipv4(CARD, ROUTER, gw, IP);
        assert!(to_vm(&mut f, CARD, VM, IP));
        assert_eq!(f, ipv4(VM, ROUTER, gw, IP));
        let mut f = arp(CARD, ROUTER, gw, (CARD, IP));
        assert!(to_vm(&mut f, CARD, VM, IP));
        assert_eq!(f, arp(VM, ROUTER, gw, (VM, IP)));
        // a broadcast as it is, Windows' own traffic and what the card sent not at all
        assert!(to_vm(&mut arp([255; 6], ROUTER, gw, ([0; 6], IP)), CARD, VM, IP));
        assert!(!to_vm(&mut ipv4(CARD, ROUTER, gw, Ipv4Addr::new(192, 168, 0, 9)), CARD, VM, IP));
        assert!(!to_vm(&mut ipv4(CARD, ROUTER, gw, Ipv4Addr::UNSPECIFIED), CARD, VM, Ipv4Addr::UNSPECIFIED));
        assert!(!to_vm(&mut ipv4([255; 6], CARD, IP, gw), CARD, VM, IP));
        assert!(!to_vm(&mut ipv4(ROUTER, [9; 6], gw, IP), CARD, VM, IP));
    }

    #[test]
    fn a_limit_holds_over_time() {
        let t = Instant::now();
        let mut b = Bucket { left: 0.0, at: t };
        assert!(b.allows(1 << 20, 0, t) && !b.allows(1500, 10, t));
        // ten seconds at 10 Mbps, asked for ten times that
        let sent: usize =
            (0..100_000u64).filter(|i| b.allows(1250, 10, t + Duration::from_micros(i * 100))).map(|_| 1250).sum();
        assert!((12_000_000..12_700_000).contains(&sent), "{sent}");
    }
}
