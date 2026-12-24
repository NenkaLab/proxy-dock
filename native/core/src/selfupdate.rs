//! The in-place update of a Windows install, run by `proxydock-update.exe` while the cards keep running
//! (`crate::handoff`): the release's program archive (checked against SHA256SUMS.txt) is unpacked next to the
//! settings, only the files that differ from the installed ones are replaced, and everything is put back if that
//! or the new version's start fails.
//!
//! A running program cannot be overwritten on Windows but it can be renamed: each file that changes is renamed to
//! `<name>.old` first, then the new one is copied in. The `.old` files go at the next start (`clean_old`).

use std::io::Read;
use std::path::{Path, PathBuf};

/// the updater's file name (in the program folder)
pub const UPDATER: &str = if cfg!(windows) { "proxydock-update.exe" } else { "proxydock-update" };
/// what the updater and the app agree on (the app passes it; a newer updater still takes an older app's)
pub const PROTOCOL: u32 = 1;
const OLD: &str = "old";
/// the error of a swap the user cancelled (everything was put back)
pub const CANCELLED: &str = "cancelled";

/// the folder the release is unpacked into (next to the settings)
pub fn staging_dir(config_path: &Path) -> PathBuf {
    config_path.with_file_name("update")
}

/// the updater's report for the next start (version, files replaced or the error)
pub fn result_path(config_path: &Path) -> PathBuf {
    config_path.with_file_name("update-result.json")
}

/// Unpack the release's program archive into `staging` (emptied first), without the archive's top folder
/// ("ProxyDock-<version>-windows-x64/"). Entries that would land outside it are refused.
pub fn stage(zip_path: &Path, staging: &Path) -> Result<(), String> {
    let _ = std::fs::remove_dir_all(staging);
    std::fs::create_dir_all(staging).map_err(|e| e.to_string())?;
    let file = std::fs::File::open(zip_path).map_err(|e| e.to_string())?;
    let mut z = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
    let mut any = false;
    for i in 0..z.len() {
        let mut f = z.by_index(i).map_err(|e| e.to_string())?;
        if !f.is_file() {
            continue;
        }
        let Some(name) = f.enclosed_name() else {
            return Err(format!("unsafe path in the archive: {}", f.name_raw().escape_ascii()));
        };
        let rel: PathBuf = name.components().skip(1).collect();
        if rel.as_os_str().is_empty() {
            continue;
        }
        let out = staging.join(&rel);
        if let Some(d) = out.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        let mut w = std::fs::File::create(&out).map_err(|e| e.to_string())?;
        std::io::copy(&mut f, &mut w).map_err(|e| e.to_string())?;
        any = true;
    }
    if !any || !staging.join(if cfg!(windows) { "ProxyDock.exe" } else { "proxydock" }).is_file() {
        return Err("the archive holds no ProxyDock program".into());
    }
    Ok(())
}

fn files_in(dir: &Path) -> Vec<PathBuf> {
    let mut out = vec![];
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                todo.push(p);
            } else if let Ok(rel) = p.strip_prefix(dir) {
                out.push(rel.to_path_buf());
            }
        }
    }
    out.sort();
    out
}

fn same_file(a: &Path, b: &Path) -> bool {
    fn read_all(p: &Path) -> Option<Vec<u8>> {
        let mut v = vec![];
        std::fs::File::open(p).ok()?.read_to_end(&mut v).ok()?;
        Some(v)
    }
    match (std::fs::metadata(a), std::fs::metadata(b)) {
        (Ok(x), Ok(y)) if x.len() == y.len() => read_all(a).is_some_and(|v| read_all(b).is_some_and(|w| v == w)),
        _ => false,
    }
}

/// The staged files that differ from the installed ones (or are new), relative to the folders.
pub fn changed(staging: &Path, app_dir: &Path) -> Vec<PathBuf> {
    files_in(staging).into_iter().filter(|rel| !same_file(&staging.join(rel), &app_dir.join(rel))).collect()
}

fn old_of(p: &Path) -> PathBuf {
    let mut s = p.as_os_str().to_os_string();
    s.push(".");
    s.push(OLD);
    PathBuf::from(s)
}

/// Have Windows delete `path` at the next start (only an elevated process may: a swap into Program Files, where
/// the app itself cannot remove the `.old` files). Quiet when it cannot; a file put back before then is not there
/// any more when it comes to it.
fn delete_at_reboot(path: &Path) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::FileSystem::{MOVEFILE_DELAY_UNTIL_REBOOT, MoveFileExW};
        let wide: Vec<u16> = path.as_os_str().to_string_lossy().encode_utf16().chain(Some(0)).collect();
        unsafe { MoveFileExW(wide.as_ptr(), std::ptr::null(), MOVEFILE_DELAY_UNTIL_REBOOT) };
    }
    #[cfg(not(windows))]
    let _ = path;
}

/// How far a swap is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Swapping<'a> {
    /// the file that is put in place next (None: all are)
    pub file: Option<&'a Path>,
    pub done: usize,
    pub all: usize,
    /// how much of the bytes is in place (0 ... 1)
    pub part: f32,
}

/// Put the staged `files` in place in `app_dir`. On an error the files already replaced are put back; also when `on`
/// (told before each file and at the end) says no: then the error is `CANCELLED`.
pub fn swap(
    staging: &Path,
    app_dir: &Path,
    files: &[PathBuf],
    on: &mut dyn FnMut(Swapping) -> bool,
) -> Result<(), String> {
    let sizes: Vec<u64> = files.iter().map(|f| std::fs::metadata(staging.join(f)).map_or(0, |m| m.len())).collect();
    let bytes = sizes.iter().sum::<u64>().max(1) as f32;
    let at = |i: usize| Swapping {
        file: files.get(i).map(|f| f.as_path()),
        done: i,
        all: files.len(),
        part: if i == files.len() { 1.0 } else { sizes[..i].iter().sum::<u64>() as f32 / bytes },
    };
    for (i, rel) in files.iter().enumerate() {
        if !on(at(i)) {
            roll_back(app_dir, &files[..i]);
            return Err(CANCELLED.into());
        }
        let target = app_dir.join(rel);
        let r = (|| -> std::io::Result<()> {
            if let Some(d) = target.parent() {
                std::fs::create_dir_all(d)?;
            }
            if target.exists() {
                let old = old_of(&target);
                // (one left by an update whose program still ran then)
                if old.exists() {
                    std::fs::remove_file(&old)?;
                }
                std::fs::rename(&target, &old)?;
                delete_at_reboot(&old);
            }
            std::fs::copy(staging.join(rel), &target).map(|_| ())
        })();
        if let Err(e) = r {
            roll_back(app_dir, &files[..=i]);
            return Err(format!("{}: {e}", rel.display()));
        }
    }
    if !on(at(files.len())) {
        roll_back(app_dir, files);
        return Err(CANCELLED.into());
    }
    Ok(())
}

/// Undo `swap` for `files`: each new file out of the way, its `.old` back (a file that was new is removed).
pub fn roll_back(app_dir: &Path, files: &[PathBuf]) {
    for rel in files.iter().rev() {
        let target = app_dir.join(rel);
        let old = old_of(&target);
        if target.exists() {
            // (a new program that runs cannot be deleted: renamed aside, removed at the next start)
            if std::fs::remove_file(&target).is_err() {
                let mut aside = old.clone().into_os_string();
                aside.push("-new");
                let _ = std::fs::rename(&target, PathBuf::from(aside));
            }
        }
        if old.exists() {
            let _ = std::fs::rename(&old, &target);
        }
    }
}

/// Remove what updates left in the program folder (`.old` files of programs that ran then); quiet about the
/// ones still in use.
pub fn clean_old(app_dir: &Path) {
    for rel in files_in(app_dir) {
        let s = rel.to_string_lossy();
        if s.ends_with(&format!(".{OLD}")) || s.ends_with(&format!(".{OLD}-new")) {
            let _ = std::fs::remove_file(app_dir.join(&rel));
        }
    }
}

/// The files of `files` the cards' engines run from (sing-box, Hysteria): their processes cannot be kept.
pub fn engine_files(files: &[PathBuf]) -> Vec<PathBuf> {
    files.iter().filter(|f| f.components().next().is_some_and(|c| c.as_os_str() == "bin")).cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("proxydock-selfupdate-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn put(base: &Path, rel: &str, text: &str) {
        let p = base.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    #[test]
    fn only_changed_files_are_swapped_and_can_go_back() {
        let (stage, app) = (dir("stage"), dir("app"));
        let exe = if cfg!(windows) { "ProxyDock.exe" } else { "proxydock" };
        put(&app, exe, "v1");
        put(&app, "bin/windows-amd64/sing-box.exe", "sb");
        put(&app, "licenses/a.txt", "same");
        put(&stage, exe, "v2");
        put(&stage, "bin/windows-amd64/sing-box.exe", "sb");
        put(&stage, "licenses/a.txt", "same");
        put(&stage, UPDATER, "new file");
        let files = changed(&stage, &app);
        assert_eq!(files, vec![PathBuf::from(exe), PathBuf::from(UPDATER)]);
        assert!(engine_files(&files).is_empty());
        swap(&stage, &app, &files, &mut |_| true).unwrap();
        assert_eq!(std::fs::read_to_string(app.join(exe)).unwrap(), "v2");
        assert_eq!(std::fs::read_to_string(old_of(&app.join(exe))).unwrap(), "v1");
        assert!(changed(&stage, &app).is_empty());
        roll_back(&app, &files);
        assert_eq!(std::fs::read_to_string(app.join(exe)).unwrap(), "v1");
        assert!(!app.join(UPDATER).exists(), "a new file goes again");
        swap(&stage, &app, &files, &mut |_| true).unwrap();
        clean_old(&app);
        assert!(!old_of(&app.join(exe)).exists());
        assert_eq!(engine_files(&[PathBuf::from("bin/windows-amd64/sing-box.exe")]).len(), 1);
    }

    #[test]
    fn a_cancelled_swap_puts_everything_back() {
        let (stage, app) = (dir("cancel-stage"), dir("cancel-app"));
        put(&app, "a.txt", "old");
        put(&stage, "a.txt", "newer");
        put(&stage, "bin/b.txt", "added");
        let files = changed(&stage, &app);
        let mut seen = vec![];
        // (stopped before file `stop`; 2: once all are in place)
        for stop in [0, 1, 2] {
            seen.clear();
            let r = swap(&stage, &app, &files, &mut |s| {
                seen.push((s.done, s.all, s.part, s.file.map(Path::to_path_buf)));
                s.done < stop
            });
            assert_eq!(r, Err(CANCELLED.to_string()));
            assert_eq!(std::fs::read_to_string(app.join("a.txt")).unwrap(), "old");
            assert!(!app.join("bin/b.txt").exists());
            assert!(!old_of(&app.join("a.txt")).exists());
        }
        assert_eq!(seen[1], (1, 2, 0.5, Some(files[1].clone())));
        assert_eq!(seen[2], (2, 2, 1.0, None));
        // the record says so, and names no file to put back
        let record = app.join("record.json");
        assert!(swap_and_record(&stage, &app, "9.0.0", &record, &mut |_| false).is_err());
        let rec = Record::load(&record).unwrap();
        assert_eq!((rec.error.as_deref(), rec.files.len()), (Some(CANCELLED), 0));
    }

    #[test]
    fn the_archive_is_unpacked_without_its_top_folder() {
        let d = dir("zip");
        let zip_path = d.join("r.zip");
        {
            let mut z = zip::ZipWriter::new(std::fs::File::create(&zip_path).unwrap());
            let o = zip::write::SimpleFileOptions::default();
            let exe = if cfg!(windows) { "ProxyDock.exe" } else { "proxydock" };
            z.start_file(format!("ProxyDock-9.0.0-windows-x64/{exe}"), o).unwrap();
            z.write_all(b"prog").unwrap();
            z.start_file("ProxyDock-9.0.0-windows-x64/bin/windows-amd64/sing-box.exe", o).unwrap();
            z.write_all(b"sb").unwrap();
            z.finish().unwrap();
        }
        let s = d.join("staged");
        stage(&zip_path, &s).unwrap();
        assert_eq!(std::fs::read(s.join("bin/windows-amd64/sing-box.exe")).unwrap(), b"sb");
        // an archive without the program is refused
        let bad = d.join("bad.zip");
        {
            let mut z = zip::ZipWriter::new(std::fs::File::create(&bad).unwrap());
            z.start_file("top/readme.txt", zip::write::SimpleFileOptions::default()).unwrap();
            z.finish().unwrap();
        }
        assert!(stage(&bad, &s).is_err());
    }
}

/// Inno Setup's entry in Settings > Apps (tools/ProxyDock.iss AppId)
#[cfg(windows)]
const UNINSTALL_KEY: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{6F1B7E2A-3C4D-4E8F-9A1B-2C3D4E5F6A7B}_is1";

/// The version Settings > Apps shows for the install in `app_dir` (all users: HKLM, needs administrator rights);
/// left alone when the entry is another folder's. Returns the one it showed before.
#[cfg(windows)]
pub fn set_display_version(app_dir: &Path, all_users: bool, version: &str) -> Result<Option<String>, String> {
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::*;
    let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let root = if all_users { HKEY_LOCAL_MACHINE } else { HKEY_CURRENT_USER };
    let mut h: HKEY = std::ptr::null_mut();
    let rc = unsafe {
        RegOpenKeyExW(root, wide(UNINSTALL_KEY).as_ptr(), 0, KEY_READ | KEY_SET_VALUE | KEY_WOW64_64KEY, &mut h)
    };
    if rc != ERROR_SUCCESS {
        return Err(std::io::Error::from_raw_os_error(rc as i32).to_string());
    }
    let read = |name: &str| -> Option<String> {
        let mut buf = vec![0u16; 1024];
        let mut len = (buf.len() * 2) as u32;
        let mut ty = 0u32;
        let ok = unsafe {
            RegQueryValueExW(h, wide(name).as_ptr(), std::ptr::null(), &mut ty, buf.as_mut_ptr() as *mut u8, &mut len)
        } == ERROR_SUCCESS;
        (ok && ty == REG_SZ)
            .then(|| String::from_utf16_lossy(&buf[..(len as usize / 2)]).trim_end_matches('\0').to_string())
    };
    let norm = |p: &str| p.trim_end_matches(['\\', '/']).to_lowercase();
    if read("InstallLocation").is_none_or(|l| norm(&l) != norm(&app_dir.display().to_string())) {
        unsafe { RegCloseKey(h) };
        return Ok(None);
    }
    let name = wide("DisplayVersion");
    let prev = read("DisplayVersion");
    let data: Vec<u8> = wide(version).iter().flat_map(|c| c.to_le_bytes()).collect();
    let rc = unsafe { RegSetValueExW(h, name.as_ptr(), 0, REG_SZ, data.as_ptr(), data.len() as u32) };
    unsafe { RegCloseKey(h) };
    if rc != ERROR_SUCCESS {
        return Err(std::io::Error::from_raw_os_error(rc as i32).to_string());
    }
    Ok(prev)
}

/// What a swap did, for the updater to undo it (written by the process that swapped, which may be elevated).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Record {
    pub files: Vec<PathBuf>,
    pub version: String,
    /// the version Settings > Apps showed before (None: not changed)
    pub prev_display: Option<String>,
    pub all_users: bool,
    pub error: Option<String>,
}

impl Record {
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let files: Vec<String> = self.files.iter().map(|f| f.to_string_lossy().replace('\\', "/")).collect();
        let v = serde_json::json!({"files": files, "version": self.version, "prev_display": self.prev_display,
            "all_users": self.all_users, "error": self.error});
        // (all of it at once: the app takes the swap for done as soon as the record is there)
        let part = path.with_extension("part");
        std::fs::write(&part, v.to_string())?;
        std::fs::rename(&part, path)
    }

    pub fn load(path: &Path) -> Option<Record> {
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
        Some(Record {
            files: v["files"].as_array()?.iter().filter_map(|f| f.as_str().map(PathBuf::from)).collect(),
            version: v["version"].as_str().unwrap_or("").to_string(),
            prev_display: v["prev_display"].as_str().map(String::from),
            all_users: v["all_users"] == serde_json::json!(true),
            error: v["error"].as_str().map(String::from),
        })
    }
}

/// The updater's `--swap`: the changed files in place and Settings > Apps showing `version`; the record says what
/// was done (or the error). `on`: as `swap`'s.
pub fn swap_and_record(
    staging: &Path,
    app_dir: &Path,
    version: &str,
    record: &Path,
    on: &mut dyn FnMut(Swapping) -> bool,
) -> Result<Record, String> {
    let all_users = crate::update::under_program_files(app_dir);
    let files = changed(staging, app_dir);
    let mut rec = Record { files: files.clone(), version: version.to_string(), all_users, ..Default::default() };
    let result = swap(staging, app_dir, &files, on);
    match &result {
        Ok(()) => {
            #[cfg(windows)]
            {
                rec.prev_display = set_display_version(app_dir, all_users, version).ok().flatten();
            }
        }
        Err(e) => {
            rec.files.clear();
            rec.error = Some(e.clone());
        }
    }
    rec.save(record).map_err(|e| e.to_string())?;
    result.map(|()| rec)
}

/// The updater's `--rollback`: what the record says was swapped, put back.
pub fn undo(app_dir: &Path, rec: &Record) {
    roll_back(app_dir, &rec.files);
    #[cfg(windows)]
    if let Some(v) = &rec.prev_display {
        let _ = set_display_version(app_dir, rec.all_users, v);
    }
}
