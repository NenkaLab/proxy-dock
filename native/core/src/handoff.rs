//! The cards' sing-box processes kept running across a restart of ProxyDock (a restart from Settings, an update).
//!
//! The old copy stops reading its engines' output and writes a package: its pid, the raw values of the job's
//! handle and of each engine's process and output pipes, the engine's Clash API and a hash of the settings it runs.
//! It starts the new copy with `--adopt <package>` and waits. The new copy copies those handles into itself
//! (DuplicateHandle out of the old process: this also works when one of the two is elevated), starts reading the
//! pipes at once (sing-box must never block on a full pipe), then deletes the package: the old copy's sign that it
//! may quit. Later, when the manager starts a card, the engine takes over the running sing-box if the settings it
//! would start are exactly the ones running (`Engine::start`); otherwise the old process ends and a new one starts.
//!
//! The job's handle is the safety net: whoever holds it last takes the engines with it when it ends, so nothing is
//! left behind if either copy dies on the way.
//!
//! Linux and macOS: the copy does not start another one but becomes it (exec, once it has shut down): the same
//! process, so sing-box stays its child, and the pipes stay open (their close-on-exec flag cleared). The package
//! carries the pipes' numbers; the new image checks that it is that process. Only the restart works this way (an
//! update there is installed as before). Engines a crash left running are ended at the next start
//! (`crate::singbox::process::end_leftovers`).

use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// the package's format (a newer copy still reads an older one's)
pub const VERSION: u64 = 1;

/// One engine as the old copy hands it over (raw handle values in the old process).
#[derive(Debug, Clone, PartialEq)]
pub struct Detached {
    pub id: String,
    pub pid: u32,
    pub process: usize,
    /// stdout, stderr (the read ends)
    pub pipes: Vec<usize>,
    pub api_port: u16,
    pub api_secret: String,
    /// SHA-256 of the settings sing-box runs (hex)
    pub config_sha: String,
    /// the automatic IP version's probe inbound (port, secret), when the card has one
    pub probe: Option<(u16, String)>,
    /// the program it runs (an update that replaces it ends the engine instead of passing it on)
    pub exe: String,
    /// a file of output lines read but not handled yet (an updater that held the engine for a while)
    pub backlog: Option<String>,
}

/// What else the new copy needs to carry on as the old one was.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Package {
    pub cards: Vec<Detached>,
    /// every card that ran (the detached ones and those that will start again)
    pub running: Vec<String>,
    /// the system proxy was left set for the PC block's card
    pub pc_kept: bool,
}

/// where the package is written (next to the settings, in the user's own folder)
pub fn package_path(config_path: &Path) -> PathBuf {
    config_path.with_file_name("handoff.json")
}

fn to_json(p: &Package, pid: u32, job: usize) -> Value {
    let cards: Vec<Value> = p
        .cards
        .iter()
        .map(|c| {
            json!({"id": c.id, "pid": c.pid, "process": c.process, "pipes": c.pipes, "api_port": c.api_port,
                "api_secret": c.api_secret, "config_sha": c.config_sha,
                "probe_port": c.probe.as_ref().map(|p| p.0), "probe_secret": c.probe.as_ref().map(|p| p.1.clone()),
                "exe": c.exe, "backlog": c.backlog})
        })
        .collect();
    json!({"version": VERSION, "pid": pid, "job": job, "cards": cards, "running": p.running, "pc_kept": p.pc_kept})
}

fn from_json(v: &Value) -> Option<(Package, u32, usize)> {
    if v["version"].as_u64()? > VERSION {
        return None;
    }
    let pid = v["pid"].as_u64()? as u32;
    let job = v["job"].as_u64().unwrap_or(0) as usize;
    let cards = v["cards"]
        .as_array()?
        .iter()
        .filter_map(|c| {
            Some(Detached {
                id: c["id"].as_str()?.to_string(),
                pid: c["pid"].as_u64()? as u32,
                process: c["process"].as_u64()? as usize,
                pipes: c["pipes"].as_array()?.iter().filter_map(|h| h.as_u64().map(|h| h as usize)).collect(),
                api_port: c["api_port"].as_u64()? as u16,
                api_secret: c["api_secret"].as_str()?.to_string(),
                config_sha: c["config_sha"].as_str()?.to_string(),
                probe: c["probe_port"]
                    .as_u64()
                    .zip(c["probe_secret"].as_str())
                    .map(|(port, secret)| (port as u16, secret.to_string())),
                exe: c["exe"].as_str().unwrap_or("").to_string(),
                backlog: c["backlog"].as_str().map(String::from),
            })
        })
        .collect();
    let running = v["running"].as_array()?.iter().filter_map(|x| x.as_str().map(String::from)).collect();
    Some((Package { cards, running, pc_kept: v["pc_kept"] == json!(true) }, pid, job))
}

/// The old copy: write the package (the Clash API secrets in it: the file is the user's own, and short-lived).
pub fn write(path: &Path, package: &Package) -> std::io::Result<()> {
    let job = crate::singbox::process::job_handle();
    let text = to_json(package, std::process::id(), job).to_string();
    crate::singbox::process::write_private(path, &text)
}

/// The old copy: wait until the new one took the package (it deletes it). False after `timeout`: the package is
/// removed so no later start reads it, and the engines end with this copy.
pub fn wait_taken(path: &Path, timeout: Duration) -> bool {
    let until = Instant::now() + timeout;
    while Instant::now() < until {
        if !path.exists() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = std::fs::remove_file(path);
    false
}

/// lines read from an adopted engine's pipes until its card takes them (then None once per pipe that closed)
const LINES_KEPT: usize = 20_000;

/// An engine this copy took over, waiting for its card to start.
pub struct Adopted {
    pub id: String,
    pub process: Process,
    pub lines: mpsc::Receiver<Option<String>>,
    /// how many pipes feed `lines`
    pub pipes: usize,
    pub api_port: u16,
    pub api_secret: String,
    pub config_sha: String,
    pub probe: Option<(u16, String)>,
    pub exe: String,
    /// copies of the pipes' handles and the threads reading them (for the next handover)
    pub keep_pipes: Vec<std::fs::File>,
    pub readers: Vec<std::thread::JoinHandle<()>>,
    /// stops those threads (Linux / macOS: a handover)
    pub stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

#[derive(Default)]
struct Received {
    cards: HashMap<String, Adopted>,
    running: Vec<String>,
    pc_kept: bool,
    taken: bool,
}

static RECEIVED: Mutex<Option<Received>> = Mutex::new(None);

fn received() -> std::sync::MutexGuard<'static, Option<Received>> {
    RECEIVED.lock().unwrap_or_else(|e| e.into_inner())
}

/// the engine of card `id`, if this copy took one over for it
pub fn take(id: &str) -> Option<Adopted> {
    received().as_mut().and_then(|r| r.cards.remove(id))
}

/// whether this copy was started with a package it read
pub fn was_received() -> bool {
    received().is_some()
}

/// The cards that ran in the old copy, once (the controller starts them again).
pub fn take_running() -> Vec<String> {
    let mut r = received();
    match r.as_mut() {
        Some(r) if !r.taken => {
            r.taken = true;
            r.running.clone()
        }
        _ => vec![],
    }
}

/// the cards that ran in the old copy (without taking them: `take_running` still gives them once)
pub fn running() -> Vec<String> {
    received().as_ref().map(|r| r.running.clone()).unwrap_or_default()
}

/// how many engines this copy holds (taken over and not ended)
pub fn held() -> usize {
    received().as_ref().map_or(0, |r| r.cards.len())
}

/// the engines this copy took over and still holds (their processes are not left over from a crash)
pub fn adopted_pids() -> Vec<u32> {
    received().as_ref().map(|r| r.cards.values().map(|a| a.process.pid).collect()).unwrap_or_default()
}

/// the old copy left the system proxy set
pub fn pc_kept() -> bool {
    received().as_ref().is_some_and(|r| r.pc_kept)
}

/// End the adopted engines of cards not in `keep` (cards that are gone from the settings).
pub fn discard_except(keep: &HashSet<String>) {
    let gone: Vec<Adopted> = {
        let mut r = received();
        let Some(r) = r.as_mut() else { return };
        let ids: Vec<String> = r.cards.keys().filter(|id| !keep.contains(*id)).cloned().collect();
        ids.iter().filter_map(|id| r.cards.remove(id)).collect()
    };
    for mut a in gone {
        a.process.kill();
    }
}

/// End the engines held for cards that run one of `exes` (an update replaces those programs).
pub fn discard_using(exes: &[PathBuf]) {
    let norm = |p: &Path| std::path::absolute(p).unwrap_or(p.to_path_buf()).display().to_string().to_lowercase();
    let exes: Vec<String> = exes.iter().map(|p| norm(p)).collect();
    let gone: Vec<Adopted> = {
        let mut r = received();
        let Some(r) = r.as_mut() else { return };
        let ids: Vec<String> =
            r.cards.iter().filter(|(_, a)| exes.contains(&norm(Path::new(&a.exe)))).map(|(id, _)| id.clone()).collect();
        ids.iter().filter_map(|id| r.cards.remove(id)).collect()
    };
    for mut a in gone {
        a.process.kill();
    }
}

/// Pass every engine this copy holds on to the next one (an updater, once the files are in place): their pipes
/// stop being read here, what was read and not handled goes into a backlog file next to the package, and the
/// package is written. The handles stay open until this process ends.
#[cfg(windows)]
pub fn export(path: &Path) -> std::io::Result<Package> {
    use std::os::windows::io::{AsRawHandle, IntoRawHandle};
    let (cards, running, pc_kept) = {
        let mut r = received();
        let r = r.get_or_insert_with(Received::default);
        (std::mem::take(&mut r.cards), r.running.clone(), r.pc_kept)
    };
    let mut out = vec![];
    for (id, a) in cards {
        let until = Instant::now() + Duration::from_secs(3);
        while a.readers.iter().any(|t| !t.is_finished()) && Instant::now() < until {
            for t in a.readers.iter().filter(|t| !t.is_finished()) {
                unsafe { windows_sys::Win32::System::IO::CancelSynchronousIo(t.as_raw_handle() as _) };
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let lines: Vec<String> = a.lines.try_iter().flatten().collect();
        let backlog = (!lines.is_empty()).then(|| {
            let b = path.with_file_name(format!("handoff-{id}.backlog"));
            let _ = crate::singbox::process::write_private(&b, &(lines.join("\n") + "\n"));
            b.display().to_string()
        });
        out.push(Detached {
            id,
            pid: a.process.pid,
            process: a.process.into_raw(),
            pipes: a.keep_pipes.into_iter().map(|f| f.into_raw_handle() as usize).collect(),
            api_port: a.api_port,
            api_secret: a.api_secret,
            config_sha: a.config_sha,
            probe: a.probe,
            exe: a.exe,
            backlog,
        });
    }
    let package = Package { cards: out, running, pc_kept };
    write(path, &package)?;
    Ok(package)
}

/// The packages' cards' raw handles, written again for another try (an updater putting the old version back).
pub fn write_again(path: &Path, package: &Package) -> std::io::Result<()> {
    write(path, package)
}

/// A process taken over (its handle in this process; Linux / macOS: a child of this process, by its pid).
pub struct Process {
    #[cfg(windows)]
    handle: std::os::windows::io::OwnedHandle,
    pub pid: u32,
    /// its exit code once waited for (Linux / macOS: a child is waited for only once)
    #[cfg(unix)]
    code: Option<i32>,
}

impl Process {
    /// end it and wait (at most 5 s) until it has
    pub fn kill(&mut self) {
        #[cfg(windows)]
        unsafe {
            use std::os::windows::io::AsRawHandle;
            use windows_sys::Win32::System::Threading::{TerminateProcess, WaitForSingleObject};
            let h = self.handle.as_raw_handle() as _;
            TerminateProcess(h, 1);
            WaitForSingleObject(h, 5000);
        }
        #[cfg(unix)]
        if self.code.is_none() {
            unsafe { libc::kill(self.pid as i32, libc::SIGKILL) };
            self.code = self.wait(Some(Duration::from_secs(5)));
        }
    }

    /// wait for the child (at most `limit`); its exit code (a signal: 128 + its number)
    #[cfg(unix)]
    fn wait(&mut self, limit: Option<Duration>) -> Option<i32> {
        let until = limit.map(|l| Instant::now() + l);
        loop {
            let mut status = 0;
            let flags = if until.is_some() { libc::WNOHANG } else { 0 };
            match unsafe { libc::waitpid(self.pid as i32, &mut status, flags) } {
                0 => {}
                r if r > 0 => {
                    return Some(if libc::WIFEXITED(status) {
                        libc::WEXITSTATUS(status)
                    } else {
                        128 + libc::WTERMSIG(status)
                    });
                }
                _ if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted => continue,
                _ => return None,
            }
            if until.is_some_and(|u| Instant::now() >= u) {
                return None;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// its exit code, once it ended (waits for it)
    pub fn exit_code(&mut self) -> Option<i32> {
        #[cfg(windows)]
        unsafe {
            use std::os::windows::io::AsRawHandle;
            use windows_sys::Win32::System::Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject};
            let h = self.handle.as_raw_handle() as _;
            WaitForSingleObject(h, INFINITE);
            let mut code = 0u32;
            (GetExitCodeProcess(h, &mut code) != 0).then_some(code as i32)
        }
        #[cfg(unix)]
        {
            if self.code.is_none() {
                self.code = self.wait(None);
            }
            self.code
        }
        #[cfg(not(any(windows, unix)))]
        None
    }

    /// its handle's raw value, left open (handed over again: the next copy copies it)
    #[cfg(windows)]
    pub fn into_raw(self) -> usize {
        use std::os::windows::io::IntoRawHandle;
        self.handle.into_raw_handle() as usize
    }

    /// Linux / macOS: the child's pid stands for it (the process that becomes the next copy is its parent)
    #[cfg(unix)]
    pub fn into_raw(self) -> usize {
        self.pid as usize
    }

    /// a child of this process, by its pid (Linux / macOS)
    #[cfg(unix)]
    pub(crate) fn child(pid: u32) -> Process {
        Process { pid, code: None }
    }

    /// still running
    pub fn alive(&self) -> bool {
        #[cfg(windows)]
        unsafe {
            use std::os::windows::io::AsRawHandle;
            use windows_sys::Win32::System::Threading::WaitForSingleObject;
            WaitForSingleObject(self.handle.as_raw_handle() as _, 0) == 0x102 // WAIT_TIMEOUT
        }
        #[cfg(unix)]
        {
            // (looked at without being waited for: its exit code stays for `exit_code`)
            let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
            let r = unsafe {
                libc::waitid(
                    libc::P_PID,
                    self.pid as libc::id_t,
                    &mut info,
                    libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
                )
            };
            self.code.is_none() && r == 0 && unsafe { info.si_pid() } == 0
        }
        #[cfg(not(any(windows, unix)))]
        false
    }
}

/// The new copy: take the package at `path` (its handles copied into this process, the pipes read from now on),
/// then delete it. Returns how many engines were taken over.
#[cfg(windows)]
pub fn receive(path: &Path) -> Result<usize, String> {
    use std::os::windows::io::{FromRawHandle, OwnedHandle};
    use windows_sys::Win32::Foundation::{CloseHandle, DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcess, PROCESS_DUP_HANDLE};

    let text = std::fs::read_to_string(path).map_err(|e| e.to_string());
    let _ = std::fs::remove_file(path);
    let v: Value = serde_json::from_str(&text?).map_err(|e| e.to_string())?;
    let (package, pid, job) = from_json(&v).ok_or("unreadable handoff package")?;
    let mut got = Received { running: package.running, pc_kept: package.pc_kept, ..Default::default() };
    let old = unsafe { OpenProcess(PROCESS_DUP_HANDLE, 0, pid) };
    if old.is_null() {
        *received() = Some(got);
        return Err(std::io::Error::last_os_error().to_string());
    }
    let copy = |h: usize| -> Option<OwnedHandle> {
        let mut out: HANDLE = std::ptr::null_mut();
        let ok =
            unsafe { DuplicateHandle(old, h as HANDLE, GetCurrentProcess(), &mut out, 0, 0, DUPLICATE_SAME_ACCESS) };
        (ok != 0).then(|| unsafe { OwnedHandle::from_raw_handle(out as _) })
    };
    // the job first: the engines live on once this copy holds it, and the next ones join it
    let job = (job != 0).then(|| copy(job)).flatten();
    let has_job = job.is_some();
    if let Some(j) = job {
        use std::os::windows::io::IntoRawHandle;
        crate::singbox::process::set_job(j.into_raw_handle() as usize);
    }
    for c in package.cards {
        let Some(process) = copy(c.process) else { continue };
        let mut process = Process { handle: process, pid: c.pid };
        let pipes: Vec<OwnedHandle> = c.pipes.iter().filter_map(|h| copy(*h)).collect();
        // (without the job the engine ends with the old copy; with a pipe missing its lines cannot be read)
        if !has_job || pipes.len() != c.pipes.len() || !process.alive() {
            if has_job {
                process.kill();
            }
            continue;
        }
        let (tx, rx) = mpsc::sync_channel::<Option<String>>(LINES_KEPT);
        // (the lines an updater read meanwhile come first)
        if let Some(b) = &c.backlog {
            for line in std::fs::read_to_string(b).unwrap_or_default().lines() {
                let _ = tx.try_send(Some(line.to_string()));
            }
            let _ = std::fs::remove_file(b);
        }
        let n = pipes.len();
        let mut keep_pipes = vec![];
        let mut readers = vec![];
        for p in pipes {
            let tx = tx.clone();
            let file = std::fs::File::from(p);
            let Ok(copy) = file.try_clone() else { continue };
            keep_pipes.push(copy);
            readers.push(std::thread::spawn(move || {
                use std::io::BufRead;
                for line in std::io::BufReader::new(file).split(b'\n').map_while(Result::ok) {
                    // (a card that never takes its lines must not fill the memory: the oldest stay)
                    if let Err(mpsc::TrySendError::Disconnected(_)) =
                        tx.try_send(Some(String::from_utf8_lossy(&line).into_owned()))
                    {
                        break;
                    }
                }
                let _ = tx.send(None);
            }));
        }
        got.cards.insert(
            c.id.clone(),
            Adopted {
                id: c.id,
                process,
                lines: rx,
                pipes: n,
                api_port: c.api_port,
                api_secret: c.api_secret,
                config_sha: c.config_sha,
                probe: c.probe,
                exe: c.exe,
                keep_pipes,
                readers,
                stop: Default::default(),
            },
        );
    }
    unsafe { CloseHandle(old) };
    let n = got.cards.len();
    *received() = Some(got);
    Ok(n)
}

/// The new copy (Linux / macOS: the same process, after exec): take the package at `path`, its pipes read from
/// now on, then delete it. Returns how many engines were taken over.
#[cfg(unix)]
pub fn receive(path: &Path) -> Result<usize, String> {
    use std::os::fd::FromRawFd;
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string());
    let _ = std::fs::remove_file(path);
    let v: Value = serde_json::from_str(&text?).map_err(|e| e.to_string())?;
    let (package, pid, _) = from_json(&v).ok_or("unreadable handoff package")?;
    let mut got = Received { running: package.running, pc_kept: package.pc_kept, ..Default::default() };
    // (the pipes' numbers mean something only in the process that wrote them)
    if pid != std::process::id() {
        *received() = Some(got);
        return Err("the package is another process's".into());
    }
    for c in package.cards {
        // the pipes: open here (inherited through exec), closed again on the next exec
        let fds: Vec<i32> = c.pipes.iter().map(|&fd| fd as i32).collect();
        let open = |fd: i32| unsafe { libc::fcntl(fd, libc::F_GETFD) } != -1;
        let mut process = Process::child(c.pid);
        if fds.len() != 2 || !fds.iter().all(|&fd| open(fd)) || !process.alive() {
            process.kill();
            for &fd in fds.iter().filter(|&&fd| open(fd)) {
                unsafe { libc::close(fd) };
            }
            continue;
        }
        let pipes: Vec<std::fs::File> = fds
            .iter()
            .map(|&fd| {
                unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
                unsafe { std::fs::File::from_raw_fd(fd) }
            })
            .collect();
        let (tx, rx) = mpsc::sync_channel::<Option<String>>(LINES_KEPT);
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut keep_pipes = vec![];
        let mut readers = vec![];
        for file in pipes {
            let Ok(copy) = file.try_clone() else { continue };
            keep_pipes.push(copy);
            let tx = tx.clone();
            // (a card that never takes its lines must not fill the memory: the oldest stay)
            readers.push(pump(file, stop.clone(), move |line| {
                !matches!(tx.try_send(line), Err(mpsc::TrySendError::Disconnected(_)))
            }));
        }
        got.cards.insert(
            c.id.clone(),
            Adopted {
                id: c.id,
                process,
                lines: rx,
                pipes: keep_pipes.len(),
                api_port: c.api_port,
                api_secret: c.api_secret,
                config_sha: c.config_sha,
                probe: c.probe,
                exe: c.exe,
                keep_pipes,
                readers,
                stop,
            },
        );
    }
    let n = got.cards.len();
    *received() = Some(got);
    Ok(n)
}

#[cfg(not(any(windows, unix)))]
pub fn receive(path: &Path) -> Result<usize, String> {
    let _ = std::fs::remove_file(path);
    Err("not supported on this system".into())
}

/// Linux / macOS: a thread reading one of sing-box's pipes line by line into `send` (None when it closes; `send`
/// false: stop). Unlike a plain read it can be stopped (`stop`), what sing-box writes then waiting in the pipe for
/// the next copy: it looks at the pipe a tenth of a second at a time.
#[cfg(unix)]
pub(crate) fn pump(
    file: std::fs::File,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    mut send: impl FnMut(Option<String>) -> bool + Send + 'static,
) -> std::thread::JoinHandle<()> {
    use std::io::{ErrorKind, Read};
    use std::os::fd::AsRawFd;
    std::thread::spawn(move || {
        let mut file = file;
        let fd = file.as_raw_fd();
        let mut buf = vec![0u8; 64 * 1024];
        let mut pending: Vec<u8> = vec![];
        let line = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
        while !stop.load(std::sync::atomic::Ordering::SeqCst) {
            let mut p = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
            if unsafe { libc::poll(&mut p, 1, 100) } == 0 {
                continue;
            }
            match file.read(&mut buf) {
                Ok(n) if n > 0 => {
                    pending.extend_from_slice(&buf[..n]);
                    while let Some(i) = pending.iter().position(|&b| b == b'\n') {
                        let l: Vec<u8> = pending.drain(..=i).collect();
                        if !send(Some(line(&l[..l.len() - 1]))) {
                            return;
                        }
                    }
                }
                Err(e) if matches!(e.kind(), ErrorKind::Interrupted | ErrorKind::WouldBlock) => {}
                // closed: sing-box ended
                _ => {
                    if !pending.is_empty() {
                        send(Some(line(&pending)));
                    }
                    send(None);
                    return;
                }
            }
        }
        // stopped: a line half read goes along (the rest of it comes to the next copy)
        if !pending.is_empty() {
            send(Some(line(&pending)));
        }
    })
}

/// SHA-256 of a text, hex
pub fn sha(text: &str) -> String {
    use sha2::{Digest, Sha256};
    crate::util::hex(&Sha256::digest(text.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_round_trip() {
        let p = Package {
            cards: vec![Detached {
                id: "c1".into(),
                pid: 42,
                process: 0x1a4,
                pipes: vec![0x1b0, 0x1b4],
                api_port: 38013,
                api_secret: "s".into(),
                config_sha: sha("{}"),
                probe: Some((5555, "p".into())),
                exe: r"C:\p\bin\sing-box.exe".into(),
                backlog: None,
            }],
            running: vec!["c1".into(), "c2".into()],
            pc_kept: true,
        };
        let v = to_json(&p, 7, 0x88);
        assert_eq!(from_json(&v), Some((p, 7, 0x88)));
        // a newer package than this copy knows is not read
        let mut newer = v.clone();
        newer["version"] = json!(VERSION + 1);
        assert_eq!(from_json(&newer), None);
    }
}
