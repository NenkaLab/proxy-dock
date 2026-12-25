//! Direct line (the VMs that go out past a VPN), without a window: what the core says of them (controller.rs
//! `bypass_json`), the choices there are, and whether what is typed will do.

use std::net::{IpAddr, Ipv4Addr};

use routedock_core::{bypass::valid_name, i18n::tr};
use serde_json::{Value, json};

use super::Settings;

/// A setting here, for the page and the search in the settings.
pub struct Row {
    pub key: &'static str,
    label: &'static str,
    desc: &'static str,
    /// one of each VM's
    pub of_vm: bool,
    /// only on Windows
    pub windows: bool,
}

const fn row(key: &'static str, label: &'static str, desc: &'static str, of_vm: bool, windows: bool) -> Row {
    Row { key, label, desc, of_vm, windows }
}

pub const ROWS: [Row; 9] = [
    row("vm-mode", "How the VMs run", "If Fast (Hyper-V) keeps failing, choose Compatible (QEMU)", false, true),
    row(
        "vm-keep",
        "Keep the VMs running",
        "When off, a VM stops when the last card that uses it stops (it starts again in a few seconds)",
        false,
        false,
    ),
    row(
        "vm-add",
        "Add a VM",
        "Give it a name, then choose its network card and memory below and press Create. Each VM gets its own address.",
        false,
        false,
    ),
    row(
        "vm-on",
        "VM on",
        "On: the VM starts now and cards can use it.\nOff: the VM stops, and so do the cards that use it",
        true,
        false,
    ),
    row(
        "vm-auto",
        "Recover automatically",
        "When the VM stops reaching the internet, ask the router for an address again, then restart the VM (at most 3 times an hour). Cards that use it keep running",
        true,
        true,
    ),
    row("vm-card", "Network card", "The physical card the VM is connected to (wired or Wi-Fi)", true, false),
    row(
        "vm-memory",
        "Memory",
        "More memory keeps many connections at once steadier; it does not make it faster",
        true,
        false,
    ),
    row(
        "vm-speed",
        "Speed limit",
        "The most the VM's network card may carry, for all the cards that use it together. Keeps big downloads through this line from filling your internet connection; applied at once",
        true,
        true,
    ),
    row("vm-address", "Address", "From your router (DHCP), or a fixed one", true, false),
];

impl Row {
    /// its name and what it does
    pub fn texts(&self) -> (String, String) {
        (tr(self.label), tr(self.desc))
    }
}

/// The texts of the row `key`.
pub fn texts(key: &str) -> (String, String) {
    ROWS.iter().find(|r| r.key == key).map(Row::texts).unwrap_or_default()
}

/// What runs the VMs (Windows): what is chosen, or what one runs in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Auto,
    Fast,
    Compatible,
}

impl Mode {
    pub const ALL: [Mode; 3] = [Mode::Auto, Mode::Fast, Mode::Compatible];

    pub fn key(self) -> &'static str {
        match self {
            Mode::Auto => "auto",
            Mode::Fast => "hyper-v",
            Mode::Compatible => "qemu",
        }
    }

    fn read(v: &Value) -> Option<Mode> {
        Mode::ALL.into_iter().find(|m| v.as_str() == Some(m.key()))
    }

    pub fn name(self) -> String {
        match self {
            Mode::Auto => tr("Automatic"),
            Mode::Fast => tr("Fast (Hyper-V)"),
            Mode::Compatible => tr("Compatible (QEMU)"),
        }
    }
}

/// QEMU as it is on this PC.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Files {
    #[default]
    None,
    /// another version of RouteDock got them; they work
    Old,
    Ready,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Qemu {
    pub files: Files,
    /// the network driver it needs is installed, and where it is got
    pub npcap: bool,
    pub page: String,
    /// it is being downloaded
    pub getting: bool,
}

/// How a VM is, as the watchdog sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Good,
    Warn,
    Bad,
    Busy,
    Off,
}

/// address/prefix, gateway, DNS servers
pub type Address = [String; 3];

#[derive(Clone, Debug, PartialEq)]
pub struct Vm {
    pub name: String,
    pub label: String,
    pub adapter: String,
    pub memory: u64,
    /// 0: no limit
    pub mbps: u64,
    pub fixed: bool,
    pub address: Address,
    /// made, with the user's consent for its network card
    pub ready: bool,
    pub enabled: bool,
    pub running: bool,
    /// running cards that use it: nothing that needs it stopped can change
    pub in_use: bool,
    /// how many
    users: u64,
    pub auto_recover: bool,
    pub tone: Tone,
    /// its state in words, what it is doing (or why it stopped), the details in lines
    pub state: String,
    pub step: String,
    pub details: String,
    /// what it runs in now, where there is a choice
    pub runs_in: Option<Mode>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Vms {
    pub available: bool,
    /// why not
    pub reason: String,
    pub adapters: Vec<String>,
    pub memories: Vec<u64>,
    pub bandwidths: Vec<u64>,
    pub keep: bool,
    /// one is being made, started, stopped or removed (one at a time), and what is being done
    pub working: bool,
    pub progress: String,
    /// only here: the speed limit and the recovery
    pub windows: bool,
    pub items: Vec<Vm>,
    /// what is chosen to run the VMs, and what that comes to now
    pub mode: Mode,
    pub engine: Mode,
    /// what Hyper-V said when it could not make or start a VM
    pub failed: String,
    /// it failed before (a card's start says so at the card)
    pub fallback: bool,
    /// what is missing is QEMU's: told where it is got
    pub needs_qemu: bool,
    pub qemu: Qemu,
}

impl Vm {
    fn read(v: &Value) -> Vm {
        let s = |v: &Value| v.as_str().unwrap_or("").to_string();
        let h = &v["health"];
        let users = v["in_use"].as_u64().unwrap_or(0);
        Vm {
            name: s(&v["name"]),
            label: s(&v["label"]),
            adapter: s(&v["adapter"]),
            memory: v["memory_mb"].as_u64().unwrap_or(200),
            mbps: v["max_mbps"].as_u64().unwrap_or(0),
            fixed: v["ip_mode"] == "static",
            address: ["address", "gateway", "dns"].map(|k| s(&v[k])),
            ready: v["ready"] == true,
            enabled: v["enabled"] != false,
            running: v["running"] == true,
            in_use: users > 0,
            users,
            auto_recover: v["auto_recover"] != false,
            tone: match h["tone"].as_str() {
                Some("good") => Tone::Good,
                Some("warn") => Tone::Warn,
                Some("bad") => Tone::Bad,
                Some("busy") => Tone::Busy,
                _ => Tone::Off,
            },
            state: s(&h["state_text"]),
            step: s(&h["step"]),
            details: s(&h["details"]),
            runs_in: Mode::read(&v["engine"]),
        }
    }

    /// How it is, in one line (for the home page).
    pub fn short(&self) -> String {
        let text = match (self.ready, self.enabled, self.running) {
            (false, ..) => tr("not set up"),
            (_, false, _) => tr("Not running"),
            (.., true) => self.state.clone(),
            _ => tr("on · starts when a card needs it"),
        };
        // (the texts are the middle of a line elsewhere)
        let mut rest = text.chars();
        let text: String = rest.next().into_iter().flat_map(char::to_uppercase).chain(rest).collect();
        if self.users == 0 { text } else { format!("{text} · {} {}", tr("cards using it:"), self.users) }
    }

    /// What it is doing and its details, a line each.
    pub fn about(&self) -> String {
        let runs = self.runs_in.map(|m| tr("Runs in: {engine}").replace("{engine}", &m.name())).unwrap_or_default();
        [self.step.as_str(), &self.details, &runs].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n")
    }
}

impl Vms {
    /// What is wrong, to be told first: why no VM can run (what QEMU needs is told at QEMU), or what became of the last.
    pub fn trouble(&self) -> Option<String> {
        if !self.available && !self.reason.is_empty() && !self.needs_qemu {
            Some(self.reason.clone())
        } else {
            Some(&self.failed).filter(|f| !f.is_empty()).cloned()
        }
    }

    /// QEMU is told of: chosen, there already, or what "Automatic" could take instead.
    pub fn shows_qemu(&self) -> bool {
        self.windows
            && (self.mode == Mode::Compatible
                || self.qemu.files != Files::None
                || self.qemu.getting
                || (self.mode == Mode::Auto && (self.fallback || self.trouble().is_some())))
    }

    /// What the choice means.
    pub fn mode_text(&self) -> String {
        let hint = texts("vm-mode").1;
        match self.mode {
            Mode::Auto => {
                let about = tr("Fast (Hyper-V) where it works, otherwise Compatible (QEMU) once it is downloaded.");
                let now = tr("Now: {engine}").replace("{engine}", &self.engine.name());
                if self.available { format!("{about} {now}\n{hint}") } else { format!("{about}\n{hint}") }
            }
            Mode::Fast => format!("{}\n{hint}", tr("Built into Windows Pro and up, and the lightest")),
            Mode::Compatible => tr(
                "Works without Hyper-V, also on Windows Home. It needs an additional download, and uses more memory and processor time",
            ),
        }
    }

    pub fn get(&self, name: &str) -> Option<&Vm> {
        self.items.iter().find(|i| i.name == name)
    }

    /// The network cards to choose from for `vm`, and which it has: also one that is not there now.
    pub fn cards(&self, vm: &Vm) -> (Vec<String>, usize) {
        match self.adapters.iter().position(|a| *a == vm.adapter) {
            Some(i) => (self.adapters.clone(), i),
            None => (std::iter::once(&vm.adapter).chain(&self.adapters).cloned().collect(), 0),
        }
    }

    pub fn has_card(&self, vm: &Vm) -> bool {
        self.adapters.contains(&vm.adapter)
    }

    /// The name for a new VM out of what was typed, or what is wrong with it.
    pub fn new_name(&self, typed: &str) -> Result<String, String> {
        let name = typed.trim();
        if !valid_name(name) {
            Err(tr("A name: up to 24 letters, digits, spaces, - or _"))
        } else if self.get(name).is_some() {
            Err(tr("That name is already used"))
        } else {
            Ok(name.into())
        }
    }
}

impl Settings {
    pub fn vms(&self) -> Vms {
        let v = &self.core["bypass"];
        let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
        let list = |k: &str| v[k].as_array().cloned().unwrap_or_default();
        let numbers = |k: &str| list(k).iter().filter_map(Value::as_u64).collect();
        Vms {
            available: v["available"] == true,
            reason: s("reason"),
            adapters: list("adapters").iter().filter_map(|a| a.as_str().map(String::from)).collect(),
            memories: numbers("memories"),
            bandwidths: numbers("bandwidths"),
            keep: v["keep_running"] == true,
            working: v["working"] == true,
            progress: s("progress"),
            windows: self.core["windows"] == true,
            items: list("items").iter().map(Vm::read).collect(),
            mode: Mode::read(&v["mode"]).unwrap_or_default(),
            engine: Mode::read(&v["engine"]).unwrap_or(Mode::Fast),
            failed: s("failed"),
            fallback: v["fallback"] == true,
            needs_qemu: matches!(v["code"].as_str(), Some("files" | "npcap")),
            qemu: Qemu {
                files: match v["qemu"]["files"].as_str() {
                    Some("ready") => Files::Ready,
                    Some("old") => Files::Old,
                    _ => Files::None,
                },
                npcap: v["qemu"]["npcap"] == true,
                page: v["qemu"]["page"].as_str().unwrap_or("").into(),
                getting: v["qemu"]["getting"] == true,
            },
        }
    }
}

/// The amounts to choose from and which is chosen: `now` too when it is none of them.
pub fn amounts(all: &[u64], now: u64) -> (Vec<u64>, usize) {
    let mut all = all.to_vec();
    let at = all.iter().position(|a| *a == now).unwrap_or_else(|| {
        // (0, no limit, stays the first)
        let at = all.iter().position(|a| *a > now).unwrap_or(all.len());
        all.insert(at, now);
        at
    });
    (all, at)
}

/// Whether a fixed address will do, as the core checks it (controller.rs `check_static`): the box that is wrong and
/// what it should be.
pub fn check_address(address: &Address) -> Result<(), (usize, String)> {
    let [cidr, gateway, dns] = address.each_ref().map(|s| s.trim());
    let wrong = || (0, tr("Address: like 192.168.0.50/24"));
    let (ip, prefix) = cidr.split_once('/').ok_or_else(wrong)?;
    let ip: Ipv4Addr = ip.parse().map_err(|_| wrong())?;
    let prefix: u32 = prefix.parse().ok().filter(|p| (1..=32).contains(p)).ok_or_else(wrong)?;
    let gateway: Ipv4Addr = gateway.parse().map_err(|_| (1, tr("Gateway: like 192.168.0.1")))?;
    let mask = u32::MAX << (32 - prefix);
    if u32::from(ip) & mask != u32::from(gateway) & mask {
        return Err((1, tr("The gateway must be in the address's network")));
    }
    let mut dns = dns.split([',', ' ']).filter(|d| !d.is_empty()).peekable();
    if dns.peek().is_none() || dns.any(|d| d.parse::<IpAddr>().is_err()) {
        return Err((2, tr("DNS servers: addresses like 1.1.1.1, 8.8.8.8")));
    }
    Ok(())
}

pub fn set_address(name: &str, fixed: bool, address: &Address) -> Value {
    let [address, gateway, dns] = address;
    json!({"cmd": "bypass_set", "name": name, "ip_mode": if fixed { "static" } else { "dhcp" },
        "address": address, "gateway": gateway, "dns": dns})
}

/// What making a VM means, to agree to ("bypass_consent"), a paragraph each.
pub fn consent_text(v: &Value) -> Vec<String> {
    let text = if v["engine"] == Mode::Compatible.key() {
        tr(
            "RouteDock will run a small virtual machine on this PC in QEMU (memory: {memory} MB, and QEMU's own on top) and connect it to the network card {adapter} through Npcap.\n\n• The traffic of the blocks that use this exit does not go through the VPN running on this PC: it leaves straight through your real internet line. The sites you reach and your internet provider see your real IP address, and the VPN's kill switch and DNS protection do not apply to it.\n• It gets an IP address of its own from your router, and shares the network card's MAC address. If your provider gives only one address per line, it may not get one.\n• With a company or school VPN, getting around it like this may break their rules.\n\nYou are responsible for what follows from allowing this (your real IP address being seen, breaking a policy, network problems and the like). RouteDock does not protect the traffic that leaves through this exit.",
        )
    } else {
        tr(
            "RouteDock will create a small virtual machine on this PC (memory: {memory} MB) and connect it directly to the network card {adapter}.\n\n• The traffic of the blocks that use this exit does not go through the VPN running on this PC: it leaves straight through your real internet line. The sites you reach and your internet provider see your real IP address, and the VPN's kill switch and DNS protection do not apply to it.\n• Your router sees it as a new device (its own MAC and IP address). If your provider gives only one address per line, it may not get one.\n• While it is being set up the network may drop for a moment, and Windows asks for administrator permission.\n• With a company or school VPN, getting around it like this may break their rules.\n\nYou are responsible for what follows from allowing this (your real IP address being seen, breaking a policy, network problems and the like). RouteDock does not protect the traffic that leaves through this exit.",
        )
    };
    text.replace("{memory}", &v["memory_mb"].as_u64().unwrap_or(200).to_string())
        .replace("{adapter}", v["adapter"].as_str().unwrap_or("?"))
        .lines()
        .filter(|l| !l.is_empty())
        .map(String::from)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn from_core() -> Vms {
        let mut s = Settings::default();
        s.read(&json!({"values": {}, "windows": true, "bypass": {"available": true, "adapters": ["Ethernet"],
            "memories": [200, 512], "bandwidths": [0, 10, 50], "items": [
                {"name": "a", "adapter": "Ethernet", "in_use": 2, "health": {"tone": "good", "step": "", "details": "x\ny"}},
                {"name": "b", "adapter": "Gone", "ip_mode": "static", "address": "10.0.0.2/8"}]}}));
        s.vms()
    }

    #[test]
    fn a_card_no_longer_there_stays_chosen() {
        let v = from_core();
        assert_eq!(v.cards(&v.items[0]), (vec!["Ethernet".into()], 0));
        assert_eq!(v.cards(&v.items[1]), (vec!["Gone".into(), "Ethernet".into()], 0));
        assert!(v.has_card(&v.items[0]) && !v.has_card(&v.items[1]));
        assert!(v.items[0].short().ends_with(" 2") && !v.items[1].short().is_empty());
        assert!(v.items[0].in_use && v.items[0].about() == "x\ny" && v.items[1].fixed);
    }

    #[test]
    fn qemu_is_told_of_where_it_helps() {
        // (the language is the whole process's, and other tests set it too: always to this one)
        routedock_core::i18n::apply(&json!({"language": "ko"}));
        let vms = |more: Value| {
            let mut v = json!({"available": true, "mode": "auto", "engine": "hyper-v"});
            more.as_object().unwrap().iter().for_each(|(k, x)| v[k] = x.clone());
            let mut s = Settings::default();
            s.read(&json!({"values": {}, "windows": true, "bypass": v}));
            s.vms()
        };
        let well = vms(json!({}));
        assert!(!well.shows_qemu() && well.trouble().is_none());
        // (what runs the VMs now is said only when something can)
        let now = tr("Now: {engine}").replace("{engine}", &Mode::Fast.name());
        assert!(well.mode_text().contains(&now));
        assert!(!vms(json!({"available": false, "reason": "Home", "code": "edition"})).mode_text().contains(&now));
        // Hyper-V cannot run, or could not make a VM: "Automatic" offers it, "Fast" does not
        let home = json!({"available": false, "reason": "Home", "code": "edition"});
        assert!(vms(home.clone()).shows_qemu() && vms(home).trouble() == Some("Home".into()));
        assert!(vms(json!({"failed": "switch"})).shows_qemu());
        assert!(vms(json!({"fallback": true})).shows_qemu());
        let fast = vms(json!({"failed": "switch", "mode": "hyper-v"}));
        assert!(!fast.shows_qemu() && fast.trouble() == Some("switch".into()));
        // chosen: what it needs is told there, not as something wrong
        let chosen = vms(json!({"available": false, "reason": "none", "code": "files", "mode": "qemu"}));
        assert!(chosen.shows_qemu() && chosen.trouble().is_none());
        assert!(vms(json!({"mode": "hyper-v", "qemu": {"files": "ready"}})).shows_qemu());
    }

    #[test]
    fn a_new_name_is_free_and_simple() {
        let v = from_core();
        assert_eq!(v.new_name(" work 1 "), Ok("work 1".into()));
        assert!(v.new_name("a").is_err() && v.new_name("").is_err() && v.new_name("x/y").is_err());
    }

    #[test]
    fn an_amount_of_its_own_is_among_the_choices() {
        assert_eq!(amounts(&[0, 10, 50], 10), (vec![0, 10, 50], 1));
        assert_eq!(amounts(&[0, 10, 50], 20), (vec![0, 10, 20, 50], 2));
        assert_eq!(amounts(&[0, 10], 99), (vec![0, 10, 99], 2));
    }

    #[test]
    fn a_fixed_address_is_checked_as_the_core_does() {
        let check = |a: &str, g: &str, d: &str| check_address(&[a, g, d].map(String::from)).map_err(|(i, _)| i);
        assert_eq!(check("192.168.0.50/24", " 192.168.0.1 ", "1.1.1.1, 8.8.8.8"), Ok(()));
        assert_eq!(check("192.168.0.50", "192.168.0.1", "1.1.1.1"), Err(0));
        assert_eq!(check("192.168.0.50/0", "192.168.0.1", "1.1.1.1"), Err(0));
        assert_eq!(check("192.168.0.50/24", "192.168.1.1", "1.1.1.1"), Err(1));
        assert_eq!(check("192.168.0.50/24", "192.168.0.1", ","), Err(2));
        assert_eq!(check("192.168.0.50/24", "192.168.0.1", "dns"), Err(2));
    }

    #[test]
    fn what_is_agreed_to_names_the_card() {
        routedock_core::i18n::apply(&json!({"language": "ko"}));
        let text = consent_text(&json!({"adapter": "Ethernet 2", "memory_mb": 512}));
        assert!(text.len() == 6 && text[0].contains("Ethernet 2") && text[0].contains("512"));
        assert!(!text[0].starts_with("RouteDock will"), "not translated");
        let qemu = consent_text(&json!({"adapter": "Ethernet 2", "memory_mb": 512, "engine": "qemu"}));
        assert!(qemu.len() == 5 && qemu[0].contains("QEMU") && qemu[0].contains("Ethernet 2"));
    }
}
