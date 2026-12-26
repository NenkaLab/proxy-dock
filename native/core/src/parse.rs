//! Reading what people paste and files hold: numbers, addresses, base64 and links, lenient where they come in many
//! shapes.

/// Unicode White_Space plus the separators U+001C..U+001F
pub fn is_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

pub fn strip(s: &str) -> &str {
    s.trim_matches(is_space)
}

/// the first `n` characters
pub fn head(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// a whole number, spaces around it and a sign allowed
pub fn int(s: &str) -> Option<i64> {
    strip(s).parse().ok()
}

pub fn is_hex(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|c| c.is_ascii_hexdigit())
}

/// IPv4 in four decimal parts (no leading zeros), IPv6 with an optional %scope
pub fn ip_address(s: &str) -> Option<std::net::IpAddr> {
    if let Ok(a) = s.parse::<std::net::Ipv4Addr>() {
        return Some(a.into());
    }
    let (addr, scope) = match s.split_once('%') {
        Some((a, sc)) => (a, Some(sc)),
        None => (s, None),
    };
    if scope.is_some_and(|sc| sc.is_empty() || sc.contains('%')) {
        return None;
    }
    addr.parse::<std::net::Ipv6Addr>().ok().map(Into::into)
}

/// (address, prefix length). The prefix is decimal digits, or for IPv4 a netmask / hostmask in dotted form; none = the
/// full length.
pub fn ip_interface(s: &str) -> Option<(std::net::IpAddr, u32)> {
    let (addr, prefix) = match s.split_once('/') {
        Some((a, p)) => (a, Some(p)),
        None => (s, None),
    };
    if prefix.is_some_and(|p| p.contains('/')) {
        return None;
    }
    let a = ip_address(addr)?;
    let max = if a.is_ipv4() { 32 } else { 128 };
    let Some(p) = prefix else { return Some((a, max)) };
    if !p.is_empty() && p.bytes().all(|c| c.is_ascii_digit()) {
        let n: u32 = p.parse().ok()?;
        return (n <= max).then_some((a, n));
    }
    if a.is_ipv4() {
        // a netmask (255.255.255.0) or a hostmask (0.0.0.255)
        let m = u32::from(p.parse::<std::net::Ipv4Addr>().ok()?);
        let len = |m: u32| (m.leading_ones() + m.trailing_zeros() == 32).then_some(m.leading_ones());
        return len(m).or_else(|| len(!m)).map(|n| (a, n));
    }
    None
}

fn b64_value(c: u8) -> Option<u32> {
    Some(match c {
        b'A'..=b'Z' => c - b'A',
        b'a'..=b'z' => c - b'a' + 26,
        b'0'..=b'9' => c - b'0' + 52,
        b'+' => 62,
        b'/' => 63,
        _ => return None,
    } as u32)
}

/// Lenient, as share links and subscriptions come broken in many ways: characters outside the alphabet are skipped and
/// so are pads; the data may end in an unfinished quad only when enough pads follow its last character
pub fn base64_lenient(s: &[u8]) -> Option<Vec<u8>> {
    let mut out = vec![];
    let (mut quad, mut pads, mut left) = (0u32, 0u32, 0u32);
    for &c in s {
        if c == b'=' {
            pads += 1;
            continue;
        }
        let Some(v) = b64_value(c) else { continue };
        pads = 0;
        match quad {
            0 => {
                left = v;
                quad = 1;
            }
            1 => {
                out.push(((left << 2) | (v >> 4)) as u8);
                left = v & 0x0f;
                quad = 2;
            }
            2 => {
                out.push(((left << 4) | (v >> 2)) as u8);
                left = v & 0x03;
                quad = 3;
            }
            _ => {
                out.push(((left << 6) | v) as u8);
                left = 0;
                quad = 0;
            }
        }
    }
    (quad == 0 || (quad >= 2 && quad + pads >= 4)).then_some(out)
}

/// Only the alphabet, up to two trailing pads, whole quads (no missing or excess padding)
pub fn base64_strict(s: &str) -> Option<Vec<u8>> {
    let body = s.trim_end_matches('=');
    if s.len() - body.len() > 2 || !s.len().is_multiple_of(4) || !body.bytes().all(|c| b64_value(c).is_some()) {
        return None;
    }
    base64_lenient(s.as_bytes())
}

/// [`base64_lenient`] for the URL-safe alphabet
pub fn base64url_lenient(s: &str) -> Option<Vec<u8>> {
    let t: Vec<u8> = s
        .bytes()
        .map(|c| match c {
            b'-' => b'+',
            b'_' => b'/',
            c => c,
        })
        .collect();
    base64_lenient(&t)
}

/// UTF-8 bytes as %XX except letters, digits, `_.-~` and the `safe` characters
pub fn quote(s: &str, safe: &str) -> String {
    let mut out = String::new();
    for ch in s.chars() {
        if ch.is_ascii_alphanumeric() || "_.-~".contains(ch) || (ch.is_ascii() && safe.contains(ch)) {
            out.push(ch);
        } else {
            let mut buf = [0u8; 4];
            for b in ch.encode_utf8(&mut buf).bytes() {
                out.push_str(&format!("%{b:02X}"));
            }
        }
    }
    out
}

/// %XX in each run of ASCII characters decoded as UTF-8 (bad bytes become U+FFFD)
pub fn unquote(s: &str) -> String {
    if !s.contains('%') {
        return s.to_string();
    }
    let mut out = String::new();
    let mut run: Vec<u8> = vec![];
    let flush = |run: &mut Vec<u8>, out: &mut String| {
        out.push_str(&String::from_utf8_lossy(run));
        run.clear();
    };
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c >= 0x80 {
            flush(&mut run, &mut out);
            let ch = s[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }
        if c == b'%' && i + 2 < b.len() && b[i + 1].is_ascii_hexdigit() && b[i + 2].is_ascii_hexdigit() {
            run.push(u8::from_str_radix(&s[i + 1..i + 3], 16).unwrap());
            i += 3;
            continue;
        }
        run.push(c);
        i += 1;
    }
    flush(&mut run, &mut out);
    out
}

/// The names and values of a URL's query, empty values kept.
pub fn query_pairs(qs: &str) -> Vec<(String, String)> {
    qs.split('&')
        .filter(|nv| !nv.is_empty())
        .map(|nv| {
            let (n, v) = nv.split_once('=').unwrap_or((nv, ""));
            (unquote(&n.replace('+', " ")), unquote(&v.replace('+', " ")))
        })
        .collect()
}

#[derive(Debug, Default)]
pub struct Split {
    pub scheme: String,
    pub netloc: String,
    pub path: String,
    pub query: String,
    pub fragment: String,
}

/// Leading controls and spaces are dropped, tabs and line breaks removed. None: the address's brackets hold no IPv6
/// address.
pub fn urlsplit(url: &str) -> Option<Split> {
    let url: String = url
        .trim_start_matches(|c: char| (c as u32) <= 0x20)
        .chars()
        .filter(|c| !matches!(c, '\t' | '\r' | '\n'))
        .collect();
    let mut sp = Split::default();
    let mut rest: &str = &url;
    if let Some(i) = rest.find(':') {
        let first = rest.chars().next().unwrap();
        if i > 0
            && first.is_ascii_alphabetic()
            && rest[..i].chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
        {
            sp.scheme = rest[..i].to_lowercase();
            rest = &rest[i + 1..];
        }
    }
    if let Some(after) = rest.strip_prefix("//") {
        let end = after.find(['/', '?', '#']).unwrap_or(after.len());
        sp.netloc = after[..end].to_string();
        rest = &after[end..];
        let (open, close) = (sp.netloc.contains('['), sp.netloc.contains(']'));
        if open != close {
            return None;
        }
        if open {
            check_bracketed(&sp.netloc)?;
        }
    }
    if let Some((a, f)) = rest.split_once('#') {
        sp.fragment = f.to_string();
        rest = a;
    }
    if let Some((a, q)) = rest.split_once('?') {
        sp.query = q.to_string();
        rest = a;
    }
    sp.path = rest.to_string();
    Some(sp)
}

fn check_bracketed(netloc: &str) -> Option<()> {
    let hp = netloc.rsplit_once('@').map_or(netloc, |(_, b)| b);
    let hostname = match hp.split_once('[') {
        Some((before, bracketed)) => {
            if !before.is_empty() {
                return None;
            }
            let (h, port) = bracketed.split_once(']').unwrap_or((bracketed, ""));
            if !port.is_empty() && !port.starts_with(':') {
                return None;
            }
            h
        }
        None => hp.split_once(':').map_or(hp, |(h, _)| h),
    };
    if let Some(v) = hostname.strip_prefix('v') {
        let (hex, tail) = v.split_once('.').unwrap_or((v, ""));
        if hex.is_empty() || !hex.bytes().all(|c| c.is_ascii_hexdigit()) || tail.is_empty() {
            return None;
        }
        return Some(());
    }
    ip_address(hostname).filter(std::net::IpAddr::is_ipv6).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn broken_base64() {
        for (t, want) in [
            ("QUI=", Some(&b"AB"[..])),
            ("QUI=R", Some(b"AB")),
            ("QQ==QQ==", Some(b"A")),
            ("QQ=a", None),
            ("QQ=", None),
            ("QUI==QUI=", None),
            ("QUI=REVG===", Some(b"ABQ")),
            ("QUJD=QQ==", Some(b"ABCA")),
            ("QQ=!=", Some(b"A")),
            ("QQ", None),
        ] {
            assert_eq!(base64_lenient(t.as_bytes()).as_deref(), want, "{t}");
        }
    }

    #[test]
    fn spaces_and_hex() {
        assert_eq!(strip("\u{1c} a \u{3000}"), "a");
        assert_eq!(int(" +80 "), Some(80));
        assert!(is_hex("ff00AA") && !is_hex("+ff") && !is_hex("gg") && !is_hex(""));
    }
}
