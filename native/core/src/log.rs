//! Log entries (Python: `common.log`, `LOG_*`). Entries go to whoever runs the core (the tray / core process
//! keeps them and shows them in the UI).

/// Log levels, same numbers as the Python app (they are saved in log files and filters).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    /// TCP connect / close
    Tcp = 0,
    /// internal error
    Error = 1,
    /// settings change
    Setting = 2,
    /// startup / status info
    Info = 3,
    /// UDP session
    Udp = 4,
    /// allow list, private network, IP ban
    Blocked = 5,
    /// authentication failure
    Auth = 6,
    /// remote connection failure (DNS, refused, timeout, upstream proxy error)
    Fail = 7,
    /// warning
    Warn = 8,
}

impl Level {
    pub fn tag(self) -> &'static str {
        match self {
            Level::Tcp => "TCP",
            Level::Udp => "UDP",
            Level::Blocked => "BLOCK",
            Level::Auth => "AUTH",
            Level::Fail => "FAIL",
            Level::Error => "ERROR",
            Level::Warn => "WARN",
            Level::Setting => "SET",
            Level::Info => "INFO",
        }
    }

    /// levels whose message becomes the card's "last error" (shown as the reason in the connection check)
    pub fn is_problem(self) -> bool {
        matches!(self, Level::Fail | Level::Auth | Level::Blocked | Level::Error)
    }
}

#[derive(Debug, Clone)]
pub struct Entry {
    /// local time "YYYY-MM-DD HH:MM:SS"
    pub time: String,
    pub level: Level,
    pub message: String,
    pub proxy_id: String,
    pub proxy_name: String,
    /// the source strings the message was made from, for reading it in another language (`i18n::retranslate`)
    pub keys: Vec<String>,
}

/// the source strings `message`, made just now on this thread, was made from (none for connection lines: many,
/// and not translated)
pub fn keys_of(level: Level, message: &str) -> Vec<String> {
    if matches!(level, Level::Tcp | Level::Udp) { Vec::new() } else { crate::i18n::recent_for(message) }
}

/// control characters become spaces (log lines stay one line each)
pub fn clean(message: &str) -> String {
    message.chars().map(|c| if (c as u32) < 32 || c as u32 == 0x7f { ' ' } else { c }).collect()
}

/// local time as "YYYY-MM-DD HH:MM:SS"
pub fn now_text() -> String {
    #[cfg(windows)]
    {
        let t = unsafe {
            let mut t = std::mem::zeroed();
            windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut t);
            t
        };
        format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
    }
    #[cfg(not(windows))]
    {
        // UTC until the platform layer is ported (local time needs the C library's tz data)
        let s = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let (days, rem) = (s / 86400, s % 86400);
        let (y, m, d) = civil_from_days(days as i64);
        format!("{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}", rem / 3600, rem % 3600 / 60, rem % 60)
    }
}

/// this PC's local weekday (0 = Monday ... 6 = Sunday) and minute of the day (schedules and routines: the
/// clock on the wall, on every OS)
pub fn local_clock() -> (u32, u32) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::SystemInformation::GetLocalTime;
        let mut t = unsafe { std::mem::zeroed() };
        unsafe { GetLocalTime(&mut t) };
        ((t.wDayOfWeek as u32 + 6) % 7, t.wHour as u32 * 60 + t.wMinute as u32)
    }
    #[cfg(unix)]
    {
        let now: libc::time_t = unsafe { libc::time(std::ptr::null_mut()) };
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        if !unsafe { libc::localtime_r(&now, &mut tm) }.is_null() {
            return (((tm.tm_wday + 6) % 7) as u32, (tm.tm_hour * 60 + tm.tm_min) as u32);
        }
        let s = now.max(0) as u64;
        // (UTC when the local time cannot be read; 1970-01-01 was a Thursday)
        (((s / 86400 + 3) % 7) as u32, (s % 86400 / 60) as u32)
    }
}

/// a Unix time as local "YYYY-MM-DD HH:MM" (Python `time.strftime("%Y-%m-%d %H:%M", time.localtime(t))`)
pub fn local_minute(unix: i64) -> String {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
        use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
        // 100 ns ticks since 1601
        let ticks = (unix.max(0) as u64 + 11_644_473_600) * 10_000_000;
        let ft = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
        let (mut utc, mut local): (SYSTEMTIME, SYSTEMTIME) = unsafe { (std::mem::zeroed(), std::mem::zeroed()) };
        let ok = unsafe {
            FileTimeToSystemTime(&ft, &mut utc) != 0
                && SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) != 0
        };
        let t = if ok { local } else { utc };
        format!("{:04}-{:02}-{:02} {:02}:{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute)
    }
    #[cfg(not(windows))]
    {
        let s = unix.max(0) as u64;
        let (y, m, d) = civil_from_days((s / 86400) as i64);
        format!("{y:04}-{m:02}-{d:02} {:02}:{:02}", s % 86400 / 3600, s % 3600 / 60)
    }
}

#[cfg(not(windows))]
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// "1.5 KB" (Python `common.fmt_size`)
pub fn fmt_size(n: f64) -> String {
    let mut n = n;
    for unit in ["B", "KB", "MB", "GB"] {
        if n < 1024.0 {
            return if unit == "B" { format!("{n:.0} {unit}") } else { format!("{n:.1} {unit}") };
        }
        n /= 1024.0;
    }
    format!("{n:.2} TB")
}

/// one log line as the log page and the log file show it (Python `common.format_line`)
pub fn format_line(e: &Entry) -> String {
    let name = if e.proxy_name.is_empty() { String::new() } else { format!("[{}] ", e.proxy_name) };
    format!("[{}] {:<5} {}{}", e.time, e.level.tag(), name, e.message)
}

/// the log file's size limit and how many older files are kept (Python `RotatingFileHandler(maxBytes, backupCount)`)
pub const FILE_MAX_BYTES: u64 = 2 * 1024 * 1024;
pub const FILE_BACKUPS: u32 = 3;

/// "Save the log to a file": `<dir>/proxydock.log`, moved to `.1` (`.1` to `.2`, ...) when the next line would
/// reach the limit. The file opens with the first line (Python `delay=True`).
pub struct FileLog {
    path: std::path::PathBuf,
    file: Option<std::fs::File>,
}

impl FileLog {
    pub fn open(dir: &std::path::Path) -> std::io::Result<FileLog> {
        std::fs::create_dir_all(dir)?;
        Ok(FileLog { path: dir.join("proxydock.log"), file: None })
    }

    pub fn path(&self) -> &std::path::Path {
        &self.path
    }

    pub fn write(&mut self, line: &str) -> std::io::Result<()> {
        use std::io::{Seek, Write};
        if self.file.is_none() {
            self.file = Some(std::fs::OpenOptions::new().create(true).append(true).open(&self.path)?);
        }
        let pos = self.file.as_mut().unwrap().seek(std::io::SeekFrom::End(0))?;
        // Python compares the byte position with the line's length in characters (+ "\n"); an empty file never rolls
        if pos > 0 && pos + line.chars().count() as u64 + 1 >= FILE_MAX_BYTES && self.path.is_file() {
            self.file = None;
            for i in (1..FILE_BACKUPS).rev() {
                let src = self.backup(i);
                if src.exists() {
                    let _ = std::fs::remove_file(self.backup(i + 1));
                    std::fs::rename(&src, self.backup(i + 1))?;
                }
            }
            let _ = std::fs::remove_file(self.backup(1));
            std::fs::rename(&self.path, self.backup(1))?;
            self.file = Some(std::fs::OpenOptions::new().create(true).append(true).open(&self.path)?);
        }
        // a text-mode file: "\r\n" on Windows
        let nl = if cfg!(windows) { "\r\n" } else { "\n" };
        self.file.as_mut().unwrap().write_all(format!("{line}{nl}").as_bytes())
    }

    fn backup(&self, i: u32) -> std::path::PathBuf {
        let mut p = self.path.clone().into_os_string();
        p.push(format!(".{i}"));
        p.into()
    }
}

/// "Hide addresses in saved logs": what a saved line keeps of an address. A public IPv4 address keeps its first two
/// parts (203.0.x.x), a public IPv6 one its first two groups (2606:4700:x); private, loopback and link-local ones stay
/// (they say which device on the LAN, not who you are). A name (www.example.com) becomes a short code with its
/// last part (#3fa2c1.com): the same name gets the same code (salted, so the code cannot be looked up).
pub struct Masker {
    salt: String,
}

/// file kinds a name-looking word may really be (sing-box.exe, ipversion.json): left alone. Only endings that are no
/// top-level domain; a file whose ending is one too (.rs, .md, .sh) is told apart by the path before it
const NOT_TLD: [&str; 42] = [
    "exe", "json", "log", "dll", "txt", "yaml", "yml", "zip", "vhdx", "vhd", "toml", "srs", "db", "sys", "conf", "png",
    "jpg", "jpeg", "gif", "svg", "ico", "html", "htm", "css", "js", "slint", "bat", "cmd", "msi", "iso", "ini", "xml",
    "csv", "pdf", "tmp", "bak", "lock", "broken", "pem", "crt", "gz", "zst",
];

impl Masker {
    pub fn new(salt: &str) -> Masker {
        Masker { salt: salt.to_string() }
    }

    /// the masker of a log folder: its salt kept in `<dir>/.mask-salt` (made the first time)
    pub fn for_dir(dir: &std::path::Path) -> Masker {
        let path = dir.join(".mask-salt");
        let salt = std::fs::read_to_string(&path).ok().map(|s| s.trim().to_string()).filter(|s| s.len() >= 16);
        let salt = salt.unwrap_or_else(|| {
            let s = crate::util::random_hex(16);
            let _ = std::fs::create_dir_all(dir);
            let _ = std::fs::write(&path, &s);
            s
        });
        Masker::new(&salt)
    }

    fn code(&self, name: &str) -> String {
        use sha2::{Digest, Sha256};
        let mut h = Sha256::new();
        h.update(self.salt.as_bytes());
        h.update(name.to_ascii_lowercase().as_bytes());
        crate::util::hex(&h.finalize()[..3])
    }

    pub fn line(&self, text: &str) -> String {
        use regex_lite::Regex;
        use std::net::{Ipv4Addr, Ipv6Addr};
        use std::sync::LazyLock;
        static V6: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"[0-9A-Fa-f]{0,4}(?::[0-9A-Fa-f]{0,4}){2,7}").unwrap());
        static V4: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b\d{1,3}\.\d{1,3}\.\d{1,3}\.\d{1,3}\b").unwrap());
        static NAME: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(?i)\b(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+([a-z][a-z0-9-]{1,62})\b").unwrap()
        });
        let out = V6.replace_all(text, |c: &regex_lite::Captures| {
            let s = &c[0];
            // ::ffff:203.0.113.7 (an IPv4 address written as IPv6): its IPv4 part is masked below
            if text[c.get(0).unwrap().end()..].starts_with('.') {
                return s.to_string();
            }
            match s.parse::<Ipv6Addr>() {
                Ok(ip) => {
                    let seg = ip.segments();
                    let local = ip.is_loopback()
                        || ip.is_unspecified()
                        || (seg[0] & 0xffc0) == 0xfe80
                        || (seg[0] & 0xfe00) == 0xfc00;
                    if local { s.to_string() } else { format!("{:x}:{:x}:x", seg[0], seg[1]) }
                }
                Err(_) => s.to_string(),
            }
        });
        let out = V4.replace_all(&out, |c: &regex_lite::Captures| {
            let s = &c[0];
            match s.parse::<Ipv4Addr>() {
                Ok(ip) if !(ip.is_private() || ip.is_loopback() || ip.is_link_local() || ip.is_unspecified()) => {
                    let o = ip.octets();
                    format!("{}.{}.x.x", o[0], o[1])
                }
                _ => s.to_string(),
            }
        });
        let before = out.clone();
        let out = NAME.replace_all(&before, |c: &regex_lite::Captures| {
            let tld = c[1].to_ascii_lowercase();
            // a file in a path (C:\dir\main.rs, /tmp/notes.md), not a site (https://www.example.com keeps "//")
            let head = &before[..c.get(0).unwrap().start()];
            let in_path = head.ends_with('\\') || (head.ends_with('/') && !head.ends_with("//"));
            if in_path || NOT_TLD.contains(&tld.as_str()) || tld.chars().all(|ch| ch.is_ascii_digit() || ch == 'x') {
                c[0].to_string()
            } else {
                format!("#{}.{tld}", self.code(&c[0]))
            }
        });
        out.into_owned()
    }

    /// an entry as it is saved
    pub fn entry(&self, e: &Entry) -> Entry {
        Entry { message: self.line(&e.message), ..e.clone() }
    }
}

/// The saved log files of a folder (the full log and its backups, the event logs): their paths.
pub fn saved_files(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let Ok(rd) = std::fs::read_dir(dir) else { return vec![] };
    let mut out: Vec<std::path::PathBuf> = rd
        .flatten()
        .filter(|f| f.file_type().is_ok_and(|t| t.is_file()))
        .filter(|f| {
            let n = f.file_name().to_string_lossy().to_string();
            n.starts_with("proxydock.log") || (n.starts_with("events-") && n.ends_with(".log"))
        })
        .map(|f| f.path())
        .collect();
    out.sort();
    out
}

/// how many log files a folder keeps and their size in bytes
pub fn saved_size(dir: &std::path::Path) -> (usize, u64) {
    let files = saved_files(dir);
    let size = files.iter().filter_map(|p| std::fs::metadata(p).ok()).map(|m| m.len()).sum();
    (files.len(), size)
}

/// how many days of the event log are kept, and the most one day's file may grow to
pub const EVENT_DAYS: u64 = 7;
pub const EVENT_MAX_BYTES: u64 = 8 * 1024 * 1024;

/// the levels the event log keeps: what happened to the cards and the app, not each connection
pub fn is_event(level: Level) -> bool {
    matches!(level, Level::Error | Level::Warn | Level::Setting | Level::Info)
}

/// The event log, always on: `<dir>/events-YYYY-MM-DD.log`, a file a day (by the entry's own date), kept
/// [`EVENT_DAYS`] days; connection lines are left out (that is "Save the log to a file", off unless chosen).
pub struct EventLog {
    dir: std::path::PathBuf,
    day: String,
    file: Option<std::fs::File>,
    /// a day's file reached its limit: the rest of the day is left out (one line says so)
    full: bool,
}

impl EventLog {
    pub fn open(dir: &std::path::Path) -> EventLog {
        EventLog { dir: dir.to_path_buf(), day: String::new(), file: None, full: false }
    }

    pub fn path_for(&self, day: &str) -> std::path::PathBuf {
        self.dir.join(format!("events-{day}.log"))
    }

    pub fn write(&mut self, e: &Entry) -> std::io::Result<()> {
        use std::io::Write;
        if !is_event(e.level) {
            return Ok(());
        }
        let day = e.time.get(..10).unwrap_or("").to_string();
        if day != self.day || self.file.is_none() {
            std::fs::create_dir_all(&self.dir)?;
            self.file = Some(std::fs::OpenOptions::new().create(true).append(true).open(self.path_for(&day))?);
            self.full = false;
            if day != self.day {
                self.day = day;
                self.prune();
            }
        }
        if self.full {
            return Ok(());
        }
        let f = self.file.as_mut().unwrap();
        let nl = if cfg!(windows) { "\r\n" } else { "\n" };
        if f.metadata().map(|m| m.len()).unwrap_or(0) >= EVENT_MAX_BYTES {
            self.full = true;
            return f.write_all(
                format!("[{}] WARN  (the event log of this day is full: the rest is left out){nl}", e.time).as_bytes(),
            );
        }
        f.write_all(format!("{}{nl}", format_line(e)).as_bytes())
    }

    /// event logs older than EVENT_DAYS go
    fn prune(&self) {
        let keep = std::time::Duration::from_secs(EVENT_DAYS * 86400);
        let Ok(rd) = std::fs::read_dir(&self.dir) else { return };
        for f in rd.flatten() {
            let name = f.file_name().to_string_lossy().to_string();
            if !(name.starts_with("events-") && name.ends_with(".log")) {
                continue;
            }
            let old =
                f.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|a| a > keep);
            if old {
                let _ = std::fs::remove_file(f.path());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masking_hides_public_addresses_and_names() {
        let m = Masker::new("0123456789abcdef");
        let line = m.line(
            "127.0.0.1:52868 -> 203.0.113.7:443 via 192.168.0.50 [2606:4700:10::6814:179a,::1,fe80::1] www.example.com:443 sing-box.exe 1.15.0-alpha.16",
        );
        assert!(line.contains("127.0.0.1:52868"), "{line}");
        assert!(line.contains("203.0.x.x:443") && !line.contains("113.7"), "{line}");
        assert!(line.contains("192.168.0.50"), "{line}");
        assert!(line.contains("[2606:4700:x,::1,fe80::1]"), "{line}");
        assert!(!line.contains("example") && line.contains(".com:443") && line.contains('#'), "{line}");
        assert!(line.contains("sing-box.exe") && line.contains("1.15.0-alpha.16"), "{line}");
        // the same name, the same code; another salt, another code
        assert_eq!(m.line("www.example.com"), m.line("WWW.example.com"));
        assert_ne!(m.line("www.example.com"), Masker::new("fedcba9876543210").line("www.example.com"));
        // times and the masked parts are left as they are
        assert_eq!(m.line("09:10:13"), "09:10:13");
        // file names are no sites; a site in a URL still is
        let line = m.line(r"cannot read C:\run\main.rs or /tmp/notes.md (icon.png, page.html) https://www.example.rs/");
        assert!(line.contains(r"\main.rs") && line.contains("/notes.md") && line.contains("icon.png"), "{line}");
        assert!(line.contains("page.html") && !line.contains("example"), "{line}");
        // an IPv4 address written as IPv6
        let line = m.line("from ::ffff:203.0.113.7:443");
        assert!(line.contains("203.0.x.x") && !line.contains("113.7"), "{line}");
    }

    #[test]
    fn event_log_keeps_events_a_file_a_day() {
        let dir = std::env::temp_dir().join(format!("pd-events-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut log = EventLog::open(&dir);
        let entry = |time: &str, level: Level, m: &str| Entry {
            time: time.into(),
            level,
            message: m.into(),
            proxy_id: "c".into(),
            proxy_name: "Card".into(),
            keys: Vec::new(),
        };
        log.write(&entry("2026-12-05 23:59:59", Level::Info, "Started")).unwrap();
        log.write(&entry("2026-12-05 23:59:59", Level::Tcp, "a -> b")).unwrap();
        log.write(&entry("2026-12-06 00:00:01", Level::Warn, "Stopped: by the user")).unwrap();
        let a = std::fs::read_to_string(dir.join("events-2026-12-05.log")).unwrap();
        let b = std::fs::read_to_string(dir.join("events-2026-12-06.log")).unwrap();
        assert!(a.contains("INFO  [Card] Started") && !a.contains("a -> b"), "{a}");
        assert!(b.contains("WARN  [Card] Stopped: by the user"), "{b}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn file_log_rolls_over_like_python() {
        let dir = std::env::temp_dir().join(format!("pd-log-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut f = FileLog::open(&dir).unwrap();
        let line = "x".repeat(1000);
        for _ in 0..(2093 * 4 + 10) {
            f.write(&line).unwrap();
        }
        let size = |p: &std::path::Path| std::fs::metadata(p).map(|m| m.len()).ok();
        // the sizes Python 3.14's RotatingFileHandler leaves for the same lines (on Windows, with CR LF)
        if cfg!(windows) {
            assert_eq!(size(&dir.join("proxydock.log")), Some(14028));
            for i in 1..=3 {
                assert_eq!(size(&dir.join(format!("proxydock.log.{i}"))), Some(2096184));
            }
        }
        assert_eq!(size(&dir.join("proxydock.log.4")), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
