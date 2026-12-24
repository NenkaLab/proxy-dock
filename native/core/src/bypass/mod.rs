//! VPN bypass: a block can leave outside a VPN that runs on the whole PC, through a tiny Linux VM whose network card
//! is bridged to a physical one (Hyper-V External switch). The VM's traffic never passes the host's IP stack, so
//! the VPN's routes and its kill switch do not see it. The guest is built by `tools/build_bypass_image.py`
//! (`native/bypass-guest`).
//!
//! * An outbound's `interface` says where it leaves: `@bypass` = the shared VM, `@bypass:<name>` = a VM of its own
//!   (several outbounds may share a named one). Nothing else in the settings changes.
//! * `bypass.json` (settings folder): the VMs ("instances") with their network card, memory, address and the
//!   user's consent; see [`Store`].
//! * Hyper-V needs administrator rights: [`helper`] runs elevated (UAC once per run of RouteDock), creates and
//!   starts the VMs and relays 127.0.0.1 ports to them over Hyper-V sockets. [`hub`] is RouteDock's side.
//! * A card's sing-box reaches its VM as a `socks` outbound (UDP over TCP) on that port, with an account the VM
//!   asks for, so no other program on the PC can use the way out.
//! * Where Hyper-V does not work ([`check`] says why) the VMs run in QEMU instead ([`qemu`]) once the user has
//!   downloaded it in the settings, or always if they choose so ([`Mode`]).

#[cfg(windows)]
mod guest;
pub mod health;
pub mod helper;
pub mod hub;
#[cfg(windows)]
pub mod hvsock;
#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(windows)]
pub mod npcap;
#[cfg(windows)]
mod pump;
#[cfg(windows)]
pub mod qemu;

use crate::i18n::tr;
use crate::sync::Locked;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Mutex;

/// what an outbound's `interface` starts with when it leaves through a bypass VM
pub const IFACE: &str = "@bypass";
pub const MIN_MEMORY_MB: u32 = 200;
pub const MAX_MEMORY_MB: u32 = 2048;
pub const DEFAULT_MEMORY_MB: u32 = 200;
/// the speed limits offered for a VM's network card, Mbps (0 = none; Windows: Hyper-V's maximum bandwidth)
pub const BANDWIDTH_MBPS: [u32; 8] = [0, 10, 20, 50, 100, 200, 500, 1000];
pub const MAX_MBPS: u32 = 100_000;
/// Hyper-V socket ports of pd-agent in the VM
pub const CONTROL_PORT: u32 = 20548;
pub const DATA_PORT: u32 = 20549;
/// the guest of this RouteDock's release (`tools/build_bypass_image.py`): Windows a Hyper-V disk in a zip, macOS
/// (Apple silicon) kernel + initramfs + squashfs in a zip; Linux needs none
pub const IMAGE_NAME: &str = "routedock-bypass-x64.vhdx";
pub const IMAGE_ZIP: &str =
    if cfg!(target_os = "macos") { "routedock-bypass-arm64.zip" } else { "routedock-bypass-x64.zip" };

/// QEMU for Windows and its guest, the release files the settings download
pub const QEMU_ZIP: &str = "routedock-qemu-x64.zip";
pub const QEMU_GUEST_ZIP: &str = "routedock-bypass-qemu-x64.zip";

/// What runs a VM (on Windows; elsewhere there is one way, which goes by the first name).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Engine {
    #[default]
    HyperV,
    Qemu,
}

impl Engine {
    pub fn of(key: &str) -> Engine {
        if cfg!(windows) && key == "qemu" { Engine::Qemu } else { Engine::HyperV }
    }

    pub fn key(self) -> &'static str {
        match self {
            Engine::HyperV => "hyper-v",
            Engine::Qemu => "qemu",
        }
    }
}

/// The user's choice of it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    /// Hyper-V; where it does not work QEMU, once the user has downloaded it
    #[default]
    Auto,
    HyperV,
    Qemu,
}

impl Mode {
    pub const ALL: [Mode; 3] = [Mode::Auto, Mode::HyperV, Mode::Qemu];

    pub fn of(key: &str) -> Mode {
        Mode::ALL.into_iter().find(|m| cfg!(windows) && m.key() == key).unwrap_or_default()
    }

    pub fn key(self) -> &'static str {
        match self {
            Mode::Auto => "auto",
            Mode::HyperV => "hyper-v",
            Mode::Qemu => "qemu",
        }
    }
}

/// the instance an `interface` value names: "" = the shared VM, None = not a bypass
pub fn instance_of(iface: &str) -> Option<String> {
    if iface == IFACE {
        return Some(String::new());
    }
    iface.strip_prefix(IFACE).and_then(|r| r.strip_prefix(':')).map(|n| n.trim().to_string())
}

/// the `interface` value for an instance
pub fn iface_for(name: &str) -> String {
    if name.is_empty() { IFACE.to_string() } else { format!("{IFACE}:{name}") }
}

/// the sing-box outbound tag of an instance
pub fn tag_for(name: &str) -> String {
    if name.is_empty() { "bypass".into() } else { format!("bypass:{name}") }
}

/// how the UI names an instance
pub fn label(name: &str) -> String {
    if name.is_empty() { tr("shared") } else { name.to_string() }
}

/// The instances a card's blocks leave through, sorted, each once (every `interface` anywhere in its outbound tree
/// and its router targets).
pub fn instances_in(proxy: &Value) -> Vec<String> {
    fn walk(v: &Value, out: &mut Vec<String>) {
        match v {
            Value::Object(m) => {
                if let Some(n) = m.get("interface").and_then(Value::as_str).and_then(instance_of) {
                    out.push(n);
                }
                m.values().for_each(|x| walk(x, out));
            }
            Value::Array(a) => a.iter().for_each(|x| walk(x, out)),
            _ => {}
        }
    }
    let mut out = vec![];
    walk(&proxy["outbound"], &mut out);
    walk(&proxy["routes"], &mut out);
    out.sort();
    out.dedup();
    out
}

/// an instance name the user typed: 1-24 letters, digits, spaces, '-' or '_' (it becomes part of the VM's name)
pub fn valid_name(name: &str) -> bool {
    let n = name.trim();
    !n.is_empty()
        && n.chars().count() <= 24
        && n == name
        && n.chars().all(|c| c.is_alphanumeric() || c == ' ' || c == '-' || c == '_')
}

/// the Hyper-V VM of an instance
pub fn vm_name(name: &str) -> String {
    if name.is_empty() { "ProxyDock Bypass".into() } else { format!("ProxyDock Bypass - {name}") }
}

/// The user said yes to the warning for this instance on this network card (asked again when the card changes).
#[derive(Clone, Debug, PartialEq)]
pub struct Consent {
    pub time: i64,
    pub adapter: String,
}

/// One bypass VM.
#[derive(Clone, Debug, PartialEq)]
pub struct Instance {
    /// "" = the shared one
    pub name: String,
    /// the physical network card it is bridged to (Windows' name, e.g. "Wi-Fi")
    pub adapter: String,
    pub memory_mb: u32,
    /// "dhcp" or "static"
    pub ip_mode: String,
    /// static: "192.168.0.50/24", the gateway and DNS servers (comma separated)
    pub address: String,
    pub gateway: String,
    pub dns: String,
    pub consent: Option<Consent>,
    /// there is a VM for it in Hyper-V (QEMU needs none made)
    pub made: bool,
    /// the user's on/off switch: off = the VM is stopped and no card may use it
    pub enabled: bool,
    /// the watchdog may ask for the address again and restart the VM when it stops working ([`health`])
    pub auto_recover: bool,
    /// the most its network card may carry, Mbps (0 = no limit; Windows only)
    pub max_mbps: u32,
}

impl Instance {
    pub fn new(name: &str, adapter: &str) -> Instance {
        Instance {
            name: name.into(),
            adapter: adapter.into(),
            memory_mb: DEFAULT_MEMORY_MB,
            ip_mode: "dhcp".into(),
            address: String::new(),
            gateway: String::new(),
            dns: String::new(),
            consent: None,
            made: false,
            enabled: true,
            auto_recover: true,
            max_mbps: 0,
        }
    }

    /// prepared with the user's consent for its current network card
    pub fn consented(&self) -> bool {
        self.consent.as_ref().is_some_and(|c| c.adapter == self.adapter && !self.adapter.is_empty())
    }

    /// `consented`, and there is what `engine` starts
    pub fn ready(&self, engine: Engine) -> bool {
        self.consented() && (self.made || engine == Engine::Qemu || !cfg!(windows))
    }

    /// pd-agent's `net` request
    pub fn net_request(&self) -> Value {
        if self.ip_mode == "static" {
            let dns: Vec<&str> = self.dns.split([',', ' ']).map(str::trim).filter(|s| !s.is_empty()).collect();
            json!({"op": "net", "mode": "static", "address": self.address, "gateway": self.gateway, "dns": dns})
        } else {
            json!({"op": "net", "mode": "dhcp"})
        }
    }

    fn to_json(&self) -> Value {
        let mut v = json!({
            "name": self.name, "adapter": self.adapter, "memory_mb": self.memory_mb, "ip_mode": self.ip_mode,
            "address": self.address, "gateway": self.gateway, "dns": self.dns, "enabled": self.enabled,
            "auto_recover": self.auto_recover, "max_mbps": self.max_mbps, "made": self.made,
        });
        if let Some(c) = &self.consent {
            v["consent"] = json!({"time": c.time, "adapter": c.adapter});
        }
        v
    }

    fn from_json(v: &Value) -> Option<Instance> {
        let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").trim().to_string();
        let name = s("name");
        if !name.is_empty() && !valid_name(&name) {
            return None;
        }
        let mem = v.get("memory_mb").and_then(Value::as_u64).unwrap_or(DEFAULT_MEMORY_MB as u64);
        let consent = v.get("consent").and_then(|c| {
            Some(Consent { time: c.get("time")?.as_i64()?, adapter: c.get("adapter")?.as_str()?.to_string() })
        });
        Some(Instance {
            name,
            adapter: s("adapter"),
            memory_mb: clamp_memory(mem as u32),
            ip_mode: if s("ip_mode") == "static" { "static".into() } else { "dhcp".into() },
            address: s("address"),
            gateway: s("gateway"),
            dns: s("dns"),
            // (before there was QEMU, agreed to meant made)
            made: v.get("made").and_then(Value::as_bool).unwrap_or(consent.is_some()),
            consent,
            enabled: v.get("enabled").and_then(Value::as_bool).unwrap_or(true),
            auto_recover: v.get("auto_recover").and_then(Value::as_bool).unwrap_or(true),
            max_mbps: v.get("max_mbps").and_then(Value::as_u64).unwrap_or(0).min(MAX_MBPS as u64) as u32,
        })
    }
}

/// memory in MB as Hyper-V takes it: a multiple of 2, MIN..MAX
pub fn clamp_memory(mb: u32) -> u32 {
    mb.clamp(MIN_MEMORY_MB, MAX_MEMORY_MB).div_ceil(2) * 2
}

/// `bypass.json`: the instances (the shared one first) and whether VMs keep running while no card uses them.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Store {
    pub instances: Vec<Instance>,
    pub keep_running: bool,
    pub mode: Mode,
    /// "Automatic" found that Hyper-V does not work here: QEMU is used while it is there, until a VM is made anew
    pub fallback: bool,
}

pub fn store_path() -> PathBuf {
    crate::paths::app_dir().join("bypass.json")
}

/// where the image and the VMs' disks live: next to the settings, unless ROUTEDOCK_BYPASS_DIR says otherwise
pub fn data_dir() -> PathBuf {
    match std::env::var_os("ROUTEDOCK_BYPASS_DIR") {
        Some(p) if !p.is_empty() => PathBuf::from(p),
        _ => {
            let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(crate::paths::app_dir);
            if std::env::var_os("ROUTEDOCK_HOME").is_some_and(|p| !p.is_empty()) {
                crate::paths::app_dir().join("bypass")
            } else {
                // (made under the app's previous name: the VMs' disks stay where the VMs look for them)
                let old = base.join(crate::paths::PREVIOUS_APP_ID).join("bypass");
                if old.is_dir() { old } else { base.join(crate::paths::APP_ID).join("bypass") }
            }
        }
    }
}

impl Store {
    pub fn load() -> Store {
        let text = std::fs::read_to_string(store_path()).unwrap_or_default();
        Store::parse(&text)
    }

    pub fn parse(text: &str) -> Store {
        let v: Value = serde_json::from_str(text).unwrap_or(Value::Null);
        let mut instances: Vec<Instance> = vec![];
        for i in v.get("instances").and_then(Value::as_array).into_iter().flatten().filter_map(Instance::from_json) {
            if !instances.iter().any(|x| x.name == i.name) {
                instances.push(i);
            }
        }
        instances.sort_by_key(|i| (!i.name.is_empty(), i.name.to_lowercase()));
        Store {
            instances,
            keep_running: v.get("keep_running").and_then(Value::as_bool).unwrap_or(false),
            mode: Mode::of(v.get("mode").and_then(Value::as_str).unwrap_or("")),
            fallback: v.get("fallback") == Some(&json!(true)),
        }
    }

    pub fn to_text(&self) -> String {
        let mut v = json!({
            "instances": self.instances.iter().map(Instance::to_json).collect::<Vec<_>>(),
            "keep_running": self.keep_running,
        });
        if self.mode != Mode::default() {
            v["mode"] = json!(self.mode.key());
        }
        if self.fallback {
            v["fallback"] = json!(true);
        }
        serde_json::to_string_pretty(&v).unwrap_or_default() + "\n"
    }

    pub fn save(&self) -> std::io::Result<()> {
        let p = store_path();
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d)?;
        }
        let tmp = p.with_extension("json.tmp");
        std::fs::write(&tmp, self.to_text())?;
        std::fs::rename(&tmp, &p)
    }

    pub fn get(&self, name: &str) -> Option<&Instance> {
        self.instances.iter().find(|i| i.name == name)
    }

    /// add or replace (by name)
    pub fn put(&mut self, inst: Instance) {
        match self.instances.iter_mut().find(|i| i.name == inst.name) {
            Some(i) => *i = inst,
            None => self.instances.push(inst),
        }
        self.instances.sort_by_key(|i| (!i.name.is_empty(), i.name.to_lowercase()));
    }

    pub fn remove(&mut self, name: &str) {
        self.instances.retain(|i| i.name != name);
    }
}

/// Why the VMs cannot run on this PC.
#[derive(Clone, Debug, PartialEq)]
pub struct Trouble {
    /// "edition", "missing", "service", "firmware", "hypervisor" (Hyper-V); "npcap", "files" (QEMU); "other"
    pub code: &'static str,
    /// what it is and what to do about it
    pub text: String,
}

/// Can this PC run the bypass VM? Err = why not (shown next to the choice and in the settings).
pub fn availability() -> Result<(), String> {
    check().map(|_| ()).map_err(|t| t.text)
}

/// What would run the next VM, as the user chose and this PC can.
pub fn check() -> Result<Engine, Trouble> {
    #[cfg(windows)]
    let r = {
        let store = Store::load();
        choose(store.mode, store.fallback, hyper_v(), qemu_trouble())
            .map_err(|(code, text)| Trouble { code, text: tr(text) })
    };
    #[cfg(not(windows))]
    let r = elsewhere().map(|()| Engine::HyperV).map_err(|text| Trouble { code: "other", text });
    if let Ok(e) = &r {
        *LAST.locked() = Some(*e);
    }
    r
}

static LAST: Mutex<Option<Engine>> = Mutex::new(None);

/// What [`check`] said last, without looking again (it asks Windows' service manager).
pub fn likely() -> Engine {
    let store = Store::load();
    match store.mode {
        Mode::HyperV => Engine::HyperV,
        Mode::Qemu => Engine::Qemu,
        Mode::Auto => (*LAST.locked()).unwrap_or(if store.fallback { Engine::Qemu } else { Engine::HyperV }),
    }
}

#[cfg(windows)]
type Why = (&'static str, &'static str);

/// `fallback`: Hyper-V looked well but failed before.
#[cfg(windows)]
fn choose(mode: Mode, fallback: bool, hyper_v: Option<Why>, qemu: Option<Why>) -> Result<Engine, Why> {
    match (mode, hyper_v, qemu) {
        (Mode::Qemu, _, None) => Ok(Engine::Qemu),
        (Mode::Qemu, _, Some(why)) => Err(why),
        (Mode::Auto, None, None) if fallback => Ok(Engine::Qemu),
        (_, None, _) => Ok(Engine::HyperV),
        (Mode::Auto, Some(_), None) => Ok(Engine::Qemu),
        (_, Some(why), _) => Err(why),
    }
}

/// what QEMU still needs
#[cfg(windows)]
pub fn qemu_trouble() -> Option<Why> {
    if !qemu::ready(&data_dir()) {
        Some(("files", "QEMU is not downloaded yet"))
    } else if !npcap::installed() {
        Some(("npcap", "Npcap is not installed. QEMU needs it to reach the network card directly"))
    } else {
        None
    }
}

/// What is wrong with Hyper-V, as far as it shows without administrator rights.
#[cfg(windows)]
pub fn hyper_v() -> Option<Why> {
    // the Hyper-V service is there and running (Windows Pro / Enterprise / Education with Hyper-V on)
    let out = std::process::Command::new("sc.exe").args(["query", "vmms"]).creation_flags_hidden().output();
    let (there, running) = out.map_or((false, false), |o| {
        let text = String::from_utf8_lossy(&o.stdout);
        (o.status.success() && text.contains("STATE"), text.contains("RUNNING"))
    });
    // SAFETY: only asks about the processor
    let firmware = unsafe {
        use windows_sys::Win32::System::Threading::{IsProcessorFeaturePresent, PF_VIRT_FIRMWARE_ENABLED};
        IsProcessorFeaturePresent(PF_VIRT_FIRMWARE_ENABLED) != 0
    };
    hyper_v_trouble(&edition(), there, running, hypervisor(), firmware)
}

/// Windows' name for its edition ("Professional", "Core", ...)
#[cfg(windows)]
fn edition() -> String {
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (key, value) = (wide(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion"), wide("EditionID"));
    let mut buf = [0u16; 64];
    let mut len = std::mem::size_of_val(&buf) as u32;
    // SAFETY: `len` is the buffer's size in bytes; what is written ends with a NUL
    let rc = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buf.as_mut_ptr().cast(),
            &mut len,
        )
    };
    let n = if rc == 0 { buf.iter().position(|c| *c == 0).unwrap_or(0) } else { 0 };
    String::from_utf16_lossy(&buf[..n])
}

/// a hypervisor runs under Windows (Hyper-V's own, once it is on)
#[cfg(all(windows, target_arch = "x86_64"))]
fn hypervisor() -> bool {
    std::arch::x86_64::__cpuid(1).ecx & (1 << 31) != 0
}

#[cfg(all(windows, not(target_arch = "x86_64")))]
fn hypervisor() -> bool {
    true
}

/// `firmware`: virtualization is on in the BIOS/UEFI (Windows tells it only while no hypervisor runs).
#[cfg(windows)]
fn hyper_v_trouble(edition: &str, there: bool, running: bool, hypervisor: bool, firmware: bool) -> Option<Why> {
    if !there && edition.starts_with("Core") {
        // (Windows calls Home "Core")
        Some(("edition", "This is Windows Home, which has no Hyper-V (it needs Windows Pro, Enterprise or Education)"))
    } else if !hypervisor && !firmware {
        Some((
            "firmware",
            "Virtualization is turned off in this PC's firmware (BIOS/UEFI). Turn on Intel VT-x or AMD-V (SVM) there, then start the PC again",
        ))
    } else if !there {
        Some((
            "missing",
            "Hyper-V is not installed. Open \"Turn Windows features on or off\", turn on Hyper-V and restart the PC",
        ))
    } else if !hypervisor {
        Some((
            "hypervisor",
            "Hyper-V is installed, but its hypervisor is not running. Restart the PC; if that does not help, run \"bcdedit /set hypervisorlaunchtype auto\" as administrator and restart again",
        ))
    } else if !running {
        Some((
            "service",
            "Hyper-V's service (Hyper-V Virtual Machine Management) is not running. Restart the PC, or start it in Windows' Services",
        ))
    } else {
        None
    }
}

#[cfg(not(windows))]
fn elsewhere() -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        // network namespaces need `ip` (iproute2); the helper runs as root through pkexec
        if std::process::Command::new("ip").arg("-V").output().is_err() {
            return Err(tr("The ip command (iproute2) was not found"));
        }
        if crate::singbox::find_bundled(crate::singbox::EXE).is_none() {
            return Err(tr("sing-box was not found"));
        }
        Ok(())
    }
    #[cfg(target_os = "macos")]
    {
        // Virtualization.framework with a Linux guest: Apple silicon (the guest is built for arm64)
        if !cfg!(target_arch = "aarch64") {
            return Err(tr("Only on Macs with Apple silicon"));
        }
        Ok(())
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        Err(tr("Not on this system"))
    }
}

/// `Command` without a console window (Windows)
pub trait Hidden {
    fn creation_flags_hidden(&mut self) -> &mut Self;
}

impl Hidden for std::process::Command {
    fn creation_flags_hidden(&mut self) -> &mut Self {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            self.creation_flags(0x0800_0000);
        }
        self
    }
}

/// The PC's physical network cards a VM can be bridged to (Windows' names), wired and wireless.
pub fn physical_adapters() -> Vec<String> {
    #[cfg(windows)]
    {
        let script = "Get-NetAdapter -Physical | Where-Object { $_.Status -ne 'Not Present' } | Sort-Object Name | ForEach-Object { $_.Name }";
        let Ok(out) = helper::powershell(script) else { return vec![] };
        out.lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect()
    }
    #[cfg(target_os = "linux")]
    {
        linux::physical_adapters()
    }
    #[cfg(target_os = "macos")]
    {
        macos::physical_adapters()
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        vec![]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interface_values() {
        assert_eq!(instance_of("@bypass").as_deref(), Some(""));
        assert_eq!(instance_of("@bypass:game").as_deref(), Some("game"));
        assert_eq!(instance_of("@bypassx"), None);
        assert_eq!(instance_of("Wi-Fi"), None);
        assert_eq!(iface_for(""), "@bypass");
        assert_eq!(iface_for("game"), "@bypass:game");
        assert_eq!(tag_for(""), "bypass");
    }

    #[test]
    fn instances_of_a_card() {
        let p = json!({
            "outbound": {"type": "socks5", "interface": "", "via": {"type": "hysteria2", "interface": "@bypass:b"}},
            "routes": [{"outbound": {"type": "direct", "interface": "@bypass"}},
                       {"outbound": {"type": "group", "members": [{"outbound": {"interface": "@bypass:b"}}]}}],
        });
        assert_eq!(instances_in(&p), ["", "b"]);
        assert!(instances_in(&json!({"outbound": {"type": "direct", "interface": "Wi-Fi"}})).is_empty());
    }

    #[test]
    fn names_and_memory() {
        assert!(valid_name("game 1"));
        assert!(valid_name("게임"));
        assert!(!valid_name(""));
        assert!(!valid_name(" x"));
        assert!(!valid_name("a'b"));
        assert!(!valid_name(&"x".repeat(25)));
        assert_eq!(clamp_memory(100), 200);
        assert_eq!(clamp_memory(257), 258);
        assert_eq!(clamp_memory(99999), 2048);
    }

    #[test]
    fn the_choice_is_kept() {
        assert_eq!(Store::parse("{}").mode, Mode::Auto);
        assert!(!Store::default().to_text().contains("mode"));
        for mode in Mode::ALL {
            let s = Store { mode, fallback: true, ..Default::default() };
            assert_eq!(Store::parse(&s.to_text()).mode, if cfg!(windows) { mode } else { Mode::Auto });
            assert!(Store::parse(&s.to_text()).fallback);
        }
        assert_eq!((Mode::of("something else"), Engine::of("something else")), (Mode::Auto, Engine::HyperV));
    }

    #[test]
    fn a_vm_agreed_to_before_there_was_qemu_is_made() {
        let at = |more: &str| {
            let text = format!(r#"{{"instances": [{{"name": "a", "adapter": "x"{more}}}]}}"#);
            Store::parse(&text).instances.remove(0)
        };
        assert!(!at("").made && !at("").ready(Engine::Qemu));
        let old = at(r#", "consent": {"time": 1, "adapter": "x"}"#);
        assert!(old.made && old.ready(Engine::HyperV));
        let new = at(r#", "made": false, "consent": {"time": 1, "adapter": "x"}"#);
        assert!(new.ready(Engine::Qemu) && new.ready(Engine::HyperV) != cfg!(windows));
    }

    #[cfg(windows)]
    #[test]
    fn automatic_takes_what_works() {
        use Engine::{HyperV, Qemu};
        let (bad, none) = (Some(("edition", "")), Some(("files", "")));
        assert_eq!(choose(Mode::Auto, false, None, None), Ok(HyperV));
        assert_eq!(choose(Mode::Auto, false, bad, None), Ok(Qemu));
        assert_eq!(choose(Mode::Auto, true, None, None), Ok(Qemu));
        // (failed before, but there is nothing else)
        assert_eq!(choose(Mode::Auto, true, None, none), Ok(HyperV));
        assert_eq!(choose(Mode::Auto, false, bad, none), Err(("edition", "")));
        // a choice is a choice
        assert_eq!(choose(Mode::HyperV, true, None, None), Ok(HyperV));
        assert_eq!(choose(Mode::HyperV, false, bad, None), Err(("edition", "")));
        assert_eq!(choose(Mode::Qemu, false, None, None), Ok(Qemu));
        assert_eq!(choose(Mode::Qemu, false, None, none), Err(("files", "")));
    }

    #[cfg(windows)]
    #[test]
    fn what_is_wrong_with_hyper_v() {
        let code = |e, there, running, hv, fw| hyper_v_trouble(e, there, running, hv, fw).map(|t| t.0);
        assert_eq!(code("Professional", true, true, true, false), None);
        assert_eq!(code("CoreSingleLanguage", false, false, true, false), Some("edition"));
        assert_eq!(code("Professional", false, false, false, false), Some("firmware"));
        assert_eq!(code("Professional", false, false, false, true), Some("missing"));
        assert_eq!(code("Professional", true, true, false, true), Some("hypervisor"));
        assert_eq!(code("Professional", true, false, true, true), Some("service"));
    }

    #[test]
    fn store_round_trip() {
        let mut s = Store::default();
        let mut a = Instance::new("", "Wi-Fi");
        a.max_mbps = 50;
        a.consent = Some(Consent { time: 5, adapter: "Wi-Fi".into() });
        s.put(Instance::new("game", "이더넷"));
        s.put(a.clone());
        assert_eq!(s.instances[0].name, "");
        let back = Store::parse(&s.to_text());
        assert_eq!(back, s);
        assert!(back.get("").unwrap().consented());
        let mut moved = a;
        moved.adapter = "이더넷".into();
        assert!(!moved.consented(), "a new network card needs consent again");
        // junk is dropped, the name kept unique
        let s = Store::parse(
            r#"{"instances": [{"name": "a'b"}, {"name": "x", "memory_mb": 5}, {"name": "x"}], "keep_running": 1}"#,
        );
        assert_eq!(s.instances.len(), 1);
        assert_eq!(s.instances[0].memory_mb, 200);
        assert_eq!(s.instances[0].max_mbps, 0, "no limit unless set");
        let s = Store::parse(r#"{"instances": [{"name": "x", "max_mbps": 999999999}]}"#);
        assert_eq!(s.instances[0].max_mbps, MAX_MBPS);
        assert!(!s.keep_running);
    }
}
