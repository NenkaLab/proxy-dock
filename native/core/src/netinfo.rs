//! The PC's network interfaces (for an outbound's "Network interface") and the programs running now (for
//! router program rules): Python `platform_utils.default_route_ifaces / running_programs` and
//! `ui/proxies.network_interfaces`.

/// One network interface that is up (loopback left out).
#[derive(Clone, Debug, PartialEq)]
pub struct Iface {
    /// its name as Windows shows it (what the outbound saves), e.g. "Wi-Fi", "Tailscale"
    pub name: String,
    /// its first IPv4 address ("" = none; link-local 169.254.x.x left out)
    pub ip: String,
    /// it has a default route, i.e. can reach the internet (true when the routing table could not be read,
    /// so nothing is flagged by mistake)
    pub routed: bool,
}

/// Python `_is_default_route`: 0.0.0.0/0, or one half of the 0.0.0.0/1 + 128.0.0.0/1 pair VPN apps
/// install instead (dest and mask as the network-order DWORD Windows uses)
pub fn is_default_route(dest: u32, mask: u32) -> bool {
    mask == 0 || (mask == 0x80 && (dest == 0 || dest == 0x80))
}

/// An interface as the system lists it.
pub struct Adapter {
    pub iface: Iface,
    /// its IANA type
    pub kind: u32,
    /// the metric of its 0.0.0.0/0 route, when it has one
    pub metric: Option<u32>,
}

/// The address other devices on the network reach this PC at: of the wired and Wi-Fi cards that lead to a router, the
/// one Windows prefers. A VPN app's adapter has another type, or only the two half routes. None = no such card.
pub fn lan_ip() -> Option<String> {
    pick_lan(&imp::adapters())
}

fn pick_lan(adapters: &[Adapter]) -> Option<String> {
    // IF_TYPE_ETHERNET_CSMACD (a Hyper-V switch's card too), IF_TYPE_IEEE80211
    let lan = |a: &&Adapter| matches!(a.kind, 6 | 71) && a.metric.is_some() && !a.iface.ip.is_empty();
    adapters.iter().filter(lan).min_by_key(|a| a.metric).map(|a| a.iface.ip.clone())
}

/// The interfaces that are up, sorted by name (Python `network_interfaces`).
pub fn interfaces() -> Vec<Iface> {
    let mut out: Vec<Iface> = imp::adapters().into_iter().map(|a| a.iface).collect();
    out.sort_by_key(|i| i.name.to_lowercase());
    out
}

/// Windows' own processes, left out of the program lists
const SKIP: [&str; 14] = [
    "system idle process",
    "system",
    "registry",
    "smss.exe",
    "csrss.exe",
    "wininit.exe",
    "services.exe",
    "lsass.exe",
    "svchost.exe",
    "fontdrvhost.exe",
    "dwm.exe",
    "memory compression",
    "conhost.exe",
    "tasklist.exe",
];

/// Sorted names of the programs running now (e.g. chrome.exe), Windows' own processes left out.
pub fn running_programs() -> Vec<String> {
    running_programs_with_paths().into_iter().map(|(name, _)| name).collect()
}

/// The programs running now, sorted by name (one entry per name, case ignored), each with the files it runs from
/// (sorted; empty where the system does not say, e.g. an elevated process seen from a normal one).
pub fn running_programs_with_paths() -> Vec<(String, Vec<String>)> {
    let mut out: Vec<(String, Vec<String>)> = vec![];
    let mut procs = imp::processes();
    procs.retain(|(n, _)| !SKIP.contains(&n.to_lowercase().as_str()));
    procs.sort_by_key(|(n, _)| n.to_lowercase());
    for (name, path) in procs {
        match out.last_mut() {
            Some((last, paths)) if last.eq_ignore_ascii_case(&name) => {
                if !path.is_empty() && !paths.iter().any(|p| p.eq_ignore_ascii_case(&path)) {
                    paths.push(path);
                }
            }
            _ => out.push((name, if path.is_empty() { vec![] } else { vec![path] })),
        }
    }
    for (_, paths) in &mut out {
        paths.sort_by_key(|p| p.to_lowercase());
    }
    out
}

#[cfg(windows)]
mod imp {
    use super::{Adapter, Iface};
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_BUFFER_OVERFLOW, ERROR_INSUFFICIENT_BUFFER, INVALID_HANDLE_VALUE, NO_ERROR,
    };
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST, GetAdaptersAddresses,
        GetIpForwardTable, IP_ADAPTER_ADDRESSES_LH, MIB_IPFORWARDTABLE,
    };
    use windows_sys::Win32::Networking::WinSock::{AF_INET, AF_UNSPEC, SOCKADDR_IN};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
    };

    /// the default routes: interface index, and the metric of a whole one (0.0.0.0/0) (None = could not tell)
    fn default_routes() -> Option<Vec<(u32, Option<u32>)>> {
        let mut size = 0u32;
        unsafe { GetIpForwardTable(std::ptr::null_mut(), &mut size, 0) };
        // (the table can grow between the two calls)
        for _ in 0..3 {
            let mut buf = vec![0u64; (size as usize).div_ceil(8).max(1)];
            let table = buf.as_mut_ptr().cast::<MIB_IPFORWARDTABLE>();
            match unsafe { GetIpForwardTable(table, &mut size, 0) } {
                NO_ERROR => {
                    let n = unsafe { (*table).dwNumEntries } as usize;
                    let rows = unsafe { std::slice::from_raw_parts((*table).table.as_ptr(), n) };
                    return Some(
                        rows.iter()
                            .filter(|r| super::is_default_route(r.dwForwardDest, r.dwForwardMask))
                            .map(|r| (r.dwForwardIfIndex, (r.dwForwardMask == 0).then_some(r.dwForwardMetric1)))
                            .collect(),
                    );
                }
                ERROR_INSUFFICIENT_BUFFER => continue,
                _ => return None,
            }
        }
        None
    }

    fn wide(p: *const u16) -> String {
        if p.is_null() {
            return String::new();
        }
        let len = (0..).take_while(|&i| unsafe { *p.add(i) } != 0).count();
        String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, len) })
    }

    pub fn adapters() -> Vec<Adapter> {
        let routes = default_routes();
        let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
        let mut size = 16 * 1024u32;
        let mut buf: Vec<u64>;
        let mut tries = 0;
        loop {
            buf = vec![0u64; (size as usize).div_ceil(8)];
            let rc = unsafe {
                GetAdaptersAddresses(AF_UNSPEC as u32, flags, std::ptr::null(), buf.as_mut_ptr().cast(), &mut size)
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
            // up (IfOperStatusUp), not the loopback (IF_TYPE_SOFTWARE_LOOPBACK)
            if ad.OperStatus != 1 || ad.IfType == 24 {
                continue;
            }
            let mut ip = String::new();
            let mut u = ad.FirstUnicastAddress;
            while !u.is_null() {
                let ua = unsafe { &*u };
                u = ua.Next;
                let sa = ua.Address.lpSockaddr;
                if sa.is_null() || unsafe { (*sa).sa_family } != AF_INET {
                    continue;
                }
                let sin = unsafe { &*sa.cast::<SOCKADDR_IN>() };
                let addr = std::net::Ipv4Addr::from(u32::from_be(unsafe { sin.sin_addr.S_un.S_addr }));
                if !addr.is_link_local() {
                    ip = addr.to_string();
                    break;
                }
            }
            let index = unsafe { ad.Anonymous1.Anonymous.IfIndex };
            let index = if index != 0 { index } else { ad.Ipv6IfIndex };
            let routed = routes.as_ref().is_none_or(|r| r.iter().any(|(i, _)| *i == index));
            let metric = routes.iter().flatten().filter(|(i, _)| *i == index).filter_map(|(_, m)| *m).min();
            out.push(Adapter { iface: Iface { name: wide(ad.FriendlyName), ip, routed }, kind: ad.IfType, metric });
        }
        out
    }

    /// (exe name, its full path or "") of every process
    pub fn processes() -> Vec<(String, String)> {
        let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snap == INVALID_HANDLE_VALUE || snap.is_null() {
            return vec![];
        }
        let mut out = vec![];
        let mut e: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
        e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut ok = unsafe { Process32FirstW(snap, &mut e) } != 0;
        while ok {
            let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
            let name = String::from_utf16_lossy(&e.szExeFile[..len]);
            if name.to_lowercase().ends_with(".exe") {
                out.push((name, image_path(e.th32ProcessID)));
            }
            ok = unsafe { Process32NextW(snap, &mut e) } != 0;
        }
        unsafe { CloseHandle(snap) };
        out
    }

    /// the file a process runs from ("" when it cannot be asked)
    fn image_path(pid: u32) -> String {
        use windows_sys::Win32::System::Threading::{
            OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
        };
        if pid == 0 {
            return String::new();
        }
        let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if h.is_null() {
            return String::new();
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = unsafe { QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len) } != 0;
        unsafe { CloseHandle(h) };
        if ok { String::from_utf16_lossy(&buf[..len as usize]) } else { String::new() }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::Adapter;

    pub fn adapters() -> Vec<Adapter> {
        vec![]
    }

    pub fn processes() -> Vec<(String, String)> {
        let out = std::process::Command::new("ps")
            .args(["-A", "-o", "comm="])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default();
        out.lines()
            .map(str::trim)
            .filter(|x| !x.is_empty())
            .map(|x| {
                (
                    x.rsplit('/').next().unwrap_or(x).to_string(),
                    if x.starts_with('/') { x.to_string() } else { String::new() },
                )
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_routes() {
        assert!(is_default_route(0, 0));
        assert!(is_default_route(0, 0x80));
        assert!(is_default_route(0x80, 0x80));
        assert!(!is_default_route(0x0a, 0xff));
    }

    #[test]
    fn lan_address_is_not_the_vpns() {
        let a = |kind, ip: &str, metric| Adapter {
            iface: Iface { name: "x".into(), ip: ip.into(), routed: true },
            kind,
            metric,
        };
        let vpn = || a(53, "10.64.0.2", Some(1));
        let wired = || a(6, "192.168.0.10", Some(25));
        // VMware and WSL cards lead nowhere; an OpenVPN (TAP) card is Ethernet, with the two half routes only
        let (vmnet, tap) = (a(6, "192.168.106.1", None), a(6, "10.8.0.2", None));
        assert_eq!(pick_lan(&[vmnet, tap, vpn(), wired()]).as_deref(), Some("192.168.0.10"));
        assert_eq!(pick_lan(&[wired(), a(71, "192.168.0.7", Some(20))]).as_deref(), Some("192.168.0.7"));
        assert_eq!(pick_lan(&[vpn(), a(6, "", Some(5))]), None);
    }

    #[test]
    fn lists_something() {
        // (this test process itself is running)
        if cfg!(windows) {
            assert!(!running_programs().is_empty());
            assert!(interfaces().iter().all(|i| !i.name.is_empty()));
        }
    }
}
