//! The system proxy put back when ProxyDock ends without doing it itself (killed from the Task Manager, a crash):
//! otherwise the PC keeps pointing its apps at a port nothing listens on, and has no internet until ProxyDock
//! starts again.
//!
//! While the system proxy is ours, a marker next to the settings (`pc-proxy.json`) holds the PC's own values, the
//! server we set and the pid of the copy that set it. A small guard (ProxyDock started again with [`ARG`]) waits
//! on a pipe from that copy; the pipe breaks when the copy ends, however it ends. The guard then reads the marker:
//! gone means the copy put the settings back itself (or handed over to the next copy on a restart); there, and
//! still ours, the PC's own values go back. A system proxy someone changed since is left as it is.
//!
//! The next start still puts the values back if the guard could not (the PC block's `applied` in the settings).

use serde_json::{Map, Value, json};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// the first argument of a guard process
pub const ARG: &str = "--pc-guard";

/// the marker's file name (next to the settings file)
pub const FILE: &str = "pc-proxy.json";

/// the program the guard runs as (the app sets it to itself; unset, no guard starts: tests in-process)
static EXE: Mutex<Option<PathBuf>> = Mutex::new(None);

pub fn set_exe(exe: PathBuf) {
    *EXE.lock().unwrap_or_else(|e| e.into_inner()) = Some(exe);
}

fn exe() -> Option<PathBuf> {
    EXE.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Write the marker: the system proxy is now `server`, `backup` the PC's own values, set by the process `pid`.
pub fn arm(path: &Path, pid: u32, server: &str, backup: &Value) -> std::io::Result<()> {
    let mut m = json!({"pid": pid, "server": server, "backup": backup});
    // (tests: the guard writes the same test keys)
    if let Some((run, inet)) = crate::platform::test_keys() {
        m["keys"] = json!([run, inet]);
    }
    crate::singbox::process::write_private(path, &m.to_string())
}

/// the system proxy is no longer ours (put back, or handed over)
pub fn disarm(path: &Path) {
    let _ = std::fs::remove_file(path);
}

/// Whether the system proxy is still the one we set (`server`, switched on): only then is it ours to put back.
/// (An IPv6 address may read back without its brackets on macOS and Linux.)
pub fn still_ours(server: &str) -> bool {
    let plain = |s: &str| s.replace(['[', ']'], "");
    crate::platform::get_system_proxy().is_ok_and(|now| {
        now.get("ProxyServer").and_then(Value::as_str).is_some_and(|s| plain(s) == plain(server))
            && now.get("ProxyEnable").and_then(Value::as_u64) == Some(1)
    })
}

/// What the guard found when its copy ended.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// no marker: put back already (or handed over)
    Nothing,
    /// the marker is another copy's (the one taking over)
    NotMine,
    /// changed by someone since: left as it is, the marker removed
    Changed,
    /// the PC's own values written back
    PutBack,
}

/// The guard's work once the copy `pid` has ended: the PC's own values back if the marker is still that copy's and
/// the system proxy still ours.
pub fn put_back(path: &Path, pid: u32) -> Result<Outcome, String> {
    let Ok(text) = std::fs::read_to_string(path) else { return Ok(Outcome::Nothing) };
    let m: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    if m["pid"].as_u64() != Some(pid as u64) {
        return Ok(Outcome::NotMine);
    }
    if let Some([run, inet]) = m["keys"].as_array().map(Vec::as_slice) {
        crate::platform::set_test_keys(run.as_str().unwrap_or(""), inet.as_str().unwrap_or(""));
    }
    let outcome = if still_ours(m["server"].as_str().unwrap_or("")) {
        let backup: Map<String, Value> = m["backup"].as_object().cloned().unwrap_or_default();
        crate::platform::set_system_proxy(&backup)?;
        Outcome::PutBack
    } else {
        Outcome::Changed
    };
    disarm(path);
    Ok(outcome)
}

/// A running guard: its pipe stays open while this lives.
pub struct Guard {
    child: Child,
    pipe: Option<ChildStdin>,
}

impl Guard {
    /// Let it go (a clean quit, the marker already handled) and wait for it to end, so that nothing of this copy
    /// runs on (an update replaces the program file).
    pub fn finish(mut self, timeout: Duration) {
        drop(self.pipe.take());
        let until = Instant::now() + timeout;
        while Instant::now() < until {
            if !matches!(self.child.try_wait(), Ok(None)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Start a guard for the marker `path` of this process (None when no program is set for it).
pub fn spawn(path: &Path) -> Option<std::io::Result<Guard>> {
    let exe = exe()?;
    let start = |flags: u32| {
        let mut c = Command::new(&exe);
        c.arg(ARG).arg(path).arg(std::process::id().to_string());
        c.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            c.creation_flags(flags);
        }
        let _ = flags;
        c.spawn()
    };
    // (Windows: out of a job this copy may run in, so that it outlives it; not every job allows that)
    #[cfg(windows)]
    let spawned = {
        use windows_sys::Win32::System::Threading::{CREATE_BREAKAWAY_FROM_JOB, CREATE_NO_WINDOW};
        start(CREATE_BREAKAWAY_FROM_JOB | CREATE_NO_WINDOW).or_else(|_| start(CREATE_NO_WINDOW))
    };
    #[cfg(not(windows))]
    let spawned = start(0);
    Some(spawned.map(|mut child| {
        let pipe = child.stdin.take();
        Guard { child, pipe }
    }))
}

/// The guard process: `<marker path> <pid>`. Waits until the pipe from that copy breaks, then [`put_back`].
pub fn main(args: &[String]) -> i32 {
    let (Some(path), Some(pid)) = (args.first(), args.get(1).and_then(|p| p.parse::<u32>().ok())) else {
        return 2;
    };
    let mut buf = [0u8; 64];
    let mut stdin = std::io::stdin();
    while matches!(stdin.read(&mut buf), Ok(n) if n > 0) {}
    match put_back(Path::new(path), pid) {
        Ok(_) => 0,
        Err(_) => 1,
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::platform;

    /// the registry key of these tests (never the real Internet Settings)
    fn keys() {
        let base = format!(r"Software\ProxyDockTest\pcguard{}", std::process::id());
        platform::set_test_keys(&format!(r"{base}\Run"), &format!(r"{base}\Inet"));
    }

    fn values(enable: u64, server: &str) -> Map<String, Value> {
        let mut m = Map::new();
        m.insert("ProxyEnable".into(), json!(enable));
        m.insert("ProxyServer".into(), json!(server));
        m
    }

    #[test]
    fn the_guard_puts_back_only_what_is_still_ours() {
        let _turn = platform::TEST_KEYS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        keys();
        let dir = std::env::temp_dir().join(format!("proxydock-pcguard-{}", std::process::id()));
        let path = dir.join(FILE);
        let own = Value::Object(values(0, "old.example:3128"));

        // no marker: nothing to do
        assert_eq!(put_back(&path, 7), Ok(Outcome::Nothing));

        // ours, still set: the PC's own values back, the marker gone
        platform::set_system_proxy(&values(1, "127.0.0.1:8080")).unwrap();
        arm(&path, 7, "127.0.0.1:8080", &own).unwrap();
        assert_eq!(put_back(&path, 8), Ok(Outcome::NotMine));
        assert!(path.exists());
        assert_eq!(put_back(&path, 7), Ok(Outcome::PutBack));
        assert!(!path.exists());
        let now = platform::get_system_proxy().unwrap();
        assert_eq!((now["ProxyEnable"].clone(), now["ProxyServer"].clone()), (json!(0), json!("old.example:3128")));

        // changed by the user since: left as it is
        platform::set_system_proxy(&values(1, "corp.example:8080")).unwrap();
        arm(&path, 7, "127.0.0.1:8080", &own).unwrap();
        assert_eq!(put_back(&path, 7), Ok(Outcome::Changed));
        assert!(!path.exists());
        assert_eq!(platform::get_system_proxy().unwrap()["ProxyServer"], json!("corp.example:8080"));

        let _ = std::fs::remove_dir_all(&dir);
        unsafe {
            let w: Vec<u16> = format!(r"Software\ProxyDockTest\pcguard{}", std::process::id())
                .encode_utf16()
                .chain(Some(0))
                .collect();
            windows_sys::Win32::System::Registry::RegDeleteTreeW(
                windows_sys::Win32::System::Registry::HKEY_CURRENT_USER,
                w.as_ptr(),
            );
        }
    }
}
