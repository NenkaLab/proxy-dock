//! The rule tester's question: what its boxes hold (a site or an address, a port, a program, a client), as the core
//! is asked it.

use std::net::IpAddr;

use routedock_core::i18n::tr;
use serde_json::{Value, json};

pub(super) const HOST: usize = 0;
pub(super) const PORT: usize = 1;
pub(super) const PROGRAM: usize = 2;
pub(super) const CLIENT: usize = 3;

/// What the site's box holds, as a host and maybe a port: an address copied from a browser is cut down to them.
fn site(text: &str) -> (String, Option<u16>) {
    let text = text.trim();
    let Some((scheme, rest)) = text.split_once("://") else { return (text.to_string(), None) };
    let place = rest.split(['/', '?', '#']).next().unwrap_or("");
    let place = place.rsplit('@').next().unwrap_or("");
    let port = match scheme.to_ascii_lowercase().as_str() {
        "http" | "ws" => Some(80),
        _ => None,
    };
    if let Some((host, after)) = place.strip_prefix('[').and_then(|p| p.split_once(']')) {
        return (host.to_string(), after.strip_prefix(':').and_then(|p| p.parse().ok()).or(port));
    }
    match place.rsplit_once(':') {
        Some((host, p)) => (host.to_string(), p.parse().ok().or(port)),
        None => (place.to_string(), port),
    }
}

/// What to ask the core about `card`, or which box is wrong and why.
pub(super) fn question(card: &str, [host, port, program, client]: [&str; 4]) -> Result<Value, (usize, String)> {
    let (host, its_port) = site(host);
    if host.is_empty() {
        return Err((HOST, tr("Type a site name or an address")));
    }
    let port = match port.trim() {
        "" => its_port.unwrap_or(443),
        p => match p.parse::<u16>() {
            Ok(n) if n > 0 => n,
            _ => return Err((PORT, tr("A port is a number from 1 to 65535"))),
        },
    };
    let client = client.trim();
    if !client.is_empty() && client.parse::<IpAddr>().is_err() {
        return Err((CLIENT, tr("Not an IP address: {value}").replace("{value}", client)));
    }
    Ok(json!({"cmd": "rule_test", "card": card, "host": host, "port": port.to_string(), "process": program.trim(),
        "source": client}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_browsers_address_is_cut_down_to_its_site() {
        let s = |t: &str| site(t);
        assert_eq!(s(" example.com "), ("example.com".into(), None));
        assert_eq!(s("https://user@example.com/a:b?c"), ("example.com".into(), None));
        assert_eq!(s("http://example.com"), ("example.com".into(), Some(80)));
        assert_eq!(s("https://example.com:8443/x"), ("example.com".into(), Some(8443)));
        assert_eq!(s("https://[2001:db8::1]:444/"), ("2001:db8::1".into(), Some(444)));
        assert_eq!(s("2001:db8::1"), ("2001:db8::1".into(), None));
    }

    #[test]
    fn what_is_wrong_is_said_at_its_box() {
        let ask = |t: [&str; 4]| question("a", t).map_err(|e| e.0);
        assert_eq!(ask(["", "", "", ""]), Err(HOST));
        assert_eq!(ask(["x.test", "0", "", ""]), Err(PORT));
        assert_eq!(ask(["x.test", "70000", "", ""]), Err(PORT));
        assert_eq!(ask(["x.test", "", "", "me"]), Err(CLIENT));
        let v = ask(["x.test", " 80 ", " app.exe ", "10.0.0.2"]).unwrap();
        assert_eq!(
            v,
            json!({"cmd": "rule_test", "card": "a", "host": "x.test", "port": "80", "process": "app.exe",
                "source": "10.0.0.2"})
        );
        assert_eq!(ask(["http://x.test/", "", "", ""]).unwrap()["port"], "80");
    }
}
