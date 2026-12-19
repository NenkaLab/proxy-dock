//! The app lock's trusted network (Settings > App lock and security > Add a way > On a trusted network): the
//! settings open by themselves while this PC is on a network that matches every condition given, so the proxies
//! start at sign-in in an office without anyone typing. Only the data opens: the window and the panel stay locked.
//!
//! The conditions: the gateway's MAC address, an IP range this PC's address is in, the Wi-Fi name and the DNS
//! suffix the network hands out. Each can be faked by someone on that network (a MAC or a Wi-Fi name is not a
//! secret), so this is for convenience, the same as "This OS account": the key itself is kept by the OS account.

use serde::{Deserialize, Serialize};
use std::net::Ipv4Addr;

/// What the networks this PC is on look like now
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Facts {
    /// this PC's IPv4 addresses
    pub ips: Vec<Ipv4Addr>,
    /// (gateway address, its MAC as aa:bb:cc:dd:ee:ff; "" = not known)
    pub gateways: Vec<(String, String)>,
    pub ssids: Vec<String>,
    /// the DNS suffixes (search domains), lowercase
    pub suffixes: Vec<String>,
}

/// The conditions a trusted network slot opens on: every one that is not empty must hold
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rules {
    pub gateway_mac: String,
    /// "10.1.0.0/16" or one address
    pub ip_range: String,
    pub ssid: String,
    pub dns_suffix: String,
}

/// a MAC address as aa:bb:cc:dd:ee:ff (from "AA-BB-CC-DD-EE-FF", "0:a:c8:ff:da:90", ...); None when it is not one
pub fn mac(text: &str) -> Option<String> {
    let parts: Vec<&str> = text.trim().split([':', '-']).collect();
    if parts.len() != 6 {
        return None;
    }
    let bytes: Option<Vec<u8>> =
        parts.iter().map(|p| u8::from_str_radix(p, 16).ok().filter(|_| p.len() <= 2)).collect();
    let bytes = bytes?;
    if bytes.iter().all(|b| *b == 0) {
        return None;
    }
    Some(bytes.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(":"))
}

/// (network, prefix length) of "10.1.0.0/16" or "10.1.2.3" (/32)
fn range(text: &str) -> Option<(u32, u32)> {
    let (ip, len) = match text.trim().split_once('/') {
        Some((ip, len)) => (ip, len.trim().parse::<u32>().ok().filter(|l| *l <= 32)?),
        None => (text.trim(), 32),
    };
    let ip = u32::from(ip.trim().parse::<Ipv4Addr>().ok()?);
    let mask = if len == 0 { 0 } else { u32::MAX << (32 - len) };
    Some((ip & mask, len))
}

fn in_range(ip: Ipv4Addr, (net, len): (u32, u32)) -> bool {
    let mask = if len == 0 { 0 } else { u32::MAX << (32 - len) };
    u32::from(ip) & mask == net
}

impl Rules {
    /// the same conditions written the one way they are compared (or the first one that is wrong)
    pub fn clean(&self) -> Result<Rules, &'static str> {
        let mut r = Rules {
            gateway_mac: String::new(),
            ip_range: String::new(),
            ssid: self.ssid.trim().to_string(),
            dns_suffix: self.dns_suffix.trim().trim_matches('.').to_lowercase(),
        };
        if !self.gateway_mac.trim().is_empty() {
            r.gateway_mac = mac(&self.gateway_mac).ok_or("net_mac")?;
        }
        if !self.ip_range.trim().is_empty() {
            let (net, len) = range(&self.ip_range).ok_or("net_range")?;
            r.ip_range = format!("{}/{len}", Ipv4Addr::from(net));
        }
        if r.is_empty() {
            return Err("net_empty");
        }
        Ok(r)
    }

    pub fn is_empty(&self) -> bool {
        self.gateway_mac.is_empty() && self.ip_range.is_empty() && self.ssid.is_empty() && self.dns_suffix.is_empty()
    }

    /// whether the networks now meet every condition (an empty set of conditions never does)
    pub fn matches(&self, f: &Facts) -> bool {
        if self.is_empty() {
            return false;
        }
        let mac_ok = self.gateway_mac.is_empty() || f.gateways.iter().any(|(_, m)| *m == self.gateway_mac);
        let ip_ok =
            self.ip_range.is_empty() || range(&self.ip_range).is_some_and(|r| f.ips.iter().any(|ip| in_range(*ip, r)));
        let ssid_ok = self.ssid.is_empty() || f.ssids.contains(&self.ssid);
        let dns_ok = self.dns_suffix.is_empty() || f.suffixes.contains(&self.dns_suffix);
        mac_ok && ip_ok && ssid_ok && dns_ok
    }

    /// conditions for the network this PC is on now, to start from: the main gateway's MAC, the /24 of the main
    /// address, the Wi-Fi name and the DNS suffix (whatever is known)
    pub fn suggest(f: &Facts) -> Rules {
        Rules {
            gateway_mac: f.gateways.iter().map(|(_, m)| m.clone()).find(|m| !m.is_empty()).unwrap_or_default(),
            ip_range: f
                .ips
                .first()
                .map(|ip| format!("{}/24", Ipv4Addr::from(u32::from(*ip) & 0xffff_ff00)))
                .unwrap_or_default(),
            ssid: f.ssids.first().cloned().unwrap_or_default(),
            dns_suffix: f.suffixes.first().cloned().unwrap_or_default(),
        }
    }

    /// "gateway aa:bb:.. · 10.1.0.0/16 · Wi-Fi Office · corp.example" for the list of ways
    pub fn label(&self) -> String {
        let mut parts = vec![];
        if !self.gateway_mac.is_empty() {
            parts.push(self.gateway_mac.clone());
        }
        if !self.ip_range.is_empty() {
            parts.push(self.ip_range.clone());
        }
        if !self.ssid.is_empty() {
            parts.push(self.ssid.clone());
        }
        if !self.dns_suffix.is_empty() {
            parts.push(self.dns_suffix.clone());
        }
        parts.join(" · ")
    }
}

/// The networks now (runs system tools and asks for the gateway's MAC: call it off the UI and controller thread)
pub fn current() -> Facts {
    let state = crate::netwatch::current();
    let mut f = Facts::default();
    for l in &state.links {
        if let Ok(ip) = l.ip.parse::<Ipv4Addr>()
            && !f.ips.contains(&ip)
        {
            f.ips.push(ip);
        }
        if !l.ssid.is_empty() && !f.ssids.contains(&l.ssid) {
            f.ssids.push(l.ssid.clone());
        }
        if !l.gateway.is_empty() && !f.gateways.iter().any(|(g, _)| *g == l.gateway) {
            let m = l.gateway.parse::<Ipv4Addr>().ok().and_then(imp::gateway_mac).unwrap_or_default();
            f.gateways.push((l.gateway.clone(), m));
        }
    }
    for s in imp::dns_suffixes() {
        let s = s.trim().trim_matches('.').to_lowercase();
        if !s.is_empty() && !f.suffixes.contains(&s) {
            f.suffixes.push(s);
        }
    }
    f
}

/// the search domains of a resolv.conf
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn resolv_suffixes(text: &str) -> Vec<String> {
    let mut out = vec![];
    for line in text.lines() {
        let mut w = line.split_whitespace();
        if matches!(w.next(), Some("search" | "domain")) {
            out.extend(w.map(String::from));
        }
    }
    out
}

#[cfg(windows)]
mod imp {
    use std::net::Ipv4Addr;
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_MULTICAST, GetAdaptersAddresses, IP_ADAPTER_ADDRESSES_LH, SendARP,
    };

    /// the gateway's MAC: from the ARP cache, or asked on the network (SendARP)
    pub fn gateway_mac(ip: Ipv4Addr) -> Option<String> {
        let mut buf = [0u8; 8];
        let mut len = buf.len() as u32;
        let dest = u32::from_ne_bytes(ip.octets());
        let r = unsafe { SendARP(dest, 0, buf.as_mut_ptr().cast(), &mut len) };
        if r != 0 || len != 6 {
            return None;
        }
        super::mac(&buf[..6].iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(":"))
    }

    /// the connection-specific DNS suffixes of the adapters that are up
    pub fn dns_suffixes() -> Vec<String> {
        let mut size: u32 = 16 * 1024;
        let mut buf: Vec<u64> = vec![0; size as usize / 8];
        let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST;
        let mut r = unsafe { GetAdaptersAddresses(0, flags, std::ptr::null(), buf.as_mut_ptr().cast(), &mut size) };
        if r == 111 {
            // ERROR_BUFFER_OVERFLOW: `size` says how much
            buf = vec![0; size as usize / 8 + 1];
            r = unsafe { GetAdaptersAddresses(0, flags, std::ptr::null(), buf.as_mut_ptr().cast(), &mut size) };
        }
        if r != 0 {
            return vec![];
        }
        let mut out = vec![];
        let mut p = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
        while !p.is_null() {
            let a = unsafe { &*p };
            // (1 = IfOperStatusUp)
            if a.OperStatus == 1 && !a.DnsSuffix.is_null() {
                let mut n = 0;
                while unsafe { *a.DnsSuffix.add(n) } != 0 {
                    n += 1;
                }
                let s = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(a.DnsSuffix, n) });
                if !s.is_empty() {
                    out.push(s);
                }
            }
            p = a.Next;
        }
        out
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use std::net::Ipv4Addr;

    pub fn gateway_mac(ip: Ipv4Addr) -> Option<String> {
        let text = std::fs::read_to_string("/proc/net/arp").ok()?;
        super::arp_table_mac(&text, ip)
    }

    pub fn dns_suffixes() -> Vec<String> {
        super::resolv_suffixes(&std::fs::read_to_string("/etc/resolv.conf").unwrap_or_default())
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use std::net::Ipv4Addr;

    pub fn gateway_mac(ip: Ipv4Addr) -> Option<String> {
        let out = std::process::Command::new("arp").args(["-n", &ip.to_string()]).output().ok()?;
        let text = String::from_utf8_lossy(&out.stdout);
        let (_, rest) = text.split_once(" at ")?;
        super::mac(rest.split_whitespace().next()?)
    }

    /// "search domain[0] : corp.example.com" lines of scutil --dns
    pub fn dns_suffixes() -> Vec<String> {
        let out = std::process::Command::new("scutil").arg("--dns").output();
        let text = out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
        let mut found = vec![];
        for line in text.lines() {
            let line = line.trim();
            if !(line.starts_with("search domain") || line.starts_with("domain ")) {
                continue;
            }
            if let Some((_, v)) = line.split_once(':') {
                found.push(v.trim().to_string());
            }
        }
        found
    }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
mod imp {
    pub fn gateway_mac(_: std::net::Ipv4Addr) -> Option<String> {
        None
    }

    pub fn dns_suffixes() -> Vec<String> {
        vec![]
    }
}

/// the MAC of `ip` in /proc/net/arp ("IP address  HW type  Flags  HW address  Mask  Device")
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
fn arp_table_mac(text: &str, ip: Ipv4Addr) -> Option<String> {
    text.lines().skip(1).find_map(|line| {
        let w: Vec<&str> = line.split_whitespace().collect();
        (w.len() >= 4 && w[0] == ip.to_string()).then(|| mac(w[3])).flatten()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn office() -> Facts {
        Facts {
            ips: vec!["10.1.20.33".parse().unwrap()],
            gateways: vec![("10.1.0.1".into(), "00:0a:c8:ff:da:90".into())],
            ssids: vec!["Office".into()],
            suffixes: vec!["corp.example".into()],
        }
    }

    #[test]
    fn macs_and_ranges_are_written_one_way() {
        assert_eq!(mac("00-0A-C8-FF-DA-90").as_deref(), Some("00:0a:c8:ff:da:90"));
        assert_eq!(mac("0:a:c8:ff:da:90").as_deref(), Some("00:0a:c8:ff:da:90"));
        assert_eq!(mac("00:00:00:00:00:00"), None);
        assert_eq!(mac("0a:c8:ff:da:90"), None);
        assert_eq!(mac("000a:c8:ff:da:90:11"), None);
        let r = Rules { ip_range: " 10.1.5.9/16 ".into(), dns_suffix: ".Corp.Example.".into(), ..Default::default() };
        let c = r.clean().unwrap();
        assert_eq!((c.ip_range.as_str(), c.dns_suffix.as_str()), ("10.1.0.0/16", "corp.example"));
        assert_eq!(Rules::default().clean(), Err("net_empty"));
        assert_eq!(Rules { ip_range: "10.1/8".into(), ..Default::default() }.clean(), Err("net_range"));
        assert_eq!(Rules { gateway_mac: "nope".into(), ..Default::default() }.clean(), Err("net_mac"));
    }

    #[test]
    fn every_condition_must_hold() {
        let f = office();
        let all = Rules::suggest(&f).clean().unwrap();
        assert_eq!(all.ip_range, "10.1.20.0/24");
        assert!(all.matches(&f));
        assert!(Rules { ip_range: "10.1.0.0/16".into(), ..Default::default() }.matches(&f));
        assert!(Rules { ip_range: "10.1.20.33".into(), ..Default::default() }.matches(&f));
        assert!(!Rules { ip_range: "192.168.0.0/16".into(), ..Default::default() }.matches(&f));
        let mut home = f.clone();
        home.gateways[0].1 = "11:22:33:44:55:66".into();
        assert!(!all.matches(&home), "another gateway");
        home = f.clone();
        home.ssids.clear();
        assert!(!all.matches(&home), "no Wi-Fi name");
        assert!(!Rules::default().matches(&f), "no conditions never match");
        assert!(!all.matches(&Facts::default()), "offline");
    }

    #[test]
    fn linux_and_mac_tables() {
        let arp = "IP address       HW type     Flags       HW address            Mask     Device\n\
                   10.1.0.1         0x1         0x2         00:0a:c8:ff:da:90     *        eth0\n";
        assert_eq!(arp_table_mac(arp, "10.1.0.1".parse().unwrap()).as_deref(), Some("00:0a:c8:ff:da:90"));
        assert_eq!(arp_table_mac(arp, "10.1.0.2".parse().unwrap()), None);
        assert_eq!(resolv_suffixes("nameserver 1.1.1.1\nsearch corp.example lan\n"), ["corp.example", "lan"]);
    }
}
