//! Settings file (Python: `routedock/config.py`): defaults, the lenient type check every field goes through,
//! global settings validation and reading `config.json` (v3: `{"version", "global", "graph"}`).
//!
//! Values are kept as JSON maps for now, in the same shape as the Python app, so both apps read and write the
//! same file while the port is going on.

use crate::net::{is_ip_literal, split_host_port, valid_domain};
use crate::secret::{self, Undecryptable};
use serde_json::{Map, Value, json};

pub const LANGUAGE_CODES: [&str; 8] = ["en", "ko", "ja", "zh_CN", "zh_TW", "de", "fr", "es"];
pub const THEMES: [&str; 3] = ["auto", "light", "dark"];
pub const UI_SCALES: [i64; 5] = [90, 100, 110, 125, 150];
pub const TEXT_SIZES: [i64; 4] = [100, 115, 130, 150];
pub const ENGINES: [&str; 2] = ["sing-box", "python"];
pub const MAX_TEST_SITES: usize = 30;
pub const OVERRIDABLE: [&str; 8] = [
    "allowed_domains",
    "block_private",
    "timeout",
    "log_connections",
    "log_close",
    "dns_server",
    "dns_via_outbound",
    "dns_extra",
];
/// more DNS servers asked at the same time as dns_server (the first answer wins)
pub const MAX_DNS_EXTRA: usize = 4;
pub const VMESS_CIPHERS: [&str; 5] = ["auto", "aes-128-gcm", "chacha20-poly1305", "none", "zero"];
/// ("dns", a DNS server for other devices, and "mixed", SOCKS5 and HTTP on one port: Rust app only)
/// (vless, vmess, trojan, tuic, anytls and openvpn: servers for other devices, Rust app only)
pub const INBOUND_TYPES: [&str; 17] = [
    "socks5",
    "socks4",
    "http",
    "https",
    "mixed",
    "shadowsocks",
    "hysteria2",
    "vless",
    "vmess",
    "trojan",
    "tuic",
    "anytls",
    "wireguard",
    "openvpn",
    "forward",
    "tun",
    "dns",
];

/// where the web dashboard's certificate comes from (dashcert.rs)
pub const WEB_TLS: [&str; 4] = ["off", "self", "files", "acme"];

/// the ways a VLESS / VMess server card protects its traffic (VMess: no REALITY)
pub const SERVER_SECURITY: [&str; 3] = ["tls", "reality", "none"];

/// whether card inbound `ib` serves a TLS certificate (its own files, else a self-signed one)
pub fn inbound_uses_cert(ib: &Value) -> bool {
    match ib["type"].as_str().unwrap_or("") {
        "https" | "hysteria2" | "trojan" | "tuic" | "anytls" => true,
        "vless" | "vmess" => ib["srv_security"].as_str().unwrap_or("tls") == "tls",
        _ => false,
    }
}
/// inbounds that take a username and password
pub const AUTH_INBOUND_TYPES: [&str; 4] = ["socks5", "http", "https", "mixed"];
pub const OUTBOUND_TYPES: [&str; 18] = [
    "direct",
    "http",
    "https",
    "socks4",
    "socks5",
    "shadowsocks",
    "hysteria2",
    "hysteria",
    "wireguard",
    "vless",
    "vmess",
    "trojan",
    "anytls",
    "tuic",
    "ssh",
    "subscription",
    "group",
    "block",
];
pub const TUN_STACKS: [&str; 3] = ["mixed", "system", "gvisor"];
pub const SS_METHODS: [&str; 6] = [
    "2022-blake3-aes-128-gcm",
    "2022-blake3-aes-256-gcm",
    "2022-blake3-chacha20-poly1305",
    "chacha20-ietf-poly1305",
    "aes-256-gcm",
    "aes-128-gcm",
];

fn obj(v: Value) -> Map<String, Value> {
    match v {
        Value::Object(m) => m,
        _ => unreachable!(),
    }
}

/// how long backups are kept: so many days, months or years
pub const BACKUP_UNITS: [&str; 3] = ["day", "month", "year"];
/// how often the settings are backed up
pub const BACKUP_EVERY: [&str; 3] = ["day", "week", "month"];

pub fn global_defaults() -> Map<String, Value> {
    obj(json!({
        "language": "en", "tech_terms": false, "theme": "auto", "theme_color": "", "ui_scale": 100, "text_size": 115, "ui_font": "", "mono_font": "",
        "disable_ligatures": false, "log_font_size": 10, "close_exits": false, "flow_fins": true, "log_to_file": false,
        "log_mask": false,
        "engine": "sing-box", "run_as_admin": false, "singbox_path": "", "hysteria_path": "", "singbox_latest": false,
        "test_sites": [],
        // the connection test's request: auto (HEAD, then GET if refused), HEAD, GET, OPTIONS or all of them
        "test_method": "auto",
        // pings per site after its request (speedtest::TEST_PINGS; 0 = none)
        "test_pings": 5,
        // the speed test (speedtest.rs): the server ("auto" = the nearest built-in one, or a server's id), the bytes
        // each way, the connections at once, and the user's own servers ([{id, name, download, upload}])
        "speed_server": "auto", "speed_bytes": 20971520, "speed_streams": 4, "speed_servers": [],
        // measure the exits every few minutes and say when one stops or starts answering again
        "watch_exits": false, "watch_minutes": 5,
        // a subscription for other devices (subserve.rs): on, its port, the secret in its address
        "canvas_minimap": false,
        // the first-run guide was answered (shown while the board is empty and this is false)
        "welcome_done": false,
        // the profile the board was last loaded from or saved as ("" = none; profiles.rs)
        "profile": "",
        // the Routines page (routines.rs): a JSON list; "network_rules" is the 3.12 text, moved over once
        "routines": [],
        "network_rules": "", "routines_moved": false,
        "sub_serve": false, "sub_serve_port": 8891, "sub_serve_secret": "", "sub_serve_host": "0.0.0.0",
        // the web dashboard for a phone's browser (webui.rs): on, its port, its secret path, its address
        "web_ui": false, "web_ui_port": 8892, "web_ui_port_auto": false, "web_ui_secret": "", "web_ui_host": "0.0.0.0",
        // its HTTPS (dashcert.rs): off, self (self-signed: names, days), files (a certificate and key the user picked)
        // or acme (Let's Encrypt, acme.rs: domains, e-mail, http or dns check, the Cloudflare token sealed to this
        // user, the test service, renewing some days before it runs out, the terms agreed)
        "web_ui_tls": "off", "web_ui_cert_names": "", "web_ui_cert_days": 825, "web_ui_cert_file": "", "web_ui_key_file": "",
        "web_ui_acme_domain": "", "web_ui_acme_email": "", "web_ui_acme_challenge": "http", "web_ui_acme_cf_token": "",
        "web_ui_acme_staging": false, "web_ui_acme_auto_renew": true, "web_ui_acme_renew_days": 30, "web_ui_acme_tos": false,
        // its sign-in (webui.rs): asked for or not, the password's hash, the key file's hash, how long "Remember
        // this device" lasts, and the remembered sessions ("token hash:expires") kept across restarts
        "web_ui_login": false, "web_ui_pass_hash": "", "web_ui_key_hash": "", "web_ui_remember_days": 30, "web_ui_sessions": [],
        // the last update check that got an answer, and the newer version it found ("" = none): only its number, the
        // release itself is asked for again
        "check_updates": true, "update_checked": 0, "update_found": "",
        // global hotkeys ("Ctrl+Alt+P"; "" = none): RouteDock's switch, one IF switch, the next member of one group
        "hotkey_app": "", "hotkey_switch": "", "hotkey_switch_id": "", "hotkey_group": "", "hotkey_group_id": "",
        // the log folder ("" = `logs` next to config.json) and its daily backup (logs-YYYY-MM-DD.tar.xz)
        "log_dir": "", "log_backup": false, "log_backup_dir": "", "log_backup_keep": 3, "log_backup_unit": "month",
        "log_backup_prune": true, "log_backup_last": "",
        // the settings' own backup (RouteDock-settings-YYYY-MM-DD.json): sealed to this PC unless "plain"
        "settings_backup": false, "settings_backup_dir": "", "settings_backup_every": "week",
        "settings_backup_keep": 6, "settings_backup_unit": "month", "settings_backup_prune": true,
        "settings_backup_plain": false, "settings_backup_last": 0,
        "allowed_domains": ["*"], "block_private": false, "timeout": 120, "log_connections": true,
        "log_close": false, "dns_server": "", "dns_via_outbound": false, "dns_extra": [],
    }))
}

pub fn inbound_defaults() -> Map<String, Value> {
    obj(json!({
        "type": "socks5", "host": "127.0.0.1", "port": 30307, "auth_enabled": false, "username": "", "password": "",
        "tls_cert": "", "tls_key": "", "ss_method": "2022-blake3-aes-256-gcm", "ss_password": "", "hy2_password": "",
        "hy2_obfs_password": "", "hy2_up_mbps": 0, "hy2_down_mbps": 0, "tun_stack": "mixed",
        "tun_strict_route": false, "tun_fakeip": false, "wg_private_key": "", "wg_address": "10.66.0.1/24",
        "wg_peers": "", "wg_endpoint": "", "wg_mtu": 1408, "fwd_host": "", "fwd_port": 0, "fwd_network": "tcp",
        // an OpenVPN server: its certificates and its devices (JSON texts, ovpn.rs), the tunnel network
        "ovpn_network": "udp", "ovpn_address": "10.77.0.1/24", "ovpn_endpoint": "",
        "ovpn_ipv6": "refuse",
        "ovpn_pki": "", "ovpn_peers": "",
        "sniff": false,
        // a VLESS / VMess / Trojan / TUIC / AnyTLS server: its user, its protection (VLESS, VMess) and REALITY's
        // keys, short id and the real site whose handshake it borrows
        "srv_uuid": "", "srv_password": "", "srv_security": "tls", "srv_flow": "", "reality_private_key": "",
        "reality_public_key": "", "reality_short_id": "", "reality_handshake": "www.microsoft.com:443",
        // a PAC file on this port while the card runs (0 = none; HTTP, Mixed and SOCKS5 cards)
        "pac_port": 0,
        // a monthly limit in GB (download + upload, 0 = none) and what reaching it does: "notify" or "stop"
        "limit_gb": 0, "limit_action": "notify",
        // a Shadowsocks server: accept clients' multiplex (smux / yamux / h2mux, and TCP Brutal)
        "mux_accept": false,
    }))
}

pub fn outbound_defaults() -> Map<String, Value> {
    obj(json!({
        "type": "direct", "host": "", "port": 0, "username": "", "password": "", "tls_verify": true, "sni": "",
        "pin_sha256": "", "ss_method": "2022-blake3-aes-256-gcm", "ss_password": "", "ss_plugin": "",
        "ss_plugin_opts": "", "hy2_password": "",
        "hy2_obfs_password": "", "hy2_up_mbps": 0, "hy2_down_mbps": 0, "hy2_ports": "", "hy2_hop_interval": 30,
        "bind": "", "interface": "", "wg_private_key": "", "wg_address": "", "wg_peer_public_key": "",
        "wg_preshared_key": "", "wg_allowed_ips": "0.0.0.0/0, ::/0", "wg_mtu": 1408, "wg_keepalive": 0,
        "uuid": "", "security": "tls", "vless_flow": "", "vmess_cipher": "auto", "vmess_alter_id": 0,
        "reality_public_key": "", "reality_short_id": "", "fingerprint": "chrome", "alpn": "", "transport": "tcp",
        "transport_path": "", "transport_host": "", "tuic_congestion": "bbr", "tuic_udp_relay": "native",
        "sub_url": "", "sub_servers": "", "sub_mode": "auto", "sub_selected": "", "sub_interval": 24,
        "sub_updated": 0, "sub_used": 0, "sub_total": 0, "sub_expire": 0, "sub_ua": "", "sub_test_url": "https://www.gstatic.com/generate_204",
        "group_mode": "auto", "group_test_url": "https://www.gstatic.com/generate_204", "group_interval": 180,
        "group_tolerance": 50, "group_selected": "", "tls_fragment": "", "ech": false, "ech_config": "",
        // SSH: the private key (its text or a file path), its passphrase, and the server's host keys
        "ssh_private_key": "", "ssh_key_passphrase": "", "ssh_host_key": "",
        // multiplexing many connections over a few (the server must support it): "" = off, smux, yamux, h2mux;
        // how many connections at most (0 = sing-box's), padding, and TCP Brutal's speeds (0 = off)
        "mux": "", "mux_max_conns": 0, "mux_padding": false, "mux_brutal_up": 0, "mux_brutal_down": 0,
    }))
}

/// Python `isinstance(v, int) and not isinstance(v, bool)`: a JSON integer (5, not 5.0)
fn is_int(v: &Value) -> bool {
    matches!(v, Value::Number(n) if n.is_i64() || n.is_u64())
}

/// Every key of `defaults`, taking the value from `raw` only when it has the default's type (bool / int / str /
/// list of str); list items are trimmed and empty ones dropped. Keys `raw` has beyond the defaults are dropped.
/// (Python `config._typed`.)
pub fn typed(defaults: &Map<String, Value>, raw: &Value) -> Map<String, Value> {
    let mut out = defaults.clone();
    let Value::Object(raw) = raw else { return out };
    for (key, default) in defaults {
        let Some(v) = raw.get(key) else { continue };
        let ok = match default {
            Value::Bool(_) => v.is_boolean(),
            Value::Number(_) => is_int(v),
            Value::Array(_) => v.as_array().is_some_and(|a| a.iter().all(Value::is_string)),
            _ => v.is_string(),
        };
        if !ok {
            continue;
        }
        let v = match v {
            Value::Array(a) => Value::Array(
                a.iter()
                    .filter_map(|x| {
                        let t = crate::py::strip(x.as_str().unwrap());
                        (!t.is_empty()).then(|| Value::String(t.to_string()))
                    })
                    .collect(),
            ),
            other => other.clone(),
        };
        out.insert(key.clone(), v);
    }
    out
}

const DNS_DEFAULT_PORTS: [(&str, u16); 6] =
    [("udp", 53), ("tcp", 53), ("tls", 853), ("https", 443), ("quic", 853), ("h3", 443)];

/// '1.1.1.1', 'tls://dns.google', 'https://cloudflare-dns.com/dns-query', ... -> sing-box DNS server fields.
/// Some(empty map) = the PC's DNS, None = not valid. (Python `config.dns_server_spec`.)
pub fn dns_server_spec(text: &str) -> Option<Map<String, Value>> {
    let t = text.trim();
    if t.is_empty() {
        return Some(Map::new());
    }
    let (scheme, rest) = match t.split_once("://") {
        Some((s, r)) => (s.to_lowercase(), r),
        None => ("udp".to_string(), t),
    };
    let default_port = DNS_DEFAULT_PORTS.iter().find(|(s, _)| *s == scheme)?.1;
    let (hostport, path) = match rest.split_once('/') {
        Some((h, p)) => (h, Some(p)),
        None => (rest, None),
    };
    let (host, port) = split_host_port(hostport, Some(default_port)).ok()?;
    let host = host.trim().to_lowercase();
    if host.is_empty() || !(is_ip_literal(&host) || valid_domain(&host)) || host.contains(['?', '#', '@']) {
        return None;
    }
    let mut d = Map::new();
    d.insert("type".into(), json!(scheme));
    d.insert("server".into(), json!(host));
    if port != default_port {
        d.insert("server_port".into(), json!(port));
    }
    let path = path.filter(|p| !p.is_empty());
    if scheme == "https" || scheme == "h3" {
        d.insert("path".into(), json!(path.map(|p| format!("/{p}")).unwrap_or_else(|| "/dns-query".into())));
    } else if path.is_some() {
        return None;
    }
    Some(d)
}

/// Host name for the connection test from what the user typed ('https://Example.com/x' -> 'example.com'), or
/// None if it is no usable host. (Python `config.test_site_host`.)
pub fn test_site_host(text: &str) -> Option<String> {
    let mut t = text.trim().to_lowercase();
    // drop a scheme: [a-z][a-z0-9+.-]*://
    if let Some(i) = t.find("://") {
        let s = &t[..i];
        let mut cs = s.chars();
        if cs.next().is_some_and(|c| c.is_ascii_lowercase())
            && cs.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "+.-".contains(c))
        {
            t = t[i + 3..].to_string();
        }
    }
    let mut t = t.split('/').next().unwrap_or("").split('?').next().unwrap_or("").to_string();
    if t.matches(':').count() == 1 {
        t = t.split(':').next().unwrap().to_string();
    }
    let t = t.trim_matches('.').to_string();
    if t.is_empty() || t.chars().count() > 253 || !t.contains('.') {
        return None;
    }
    // Python: t.encode("idna") must work (no empty labels, labels up to 63) and [\w.-]+ must match the whole host
    if t.split('.').any(|l| l.is_empty() || l.chars().count() > 63) {
        return None;
    }
    if !t.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '.' || c == '-') {
        return None;
    }
    Some(t)
}

fn clamp_int(m: &mut Map<String, Value>, key: &str, lo: i64, hi: i64) {
    if let Some(v) = m.get(key).and_then(Value::as_i64) {
        m.insert(key.into(), json!(v.clamp(lo, hi)));
    }
}

/// Global settings (Python `config.validate_global`).
/// The speed test's settings: the user's servers (a list of objects, which `typed` does not keep), the 3.13
/// download / upload addresses moved over as one of them, the server, size and connections in range
fn speed_settings(g: &mut Map<String, Value>, raw: &Value) {
    use crate::speedtest::{DEFAULT_BYTES, MAX_BYTES, MAX_SERVERS, MIN_BYTES, STREAMS, custom_server};
    let mut list: Vec<Value> = vec![];
    for x in raw.get("speed_servers").and_then(Value::as_array).into_iter().flatten() {
        let f = |k: &str| x[k].as_str().unwrap_or("").to_string();
        let id = f("id");
        let ok = id.starts_with("custom-") && !list.iter().any(|v| v["id"] == json!(id));
        if let (true, Ok(v)) = (ok, custom_server(&id, &f("name"), &f("download"), &f("upload"))) {
            list.push(v);
        }
    }
    let old = |k: &str| raw.get(k).and_then(Value::as_str).map(str::trim).unwrap_or("").to_string();
    let (down, up) = (old("speed_test_url"), old("speed_test_upload_url"));
    if !down.is_empty()
        && list.is_empty()
        && let Ok(v) = custom_server("custom-1", "", &down, &up)
    {
        list.push(v);
        g.insert("speed_server".into(), json!("custom-1"));
    }
    list.truncate(MAX_SERVERS);
    let id = g["speed_server"].as_str().unwrap_or("").to_string();
    let known = id == "auto"
        || list.iter().any(|v| v["id"] == json!(id))
        || crate::speedtest::servers(&Map::new()).iter().any(|s| s.id == id);
    if !known {
        g.insert("speed_server".into(), json!("auto"));
    }
    g.insert("speed_servers".into(), Value::Array(list));
    let bytes = g["speed_bytes"].as_i64().unwrap_or(DEFAULT_BYTES).clamp(MIN_BYTES, MAX_BYTES);
    g.insert("speed_bytes".into(), json!(bytes));
    if !STREAMS.contains(&g["speed_streams"].as_i64().unwrap_or(0)) {
        g.insert("speed_streams".into(), json!(4));
    }
}

pub fn validate_global(raw: &Value) -> Map<String, Value> {
    let defaults = global_defaults();
    let mut g = typed(&defaults, raw);
    let s = |g: &Map<String, Value>, k: &str| g[k].as_str().unwrap_or("").to_string();
    // the theme colour: "" (the app's), "system" (Windows' accent colour) or a colour (Rust app only)
    let tc = s(&g, "theme_color");
    if !tc.is_empty() && tc != "system" {
        g.insert("theme_color".into(), json!(crate::graph::valid_color(Some(&json!(tc)))));
    }
    // the routines as routines.rs reads them (the 3.12 rule text moved over once; the text stays for 3.12)
    // (a list of objects, which `typed` does not keep)
    if let Some(r) = raw.get("routines").filter(|v| v.is_array()) {
        g.insert("routines".into(), r.clone());
    }
    let mut routines = crate::routines::load(&g);
    crate::routines::ensure_ids(&mut routines);
    g.insert("routines".into(), serde_json::to_value(routines).unwrap_or(json!([])));
    g.insert("routines_moved".into(), json!(true));
    let wm = g["watch_minutes"].as_i64().unwrap_or(5).clamp(1, 1440);
    g.insert("watch_minutes".into(), json!(wm));
    let sp = g["sub_serve_port"].as_i64().unwrap_or(8891).clamp(1, 65535);
    g.insert("sub_serve_port".into(), json!(sp));
    let secret: String = s(&g, "sub_serve_secret").chars().filter(char::is_ascii_alphanumeric).collect();
    g.insert("sub_serve_secret".into(), json!(secret));
    if !WEB_TLS.contains(&s(&g, "web_ui_tls").as_str()) {
        g.insert("web_ui_tls".into(), json!("off"));
    }
    if !["http", "dns"].contains(&s(&g, "web_ui_acme_challenge").as_str()) {
        g.insert("web_ui_acme_challenge".into(), json!("http"));
    }
    for (k, lo, hi, def) in [
        ("web_ui_cert_days", 1, 3650, 825),
        ("web_ui_acme_renew_days", 1, 60, 30),
        ("web_ui_remember_days", 0, 365, 30),
    ] {
        g.insert(k.into(), json!(g[k].as_i64().unwrap_or(def).clamp(lo, hi)));
    }
    for k in ["sub_serve_host", "web_ui_host"] {
        if s(&g, k).parse::<std::net::IpAddr>().is_err() {
            g.insert(k.into(), json!("0.0.0.0"));
        }
    }
    speed_settings(&mut g, raw);
    if !LANGUAGE_CODES.contains(&s(&g, "language").as_str()) {
        g.insert("language".into(), json!("en"));
    }
    if !THEMES.contains(&s(&g, "theme").as_str()) {
        g.insert("theme".into(), json!("auto"));
    }
    if !UI_SCALES.contains(&g["ui_scale"].as_i64().unwrap_or(0)) {
        g.insert("ui_scale".into(), json!(100));
    }
    if !TEXT_SIZES.contains(&g["text_size"].as_i64().unwrap_or(0)) {
        g.insert("text_size".into(), defaults["text_size"].clone());
    }
    clamp_int(&mut g, "log_font_size", 8, 20);
    for k in ["log_backup_unit", "settings_backup_unit"] {
        if !BACKUP_UNITS.contains(&s(&g, k).as_str()) {
            g.insert(k.into(), defaults[k].clone());
        }
    }
    if !BACKUP_EVERY.contains(&s(&g, "settings_backup_every").as_str()) {
        g.insert("settings_backup_every".into(), defaults["settings_backup_every"].clone());
    }
    clamp_int(&mut g, "log_backup_keep", 1, 999);
    clamp_int(&mut g, "settings_backup_keep", 1, 999);
    let mut hosts: Vec<String> = vec![];
    for x in g["test_sites"].as_array().unwrap().iter().filter_map(Value::as_str) {
        if let Some(h) = test_site_host(x)
            && !hosts.contains(&h)
        {
            hosts.push(h);
        }
    }
    hosts.truncate(MAX_TEST_SITES);
    g.insert("test_sites".into(), json!(hosts));
    if !crate::probe::TEST_METHODS.contains(&s(&g, "test_method").as_str()) {
        g.insert("test_method".into(), json!("auto"));
    }
    if !crate::speedtest::TEST_PINGS.contains(&g["test_pings"].as_i64().unwrap_or(-1)) {
        g.insert("test_pings".into(), json!(5));
    }
    clamp_int(&mut g, "timeout", 10, 86400);
    if g["allowed_domains"].as_array().unwrap().is_empty() {
        g.insert("allowed_domains".into(), json!(["*"]));
    }
    if !ENGINES.contains(&s(&g, "engine").as_str()) {
        g.insert("engine".into(), json!("sing-box"));
    }
    if dns_server_spec(&s(&g, "dns_server")).is_none() {
        g.insert("dns_server".into(), json!(""));
    }
    let extra = if s(&g, "dns_server").is_empty() { vec![] } else { clean_dns_extra(&g["dns_extra"]) };
    g.insert("dns_extra".into(), json!(extra));
    g
}

/// The extra DNS servers that are valid, each once, at most MAX_DNS_EXTRA (Python `clean_dns_extra`)
pub fn clean_dns_extra(v: &Value) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for x in v.as_array().into_iter().flatten().filter_map(Value::as_str) {
        let x = crate::py::strip(x).to_string();
        if !x.is_empty() && dns_server_spec(&x).is_some_and(|d| !d.is_empty()) && !out.contains(&x) {
            out.push(x);
        }
    }
    out.truncate(MAX_DNS_EXTRA);
    out
}

/// What the user typed in a DNS field ("1.1.1.1, tls://dns.google ..."): (the main server, the extra ones), or
/// the first entry that is no DNS server. Commas, semicolons and spaces separate them.
pub fn parse_dns_list(text: &str) -> Result<(String, Vec<String>), String> {
    let mut all: Vec<String> = vec![];
    for x in text.split([',', ';', ' ', '\t', '\n', '\r']).map(str::trim).filter(|x| !x.is_empty()) {
        if dns_server_spec(x).is_none() {
            return Err(x.to_string());
        }
        if !all.iter().any(|a| a == x) {
            all.push(x.to_string());
        }
    }
    if all.len() > MAX_DNS_EXTRA + 1 {
        all.truncate(MAX_DNS_EXTRA + 1);
    }
    let first = if all.is_empty() { String::new() } else { all.remove(0) };
    Ok((first, all))
}

/// the main and extra servers as the DNS field shows them
pub fn dns_list_text(main: &str, extra: &Value) -> String {
    std::iter::once(main.to_string())
        .chain(extra.as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from))
        .filter(|x| !x.is_empty())
        .collect::<Vec<_>>()
        .join(", ")
}

/// The inbound settings of an inbound block (Python: the inbound part of `config.validate_proxy`).
pub fn validate_inbound(raw: &Value) -> Map<String, Value> {
    let defaults = inbound_defaults();
    let mut ib = typed(&defaults, raw);
    if !INBOUND_TYPES.contains(&ib["type"].as_str().unwrap()) {
        ib.insert("type".into(), json!("socks5"));
    }
    if !SS_METHODS.contains(&ib["ss_method"].as_str().unwrap()) {
        ib.insert("ss_method".into(), defaults["ss_method"].clone());
    }
    if !(1..=65535).contains(&ib["port"].as_i64().unwrap_or(0)) {
        ib.insert("port".into(), defaults["port"].clone());
    }
    if !TUN_STACKS.contains(&ib["tun_stack"].as_str().unwrap()) {
        ib.insert("tun_stack".into(), json!("mixed"));
    }
    let sec = ib["srv_security"].as_str().unwrap();
    if !SERVER_SECURITY.contains(&sec) || (sec == "reality" && ib["type"] != json!("vless")) {
        ib.insert("srv_security".into(), json!("tls"));
    }
    if !["", "xtls-rprx-vision"].contains(&ib["srv_flow"].as_str().unwrap()) {
        ib.insert("srv_flow".into(), json!(""));
    }
    ib
}

/// The outbound settings of an outbound block (Python: the outbound part of `graph.validate_outbound_node`).
pub fn validate_outbound(raw: &Value) -> Map<String, Value> {
    let defaults = outbound_defaults();
    let mut ob = typed(&defaults, raw);
    if !OUTBOUND_TYPES.contains(&ob["type"].as_str().unwrap()) {
        ob.insert("type".into(), json!("direct"));
    }
    if !SS_METHODS.contains(&ob["ss_method"].as_str().unwrap()) {
        ob.insert("ss_method".into(), defaults["ss_method"].clone());
    }
    if !(0..=65535).contains(&ob["port"].as_i64().unwrap_or(-1)) {
        ob.insert("port".into(), json!(0));
    }
    // a Direct exit's IP version (Rust app only; "auto", the default, is left out)
    if ob["type"] == json!("direct")
        && let Some(v) = raw.get("ip_version").and_then(Value::as_str).filter(|v| IP_VERSIONS[1..].contains(v))
    {
        ob.insert("ip_version".into(), json!(v));
    }
    // a Block exit's way of refusing (Rust app only; "reject", the default, is left out) and its settings
    if ob["type"] == json!("block") {
        if let Some(m) = raw.get("block_method").and_then(Value::as_str).filter(|m| BLOCK_METHODS.contains(m)) {
            ob.insert("block_method".into(), json!(m));
        }
        if let Some(c) = raw.get("block_status").and_then(Value::as_u64).filter(|c| *c != 403)
            && BLOCK_STATUSES.iter().any(|(s, _)| u64::from(*s) == c)
        {
            ob.insert("block_status".into(), json!(c));
        }
        if let Some(a) = raw.get("block_alert").and_then(Value::as_str).filter(|a| *a != "access_denied")
            && BLOCK_ALERTS.iter().any(|(n, _)| n == &a)
        {
            ob.insert("block_alert".into(), json!(a));
        }
    }
    ob
}

/// the IP versions a Direct exit connects with: "auto" (both; per site the one measured faster, IPv4 until then),
/// IPv4 first, IPv6 first, IPv4 only, IPv6 only
pub const IP_VERSIONS: [&str; 5] = ["auto", "prefer_ipv4", "prefer_ipv6", "ipv4", "ipv6"];

/// how a Block exit refuses besides the default (TCP reset, UDP ICMP unreachable). Connection: no answer at all,
/// TCP closed with a FIN, TCP held open without a word (tarpit). DNS (a TUN card's lookups): "no such name", or
/// the address 0.0.0.0 / ::. TLS: a TLS alert, or a certificate of RouteDock's own. HTTP: a status code, or an
/// empty page.
pub const BLOCK_METHODS: [&str; 9] =
    ["drop", "fin", "tarpit", "nxdomain", "null_ip", "tls_alert", "cert", "http_status", "http_empty"];

/// the status codes a Block exit can answer HTTP with (403, the default, is left out of the config)
pub const BLOCK_STATUSES: [(u16, &str); 5] = [
    (403, "Forbidden"),
    (404, "Not Found"),
    (410, "Gone"),
    (451, "Unavailable For Legal Reasons"),
    (503, "Service Unavailable"),
];

/// the TLS alerts a Block exit can answer with (name, alert number; access_denied, the default, is left out)
pub const BLOCK_ALERTS: [(&str, u8); 4] =
    [("access_denied", 49), ("handshake_failure", 40), ("unrecognized_name", 112), ("internal_error", 80)];

fn bool_or_false(r: &Map<String, Value>, key: &str) -> bool {
    r.get(key).and_then(Value::as_bool).unwrap_or(false)
}

/// One proxy: id, name, flags, inbound / outbound settings and the local overrides of the global proxy
/// defaults (None = use the global value). (Python `config.validate_proxy`.)
pub fn validate_proxy(raw: &Value) -> Map<String, Value> {
    let empty = Map::new();
    let r = raw.as_object().unwrap_or(&empty);
    let id = match r.get("id") {
        Some(Value::String(s)) if !s.is_empty() => s.clone(),
        _ => crate::ids::new_id(),
    };
    let name = match r.get("name") {
        Some(Value::String(s)) => {
            let base = if s.is_empty() { crate::i18n::tr("Card") } else { s.clone() };
            crate::py::head(crate::py::strip(&base), 60)
        }
        _ => crate::i18n::tr("Card"),
    };
    let ov_empty = Value::Object(Map::new());
    let ov = r.get("overrides").filter(|v| v.is_object()).unwrap_or(&ov_empty);
    let defaults: Map<String, Value> =
        OVERRIDABLE.iter().map(|k| (k.to_string(), global_defaults()[*k].clone())).collect();
    let typed_ov = typed(&defaults, ov);
    let mut overrides = Map::new();
    for k in OVERRIDABLE {
        let set = ov.get(k).is_some_and(|v| !v.is_null());
        overrides.insert(k.into(), if set { typed_ov[k].clone() } else { Value::Null });
    }
    if let Some(t) = overrides["timeout"].as_i64() {
        overrides.insert("timeout".into(), json!(t.clamp(10, 86400)));
    }
    if !overrides["dns_extra"].is_null() {
        let extra = clean_dns_extra(&overrides["dns_extra"]);
        overrides.insert("dns_extra".into(), json!(extra));
    }
    let mut p = Map::new();
    p.insert("id".into(), json!(id));
    p.insert("name".into(), json!(name));
    p.insert("autostart".into(), json!(bool_or_false(r, "autostart")));
    p.insert("auto_restart".into(), json!(bool_or_false(r, "auto_restart")));
    p.insert("inbound".into(), Value::Object(validate_inbound(r.get("inbound").unwrap_or(&Value::Null))));
    p.insert("outbound".into(), Value::Object(validate_outbound(r.get("outbound").unwrap_or(&Value::Null))));
    p.insert("overrides".into(), Value::Object(overrides));
    p
}

/// Effective proxy settings of a proxy: its local override, otherwise the global default (Python `config.resolve`).
pub fn resolve(proxy: &Value, glob: &Map<String, Value>) -> Map<String, Value> {
    OVERRIDABLE
        .iter()
        .map(|k| {
            let v = proxy["overrides"].get(*k).filter(|v| !v.is_null()).unwrap_or(&glob[*k]);
            (k.to_string(), v.clone())
        })
        .collect()
}

/// '443,5000-6000' -> ["443:443", "5000:6000"] (sing-box server_ports), or None if invalid (Python `config.hop_ports`).
pub fn hop_ports(text: &str) -> Option<Vec<String>> {
    let mut out = vec![];
    for part in text.replace(' ', "").split(',') {
        if part.is_empty() {
            continue;
        }
        let (a, b) = part.split_once('-').unwrap_or((part, ""));
        let lo = crate::py::int(a)?;
        let hi = crate::py::int(if b.is_empty() { a } else { b })?;
        if !(1 <= lo && lo <= hi && hi <= 65535) {
            return None;
        }
        out.push(format!("{lo}:{hi}"));
    }
    (!out.is_empty()).then_some(out)
}

/// What reading the settings file found besides the settings themselves.
#[derive(Debug, Default)]
pub struct LoadNotes {
    /// a secret was stored unencrypted, or the file is the old v2 format: save it again
    pub needs_save: bool,
    /// the file was settings v2 (kept as config.v2.json before it is saved as v3)
    pub from_v2: bool,
    /// secrets that could not be decrypted (block id, field)
    pub undecryptable: Vec<(String, Undecryptable)>,
}

#[derive(Debug)]
pub enum LoadError {
    Missing,
    Unreadable(String),
    /// (not used any more: settings v2 are read and turned into a graph)
    OldFormat,
    /// encrypted by the app lock and not unlocked yet
    Locked,
}

/// Settings read from `config.json`: validated global settings and the graph with the inbound / outbound settings
/// of each block decrypted and validated. The rest of each block is kept as written (graph validation comes with
/// the graph port).
#[derive(Debug)]
pub struct Loaded {
    pub global: Map<String, Value>,
    pub graph: Map<String, Value>,
    pub notes: LoadNotes,
}

pub fn parse(text: &str) -> Result<Loaded, LoadError> {
    if crate::lock::is_sealed(text) {
        // (the app lock: opened with the data key of this process)
        let keys = crate::lock::open_keys().ok_or(LoadError::Locked)?;
        let plain = crate::lock::open_text(&keys, LOCK_WHAT, text)
            .ok_or_else(|| LoadError::Unreadable("the settings cannot be decrypted with this lock".into()))?;
        return parse(&plain);
    }
    let raw: Value = serde_json::from_str(text).map_err(|e| LoadError::Unreadable(e.to_string()))?;
    let empty = Map::new();
    let raw = raw.as_object().unwrap_or(&empty);
    // (a secret address that cannot be decrypted is empty: a new one is made when it is needed)
    let (global, plain_global, _) =
        secret::unseal_fields(raw.get("global").unwrap_or(&Value::Null), &secret::GLOBAL_SECRET_FIELDS);
    let global = validate_global(&global);
    if raw.get("version").and_then(Value::as_i64).unwrap_or(2) < 3 {
        // settings v2: one inbound + outbound per proxy (Python `load`)
        let mut notes = LoadNotes { needs_save: true, from_v2: true, ..Default::default() };
        let mut proxies = vec![];
        for item in raw.get("proxies").and_then(Value::as_array).into_iter().flatten().filter(|x| x.is_object()) {
            let mut item = item.clone();
            let id = item["id"].as_str().unwrap_or("").to_string();
            for field in ["inbound", "outbound"] {
                let (plain, _, failed) = secret::unseal(item.get(field).unwrap_or(&Value::Null));
                notes.undecryptable.extend(failed.into_iter().map(|f| (id.clone(), f)));
                item[field] = plain;
            }
            proxies.push(Value::Object(validate_proxy(&item)));
        }
        return Ok(Loaded { global, graph: crate::graph::from_proxies(&proxies), notes });
    }
    let mut graph = raw.get("graph").and_then(Value::as_object).cloned().unwrap_or_default();
    let mut notes = unseal_graph(&mut graph);
    notes.needs_save |= plain_global;
    for (key, field) in [("inbounds", "inbound"), ("outbounds", "outbound")] {
        let items: Vec<Value> = graph
            .get(key)
            .and_then(Value::as_array)
            .map(|a| a.iter().filter(|x| x.is_object()).cloned().collect())
            .unwrap_or_default();
        let items = items
            .into_iter()
            .map(|mut item| {
                let node = item.as_object_mut().unwrap();
                let raw = node.get(field).unwrap_or(&Value::Null);
                let settings = if field == "inbound" { validate_inbound(raw) } else { validate_outbound(raw) };
                node.insert(field.into(), Value::Object(settings));
                item
            })
            .collect();
        graph.insert(key.into(), Value::Array(items));
    }
    Ok(Loaded { global, graph, notes })
}

/// the previous version's settings: (global settings, graph, how many cards)
pub type Migrated = (Map<String, Value>, Map<String, Value>, usize);

/// The previous version's (SOCKS5 Proxy / ProxyLocal) settings in `old_dir` as global settings and a graph: a SOCKS5
/// card for its proxy, and a Shadowsocks card if it had one turned on (Python `migrate_from_old`). None when there is
/// nothing to move. The original is kept.
pub fn migrate_from_old(old_dir: &std::path::Path) -> Option<Migrated> {
    let text = std::fs::read_to_string(old_dir.join("config.json")).ok()?;
    let old: Value = serde_json::from_str(&text).ok()?;
    if !old.is_object() {
        return None;
    }
    let (old, _, _) = secret::unseal(&old);
    let glob = validate_global(&old);
    let get = |k: &str, d: Value| old.get(k).cloned().unwrap_or(d);
    let host = get("host", json!("127.0.0.1"));
    let mut proxies = vec![Value::Object(validate_proxy(&json!({
        "id": crate::ids::new_id(), "name": crate::i18n::tr("Default SOCKS5"), "autostart": true,
        "inbound": {"type": "socks5", "host": host, "port": get("port", json!(30307)), "auth_enabled": get("auth_enabled", json!(false)),
                    "username": get("username", json!("")), "password": get("password", json!(""))},
        "outbound": {"type": "direct"},
    })))];
    if old.get("ss_enabled").is_some_and(crate::secret::truthy)
        && old.get("ss_password").is_some_and(crate::secret::truthy)
    {
        proxies.push(Value::Object(validate_proxy(&json!({
            "id": crate::ids::new_id(), "name": "Shadowsocks", "autostart": true,
            "inbound": {"type": "shadowsocks", "host": host, "port": get("ss_port", json!(8388)),
                        "ss_method": get("ss_method", inbound_defaults()["ss_method"].clone()), "ss_password": old["ss_password"]},
            "outbound": {"type": "direct"},
        }))));
    }
    let n = proxies.len();
    Some((glob, crate::graph::from_proxies(&proxies), n))
}

pub fn load_from(path: &std::path::Path) -> Result<Loaded, LoadError> {
    match std::fs::read_to_string(path) {
        Ok(text) => {
            let loaded = parse(&text)?;
            if loaded.notes.from_v2 {
                // kept so an older RouteDock can still be used (Python `load`)
                let _ = std::fs::copy(path, path.with_file_name("config.v2.json"));
            }
            Ok(loaded)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(LoadError::Missing),
        Err(e) => Err(LoadError::Unreadable(e.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRV_UUID: &str = "0b5b8d9e-1234-4567-89ab-0123456789ab";
    const REALITY_KEY: &str = "UuMBgl7MXTPx9inmQp2UC7Jcnwc6XYbwDNebonM-FCc";

    /// a card of every type that signs its clients in with the `srv_` fields
    fn server_cards() -> Map<String, Value> {
        let cards: Vec<Value> = ["vless", "vmess", "trojan", "tuic", "anytls"]
            .iter()
            .map(|t| {
                json!({"id": t, "name": t, "inbound": {"type": t, "port": 8443, "srv_uuid": SRV_UUID,
                    "srv_password": "비밀 srv", "srv_security": "reality", "reality_private_key": REALITY_KEY,
                    "reality_public_key": "a public key", "reality_short_id": "ab12"}})
            })
            .collect();
        obj(json!({"inbounds": cards, "outbounds": []}))
    }

    fn assert_server_secrets(l: &Loaded) {
        let cards = l.graph["inbounds"].as_array().unwrap();
        assert_eq!(cards.len(), 5);
        for c in cards {
            assert_eq!(c["inbound"]["srv_uuid"], json!(SRV_UUID));
            assert_eq!(c["inbound"]["srv_password"], json!("비밀 srv"));
            assert_eq!(c["inbound"]["reality_private_key"], json!(REALITY_KEY));
            assert_eq!(c["inbound"]["reality_public_key"], json!("a public key"));
        }
    }

    #[test]
    fn server_secrets_are_saved_sealed() {
        let text = save_text(&global_defaults(), &server_cards()).unwrap();
        for secret in [SRV_UUID, "비밀 srv", REALITY_KEY] {
            assert!(!text.contains(secret), "{secret} is in the settings file as it is");
        }
        let l = parse(&text).unwrap();
        assert!(!l.notes.needs_save && l.notes.undecryptable.is_empty());
        assert_server_secrets(&l);
    }

    /// Settings of a version that saved them as they are (up to 4.0.0): nothing lost, sealed by the next save
    #[test]
    fn plain_server_secrets_are_read_and_sealed_by_the_next_save() {
        let old = json!({"version": 3, "global": {}, "graph": server_cards()}).to_string();
        assert!(old.contains(SRV_UUID) && old.contains("비밀 srv") && old.contains(REALITY_KEY));
        let l = parse(&old).unwrap();
        assert!(l.notes.needs_save, "saved again right after loading");
        assert_server_secrets(&l);
        let text = save_text(&l.global, &l.graph).unwrap();
        for secret in [SRV_UUID, "비밀 srv", REALITY_KEY] {
            assert!(!text.contains(secret), "{secret} is in the settings file as it is");
        }
        let l = parse(&text).unwrap();
        assert!(!l.notes.needs_save);
        assert_server_secrets(&l);
    }

    #[test]
    fn secret_addresses_and_plugin_passwords_are_saved_sealed() {
        let glob = validate_global(&json!({"web_ui_secret": "webpath123", "sub_serve_secret": "subpath123"}));
        let graph = obj(json!({"outbounds": [{"id": "o", "outbound": {"type": "shadowsocks", "host": "h.example",
            "ss_plugin": "shadow-tls", "ss_plugin_opts": "host=x.example;password=stls;version=3"}}]}));
        let plain = |t: &str| ["webpath123", "subpath123", "stls"].iter().any(|s| t.contains(s));
        let same = |l: &Loaded| {
            assert_eq!(l.global["web_ui_secret"], "webpath123");
            assert_eq!(l.global["sub_serve_secret"], "subpath123");
            let ob = &l.graph["outbounds"][0]["outbound"];
            assert_eq!(ob["ss_plugin_opts"], "host=x.example;password=stls;version=3");
        };
        // the plain file of an older version, or a plain backup
        let old = backup_text(&glob, &graph);
        assert!(plain(&old));
        let l = parse(&old).unwrap();
        assert!(l.notes.needs_save);
        same(&l);
        let text = save_text(&l.global, &l.graph).unwrap();
        assert!(!plain(&text));
        let l = parse(&text).unwrap();
        assert!(!l.notes.needs_save && l.notes.undecryptable.is_empty());
        same(&l);
        // plain addresses alone are a reason to save again
        assert!(parse(&backup_text(&glob, &Map::new())).unwrap().notes.needs_save);
        // sealed on another PC: empty, and no reason to refuse the file
        let sealed = if cfg!(windows) { "web_ui_secret_dpapi" } else { "web_ui_secret_sealed" };
        let l = parse(&json!({"version": 3, "global": {sealed: "AAAA"}, "graph": {}}).to_string()).unwrap();
        assert!(l.global["web_ui_secret"] == "" && l.notes.undecryptable.is_empty());
    }

    #[test]
    fn a_backup_reads_back_with_its_passwords() {
        let glob = validate_global(&json!({"language": "ko"}));
        let mut graph = Map::new();
        graph.insert(
            "outbounds".into(),
            json!([{"id": "o1", "outbound": {"type": "shadowsocks", "host": "a.example", "ss_password": "pw 1"}}]),
        );
        let text = backup_text(&glob, &graph);
        // the passwords are in the file as they are (not sealed: the backup is for another PC too)
        assert!(text.contains("\"pw 1\""));
        let l = parse(&text).unwrap();
        assert_eq!(l.global["language"], json!("ko"));
        assert_eq!(l.graph["outbounds"][0]["outbound"]["ss_password"], json!("pw 1"));
        assert_eq!(l.graph["outbounds"][0]["outbound"]["host"], json!("a.example"));
        assert!(l.notes.undecryptable.is_empty());
        assert!(!l.notes.from_v2);
        // not settings at all
        assert!(matches!(parse("[1, 2"), Err(LoadError::Unreadable(_))));
    }

    #[test]
    fn several_dns_servers() {
        assert_eq!(parse_dns_list(""), Ok((String::new(), vec![])));
        assert_eq!(
            parse_dns_list(" tls://dns.google,1.1.1.1; 1.1.1.1  https://cloudflare-dns.com/dns-query"),
            Ok(("tls://dns.google".into(), vec!["1.1.1.1".into(), "https://cloudflare-dns.com/dns-query".into()]))
        );
        assert_eq!(parse_dns_list("1.1.1.1, ftp://x"), Err("ftp://x".into()));
        assert_eq!(parse_dns_list("1.1.1.1 2.2.2.2 3.3.3.3 4.4.4.4 5.5.5.5 6.6.6.6").unwrap().1.len(), MAX_DNS_EXTRA);
        let g = validate_global(&json!({"dns_server": "1.1.1.1", "dns_extra": ["8.8.8.8", "bad://", "8.8.8.8", ""]}));
        assert_eq!(g["dns_extra"], json!(["8.8.8.8"]));
        // no main server: no extra ones
        assert_eq!(validate_global(&json!({"dns_extra": ["8.8.8.8"]}))["dns_extra"], json!([]));
        assert_eq!(dns_list_text("1.1.1.1", &json!(["8.8.8.8"])), "1.1.1.1, 8.8.8.8");
        let p = validate_proxy(&json!({"overrides": {"dns_server": "1.1.1.1", "dns_extra": ["9.9.9.9", "x y"]}}));
        assert_eq!(p["overrides"]["dns_extra"], json!(["9.9.9.9"]));
        assert_eq!(validate_proxy(&json!({}))["overrides"]["dns_extra"], Value::Null);
    }

    #[test]
    fn typed_keeps_only_values_of_the_right_type() {
        let d = inbound_defaults();
        let out = typed(&d, &json!({"port": "80", "auth_enabled": 1, "host": "0.0.0.0", "extra": true, "wg_mtu": 1.5}));
        assert_eq!(out["port"], json!(30307));
        assert_eq!(out["auth_enabled"], json!(false));
        assert_eq!(out["host"], json!("0.0.0.0"));
        assert_eq!(out["wg_mtu"], json!(1408));
        assert!(out.get("extra").is_none());
        assert_eq!(out.keys().next().unwrap(), "type");
        let g = typed(&global_defaults(), &json!({"allowed_domains": [" a.com ", "", "b"]}));
        assert_eq!(g["allowed_domains"], json!(["a.com", "b"]));
    }

    #[test]
    fn dns_specs() {
        assert_eq!(dns_server_spec("").unwrap(), Map::new());
        assert_eq!(Value::Object(dns_server_spec("1.1.1.1").unwrap()), json!({"type": "udp", "server": "1.1.1.1"}));
        assert_eq!(
            Value::Object(dns_server_spec("tls://dns.google:8853").unwrap()),
            json!({"type": "tls", "server": "dns.google", "server_port": 8853})
        );
        assert_eq!(
            Value::Object(dns_server_spec("HTTPS://Cloudflare-DNS.com").unwrap()),
            json!({"type": "https", "server": "cloudflare-dns.com", "path": "/dns-query"})
        );
        assert_eq!(
            Value::Object(dns_server_spec("h3://dns.x/q").unwrap()),
            json!({"type": "h3", "server": "dns.x", "path": "/q"})
        );
        assert!(dns_server_spec("tls://dns.google/x").is_none());
        assert!(dns_server_spec("ftp://x").is_none());
        assert!(dns_server_spec("a@b").is_none());
    }

    #[test]
    fn test_sites() {
        assert_eq!(test_site_host("https://Example.com/x?y").as_deref(), Some("example.com"));
        assert_eq!(test_site_host("example.com:8443").as_deref(), Some("example.com"));
        assert_eq!(test_site_host("한국.kr").as_deref(), Some("한국.kr"));
        assert_eq!(test_site_host("localhost"), None);
        assert_eq!(test_site_host("a..b"), None);
        assert_eq!(test_site_host("a b.com"), None);
    }

    #[test]
    fn speed_test_settings() {
        let g = validate_global(&json!({}));
        assert_eq!((g["speed_server"].as_str(), g["speed_bytes"].as_i64()), (Some("auto"), Some(20 * 1024 * 1024)));
        assert_eq!((g["speed_streams"].as_i64(), g["test_pings"].as_i64()), (Some(4), Some(5)));
        // out of range or unknown: back in range, the default
        let g =
            validate_global(&json!({"speed_bytes": 5, "speed_streams": 3, "test_pings": 7, "speed_server": "nope"}));
        assert_eq!((g["speed_bytes"].as_i64(), g["speed_streams"].as_i64()), (Some(1024), Some(4)));
        assert_eq!((g["test_pings"].as_i64(), g["speed_server"].as_str()), (Some(5), Some("auto")));
        let g =
            validate_global(&json!({"speed_bytes": 5_000_000_000_i64, "speed_server": "vultr-sel", "test_pings": 0}));
        assert_eq!(
            (g["speed_bytes"].as_i64(), g["speed_server"].as_str()),
            (Some(1024 * 1024 * 1024), Some("vultr-sel"))
        );
        assert_eq!(g["test_pings"], 0);
        // 3.13's addresses become a server of the user's, chosen
        let g = validate_global(
            &json!({"speed_test_url": "http://10.0.0.1/big", "speed_test_upload_url": "http://10.0.0.1/up"}),
        );
        assert_eq!(g["speed_server"], "custom-1");
        assert_eq!(
            g["speed_servers"],
            json!([{"id": "custom-1", "name": "10.0.0.1", "download": "http://10.0.0.1/big", "upload": "http://10.0.0.1/up"}])
        );
        assert!(g.get("speed_test_url").is_none());
        // the user's servers: kept when valid, ids unique
        let g = validate_global(&json!({"speed_server": "custom-2", "speed_servers": [
            {"id": "custom-2", "name": "A", "download": "https://a.example/f", "upload": ""},
            {"id": "custom-2", "name": "B", "download": "https://b.example/f"},
            {"id": "custom-3", "name": "C", "download": "ftp://c/f"},
            {"id": "x", "name": "D", "download": "https://d.example/f"}]}));
        assert_eq!(g["speed_servers"].as_array().unwrap().len(), 1);
        assert_eq!(g["speed_server"], "custom-2");
    }

    #[test]
    fn global_rules() {
        let g = validate_global(&json!({"language": "xx", "timeout": 5, "log_font_size": 99,
            "test_sites": ["a.com", "A.com", "bad"], "allowed_domains": [], "dns_server": "ftp://x"}));
        assert_eq!(g["language"], json!("en"));
        assert_eq!(g["timeout"], json!(10));
        assert_eq!(g["log_font_size"], json!(20));
        assert_eq!(g["test_sites"], json!(["a.com"]));
        assert_eq!(g["allowed_domains"], json!(["*"]));
        assert_eq!(g["dns_server"], json!(""));
    }
}

/// Python `json.dump(..., ensure_ascii=False, indent=2)`: serde's pretty printer with Python's float repr
struct PyFormatter(serde_json::ser::PrettyFormatter<'static>);

impl serde_json::ser::Formatter for PyFormatter {
    fn write_f64<W: ?Sized + std::io::Write>(&mut self, w: &mut W, value: f64) -> std::io::Result<()> {
        w.write_all(crate::py::float_repr(value).as_bytes())
    }
    fn begin_array<W: ?Sized + std::io::Write>(&mut self, w: &mut W) -> std::io::Result<()> {
        self.0.begin_array(w)
    }
    fn end_array<W: ?Sized + std::io::Write>(&mut self, w: &mut W) -> std::io::Result<()> {
        self.0.end_array(w)
    }
    fn begin_array_value<W: ?Sized + std::io::Write>(&mut self, w: &mut W, first: bool) -> std::io::Result<()> {
        self.0.begin_array_value(w, first)
    }
    fn end_array_value<W: ?Sized + std::io::Write>(&mut self, w: &mut W) -> std::io::Result<()> {
        self.0.end_array_value(w)
    }
    fn begin_object<W: ?Sized + std::io::Write>(&mut self, w: &mut W) -> std::io::Result<()> {
        self.0.begin_object(w)
    }
    fn end_object<W: ?Sized + std::io::Write>(&mut self, w: &mut W) -> std::io::Result<()> {
        self.0.end_object(w)
    }
    fn begin_object_key<W: ?Sized + std::io::Write>(&mut self, w: &mut W, first: bool) -> std::io::Result<()> {
        self.0.begin_object_key(w, first)
    }
    fn begin_object_value<W: ?Sized + std::io::Write>(&mut self, w: &mut W) -> std::io::Result<()> {
        self.0.begin_object_value(w)
    }
    fn end_object_value<W: ?Sized + std::io::Write>(&mut self, w: &mut W) -> std::io::Result<()> {
        self.0.end_object_value(w)
    }
}

/// a value as the Python app writes it
pub fn py_json(v: &Value) -> String {
    use serde::Serialize;
    let mut out = Vec::new();
    let mut ser = serde_json::Serializer::with_formatter(
        &mut out,
        PyFormatter(serde_json::ser::PrettyFormatter::with_indent(b"  ")),
    );
    v.serialize(&mut ser).expect("JSON values always serialize");
    String::from_utf8(out).expect("serde_json writes UTF-8")
}

/// `json.dumps(v, ensure_ascii=False)`: one line, ", " and ": " between items
pub fn py_dumps(v: &Value) -> String {
    struct Line;
    impl serde_json::ser::Formatter for Line {
        fn write_f64<W: ?Sized + std::io::Write>(&mut self, w: &mut W, value: f64) -> std::io::Result<()> {
            w.write_all(crate::py::float_repr(value).as_bytes())
        }
        fn begin_array_value<W: ?Sized + std::io::Write>(&mut self, w: &mut W, first: bool) -> std::io::Result<()> {
            if first { Ok(()) } else { w.write_all(b", ") }
        }
        fn begin_object_key<W: ?Sized + std::io::Write>(&mut self, w: &mut W, first: bool) -> std::io::Result<()> {
            if first { Ok(()) } else { w.write_all(b", ") }
        }
        fn begin_object_value<W: ?Sized + std::io::Write>(&mut self, w: &mut W) -> std::io::Result<()> {
            w.write_all(b": ")
        }
    }
    use serde::Serialize;
    let mut out = Vec::new();
    v.serialize(&mut serde_json::Serializer::with_formatter(&mut out, Line)).expect("JSON values always serialize");
    String::from_utf8(out).expect("serde_json writes UTF-8")
}

#[derive(Debug)]
pub enum SaveError {
    /// passwords could not be encrypted (nothing written)
    Seal(String),
    Write(String),
    /// the file is encrypted by the app lock and this process has not unlocked it (nothing written)
    Locked,
}

/// what the app lock binds the settings file's encryption to
pub const LOCK_WHAT: &str = "config";

/// a graph's blocks that have settings, and which: inbounds and outbounds
const SETTINGS_OF: [(&str, &str); 2] = [("inbounds", "inbound"), ("outbounds", "outbound")];

/// The secrets of every inbound and outbound block sealed. Ones sealed already stay as they are.
pub fn seal_graph(graph: &mut Map<String, Value>) -> Result<(), SaveError> {
    for (key, field) in SETTINGS_OF {
        for item in graph.get_mut(key).and_then(Value::as_array_mut).into_iter().flatten() {
            if let Some(Value::Object(settings)) = item.get_mut(field) {
                *settings = secret::seal(settings).map_err(|e| SaveError::Seal(format!("{e:?}")))?;
            }
        }
    }
    Ok(())
}

/// The other way: the secrets as they are, and what was found (`needs_save`: some were not sealed).
pub fn unseal_graph(graph: &mut Map<String, Value>) -> LoadNotes {
    let mut notes = LoadNotes::default();
    for (key, field) in SETTINGS_OF {
        for item in graph.get_mut(key).and_then(Value::as_array_mut).into_iter().flatten() {
            let id = item.get("id").and_then(Value::as_str).unwrap_or("").to_string();
            let Some(settings) = item.get_mut(field) else { continue };
            let (plain, legacy, failed) = secret::unseal(settings);
            *settings = plain;
            notes.needs_save |= legacy;
            notes.undecryptable.extend(failed.into_iter().map(|f| (id.clone(), f)));
        }
    }
    notes
}

/// The settings file's contents for global settings and a (validated) graph: secrets of every inbound and
/// outbound block and of the global settings sealed (Python `config.save`).
pub fn save_text(glob: &Map<String, Value>, graph: &Map<String, Value>) -> Result<String, SaveError> {
    let mut g = graph.clone();
    seal_graph(&mut g)?;
    let glob =
        secret::seal_fields(glob, &secret::GLOBAL_SECRET_FIELDS).map_err(|e| SaveError::Seal(format!("{e:?}")))?;
    let data = json!({"version": 3, "global": glob, "graph": g});
    let text = py_json(&data);
    // (the app lock: the whole file encrypted with the data key)
    Ok(match crate::lock::open_keys() {
        Some(keys) => crate::lock::seal_text(&keys, LOCK_WHAT, &text),
        None => text,
    })
}

/// A backup of the settings: the settings file's own form with the passwords as they are (not sealed: the
/// key belongs to this user on this computer, and a backup is for another PC too). [`parse`] reads it back like an older
/// file with plain passwords.
pub fn backup_text(glob: &Map<String, Value>, graph: &Map<String, Value>) -> String {
    py_json(&json!({"version": 3, "global": glob, "graph": graph}))
}

/// Write the settings file through `<file>.tmp` (replaced in one step, so a crash never leaves half a file).
pub fn save_to(path: &std::path::Path, glob: &Map<String, Value>, graph: &Map<String, Value>) -> Result<(), SaveError> {
    if !crate::lock::is_open() && std::fs::read_to_string(path).is_ok_and(|t| crate::lock::is_sealed(&t)) {
        // (never a plain copy over the locked one)
        return Err(SaveError::Locked);
    }
    let text = save_text(glob, graph)?;
    write_text(path, &text)
}

/// Write the settings file's text through `<file>.tmp` (no check of the app lock: [`save_to`] does that).
pub fn write_text(path: &std::path::Path, text: &str) -> Result<(), SaveError> {
    let w = |e: std::io::Error| SaveError::Write(e.to_string());
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(w)?;
    }
    let tmp =
        path.with_file_name(format!("{}.tmp", path.file_name().and_then(|n| n.to_str()).unwrap_or("config.json")));
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp).map_err(w)?;
    }
    std::fs::write(&tmp, text).map_err(w)?;
    std::fs::rename(&tmp, path).map_err(w)
}
