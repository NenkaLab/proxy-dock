//! The daily backup of the logs and of the settings: a day's logs packed as `logs-YYYY-MM-DD.tar.xz` (xz at
//! preset 9 extreme), and dated backups older than a retention period (days, months or years, by the calendar)
//! deleted. The caller decides when; this module only packs, lists and prunes.

use std::path::{Path, PathBuf};

/// The unit of a retention period.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    Day,
    Month,
    Year,
}

impl Unit {
    /// "day" | "month" | "year"
    #[allow(clippy::should_implement_trait)] // returns an Option, not a Result
    pub fn from_str(s: &str) -> Option<Unit> {
        match s {
            "day" => Some(Unit::Day),
            "month" => Some(Unit::Month),
            "year" => Some(Unit::Year),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Unit::Day => "day",
            Unit::Month => "month",
            Unit::Year => "year",
        }
    }
}

/// `<out_dir>/logs-<day>.tar.xz`
pub fn archive_path(out_dir: &Path, day: &str) -> PathBuf {
    out_dir.join(format!("logs-{day}.tar.xz"))
}

/// Pack `<log_dir>/events-<day>.log` and every `proxydock.log*` changed after `since_unix` into
/// `<out_dir>/logs-<day>.tar.xz` (written as `.tmp`, then renamed over any older one). `Ok(None)` when there is
/// none of them.
pub fn pack_logs(log_dir: &Path, day: &str, since_unix: i64, out_dir: &Path) -> Result<Option<PathBuf>, String> {
    if parse_day(day).is_none() {
        return Err(format!("not a date: {day}"));
    }
    // each file read whole first: proxydock.log may grow while it is packed, and a tar entry's size is fixed
    let mut files: Vec<(String, u64, Vec<u8>)> = Vec::new();
    let events = format!("events-{day}.log");
    if let Some(f) = read_file(&log_dir.join(&events)) {
        files.push((events, f.0, f.1));
    }
    let mut full: Vec<String> = std::fs::read_dir(log_dir)
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|n| n == "proxydock.log" || n.starts_with("proxydock.log."))
                .collect()
        })
        .unwrap_or_default();
    full.sort();
    for name in full {
        if let Some((mtime, data)) = read_file(&log_dir.join(&name))
            && mtime as i64 > since_unix
        {
            files.push((name, mtime, data));
        }
    }
    if files.is_empty() {
        return Ok(None);
    }
    std::fs::create_dir_all(out_dir).map_err(|e| format!("{}: {e}", out_dir.display()))?;
    let out = archive_path(out_dir, day);
    let tmp = out_dir.join(format!("logs-{day}.tar.xz.tmp"));
    let written = write_archive(&tmp, &files).and_then(|()| std::fs::rename(&tmp, &out));
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("{}: {e}", out.display()));
    }
    Ok(Some(out))
}

/// (mtime as Unix seconds, content)
fn read_file(path: &Path) -> Option<(u64, Vec<u8>)> {
    let data = std::fs::read(path).ok()?;
    let mtime = std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    Some((mtime, data))
}

fn write_archive(path: &Path, files: &[(String, u64, Vec<u8>)]) -> std::io::Result<()> {
    // xz -9e (liblzma's preset 9 with LZMA_PRESET_EXTREME: nice_len 273, depth 512), with the dictionary cut
    // down to what the tar can use: a 64 MiB one would cost ~650 MB of memory and gain nothing on a few MB
    let tar_len: u64 = files.iter().map(|(_, _, d)| 512 + (d.len() as u64).div_ceil(512) * 512).sum::<u64>() + 1024;
    let mut opts = lzma_rust2::XzOptions::with_preset(9);
    opts.lzma_options.nice_len = lzma_rust2::LzmaOptions::NICE_LEN_MAX;
    opts.lzma_options.depth_limit = 512;
    opts.lzma_options.dict_size = opts.lzma_options.dict_size.min(tar_len.next_power_of_two().max(1 << 16) as u32);
    let file = std::fs::File::create(path)?;
    let xz = lzma_rust2::XzWriter::new(std::io::BufWriter::new(file), opts)?;
    let mut tar = tar::Builder::new(xz);
    for (name, mtime, data) in files {
        let mut h = tar::Header::new_gnu();
        h.set_size(data.len() as u64);
        h.set_mode(0o644);
        h.set_mtime(*mtime);
        h.set_entry_type(tar::EntryType::Regular);
        tar.append_data(&mut h, name, data.as_slice())?;
    }
    let file = tar.into_inner()?.finish()?.into_inner().map_err(|e| e.into_error())?;
    file.sync_all()
}

/// The days before `today` that have an `events-YYYY-MM-DD.log` in `log_dir` but no `logs-YYYY-MM-DD.tar.xz` in
/// `out_dir` yet, oldest first: days missed while the app was not running, for the caller to pack.
pub fn unpacked_days(log_dir: &Path, out_dir: &Path, today: &str) -> Vec<String> {
    let Some(today) = parse_day(today) else { return Vec::new() };
    let mut days: Vec<String> = dated_files(log_dir, "events-", ".log")
        .into_iter()
        .filter(|(d, _)| *d < today)
        .map(|(d, _)| fmt_day(d))
        .filter(|day| !archive_path(out_dir, day).exists())
        .collect();
    days.sort();
    days
}

/// Delete the files in `dir` named `<prefix>YYYY-MM-DD<suffix>` whose date is before `today` minus `keep` units
/// (by the calendar: 03-31 minus a month is 02-28, or 02-29 in a leap year); the files of that date and later
/// stay. `keep` 0 deletes nothing. Other files are never touched. Returns the deleted paths.
pub fn prune(dir: &Path, prefix: &str, suffix: &str, keep: u32, unit: Unit, today: &str) -> Vec<PathBuf> {
    let Some(today) = parse_day(today) else { return Vec::new() };
    if keep == 0 {
        return Vec::new();
    }
    let cutoff = minus(today, keep, unit);
    let mut gone = Vec::new();
    for (day, path) in dated_files(dir, prefix, suffix) {
        if day < cutoff && std::fs::remove_file(&path).is_ok() {
            gone.push(path);
        }
    }
    gone.sort();
    gone
}

/// (date, path) of the plain files in `dir` named `<prefix>YYYY-MM-DD<suffix>`
fn dated_files(dir: &Path, prefix: &str, suffix: &str) -> Vec<((i32, u32, u32), PathBuf)> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    rd.flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let day = name.strip_prefix(prefix)?.strip_suffix(suffix)?;
            Some((parse_day(day)?, e.path()))
        })
        .collect()
}

/// "YYYY-MM-DD" (exactly that shape, a real date) to (year, month, day)
fn parse_day(s: &str) -> Option<(i32, u32, u32)> {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let digits = |r: std::ops::Range<usize>| -> Option<u32> {
        b[r.clone()].iter().all(u8::is_ascii_digit).then(|| s[r].parse().ok())?
    };
    let (y, m, d) = (digits(0..4)? as i32, digits(5..7)?, digits(8..10)?);
    ((1..=12).contains(&m) && (1..=days_in_month(y, m)).contains(&d)).then_some((y, m, d))
}

fn fmt_day((y, m, d): (i32, u32, u32)) -> String {
    format!("{y:04}-{m:02}-{d:02}")
}

fn is_leap(y: i32) -> bool {
    y % 4 == 0 && (y % 100 != 0 || y % 400 == 0)
}

fn days_in_month(y: i32, m: u32) -> u32 {
    match m {
        2 if is_leap(y) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// `date` minus `n` units; a day of month past the end of the month it lands in is clamped to that month's end
fn minus((y, m, d): (i32, u32, u32), n: u32, unit: Unit) -> (i32, u32, u32) {
    let months = match unit {
        Unit::Day => return civil(days(y, m, d) - i64::from(n)),
        Unit::Month => i64::from(n),
        Unit::Year => i64::from(n) * 12,
    };
    let total = i64::from(y) * 12 + i64::from(m - 1) - months;
    let (y, m) = (total.div_euclid(12) as i32, total.rem_euclid(12) as u32 + 1);
    (y, m, d.min(days_in_month(y, m)))
}

/// days since 1970-01-01 (Howard Hinnant's days_from_civil)
fn days(y: i32, m: u32, d: u32) -> i64 {
    let y = i64::from(y) - i64::from(m <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = (i64::from(m) + 9) % 12;
    let doy = (153 * mp + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// the inverse of [`days`]
fn civil(z: i64) -> (i32, u32, u32) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    ((yoe + era * 400 + i64::from(m <= 2)) as i32, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("pd-archive-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn cutoff(today: &str, keep: u32, unit: Unit) -> String {
        fmt_day(minus(parse_day(today).unwrap(), keep, unit))
    }

    #[test]
    fn calendar_arithmetic() {
        assert_eq!(cutoff("2026-12-08", 7, Unit::Day), "2026-12-01");
        assert_eq!(cutoff("2026-03-01", 1, Unit::Day), "2026-02-28");
        assert_eq!(cutoff("2028-03-01", 1, Unit::Day), "2028-02-29");
        assert_eq!(cutoff("2027-01-03", 5, Unit::Day), "2026-12-29");
        assert_eq!(cutoff("2026-03-31", 1, Unit::Month), "2026-02-28");
        assert_eq!(cutoff("2028-03-31", 1, Unit::Month), "2028-02-29");
        assert_eq!(cutoff("2026-05-31", 1, Unit::Month), "2026-04-30");
        assert_eq!(cutoff("2026-01-15", 1, Unit::Month), "2025-12-15");
        assert_eq!(cutoff("2026-02-10", 14, Unit::Month), "2024-12-10");
        assert_eq!(cutoff("2028-02-29", 1, Unit::Year), "2027-02-28");
        assert_eq!(cutoff("2032-02-29", 4, Unit::Year), "2028-02-29");
        assert_eq!(cutoff("2026-12-08", 2, Unit::Year), "2024-12-08");
        for z in -800_000..800_000i64 {
            let (y, m, d) = civil(z);
            assert_eq!(days(y, m, d), z);
        }
        assert_eq!(parse_day("2026-02-29"), None);
        assert_eq!(parse_day("2026-2-28"), None);
        assert_eq!(parse_day("2026-13-01"), None);
        assert_eq!(parse_day("+026-01-01"), None);
        assert_eq!(Unit::from_str("month"), Some(Unit::Month));
        assert_eq!(Unit::from_str("week"), None);
        assert_eq!(Unit::Year.as_str(), "year");
    }

    #[test]
    fn prune_keeps_the_boundary_and_other_files() {
        let dir = tmp_dir("prune");
        let names = [
            "logs-2026-11-30.tar.xz",
            "logs-2026-12-01.tar.xz",
            "logs-2026-12-07.tar.xz",
            "logs-2025-01-01.tar.xz.tmp",
            "logs-2025-1-01.tar.xz",
            "logs-2025-02-30.tar.xz",
            "ProxyDock-settings-2020-01-01.json",
            "notes.txt",
        ];
        for n in names {
            std::fs::write(dir.join(n), n).unwrap();
        }
        std::fs::create_dir(dir.join("logs-2020-01-01.tar.xz")).unwrap();
        let left = |dir: &Path| {
            let mut v: Vec<String> =
                std::fs::read_dir(dir).unwrap().flatten().map(|e| e.file_name().into_string().unwrap()).collect();
            v.sort();
            v
        };
        assert!(prune(&dir, "logs-", ".tar.xz", 0, Unit::Day, "2026-12-08").is_empty());
        let gone = prune(&dir, "logs-", ".tar.xz", 7, Unit::Day, "2026-12-08");
        assert_eq!(gone, vec![dir.join("logs-2026-11-30.tar.xz")]);
        assert!(left(&dir).contains(&"logs-2026-12-01.tar.xz".to_string()));
        // a month back from 03-31 is 02-28: that day stays, the day before goes
        let dir2 = tmp_dir("prune-month");
        for n in ["ProxyDock-settings-2026-02-27.json", "ProxyDock-settings-2026-02-28.json"] {
            std::fs::write(dir2.join(n), n).unwrap();
        }
        let gone = prune(&dir2, "ProxyDock-settings-", ".json", 1, Unit::Month, "2026-03-31");
        assert_eq!(gone, vec![dir2.join("ProxyDock-settings-2026-02-27.json")]);
        assert_eq!(left(&dir2), vec!["ProxyDock-settings-2026-02-28.json"]);
        // years: everything dated logs before 2025-12-08 goes, nothing else
        let gone = prune(&dir, "logs-", ".tar.xz", 1, Unit::Year, "2026-12-08");
        assert!(gone.is_empty());
        let gone = prune(&dir, "logs-", ".tar.xz", 1, Unit::Day, "2026-12-08");
        assert_eq!(gone, vec![dir.join("logs-2026-12-01.tar.xz")]);
        assert_eq!(
            left(&dir),
            vec![
                "ProxyDock-settings-2020-01-01.json",
                "logs-2020-01-01.tar.xz",
                "logs-2025-01-01.tar.xz.tmp",
                "logs-2025-02-30.tar.xz",
                "logs-2025-1-01.tar.xz",
                "logs-2026-12-07.tar.xz",
                "notes.txt",
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&dir2);
    }

    #[test]
    fn pack_round_trip() {
        let logs = tmp_dir("pack-logs");
        let out = logs.join("backup");
        let events = "12:00:00 [INFO] connected\n".repeat(5000);
        let full: Vec<u8> = (0..300_000u32).flat_map(|i| format!("line {i} {}\n", i % 97).into_bytes()).collect();
        std::fs::write(logs.join("events-2026-12-07.log"), &events).unwrap();
        std::fs::write(logs.join("events-2026-12-08.log"), "today").unwrap();
        std::fs::write(logs.join("proxydock.log"), &full).unwrap();
        std::fs::write(logs.join("proxydock.log.1"), b"older").unwrap();
        std::fs::write(logs.join("other.txt"), b"not a log").unwrap();

        assert_eq!(unpacked_days(&logs, &out, "2026-12-08"), vec!["2026-12-07"]);
        let path = pack_logs(&logs, "2026-12-07", 0, &out).unwrap().unwrap();
        assert_eq!(path, out.join("logs-2026-12-07.tar.xz"));
        assert!(!out.join("logs-2026-12-07.tar.xz.tmp").exists());
        assert!(unpacked_days(&logs, &out, "2026-12-08").is_empty());
        let packed = std::fs::metadata(&path).unwrap().len();
        assert!(packed < (events.len() + full.len()) as u64 / 10, "{packed}");

        let xz = lzma_rust2::XzReader::new(std::fs::File::open(&path).unwrap(), false);
        let mut ar = tar::Archive::new(xz);
        let mut got: Vec<(String, Vec<u8>)> = ar
            .entries()
            .unwrap()
            .map(|e| {
                let mut e = e.unwrap();
                let name = e.path().unwrap().to_string_lossy().into_owned();
                let mut data = Vec::new();
                std::io::Read::read_to_end(&mut e, &mut data).unwrap();
                (name, data)
            })
            .collect();
        got.sort();
        assert_eq!(
            got,
            vec![
                ("events-2026-12-07.log".to_string(), events.into_bytes()),
                ("proxydock.log".to_string(), full),
                ("proxydock.log.1".to_string(), b"older".to_vec()),
            ]
        );
        let _ = std::fs::remove_dir_all(&logs);
    }

    #[test]
    fn nothing_to_pack() {
        let logs = tmp_dir("pack-none");
        let out = logs.join("backup");
        std::fs::write(logs.join("proxydock.log"), b"old").unwrap();
        std::fs::write(logs.join("events-2026-12-06.log"), b"another day").unwrap();
        // no events file for the day, and the full log is not newer than `since`
        assert_eq!(pack_logs(&logs, "2026-12-07", i64::MAX, &out), Ok(None));
        assert!(!out.exists());
        assert!(pack_logs(&logs, "2026-12-7", 0, &out).is_err());
        assert!(pack_logs(&logs.join("missing"), "2026-12-07", 0, &out).unwrap().is_none());
        let _ = std::fs::remove_dir_all(&logs);
    }
}
