//! The elevated side of the VPN bypass: `<RouteDock> --bypass-helper <port> <token> <dir>`, started through UAC
//! by [`super::hub`] (once per run of RouteDock). It connects back to 127.0.0.1:<port>, proves itself with <token>
//! and then answers one JSON request per line:
//!
//! * `prepare {name, adapter, memory_mb}`: register pd-agent's Hyper-V socket services, find or create the
//!   External switch of that network card, create or update the VM (Generation 2, 1 CPU, static memory, Secure Boot
//!   off, no checkpoints, never started by Windows itself)
//! * `start {name, net}`: start the VM on a fresh differencing disk of `<dir>/base.vhdx`, wait for pd-agent, set
//!   its address, give its SOCKS5 server a new random account and open a 127.0.0.1 relay port to it
//! * `stop {name}`, `status {name}`, `remove {name}` (also the switch when RouteDock made it and nothing else uses
//!   it), `quit`
//! * `renew {name, net}`: set the running VM's address again (DHCP asks anew), relay and account unchanged
//! * `restart {name, net}`: power the VM off and start it again on a fresh disk, keeping its relay port and account
//!   (the cards that use it go on without a restart)
//!
//! With QEMU chosen instead of Hyper-V ([`super::qemu`]) the same requests go to a helper without administrator rights.
//!
//! While a request runs the helper may send `{"progress": "..."}` lines (what it is doing) before the reply.
//!
//! Everything goes through PowerShell's Hyper-V module with every value quoted as a PowerShell literal. When the
//! connection closes (RouteDock quit or crashed) the helper stops the VMs it started and exits.

#[cfg(windows)]
use crate::i18n::tr;
use crate::sync::Locked;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// where [`progress`] lines go (the connection to RouteDock while a request runs)
static PROGRESS: Mutex<Option<TcpStream>> = Mutex::new(None);

/// Tell RouteDock what the current request is doing (a `{"progress": ...}` line before its reply).
pub fn progress(text: &str) {
    if let Some(w) = PROGRESS.locked().as_mut() {
        let _ = w.write_all(format!("{}\n", json!({"progress": text})).as_bytes());
    }
}

/// the request that runs failed because of what runs the VMs (see [`fault`])
static FAULT: AtomicBool = AtomicBool::new(false);

/// Marks an error as Hyper-V's own (it cannot make, start or reach the VM), not the line's or the settings': with
/// "Automatic" chosen QEMU takes over then.
#[cfg(windows)]
pub fn fault(e: String) -> String {
    FAULT.store(true, Ordering::SeqCst);
    e
}

/// the first command line argument of the helper mode
pub const ARG: &str = "--bypass-helper";

/// a PowerShell single-quoted literal
pub fn q(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// Run a PowerShell script (Windows PowerShell 5.1, the one with the Hyper-V module) and return what it printed.
/// The script travels base64-encoded (UTF-16), so non-ASCII names such as "이더넷" survive.
#[cfg(windows)]
pub fn powershell(script: &str) -> Result<String, String> {
    use super::Hidden;
    use base64::Engine;
    let full = format!(
        "$ErrorActionPreference = 'Stop'; $ProgressPreference = 'SilentlyContinue'; \
         [Console]::OutputEncoding = [Text.Encoding]::UTF8\n{script}"
    );
    let utf16: Vec<u8> = full.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let enc = base64::engine::general_purpose::STANDARD.encode(utf16);
    let out = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-EncodedCommand", &enc])
        .stdin(std::process::Stdio::null())
        .creation_flags_hidden()
        .output()
        .map_err(|e| format!("powershell: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if out.status.success() {
        Ok(text)
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        // the first line of PowerShell's error record is the message
        let msg = err.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("PowerShell failed").to_string();
        Err(msg)
    }
}

#[cfg(not(windows))]
pub fn powershell(_script: &str) -> Result<String, String> {
    Err("not on Windows".into())
}

/// the differencing disk of an instance (the name hex-encoded: any letters stay a valid file name)
pub fn disk_path(dir: &Path, name: &str) -> PathBuf {
    let slug = if name.is_empty() { "shared".to_string() } else { crate::util::hex(name.as_bytes()) };
    dir.join(format!("vm-{slug}.vhdx"))
}

pub fn base_path(dir: &Path) -> PathBuf {
    dir.join("base.vhdx")
}

/// the instance a request names
#[cfg(windows)]
pub fn name_of(req: &Value) -> Result<String, String> {
    let n = req["name"].as_str().unwrap_or("").to_string();
    if n.is_empty() || super::valid_name(&n) { Ok(n) } else { Err(tr("Invalid name")) }
}

/// Which step of a Hyper-V script failed (it prints `!<step>|<Windows' message>` and stops there), in words.
#[cfg(windows)]
fn failed_step(out: &str, adapter: &str) -> Option<String> {
    let (step, e) = out.lines().map(str::trim).find_map(|l| l.strip_prefix('!')?.split_once('|'))?;
    let text = match step {
        "switch" => tr(
            "Hyper-V could not connect a virtual switch to the network card {adapter}: {e}\nAnother program's network driver (a VPN, a virtual machine program) or the card's own driver may be in the way: try another network card, or update the driver",
        ),
        "start" => tr("Hyper-V could not start the VM: {e}"),
        _ => tr("Hyper-V could not create the VM: {e}"),
    };
    Some(text.replace("{adapter}", adapter).replace("{e}", e.trim()))
}

/// The helper side: `args` = port, token, dir, the language, how the VMs run ([`super::Engine`]).
pub fn main(args: &[String]) -> i32 {
    let [port, token, dir, rest @ ..] = args else { return 2 };
    if let Some(lang) = rest.first() {
        crate::i18n::set_language(lang);
    }
    let Ok(port) = port.parse::<u16>() else { return 2 };
    let Ok(mut sock) = TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_secs(10)) else {
        return 1;
    };
    if sock.write_all(format!("{token}\n").as_bytes()).is_err() {
        return 1;
    }
    let engine = super::Engine::of(rest.get(1).map_or("", String::as_str));
    serve(sock, PathBuf::from(dir), engine);
    0
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn serve(mut sock: TcpStream, _dir: PathBuf, _engine: super::Engine) {
    let _ = sock.write_all(b"{\"ok\":false,\"error\":\"not on Windows\"}\n");
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn serve(sock: TcpStream, dir: PathBuf, engine: super::Engine) {
    // (closed only once every VM is stopped: RouteDock waits for that)
    let _open = crate::net::clone_stream(&sock);
    #[cfg(windows)]
    if engine == super::Engine::Qemu {
        let mut h = super::qemu::Helper::new(dir);
        answer(sock, |req| h.handle(req));
        return h.stop_all();
    }
    let _ = engine;
    #[cfg(windows)]
    let mut h = imp::Helper::new(dir);
    #[cfg(target_os = "linux")]
    let mut h = super::linux::Helper::new(dir);
    #[cfg(target_os = "macos")]
    let mut h = super::macos::Helper::new(dir);
    answer(sock, |req| h.handle(req));
    h.stop_all();
}

/// One reply for each request, until RouteDock goes.
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn answer(sock: TcpStream, mut handle: impl FnMut(&Value) -> Result<Value, String>) {
    let Ok(mut w) = crate::net::clone_stream(&sock) else { return };
    for line in BufReader::new(sock).lines() {
        let Ok(line) = line else { break };
        let req: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
        if req["op"] == json!("quit") {
            break;
        }
        *PROGRESS.locked() = crate::net::clone_stream(&w).ok();
        FAULT.store(false, Ordering::SeqCst);
        let result = handle(&req);
        *PROGRESS.locked() = None;
        let reply = match result {
            Ok(mut v) => {
                v["ok"] = json!(true);
                v
            }
            Err(e) => json!({"ok": false, "error": e, "fault": FAULT.load(Ordering::SeqCst)}),
        };
        if w.write_all(format!("{reply}\n").as_bytes()).is_err() {
            break;
        }
    }
}

#[cfg(windows)]
mod imp {
    use super::super::guest::{Link, Relay, agent, set_auth, set_net, wait_address};
    use super::super::hvsock;
    use super::super::{CONTROL_PORT, DATA_PORT, MAX_MBPS, clamp_memory, vm_name};
    use super::{base_path, disk_path, failed_step, fault, name_of, powershell, q};
    use crate::i18n::tr;
    use serde_json::{Value, json};
    use std::collections::HashMap;
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    const GUEST_SERVICES: &str =
        r"HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Virtualization\GuestCommunicationServices";

    pub struct Helper {
        dir: PathBuf,
        /// instance name -> its relay, for the VMs this helper started
        started: HashMap<String, Relay>,
    }

    impl Helper {
        pub fn new(dir: PathBuf) -> Helper {
            Helper { dir, started: HashMap::new() }
        }

        pub fn handle(&mut self, req: &Value) -> Result<Value, String> {
            let name = name_of(req)?;
            match req["op"].as_str().unwrap_or("") {
                "prepare" => self.prepare(&name, req["adapter"].as_str().unwrap_or(""), req["memory_mb"].as_u64()),
                "start" => {
                    // (the limit stays in the VM's settings; a failure here is no reason to leave the line off)
                    let _ = set_bandwidth(&name, req["max_mbps"].as_u64().unwrap_or(0));
                    self.start(&name, &req["net"])
                }
                "bandwidth" => set_bandwidth(&name, req["mbps"].as_u64().unwrap_or(0)).map(|()| json!({})),
                "stop" => {
                    self.stop(&name);
                    Ok(json!({}))
                }
                "status" => self.status(&name),
                "remove" => self.remove(&name),
                "renew" => self.renew(&name, &req["net"]),
                "restart" => self.restart(&name, &req["net"]),
                op => Err(format!("unknown request {op:?}")),
            }
        }

        fn prepare(&mut self, name: &str, adapter: &str, memory: Option<u64>) -> Result<Value, String> {
            if adapter.is_empty() {
                return Err(tr("Choose a network card"));
            }
            let base = base_path(&self.dir);
            if !base.is_file() {
                return Err(tr("The VM image is missing"));
            }
            self.stop(name);
            let mb = clamp_memory(memory.unwrap_or(0) as u32);
            let services: Vec<String> = [CONTROL_PORT, DATA_PORT].iter().map(|p| q(&hvsock::service_id(*p))).collect();
            let script = format!(
                r#"
$gk = {gk}
foreach ($g in @({services})) {{
    if (-not (Test-Path "$gk\$g")) {{ $k = New-Item "$gk\$g" -Force; $k.SetValue('ElementName', 'ProxyDock VPN bypass') }}
}}
$nic = Get-NetAdapter -Physical -Name {adapter}
$sw = Get-VMSwitch -SwitchType External -ErrorAction SilentlyContinue |
    Where-Object {{ $_.NetAdapterInterfaceDescription -eq $nic.InterfaceDescription }} | Select-Object -First 1
try {{
    if (-not $sw) {{ $sw = New-VMSwitch -Name ('ProxyDock (' + $nic.Name + ')') -NetAdapterName $nic.Name -AllowManagementOS $true }}
}} catch {{ Write-Output ('!switch|' + ($_.Exception.Message -replace '\s+', ' ')); exit 0 }}
try {{
$vm = Get-VM -Name {vm} -ErrorAction SilentlyContinue
if (-not $vm) {{
    $vm = New-VM -Name {vm} -Generation 2 -MemoryStartupBytes ({mb} * 1MB) -NoVHD -SwitchName $sw.Name
    Set-VMFirmware -VM $vm -EnableSecureBoot Off
    Set-VMProcessor -VM $vm -Count 1
    Set-VM -VM $vm -AutomaticCheckpointsEnabled $false -CheckpointType Disabled -AutomaticStartAction Nothing `
        -AutomaticStopAction TurnOff -Notes 'ProxyDock VPN bypass'
}} else {{
    if ($vm.State -ne 'Off') {{ Stop-VM -VM $vm -TurnOff -Force }}
    Get-VMNetworkAdapter -VM $vm | Connect-VMNetworkAdapter -SwitchName $sw.Name
}}
Set-VM -VM $vm -StaticMemory -MemoryStartupBytes ({mb} * 1MB)
}} catch {{ Write-Output ('!create|' + ($_.Exception.Message -replace '\s+', ' ')); exit 0 }}
Write-Output $vm.Id.Guid
Write-Output $sw.Name
"#,
                gk = q(GUEST_SERVICES),
                services = services.join(", "),
                adapter = q(adapter),
                vm = q(&vm_name(name)),
            );
            let out = powershell(&script)?;
            if let Some(e) = failed_step(&out, adapter) {
                return Err(fault(e));
            }
            let mut lines = out.lines().map(str::trim).filter(|l| !l.is_empty());
            let id = lines.next().unwrap_or("").to_string();
            let switch = lines.next().unwrap_or("").to_string();
            Ok(json!({"vm_id": id, "switch": switch, "memory_mb": mb}))
        }

        /// the VM's id and state ("Off", "Running", ...), None when there is no such VM
        fn vm(&self, name: &str) -> Result<Option<(String, String)>, String> {
            let out = powershell(&format!(
                "$vm = Get-VM -Name {} -ErrorAction SilentlyContinue; if ($vm) {{ $vm.Id.Guid; [string]$vm.State }}",
                q(&vm_name(name))
            ))?;
            let mut l = out.lines().map(str::trim);
            Ok(match (l.next(), l.next()) {
                (Some(id), Some(st)) if !id.is_empty() => Some((id.to_string(), st.to_string())),
                _ => None,
            })
        }

        fn start(&mut self, name: &str, net: &Value) -> Result<Value, String> {
            let user = crate::util::random_hex(12);
            let pass = crate::util::random_hex(24);
            let (id, status) = self.boot(name, net, &user, &pass)?;
            self.started.remove(name);
            let relay = Relay::start(Link::HyperV(id.clone()), user.clone(), pass.clone())?;
            let port = relay.port;
            self.started.insert(name.to_string(), relay);
            Ok(json!({"port": port, "user": user, "pass": pass, "vm_id": id, "status": status}))
        }

        /// The address again (`net`: DHCP asks anew; a fixed one is set again), the VM left running.
        fn renew(&mut self, name: &str, net: &Value) -> Result<Value, String> {
            let link = self.started.get(name).map(Relay::link).ok_or_else(|| tr("The VM is not running"))?;
            super::progress(&tr("Asking for an address again..."));
            set_net(&link, net)?;
            let status = wait_address(&link, Duration::from_secs(30))?;
            Ok(json!({"status": status}))
        }

        /// Off and on again on a fresh disk; the relay port and the account stay, so its cards go on as they were.
        fn restart(&mut self, name: &str, net: &Value) -> Result<Value, String> {
            let (user, pass) = match self.started.get(name) {
                Some(r) => (r.user.clone(), r.pass.clone()),
                None => return Err(tr("The VM is not running")),
            };
            super::progress(&tr("Turning the VM off..."));
            self.power_off(name);
            let (id, status) = self.boot(name, net, &user, &pass)?;
            if let Some(r) = self.started.get(name) {
                // (made anew meanwhile: the relay must reach the new one)
                r.moved(Link::HyperV(id));
            }
            let port = self.started.get(name).map(|r| r.port);
            Ok(json!({"port": port, "status": status}))
        }

        /// Start the VM when it is not running (on a fresh disk), wait for pd-agent, give its proxy the account and
        /// it its address; returns its id and pd-agent's status. (The account comes first: when no address comes,
        /// the VM still runs, and its proxy must not run without the account once the network is back.)
        fn boot(&mut self, name: &str, net: &Value, user: &str, pass: &str) -> Result<(String, Value), String> {
            let Some((id, state)) = self.vm(name)? else {
                return Err(tr("The direct line VM is not prepared yet (Settings > Direct line)"));
            };
            if state != "Running" {
                if state != "Off" {
                    powershell(&format!("Stop-VM -Name {} -TurnOff -Force", q(&vm_name(name))))?;
                }
                super::progress(&tr("Starting the VM..."));
                // a fresh differencing disk every start: the image is never written, and a newer image is picked
                // up without anything left over from the old one
                let disk = disk_path(&self.dir, name);
                let out = powershell(&format!(
                    r#"
$vm = Get-VM -Name {vm}
Get-VMHardDiskDrive -VM $vm | Remove-VMHardDiskDrive
if (Test-Path -LiteralPath {disk}) {{ Remove-Item -LiteralPath {disk} -Force }}
New-VHD -Path {disk} -ParentPath {base} -Differencing | Out-Null
Add-VMHardDiskDrive -VM $vm -Path {disk}
Set-VMFirmware -VM $vm -FirstBootDevice (Get-VMHardDiskDrive -VM $vm | Select-Object -First 1)
try {{ Start-VM -VM $vm }} catch {{ Write-Output ('!start|' + ($_.Exception.Message -replace '\s+', ' ')); exit 0 }}
"#,
                    vm = q(&vm_name(name)),
                    disk = q(&disk.display().to_string()),
                    base = q(&base_path(&self.dir).display().to_string()),
                ))?;
                if let Some(e) = failed_step(&out, "") {
                    return Err(fault(e));
                }
            }
            super::progress(&tr("Waiting for the VM to answer..."));
            let link = Link::HyperV(id.clone());
            let until = Instant::now() + Duration::from_secs(60);
            loop {
                let e = match agent(&link, &json!({"op": "status"})) {
                    Ok(_) => break,
                    Err(e) => e,
                };
                if Instant::now() > until {
                    return Err(fault(tr("The direct line VM did not answer: {e}").replace("{e}", &e)));
                }
                std::thread::sleep(Duration::from_millis(500));
            }
            set_auth(&link, user, pass)?;
            set_net(&link, net)?;
            let status = wait_address(&link, Duration::from_secs(40))?;
            Ok((id, status))
        }

        fn stop(&mut self, name: &str) {
            self.started.remove(name);
            self.power_off(name);
        }

        /// the VM off (pd-agent asked first, then turned off); its relay is left alone
        fn power_off(&mut self, name: &str) {
            let Ok(Some((id, state))) = self.vm(name) else { return };
            if state == "Off" {
                return;
            }
            let _ = agent(&Link::HyperV(id), &json!({"op": "poweroff"}));
            for _ in 0..10 {
                std::thread::sleep(Duration::from_secs(1));
                if self.vm(name).ok().flatten().is_none_or(|(_, s)| s == "Off") {
                    return;
                }
            }
            let _ = powershell(&format!("Stop-VM -Name {} -TurnOff -Force", q(&vm_name(name))));
        }

        pub fn stop_all(&mut self) {
            let names: Vec<String> = self.started.keys().cloned().collect();
            for n in names {
                self.stop(&n);
            }
        }

        fn status(&mut self, name: &str) -> Result<Value, String> {
            let Some((id, state)) = self.vm(name)? else { return Ok(json!({"vm": Value::Null})) };
            let agent_status = if state == "Running" {
                agent(&Link::HyperV(id.clone()), &json!({"op": "status"})).map(|r| r["status"].clone()).ok()
            } else {
                None
            };
            Ok(
                json!({"vm": state, "vm_id": id, "relay": self.started.get(name).map(|r| r.port), "agent": agent_status}),
            )
        }

        fn remove(&mut self, name: &str) -> Result<Value, String> {
            self.stop(name);
            let disk = disk_path(&self.dir, name);
            powershell(&format!(
                r#"
$vm = Get-VM -Name {vm} -ErrorAction SilentlyContinue
$switch = $null
if ($vm) {{
    $switch = (Get-VMNetworkAdapter -VM $vm | Select-Object -First 1).SwitchName
    Remove-VM -VM $vm -Force
}}
if (Test-Path -LiteralPath {disk}) {{ Remove-Item -LiteralPath {disk} -Force }}
if ($switch -and $switch.StartsWith('ProxyDock (')) {{
    $users = Get-VMNetworkAdapter -All | Where-Object {{ $_.SwitchName -eq $switch -and -not $_.IsManagementOs }}
    if (-not $users) {{ Remove-VMSwitch -Name $switch -Force }}
}}
"#,
                vm = q(&vm_name(name)),
                disk = q(&disk.display().to_string()),
            ))?;
            Ok(json!({}))
        }
    }

    /// the VM's network card carries at most `mbps` (0 = no limit): Hyper-V's maximum bandwidth, on or off
    fn set_bandwidth(name: &str, mbps: u64) -> Result<(), String> {
        let bits = mbps.min(MAX_MBPS as u64) * 1_000_000;
        powershell(&format!(
            "Get-VMNetworkAdapter -VMName {} | Set-VMNetworkAdapter -MaximumBandwidth {bits}",
            q(&vm_name(name))
        ))
        .map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn a_failed_step_is_told_in_words() {
        assert_eq!(failed_step("0f3c\nExternal", "Wi-Fi"), None);
        let e = failed_step("!switch|No access.\r\n", "Wi-Fi").unwrap();
        assert!(e.contains("Wi-Fi: No access.") && !e.contains('!'));
        // as the scripts print it: one line whatever Windows says
        let out = powershell("try { throw \"a`nb\" } catch { Write-Output ('!start|' + ($_.Exception.Message -replace '\\s+', ' ')); exit 0 }").unwrap();
        assert!(failed_step(&out, "").unwrap().ends_with("a b"), "{out}");
    }

    #[test]
    fn quoting_and_paths() {
        assert_eq!(q("it's"), "'it''s'");
        assert_eq!(q("이더넷"), "'이더넷'");
        let d = Path::new("C:/x");
        assert_eq!(disk_path(d, ""), Path::new("C:/x/vm-shared.vhdx"));
        assert_eq!(disk_path(d, "ab"), Path::new("C:/x/vm-6162.vhdx"));
    }
}
