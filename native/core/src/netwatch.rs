//! Which networks this PC is on, for the Routines page (routines.rs): each connection that is up, as a [`Link`]
//! (wired, Wi-Fi or other; its Wi-Fi name, the network's name, its address and gateway), on Windows, macOS and
//! Linux alike. The old one-line rule text ("HomeWiFi = Home") is read by [`legacy`], to move it to routines.

use crate::i18n::tr;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum LinkKind {
    Wired,
    Wifi,
    #[default]
    Other,
}

/// One connection that is up (an IPv4 address that is not link-local; loopback, TUN and container bridges left out)
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Link {
    pub kind: LinkKind,
    /// the system's name for the adapter ("Wi-Fi", "Ethernet 2", "en0", "wlp2s0")
    pub alias: String,
    /// the Wi-Fi name ("" = not Wi-Fi, or the system would not say)
    pub ssid: String,
    /// the network's name as the system shows it (the Wi-Fi name, "Network 2", a NetworkManager connection)
    pub name: String,
    pub ip: String,
    /// its default gateway ("" = none)
    pub gateway: String,
}

/// The networks now: every connection that is up, the ones with a gateway first
#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct NetState {
    pub links: Vec<Link>,
}

impl NetState {
    pub fn offline(&self) -> bool {
        self.links.is_empty()
    }

    /// the main network's name: a Wi-Fi name, else a network name ("" = none)
    pub fn name(&self) -> String {
        self.links
            .iter()
            .map(|l| if l.ssid.is_empty() { &l.name } else { &l.ssid })
            .find(|n| !n.is_empty())
            .cloned()
            .unwrap_or_default()
    }

    /// the main network's address ("" = none)
    pub fn ip(&self) -> String {
        self.links.first().map(|l| l.ip.clone()).unwrap_or_default()
    }

    /// the main network's gateway ("" = none)
    pub fn gateway(&self) -> String {
        self.links.iter().map(|l| l.gateway.clone()).find(|g| !g.is_empty()).unwrap_or_default()
    }

    /// "Wired 192.168.0.23 · Wi-Fi HomeWiFi (10.0.0.5)" for the Routines page and the log
    pub fn label(&self) -> String {
        if self.links.is_empty() {
            return tr("no network");
        }
        self.links
            .iter()
            .map(|l| {
                let kind = match l.kind {
                    LinkKind::Wired => tr("Wired"),
                    LinkKind::Wifi => tr("Wi-Fi"),
                    LinkKind::Other => l.alias.clone(),
                };
                let name = if l.ssid.is_empty() { &l.name } else { &l.ssid };
                if name.is_empty() || l.kind == LinkKind::Other && *name == l.alias {
                    format!("{kind} {}", l.ip)
                } else {
                    format!("{kind} {name} ({})", l.ip)
                }
            })
            .collect::<Vec<_>>()
            .join(" · ")
    }
}

/// what the adapter enumeration found, before names are looked up
#[derive(Clone, Debug, PartialEq, Eq)]
struct Raw {
    kind: LinkKind,
    alias: String,
    ip: String,
    gateway: String,
}

/// adapters that are never "a network this PC is on": TUN (ProxyDock's own, VPNs), container and VM bridges
#[cfg_attr(windows, allow(dead_code))]
fn virtual_name(alias: &str) -> bool {
    const SKIP: [&str; 16] = [
        "lo", "utun", "tun", "tap", "wg", "docker", "veth", "br-", "virbr", "vmnet", "vboxnet", "bridge", "awdl",
        "llw", "anpi", "zt",
    ];
    let a = alias.to_ascii_lowercase();
    SKIP.iter().any(|s| a.starts_with(s)) || a.starts_with("gif") || a.starts_with("stf") || a.starts_with("ap1")
}

/// the links from what was found and the names looked up: an "other" adapter counts only with a gateway (a
/// VPN's or VM's adapter without one is not where this PC is); gateway first, then wired, Wi-Fi, other
fn assemble(raw: Vec<Raw>, ssid_of: impl Fn(&Raw) -> String, name_of: impl Fn(&Raw) -> String) -> NetState {
    let mut links: Vec<Link> = raw
        .into_iter()
        .filter(|r| r.kind != LinkKind::Other || !r.gateway.is_empty())
        .map(|r| {
            let ssid = if r.kind == LinkKind::Wifi { ssid_of(&r) } else { String::new() };
            let mut name = name_of(&r);
            if name.is_empty() {
                name = ssid.clone();
            }
            Link { kind: r.kind, alias: r.alias, ssid, name, ip: r.ip, gateway: r.gateway }
        })
        .collect();
    let rank = |l: &Link| {
        (
            l.gateway.is_empty(),
            match l.kind {
                LinkKind::Wired => 0,
                LinkKind::Wifi => 1,
                LinkKind::Other => 2,
            },
        )
    };
    links.sort_by_key(rank);
    NetState { links }
}

/// Windows: an adapter's kind from its interface type (71 Wi-Fi, 6 Ethernet), whether it is hardware, has a
/// gateway, and its description (a VPN's virtual Ethernet adapter is not a cable)
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn windows_kind(if_type: u32, hardware: bool, gateway: bool, description: &str) -> LinkKind {
    let d = description.to_ascii_lowercase();
    let vpn = ["tap-", "vpn", "wireguard", "wintun", "tunnel", "openvpn", "host-only"].iter().any(|k| d.contains(k));
    match if_type {
        71 => LinkKind::Wifi,
        6 if hardware || (gateway && !vpn) => LinkKind::Wired,
        _ => LinkKind::Other,
    }
}

/// The networks now (runs small system tools: call it off the UI thread)
pub fn current() -> NetState {
    imp::current()
}

/// Calls `changed` (on a thread of its own) whenever the system says an adapter, an address or a route changed:
/// Windows' IP Helper notifications, Linux netlink, macOS's routing socket. Often several times for one change;
/// whoever looks again waits a moment. False when the system offered nothing (then only the regular look).
pub fn watch(changed: impl Fn() + Send + Sync + 'static) -> bool {
    changes::watch(Box::new(changed))
}

#[cfg(windows)]
mod changes {
    use windows_sys::Win32::Foundation::{HANDLE, NO_ERROR};
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        MIB_IPINTERFACE_ROW, MIB_NOTIFICATION_TYPE, MIB_UNICASTIPADDRESS_ROW, NotifyIpInterfaceChange,
        NotifyUnicastIpAddressChange,
    };
    use windows_sys::Win32::Networking::WinSock::AF_UNSPEC;

    type Cb = Box<dyn Fn() + Send + Sync>;

    unsafe extern "system" fn iface(
        ctx: *const core::ffi::c_void,
        _: *const MIB_IPINTERFACE_ROW,
        _: MIB_NOTIFICATION_TYPE,
    ) {
        unsafe { (*ctx.cast::<Cb>())() }
    }
    unsafe extern "system" fn addr(
        ctx: *const core::ffi::c_void,
        _: *const MIB_UNICASTIPADDRESS_ROW,
        _: MIB_NOTIFICATION_TYPE,
    ) {
        unsafe { (*ctx.cast::<Cb>())() }
    }

    pub fn watch(changed: Cb) -> bool {
        // (kept for as long as the app runs: the system calls it from its own threads)
        let ctx: *const Cb = Box::into_raw(Box::new(changed));
        let (mut h1, mut h2): (HANDLE, HANDLE) = (std::ptr::null_mut(), std::ptr::null_mut());
        let a = unsafe { NotifyIpInterfaceChange(AF_UNSPEC, Some(iface), ctx.cast(), false, &mut h1) };
        let b = unsafe { NotifyUnicastIpAddressChange(AF_UNSPEC, Some(addr), ctx.cast(), false, &mut h2) };
        a == NO_ERROR || b == NO_ERROR
    }
}

#[cfg(target_os = "linux")]
mod changes {
    pub fn watch(changed: Box<dyn Fn() + Send + Sync>) -> bool {
        let fd = unsafe { libc::socket(libc::AF_NETLINK, libc::SOCK_RAW | libc::SOCK_CLOEXEC, libc::NETLINK_ROUTE) };
        if fd < 0 {
            return false;
        }
        let mut sa: libc::sockaddr_nl = unsafe { std::mem::zeroed() };
        sa.nl_family = libc::AF_NETLINK as libc::sa_family_t;
        sa.nl_groups = (libc::RTMGRP_LINK | libc::RTMGRP_IPV4_IFADDR | libc::RTMGRP_IPV4_ROUTE) as u32;
        let len = std::mem::size_of::<libc::sockaddr_nl>() as libc::socklen_t;
        if unsafe { libc::bind(fd, (&sa as *const libc::sockaddr_nl).cast(), len) } != 0 {
            unsafe { libc::close(fd) };
            return false;
        }
        std::thread::spawn(move || {
            let mut buf = [0u8; 8192];
            loop {
                let n = unsafe { libc::recv(fd, buf.as_mut_ptr().cast(), buf.len(), 0) };
                if n < 0 && std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
                    break;
                }
                changed();
            }
        });
        true
    }
}

#[cfg(target_os = "macos")]
mod changes {
    pub fn watch(changed: Box<dyn Fn() + Send + Sync>) -> bool {
        let fd = unsafe { libc::socket(libc::PF_ROUTE, libc::SOCK_RAW, libc::AF_UNSPEC) };
        if fd < 0 {
            return false;
        }
        std::thread::spawn(move || {
            let mut buf = [0u8; 8192];
            loop {
                let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
                if n < 0 && std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
                    break;
                }
                changed();
            }
        });
        true
    }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
mod changes {
    pub fn watch(_: Box<dyn Fn() + Send + Sync>) -> bool {
        false
    }
}

// --- what the system tools print (pure, so every OS's parser is tested everywhere) ---

/// the value of the first line "key : value" (key trimmed, exactly `key`)
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn field(text: &str, key: &str) -> Option<String> {
    text.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        (k.trim() == key).then(|| v.trim().to_string()).filter(|v| !v.is_empty())
    })
}

/// `netsh wlan show interfaces`: (adapter name, Wi-Fi name) for each connected one (the labels are not translated)
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn netsh_ssids(text: &str) -> Vec<(String, String)> {
    let mut out = vec![];
    let mut name: Option<String> = None;
    for l in text.lines() {
        let Some((k, v)) = l.split_once(':') else { continue };
        let (k, v) = (k.trim(), v.trim());
        match k {
            "Name" => name = Some(v.to_string()),
            "SSID" if !v.is_empty() => {
                if let Some(n) = name.take() {
                    out.push((n, v.to_string()));
                }
            }
            _ => {}
        }
    }
    out
}

/// "alias<TAB>name" lines (PowerShell `Get-NetConnectionProfile`)
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn tab_pairs(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|l| l.split_once('\t'))
        .map(|(a, b)| (a.trim().to_string(), b.trim().to_string()))
        .filter(|(a, b)| !a.is_empty() && !b.is_empty())
        .collect()
}

/// macOS `networksetup -listallhardwareports`: (device, hardware port) pairs ("en0", "Wi-Fi")
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
fn hardware_ports(text: &str) -> Vec<(String, String)> {
    let mut out = vec![];
    let mut port: Option<String> = None;
    for l in text.lines() {
        if let Some(p) = l.strip_prefix("Hardware Port:") {
            port = Some(p.trim().to_string());
        } else if let Some(d) = l.strip_prefix("Device:")
            && let Some(p) = port.take()
        {
            out.push((d.trim().to_string(), p));
        }
    }
    out
}

/// macOS: the Wi-Fi name in `ipconfig getsummary <dev>` ("  SSID : Home") or `networksetup
/// -getairportnetwork <dev>` ("Current Wi-Fi Network: Home"); a name macOS hides is none
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
fn mac_ssid(summary: &str, airport: &str) -> String {
    let s = field(summary, "SSID")
        .or_else(|| airport.split_once("Network:").map(|(_, n)| n.trim().to_string()))
        .unwrap_or_default();
    if s.is_empty() || s.contains("redacted") { String::new() } else { s }
}

/// Linux `/proc/net/route`: (interface, default gateway) for each default route
#[cfg_attr(not(any(all(unix, not(target_os = "macos")), test)), allow(dead_code))]
fn proc_route_gateways(text: &str) -> Vec<(String, String)> {
    text.lines()
        .skip(1)
        .filter_map(|l| {
            let c: Vec<&str> = l.split_whitespace().collect();
            if c.len() < 8 || c[1] != "00000000" || c[7] != "00000000" {
                return None;
            }
            let gw = u32::from_str_radix(c[2], 16).ok()?;
            // (little-endian hex as the kernel prints it)
            let ip = std::net::Ipv4Addr::from(gw.to_le_bytes());
            (!ip.is_unspecified()).then(|| (c[0].to_string(), ip.to_string()))
        })
        .collect()
}

/// Linux `iw dev <if> link` ("\tSSID: Home") or `iwgetid -r` (the name alone)
#[cfg_attr(not(any(all(unix, not(target_os = "macos")), test)), allow(dead_code))]
fn linux_ssid(iw: &str, iwgetid: &str) -> String {
    iw.lines()
        .find_map(|l| l.trim().strip_prefix("SSID:").map(|s| s.trim().to_string()))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| iwgetid.trim().to_string())
}

#[cfg_attr(windows, allow(dead_code))]
fn output(cmd: &str, args: &[&str]) -> Option<String> {
    let mut c = std::process::Command::new(cmd);
    c.args(args).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
    }
    let out = c.output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// names looked up by a slow tool, kept while the adapters stay the same (`key`)
#[cfg_attr(not(windows), allow(dead_code))]
struct Cache {
    key: Vec<Raw>,
    names: Vec<(String, String)>,
}

#[cfg(windows)]
mod imp {
    use super::{LinkKind, NetState, Raw};
    use std::sync::Mutex;
    use windows_sys::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, NO_ERROR};
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST,
        GetAdaptersAddresses, GetIfEntry2, IP_ADAPTER_ADDRESSES_LH, MIB_IF_ROW2,
    };
    use windows_sys::Win32::Networking::WinSock::{AF_INET, SOCKADDR, SOCKADDR_IN};

    static PROFILES: Mutex<Option<super::Cache>> = Mutex::new(None);

    fn wide(p: *const u16) -> String {
        if p.is_null() {
            return String::new();
        }
        let len = (0..).take_while(|&i| unsafe { *p.add(i) } != 0).count();
        String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, len) })
    }

    fn v4(sa: *const SOCKADDR) -> Option<std::net::Ipv4Addr> {
        if sa.is_null() || unsafe { (*sa).sa_family } != AF_INET {
            return None;
        }
        let sin = unsafe { &*sa.cast::<SOCKADDR_IN>() };
        Some(std::net::Ipv4Addr::from(u32::from_be(unsafe { sin.sin_addr.S_un.S_addr })))
    }

    fn raw() -> Vec<Raw> {
        let flags =
            GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER | GAA_FLAG_INCLUDE_GATEWAYS;
        let mut size = 16 * 1024u32;
        let mut buf: Vec<u64>;
        let mut tries = 0;
        loop {
            buf = vec![0u64; (size as usize).div_ceil(8)];
            let rc = unsafe {
                GetAdaptersAddresses(AF_INET as u32, flags, std::ptr::null(), buf.as_mut_ptr().cast(), &mut size)
            };
            if rc == NO_ERROR {
                break;
            }
            tries += 1;
            if rc != ERROR_BUFFER_OVERFLOW || tries > 3 {
                return vec![];
            }
        }
        let mut out = vec![];
        let mut a = buf.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        while !a.is_null() {
            let ad = unsafe { &*a };
            a = ad.Next;
            // up (IfOperStatusUp), not the loopback
            if ad.OperStatus != 1 || ad.IfType == 24 {
                continue;
            }
            let mut ip = None;
            let mut u = ad.FirstUnicastAddress;
            while !u.is_null() {
                let ua = unsafe { &*u };
                u = ua.Next;
                if let Some(x) = v4(ua.Address.lpSockaddr).filter(|x| !x.is_link_local()) {
                    ip = Some(x);
                    break;
                }
            }
            let Some(ip) = ip else { continue };
            let mut gateway = String::new();
            let mut g = ad.FirstGatewayAddress;
            while !g.is_null() {
                let ga = unsafe { &*g };
                g = ga.Next;
                if let Some(x) = v4(ga.Address.lpSockaddr).filter(|x| !x.is_unspecified()) {
                    gateway = x.to_string();
                    break;
                }
            }
            // a cable: a real Ethernet adapter (MIB_IF_ROW2's HardwareInterface bit), or a virtual one with the
            // way out (Hyper-V's external switch takes the cable over: its vEthernet has the address), not a VPN's
            let mut row: MIB_IF_ROW2 = unsafe { std::mem::zeroed() };
            row.InterfaceLuid = ad.Luid;
            let hardware =
                unsafe { GetIfEntry2(&mut row) } == NO_ERROR && row.InterfaceAndOperStatusFlags._bitfield & 1 != 0;
            let kind = super::windows_kind(ad.IfType, hardware, !gateway.is_empty(), &wide(ad.Description));
            out.push(Raw { kind, alias: wide(ad.FriendlyName), ip: ip.to_string(), gateway });
        }
        out
    }

    /// Windows' name for each connected network, by adapter (one PowerShell, only when the adapters change)
    fn profiles(raw: &[Raw]) -> Vec<(String, String)> {
        let mut c = PROFILES.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(c) = c.as_ref().filter(|c| c.key == raw) {
            return c.names.clone();
        }
        let ps = "Get-NetConnectionProfile | ForEach-Object { $_.InterfaceAlias + \"`t\" + $_.Name }";
        let names = super::output("powershell", &["-NoProfile", "-NonInteractive", "-Command", ps])
            .map(|o| super::tab_pairs(&o))
            .unwrap_or_default();
        *c = Some(super::Cache { key: raw.to_vec(), names: names.clone() });
        names
    }

    pub fn current() -> NetState {
        let raw = raw();
        let names = profiles(&raw);
        let ssids = if raw.iter().any(|r| r.kind == LinkKind::Wifi) {
            super::output("netsh", &["wlan", "show", "interfaces"]).map(|t| super::netsh_ssids(&t)).unwrap_or_default()
        } else {
            vec![]
        };
        let find = |list: &[(String, String)], alias: &str| {
            list.iter().find(|(a, _)| a.eq_ignore_ascii_case(alias)).map(|(_, n)| n.clone()).unwrap_or_default()
        };
        super::assemble(
            raw,
            // (Windows 11 24H2 hides the Wi-Fi name from netsh without location access; the profile has it)
            |r| {
                let s = find(&ssids, &r.alias);
                if s.is_empty() { find(&names, &r.alias) } else { s }
            },
            |r| find(&names, &r.alias),
        )
    }
}

/// macOS and Linux: the adapters that are up with an IPv4 address (getifaddrs)
#[cfg(unix)]
fn unix_addrs() -> Vec<(String, std::net::Ipv4Addr)> {
    let mut out = vec![];
    let mut ifa: *mut libc::ifaddrs = std::ptr::null_mut();
    if unsafe { libc::getifaddrs(&mut ifa) } != 0 {
        return out;
    }
    let mut p = ifa;
    while !p.is_null() {
        let i = unsafe { &*p };
        p = i.ifa_next;
        let up = (libc::IFF_UP | libc::IFF_RUNNING) as u32;
        if i.ifa_addr.is_null() || i.ifa_flags & up != up || i.ifa_flags & libc::IFF_LOOPBACK as u32 != 0 {
            continue;
        }
        if unsafe { (*i.ifa_addr).sa_family } as i32 != libc::AF_INET {
            continue;
        }
        let sin = unsafe { &*i.ifa_addr.cast::<libc::sockaddr_in>() };
        let ip = std::net::Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr));
        let name = unsafe { std::ffi::CStr::from_ptr(i.ifa_name) }.to_string_lossy().into_owned();
        if ip.is_link_local() || virtual_name(&name) || out.iter().any(|(n, _)| *n == name) {
            continue;
        }
        out.push((name, ip));
    }
    unsafe { libc::freeifaddrs(ifa) };
    out
}

#[cfg(target_os = "macos")]
mod imp {
    use super::{LinkKind, NetState, Raw};
    use std::sync::OnceLock;

    /// (device, hardware port): fixed while the app runs, except a USB adapter plugged in later (looked up again)
    fn ports(dev: &str) -> Option<String> {
        static PORTS: OnceLock<Vec<(String, String)>> = OnceLock::new();
        let find = |l: &[(String, String)]| l.iter().find(|(d, _)| d == dev).map(|(_, p)| p.clone());
        let all = PORTS.get_or_init(|| {
            super::hardware_ports(&super::output("networksetup", &["-listallhardwareports"]).unwrap_or_default())
        });
        find(all).or_else(|| {
            find(&super::hardware_ports(&super::output("networksetup", &["-listallhardwareports"]).unwrap_or_default()))
        })
    }

    pub fn current() -> NetState {
        let raw: Vec<Raw> = super::unix_addrs()
            .into_iter()
            .map(|(dev, ip)| {
                let port = ports(&dev);
                let kind = match port.as_deref() {
                    Some(p) if p.eq_ignore_ascii_case("Wi-Fi") || p.eq_ignore_ascii_case("AirPort") => LinkKind::Wifi,
                    // (Ethernet, Thunderbolt Ethernet, USB 10/100/1000 LAN...; not Thunderbolt Bridge)
                    Some(p) if !p.contains("Bridge") && !p.contains("iPhone") => LinkKind::Wired,
                    _ => LinkKind::Other,
                };
                let gateway = super::output("ipconfig", &["getoption", &dev, "router"])
                    .map(|g| g.trim().to_string())
                    .filter(|g| g.parse::<std::net::Ipv4Addr>().is_ok())
                    .unwrap_or_default();
                Raw { kind, alias: dev, ip: ip.to_string(), gateway }
            })
            .collect();
        super::assemble(
            raw,
            |r| {
                super::mac_ssid(
                    &super::output("ipconfig", &["getsummary", &r.alias]).unwrap_or_default(),
                    &super::output("networksetup", &["-getairportnetwork", &r.alias]).unwrap_or_default(),
                )
            },
            |r| if r.kind == LinkKind::Wired { ports(&r.alias).unwrap_or_default() } else { String::new() },
        )
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod imp {
    use super::{LinkKind, NetState, Raw};
    use std::path::Path;

    pub fn current() -> NetState {
        let routes = super::proc_route_gateways(&std::fs::read_to_string("/proc/net/route").unwrap_or_default());
        let raw: Vec<Raw> = super::unix_addrs()
            .into_iter()
            .map(|(dev, ip)| {
                let sys = Path::new("/sys/class/net").join(&dev);
                let kind = if sys.join("wireless").exists() || sys.join("phy80211").exists() {
                    LinkKind::Wifi
                } else if sys.join("device").exists() {
                    LinkKind::Wired
                } else {
                    LinkKind::Other
                };
                let gateway = routes.iter().find(|(i, _)| *i == dev).map(|(_, g)| g.clone()).unwrap_or_default();
                Raw { kind, alias: dev, ip: ip.to_string(), gateway }
            })
            .collect();
        // NetworkManager's connection name (none without it: then the Wi-Fi name, else nothing)
        let nm = |dev: &str| {
            super::output("nmcli", &["-t", "-g", "GENERAL.CONNECTION", "device", "show", dev])
                .map(|o| o.trim().to_string())
                .unwrap_or_default()
        };
        super::assemble(
            raw,
            |r| {
                let s = super::linux_ssid(
                    &super::output("iw", &["dev", &r.alias, "link"]).unwrap_or_default(),
                    &super::output("iwgetid", &[&r.alias, "-r"]).unwrap_or_default(),
                );
                if s.is_empty() { nm(&r.alias) } else { s }
            },
            |r| nm(&r.alias),
        )
    }
}

/// The rule text of 3.12 and before ("network = profile" lines, "#off " before a routine that is off), read to
/// move it to routines
pub mod legacy {
    #[derive(Clone, Debug, PartialEq)]
    pub enum When {
        Name(String),
        Range(String),
        Other,
    }

    #[derive(Clone, Debug, PartialEq)]
    pub enum Action {
        Profile(String),
        Switch(String, bool),
    }

    #[derive(Clone, Debug, PartialEq)]
    pub struct Routine {
        pub on: bool,
        pub when: When,
        pub actions: Vec<Action>,
    }

    fn rule(l: &str) -> Option<(When, Action)> {
        let (w, a) = l.split_once('=')?;
        let (w, a) = (w.trim().trim_matches('"'), a.trim());
        if w.is_empty() || a.is_empty() {
            return None;
        }
        let when = if w == "*" {
            When::Other
        } else if crate::ruletest::parse_cidr(w).is_some() {
            When::Range(w.to_string())
        } else {
            When::Name(w.to_string())
        };
        let words: Vec<&str> = a.split_whitespace().collect();
        let action = match words.as_slice() {
            ["switch", name @ .., state] if !name.is_empty() => match state.to_ascii_lowercase().as_str() {
                "on" => Action::Switch(name.join(" "), true),
                "off" => Action::Switch(name.join(" "), false),
                _ => return None,
            },
            _ => Action::Profile(a.trim_matches('"').to_string()),
        };
        Some((when, action))
    }

    /// the routines in the rule text: lines next to each other with the same network (and on / off) are one
    pub fn routines(text: &str) -> Vec<Routine> {
        let mut out: Vec<Routine> = vec![];
        for raw in text.lines() {
            let l = raw.trim();
            let (on, r) = match l.strip_prefix("#off") {
                Some(rest) => (false, rest.trim()),
                None if l.starts_with('#') => continue,
                None => (true, l),
            };
            let Some((when, action)) = rule(r) else { continue };
            match out.last_mut() {
                Some(x) if x.on == on && x.when == when => x.actions.push(action),
                _ => out.push(Routine { on, when, actions: vec![action] }),
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_text() {
        use legacy::*;
        let text = "HomeWiFi = Home\nHomeWiFi = switch Kill off\n# a note\n10.20.0.0/16 = Work\n#off Cafe = switch Kill on\n* = Travel\nbad line";
        let r = routines(text);
        assert_eq!(r.len(), 4, "{r:?}");
        assert_eq!(r[0].when, When::Name("HomeWiFi".into()));
        assert_eq!(r[0].actions, vec![Action::Profile("Home".into()), Action::Switch("Kill".into(), false)]);
        assert_eq!(r[1].when, When::Range("10.20.0.0/16".into()));
        assert!(!r[2].on && r[2].actions == vec![Action::Switch("Kill".into(), true)]);
        assert_eq!(r[3].when, When::Other);
    }

    fn link(kind: LinkKind, alias: &str, ssid: &str, ip: &str, gw: &str) -> Link {
        Link { kind, alias: alias.into(), ssid: ssid.into(), name: ssid.into(), ip: ip.into(), gateway: gw.into() }
    }

    #[test]
    fn state_and_label() {
        assert!(NetState::default().offline());
        let s = NetState {
            links: vec![
                link(LinkKind::Wired, "Ethernet", "", "192.168.0.23", "192.168.0.1"),
                link(LinkKind::Wifi, "Wi-Fi", "Home", "10.0.0.5", ""),
            ],
        };
        assert_eq!(s.name(), "Home");
        assert_eq!(s.ip(), "192.168.0.23");
        assert_eq!(s.gateway(), "192.168.0.1");
        assert_eq!(s.label(), "Wired 192.168.0.23 · Wi-Fi Home (10.0.0.5)");
    }

    #[test]
    fn assemble_orders_and_drops() {
        let raw = vec![
            Raw { kind: LinkKind::Other, alias: "vEthernet".into(), ip: "172.20.0.1".into(), gateway: "".into() },
            Raw { kind: LinkKind::Wifi, alias: "Wi-Fi".into(), ip: "10.0.0.5".into(), gateway: "".into() },
            Raw {
                kind: LinkKind::Wired,
                alias: "Ethernet".into(),
                ip: "192.168.0.2".into(),
                gateway: "192.168.0.1".into(),
            },
            Raw { kind: LinkKind::Other, alias: "VPN".into(), ip: "100.64.0.2".into(), gateway: "100.64.0.1".into() },
        ];
        let s =
            assemble(raw, |_| "Home".into(), |r| if r.alias == "Ethernet" { "Network 2".into() } else { "".into() });
        let aliases: Vec<&str> = s.links.iter().map(|l| l.alias.as_str()).collect();
        assert_eq!(aliases, ["Ethernet", "VPN", "Wi-Fi"]);
        assert_eq!(s.links[0].name, "Network 2");
        assert_eq!(s.links[0].ssid, "");
        assert_eq!(s.links[2].ssid, "Home");
        assert_eq!(s.links[2].name, "Home");
    }

    #[test]
    fn parsers() {
        let netsh = "There are 2 interfaces on the system:\n\n    Name                   : Wi-Fi\n    Description            : Intel\n    State                  : connected\n    SSID                   : Home Net\n    BSSID                  : aa:bb\n\n    Name                   : Wi-Fi 2\n    State                  : disconnected\n";
        assert_eq!(netsh_ssids(netsh), [("Wi-Fi".to_string(), "Home Net".to_string())]);
        assert_eq!(
            field("    BSSID : aa\n    SSID                   : Home Net\n", "SSID").as_deref(),
            Some("Home Net")
        );
        assert_eq!(
            tab_pairs("Wi-Fi\tHome\nEthernet\tNetwork 2\n\n"),
            [("Wi-Fi".to_string(), "Home".to_string()), ("Ethernet".to_string(), "Network 2".to_string())]
        );
        let ports = "\nHardware Port: Ethernet\nDevice: en0\nEthernet Address: aa\n\nHardware Port: Wi-Fi\nDevice: en1\nEthernet Address: bb\n";
        assert_eq!(
            hardware_ports(ports),
            [("en0".to_string(), "Ethernet".to_string()), ("en1".to_string(), "Wi-Fi".to_string())]
        );
        assert_eq!(mac_ssid("<dictionary> {\n  SSID : Office\n}", ""), "Office");
        assert_eq!(mac_ssid("", "Current Wi-Fi Network: Cafe\n"), "Cafe");
        assert_eq!(mac_ssid("  SSID : <redacted>\n", ""), "");
        assert_eq!(mac_ssid("", "You are not associated with an AirPort network.\n"), "");
        let route = "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT\neth0\t00000000\t0100A8C0\t0003\t0\t0\t100\t00000000\t0\t0\t0\neth0\t0000A8C0\t00000000\t0001\t0\t0\t100\t00FFFFFF\t0\t0\t0\n";
        assert_eq!(proc_route_gateways(route), [("eth0".to_string(), "192.168.0.1".to_string())]);
        assert_eq!(linux_ssid("Connected to aa:bb (on wlan0)\n\tSSID: Home\n\tfreq: 5180\n", ""), "Home");
        assert_eq!(linux_ssid("Not connected.\n", "Cafe\n"), "Cafe");
        assert!(virtual_name("utun3") && virtual_name("docker0") && virtual_name("lo0") && !virtual_name("en0"));
        assert!(!virtual_name("eth0") && !virtual_name("wlp2s0"));
        // Windows: the cable, the cable through Hyper-V's external switch, not Hyper-V's own switch or a VPN's
        assert_eq!(windows_kind(6, true, true, "Killer E5000B 5 Gigabit Ethernet Controller"), LinkKind::Wired);
        assert_eq!(windows_kind(6, false, true, "Hyper-V Virtual Ethernet Adapter #2"), LinkKind::Wired);
        assert_eq!(windows_kind(6, false, false, "Hyper-V Virtual Ethernet Adapter"), LinkKind::Other);
        assert_eq!(windows_kind(6, false, true, "TAP-Windows Adapter V9"), LinkKind::Other);
        assert_eq!(windows_kind(53, false, true, "Mullvad Tunnel"), LinkKind::Other);
        assert_eq!(windows_kind(71, true, false, "Intel Wi-Fi 6E AX211"), LinkKind::Wifi);
    }
}
