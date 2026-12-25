//! Update check against the GitHub releases of RouteDock, and the in-app update: pick the file for this computer,
//! download it, check it against the release's SHA256SUMS.txt, run the installer (Python `update.py`).
//!
//! Only a generic User-Agent ("RouteDock/<version>") is sent: no settings, IDs or other data.

use crate::i18n::tr;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const API_URL: &str = "https://api.github.com/repos/NenkaLab/route-dock/releases/latest";
pub const RELEASES_URL: &str = "https://github.com/NenkaLab/route-dock/releases";
/// the automatic check: once a day
pub const CHECK_INTERVAL: i64 = 24 * 3600;
pub const SUMS_NAME: &str = "SHA256SUMS.txt";
const TIMEOUT: Duration = Duration::from_secs(20);
const MAX_JSON: u64 = 2 * 1024 * 1024;
const MAX_SUMS: u64 = 64 * 1024;

/// this program's version (the app crate sets it at build time)
pub fn current_version() -> &'static str {
    option_env!("ROUTEDOCK_VERSION").unwrap_or(env!("CARGO_PKG_VERSION"))
}

fn user_agent() -> String {
    format!("RouteDock/{}", current_version())
}

fn agent(timeout: Option<Duration>) -> ureq::Agent {
    crate::http::agent(&user_agent(), timeout)
}

/// the agent of a download: no limit on the whole (a slow line takes long), but it must connect and answer in time
fn download_agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_recv_response(Some(Duration::from_secs(60)))
        .user_agent(user_agent())
        .build()
        .into()
}

/// the most a download may be when the release does not say its size
const MAX_DOWNLOAD: u64 = 1024 * 1024 * 1024;

/// GET url -> bytes, at most `limit` (Python `http_get`)
fn http_get(url: &str, limit: u64, accept: &str) -> Result<Vec<u8>, String> {
    let r = agent(Some(TIMEOUT)).get(url).header("Accept", accept).call();
    let mut r = r.map_err(|e| tr("Could not reach GitHub: {e}").replace("{e}", &e.to_string()))?;
    let data = r
        .body_mut()
        .with_config()
        .limit(limit + 1)
        .read_to_vec()
        .map_err(|e| tr("Could not reach GitHub: {e}").replace("{e}", &e.to_string()))?;
    if data.len() as u64 > limit {
        return Err(tr("The response from GitHub is too large"));
    }
    Ok(data)
}

/// "v2.2.1" / "2.2.1" -> (2, 2, 1); None for anything else (prerelease suffixes included)
pub fn parse_version(tag: &str) -> Option<(u64, u64, u64)> {
    let t = tag.trim();
    let t = t.strip_prefix('v').unwrap_or(t);
    let parts: Vec<&str> = t.split('.').collect();
    if parts.len() != 3 || parts.iter().any(|p| p.is_empty() || !p.chars().all(|c| c.is_ascii_digit())) {
        return None;
    }
    Some((parts[0].parse().ok()?, parts[1].parse().ok()?, parts[2].parse().ok()?))
}

/// (`current` may be a prerelease, "4.1.0-rn": what comes after its number is newer)
pub fn is_newer(tag: &str, current: &str) -> bool {
    let current = current.split('-').next().unwrap_or("");
    matches!((parse_version(tag), parse_version(current)), (Some(n), Some(c)) if n > c)
}

/// A published release: version, tag, name, notes (Markdown), page, files {name: (url, size)}
#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: String,
    pub tag: String,
    pub name: String,
    pub notes: String,
    pub url: String,
    pub assets: BTreeMap<String, (String, u64)>,
}

/// GitHub release JSON -> Release, or None for a draft, a prerelease or a tag that is no plain version
pub fn parse_release(data: &Value) -> Result<Option<Release>, String> {
    let Some(d) = data.as_object() else { return Err(tr("GitHub returned an unexpected answer")) };
    if d.get("draft").is_some_and(crate::secret::truthy) || d.get("prerelease").is_some_and(crate::secret::truthy) {
        return Ok(None);
    }
    let tag = d.get("tag_name").and_then(Value::as_str).unwrap_or("").to_string();
    let Some(v) = parse_version(&tag) else { return Ok(None) };
    let mut assets = BTreeMap::new();
    for a in d.get("assets").and_then(Value::as_array).into_iter().flatten() {
        let (Some(name), Some(url)) = (a["name"].as_str(), a["browser_download_url"].as_str()) else { continue };
        if url.starts_with("https://") {
            assets.insert(name.to_string(), (url.to_string(), a["size"].as_u64().unwrap_or(0)));
        }
    }
    let url = d.get("html_url").and_then(Value::as_str).filter(|u| u.starts_with("https://")).unwrap_or("").to_string();
    Ok(Some(Release {
        version: format!("{}.{}.{}", v.0, v.1, v.2),
        name: d.get("name").and_then(Value::as_str).map(String::from).unwrap_or_else(|| tag.clone()),
        tag,
        notes: d.get("body").and_then(Value::as_str).unwrap_or("").trim().to_string(),
        url,
        assets,
    }))
}

/// the latest release if it is newer than this version, else None (Python `check`)
pub fn check() -> Result<Option<Release>, String> {
    // (debug builds: tests point it at a local server)
    let url = if cfg!(debug_assertions) {
        std::env::var("ROUTEDOCK_UPDATE_URL").unwrap_or_else(|_| API_URL.into())
    } else {
        API_URL.into()
    };
    let data = http_get(&url, MAX_JSON, "application/vnd.github+json")?;
    let v: Value = serde_json::from_slice(&data).map_err(|_| tr("GitHub returned an unexpected answer"))?;
    Ok(parse_release(&v)?.filter(|r| is_newer(&r.tag, current_version())))
}

/// the release with this tag ("v3.1.0"), whatever its age (the VPN bypass image belongs to the app's own version)
pub fn release_for_tag(tag: &str) -> Result<Release, String> {
    let url = format!("https://api.github.com/repos/NenkaLab/route-dock/releases/tags/{tag}");
    let data = http_get(&url, MAX_JSON, "application/vnd.github+json")?;
    let v: Value = serde_json::from_slice(&data).map_err(|_| tr("GitHub returned an unexpected answer"))?;
    parse_release(&v)?.ok_or_else(|| tr("GitHub returned an unexpected answer"))
}

/// the automatic check is due (switched on and the last one a day old) (Python `due`)
pub fn due(glob: &serde_json::Map<String, Value>, now: i64) -> bool {
    let last = glob.get("update_checked").and_then(Value::as_i64).unwrap_or(0);
    glob.get("check_updates") != Some(&Value::Bool(false)) && (now - last >= CHECK_INTERVAL || last > now)
}

/// An earlier check found a version newer than this one (and the automatic check is on): after a restart it is asked
/// for again at once, so that the window goes on showing it.
pub fn found_before(glob: &serde_json::Map<String, Value>) -> bool {
    let found = glob.get("update_found").and_then(Value::as_str).unwrap_or("");
    glob.get("check_updates") != Some(&Value::Bool(false)) && is_newer(found, current_version())
}

/// (os name, arch) as in the release file names
pub fn platform_key() -> (&'static str, &'static str) {
    let os = if cfg!(windows) {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    };
    let arch = if cfg!(target_arch = "aarch64") { "arm64" } else { "x64" };
    (os, arch)
}

/// How this copy updates itself (Python `current_install`): "installer" for a Windows install made by the setup
/// program (its uninstaller sits next to the program), "dmg" for the macOS app bundle, "appimage" for a Linux
/// AppImage; else None (a zip / tar.gz copy: open the release page)
pub fn install_kind(exe: &Path) -> Option<&'static str> {
    kind_for(std::env::consts::OS, exe, std::env::var_os("APPIMAGE").is_some_and(|a| !a.is_empty()))
}

fn kind_for(os: &str, exe: &Path, appimage: bool) -> Option<&'static str> {
    match os {
        "windows" => exe.parent().is_some_and(|d| d.join("unins000.exe").is_file()).then_some("installer"),
        "macos" => exe.to_string_lossy().contains(".app/Contents/").then_some("dmg"),
        "linux" => appimage.then_some("appimage"),
        _ => None,
    }
}

/// Put the downloaded AppImage in place of the running one (Python `replace_appimage`): the running copy keeps
/// working (it is mounted from the old file, which stays until this process ends)
pub fn replace_appimage(new_file: &Path, target: &Path) -> std::io::Result<()> {
    let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = target.with_file_name(format!(".{name}.new"));
    std::fs::copy(new_file, &tmp)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))?;
    }
    std::fs::rename(&tmp, target)
}

/// the release file to install (Python `pick_asset`)
pub fn pick_asset(rel: &Release, os: &str, arch: &str, kind: &str) -> Option<String> {
    let suffix = match kind {
        "installer" => "-setup.exe",
        "dmg" => ".dmg",
        "appimage" => ".AppImage",
        _ => return None,
    };
    let want = format!("RouteDock-{}-{os}-{arch}{suffix}", rel.version);
    if rel.assets.contains_key(&want) {
        return Some(want);
    }
    let tail = format!("-{os}-{arch}{suffix}");
    rel.assets.keys().find(|n| n.starts_with("RouteDock-") && n.ends_with(&tail)).cloned()
}

/// The release file an update downloads: for a Windows install the program archive (its changed files are put in
/// place by `routedock-update.exe`, the cards running on: `crate::selfupdate`), else (or without one) `pick_asset`.
pub fn pick_update_asset(rel: &Release, os: &str, arch: &str, kind: &str) -> Option<String> {
    if kind == "installer" {
        let want = format!("RouteDock-{}-{os}-{arch}.zip", rel.version);
        if rel.assets.contains_key(&want) {
            return Some(want);
        }
    }
    pick_asset(rel, os, arch, kind)
}

/// SHA256SUMS.txt -> {name: hex} (Python `parse_sums`)
pub fn parse_sums(text: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for line in text.lines() {
        let l = line.trim();
        if l.len() < 66 || !l.is_char_boundary(64) {
            continue;
        }
        let (h, rest) = l.split_at(64);
        if !h.chars().all(|c| c.is_ascii_hexdigit()) {
            continue;
        }
        let Some(name) = rest.strip_prefix("  ").or_else(|| rest.strip_prefix(" *")) else { continue };
        if !name.trim().is_empty() {
            out.insert(name.trim().to_string(), h.to_lowercase());
        }
    }
    out
}

pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(crate::util::hex(&h.finalize()))
}

pub enum FetchError {
    Cancelled,
    Failed(String),
}

/// Download release file `name` into `folder` and check it against SHA256SUMS.txt (Python `fetch_verified`).
/// `progress(done, total)`; `cancelled()` stops it. A bad or partial file is deleted.
pub fn fetch_verified(
    rel: &Release,
    name: &str,
    folder: &Path,
    progress: &dyn Fn(u64, u64),
    cancelled: &dyn Fn() -> bool,
) -> Result<PathBuf, FetchError> {
    let fail = FetchError::Failed;
    let Some((sums_url, _)) = rel.assets.get(SUMS_NAME) else {
        return Err(fail(
            tr("This release has no {sums}, so its files cannot be verified").replace("{sums}", SUMS_NAME),
        ));
    };
    let sums =
        parse_sums(&String::from_utf8_lossy(&http_get(sums_url, MAX_SUMS, "application/octet-stream").map_err(fail)?));
    let not_listed = || {
        fail(
            tr("{name} is not listed in {sums}, so it cannot be verified")
                .replace("{name}", name)
                .replace("{sums}", SUMS_NAME),
        )
    };
    let Some(want) = sums.get(name).cloned() else { return Err(not_listed()) };
    let (url, size) = rel.assets.get(name).cloned().ok_or_else(not_listed)?;
    let base = Path::new(name).file_name().map(|b| b.to_os_string()).unwrap_or_default();
    let path = folder.join(base);
    let result = (|| {
        let failed = |e: String| fail(tr("Download failed: {e}").replace("{e}", &e));
        let mut r = download_agent()
            .get(&url)
            .header("Accept", "application/octet-stream")
            .call()
            .map_err(|e| failed(e.to_string()))?;
        let total = if size > 0 { size } else { r.body().content_length().unwrap_or(0) };
        // (a file larger than it said is no good: reading stops one byte past it)
        let most = if total > 0 { total + 1 } else { MAX_DOWNLOAD };
        let mut body = r.body_mut().with_config().limit(most).reader();
        let mut f = std::fs::File::create(&path).map_err(|e| failed(e.to_string()))?;
        let (mut done, mut last) = (0u64, std::time::Instant::now());
        let mut buf = vec![0u8; 256 * 1024];
        loop {
            if cancelled() {
                return Err(FetchError::Cancelled);
            }
            let n = body.read(&mut buf).map_err(|e| failed(e.to_string()))?;
            if n == 0 {
                break;
            }
            f.write_all(&buf[..n]).map_err(|e| failed(e.to_string()))?;
            done += n as u64;
            if last.elapsed() >= Duration::from_millis(100) {
                last = std::time::Instant::now();
                progress(done, total);
            }
        }
        if total > 0 && done != total {
            return Err(failed(tr("the file is incomplete")));
        }
        progress(done, done);
        drop(f);
        if sha256_file(&path).map_err(|e| failed(e.to_string()))? != want {
            return Err(fail(tr("The downloaded file is damaged or was changed (its SHA-256 does not match)")));
        }
        Ok(())
    })();
    match result {
        Ok(()) => Ok(path),
        Err(e) => {
            let _ = std::fs::remove_file(&path);
            Err(e)
        }
    }
}

/// inside Program Files (an all-users install: setup asks for administrator rights) (Python `under_program_files`)
pub fn under_program_files(path: &Path) -> bool {
    let p = path.display().to_string().to_lowercase().trim_end_matches('\\').to_string() + "\\";
    ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"].iter().any(|k| {
        std::env::var(k).ok().is_some_and(|b| {
            !b.is_empty() && p.starts_with(&(b.to_lowercase().trim_end_matches('\\').to_string() + "\\"))
        })
    })
}

/// The installer's command line (Python `installer_command`): silent with progress, into the current folder for the
/// same users, closing the running app, and starting RouteDock again when done (/RELAUNCH=1: it then opens its
/// window, as it is started without --hidden)
pub fn installer_command(setup: &Path, app_dir: &Path, language: &str) -> Vec<String> {
    vec![
        setup.display().to_string(),
        "/SILENT".into(),
        "/SUPPRESSMSGBOXES".into(),
        "/NORESTART".into(),
        "/CLOSEAPPLICATIONS".into(),
        "/FORCECLOSEAPPLICATIONS".into(),
        if under_program_files(app_dir) { "/ALLUSERS".into() } else { "/CURRENTUSER".into() },
        format!("/DIR={}", app_dir.display()),
        format!("/LANG={language}"),
        "/RELAUNCH=1".into(),
    ]
}

#[cfg(test)]
mod tests {

    #[test]
    fn install_kinds() {
        use std::path::Path;
        assert_eq!(
            super::kind_for("macos", Path::new("/Applications/RouteDock.app/Contents/MacOS/routedock"), false),
            Some("dmg")
        );
        assert_eq!(super::kind_for("macos", Path::new("/Users/u/RouteDock/routedock"), false), None);
        assert_eq!(
            super::kind_for("linux", Path::new("/tmp/.mount_x/usr/lib/routedock/routedock"), true),
            Some("appimage")
        );
        assert_eq!(super::kind_for("linux", Path::new("/opt/routedock/routedock"), false), None);
        assert_eq!(super::kind_for("windows", Path::new(r"C:\nowhere\RouteDock.exe"), false), None);
        // the AppImage swap: the new file in place, executable
        let dir = std::env::temp_dir().join(format!("routedock-appimage-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (old, new) = (dir.join("RouteDock.AppImage"), dir.join("new.AppImage"));
        std::fs::write(&old, "old").unwrap();
        std::fs::write(&new, "new").unwrap();
        super::replace_appimage(&new, &old).unwrap();
        assert_eq!(std::fs::read_to_string(&old).unwrap(), "new");
        let _ = std::fs::remove_dir_all(&dir);
    }

    use super::*;
    use serde_json::json;

    #[test]
    fn versions_releases_assets_sums() {
        assert_eq!(parse_version("v2.10.3"), Some((2, 10, 3)));
        assert_eq!(parse_version("2.2.1-rc1"), None);
        assert!(is_newer("v3.0.0", "2.6.0") && !is_newer("v2.6.0", "2.6.0") && !is_newer("x", "1.0.0"));
        assert!(is_newer("v4.1.1", "4.1.0-rn") && !is_newer("v4.1.0", "4.1.0-rn") && !is_newer("v4.2.0-rn", "4.1.0"));
        let rel = parse_release(&json!({
            "tag_name": "v3.1.0", "name": "RouteDock 3.1.0", "body": " notes ", "html_url": "https://github.com/x",
            "assets": [
                {"name": "RouteDock-3.1.0-windows-x64-setup.exe", "browser_download_url": "https://dl/a", "size": 10},
                {"name": "SHA256SUMS.txt", "browser_download_url": "https://dl/s", "size": 1},
                {"name": "evil.exe", "browser_download_url": "http://dl/e"},
            ],
        }))
        .unwrap()
        .unwrap();
        assert_eq!((rel.version.as_str(), rel.notes.as_str(), rel.assets.len()), ("3.1.0", "notes", 2));
        assert_eq!(
            pick_asset(&rel, "windows", "x64", "installer").as_deref(),
            Some("RouteDock-3.1.0-windows-x64-setup.exe")
        );
        assert_eq!(pick_asset(&rel, "windows", "arm64", "installer"), None);
        // (no archive in this release: the installer)
        assert_eq!(
            pick_update_asset(&rel, "windows", "x64", "installer").as_deref(),
            Some("RouteDock-3.1.0-windows-x64-setup.exe")
        );
        assert_eq!(parse_release(&json!({"tag_name": "v3.1.0", "prerelease": true})).unwrap(), None);
        let h = "a".repeat(64);
        let sums = parse_sums(&format!("{h}  RouteDock-3.1.0-windows-x64-setup.exe\n{h} *other.zip\nbad line\n"));
        assert_eq!(sums.len(), 2);
        let glob: serde_json::Map<String, Value> =
            json!({"check_updates": true, "update_checked": 1000}).as_object().unwrap().clone();
        assert!(due(&glob, 1000 + CHECK_INTERVAL) && !due(&glob, 1001));
        let off: serde_json::Map<String, Value> = json!({"check_updates": false}).as_object().unwrap().clone();
        assert!(!due(&off, 1 << 40));
        let found = |version: &str, on: bool| {
            found_before(json!({"check_updates": on, "update_found": version}).as_object().unwrap())
        };
        assert!(found("999.0.0", true) && !found("999.0.0", false));
        assert!(!found("", true) && !found(current_version(), true) && !found_before(&off));
        let cmd =
            installer_command(Path::new(r"C:\t\setup.exe"), Path::new(r"C:\Users\u\AppData\Local\RouteDock"), "ko");
        assert_eq!(cmd.last().map(String::as_str), Some("/RELAUNCH=1"));
        assert!(cmd.contains(&"/LANG=ko".to_string()));
    }

    /// a server on loopback that answers each request with the next body (HTTP/1.0, no keep-alive)
    fn serve(bodies: Vec<Vec<u8>>) -> u16 {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for body in bodies {
                let Ok((mut s, _)) = l.accept() else { return };
                let mut buf = [0u8; 4096];
                let _ = s.read(&mut buf);
                let _ = s.write_all(format!("HTTP/1.0 200 OK\r\nContent-Length: {}\r\n\r\n", body.len()).as_bytes());
                let _ = s.write_all(&body);
            }
        });
        port
    }

    #[test]
    fn download_checks_the_hash() {
        let file = vec![7u8; 300_000];
        let hash = crate::util::hex(&Sha256::digest(&file));
        let name = "RouteDock-9.0.0-windows-x64-setup.exe";
        let release = |port: u16| Release {
            version: "9.0.0".into(),
            tag: "v9.0.0".into(),
            name: String::new(),
            notes: String::new(),
            url: String::new(),
            assets: [
                (SUMS_NAME.to_string(), (format!("http://127.0.0.1:{port}/sums"), 0)),
                (name.to_string(), (format!("http://127.0.0.1:{port}/file"), 0)),
            ]
            .into_iter()
            .collect(),
        };
        let dir = std::env::temp_dir().join(format!("pd-upd-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        // good: saved, progress up to the whole size
        let port = serve(vec![
            format!(
                "{hash}  {name}
"
            )
            .into_bytes(),
            file.clone(),
        ]);
        let last = std::sync::Mutex::new((0, 0));
        let got = fetch_verified(&release(port), name, &dir, &|d, t| *last.lock().unwrap() = (d, t), &|| false);
        let path = got.ok().expect("downloaded");
        assert_eq!(std::fs::read(&path).unwrap(), file);
        assert_eq!(*last.lock().unwrap(), (300_000, 300_000));
        // changed on the way: refused and deleted
        let port = serve(vec![
            format!(
                "{hash}  {name}
"
            )
            .into_bytes(),
            vec![8u8; 300_000],
        ]);
        assert!(matches!(
            fetch_verified(&release(port), name, &dir, &|_, _| {}, &|| false),
            Err(FetchError::Failed(_))
        ));
        assert!(!path.exists());
        // not in the sums: refused before downloading
        let port = serve(vec![b"nothing".to_vec()]);
        assert!(matches!(
            fetch_verified(&release(port), name, &dir, &|_, _| {}, &|| false),
            Err(FetchError::Failed(_))
        ));
        // cancelled
        let port = serve(vec![
            format!(
                "{hash}  {name}
"
            )
            .into_bytes(),
            file,
        ]);
        assert!(matches!(fetch_verified(&release(port), name, &dir, &|_, _| {}, &|| true), Err(FetchError::Cancelled)));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
