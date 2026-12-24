//! RouteDock's side of the VPN bypass: one helper per run of RouteDock for each engine (Hyper-V's elevated, started
//! through UAC the first time a VM is needed; QEMU's without administrator rights), and which VMs are in use by which running cards.
//!
//! [`Hub::acquire`] is called before a card's sing-box starts, for each instance the card leaves through; it starts
//! the VM when it is the first user and returns the relay port and the account. [`Hub::release`] stops the VM when
//! its last card stops (unless "keep running" is on). Preparing (image, switch, VM) is a settings action.

use super::{Engine, IMAGE_NAME, IMAGE_ZIP, Instance, Mode, Store, data_dir, helper};
#[cfg(windows)]
use super::{QEMU_GUEST_ZIP, QEMU_ZIP, qemu};
use crate::i18n::tr;
use crate::log::Level;
use crate::singbox::helper::Launch;
use crate::sync::Locked;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// where a card's sing-box reaches one instance
#[derive(Clone, Debug, PartialEq)]
pub struct Endpoint {
    pub port: u16,
    pub user: String,
    pub pass: String,
}

struct Conn {
    reader: BufReader<TcpStream>,
    writer: TcpStream,
}

/// A VM that is held running.
struct Used {
    /// cards and the user's switch
    by: usize,
    ep: Endpoint,
    engine: Engine,
}

/// What a helper answered instead of doing it.
struct Refused {
    text: String,
    /// what runs the VMs is at fault, not the line or the settings: another engine may do better
    engine: bool,
}

impl From<String> for Refused {
    fn from(text: String) -> Refused {
        Refused { text, engine: false }
    }
}

#[derive(Default)]
pub struct Hub {
    /// a helper for each engine in use
    conns: HashMap<Engine, Conn>,
    used: HashMap<String, Used>,
    /// left running without a user ("Keep the VMs running")
    kept: HashMap<String, Engine>,
    /// instances the user switched on (held running without a card)
    manual: std::collections::HashSet<String>,
    /// tests: how to start the helper (default: this program through UAC, or directly when elevated)
    pub launch: Option<Launch>,
    /// tests: the data folder (default `super::data_dir()`)
    pub dir: Option<PathBuf>,
}

/// the process-wide hub (the card manager and the settings share it)
pub fn hub() -> &'static Mutex<Hub> {
    static HUB: OnceLock<Mutex<Hub>> = OnceLock::new();
    HUB.get_or_init(|| Mutex::new(Hub::default()))
}

impl Hub {
    fn dir(&self) -> PathBuf {
        self.dir.clone().unwrap_or_else(data_dir)
    }

    fn launch_helper(&mut self, engine: Engine) -> Result<(), String> {
        let dir = self.dir();
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let how = match &self.launch {
            Some(l) => Launch { elevate: l.elevate && engine != Engine::Qemu, ..l.clone() },
            None => {
                let program = std::env::current_exe().map_err(|e| e.to_string())?;
                // (QEMU needs no rights: what is downloaded never runs with them because of RouteDock)
                let elevate = engine != Engine::Qemu && !crate::manager::is_admin();
                Launch { program, args: vec![helper::ARG.into()], elevate }
            }
        };
        let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let token = crate::util::random_hex(16);
        let mut args = how.args.clone();
        // (the language: the helper's messages come back in it)
        args.extend([port.to_string(), token.clone(), dir.display().to_string(), crate::i18n::current()]);
        args.push(engine.key().into());
        if how.elevate {
            crate::singbox::helper::runas(&how.program, &args)?;
        } else {
            use super::Hidden;
            let mut child = std::process::Command::new(&how.program)
                .args(&args)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .creation_flags_hidden()
                .spawn()
                .map_err(|e| e.to_string())?;
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let until = Instant::now() + crate::singbox::helper::CONNECT_TIMEOUT;
        while Instant::now() < until {
            match listener.accept() {
                Ok((s, _)) => {
                    let _ = s.set_nonblocking(false);
                    let _ = s.set_read_timeout(Some(Duration::from_secs(10)));
                    let mut line = vec![];
                    let mut byte = [0u8; 1];
                    while line.len() < 256 && (&s).read_exact(&mut byte).is_ok() && byte[0] != b'\n' {
                        line.push(byte[0]);
                    }
                    if line.trim_ascii() == token.as_bytes() {
                        // (a VM start waits for DHCP and the agent: give requests time)
                        let _ = s.set_read_timeout(Some(Duration::from_secs(300)));
                        let writer = crate::net::clone_stream(&s).map_err(|e| e.to_string())?;
                        self.conns.insert(engine, Conn { reader: BufReader::new(s), writer });
                        return Ok(());
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(50)),
                Err(e) => return Err(e.to_string()),
            }
        }
        Err(tr("The administrator helper did not connect"))
    }

    /// one request to an engine's helper (started first when needed)
    fn request(&mut self, engine: Engine, req: Value) -> Result<Value, Refused> {
        let name = req["name"].as_str().unwrap_or("").to_string();
        for attempt in 0..2 {
            if !self.conns.contains_key(&engine) {
                self.launch_helper(engine)?;
            }
            let c = self.conns.get_mut(&engine).unwrap();
            let sent = c.writer.write_all(format!("{req}\n").as_bytes());
            let mut line = String::new();
            let mut read = sent.and_then(|_| c.reader.read_line(&mut line));
            // (progress lines come first: what a start or a recovery is doing)
            while let Ok(n) = read {
                let v: Value = if n > 0 { serde_json::from_str(&line).unwrap_or(Value::Null) } else { Value::Null };
                let Some(p) = v.get("progress").and_then(Value::as_str).filter(|_| v.get("ok").is_none()) else {
                    break;
                };
                super::health::set_step(&name, p);
                line.clear();
                read = c.reader.read_line(&mut line);
            }
            match read {
                Ok(n) if n > 0 => {
                    let v: Value = serde_json::from_str(&line).map_err(|e| e.to_string())?;
                    return if v["ok"] == json!(true) {
                        Ok(v)
                    } else {
                        let text = v["error"].as_str().unwrap_or("?").to_string();
                        Err(Refused { text, engine: v["fault"] == json!(true) })
                    };
                }
                _ => {
                    // the helper is gone (it was killed, or the PC slept): every VM it ran is stopped
                    self.conns.remove(&engine);
                    self.kept.retain(|_, e| *e != engine);
                    let gone: Vec<String> =
                        self.used.iter().filter(|(_, u)| u.engine == engine).map(|(n, _)| n.clone()).collect();
                    if !gone.is_empty() {
                        super::health::note(
                            Level::Error,
                            tr("The administrator helper ended: the direct line VMs it ran stopped"),
                        );
                    }
                    for n in gone {
                        self.used.remove(&n);
                        self.manual.remove(&n);
                        super::health::stopped(&n);
                    }
                    if attempt == 1 {
                        return Err(tr("The administrator helper stopped").into());
                    }
                }
            }
        }
        unreachable!()
    }

    /// the same, for a VM that runs now
    fn ask(&mut self, name: &str, req: Value) -> Result<Value, String> {
        let engine = self.engine_of(name).ok_or_else(|| tr("The VM is not running"))?;
        self.request(engine, req).map_err(|e| e.text)
    }

    /// what runs this VM now
    pub fn engine_of(&self, name: &str) -> Option<Engine> {
        self.used.get(name).map(|u| u.engine).or_else(|| self.kept.get(name).copied())
    }

    /// Hyper-V failed and the choice is "Automatic": remembered, so that the next start does not try it in vain, and
    /// QEMU if it can take over.
    fn instead(&mut self, engine: Engine, e: &Refused) -> Option<Engine> {
        let mut store = Store::load();
        if !e.engine || engine != Engine::HyperV || store.mode != Mode::Auto || !cfg!(windows) {
            return None;
        }
        store.fallback = true;
        let _ = store.save();
        let next = super::check().ok().filter(|e| *e != engine)?;
        super::health::note(
            Level::Warn,
            tr("Direct line: Hyper-V did not work, so the VMs run in QEMU now ({e})").replace("{e}", &e.text),
        );
        Some(next)
    }

    /// A card that leaves through `name` starts: the VM is started when it is the first such card.
    pub fn acquire(&mut self, name: &str) -> Result<Endpoint, String> {
        if let Some(u) = self.used.get_mut(name) {
            u.by += 1;
            return Ok(u.ep.clone());
        }
        let mut engine = super::check().map_err(|t| t.text)?;
        let store = Store::load();
        let label = super::label(name);
        let Some(inst) = store.get(name) else {
            return Err(
                tr("The direct line \"{name}\" is not set up (Settings > Direct line)").replace("{name}", &label)
            );
        };
        if !inst.ready(engine) {
            return Err(
                tr("The direct line \"{name}\" is not prepared (Settings > Direct line)").replace("{name}", &label)
            );
        }
        if !inst.enabled {
            return Err(
                tr("The direct line VM \"{name}\" is switched off (Settings > Direct line)").replace("{name}", &label)
            );
        }
        super::health::starting(name);
        if self.kept.get(name).is_some_and(|e| *e != engine) {
            self.stop_kept(name);
        }
        let start = json!({"op": "start", "name": name, "adapter": inst.adapter,
            "memory_mb": inst.memory_mb, "max_mbps": inst.max_mbps, "net": inst.net_request()});
        let mut r = self.request(engine, start.clone());
        if let Err(e) = &r
            && let Some(next) = self.instead(engine, e)
        {
            // (it may run without answering)
            let _ = self.request(engine, json!({"op": "stop", "name": name}));
            engine = next;
            r = self.request(engine, start);
        }
        let r = r.map_err(|e| e.text).inspect_err(|e| super::health::failed_to_start(name, e))?;
        let ep = Endpoint {
            port: r["port"].as_u64().unwrap_or(0) as u16,
            user: r["user"].as_str().unwrap_or("").into(),
            pass: r["pass"].as_str().unwrap_or("").into(),
        };
        if ep.port == 0 {
            super::health::failed_to_start(name, &tr("The administrator helper stopped"));
            return Err(tr("The administrator helper stopped"));
        }
        self.kept.remove(name);
        self.used.insert(name.to_string(), Used { by: 1, ep: ep.clone(), engine });
        super::health::started(name, &r["status"]);
        Ok(ep)
    }

    /// A card that left through `name` stopped.
    pub fn release(&mut self, name: &str) {
        let Some(u) = self.used.get_mut(name) else { return };
        u.by -= 1;
        if u.by > 0 {
            return;
        }
        let engine = u.engine;
        self.used.remove(name);
        let label = super::label(name);
        if !Store::load().keep_running && self.conns.contains_key(&engine) {
            let _ = self.request(engine, json!({"op": "stop", "name": name}));
            super::health::note(
                Level::Info,
                tr("Direct line VM \"{name}\" stopped: no card uses it any more").replace("{name}", &label),
            );
        } else {
            self.kept.insert(name.to_string(), engine);
            super::health::note(
                Level::Info,
                tr("Direct line VM \"{name}\" kept running: no card uses it now (Keep the VMs running)")
                    .replace("{name}", &label),
            );
        }
        super::health::stopped(name);
    }

    /// cards using it (the user's switch not counted)
    pub fn in_use(&self, name: &str) -> usize {
        self.used.get(name).map_or(0, |u| u.by).saturating_sub(usize::from(self.manual.contains(name)))
    }

    /// the VM runs for RouteDock now (a card or the switch holds it)
    pub fn running(&self, name: &str) -> bool {
        self.used.contains_key(name)
    }

    /// The user switched it on: started now and kept running without a card.
    pub fn hold(&mut self, name: &str) -> Result<(), String> {
        if self.manual.contains(name) {
            return Ok(());
        }
        self.acquire(name)?;
        self.manual.insert(name.to_string());
        Ok(())
    }

    /// The user switched it off (its cards were stopped first): the VM stops, "keep running" or not.
    pub fn force_stop(&mut self, name: &str) {
        self.manual.remove(name);
        let engine = self.engine_of(name);
        self.used.remove(name);
        self.kept.remove(name);
        if let Some(e) = engine.filter(|e| self.conns.contains_key(e)) {
            let _ = self.request(e, json!({"op": "stop", "name": name}));
        }
        super::health::stopped(name);
    }

    fn stop_kept(&mut self, name: &str) {
        if let Some(e) = self.kept.remove(name).filter(|e| self.conns.contains_key(e)) {
            let _ = self.request(e, json!({"op": "stop", "name": name}));
        }
    }

    /// The VMs no card uses are stopped, and those the user switched on are returned. (`of`: only this engine's)
    fn idle(&mut self, of: Option<Engine>) -> Vec<String> {
        let ours = |e: Engine| of.is_none_or(|o| o == e);
        for n in self.kept.iter().filter(|(_, e)| ours(**e)).map(|(n, _)| n.clone()).collect::<Vec<_>>() {
            self.stop_kept(&n);
        }
        let held: Vec<String> = self.used.iter().filter(|(_, u)| ours(u.engine)).map(|(n, _)| n.clone()).collect();
        let held: Vec<String> = held.into_iter().filter(|n| self.in_use(n) == 0).collect();
        for n in &held {
            self.force_stop(n);
        }
        held
    }

    /// The user chose what runs the VMs. Those no card uses change over at once; the others when they start next.
    pub fn set_mode(&mut self, mode: Mode) -> Result<(), String> {
        let mut store = Store::load();
        store.mode = mode;
        store.fallback = false;
        store.save().map_err(|e| format!("{}: {e}", tr("Save failed")))?;
        let now = super::check().ok();
        if self.used.values().map(|u| u.engine).chain(self.kept.values().copied()).all(|e| Some(e) == now) {
            return Ok(());
        }
        let mut result = Ok(());
        for n in self.idle(None) {
            if let Err(e) = self.hold(&n) {
                result = Err(format!("{}: {e}", super::label(&n)));
            }
        }
        result
    }

    /// QEMU and its guest put in place of what is there; no card may use it now.
    #[cfg(windows)]
    pub fn install_qemu(&mut self, got: &QemuFiles) -> Result<(), String> {
        let held = self.free_qemu()?;
        let dir = self.dir();
        unpack_folder(&got.program, &qemu::bin(&dir))?;
        unpack_folder(&got.guest, &qemu::guest(&dir))?;
        std::fs::write(qemu_stamp(&dir), crate::update::current_version()).map_err(|e| e.to_string())?;
        for n in held {
            let _ = self.hold(&n);
        }
        Ok(())
    }

    #[cfg(windows)]
    pub fn remove_qemu(&mut self) -> Result<(), String> {
        self.free_qemu()?;
        let root = qemu::root(&self.dir());
        if root.is_dir() { std::fs::remove_dir_all(root).map_err(|e| e.to_string()) } else { Ok(()) }
    }

    /// QEMU's helper ends, so that its files can go; the VMs the user had switched on in it.
    #[cfg(windows)]
    fn free_qemu(&mut self) -> Result<Vec<String>, String> {
        if self.used.iter().any(|(n, u)| u.engine == Engine::Qemu && self.in_use(n) > 0) {
            return Err(tr("Stop the cards that use the direct line first"));
        }
        let held = self.idle(Some(Engine::Qemu));
        if let Some(mut c) = self.conns.remove(&Engine::Qemu) {
            // (it closes the connection when all is stopped)
            let _ = c.writer.write_all(b"{\"op\":\"quit\"}\n");
            let _ = c.reader.read_line(&mut String::new());
        }
        Ok(held)
    }

    /// the VMs held running now and where they are reached (the watchdog checks them)
    pub fn held(&self) -> Vec<(String, Endpoint)> {
        self.used.iter().map(|(n, u)| (n.clone(), u.ep.clone())).collect()
    }

    /// A held VM asks for its address again (`net`: the instance's `net_request`).
    pub fn renew(&mut self, name: &str, net: &Value) -> Result<Value, String> {
        if !self.used.contains_key(name) {
            return Err(tr("The VM is not running"));
        }
        self.ask(name, json!({"op": "renew", "name": name, "net": net}))
    }

    /// A VM's speed limit, at once (Windows): also one kept running with no card ("Keep the VMs running"), which
    /// RouteDock no longer counts. One that does not run gets the limit when it starts. Mbps, 0 = none.
    pub fn bandwidth(&mut self, name: &str, mbps: u32) -> Result<(), String> {
        if !cfg!(windows) || self.engine_of(name).is_none() {
            return Ok(());
        }
        let r = self.ask(name, json!({"op": "bandwidth", "name": name, "mbps": mbps})).map(|_| ());
        if self.running(name) { r } else { Ok(()) }
    }

    /// A held VM is restarted; its relay port and account stay (the helper keeps them).
    pub fn restart(&mut self, name: &str, net: &Value) -> Result<Value, String> {
        if !self.used.contains_key(name) {
            return Err(tr("The VM is not running"));
        }
        let r = self.ask(name, json!({"op": "restart", "name": name, "net": net}))?;
        // (made anew meanwhile, so on another port: the cards running through it restart to reach it there)
        let mut moved = false;
        if let (Some(port), Some(u)) = (r["port"].as_u64(), self.used.get_mut(name)) {
            moved = u.ep.port != port as u16;
            u.ep.port = port as u16;
        }
        super::health::event(name, super::health::VmEvent::Restarted { moved });
        Ok(r)
    }

    /// Set up (or update) an instance: the image in place, then the switch and the VM. The caller saved the consent.
    /// "Automatic" tries Hyper-V anew here, whatever became of it before.
    pub fn prepare(&mut self, inst: &Instance, progress: &dyn Fn(&str)) -> Result<Value, String> {
        if self.in_use(&inst.name) > 0 {
            return Err(tr("Stop the cards that use this direct line first"));
        }
        let mut store = Store::load();
        if store.fallback {
            store.fallback = false;
            let _ = store.save();
        }
        let mut engine = super::check().map_err(|t| t.text)?;
        // (switched on by hand, or kept running: preparing stops it)
        self.force_stop(&inst.name);
        let mut r = self.prepare_on(engine, inst, progress);
        if let Err(e) = &r
            && let Some(next) = self.instead(engine, e)
        {
            engine = next;
            r = self.prepare_on(engine, inst, progress);
        }
        let r = r.map_err(|e| e.text)?;
        if engine == Engine::HyperV {
            let mut store = Store::load();
            if let Some(i) = store.instances.iter_mut().find(|i| i.name == inst.name) {
                i.made = true;
                store.save().map_err(|e| format!("{}: {e}", tr("Save failed")))?;
            }
        }
        Ok(r)
    }

    fn prepare_on(&mut self, engine: Engine, inst: &Instance, progress: &dyn Fn(&str)) -> Result<Value, Refused> {
        // (Linux needs no VM, so no image; QEMU has its own, got beforehand)
        if engine == Engine::HyperV && !cfg!(target_os = "linux") {
            progress(&tr("Getting the VM image..."));
            self.ensure_image(progress)?;
        }
        if engine == Engine::HyperV {
            progress(&tr("Creating the VM (the network may drop for a moment)..."));
        }
        self.request(
            engine,
            json!({"op": "prepare", "name": inst.name, "adapter": inst.adapter, "memory_mb": inst.memory_mb}),
        )
    }

    /// How a VM that runs now is (`vm`: null when it does not).
    pub fn status(&mut self, name: &str) -> Result<Value, String> {
        if self.engine_of(name).is_none() {
            return Ok(json!({"vm": Value::Null}));
        }
        self.ask(name, json!({"op": "status", "name": name}))
    }

    /// `made`: there is a VM in Hyper-V to delete ([`Instance::made`]).
    pub fn remove(&mut self, name: &str, made: bool) -> Result<(), String> {
        if self.in_use(name) > 0 {
            return Err(tr("Stop the cards that use this direct line first"));
        }
        self.force_stop(name);
        if !made {
            return Ok(());
        }
        self.request(Engine::HyperV, json!({"op": "remove", "name": name})).map(|_| ()).map_err(|e| e.text)
    }

    /// Put this system's guest in place: Windows `<dir>/base.vhdx`, macOS `<dir>/mac/{vmlinux,initrd,opt.sqfs}` -
    /// from ROUTEDOCK_BYPASS_IMAGE or a build next to the program (`dist/bypass`), else downloaded from this
    /// version's GitHub release (checked against its SHA256SUMS.txt). Every VM must be off: a running one uses it.
    fn ensure_image(&mut self, progress: &dyn Fn(&str)) -> Result<(), String> {
        let dir = self.dir();
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let stamp = dir.join("base.version");
        let want = crate::update::current_version().to_string();
        let have = std::fs::read_to_string(&stamp).unwrap_or_default();
        if image_ready(&dir) && have.trim() == want {
            return Ok(());
        }
        if self.used.values().any(|u| u.engine == Engine::HyperV) {
            return Err(tr("Stop the cards that use the direct line first"));
        }
        let zip = match local_image() {
            Some(p) => p,
            None => download_image(&dir, progress)?,
        };
        unpack_image(&zip, &dir)?;
        if zip.starts_with(&dir) {
            let _ = std::fs::remove_file(&zip);
        }
        std::fs::write(&stamp, want).map_err(|e| e.to_string())?;
        Ok(())
    }
}

/// QEMU's two release files on this PC.
#[cfg(windows)]
pub struct QemuFiles {
    program: PathBuf,
    guest: PathBuf,
    /// downloaded: deleted once done with
    temporary: bool,
}

#[cfg(windows)]
impl Drop for QemuFiles {
    fn drop(&mut self) {
        if self.temporary {
            let _ = std::fs::remove_file(&self.program);
            let _ = std::fs::remove_file(&self.guest);
        }
    }
}

#[cfg(windows)]
fn qemu_stamp(dir: &Path) -> PathBuf {
    qemu::root(dir).join("version")
}

/// QEMU as it is on this PC: "none", "old" (got by another version of RouteDock; it still runs) or "ready".
#[cfg(windows)]
pub fn qemu_state() -> &'static str {
    let dir = data_dir();
    if !qemu::ready(&dir) {
        "none"
    } else if std::fs::read_to_string(qemu_stamp(&dir)).unwrap_or_default().trim() != crate::update::current_version() {
        "old"
    } else {
        "ready"
    }
}

/// QEMU and its guest from this version's release (checked against its SHA256SUMS.txt), or built on this PC
/// (`dist/bypass` above the program). `progress`: how many percent of both. The hub is not needed for it: VMs go on.
#[cfg(windows)]
pub fn get_qemu(progress: &dyn Fn(u64), cancelled: &dyn Fn() -> bool) -> Result<QemuFiles, crate::update::FetchError> {
    use crate::update::FetchError::Failed;
    if let (Some(program), Some(guest)) = (built_here(&[QEMU_ZIP]), built_here(&[QEMU_GUEST_ZIP])) {
        return Ok(QemuFiles { program, guest, temporary: false });
    }
    let dir = data_dir();
    std::fs::create_dir_all(&dir).map_err(|e| Failed(e.to_string()))?;
    let rel = crate::update::release_for_tag(&format!("v{}", crate::update::current_version())).map_err(Failed)?;
    let size = |n: &str| rel.assets.get(n).map_or(0, |a| a.1);
    let all = (size(QEMU_ZIP) + size(QEMU_GUEST_ZIP)).max(1);
    let said = std::cell::Cell::new(u64::MAX);
    let tell = |done: u64| {
        let pct = (done * 100 / all).min(100);
        if said.replace(pct) != pct {
            progress(pct);
        }
    };
    let program = crate::update::fetch_verified(&rel, QEMU_ZIP, &dir, &|done, _| tell(done), cancelled)?;
    // (deleted if the second fails)
    let mut files = QemuFiles { program, guest: PathBuf::new(), temporary: true };
    let before = size(QEMU_ZIP);
    files.guest = crate::update::fetch_verified(&rel, QEMU_GUEST_ZIP, &dir, &|done, _| tell(before + done), cancelled)?;
    Ok(files)
}

/// A zip's files as the folder `to`: unpacked next to it first, so a bad zip leaves what was there.
#[cfg(windows)]
fn unpack_folder(zip: &Path, to: &Path) -> Result<(), String> {
    let text = |e: std::io::Error| e.to_string();
    let tmp = to.with_extension("new");
    if tmp.is_dir() {
        std::fs::remove_dir_all(&tmp).map_err(text)?;
    }
    std::fs::create_dir_all(&tmp).map_err(text)?;
    let mut archive = zip::ZipArchive::new(std::fs::File::open(zip).map_err(text)?).map_err(|e| e.to_string())?;
    archive.extract(&tmp).map_err(|e| e.to_string())?;
    if to.is_dir() {
        patiently(|| std::fs::remove_dir_all(to)).map_err(text)?;
    }
    patiently(|| std::fs::rename(&tmp, to)).map_err(text)
}

/// `f`, again for up to 5 seconds while Windows refuses it: a virus scanner may have a file open that was just written.
#[cfg(windows)]
fn patiently(f: impl Fn() -> std::io::Result<()>) -> std::io::Result<()> {
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        match f() {
            // (access denied, or a sharing violation)
            Err(e) if matches!(e.raw_os_error(), Some(5 | 32)) && Instant::now() < until => {
                std::thread::sleep(Duration::from_millis(100))
            }
            r => return r,
        }
    }
}

/// this system's guest is unpacked in `dir`
fn image_ready(dir: &Path) -> bool {
    if cfg!(target_os = "macos") {
        ["vmlinux", "initrd", "opt.sqfs"].iter().all(|f| dir.join("mac").join(f).is_file())
    } else {
        helper::base_path(dir).is_file()
    }
}

/// an image built on this PC: ROUTEDOCK_BYPASS_IMAGE (a zip, or Windows' .vhdx itself), or dist/bypass/ above the
/// program (development)
fn local_image() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("ROUTEDOCK_BYPASS_IMAGE").map(PathBuf::from).filter(|p| p.is_file()) {
        return Some(p);
    }
    built_here(if cfg!(target_os = "macos") { &[IMAGE_ZIP] } else { &[IMAGE_NAME, IMAGE_ZIP] })
}

/// the first of these files in dist/bypass/ above the program
fn built_here(names: &[&str]) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    exe.ancestors()
        .skip(1)
        .take(6)
        .flat_map(|d| names.iter().map(move |n| d.join("dist").join("bypass").join(n)))
        .find(|p| p.is_file())
}

/// the zip (or Windows' bare .vhdx) -> `dir`: Windows base.vhdx, macOS mac/{vmlinux,initrd,opt.sqfs}
fn unpack_image(src: &Path, dir: &Path) -> Result<(), String> {
    let part = |p: PathBuf| p.with_extension("part");
    if src.extension().is_some_and(|e| e.eq_ignore_ascii_case("vhdx")) {
        let base = helper::base_path(dir);
        std::fs::copy(src, part(base.clone())).map_err(|e| e.to_string())?;
        let _ = std::fs::remove_file(&base);
        return std::fs::rename(part(base.clone()), &base).map_err(|e| e.to_string());
    }
    let file = std::fs::File::open(src).map_err(|e| e.to_string())?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
    let wanted: Vec<(&str, PathBuf)> = if cfg!(target_os = "macos") {
        ["vmlinux", "initrd", "opt.sqfs"].iter().map(|f| (*f, dir.join("mac").join(f))).collect()
    } else {
        vec![(IMAGE_NAME, helper::base_path(dir))]
    };
    for (name, to) in wanted {
        if let Some(d) = to.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        let mut entry = archive.by_name(name).map_err(|e| format!("{name}: {e}"))?;
        let tmp = part(to.clone());
        let mut out = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
        std::io::copy(&mut entry, &mut out).map_err(|e| e.to_string())?;
        drop(out);
        // (a VM still off with a disk on the old image keeps nothing: each start makes a new disk)
        let _ = std::fs::remove_file(&to);
        std::fs::rename(&tmp, &to).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// this version's release zip for this system, downloaded into `dir` and checked against SHA256SUMS.txt
fn download_image(dir: &Path, progress: &dyn Fn(&str)) -> Result<PathBuf, String> {
    let tag = format!("v{}", crate::update::current_version());
    let rel = crate::update::release_for_tag(&tag)?;
    let last = Mutex::new(Instant::now());
    crate::update::fetch_verified(
        &rel,
        IMAGE_ZIP,
        dir,
        &|done, total| {
            let mut l = last.locked();
            if l.elapsed() > Duration::from_millis(500) && total > 0 {
                *l = Instant::now();
                progress(&tr("Downloading the VM image... {pct}%").replace("{pct}", &(done * 100 / total).to_string()));
            }
        },
        &|| false,
    )
    .map_err(|e| match e {
        crate::update::FetchError::Failed(m) => m,
        crate::update::FetchError::Cancelled => tr("Cancelled"),
    })
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn a_folder_is_replaced_only_by_a_good_zip() {
        let dir = std::env::temp_dir().join(format!("routedock-unpack-{}", crate::util::random_hex(6)));
        let to = dir.join("bin");
        std::fs::create_dir_all(&to).unwrap();
        std::fs::write(to.join("old.txt"), "old").unwrap();
        let zip = dir.join("a.zip");
        std::fs::write(&zip, "not a zip").unwrap();
        assert!(unpack_folder(&zip, &to).is_err() && to.join("old.txt").is_file());
        let mut w = zip::ZipWriter::new(std::fs::File::create(&zip).unwrap());
        w.start_file("share/x.bin", zip::write::SimpleFileOptions::default()).unwrap();
        w.write_all(b"new").unwrap();
        w.finish().unwrap();
        unpack_folder(&zip, &to).unwrap();
        assert_eq!(std::fs::read(to.join("share/x.bin")).unwrap(), b"new");
        assert!(!to.join("old.txt").exists());
        // (another program looks at a file in it for a moment)
        let open = std::fs::File::open(to.join("share/x.bin")).unwrap();
        assert!(std::fs::rename(&to, dir.join("other")).is_err());
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            drop(open);
        });
        patiently(|| std::fs::rename(&to, dir.join("other"))).unwrap();
        t.join().unwrap();
        patiently(|| std::fs::remove_dir_all(&dir)).unwrap();
    }
}
