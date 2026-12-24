//! The Direct line's VMs in QEMU, for PCs where Hyper-V does not work. The user gets it in Settings > Direct line
//! and chooses it there, or "Automatic" takes it when Hyper-V fails. The same requests as the Hyper-V helper
//! ([`super::helper`]), in a process of its own but without administrator rights:
//!
//! * `<dir>/qemu/bin`: qemu-system-x86_64.exe with its libraries and firmware; `<dir>/qemu/guest`: the guest's kernel,
//!   initramfs and squashfs (`tools/build_bypass_image.py`). QEMU starts the kernel itself; nothing is ever written.
//! * WHPX (the "Windows Hypervisor Platform" feature) speeds the VM up where it is there; elsewhere QEMU emulates the
//!   processor.
//! * The VM's network card is joined to the physical one with Npcap ([`super::pump`]).
//! * QEMU on Windows has no vsock: a second card, which reaches nothing but this PC (`restrict=on`), carries pd-agent's
//!   two ports to 127.0.0.1. Any program here could connect to those, so pd-agent takes only connections that send a
//!   token first, new at every start.
//!
//! QEMU is in this process' job: it ends with it, whatever happens.

use super::guest::{Link, Relay, agent, set_auth, set_net, wait_address};
use super::helper::{name_of, powershell, progress, q};
use super::pump::{Mac, Pump, parse_mac};
use super::{CONTROL_PORT, DATA_PORT, Hidden, MAX_MBPS, clamp_memory, npcap};
use crate::i18n::tr;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::net::{TcpListener, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

pub const EXE: &str = "qemu-system-x86_64.exe";
/// the guest's files, as they are in its zip
pub const GUEST_FILES: [&str; 3] = ["vmlinuz", "initrd", "opt.sqfs"];

pub fn root(dir: &Path) -> PathBuf {
    dir.join("qemu")
}

pub fn bin(dir: &Path) -> PathBuf {
    root(dir).join("bin")
}

pub fn guest(dir: &Path) -> PathBuf {
    root(dir).join("guest")
}

/// QEMU and its guest are there.
pub fn ready(dir: &Path) -> bool {
    bin(dir).join(EXE).is_file() && GUEST_FILES.iter().all(|f| guest(dir).join(f).is_file())
}

/// A physical network card as Npcap reaches it.
#[derive(Clone, Debug, PartialEq)]
struct Adapter {
    mac: Mac,
    guid: String,
    up: bool,
}

/// (a card that carries a Hyper-V switch is left to the switch, Npcap included: Windows' own card on that switch has the
/// same MAC and reaches the same wire)
fn adapter(name: &str) -> Result<Adapter, String> {
    let out = powershell(&format!(
        r#"
$n = Get-NetAdapter -Physical -Name {name}
$d = $n
$b = Get-NetAdapterBinding -Name $n.Name -ComponentID INSECURE_NPCAP -ErrorAction SilentlyContinue
if (-not ($b -and $b.Enabled)) {{
    $v = Get-NetAdapter | Where-Object {{ $_.MacAddress -eq $n.MacAddress -and $_.InterfaceDescription -like 'Hyper-V Virtual Ethernet Adapter*' }} | Select-Object -First 1
    if ($v) {{ $d = $v }}
}}
Write-Output $n.MacAddress
Write-Output $d.InterfaceGuid
Write-Output ($n.Status -eq 'Up')
"#,
        name = q(name)
    ))
    .map_err(|_| tr("The network card {adapter} was not found").replace("{adapter}", name))?;
    parse_adapter(&out).ok_or_else(|| tr("The network card {adapter} was not found").replace("{adapter}", name))
}

fn parse_adapter(out: &str) -> Option<Adapter> {
    let mut lines = out.lines().map(str::trim).filter(|l| !l.is_empty());
    let mac = parse_mac(lines.next()?)?;
    let guid = lines.next().filter(|g| g.starts_with('{') && g.ends_with('}'))?.to_string();
    Some(Adapter { mac, guid, up: lines.next()? == "True" })
}

/// The VM's own MAC: the same at every start on one card, so the router gives it the same address.
fn vm_mac(name: &str, card: Mac) -> Mac {
    // (FNV-1a)
    let h = name
        .bytes()
        .chain(card)
        .fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
    let b = h.to_be_bytes();
    // (locally administered)
    [0x02, 0x52, b[4], b[5], b[6], b[7]]
}

/// What a VM is started with.
#[derive(Clone, PartialEq)]
struct Setup {
    adapter: String,
    memory: u32,
}

struct Running {
    setup: Setup,
    child: Child,
    pump: Pump,
    relay: Relay,
}

pub struct Helper {
    dir: PathBuf,
    started: HashMap<String, Running>,
}

struct Ports {
    control: u16,
    data: u16,
    /// QEMU's end of the network card
    frames: u16,
}

impl Ports {
    /// (free now; if another program is quicker QEMU says so and ends)
    fn free() -> std::io::Result<Ports> {
        let (a, b) = (TcpListener::bind("127.0.0.1:0")?, TcpListener::bind("127.0.0.1:0")?);
        let c = UdpSocket::bind("127.0.0.1:0")?;
        Ok(Ports { control: a.local_addr()?.port(), data: b.local_addr()?.port(), frames: c.local_addr()?.port() })
    }
}

fn arguments(dir: &Path, memory: u32, ports: &Ports, pump: u16, mac: Mac, token: &str, fast: bool) -> Vec<String> {
    let file = |f: &str| guest(dir).join(f).display().to_string();
    let mac = mac.map(|b| format!("{b:02x}")).join(":");
    let mut a: Vec<String> = vec!["-L".into(), bin(dir).join("share").display().to_string()];
    if fast {
        // (the first that works is taken)
        a.extend(["-accel".into(), "whpx,kernel-irqchip=off".into()]);
    }
    a.extend(["-accel".into(), "tcg,thread=multi".into()]);
    let rest = [
        ("-machine", "q35".into()),
        ("-m", memory.to_string()),
        ("-smp", "1".into()),
        ("-display", "none".into()),
        ("-kernel", file("vmlinuz")),
        ("-initrd", file("initrd")),
        ("-append", format!("quiet rdinit=/init pd.token={token}")),
        // (a comma ends an option's value: doubled, it is part of the path)
        ("-drive", format!("file={},format=raw,if=none,id=opt,readonly=on", file("opt.sqfs").replace(',', ",,"))),
        ("-device", "virtio-blk-pci,drive=opt".into()),
        (
            "-netdev",
            format!(
                "dgram,id=line,local.type=inet,local.host=127.0.0.1,local.port={},remote.type=inet,remote.host=127.0.0.1,remote.port={pump}",
                ports.frames
            ),
        ),
        ("-device", format!("virtio-net-pci,netdev=line,mac={mac},romfile=")),
        (
            "-netdev",
            format!(
                "user,id=host,restrict=on,ipv6=off,net=192.0.2.0/24,hostfwd=tcp:127.0.0.1:{}-192.0.2.15:{CONTROL_PORT},hostfwd=tcp:127.0.0.1:{}-192.0.2.15:{DATA_PORT}",
                ports.control, ports.data
            ),
        ),
        ("-device", "virtio-net-pci,netdev=host,mac=02:52:44:00:00:01,romfile=".into()),
    ];
    a.extend(["-nodefaults".into(), "-no-user-config".into(), "-no-reboot".into()]);
    a.extend(rest.into_iter().flat_map(|(k, v)| [k.to_string(), v]));
    a
}

impl Helper {
    pub fn new(dir: PathBuf) -> Helper {
        Helper { dir, started: HashMap::new() }
    }

    pub fn handle(&mut self, req: &Value) -> Result<Value, String> {
        let name = name_of(req)?;
        let setup = || Setup {
            adapter: req["adapter"].as_str().unwrap_or("").into(),
            memory: clamp_memory(req["memory_mb"].as_u64().unwrap_or(0) as u32),
        };
        let mbps = |k: &str| req[k].as_u64().unwrap_or(0).min(MAX_MBPS as u64) as u32;
        match req["op"].as_str().unwrap_or("") {
            "prepare" => self.prepare(&name, &setup()),
            "start" => self.start(&name, setup(), &req["net"], mbps("max_mbps")),
            "bandwidth" => {
                let vm = self.started.get(&name).ok_or_else(|| tr("The VM is not running"))?;
                vm.pump.limit(mbps("mbps"));
                Ok(json!({}))
            }
            "stop" | "remove" => {
                self.stop(&name);
                Ok(json!({}))
            }
            "status" => Ok(self.status(&name)),
            "renew" => {
                let link =
                    self.started.get(&name).map(|r| r.relay.link()).ok_or_else(|| tr("The VM is not running"))?;
                progress(&tr("Asking for an address again..."));
                set_net(&link, &req["net"])?;
                Ok(json!({"status": wait_address(&link, Duration::from_secs(30))?}))
            }
            "restart" => self.restart(&name, &req["net"]),
            op => Err(format!("unknown request {op:?}")),
        }
    }

    /// Nothing is made beforehand: whether it would start is looked at.
    fn prepare(&mut self, name: &str, setup: &Setup) -> Result<Value, String> {
        if setup.adapter.is_empty() {
            return Err(tr("Choose a network card"));
        }
        if !ready(&self.dir) {
            return Err(tr("QEMU is not downloaded yet"));
        }
        self.stop(name);
        let card = adapter(&setup.adapter)?;
        npcap::Card::open(&card.guid).map(drop).map_err(|e| cannot_open(&setup.adapter, &e))?;
        Ok(json!({}))
    }

    fn start(&mut self, name: &str, setup: Setup, net: &Value, mbps: u32) -> Result<Value, String> {
        let user = crate::util::random_hex(12);
        let pass = crate::util::random_hex(24);
        // (kept running without a card, and still as it should be: it goes on, with a new account)
        if let Some(vm) = self.started.get_mut(name)
            && vm.setup == setup
            && matches!(vm.child.try_wait(), Ok(None))
            && let link = vm.relay.link()
            && agent(&link, &json!({"op": "status"})).is_ok()
        {
            vm.pump.limit(mbps);
            set_auth(&link, &user, &pass)?;
            set_net(&link, net)?;
            let status = wait_address(&link, Duration::from_secs(40))?;
            vm.relay = Relay::start(link, user, pass)?;
            return Ok(reply(vm, status));
        }
        self.stop(name);
        let (child, pump, link, status) = self.boot(name, &setup, net, mbps, &user, &pass)?;
        let relay = Relay::start(link, user, pass)?;
        let vm = Running { setup, child, pump, relay };
        let r = reply(&vm, status);
        self.started.insert(name.to_string(), vm);
        Ok(r)
    }

    /// Off and on again; the relay port and the account stay, so its cards go on as they were.
    fn restart(&mut self, name: &str, net: &Value) -> Result<Value, String> {
        let mut vm = self.started.remove(name).ok_or_else(|| tr("The VM is not running"))?;
        progress(&tr("Turning the VM off..."));
        power_off(&mut vm);
        let mbps = vm.pump.limited();
        let (setup, user, pass) = (vm.setup.clone(), vm.relay.user.clone(), vm.relay.pass.clone());
        match self.boot(name, &setup, net, mbps, &user, &pass) {
            Ok((child, pump, link, status)) => {
                vm.relay.moved(link);
                (vm.child, vm.pump) = (child, pump);
                let r = reply(&vm, status);
                self.started.insert(name.to_string(), vm);
                Ok(r)
            }
            Err(e) => {
                // (its cards still point here: the next restart may bring it back)
                self.started.insert(name.to_string(), vm);
                Err(e)
            }
        }
    }

    /// Start QEMU, wait for pd-agent, give its proxy the account and it its address.
    #[allow(clippy::type_complexity)]
    fn boot(
        &self,
        name: &str,
        setup: &Setup,
        net: &Value,
        mbps: u32,
        user: &str,
        pass: &str,
    ) -> Result<(Child, Pump, Link, Value), String> {
        if !ready(&self.dir) {
            return Err(tr("QEMU is not downloaded yet"));
        }
        let card = adapter(&setup.adapter)?;
        if !card.up {
            return Err(
                tr("The direct line VM got no network: {e}").replace("{e}", &tr("the network card has no connection"))
            );
        }
        progress(&tr("Starting the VM..."));
        let mut why = String::new();
        // (a hypervisor that starts but does not get the VM going: once more without it)
        for (fast, wait) in [(true, 30), (false, 60)] {
            let ports = Ports::free().map_err(|e| e.to_string())?;
            let mac = vm_mac(name, card.mac);
            let pump = Pump::start(&card.guid, card.mac, mac, ports.frames, mbps)
                .map_err(|e| cannot_open(&setup.adapter, &e))?;
            let token = crate::util::random_hex(24);
            let mut child =
                self.spawn(name, &arguments(&self.dir, setup.memory, &ports, pump.port, mac, &token, fast))?;
            let link = Link::Tcp { control: ports.control, data: ports.data, token };
            progress(&tr("Waiting for the VM to answer..."));
            match wait_agent(&link, &mut child, Duration::from_secs(wait)) {
                Ok(()) => {
                    let ready = set_auth(&link, user, pass)
                        .and_then(|()| set_net(&link, net))
                        .and_then(|()| wait_address(&link, Duration::from_secs(40)));
                    match ready {
                        Ok(status) => return Ok((child, pump, link, status)),
                        Err(e) => {
                            end(&mut child);
                            return Err(e);
                        }
                    }
                }
                Err(e) => {
                    end(&mut child);
                    why = if e.is_empty() { self.last_words(name) } else { e };
                    if fast {
                        progress(&tr("No answer: trying again without hardware acceleration..."));
                    }
                }
            }
        }
        Err(tr("QEMU did not start: {e}").replace("{e}", &why))
    }

    fn log_path(&self, name: &str) -> PathBuf {
        root(&self.dir).join(format!(
            "vm-{}.log",
            if name.is_empty() { "shared".into() } else { crate::util::hex(name.as_bytes()) }
        ))
    }

    fn spawn(&self, name: &str, args: &[String]) -> Result<Child, String> {
        let failed = |e: std::io::Error| tr("QEMU did not start: {e}").replace("{e}", &e.to_string());
        let log = std::fs::File::create(self.log_path(name)).map_err(failed)?;
        let child = Command::new(bin(&self.dir).join(EXE))
            .args(args)
            .current_dir(bin(&self.dir))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(log)
            .creation_flags_hidden()
            .spawn()
            .map_err(failed)?;
        crate::singbox::process::attach_to_job(&child);
        Ok(child)
    }

    /// what QEMU said last before it ended
    fn last_words(&self, name: &str) -> String {
        let text = std::fs::read(self.log_path(name)).unwrap_or_default();
        let text = String::from_utf8_lossy(&text);
        text.lines().map(str::trim).rfind(|l| !l.is_empty()).unwrap_or("?").chars().take(300).collect()
    }

    fn stop(&mut self, name: &str) {
        if let Some(mut vm) = self.started.remove(name) {
            power_off(&mut vm);
        }
    }

    pub fn stop_all(&mut self) {
        for (_, mut vm) in self.started.drain() {
            power_off(&mut vm);
        }
    }

    fn status(&mut self, name: &str) -> Value {
        let Some(vm) = self.started.get_mut(name) else { return json!({"vm": Value::Null}) };
        let runs = matches!(vm.child.try_wait(), Ok(None));
        let agent = runs.then(|| agent(&vm.relay.link(), &json!({"op": "status"})).ok()).flatten();
        json!({"vm": if runs { "Running" } else { "Off" }, "vm_id": vm.child.id().to_string(), "relay": vm.relay.port,
            "agent": agent.map(|r| r["status"].clone())})
    }
}

fn cannot_open(adapter: &str, e: &str) -> String {
    tr("Npcap could not open the network card {adapter}: {e}").replace("{adapter}", adapter).replace("{e}", e)
}

fn reply(vm: &Running, status: Value) -> Value {
    json!({"port": vm.relay.port, "user": vm.relay.user, "pass": vm.relay.pass, "vm_id": vm.child.id().to_string(),
        "status": status})
}

/// Err: why it does not answer, empty when QEMU ended (its log says it).
fn wait_agent(link: &Link, child: &mut Child, wait: Duration) -> Result<(), String> {
    let until = Instant::now() + wait;
    loop {
        if !matches!(child.try_wait(), Ok(None)) {
            return Err(String::new());
        }
        match agent(link, &json!({"op": "status"})) {
            Ok(_) => return Ok(()),
            Err(e) if Instant::now() > until => {
                return Err(tr("The direct line VM did not answer: {e}").replace("{e}", &e));
            }
            Err(_) => std::thread::sleep(Duration::from_millis(300)),
        }
    }
}

fn end(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

/// pd-agent asked first, then ended.
fn power_off(vm: &mut Running) {
    if matches!(vm.child.try_wait(), Ok(None)) && agent(&vm.relay.link(), &json!({"op": "poweroff"})).is_ok() {
        let until = Instant::now() + Duration::from_secs(5);
        while Instant::now() < until && matches!(vm.child.try_wait(), Ok(None)) {
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    end(&mut vm.child);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_adapter_is_read() {
        let a = parse_adapter("02-00-5E-10-20-30\r\n{11111111-2222-3333-4444-555555555555}\r\nTrue").unwrap();
        assert_eq!((a.mac[0], a.up), (0x02, true));
        assert!(a.guid.starts_with("{1111"));
        assert!(parse_adapter("").is_none() && parse_adapter("02-00-5E-10-20-30\nnope\nTrue").is_none());
    }

    #[test]
    fn a_vm_keeps_its_mac() {
        let card = [0x02, 0x00, 0x5e, 1, 2, 3];
        let a = vm_mac("a", card);
        assert_eq!(a, vm_mac("a", card));
        assert!(a != vm_mac("b", card) && a != vm_mac("a", [0x02, 0x00, 0x5e, 1, 2, 4]));
        // locally administered, one device's
        assert_eq!(a[0] & 3, 2);
    }

    #[test]
    fn qemu_is_reached_from_this_pc_only() {
        let ports = Ports { control: 1001, data: 1002, frames: 1003 };
        let a = arguments(Path::new("C:/a,b"), 200, &ports, 1004, [2, 0x52, 1, 2, 3, 4], "tok", true);
        let all = a.join(" ");
        assert!(all.contains("restrict=on") && all.contains("pd.token=tok") && all.contains("a,,b"));
        for part in all.split("hostfwd=").skip(1) {
            assert!(part.starts_with("tcp:127.0.0.1:"), "{part}");
        }
        assert!(a.iter().any(|x| x.starts_with("whpx")));
        assert!(!arguments(Path::new("C:/a"), 200, &ports, 1, [0; 6], "t", false).join(" ").contains("whpx"));
    }
}
