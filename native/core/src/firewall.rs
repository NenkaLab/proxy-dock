//! Windows Firewall rules that keep other devices from a card without ProxyDock having asked for it. Windows makes
//! them when its permission prompt is closed or refused, one per program file: a new engine version is a new file,
//! so it can happen again after an update. The rules are read without administrator rights; allowing the program
//! asks for them (UAC).

use crate::i18n::tr;
use crate::platform::FW_RULE;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// the name of the rule that lets a program in
pub const ALLOW_RULE: &str = "ProxyDock - Allow";

/// network kinds, as Windows counts them (NET_FW_PROFILE_TYPE2)
pub const DOMAIN: u8 = 1;
pub const PRIVATE: u8 = 2;
pub const PUBLIC: u8 = 4;

/// An active rule that refuses incoming connections to a program.
#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub name: String,
    pub program: String,
    pub tcp: bool,
    pub udp: bool,
    /// the network kinds it is for
    pub profiles: u8,
    /// its ports (from, to); empty = all
    ports: Vec<(u16, u16)>,
}

/// A rule as Windows keeps it ("v2.10|Action=Block|Active=TRUE|Dir=In|Protocol=6|Profile=Private|App=C:\x.exe|…"),
/// when it blocks a program. One limited to some addresses or interfaces is no reason to say "blocked".
pub fn parse(text: &str) -> Option<Block> {
    let mut b = Block { name: String::new(), program: String::new(), tcp: true, udp: true, profiles: 0, ports: vec![] };
    let (mut block, mut active, mut incoming) = (false, false, false);
    for part in text.split('|') {
        let Some((k, v)) = part.split_once('=') else { continue };
        match k {
            "Action" => block = v.eq_ignore_ascii_case("block"),
            "Active" => active = v.eq_ignore_ascii_case("true"),
            "Dir" => incoming = v.eq_ignore_ascii_case("in"),
            "Protocol" => (b.tcp, b.udp) = (v == "6", v == "17"),
            "Profile" => {
                b.profiles |= match v {
                    "Domain" => DOMAIN,
                    "Private" => PRIVATE,
                    "Public" => PUBLIC,
                    _ => 0,
                }
            }
            "App" => b.program = expand(v),
            "Name" => b.name = v.to_string(),
            "LPort" | "LPort2_10" => {
                let (from, to) = v.split_once('-').unwrap_or((v, v));
                b.ports.push((from.parse().ok()?, to.parse().ok()?));
            }
            k if ["RA4", "RA6", "LA4", "LA6", "RPort", "IF"].iter().any(|x| k.starts_with(x)) => return None,
            _ => {}
        }
    }
    if b.profiles == 0 {
        b.profiles = DOMAIN | PRIVATE | PUBLIC;
    }
    (block && active && incoming && !b.program.is_empty() && (b.tcp || b.udp)).then_some(b)
}

/// "%ProgramFiles%\x" -> the path (an unknown variable stays)
fn expand(path: &str) -> String {
    match path.strip_prefix('%').and_then(|p| p.split_once('%')) {
        Some((var, rest)) => std::env::var(var).map_or_else(|_| path.to_string(), |v| v + rest),
        None => path.to_string(),
    }
}

/// The firewall as it is now.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    pub blocks: Vec<Block>,
    /// the kinds of the networks this PC is on, where the firewall is on
    pub profiles: u8,
}

impl State {
    /// "Block external access" is on: other devices are kept out because the user said so
    fn on_purpose(&self) -> bool {
        self.blocks.iter().any(|b| b.name == FW_RULE)
    }

    /// The kinds of the networks this PC is on from which `program` cannot be reached on `port` (0 = none).
    pub fn blocked(&self, program: &Path, transport: &str, port: u16) -> u8 {
        if self.on_purpose() {
            return 0;
        }
        let of = |b: &&Block| {
            b.program.eq_ignore_ascii_case(&program.display().to_string())
                && (if transport == "udp" { b.udp } else { b.tcp })
                && (b.ports.is_empty() || b.ports.iter().any(|(from, to)| (*from..=*to).contains(&port)))
        };
        self.blocks.iter().filter(of).fold(0, |all, b| all | b.profiles) & self.profiles
    }
}

/// What other devices cannot reach.
#[derive(Clone, Debug, PartialEq)]
pub struct Shut {
    /// the card's id ("" = one of the app's own servers)
    pub id: String,
    pub program: PathBuf,
    /// the kinds of the networks it is shut on; `part`: this PC is on others too, where it is not
    pub profiles: u8,
    pub part: bool,
}

impl Shut {
    /// the line on its block and in the settings
    pub fn text(&self) -> String {
        let text = tr("Windows Firewall blocks other devices");
        if !self.part {
            return text;
        }
        let kinds = [(DOMAIN, "domain networks"), (PRIVATE, "private networks"), (PUBLIC, "public networks")];
        let kinds: Vec<String> = kinds.iter().filter(|(k, _)| self.profiles & k != 0).map(|(_, t)| tr(t)).collect();
        format!("{text} ({})", kinds.join(", "))
    }
}

/// whether other devices may connect to a card (a WireGuard server has no address to listen on: it is open always)
pub fn open_to_others(ib: &Value) -> bool {
    match ib["type"].as_str().unwrap_or("") {
        "tun" => false,
        "wireguard" => true,
        _ => !crate::singbox::is_loopback_host(ib["host"].as_str().unwrap_or("")),
    }
}

/// The cards other devices may connect to and cannot. `programs`: what runs a card (the official Hysteria2 core
/// answers for an open Hysteria2 server, sing-box for the rest).
pub fn shut_cards(st: &State, cards: &[Value], sing_box: Option<&Path>, hysteria: Option<&Path>) -> Vec<Shut> {
    let mut out = vec![];
    for p in cards {
        let ib = &p["inbound"];
        if !open_to_others(ib) {
            continue;
        }
        let Some(program) = (if ib["type"] == "hysteria2" { hysteria } else { sing_box }) else { continue };
        let port = ib["port"].as_u64().and_then(|p| u16::try_from(p).ok()).unwrap_or(0);
        let on = crate::checks::transports(ib).iter().fold(0, |all, t| all | st.blocked(program, t, port));
        out.extend(shut(st, p["id"].as_str().unwrap_or(""), program, on));
    }
    out
}

/// One of the app's own servers (the web dashboard, the subscription) at `port` of `program`.
pub fn shut_server(st: &State, program: &Path, port: u16) -> Option<Shut> {
    shut(st, "", program, st.blocked(program, "tcp", port))
}

fn shut(st: &State, id: &str, program: &Path, profiles: u8) -> Option<Shut> {
    let part = profiles != st.profiles;
    (profiles != 0).then(|| Shut { id: id.into(), program: program.into(), profiles, part })
}

/// The commands for the elevated cmd.exe: the rules that block `programs` go (by name, for that program only), then
/// each program is let in on private and public networks, as Windows' own prompt does.
pub fn allow_commands(st: &State, programs: &[PathBuf]) -> Result<String, String> {
    let odd = |s: &str| s.chars().any(|c| "\"%^&|<>".contains(c));
    let mut cmds = vec![];
    for p in programs {
        let path = p.display().to_string();
        if odd(&path) {
            return Err(tr(
                "The program path contains special characters (\" % ^ & | < >), so the rule cannot be created. Move it to another folder",
            ));
        }
        let mut names: Vec<&str> = vec![ALLOW_RULE];
        for b in st.blocks.iter().filter(|b| b.program.eq_ignore_ascii_case(&path)) {
            // (a name cmd.exe would read as something else is left; `allow` then says the program is still blocked)
            if !odd(&b.name) && !names.contains(&b.name.as_str()) {
                names.push(&b.name);
            }
        }
        for n in names {
            cmds.push(format!(
                "netsh advfirewall firewall delete rule name=\"{n}\" dir=in program=\"{path}\" >nul 2>&1"
            ));
        }
        cmds.push(format!(
            "netsh advfirewall firewall add rule name=\"{ALLOW_RULE}\" dir=in action=allow program=\"{path}\" profile=private,public enable=yes"
        ));
    }
    Ok(cmds.join(" & "))
}

/// Ask for administrator rights (UAC) and let `programs` in.
pub fn allow(programs: &[PathBuf]) -> Result<String, String> {
    crate::platform::run_elevated(&allow_commands(&read(), programs)?)?;
    let now = read();
    let left = |b: &Block| programs.iter().any(|p| b.program.eq_ignore_ascii_case(&p.display().to_string()));
    if now.blocks.iter().any(left) {
        return Err(tr("A rule still blocks it: remove it in Windows Defender Firewall"));
    }
    Ok(tr("Other devices can connect now"))
}

/// The firewall now (nothing blocked where it cannot be read, and outside Windows). Takes a few milliseconds and runs
/// COM on the calling thread: call it from a thread of its own.
pub fn read() -> State {
    #[cfg(windows)]
    {
        let profiles = win::profiles();
        let blocks = if profiles == 0 { vec![] } else { win::rules().iter().filter_map(|r| parse(r)).collect() };
        State { blocks, profiles }
    }
    #[cfg(not(windows))]
    State::default()
}

#[cfg(windows)]
mod win {
    use windows_sys::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
    };
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_SZ, RegCloseKey, RegEnumValueW, RegOpenKeyExW,
    };
    use windows_sys::core::GUID;

    const RULES: &str = r"SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy\FirewallRules";

    /// every rule's text
    pub fn rules() -> Vec<String> {
        let path: Vec<u16> = RULES.encode_utf16().chain([0]).collect();
        let mut key: HKEY = std::ptr::null_mut();
        if unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, path.as_ptr(), 0, KEY_READ, &mut key) } != 0 {
            return vec![];
        }
        let mut out = vec![];
        let (mut name, mut data) = (vec![0u16; 16_384], vec![0u16; 32_768]);
        for i in 0.. {
            let (mut n, mut len, mut ty) = (name.len() as u32, (data.len() * 2) as u32, 0u32);
            let rc = unsafe {
                RegEnumValueW(
                    key,
                    i,
                    name.as_mut_ptr(),
                    &mut n,
                    std::ptr::null(),
                    &mut ty,
                    data.as_mut_ptr().cast(),
                    &mut len,
                )
            };
            match rc {
                0 if ty == REG_SZ => {
                    let text = String::from_utf16_lossy(&data[..len as usize / 2]);
                    out.push(text.trim_end_matches('\0').to_string());
                }
                // (another type, or longer than any rule: ERROR_MORE_DATA)
                0 | 234 => {}
                _ => break,
            }
        }
        unsafe { RegCloseKey(key) };
        out
    }

    /// The kinds of the networks in use whose firewall is on, from Windows' INetFwPolicy2 (called through its COM
    /// table: windows-sys has no COM wrappers).
    pub fn profiles() -> u8 {
        type Raw = *mut *const usize;
        unsafe fn slot<F: Copy>(obj: Raw, n: usize) -> F {
            unsafe { std::mem::transmute_copy(&*(*obj).add(n)) }
        }
        const CLSID_POLICY: GUID = GUID::from_u128(0xe2b3c97f_6ae1_41ac_817a_f6f92166d7dd);
        const IID_POLICY: GUID = GUID::from_u128(0x98325047_c671_4174_8d81_defcd3f03186);
        unsafe {
            let init = CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32);
            let mut obj: Raw = std::ptr::null_mut();
            let (mut now, mut on) = (0i32, 0u8);
            if CoCreateInstance(
                &CLSID_POLICY,
                std::ptr::null_mut(),
                CLSCTX_INPROC_SERVER,
                &IID_POLICY,
                &mut obj as *mut Raw as _,
            ) >= 0
                && !obj.is_null()
            {
                // (after IUnknown's 3 and IDispatch's 4: CurrentProfileTypes (7), FirewallEnabled of a profile (8))
                if slot::<unsafe extern "system" fn(Raw, *mut i32) -> i32>(obj, 7)(obj, &mut now) >= 0 {
                    for kind in [super::DOMAIN, super::PRIVATE, super::PUBLIC] {
                        let mut enabled = 0i16;
                        let ask = slot::<unsafe extern "system" fn(Raw, i32, *mut i16) -> i32>(obj, 8);
                        if now & i32::from(kind) != 0 && ask(obj, i32::from(kind), &mut enabled) >= 0 && enabled != 0 {
                            on |= kind;
                        }
                    }
                }
                slot::<unsafe extern "system" fn(Raw) -> u32>(obj, 2)(obj);
            }
            if init >= 0 {
                CoUninitialize();
            }
            on
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const APP: &str = r"C:\Users\u\engines\sing-box.exe";

    fn rule(more: &str) -> String {
        format!(
            r"v2.10|Action=Block|Active=TRUE|Dir=In|{more}|App=c:\users\u\engines\sing-box.exe|Name=sing-box.exe|Desc=x|"
        )
    }

    fn state(rules: &[String], profiles: u8) -> State {
        State { blocks: rules.iter().filter_map(|r| parse(r)).collect(), profiles }
    }

    #[test]
    fn a_refused_prompt_blocks_the_program() {
        let app = Path::new(APP);
        let st = state(&[rule("Protocol=17|Profile=Private|Profile=Public")], PUBLIC);
        assert_eq!((st.blocked(app, "udp", 1194), st.blocked(app, "tcp", 1194)), (PUBLIC, 0));
        assert_eq!(st.blocked(Path::new(r"C:\other\sing-box.exe"), "udp", 1194), 0);
        // no protocol, no profile: all of them
        assert_eq!(state(&[rule("X=1")], PRIVATE).blocked(app, "tcp", 1), PRIVATE);
        // for a network this PC is not on, or with the firewall off
        assert_eq!(state(&[rule("Protocol=6|Profile=Public")], PRIVATE).blocked(app, "tcp", 1), 0);
        assert_eq!(state(&[rule("Protocol=6")], 0).blocked(app, "tcp", 1), 0);
        // only some ports
        let st = state(&[rule("Protocol=6|LPort=80|LPort2_10=1000-2000")], PUBLIC);
        assert_eq!([80, 1500, 443].map(|p| st.blocked(app, "tcp", p)), [PUBLIC, PUBLIC, 0]);
    }

    #[test]
    fn other_rules_are_left_out() {
        for text in [
            rule("Protocol=6").replace("Block", "Allow"),
            rule("Protocol=6").replace("TRUE", "FALSE"),
            rule("Protocol=6").replace("Dir=In", "Dir=Out"),
            rule("Protocol=1"),
            rule("Protocol=6|RA4=203.0.113.0/24"),
            "v2.10|Action=Block|Active=TRUE|Dir=In|Protocol=6|LPort=445|Name=smb|".into(),
            String::new(),
        ] {
            assert_eq!(parse(&text), None, "{text}");
        }
        // our own "Block external access" is what the user wants
        let own = rule("Protocol=6").replace("Name=sing-box.exe", &format!("Name={FW_RULE}"));
        assert_eq!(state(&[own, rule("Protocol=6")], PUBLIC).blocked(Path::new(APP), "tcp", 1), 0);
    }

    #[test]
    fn only_cards_open_to_other_devices_are_shut() {
        let card = |id: &str, ib: Value| json!({"id": id, "name": id, "inbound": ib});
        let cards = [
            card("vpn", json!({"type": "openvpn", "host": "0.0.0.0", "port": 1194, "ovpn_network": "udp"})),
            card("vpn-tcp", json!({"type": "openvpn", "host": "0.0.0.0", "port": 1194, "ovpn_network": "tcp"})),
            card("own", json!({"type": "socks5", "host": "127.0.0.1", "port": 1080})),
            card("wg", json!({"type": "wireguard", "host": "127.0.0.1", "port": 51820})),
            card("tun", json!({"type": "tun"})),
            card("hy", json!({"type": "hysteria2", "host": "::", "port": 443})),
        ];
        let st = state(&[rule("Protocol=17|Profile=Public")], PUBLIC | PRIVATE);
        let shut = |hy: Option<&Path>| -> Vec<String> {
            shut_cards(&st, &cards, Some(Path::new(APP)), hy).into_iter().map(|s| s.id).collect()
        };
        assert_eq!(shut(Some(Path::new(r"C:\hysteria.exe"))), ["vpn", "wg"]);
        assert_eq!(shut(Some(Path::new(APP))), ["vpn", "wg", "hy"]);
        assert!(shut_cards(&st, &cards, None, None).is_empty());
        // (which networks, as this PC is on another kind too)
        let part = &shut_cards(&st, &cards, Some(Path::new(APP)), None)[0];
        assert!(part.part && part.text().contains('('), "{}", part.text());
    }

    #[test]
    fn allowing_takes_the_blocking_rules_away() {
        let st = state(&[rule("Protocol=6"), rule("Protocol=17")], PUBLIC);
        let cmds = allow_commands(&st, &[APP.into()]).unwrap();
        let cmds: Vec<&str> = cmds.split(" & ").collect();
        assert_eq!(cmds.len(), 3, "{cmds:?}");
        assert!(cmds[1].contains(&format!("delete rule name=\"sing-box.exe\" dir=in program=\"{APP}\"")), "{cmds:?}");
        assert!(cmds[2].contains("action=allow") && cmds[2].contains(APP), "{cmds:?}");
        assert!(allow_commands(&st, &[r"C:\a&b\x.exe".into()]).is_err());
        // a rule's name is not a way into the elevated command
        let bad = state(&[rule("Protocol=6").replace("Name=sing-box.exe", "Name=a\" & calc & \"")], PUBLIC);
        assert!(!allow_commands(&bad, &[APP.into()]).unwrap().contains("calc"));
    }

    /// the real firewall can be read without administrator rights
    #[cfg(windows)]
    #[test]
    fn the_rules_are_there() {
        assert!(win::rules().iter().any(|r| r.starts_with('v') && r.contains("|Action=")));
        read();
    }
}
