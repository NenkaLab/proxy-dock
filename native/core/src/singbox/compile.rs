//! ProxyDock proxy (`graph::compile()` output) -> sing-box config (Python: `singbox/compile.py`). Pure
//! functions, no I/O (certificate and rule-set paths come in).

use crate::config::dns_server_spec;
use crate::i18n::tr;
use crate::net::{is_ip_literal, strip_scope};
use crate::secret::truthy;
use serde_json::{Map, Value, json};
use std::net::IpAddr;

pub const IN_TAG: &str = "in";
pub const BANS_TAG: &str = "bans";
pub const TUN_DIRECT: &str = "tun-direct";
pub const TUN_ADDRESS: [&str; 2] = ["172.19.0.1/30", "fdfe:dcba:9876::1/126"];
pub const DNS_TAG: &str = "dns";
pub const LOCAL_DNS: &str = "local";
pub const FAKEIP_TAG: &str = "fakeip";
pub const FAKEIP_V4: &str = "198.18.0.0/15";
pub const FAKEIP_V6: &str = "fc00::/18";
/// ms: urltest never trades the current member for a faster one -> member order wins
pub const FAILOVER_TOLERANCE: i64 = 30000;
/// router conditions that need the destination IP
pub const IP_KEYS: [&str; 3] = ["ip_cidr", "ip_private", "geoip"];
/// internal ranges sing-box's ip_is_private does not cover
pub(crate) const EXTRA_INTERNAL: [&str; 9] = [
    "0.0.0.0/8",
    "100.64.0.0/10",
    "192.0.0.0/24",
    "198.18.0.0/15",
    "224.0.0.0/4",
    "240.0.0.0/4",
    "ff00::/8",
    "64:ff9b:1::/48",
    "2001:db8::/32",
];
const TEST_URL: &str = "https://www.gstatic.com/generate_204";

/// Why a config cannot be built. `Missing` and `Unsupported` are what a subscription server may have (that server
/// is skipped, Python KeyError / ValueError); anything else stops the build.
#[derive(Debug, Clone, PartialEq)]
pub enum BuildError {
    /// a required field is not there
    Missing(String),
    /// a type ProxyDock cannot turn into sing-box, or a value it cannot read
    Unsupported(String),
}

/// what a card's error says (`Unsupported` is already in the user's language)
impl std::fmt::Display for BuildError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BuildError::Missing(k) => f.write_str(&tr("A required setting is missing: {value}").replace("{value}", k)),
            BuildError::Unsupported(s) => f.write_str(s),
        }
    }
}

type R<T> = Result<T, BuildError>;
type Obj = Map<String, Value>;

/// The outbound a Block exit that answers in its own way (FIN, tarpit, TLS, HTTP) sends TCP to, with ProxyDock's
/// sink for that way as the address.
pub const SINK_TAG: &str = "sink";

/// the sink way of a Block exit (None: sing-box refuses, drops or answers DNS itself)
pub fn sink_mode(ob: &Value) -> Option<super::sink::Mode> {
    use super::sink::Mode;
    Some(match ob["block_method"].as_str()? {
        "fin" => Mode::Fin,
        "tarpit" => Mode::Tarpit,
        "tls_alert" => {
            let name = ob["block_alert"].as_str().unwrap_or("access_denied");
            let code = crate::config::BLOCK_ALERTS.iter().find(|(n, _)| *n == name).map(|(_, c)| *c);
            Mode::Alert(code.unwrap_or(super::sink::ACCESS_DENIED))
        }
        "cert" => Mode::Cert,
        "http_status" => Mode::Http(ob["block_status"].as_u64().and_then(|c| u16::try_from(c).ok()).unwrap_or(403)),
        "http_empty" => Mode::Http(200),
        _ => return None,
    })
}

/// a Block exit that answers DNS lookups ("nxdomain" / "null_ip"), in a TUN card
fn dns_method(ob: &Value) -> Option<&str> {
    if ob["type"] != json!("block") {
        return None;
    }
    ob["block_method"].as_str().filter(|m| matches!(*m, "nxdomain" | "null_ip"))
}

fn with(mut r: Value, kv: &[(&str, Value)]) -> Value {
    for (k, v) in kv {
        r[*k] = v.clone();
    }
    r
}

/// an action's fields, to put on a condition
fn under(action: &Value) -> Vec<(&str, Value)> {
    action.as_object().into_iter().flatten().map(|(k, v)| (k.as_str(), v.clone())).collect()
}

/// A Block exit's route rules for `rule` (its conditions, no action yet): refuse (TCP reset, UDP ICMP unreachable),
/// drop without an answer, or send TCP to ProxyDock's sink for its way (FIN, tarpit, TLS alert, certificate, HTTP
/// answer; UDP is refused, or dropped by a tarpit). A DNS way refuses the connections that still come (an app that
/// connects by address). Each is explained in the log as the rule that blocked it.
fn block_rules(rule: Value, ob: &Value) -> Vec<Value> {
    let reject = |r: Value| with(r, &[("action", json!("reject"))]);
    let drop = |r: Value| with(r, &[("action", json!("reject")), ("method", json!("drop"))]);
    if ob["block_method"] == json!("drop") {
        return vec![drop(rule)];
    }
    match sink_mode(ob).and_then(|m| super::sink::port(m).map(|p| (m, p))) {
        Some((mode, port)) => {
            let tcp = if rule.as_object().is_some_and(Map::is_empty) {
                json!({"network": "tcp"})
            } else {
                json!({"type": "logical", "mode": "and", "rules": [rule.clone(), {"network": "tcp"}]})
            };
            let tcp = with(
                tcp,
                &[
                    ("action", json!("route")),
                    ("outbound", json!(SINK_TAG)),
                    ("override_address", json!("127.0.0.1")),
                    ("override_port", json!(port)),
                ],
            );
            vec![tcp, if mode == super::sink::Mode::Tarpit { drop(rule) } else { reject(rule) }]
        }
        None => vec![reject(rule)],
    }
}

/// a router rule's conditions as a DNS rule's (None: one needs the address, the port or the app, which a DNS
/// lookup does not tell: on Windows the system's DNS client asks, not the app)
fn dns_conditions(r: &Value) -> Option<Value> {
    let conds = r["match"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let unknown = ["ip_cidr", "ip_private", "geoip", "port", "process_name", "source_ip_cidr", "rule_list"];
    if conds.is_empty() || conds.iter().any(|m| unknown.iter().any(|k| opt(m, k).is_some())) {
        return None;
    }
    route_rule(conds).ok()
}

/// the DNS rules that answer the lookups `cond` matches the DNS way `method`: "no such name", or 0.0.0.0 / ::
/// (other query types get an empty answer)
fn dns_answers(cond: Value, method: &str) -> Vec<Value> {
    let predefined = |c: Value, kv: &[(&str, Value)]| with(with(c, &[("action", json!("predefined"))]), kv);
    if method == "nxdomain" {
        return vec![predefined(cond, &[("rcode", json!("NXDOMAIN"))])];
    }
    let of_type = |t: &str| match cond.as_object() {
        Some(o) if !o.contains_key("type") && !o.contains_key("invert") => {
            let mut o = o.clone();
            o.insert("query_type".into(), json!([t]));
            Value::Object(o)
        }
        _ => json!({"type": "logical", "mode": "and", "rules": [cond.clone(), {"query_type": [t]}]}),
    };
    vec![
        predefined(of_type("A"), &[("answer", json!(["*. IN A 0.0.0.0"]))]),
        predefined(of_type("AAAA"), &[("answer", json!(["*. IN AAAA ::"]))]),
        predefined(cond, &[("rcode", json!("NOERROR"))]),
    ]
}

/// The DNS rules of a TUN card's Block exits that answer lookups, with the rule each stands for. A router rule's
/// exit answers the lookups its conditions match (when they can be told from the name). A router default's exit
/// answers every lookup no other rule's exit takes, when all those rules can be told from the name (else the
/// default refuses connections only: a lookup for an address rule must still get its real answer).
fn dns_blocks(proxy: &Value) -> Vec<(Value, Reason)> {
    let mut out = vec![];
    let mut passing = vec![];
    let mut whole = true;
    for r in proxy.get("routes").and_then(Value::as_array).into_iter().flatten() {
        let ob = &r["outbound"];
        if let Some(m) = dns_method(ob) {
            if let Some(c) = dns_conditions(r) {
                out.extend(dns_answers(c, m).into_iter().map(|x| (x, Reason::Rule(st(&r["name"]).into()))));
            }
        } else if ob["type"] != json!("block") {
            match dns_conditions(r) {
                Some(c) => passing.push(c),
                // (behind a switch: it matters only while the switch stands so)
                None => match route_rule(&switch_conds(r)) {
                    Ok(c) if !switch_conds(r).is_empty() => passing.push(c),
                    _ => whole = false,
                },
            }
        }
    }
    if let Some(m) = dns_method(&proxy["outbound"])
        && whole
    {
        let cond = if passing.is_empty() {
            json!({})
        } else {
            json!({"type": "logical", "mode": "or", "rules": passing, "invert": true})
        };
        out.extend(dns_answers(cond, m).into_iter().map(|x| (x, Reason::Rule("default".into()))));
    }
    out
}

/// What route rule i blocks: used to explain sing-box "router: match[n] => reject" log lines.
#[derive(Debug, Clone, PartialEq)]
pub enum Reason {
    Banned,
    SelfPort,
    Allow,
    Private,
    /// a router rule (or the router default) that sends traffic to the Block outbound
    Rule(String),
    /// ProxyDock is switched off (the home page's switch): every connection is refused
    Off,
    /// a DNS block's rule that answers lookups "no such name" / 0.0.0.0
    DnsRule(String),
}

impl Reason {
    /// the shape the Python app uses: "banned" / "self" / "allow" / "private" / ["rule", name]
    pub fn to_json(r: &Option<Reason>) -> Value {
        match r {
            None => Value::Null,
            Some(Reason::Banned) => json!("banned"),
            Some(Reason::SelfPort) => json!("self"),
            Some(Reason::Allow) => json!("allow"),
            Some(Reason::Private) => json!("private"),
            Some(Reason::Rule(n)) => json!(["rule", n]),
            Some(Reason::Off) => json!("off"),
            Some(Reason::DnsRule(n)) => json!(["dns_rule", n]),
        }
    }
}

fn get<'a>(o: &'a Value, k: &str) -> R<&'a Value> {
    o.get(k).ok_or_else(|| BuildError::Missing(k.into()))
}

fn opt<'a>(o: &'a Value, k: &str) -> Option<&'a Value> {
    o.get(k).filter(|v| truthy(v))
}

fn st(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}

/// Python `str(v)` for the values a setting can hold
pub fn py_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Bool(b) => {
            if *b {
                "True".into()
            } else {
                "False".into()
            }
        }
        Value::Null => "None".into(),
        Value::Number(n) if n.is_f64() => crate::py::float_repr(n.as_f64().unwrap()),
        other => other.to_string(),
    }
}

fn py_int(s: &str) -> R<i64> {
    crate::py::int(s).ok_or_else(|| BuildError::Unsupported(tr("Not a number: {value}").replace("{value}", s)))
}

fn strip(s: &str) -> String {
    crate::py::strip(s).to_string()
}

/// "a, b; c" -> ["a", "b", "c"] (Python `wgconf.split`)
pub fn split(text: &str) -> Vec<String> {
    text.replace(';', ",").split(',').map(crate::py::strip).filter(|x| !x.is_empty()).map(String::from).collect()
}

fn host_cidr(x: &str) -> R<String> {
    let a: IpAddr = strip_scope(x)
        .parse()
        .map_err(|_| BuildError::Unsupported(tr("Not an IP address: {value}").replace("{value}", x)))?;
    Ok(format!("{a}/{}", if a.is_ipv4() { 32 } else { 128 }))
}

/// Python `ipaddress.ip_network(x, strict=False)` / a single address -> "net/prefix"
fn cidr(x: &str) -> R<String> {
    let Some((addr, prefix)) = x.split_once('/') else { return host_cidr(x) };
    let bad = || BuildError::Unsupported(tr("Not an IP range: {value}").replace("{value}", x));
    let a: IpAddr = addr.parse().map_err(|_| bad())?;
    let p: u32 = prefix.parse().map_err(|_| bad())?;
    match a {
        IpAddr::V4(v4) if p <= 32 => {
            let mask = if p == 0 { 0 } else { u32::MAX << (32 - p) };
            Ok(format!("{}/{p}", std::net::Ipv4Addr::from(u32::from(v4) & mask)))
        }
        IpAddr::V6(v6) if p <= 128 => {
            let mask = if p == 0 { 0 } else { u128::MAX << (128 - p) };
            Ok(format!("{}/{p}", std::net::Ipv6Addr::from(u128::from(v6) & mask)))
        }
        _ => Err(bad()),
    }
}

fn listen(host: &str) -> String {
    if host.to_lowercase() == "localhost" { "127.0.0.1".into() } else { host.into() }
}

/// a JSON object from key/value pairs, in order
fn obj(pairs: Vec<(&str, Value)>) -> Value {
    Value::Object(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

/// a WireGuard server's devices (Python `config.wg_peers`)
pub fn wg_peers(ib: &Value) -> Vec<Value> {
    let text = ib.get("wg_peers").and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or("[]");
    match serde_json::from_str::<Value>(text) {
        Ok(Value::Array(a)) => a.into_iter().filter(|x| x.get("public_key").is_some_and(Value::is_string)).collect(),
        _ => vec![],
    }
}

/// An OpenVPN server card, as a sing-box endpoint (its own network stack: no administrator rights)
fn openvpn_server(ib: &Value) -> R<Value> {
    use crate::ovpn;
    let missing = |k: &str| BuildError::Missing(k.into());
    let pki = ovpn::pki(ib).ok_or_else(|| missing("ovpn_pki"))?;
    let address = ovpn::address(ib).ok_or_else(|| missing("ovpn_address"))?;
    let lines = |k: &str| json!(st(&pki[k]).lines().collect::<Vec<_>>());
    // only the devices in the list: an empty list would let in every certificate the authority ever signed
    let known: Vec<String> = ovpn::devices(ib).iter().filter_map(|d| ovpn::fingerprint(st(&d["cert"]))).collect();
    if known.is_empty() {
        return Err(missing("ovpn_peers"));
    }
    // (the card answers their lookups, see `route`: its own address in the tunnel is the one they ask)
    let dns = address.split('/').next();
    Ok(obj(vec![
        ("type", json!("openvpn-server")),
        ("tag", json!(IN_TAG)),
        ("listen", json!(listen(st(get(ib, "host")?)))),
        ("listen_port", get(ib, "port")?.clone()),
        ("network", json!(ovpn::network(ib))),
        ("address", json!([address, ovpn::V6_NETWORK])),
        (
            "tls",
            json!({"certificate": lines("cert"), "key": lines("key"), "client_certificate": lines("ca"),
                "peer_fingerprint": known, "control_wrap": {"type": "tls_crypt", "key": lines("tls_crypt")}}),
        ),
        (
            "push",
            json!({"redirect_gateway": true, "redirect_gateway_flags": ["def1", "ipv6"], "dns": [dns],
                "ping_interval": "25s", "ping_restart": "120s"}),
        ),
        ("ping_interval", json!("25s")),
        ("ping_restart", json!("240s")),
    ]))
}

/// The card's inbound. cert: (certificate path, key path) for https / hysteria2.
pub fn inbound(ib: &Value, cert: Option<(&str, &str)>) -> R<Value> {
    let t = st(get(ib, "type")?);
    let cert_tls = || -> R<Value> {
        let (c, k) = cert.ok_or_else(|| BuildError::Missing("certificate".into()))?;
        // (a key the app lock keeps sealed comes as its PEM text: inline, as the settings go over stdin)
        if k.starts_with("-----BEGIN") {
            return Ok(json!({"enabled": true, "certificate_path": c, "key": k.lines().collect::<Vec<_>>()}));
        }
        Ok(json!({"enabled": true, "certificate_path": c, "key_path": k}))
    };
    if t == "wireguard" {
        let peers = wg_peers(ib)
            .iter()
            .map(|x| Ok(json!({"public_key": strip(st(&x["public_key"])), "allowed_ips": [get(x, "address")?]})))
            .collect::<R<Vec<Value>>>()?;
        return Ok(obj(vec![
            ("type", json!("wireguard")),
            ("tag", json!(IN_TAG)),
            ("listen_port", get(ib, "port")?.clone()),
            ("address", json!([strip(st(get(ib, "wg_address")?))])),
            ("private_key", json!(strip(st(get(ib, "wg_private_key")?)))),
            ("mtu", opt(ib, "wg_mtu").cloned().unwrap_or(json!(1408))),
            ("peers", Value::Array(peers)),
        ]));
    }
    if t == "openvpn" {
        return openvpn_server(ib);
    }
    if t == "tun" {
        return Ok(obj(vec![
            ("type", json!("tun")),
            ("tag", json!(IN_TAG)),
            ("address", json!(TUN_ADDRESS)),
            ("mtu", json!(9000)),
            ("auto_route", json!(true)),
            ("strict_route", json!(ib.get("tun_strict_route").is_some_and(truthy))),
            ("stack", ib.get("tun_stack").cloned().unwrap_or(json!("mixed"))),
        ]));
    }
    let base = |kind: &str| -> R<Vec<(&'static str, Value)>> {
        Ok(vec![
            ("type", json!(kind)),
            ("tag", json!(IN_TAG)),
            ("listen", json!(listen(st(get(ib, "host")?)))),
            ("listen_port", get(ib, "port")?.clone()),
        ])
    };
    // A server's sign-in, never an empty one: sing-box would run the server and let in whoever sends an empty one too.
    // It is empty when the saved one could not be decrypted, on another PC.
    let not_empty = |v: String, why: &str| -> R<Value> {
        if v.is_empty() { Err(BuildError::Unsupported(tr(why))) } else { Ok(json!(v)) }
    };
    let filled = |k: &str, why: &str| -> R<Value> { not_empty(st(get(ib, k)?).to_string(), why) };
    let users = || -> R<Value> {
        let password =
            filled("password", "Enter a username and password to enable authentication (255 bytes max each)")?;
        Ok(json!([{"username": get(ib, "username")?, "password": password}]))
    };
    match t {
        // a DNS server: every query that comes is answered by the DNS section (route: hijack-dns)
        "dns" => Ok(obj(base("direct")?)),
        "forward" => {
            let mut d = base("direct")?;
            let host = strip(st(get(ib, "fwd_host")?));
            d.push(("override_address", json!(host.trim_matches(['[', ']']))));
            d.push(("override_port", get(ib, "fwd_port")?.clone()));
            let net = ib.get("fwd_network").cloned().unwrap_or(json!("tcp"));
            if net == json!("tcp") || net == json!("udp") {
                d.push(("network", net));
            }
            Ok(obj(d))
        }
        "socks5" | "socks4" => {
            let mut d = base("socks")?;
            if t == "socks5" && truthy(get(ib, "auth_enabled")?) {
                d.push(("users", users()?));
            }
            Ok(obj(d))
        }
        "http" | "https" | "mixed" => {
            let mut d = base(if t == "mixed" { "mixed" } else { "http" })?;
            if truthy(get(ib, "auth_enabled")?) {
                d.push(("users", users()?));
            }
            if t == "https" {
                d.push(("tls", cert_tls()?));
            }
            Ok(obj(d))
        }
        "shadowsocks" => {
            let mut d = base("shadowsocks")?;
            d.push(("method", get(ib, "ss_method")?.clone()));
            d.push(("password", get(ib, "ss_password")?.clone()));
            if ib.get("mux_accept") == Some(&json!(true)) {
                d.push(("multiplex", json!({"enabled": true})));
            }
            Ok(obj(d))
        }
        "hysteria2" => {
            let mut d = base("hysteria2")?;
            let password = filled("hy2_password", "The Hysteria2 password must be at least 8 characters")?;
            d.push(("users", json!([{"password": password}])));
            d.push(("tls", cert_tls()?));
            if let Some(p) = opt(ib, "hy2_obfs_password") {
                d.push(("obfs", json!({"type": "salamander", "password": p})));
            }
            if let Some(v) = opt(ib, "hy2_up_mbps") {
                d.push(("up_mbps", v.clone()));
            }
            if let Some(v) = opt(ib, "hy2_down_mbps") {
                d.push(("down_mbps", v.clone()));
            }
            Ok(obj(d))
        }
        "vless" | "vmess" | "trojan" | "tuic" | "anytls" => {
            let mut d = base(t)?;
            let uuid = || -> R<Value> {
                not_empty(strip(st(get(ib, "srv_uuid")?)), "Server: the user UUID is not valid (click 'Generate')")
            };
            let password = || filled("srv_password", "Server: enter a password (or click 'Generate')");
            let sec = ib.get("srv_security").and_then(Value::as_str).unwrap_or("tls");
            let user = match t {
                "vless" => {
                    let mut u = json!({"uuid": uuid()?});
                    if let Some(f) = opt(ib, "srv_flow").filter(|_| sec != "none") {
                        u["flow"] = f.clone();
                    }
                    u
                }
                "vmess" => json!({"uuid": uuid()?, "alterId": 0}),
                "tuic" => json!({"uuid": uuid()?, "password": password()?}),
                _ => json!({"password": password()?}),
            };
            d.push(("users", json!([user])));
            if t == "tuic" {
                d.push(("congestion_control", json!("bbr")));
            }
            if t == "vless" && sec == "reality" {
                let hs = strip(st(get(ib, "reality_handshake")?));
                let (h, p) = match hs.rsplit_once(':') {
                    Some((h, p)) if p.parse::<u16>().is_ok() => (h.to_string(), p.parse::<u16>().unwrap()),
                    _ => (hs.to_string(), 443),
                };
                d.push((
                    "tls",
                    json!({"enabled": true, "server_name": h, "reality": {"enabled": true,
                        "handshake": {"server": h, "server_port": p},
                        "private_key": strip(st(get(ib, "reality_private_key")?)),
                        "short_id": [strip(st(get(ib, "reality_short_id")?))]}}),
                ));
            } else if crate::config::inbound_uses_cert(ib) {
                let mut tl = cert_tls()?;
                if t == "tuic" {
                    tl["alpn"] = json!(["h3"]);
                }
                d.push(("tls", tl));
            }
            Ok(obj(d))
        }
        _ => Err(BuildError::Unsupported(tr("Unsupported inbound type: {value}").replace("{value}", t))),
    }
}

fn tls(ob: &Value) -> R<Value> {
    let sni = match opt(ob, "sni") {
        Some(v) => v.clone(),
        None => get(ob, "host")?.clone(),
    };
    let verify = ob.get("tls_verify").map(truthy).unwrap_or(true);
    let mut t = json!({"enabled": true, "server_name": sni, "insecure": !verify});
    let kind = ob.get("type").and_then(Value::as_str).unwrap_or("");
    if let (Some(pin), true) = (opt(ob, "pin_sha256"), kind == "https" || kind == "hysteria2") {
        t["certificate_sha256"] = json!([pin_base64(st(pin))?]);
    }
    let reality = kind == "vless" && ob.get("security") == Some(&json!("reality"));
    // splitting the ClientHello (into TCP segments, TLS records or both) gets past filters that read the name in it
    let quic = matches!(kind, "hysteria2" | "hysteria" | "tuic");
    match ob.get("tls_fragment").and_then(Value::as_str).unwrap_or("") {
        _ if quic || reality => {}
        "packet" => t["fragment"] = json!(true),
        "record" => t["record_fragment"] = json!(true),
        "both" => {
            t["fragment"] = json!(true);
            t["record_fragment"] = json!(true);
        }
        _ => {}
    }
    // Encrypted Client Hello: the config as given, or (empty) from the server name's DNS HTTPS record
    if ob.get("ech").is_some_and(truthy) && !reality {
        let lines = ech_config_lines(ob.get("ech_config").and_then(Value::as_str).unwrap_or(""))?;
        t["ech"] = if lines.is_empty() { json!({"enabled": true}) } else { json!({"enabled": true, "config": lines}) };
    }
    Ok(t)
}

/// an ECH config as sing-box wants it (PEM lines) from PEM or the bare base64 that links and Clash carry;
/// empty: none (asked from DNS)
pub fn ech_config_lines(raw: &str) -> R<Vec<String>> {
    use base64::Engine;
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(vec![]);
    }
    let body: String = raw.lines().map(str::trim).filter(|l| !l.starts_with("-----")).collect();
    let ok = base64::engine::general_purpose::STANDARD.decode(&body).is_ok_and(|b| b.len() > 4);
    if !ok || (raw.contains("-----") && !raw.contains("-----BEGIN ECH CONFIGS-----")) {
        return Err(BuildError::Unsupported(tr("Invalid ECH config: paste it as base64 or PEM")));
    }
    Ok(vec!["-----BEGIN ECH CONFIGS-----".into(), body, "-----END ECH CONFIGS-----".into()])
}

/// an SSH exit's private key: its text (as PEM lines) or the path of its file
#[derive(Debug, PartialEq)]
pub enum SshKey {
    Text(Vec<String>),
    Path(String),
}

/// The SSH private key field: empty = none, `-----BEGIN … PRIVATE KEY-----` = the key itself (its line breaks
/// may have been lost when pasted into one line: put back), anything else = a file path.
pub fn ssh_key(raw: &str) -> R<Option<SshKey>> {
    use base64::Engine;
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(None);
    }
    if !raw.starts_with("-----BEGIN ") {
        return Ok(Some(SshKey::Path(raw.trim_matches('"').to_string())));
    }
    let bad = || BuildError::Unsupported(tr("Invalid private key: paste the whole key, from -----BEGIN to -----END"));
    let head_end = raw[5..].find("-----").map(|i| i + 10).ok_or_else(bad)?;
    let head = &raw[..head_end];
    let label = head.trim_start_matches("-----BEGIN ").trim_end_matches("-----");
    let foot = format!("-----END {label}-----");
    let foot_at = raw.find(&foot).ok_or_else(bad)?;
    let body: String = raw[head_end..foot_at].chars().filter(|c| !c.is_whitespace()).collect();
    if !label.ends_with("PRIVATE KEY") || body.contains(':') {
        return Err(bad());
    }
    base64::engine::general_purpose::STANDARD.decode(&body).map_err(|_| bad())?;
    let mut lines = vec![head.to_string()];
    lines.extend(body.as_bytes().chunks(70).map(|c| String::from_utf8_lossy(c).to_string()));
    lines.push(foot);
    Ok(Some(SshKey::Text(lines)))
}

/// ProxyDock's pin_sha256 (hex SHA-256 of the whole DER certificate, colons allowed, as in Hysteria2 share links)
/// as sing-box 1.15 certificate_sha256 wants it: base64 of the same 32 bytes
pub fn pin_base64(pin: &str) -> R<String> {
    use base64::Engine;
    let h: String = pin.chars().filter(|c| *c != ':').collect::<String>().to_ascii_lowercase();
    let bytes: Option<Vec<u8>> = (h.len() == 64 && h.bytes().all(|c| c.is_ascii_hexdigit()))
        .then(|| (0..32).map(|i| u8::from_str_radix(&h[i * 2..i * 2 + 2], 16).ok()).collect())
        .flatten();
    match bytes {
        Some(b) => Ok(base64::engine::general_purpose::STANDARD.encode(b)),
        None => Err(BuildError::Unsupported(tr("Invalid certificate fingerprint: {value}").replace("{value}", pin))),
    }
}

/// TLS for VLESS / VMess / Trojan / TUIC: SNI, verification, ALPN, uTLS fingerprint, REALITY
fn tls_full(ob: &Value, default_alpn: Option<Vec<&str>>) -> R<Value> {
    let mut t = tls(ob)?;
    let alpn = split(ob.get("alpn").and_then(Value::as_str).unwrap_or(""));
    if !alpn.is_empty() {
        t["alpn"] = json!(alpn);
    } else if let Some(d) = default_alpn {
        t["alpn"] = json!(d);
    }
    let kind = st(get(ob, "type")?);
    if let Some(fp) = opt(ob, "fingerprint")
        && kind != "tuic"
    {
        t["utls"] = json!({"enabled": true, "fingerprint": fp});
    }
    if ob.get("security") == Some(&json!("reality")) && kind == "vless" {
        let pk = strip(st(get(ob, "reality_public_key")?));
        let sid = strip(ob.get("reality_short_id").and_then(Value::as_str).unwrap_or(""));
        t["reality"] = json!({"enabled": true, "public_key": pk, "short_id": sid});
        t.as_object_mut().unwrap().shift_remove("insecure");
    }
    Ok(t)
}

fn transport(ob: &Value) -> Option<Value> {
    crate::transport::singbox(ob)
}

/// One outbound (not following via). WireGuard comes out as a sing-box endpoint.
/// the exit types sing-box can multiplex
pub const MUX_TYPES: [&str; 4] = ["shadowsocks", "trojan", "vmess", "vless"];

/// an exit's `multiplex` (None: off)
pub fn multiplex(ob: &Value) -> R<Option<Value>> {
    let t = ob["type"].as_str().unwrap_or("");
    let proto = ob["mux"].as_str().unwrap_or("");
    if proto.is_empty() || !MUX_TYPES.contains(&t) {
        return Ok(None);
    }
    if !["smux", "yamux", "h2mux"].contains(&proto) {
        return Err(BuildError::Unsupported(tr("Unsupported multiplex: {value}").replace("{value}", proto)));
    }
    if t == "vless" && !ob["vless_flow"].as_str().unwrap_or("").is_empty() {
        return Err(BuildError::Unsupported(tr("Multiplex does not work with a VLESS flow (Vision): turn one off")));
    }
    let n = |k: &str| ob[k].as_i64().unwrap_or(0);
    let mut m = json!({"enabled": true, "protocol": proto});
    if n("mux_max_conns") > 0 {
        m["max_connections"] = json!(n("mux_max_conns"));
    }
    if ob["mux_padding"] == json!(true) {
        m["padding"] = json!(true);
    }
    let (up, down) = (n("mux_brutal_up"), n("mux_brutal_down"));
    if up > 0 || down > 0 {
        if up <= 0 || down <= 0 {
            return Err(BuildError::Unsupported(tr("TCP Brutal needs both speeds")));
        }
        m["brutal"] = json!({"enabled": true, "up_mbps": up, "down_mbps": down});
    }
    Ok(Some(m))
}

/// one exit as a sing-box outbound, with its multiplex
pub fn outbound(ob: &Value, tag: &str) -> R<Value> {
    let mut o = outbound_only(ob, tag)?;
    if let Some(m) = multiplex(ob)? {
        o["multiplex"] = m;
    }
    Ok(o)
}

fn outbound_only(ob: &Value, tag: &str) -> R<Value> {
    let t = st(get(ob, "type")?).to_string();
    if t == "direct" {
        let mut d = obj(vec![("type", json!("direct")), ("tag", json!(tag))]);
        let bind = ob.get("bind").filter(|v| truthy(v)).and_then(Value::as_str).unwrap_or("");
        if !bind.is_empty() && is_ip_literal(bind) {
            let key = if bind.contains(':') { "inet6_bind_address" } else { "inet4_bind_address" };
            d[key] = json!(strip_scope(bind));
        }
        return Ok(d);
    }
    let srv = |kind: &str| -> R<Vec<(&'static str, Value)>> {
        Ok(vec![
            ("type", json!(kind)),
            ("tag", json!(tag)),
            ("server", get(ob, "host")?.clone()),
            ("server_port", get(ob, "port")?.clone()),
        ])
    };
    let login = |d: &mut Vec<(&'static str, Value)>, with_password: bool| {
        if let Some(u) = opt(ob, "username") {
            d.push(("username", u.clone()));
            if with_password {
                d.push(("password", ob.get("password").cloned().unwrap_or(json!(""))));
            }
        }
    };
    let with_transport = |mut d: Vec<(&'static str, Value)>| {
        if let Some(tr) = transport(ob) {
            d.push(("transport", tr));
        }
        obj(d)
    };
    match t.as_str() {
        "http" | "https" => {
            let mut d = srv("http")?;
            login(&mut d, true);
            if t == "https" {
                d.push(("tls", tls(ob)?));
            }
            Ok(obj(d))
        }
        "socks5" => {
            let mut d = srv("socks")?;
            d.push(("version", json!("5")));
            login(&mut d, true);
            Ok(obj(d))
        }
        "socks4" => {
            let mut d = srv("socks")?;
            d.push(("version", json!("4a")));
            login(&mut d, false);
            Ok(obj(d))
        }
        "shadowsocks" => {
            let mut d = srv("shadowsocks")?;
            d.push(("method", get(ob, "ss_method")?.clone()));
            d.push(("password", get(ob, "ss_password")?.clone()));
            // (ShadowTLS is not a sing-box plugin: `outbound_set` puts a ShadowTLS outbound under this one)
            if let Some(plugin) = opt(ob, "ss_plugin").filter(|p| *p != &json!("shadow-tls")) {
                d.push(("plugin", plugin.clone()));
                d.push(("plugin_opts", ob.get("ss_plugin_opts").cloned().unwrap_or(json!(""))));
            }
            Ok(obj(d))
        }
        "hysteria" => {
            let mut d = srv("hysteria")?;
            if let Some(a) = opt(ob, "hy2_password") {
                d.push(("auth_str", a.clone()));
            }
            if let Some(p) = opt(ob, "hy2_obfs_password") {
                d.push(("obfs", p.clone()));
            }
            d.push(("up_mbps", ob.get("hy2_up_mbps").cloned().unwrap_or(json!(0))));
            d.push(("down_mbps", ob.get("hy2_down_mbps").cloned().unwrap_or(json!(0))));
            // (QUIC: no uTLS fingerprint; Hysteria 1's own ALPN unless the block names one)
            let mut t = tls(ob)?;
            let alpn = split(ob.get("alpn").and_then(Value::as_str).unwrap_or(""));
            t["alpn"] = if alpn.is_empty() { json!(["hysteria"]) } else { json!(alpn) };
            d.push(("tls", t));
            Ok(obj(d))
        }
        "hysteria2" => {
            let mut d = srv("hysteria2")?;
            d.push(("password", get(ob, "hy2_password")?.clone()));
            d.push(("tls", tls(ob)?));
            if let Some(p) = opt(ob, "hy2_obfs_password") {
                d.push(("obfs", json!({"type": "salamander", "password": p})));
            }
            if let Some(v) = opt(ob, "hy2_up_mbps") {
                d.push(("up_mbps", v.clone()));
            }
            if let Some(v) = opt(ob, "hy2_down_mbps") {
                d.push(("down_mbps", v.clone()));
            }
            let ports_text = ob.get("hy2_ports").filter(|v| truthy(v)).and_then(Value::as_str).unwrap_or("");
            if !crate::py::strip(ports_text).is_empty()
                && let Some(ports) = crate::config::hop_ports(ports_text)
            {
                d.push(("server_ports", json!(ports)));
                let interval = opt(ob, "hy2_hop_interval").cloned().unwrap_or(json!(30));
                d.push(("hop_interval", json!(format!("{}s", py_str(&interval)))));
            }
            Ok(obj(d))
        }
        "vless" => {
            let mut d = srv("vless")?;
            d.push(("uuid", json!(strip(st(get(ob, "uuid")?)))));
            d.push(("packet_encoding", json!("xudp")));
            if let Some(f) = opt(ob, "vless_flow") {
                d.push(("flow", f.clone()));
            }
            if ob.get("security").cloned().unwrap_or(json!("tls")) != json!("none") {
                d.push(("tls", tls_full(ob, None)?));
            }
            Ok(with_transport(d))
        }
        "vmess" => {
            let mut d = srv("vmess")?;
            d.push(("uuid", json!(strip(st(get(ob, "uuid")?)))));
            d.push(("security", opt(ob, "vmess_cipher").cloned().unwrap_or(json!("auto"))));
            d.push(("alter_id", ob.get("vmess_alter_id").cloned().unwrap_or(json!(0))));
            d.push(("packet_encoding", json!("xudp")));
            if ob.get("security").cloned().unwrap_or(json!("none")) == json!("tls") {
                d.push(("tls", tls_full(ob, None)?));
            }
            Ok(with_transport(d))
        }
        "trojan" => {
            let mut d = srv("trojan")?;
            d.push(("password", get(ob, "password")?.clone()));
            d.push(("tls", tls_full(ob, None)?));
            Ok(with_transport(d))
        }
        "ssh" => {
            let mut d = srv("ssh")?;
            d.push(("user", json!(strip(st(get(ob, "username")?)))));
            if let Some(pw) = opt(ob, "password") {
                d.push(("password", pw.clone()));
            }
            match ssh_key(ob.get("ssh_private_key").and_then(Value::as_str).unwrap_or(""))? {
                Some(SshKey::Text(lines)) => d.push(("private_key", json!(lines))),
                Some(SshKey::Path(p)) => d.push(("private_key_path", json!(p))),
                None => {}
            }
            if let Some(pp) = opt(ob, "ssh_key_passphrase") {
                d.push(("private_key_passphrase", pp.clone()));
            }
            let keys = split(ob.get("ssh_host_key").and_then(Value::as_str).unwrap_or(""));
            if !keys.is_empty() {
                d.push(("host_key", json!(keys)));
            }
            Ok(obj(d))
        }
        "anytls" => {
            let mut d = srv("anytls")?;
            d.push(("password", get(ob, "password")?.clone()));
            d.push(("tls", tls_full(ob, None)?));
            Ok(obj(d))
        }
        "tuic" => {
            let mut d = srv("tuic")?;
            d.push(("uuid", json!(strip(st(get(ob, "uuid")?)))));
            d.push(("password", get(ob, "password")?.clone()));
            d.push(("congestion_control", opt(ob, "tuic_congestion").cloned().unwrap_or(json!("bbr"))));
            d.push(("udp_relay_mode", opt(ob, "tuic_udp_relay").cloned().unwrap_or(json!("native"))));
            d.push(("tls", tls_full(ob, Some(vec!["h3"]))?));
            Ok(obj(d))
        }
        "wireguard" => {
            let mut peer = obj(vec![
                ("address", get(ob, "host")?.clone()),
                ("port", get(ob, "port")?.clone()),
                ("public_key", json!(strip(st(get(ob, "wg_peer_public_key")?)))),
                ("allowed_ips", json!(split(st(get(ob, "wg_allowed_ips")?)))),
            ]);
            if let Some(k) = opt(ob, "wg_preshared_key") {
                peer["pre_shared_key"] = json!(strip(st(k)));
            }
            if let Some(k) = opt(ob, "wg_keepalive") {
                peer["persistent_keepalive_interval"] = k.clone();
            }
            Ok(obj(vec![
                ("type", json!("wireguard")),
                ("tag", json!(tag)),
                ("address", json!(split(st(get(ob, "wg_address")?)))),
                ("private_key", json!(strip(st(get(ob, "wg_private_key")?)))),
                ("mtu", opt(ob, "wg_mtu").cloned().unwrap_or(json!(1408))),
                ("peers", json!([peer])),
            ]))
        }
        _ => Err(BuildError::Unsupported(tr("Unsupported outbound type: {value}").replace("{value}", &t.to_string()))),
    }
}

/// One block as sing-box outbounds: the one named `tag` first, the one that dials the server last (the same one
/// for every block but Shadowsocks over ShadowTLS: <tag> -detour-> <tag>_stls)
pub fn outbound_set(ob: &Value, tag: &str) -> R<Vec<Value>> {
    let mut d = outbound(ob, tag)?;
    if st(get(ob, "type")?) != "shadowsocks" || ob.get("ss_plugin") != Some(&json!("shadow-tls")) {
        return Ok(vec![d]);
    }
    let o = crate::transport::plugin_opts(ob.get("ss_plugin_opts").and_then(Value::as_str).unwrap_or(""));
    let host =
        o.get("host").filter(|h| !h.is_empty()).ok_or_else(|| BuildError::Unsupported(tr("ShadowTLS needs a host")))?;
    let version: u8 = o
        .get("version")
        .map_or(Ok(3), |v| v.parse())
        .map_err(|_| BuildError::Unsupported(tr("Unsupported ShadowTLS version")))?;
    let fp = opt(ob, "fingerprint").and_then(Value::as_str).unwrap_or("chrome");
    let stls_tag = format!("{tag}_stls");
    let mut stls = json!({
        "type": "shadowtls", "tag": stls_tag, "server": d["server"].clone(), "server_port": d["server_port"].clone(),
        "version": version,
        "tls": {"enabled": true, "server_name": host, "utls": {"enabled": true, "fingerprint": fp}},
    });
    if version > 1 {
        stls["password"] = json!(o.get("password").cloned().unwrap_or_default());
    }
    d["detour"] = json!(stls_tag);
    Ok(vec![d, stls])
}

/// The via chain as sing-box outbounds: <prefix>0 (the card's outbound) -detour-> <prefix>1 -> ... A Block outbound
/// has none (it becomes a reject rule). A network interface applies to the hop that dials out itself.
pub fn outbounds(ob: &Value, prefix: &str) -> R<Vec<Value>> {
    let mut out = vec![];
    let mut i = 0;
    let mut cur = ob;
    while truthy(cur) && get(cur, "type")? != &json!("block") {
        let tag = format!("{prefix}{i}");
        match st(&cur["type"]) {
            "subscription" => {
                out.extend(subscription_outbounds(cur, &tag)?);
                break;
            }
            "group" => {
                out.extend(group_outbounds(cur, &tag)?);
                break;
            }
            _ => {}
        }
        let mut set = outbound_set(cur, &tag)?;
        let d = set.last_mut().expect("one outbound at least");
        if cur.get("via").is_some_and(truthy) {
            d["detour"] = json!(format!("{prefix}{}", i + 1));
        } else if let Some(iface) = opt(cur, "interface") {
            leave_through(d, iface);
        }
        out.extend(set);
        cur = cur.get("via").unwrap_or(&Value::Null);
        i += 1;
    }
    Ok(out)
}

/// An outbound's network interface: a card's name for sing-box's bind_interface, or a VPN bypass VM (`@bypass`,
/// `@bypass:<name>`): then it dials through that VM's socks outbound (added by `build`).
fn leave_through(d: &mut Value, iface: &Value) {
    match crate::bypass::instance_of(st(iface)) {
        // (sing-box takes no detour on a Direct outbound: it becomes an alias of the VM's outbound)
        Some(name) if d["type"] == json!("direct") => {
            *d = json!({"type": "selector", "tag": d["tag"].clone(), "outbounds": [crate::bypass::tag_for(&name)]});
        }
        Some(name) => d["detour"] = json!(crate::bypass::tag_for(&name)),
        None => d["bind_interface"] = iface.clone(),
    }
}

/// the servers of a subscription block (Python `subscription.servers_of`)
pub fn servers_of(ob: &Value) -> Vec<Value> {
    let text = ob.get("sub_servers").filter(|v| truthy(v)).and_then(Value::as_str).unwrap_or("[]");
    match serde_json::from_str::<Value>(text) {
        Ok(Value::Array(a)) => a.into_iter().filter(|s| s.get("outbound").is_some_and(Value::is_object)).collect(),
        _ => vec![],
    }
}

/// A subscription block: one outbound per server plus a group with the block's tag (selector = the chosen server,
/// urltest = the fastest one).
pub fn subscription_outbounds(ob: &Value, tag: &str) -> R<Vec<Value>> {
    let mut members = vec![];
    let mut tags: Vec<(Value, String)> = vec![];
    for (i, s) in servers_of(ob).iter().enumerate() {
        let mut m = s["outbound"].clone();
        m["via"] = Value::Null;
        let mut set = match outbound_set(&m, &format!("{tag}_m{i}")) {
            Ok(d) => d,
            Err(_) => continue,
        };
        if let Some(iface) = opt(ob, "interface") {
            leave_through(set.last_mut().expect("one outbound at least"), iface);
        }
        let name = get(s, "name")?.clone();
        tags.push((name, st(&set[0]["tag"]).to_string()));
        members.extend(set);
    }
    if tags.is_empty() {
        return Ok(vec![json!({"type": "block", "tag": tag})]);
    }
    let all: Vec<&String> = tags.iter().map(|(_, t)| t).collect();
    let group = if ob.get("sub_mode") == Some(&json!("select")) {
        let chosen = ob
            .get("sub_selected")
            .and_then(|sel| tags.iter().find(|(n, _)| n == sel))
            .map(|(_, t)| t.clone())
            .unwrap_or_else(|| tags[0].1.clone());
        obj(vec![
            ("type", json!("selector")),
            ("tag", json!(tag)),
            ("outbounds", json!(all)),
            ("default", json!(chosen)),
            ("interrupt_exist_connections", json!(true)),
        ])
    } else {
        obj(vec![
            ("type", json!("urltest")),
            ("tag", json!(tag)),
            ("outbounds", json!(all)),
            ("url", opt(ob, "sub_test_url").cloned().unwrap_or(json!(TEST_URL))),
            ("interval", json!("3m")),
            ("tolerance", json!(50)),
        ])
    };
    members.push(group);
    Ok(members)
}

/// Python `max(a, v)`: v only when it is larger (a when equal)
fn py_max(a: i64, v: &Value) -> Value {
    match v.as_f64() {
        Some(f) if f > a as f64 => v.clone(),
        _ => json!(a),
    }
}

/// A group block: every member's chain (first hop <tag>_m<k>_0) plus a urltest / selector with the block's tag.
/// auto = the fastest member; failover = the first member in order that answers (a tolerance larger than any
/// delay keeps the first working member); select = the chosen one.
pub fn group_outbounds(ob: &Value, tag: &str) -> R<Vec<Value>> {
    let mut out = vec![];
    let mut heads = vec![];
    let members: Vec<Value> = opt(ob, "members").and_then(Value::as_array).cloned().unwrap_or_default();
    for (k, m) in members.iter().enumerate() {
        let chain = outbounds(get(m, "outbound")?, &format!("{tag}_m{k}_"))?;
        if !chain.is_empty() {
            out.extend(chain);
            heads.push(format!("{tag}_m{k}_0"));
        }
    }
    if heads.is_empty() {
        return Err(BuildError::Unsupported(tr("The group has no members")));
    }
    if ob.get("group_mode") == Some(&json!("select")) {
        let mut ids = vec![];
        for m in &members {
            if !outbounds(get(m, "outbound")?, "x")?.is_empty() {
                ids.push(m.get("id").cloned().unwrap_or(Value::Null));
            }
        }
        let chosen = ob
            .get("group_selected")
            .and_then(|sel| ids.iter().position(|i| i == sel))
            .map(|i| heads[i].clone())
            .unwrap_or_else(|| heads[0].clone());
        out.push(obj(vec![
            ("type", json!("selector")),
            ("tag", json!(tag)),
            ("outbounds", json!(heads)),
            ("default", json!(chosen)),
            ("interrupt_exist_connections", json!(true)),
        ]));
        return Ok(out);
    }
    let failover = ob.get("group_mode") == Some(&json!("failover"));
    let interval = py_max(10, opt(ob, "group_interval").unwrap_or(&json!(180)));
    let tolerance =
        if failover { json!(FAILOVER_TOLERANCE) } else { py_max(0, ob.get("group_tolerance").unwrap_or(&json!(50))) };
    out.push(obj(vec![
        ("type", json!("urltest")),
        ("tag", json!(tag)),
        ("outbounds", json!(heads)),
        ("url", opt(ob, "group_test_url").cloned().unwrap_or(json!(TEST_URL))),
        ("interval", json!(format!("{}s", py_str(&interval)))),
        ("tolerance", tolerance),
        ("interrupt_exist_connections", json!(true)),
    ]));
    Ok(out)
}

fn strs(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array).map(|a| a.iter().map(|x| st(x).to_string()).collect()).unwrap_or_default()
}

/// rule-set tag of a GeoIP / Geosite name (Python `rulesets.tag`)
pub fn ruleset_tag(kind: &str, name: &str) -> String {
    super::rulesets::tag(kind, name)
}

/// One router rule's conditions -> sing-box rule fields (without the action).
pub fn match_fields(m: &Value) -> R<Value> {
    let mut d = Obj::new();
    if let Some(tag) = opt(m, "switch") {
        // (its rule-set takes everything while the switch is on, and nothing while it is off)
        d.insert("rule_set".into(), json!([tag]));
        if m["on"] != json!(true) {
            d.insert("invert".into(), json!(true));
        }
        return Ok(Value::Object(d));
    }
    if opt(m, "domain").is_some() {
        d.insert(
            "domain".into(),
            json!(strs(m.get("domain")).iter().map(|x| x.trim_end_matches('.')).collect::<Vec<_>>()),
        );
    }
    if opt(m, "domain_suffix").is_some() {
        let v: Vec<String> = strs(m.get("domain_suffix"))
            .iter()
            .map(|x| x.trim_start_matches('*').trim_start_matches('.').trim_end_matches('.').to_string())
            .collect();
        d.insert("domain_suffix".into(), json!(v));
    }
    if opt(m, "domain_keyword").is_some() {
        d.insert("domain_keyword".into(), json!(strs(m.get("domain_keyword"))));
    }
    if opt(m, "ip_cidr").is_some() {
        d.insert("ip_cidr".into(), json!(strs(m.get("ip_cidr")).iter().map(|x| cidr(x)).collect::<R<Vec<_>>>()?));
    }
    if opt(m, "ip_private").is_some() {
        d.insert("ip_is_private".into(), json!(true));
    }
    if opt(m, "source_ip_cidr").is_some() {
        d.insert(
            "source_ip_cidr".into(),
            json!(strs(m.get("source_ip_cidr")).iter().map(|x| cidr(x)).collect::<R<Vec<_>>>()?),
        );
    }
    let mut sets: Vec<String> = strs(m.get("geoip")).iter().map(|x| ruleset_tag("geoip", x)).collect();
    sets.extend(strs(m.get("geosite")).iter().map(|x| ruleset_tag("geosite", x)));
    sets.extend(strs(m.get("rule_list")).iter().map(|x| ruleset_tag("list", x)));
    if !sets.is_empty() {
        d.insert("rule_set".into(), json!(sets));
    }
    let (mut ports, mut ranges) = (vec![], vec![]);
    for x in strs(m.get("port")) {
        if let Some((a, b)) = x.split_once('-') {
            ranges.push(format!("{}:{}", py_int(a)?, py_int(b)?));
        } else {
            ports.push(py_int(&x)?);
        }
    }
    if !ports.is_empty() {
        d.insert("port".into(), json!(ports));
    }
    if !ranges.is_empty() {
        d.insert("port_range".into(), json!(ranges));
    }
    if opt(m, "process_name").is_some() {
        // sing-box's process_name compares the file name case-sensitively ("Chrome.exe" misses chrome.exe), so the
        // programs go as case-blind patterns on the program's path: a name in any folder, a path that one file
        let programs: Vec<String> = strs(m.get("process_name")).iter().map(|n| program_regex(n)).collect();
        d.insert("process_path_regex".into(), json!(programs));
    }
    Ok(Value::Object(d))
}

/// whether a program condition's entry is a file's path ("C:\\Games\\game.exe") rather than a file name
pub fn is_program_path(entry: &str) -> bool {
    entry.contains(['\\', '/'])
}

/// a program condition's entry as a pattern on the program's path (Go RE2), case ignored: a file name matches
/// that file in any folder, a path that file only (either slash)
fn program_regex(entry: &str) -> String {
    let entry = entry.trim();
    let path = is_program_path(entry);
    let mut out = String::from(if path { "(?i)^" } else { r"(?i)(?:^|[\\/])" });
    for c in entry.chars() {
        if c == '\\' || c == '/' {
            out.push_str(r"[\\/]");
            continue;
        }
        if r".+*?()|[]{}^$".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('$');
    out
}

/// conditions of every router rule on the way (all must match)
pub fn route_rule(conds: &[Value]) -> R<Value> {
    if conds.len() == 1 {
        return match_fields(&conds[0]);
    }
    Ok(json!({"type": "logical", "mode": "and", "rules": conds.iter().map(match_fields).collect::<R<Vec<_>>>()?}))
}

fn allow_rule(domains: &[String]) -> R<Value> {
    let (mut exact, mut suffix, mut cidrs) = (vec![], vec![], vec![]);
    for d in domains.iter().map(|x| x.to_lowercase().trim_end_matches('.').to_string()) {
        if let Some(s) = d.strip_prefix("*.") {
            suffix.push(s.to_string());
        } else if is_ip_literal(&d) {
            cidrs.push(host_cidr(&d)?);
        } else {
            exact.push(d);
        }
    }
    let mut rule = obj(vec![("invert", json!(true)), ("action", json!("reject"))]);
    if !exact.is_empty() {
        rule["domain"] = json!(exact);
    }
    if !suffix.is_empty() {
        rule["domain_suffix"] = json!(suffix);
    }
    if !cidrs.is_empty() {
        rule["ip_cidr"] = json!(cidrs);
    }
    Ok(rule)
}

/// (sing-box dns section or None, tag of the server used for real lookups). The PC's DNS unless a DNS server is
/// set; through the card's outbound if dns_via_outbound (not Direct / Block). A TUN card with Fake-IP answers
/// apps' A / AAAA queries with fake addresses.
pub fn dns(proxy: &Value, cfg: &Value) -> (Option<Value>, Option<String>) {
    let (d, real, _) = dns_full(proxy, cfg);
    (d, real)
}

/// What DNS rule i of a card blocks (its Block exits and DNS block rules that answer lookups): used to explain
/// sing-box "dns: match[n] => predefined" log lines.
pub fn dns_reasons(proxy: &Value, cfg: &Value) -> Vec<Option<Reason>> {
    dns_full(proxy, cfg).2
}

/// whether a card answers the lookups of the apps or devices behind it (they reach it as plain port 53 traffic)
fn answers_dns(ib: &Value) -> bool {
    matches!(ib["type"].as_str(), Some("tun" | "openvpn" | "wireguard"))
}

/// (dns section, the server for real lookups, what each DNS rule blocks)
fn dns_full(proxy: &Value, cfg: &Value) -> (Option<Value>, Option<String>, Vec<Option<Reason>>) {
    if proxy["dns"].is_object() {
        let (conf, real, reasons) = block_dns(proxy);
        return (Some(conf), Some(real), reasons);
    }
    let spec = dns_server_spec(cfg.get("dns_server").and_then(Value::as_str).unwrap_or("")).unwrap_or_default();
    let ib = &proxy["inbound"];
    let tun = ib["type"] == json!("tun");
    let fakeip = tun && ib.get("tun_fakeip").is_some_and(truthy);
    // (a DNS server card answers with the PC's DNS when nothing else is set)
    if spec.is_empty() && !answers_dns(ib) && ib["type"] != json!("dns") {
        return (None, None, vec![]);
    }
    let mut servers = vec![json!({"type": "local", "tag": LOCAL_DNS})];
    let mut real = LOCAL_DNS.to_string();
    let extra = if spec.is_empty() { vec![] } else { dns_extra_specs(cfg) };
    if !spec.is_empty() {
        let sent = |ob: &Value| !matches!(st(&ob["type"]), "direct" | "block");
        let bare = bare_routes(proxy);
        let via = cfg.get("dns_via_outbound").is_some_and(truthy)
            && (sent(&proxy["outbound"]) || bare.iter().any(|r| sent(&r["outbound"])));
        for (i, sp) in std::iter::once(spec).chain(extra.iter().cloned()).enumerate() {
            let mut d = Value::Object(sp);
            d["tag"] = json!(if i == 0 { DNS_TAG.to_string() } else { format!("{DNS_TAG}{i}") });
            if !is_ip_literal(st(&d["server"])) {
                d["domain_resolver"] = json!(LOCAL_DNS);
            }
            if via {
                d["detour"] = json!(if bare.is_empty() { "out0" } else { DNS_WAY });
            }
            servers.push(d);
        }
        real = DNS_TAG.into();
    }
    let mut conf = json!({"servers": servers, "final": real});
    // a Block exit that answers lookups: first (before Fake-IP and the race), as dns_reasons counts them
    let blocks = if answers_dns(ib) { dns_blocks(proxy) } else { vec![] };
    let reasons: Vec<Option<Reason>> = blocks.iter().map(|(_, r)| Some(r.clone())).collect();
    let mut rules: Vec<Value> = blocks.into_iter().map(|(x, _)| x).collect();
    if fakeip {
        conf["servers"]
            .as_array_mut()
            .unwrap()
            .push(json!({"type": "fakeip", "tag": FAKEIP_TAG, "inet4_range": FAKEIP_V4, "inet6_range": FAKEIP_V6}));
        rules.push(json!({"query_type": ["A", "AAAA"], "server": FAKEIP_TAG}));
    }
    if !extra.is_empty() {
        // every server asked at the same time; the first real answer (an address, or "no such name") wins, and
        // when none gives one the main server is asked again (sing-box 1.14 evaluate / race)
        let tags: Vec<String> =
            (0..=extra.len()).map(|i| if i == 0 { DNS_TAG.to_string() } else { format!("{DNS_TAG}{i}") }).collect();
        for t in &tags {
            rules.push(json!({"action": "evaluate", "server": t, "tag": format!("r_{t}")}));
        }
        for t in &tags {
            for code in ["NOERROR", "NXDOMAIN"] {
                rules.push(json!({"match_response": format!("r_{t}"), "response_rcode": code, "action": "respond", "race": true}));
            }
        }
        rules.push(json!({"action": "route", "server": DNS_TAG}));
    }
    if !rules.is_empty() {
        conf["rules"] = json!(rules);
    }
    (Some(conf), Some(real), reasons)
}

/// the sing-box tag of a DNS block's server k
fn block_server_tag(k: usize) -> String {
    format!("dnsb{k}")
}

/// the outbound tag prefix of the way a DNS block's server k is reached
pub fn dns_detour_prefix(k: usize) -> String {
    format!("d{k}_")
}

/// the way a DNS block's server is reached (None: straight from this PC)
fn dns_detour(s: &Value) -> Option<&Value> {
    let ob = s.get("outbound").filter(|o| o.is_object())?;
    (!matches!(st(&ob["type"]), "direct" | "block")).then_some(ob)
}

/// a DNS block's usable servers: (index, sing-box server)
fn block_servers(d: &Value) -> Vec<(usize, Value)> {
    d["servers"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .filter_map(|(k, s)| {
            let mut v = Value::Object(crate::dns::server_spec(st(&s["address"]))?);
            v["tag"] = json!(block_server_tag(k));
            if v["type"] != json!("local") {
                if !is_ip_literal(st(&v["server"])) {
                    v["domain_resolver"] = json!(LOCAL_DNS);
                }
                if dns_detour(s).is_some() {
                    v["detour"] = json!(format!("{}0", dns_detour_prefix(k)));
                }
            }
            Some((k, v))
        })
        .collect()
}

/// a record's (or a name list's) condition: "*.x" takes the names under x
fn name_cond(name: &str) -> Value {
    match name.strip_prefix("*.") {
        Some(s) => json!({"domain_suffix": [s]}),
        None => json!({"domain": [name]}),
    }
}

/// A DNS block's records as DNS rules (answers for their names: "*." in an answer is the name asked). A name with
/// addresses of one kind only answers the other kind empty, as a hosts file does.
fn record_rules(d: &Value) -> Vec<Value> {
    let mut names: Vec<String> = vec![];
    let mut by: std::collections::HashMap<(String, String), Vec<String>> = std::collections::HashMap::new();
    for r in d["records"].as_array().into_iter().flatten().filter(|r| crate::dns::record_error(r).is_none()) {
        let (name, t) = (st(&r["name"]).to_string(), st(&r["type"]).to_string());
        if !names.contains(&name) {
            names.push(name.clone());
        }
        let value = st(&r["value"]);
        let answer = match t.as_str() {
            "CNAME" => format!("*. IN CNAME {}.", value.trim_end_matches('.')),
            "TXT" => format!("*. IN TXT \"{value}\""),
            _ => format!("*. IN {t} {value}"),
        };
        by.entry((name, t)).or_default().push(answer);
    }
    let mut out = vec![];
    let predefined = |cond: Value, answers: Vec<String>| {
        with(cond, &[("action", json!("predefined")), ("rcode", json!("NOERROR")), ("answer", json!(answers))])
    };
    for name in names {
        let has = |t: &str| by.contains_key(&(name.clone(), t.to_string()));
        if let Some(a) = by.get(&(name.clone(), "CNAME".into())) {
            out.push(predefined(name_cond(&name), a.clone()));
            continue;
        }
        for t in ["A", "AAAA", "TXT"] {
            let typed = with(name_cond(&name), &[("query_type", json!([t]))]);
            match by.get(&(name.clone(), t.to_string())) {
                Some(a) => out.push(predefined(typed, a.clone())),
                None if t != "TXT" && (has("A") || has("AAAA")) => out.push(predefined(typed, vec![])),
                None => {}
            }
        }
    }
    out
}

/// a DNS block rule's condition (None: it has none)
fn dns_rule_cond(r: &Value) -> Option<Value> {
    r["match"].as_object().filter(|m| !m.is_empty())?;
    match_fields(&r["match"]).ok()
}

/// The names a card with a DNS block resolves through its rules before connecting, whatever the exit: its
/// records and the names its rules answer at once (so a tunnel connects to the record's address, and a blocked
/// name fails). None: there are none.
fn dns_names_resolved(d: &Value) -> Option<Value> {
    let mut conds: Vec<Value> = vec![];
    for r in d["records"].as_array().into_iter().flatten().filter(|r| crate::dns::record_error(r).is_none()) {
        let c = name_cond(st(&r["name"]));
        if !conds.contains(&c) {
            conds.push(c);
        }
    }
    for r in d["rules"].as_array().into_iter().flatten().filter(|r| r["action"] != json!("server")) {
        conds.extend(dns_rule_cond(r));
    }
    match conds.len() {
        0 => None,
        1 => conds.pop(),
        _ => Some(json!({"type": "logical", "mode": "or", "rules": conds})),
    }
}

/// The dns section of a card with a DNS block: the PC's DNS (for servers' own names), the block's servers (each
/// through its outbound if one is chosen), its records, the card's Block exits that answer lookups (a TUN card),
/// the block's rules, Fake-IP (a TUN card set to it) and the race of all servers (if set). Returns it with the
/// server real lookups end at and what each rule blocks.
fn block_dns(proxy: &Value) -> (Value, String, Vec<Option<Reason>>) {
    let d = &proxy["dns"];
    let ib = &proxy["inbound"];
    let tun = ib["type"] == json!("tun");
    let fakeip = tun && ib.get("tun_fakeip").is_some_and(truthy);
    let usable = block_servers(d);
    let ids: Vec<&str> = d["servers"].as_array().into_iter().flatten().map(|s| st(&s["id"])).collect();
    let tag_of = |id: &str| {
        let k = ids.iter().position(|x| *x == id)?;
        usable.iter().any(|(u, _)| *u == k).then(|| block_server_tag(k))
    };
    let real = d["final"]
        .as_str()
        .and_then(tag_of)
        .or_else(|| usable.first().map(|(k, _)| block_server_tag(*k)))
        .unwrap_or_else(|| LOCAL_DNS.to_string());
    let mut servers = vec![json!({"type": "local", "tag": LOCAL_DNS})];
    servers.extend(usable.iter().map(|(_, v)| v.clone()));
    let mut rules: Vec<(Value, Option<Reason>)> = record_rules(d).into_iter().map(|x| (x, None)).collect();
    if answers_dns(ib) {
        rules.extend(dns_blocks(proxy).into_iter().map(|(x, r)| (x, Some(r))));
    }
    for r in d["rules"].as_array().into_iter().flatten() {
        let Some(cond) = dns_rule_cond(r) else { continue };
        match st(&r["action"]) {
            "server" => {
                if let Some(tag) = r["server"].as_str().and_then(tag_of) {
                    rules.push((with(cond, &[("action", json!("route")), ("server", json!(tag))]), None));
                }
            }
            m => {
                let why = Reason::DnsRule(st(&r["name"]).into());
                rules.extend(dns_answers(cond, m).into_iter().map(|x| (x, Some(why.clone()))));
            }
        }
    }
    if fakeip {
        servers.push(json!({"type": "fakeip", "tag": FAKEIP_TAG, "inet4_range": FAKEIP_V4, "inet6_range": FAKEIP_V6}));
        rules.push((json!({"query_type": ["A", "AAAA"], "server": FAKEIP_TAG}), None));
    }
    if d["race"] == json!(true) && usable.len() > 1 {
        // every server asked at the same time; the first real answer wins, else the default server is asked again
        let tags: Vec<String> = usable.iter().map(|(k, _)| block_server_tag(*k)).collect();
        for t in &tags {
            rules.push((json!({"action": "evaluate", "server": t, "tag": format!("r_{t}")}), None));
        }
        for t in &tags {
            for code in ["NOERROR", "NXDOMAIN"] {
                rules.push((
                    json!({"match_response": format!("r_{t}"), "response_rcode": code, "action": "respond", "race": true}),
                    None,
                ));
            }
        }
        rules.push((json!({"action": "route", "server": real}), None));
    }
    let mut conf = json!({"servers": servers, "final": real});
    if !rules.is_empty() {
        conf["rules"] = json!(rules.iter().map(|(x, _)| x.clone()).collect::<Vec<_>>());
    }
    if let Some(s) = d["strategy"].as_str().filter(|s| !s.is_empty()) {
        conf["strategy"] = json!(s);
    }
    (conf, real, rules.into_iter().map(|(_, r)| r).collect())
}

/// the extra DNS servers of the card's settings (they race the main one), as sing-box server fields
pub fn dns_extra_specs(cfg: &Value) -> Vec<Map<String, Value>> {
    crate::config::clean_dns_extra(cfg.get("dns_extra").unwrap_or(&Value::Null))
        .iter()
        .filter_map(|x| dns_server_spec(x))
        .filter(|d| !d.is_empty())
        .collect()
}

/// Where a card's rules send to: an outbound block and the prefix of its outbound tags, one chain per block shared
/// by its rules (and one more when a switch alone leads there too: the way it draws is another).
#[derive(Clone, Debug, PartialEq)]
pub struct ExitTag {
    pub block: String,
    /// a rule sends there (false: only switches, the card's default way)
    pub ruled: bool,
    pub prefix: String,
}

/// the exits of a card's rules, in order (without the ones that share the default exit's chain)
pub fn route_exit_tags(proxy: &Value) -> Vec<ExitTag> {
    let mut tags: Vec<ExitTag> = vec![];
    for r in proxy.get("routes").and_then(Value::as_array).into_iter().flatten() {
        let (block, ruled) = (st(&r["block"]).to_string(), !is_bare(r));
        if r["outbound"]["type"] == json!("block")
            || tags.iter().any(|t| t.block == block && t.ruled == ruled)
            || (!ruled && proxy["exit"] == json!(block))
        {
            continue;
        }
        tags.push(ExitTag { block, ruled, prefix: format!("r{}_", tags.len()) });
    }
    tags
}

/// the outbound tag rule `r` of a card sends to
fn exit_tag(tags: &[ExitTag], r: &Value) -> String {
    let own = tags.iter().find(|t| t.block == st(&r["block"]) && t.ruled != is_bare(r));
    own.map_or_else(|| "out0".into(), |t| format!("{}0", t.prefix))
}

// --- switches (`graph::compile`'s "live"): both their sides are in the config, and a rule-set file each says which
// one holds. sing-box reads the file again when it changes, so that turning one restarts nothing

/// the outbound a card's DNS servers are asked through when its default way depends on a switch
const DNS_WAY: &str = "dnsway";

/// a rule with no condition but switches: the card's default way while they stand so
fn is_bare(r: &Value) -> bool {
    r["bare"] == json!(true)
}

fn bare_routes(proxy: &Value) -> Vec<&Value> {
    proxy.get("routes").and_then(Value::as_array).into_iter().flatten().filter(|r| is_bare(r)).collect()
}

/// a rule's conditions that are switches
fn switch_conds(r: &Value) -> Vec<Value> {
    r["match"].as_array().into_iter().flatten().filter(|m| m.get("switch").is_some()).cloned().collect()
}

/// a card's switches: (tag, whether it is on)
pub fn switches(proxy: &Value) -> Vec<(String, bool)> {
    let all = proxy.get("switches").and_then(Value::as_array).into_iter().flatten();
    all.map(|s| (st(&s["tag"]).to_string(), s["on"] == json!(true))).collect()
}

/// whether the switches of rule `r` stand as it wants them
pub fn switches_hold(proxy: &Value, r: &Value) -> bool {
    let now = switches(proxy);
    switch_conds(r).iter().all(|c| now.iter().any(|(t, on)| *t == st(&c["switch"]) && json!(on) == c["on"]))
}

/// the card's default way as its switches stand: (the outbound's tag, its settings, its block)
pub fn default_way(proxy: &Value) -> (String, &Value, Option<String>) {
    match bare_routes(proxy).into_iter().find(|r| switches_hold(proxy, r)) {
        Some(r) => (exit_tag(&route_exit_tags(proxy), r), &r["outbound"], r["block"].as_str().map(String::from)),
        None => ("out0".into(), &proxy["outbound"], proxy["exit"].as_str().map(String::from)),
    }
}

/// a switch's rule-set: it takes everything (on) or nothing
pub fn switch_ruleset(on: bool) -> Value {
    // (a rule-set needs a rule, and the rule an item: a name nothing has)
    json!({"version": 3, "rules": [{"domain": ["switch.invalid"], "invert": on}]})
}

/// the file of a switch's rule-set, next to the bans'
pub fn switch_path(bans_path: &str, card: &str, tag: &str) -> std::path::PathBuf {
    std::path::Path::new(bans_path).with_file_name(format!("{card}-{tag}.json"))
}

/// outbound block id a connection whose route picked outbound `tag` (the last of sing-box's chains) belongs to
pub fn exit_of_tag(proxy: &Value, tag: &str) -> Option<String> {
    way_of_tag(proxy, tag).map(|w| w.0)
}

/// The way a connection whose route picked outbound `tag` went: (outbound block id, whether a router rule sent it
/// there). Several ways can end at one block (a rule and the default both leading to it); the canvas draws each
/// on its own links.
pub fn way_of_tag(proxy: &Value, tag: &str) -> Option<(String, bool)> {
    if let Some(t) = route_exit_tags(proxy).into_iter().find(|t| tag.starts_with(&t.prefix)) {
        return Some((t.block, t.ruled));
    }
    if tag.starts_with("out") {
        proxy.get("exit").and_then(Value::as_str).map(|e| (e.to_string(), false))
    } else {
        None
    }
}

/// A Direct exit's IP version as a `resolve` strategy: the addresses its connections try (looked up again when
/// already resolved, so an earlier lookup for IP rules does not decide it). Automatic = IPv4 first, and IPv6 first
/// for the names ProxyDock measured faster over IPv6 ([`AutoExit`]).
pub fn ip_strategy(ob: &Value) -> Option<&'static str> {
    if ob["type"] != json!("direct") {
        return None;
    }
    Some(match ob["ip_version"].as_str() {
        Some("ipv4") => "ipv4_only",
        Some("ipv6") => "ipv6_only",
        Some("prefer_ipv6") => "prefer_ipv6",
        _ => "prefer_ipv4",
    })
}

/// a Direct exit with the automatic IP version
fn ip_auto(ob: &Value) -> bool {
    ob["type"] == json!("direct")
        && !ob["ip_version"].as_str().is_some_and(|v| crate::config::IP_VERSIONS[1..].contains(&v))
}

/// A Direct exit whose IP version is chosen by measuring ([`crate::ipver`]): the names faster over IPv6 are in a
/// local rule-set the engine rewrites while it runs (sing-box reloads it), looked up IPv6 first.
#[derive(Clone, Debug, PartialEq)]
pub struct AutoExit {
    /// the outbound its route rule (or the default) sends to: "out0", "r<i>_0"
    pub tag: String,
    /// the outbound sing-box names in its log for it ("bypass:<name>" for a Direct line VM)
    pub leaf: String,
    /// where it leaves (network interface, source address): the measurements are kept per way out
    pub way: String,
    /// its rule-set tag and the probe account that reaches it
    pub set_tag: String,
    pub user: String,
}

/// the Direct exits with the automatic IP version, the default exit first, each once
pub fn auto_ip_exits(proxy: &Value) -> Vec<AutoExit> {
    let mut exits: Vec<(String, &Value)> = vec![];
    if ip_auto(&proxy["outbound"]) {
        exits.push(("out0".into(), &proxy["outbound"]));
    }
    let tags = route_exit_tags(proxy);
    for r in proxy.get("routes").and_then(Value::as_array).into_iter().flatten() {
        let tag = exit_tag(&tags, r);
        if ip_auto(&r["outbound"]) && !exits.iter().any(|(t, _)| *t == tag) {
            exits.push((tag, &r["outbound"]));
        }
    }
    exits
        .into_iter()
        .enumerate()
        .map(|(i, (tag, ob))| {
            let iface = st(&ob["interface"]);
            let leaf = crate::bypass::instance_of(iface).map_or_else(|| tag.clone(), |n| crate::bypass::tag_for(&n));
            AutoExit {
                tag,
                leaf,
                way: format!("{iface}|{}", st(&ob["bind"])),
                set_tag: format!("{IP6_PREFIX}{i}"),
                user: format!("p{i}"),
            }
        })
        .collect()
}

/// the rule-set tags of the names an automatic exit looks up IPv6 first; the probe inbound
pub const IP6_PREFIX: &str = "ip6_";
pub const PROBE_TAG: &str = "ipprobe";

/// The rules that look a name up for a Direct exit: its IP version; automatic with the rule-sets on, IPv4 first
/// then (a later resolve wins) IPv6 first for the names in its rule-set. `cond` = the route rule's conditions ({}:
/// all), `base` = the resolve action (its server).
fn ip_rules(cond: &Value, ob: &Value, base: &Value, exits: Option<&[AutoExit]>, tag: &str) -> Vec<Value> {
    let Some(s) = ip_strategy(ob) else { return vec![] };
    let mut v4 = cond.clone();
    for (k, x) in base.as_object().into_iter().flatten() {
        v4[k] = x.clone();
    }
    v4["strategy"] = json!(s);
    let mut out = vec![v4.clone()];
    if let Some(e) = exits.filter(|_| ip_auto(ob)).and_then(|e| e.iter().find(|e| e.tag == tag)) {
        let set = json!({"rule_set": [e.set_tag]});
        let mut v6 = if cond.as_object().is_some_and(|m| m.is_empty()) {
            set
        } else {
            json!({"type": "logical", "mode": "and", "rules": [cond, set]})
        };
        for (k, x) in base.as_object().into_iter().flatten() {
            v6[k] = x.clone();
        }
        v6["strategy"] = json!("prefer_ipv6");
        out.push(v6);
    }
    out
}

/// (route section, reasons): reasons[i] says what rule i blocks.
pub fn route(
    proxy: &Value,
    cfg: &Value,
    bans_path: &str,
    rulesets: &[(String, String)],
    route_tags: &[ExitTag],
    exclude_paths: &[String],
    ip_sets: bool,
) -> R<(Value, Vec<Option<Reason>>)> {
    let ib = &proxy["inbound"];
    let auto_exits = auto_ip_exits(proxy);
    let auto_exits = ip_sets.then_some(auto_exits.as_slice());
    let ob = &proxy["outbound"];
    let mut rules: Vec<Value> = vec![];
    let mut reasons: Vec<Option<Reason>> = vec![];
    let (_, resolver) = dns(proxy, cfg);
    let tun = ib["type"] == json!("tun");
    let fakeip = tun && ib.get("tun_fakeip").is_some_and(truthy);
    // several DNS servers: lookups go through the DNS rules, where they race (not with Fake-IP: its rule would
    // answer with a fake address)
    let race = resolver.as_deref() == Some(DNS_TAG) && !dns_extra_specs(cfg).is_empty() && !fakeip;
    // a DNS block: lookups go through its rules too (its records, its blocked names); a server named in `resolve`
    // would be asked directly
    let dns_block = proxy["dns"].is_object();
    let race = race || dns_block;
    let resolve = match &resolver {
        Some(r) if !race => json!({"action": "resolve", "server": r}),
        _ => json!({"action": "resolve"}),
    };
    let mut add = |rule: Value, reason: Option<Reason>| {
        rules.push(rule);
        reasons.push(reason);
    };
    if matches!(ib["type"].as_str(), Some("openvpn" | "wireguard")) {
        // the devices' DNS (any server they ask): answered here, so names work whatever DNS this PC may reach
        add(json!({"port": 53, "action": "hijack-dns"}), None);
        if ib["type"] == json!("openvpn") && !crate::ovpn::ipv6(ib) {
            // IPv6 comes into the tunnel only so that it does not leave the device beside the VPN. Refused at once
            // (before the sniffing accepts it), and names are answered with IPv4 addresses (see `build`): the way out
            // may have no IPv6, and a device whose connection was accepted does not try IPv4 instead
            add(json!({"ip_version": 6, "action": "reject"}), None);
        }
    }
    if tun || ib.get("sniff").is_some_and(truthy) {
        // apps connect by IP: sniff for the domain so domain rules work
        add(json!({"action": "sniff"}), None);
    }
    if tun {
        // answer DNS here
        add(json!({"protocol": "dns", "action": "hijack-dns"}), None);
        if !exclude_paths.is_empty() {
            add(json!({"process_path": exclude_paths, "action": "route", "outbound": TUN_DIRECT}), None);
        }
    }
    add(json!({"action": "route-options", "udp_timeout": format!("{}s", py_str(get(cfg, "timeout")?))}), None);
    add(json!({"rule_set": BANS_TAG, "action": "reject"}), Some(Reason::Banned));
    if ib["type"] == json!("dns") {
        // a DNS server card: every query is answered by the DNS section
        add(json!({"action": "hijack-dns"}), None);
    }
    if !tun && !matches!(ib["type"].as_str(), Some("wireguard" | "dns")) {
        // never connect to this proxy's own port (would loop forever)
        let host = st(&ib["host"]);
        let mut cidrs = vec![json!("127.0.0.0/8"), json!("::1/128")];
        if is_ip_literal(host) && !host.contains(':') && host != "0.0.0.0" {
            cidrs.push(json!(format!("{host}/32")));
        }
        add(
            json!({"domain": ["localhost"], "ip_cidr": cidrs, "port": [ib["port"]], "action": "reject"}),
            Some(Reason::SelfPort),
        );
    }
    let doms = strs(cfg.get("allowed_domains"));
    if !doms.iter().any(|d| d == "*") {
        add(allow_rule(&doms)?, Some(Reason::Allow));
    }
    if cfg.get("block_private").is_some_and(truthy) {
        // Direct resolves here, so check the resolved address too
        let bare = bare_routes(proxy);
        for r in bare.iter().filter(|r| r["outbound"]["type"] == json!("direct")) {
            add(with(route_rule(&switch_conds(r))?, &under(&resolve)), None);
        }
        if ob["type"] == json!("direct") {
            let other: Vec<Value> = bare.iter().map(|r| route_rule(&switch_conds(r))).collect::<R<_>>()?;
            let cond = match other.is_empty() {
                true => json!({}),
                false => json!({"type": "logical", "mode": "or", "rules": other, "invert": true}),
            };
            add(with(cond, &under(&resolve)), None);
        }
        add(json!({"domain_suffix": ["localhost"], "action": "reject"}), Some(Reason::Private));
        add(json!({"ip_is_private": true, "action": "reject"}), Some(Reason::Private));
        let extra: Vec<&str> = EXTRA_INTERNAL.iter().copied().filter(|x| !(fakeip && *x == FAKEIP_V4)).collect();
        add(json!({"ip_cidr": extra, "action": "reject"}), Some(Reason::Private));
    }
    if let Some(c) = dns_block.then(|| dns_names_resolved(&proxy["dns"])).flatten() {
        // a DNS block's records and blocked names: looked up here whatever the exit
        add(with(c, &[("action", json!("resolve"))]), None);
    }
    let routes: Vec<Value> = proxy.get("routes").and_then(Value::as_array).cloned().unwrap_or_default();
    let needs_ip =
        |r: &Value| r["match"].as_array().into_iter().flatten().any(|m| IP_KEYS.iter().any(|k| m.get(*k).is_some()));
    // the switches the lookup was made under so far (a rule behind a switch that is off must not cause one)
    let mut looked_up: Vec<Vec<Value>> = vec![];
    for r in &routes {
        let under_switches = switch_conds(r);
        if needs_ip(r) && !looked_up.iter().any(|l| l.iter().all(|c| under_switches.contains(c))) {
            // IP / GeoIP conditions need the destination address (a tunnel then connects to the IP, not the domain).
            // Only from the first of them on: a rule before it takes its names without a lookup, also those that
            // have no address here
            let cond = if under_switches.is_empty() { json!({}) } else { route_rule(&under_switches)? };
            add(with(cond, &under(&resolve)), None);
            looked_up.push(under_switches);
        }
        let mut rule = route_rule(r["match"].as_array().map(Vec::as_slice).unwrap_or(&[]))?;
        if r["outbound"]["type"] == json!("block") {
            for x in block_rules(rule, &r["outbound"]) {
                add(x, Some(Reason::Rule(st(&r["name"]).into())));
            }
        } else {
            let tag = exit_tag(route_tags, r);
            // a Direct exit looks the name up first: its IP version (and with a DNS block, its rules)
            let mut base = json!({"action": "resolve"});
            if !dns_block && let Some(srv) = resolve.get("server") {
                base["server"] = srv.clone();
            }
            for x in ip_rules(&rule, &r["outbound"], &base, auto_exits, &tag) {
                add(x, None);
            }
            rule["action"] = json!("route");
            rule["outbound"] = json!(tag);
            add(rule, None);
        }
    }
    if ob["type"] == json!("block") {
        // the router's default is Block: refuse everything else
        for x in block_rules(json!({}), ob) {
            add(x, Some(Reason::Rule("default".into())));
        }
    }
    // the Direct default exit: the name looked up with its IP version (and through the race when there is one, as
    // it would ask the main server only)
    for x in ip_rules(&json!({}), ob, &resolve, auto_exits, "out0") {
        add(x, None);
    }
    let mut sets = vec![json!({"type": "local", "tag": BANS_TAG, "format": "source", "path": bans_path})];
    sets.extend(switches(proxy).iter().map(|(tag, _)| {
        let path = switch_path(bans_path, st(&proxy["id"]), tag);
        json!({"type": "local", "tag": tag, "format": "source", "path": path.display().to_string()})
    }));
    let mut sorted = rulesets.to_vec();
    sorted.sort();
    // (a rule list converted from text is a source file)
    sets.extend(sorted.iter().map(|(t, p)| {
        let format = if p.ends_with(".json") { "source" } else { "binary" };
        json!({"type": "local", "tag": t, "format": format, "path": p})
    }));
    let mut r = json!({"rule_set": sets, "rules": rules, "final": "out0"});
    if tun {
        r["auto_detect_interface"] = json!(true);
    }
    if let Some(res) = resolver {
        r["default_domain_resolver"] = json!(res);
    }
    Ok((r, reasons))
}

/// the Clash modes of ProxyDock's on / off switch
pub const APP_ON: &str = "on";
pub const APP_OFF: &str = "kill";

/// Inputs of a card's sing-box config that come from outside the graph.
pub struct BuildEnv<'a> {
    pub bans_path: &'a str,
    pub api_port: u16,
    pub api_secret: &'a str,
    pub cert: Option<(&'a str, &'a str)>,
    /// rule-set tag -> local file
    pub rulesets: &'a [(String, String)],
    /// ProxyDock's own engines: a TUN card routes them around itself
    pub exclude_paths: &'a [String],
    /// ProxyDock's own on / off switch (None: no such rules, as the Python app's configs): Some(on) adds a first
    /// rule that refuses everything in Clash mode "kill" and a marker rule for mode "on"; the engine switches the
    /// mode at run time, without a restart
    pub app_switch: Option<bool>,
    /// VPN bypass instance -> where its VM is reached (the card started them)
    pub bypass: &'a [(String, crate::bypass::hub::Endpoint)],
    /// the automatic IP version's measuring ([`crate::ipver`]): its probe port and password, and the folder of the
    /// rule-sets (None: automatic exits are IPv4 first, no probe)
    pub ip_auto: Option<IpAutoEnv<'a>>,
}

#[derive(Clone, Copy)]
pub struct IpAutoEnv<'a> {
    pub probe_port: u16,
    pub secret: &'a str,
    pub dir: &'a str,
}

/// the rule-set file of an automatic exit (`dir`/<card>-<set tag>.json)
pub fn ip6_set_path(dir: &str, card: &str, set_tag: &str) -> String {
    std::path::Path::new(dir).join(format!("{card}-{set_tag}.json")).display().to_string()
}

/// Full sing-box config of a card. cfg = the card's effective proxy settings (config resolve). Returns the config
/// and what each route rule blocks.
pub fn build(proxy: &Value, cfg: &Value, env: &BuildEnv) -> R<(Value, Vec<Option<Reason>>)> {
    let mut obs = outbounds(&proxy["outbound"], "out")?;
    if obs.is_empty() {
        obs.push(json!({"type": "direct", "tag": "out0"})); // (Block default: never used)
    }
    let route_tags = route_exit_tags(proxy);
    for r in proxy.get("routes").and_then(Value::as_array).into_iter().flatten() {
        if r["outbound"]["type"] == json!("block") {
            continue;
        }
        let own = route_tags.iter().find(|t| t.block == st(&r["block"]) && t.ruled != is_bare(r));
        if let Some(t) = own
            && !obs.iter().any(|o| st(&o["tag"]).starts_with(t.prefix.as_str()))
        {
            obs.extend(outbounds(&r["outbound"], &t.prefix)?);
        }
    }
    let dns_conf = dns(proxy, cfg).0;
    if dns_conf.as_ref().is_some_and(|d| d.to_string().contains(&format!("\"{DNS_WAY}\""))) {
        // (from this PC while the default way is Direct or Block, as without a switch)
        let sent = |ob: &Value| !matches!(st(&ob["type"]), "direct" | "block");
        let mut ways = vec![format!("{DNS_WAY}_here")];
        ways.extend(sent(&proxy["outbound"]).then(|| "out0".to_string()));
        for r in bare_routes(proxy).into_iter().filter(|r| sent(&r["outbound"])) {
            let tag = exit_tag(&route_tags, r);
            if !ways.contains(&tag) {
                ways.push(tag);
            }
        }
        let (tag, ob, _) = default_way(proxy);
        let now = if sent(ob) { tag } else { ways[0].clone() };
        obs.push(json!({"type": "direct", "tag": ways[0]}));
        obs.push(json!({"type": "selector", "tag": DNS_WAY, "outbounds": ways, "default": now,
            "interrupt_exist_connections": true}));
    }
    // the outbound blocks a DNS block's servers are asked through
    for (k, s) in proxy["dns"]["servers"].as_array().into_iter().flatten().enumerate() {
        if let Some(ob) = dns_detour(s)
            && crate::dns::server_spec(st(&s["address"])).is_some_and(|x| x["type"] != json!("local"))
        {
            obs.extend(outbounds(ob, &dns_detour_prefix(k))?);
        }
    }
    for name in crate::bypass::instances_in(proxy) {
        let ep = env.bypass.iter().find(|(n, _)| *n == name).map(|(_, e)| e);
        let ep = ep.ok_or_else(|| {
            BuildError::Unsupported(tr("Direct line '{name}' is not running").replace("{name}", &name))
        })?;
        obs.push(json!({
            "type": "socks", "tag": crate::bypass::tag_for(&name), "server": "127.0.0.1", "server_port": ep.port,
            "username": ep.user, "password": ep.pass, "udp_over_tcp": {"enabled": true, "version": 2},
        }));
    }
    let tun = proxy["inbound"]["type"] == json!("tun");
    if tun {
        obs.push(json!({"type": "direct", "tag": TUN_DIRECT}));
    }
    let auto_exits = auto_ip_exits(proxy);
    let ip_auto = env.ip_auto.filter(|_| !auto_exits.is_empty());
    let (mut r, mut reasons) =
        route(proxy, cfg, env.bans_path, env.rulesets, &route_tags, env.exclude_paths, ip_auto.is_some())?;
    // a Block exit that answers in its own way: the outbound its rule sends TCP to
    if r["rules"].as_array().into_iter().flatten().any(|x| x["outbound"] == json!(SINK_TAG)) {
        obs.push(json!({"type": "direct", "tag": SINK_TAG}));
    }
    if env.app_switch.is_some()
        && let Some(rules) = r["rules"].as_array_mut()
    {
        // (sing-box only takes the modes its rules name: "on" needs a rule of its own, which changes nothing)
        let timeout = format!("{}s", py_str(get(cfg, "timeout")?));
        rules.insert(0, json!({"clash_mode": APP_ON, "action": "route-options", "udp_timeout": timeout}));
        rules.insert(0, json!({"clash_mode": APP_OFF, "action": "reject"}));
        reasons.insert(0, None);
        reasons.insert(0, Some(Reason::Off));
    }
    if let Some(ia) = ip_auto {
        // the measuring probe: each account goes out its exit, nothing else (first, before every other rule)
        let rules = r["rules"].as_array_mut().unwrap();
        rules.insert(0, json!({"inbound": [PROBE_TAG], "action": "reject"}));
        reasons.insert(0, None);
        for e in auto_exits.iter().rev() {
            rules.insert(
                0,
                json!({"inbound": [PROBE_TAG], "auth_user": [e.user], "action": "route", "outbound": e.tag}),
            );
            reasons.insert(0, None);
        }
        let id = st(&proxy["id"]);
        let sets = r["rule_set"].as_array_mut().unwrap();
        for e in &auto_exits {
            sets.push(json!({"type": "local", "tag": e.set_tag, "format": "source",
                "path": ip6_set_path(ia.dir, id, &e.set_tag)}));
        }
    }
    let mut endpoints: Vec<Value> = obs.iter().filter(|o| o["type"] == json!("wireguard")).cloned().collect();
    let ib_conf = inbound(&proxy["inbound"], env.cert)?;
    let ib_is_endpoint = matches!(ib_conf["type"].as_str(), Some("wireguard" | "openvpn-server"));
    if ib_is_endpoint {
        endpoints.insert(0, ib_conf.clone());
    }
    let mut plain: Vec<Value> = obs.into_iter().filter(|o| o["type"] != json!("wireguard")).collect();
    if plain.is_empty() {
        plain.push(json!({"type": "direct", "tag": "direct"}));
    }
    let mut inbounds = if ib_is_endpoint { vec![] } else { vec![ib_conf] };
    if let Some(ia) = ip_auto {
        let users: Vec<Value> = auto_exits.iter().map(|e| json!({"username": e.user, "password": ia.secret})).collect();
        inbounds.push(json!({"type": "socks", "tag": PROBE_TAG, "listen": "127.0.0.1", "listen_port": ia.probe_port,
            "users": users}));
    }
    let mut conf = obj(vec![
        ("log", json!({"level": "debug", "timestamp": false})),
        ("inbounds", Value::Array(inbounds)),
        ("outbounds", Value::Array(plain)),
        ("route", r),
        (
            "experimental",
            json!({"clash_api": {"external_controller": format!("127.0.0.1:{}", env.api_port), "secret": env.api_secret}}),
        ),
    ]);
    if let Some(on) = env.app_switch {
        conf["experimental"]["clash_api"]["default_mode"] = json!(if on { APP_ON } else { APP_OFF });
    }
    if !endpoints.is_empty() {
        conf["endpoints"] = Value::Array(endpoints);
    }
    if let Some(mut d) = dns_conf {
        let ib = &proxy["inbound"];
        let ipv4_only = match st(&ib["type"]) {
            "openvpn" => !crate::ovpn::ipv6(ib), // (`route` refuses its devices' IPv6)
            // an IPv4 tunnel: a device would reach an IPv6 address beside it, not through it
            "wireguard" => !crate::wg::tunnel_ip(ib).is_some_and(|ip| ip.is_ipv6()),
            _ => false,
        };
        if ipv4_only {
            d["strategy"] = json!("ipv4_only");
        }
        conf["dns"] = d;
    }
    Ok((conf, reasons))
}

#[cfg(test)]
mod shadowtls_and_hysteria1_tests {
    use super::*;

    #[test]
    fn a_sealed_key_goes_inline() {
        let ib = json!({"type": "https", "host": "127.0.0.1", "port": 1, "auth_enabled": false});
        let by_path = inbound(&ib, Some(("c.crt", "c.key"))).unwrap();
        assert_eq!(by_path["tls"]["key_path"], json!("c.key"));
        let pem = "-----BEGIN PRIVATE KEY-----\nabc\n-----END PRIVATE KEY-----\n";
        let inline = inbound(&ib, Some(("c.crt", pem))).unwrap();
        assert!(inline["tls"].get("key_path").is_none());
        assert_eq!(inline["tls"]["key"], json!(["-----BEGIN PRIVATE KEY-----", "abc", "-----END PRIVATE KEY-----"]));
    }

    #[test]
    fn shadowsocks_over_shadowtls_and_hysteria1() {
        let ss = json!({"type": "shadowsocks", "host": "198.51.100.2", "port": 443, "ss_method": "aes-128-gcm",
            "ss_password": "p", "ss_plugin": "shadow-tls", "ss_plugin_opts": "host=www.example.com;password=sp;version=3",
            "fingerprint": "firefox", "via": null, "interface": "eth9"});
        let out = outbounds(&ss, "out").unwrap();
        assert_eq!(out.len(), 2);
        assert_eq!(out[0]["tag"], "out0");
        assert_eq!(out[0]["detour"], "out0_stls");
        assert!(out[0].get("plugin").is_none() && out[0].get("bind_interface").is_none());
        assert_eq!(out[1]["type"], "shadowtls");
        assert_eq!((out[1]["server"].as_str(), out[1]["server_port"].as_i64()), (Some("198.51.100.2"), Some(443)));
        assert_eq!(out[1]["password"], "sp");
        assert_eq!(out[1]["tls"]["server_name"], "www.example.com");
        assert_eq!(out[1]["tls"]["utls"]["fingerprint"], "firefox");
        // the hop that dials out takes the network interface
        assert_eq!(out[1]["bind_interface"], "eth9");

        let hy = json!({"type": "hysteria", "host": "h.example", "port": 443, "hy2_password": "a",
            "hy2_obfs_password": "o", "hy2_up_mbps": 20, "hy2_down_mbps": 80, "sni": "", "tls_verify": false, "alpn": ""});
        let d = outbound(&hy, "h").unwrap();
        assert_eq!((d["auth_str"].as_str(), d["obfs"].as_str()), (Some("a"), Some("o")));
        assert_eq!((d["up_mbps"].as_i64(), d["down_mbps"].as_i64()), (Some(20), Some(80)));
        assert_eq!(d["tls"]["alpn"], json!(["hysteria"]));
        assert_eq!(d["tls"]["server_name"], "h.example");
        assert!(d["tls"].get("utls").is_none());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_without_its_secret_does_not_start() {
        for (t, field) in [
            ("vless", "srv_uuid"),
            ("vmess", "srv_uuid"),
            ("tuic", "srv_uuid"),
            ("tuic", "srv_password"),
            ("trojan", "srv_password"),
            ("anytls", "srv_password"),
            ("hysteria2", "hy2_password"),
            ("socks5", "password"),
            ("http", "password"),
            ("https", "password"),
            ("mixed", "password"),
        ] {
            let mut ib = json!({"type": t, "host": "0.0.0.0", "port": 8443, "srv_security": "tls",
                "srv_uuid": "0b5b8d9e-1234-4567-89ab-0123456789ab", "srv_password": "pw",
                "hy2_password": "hy2 password", "auth_enabled": true, "username": "u", "password": "pw"});
            assert!(inbound(&ib, Some(("c", "k"))).is_ok(), "{t}");
            ib[field] = json!("");
            assert!(matches!(inbound(&ib, Some(("c", "k"))), Err(BuildError::Unsupported(_))), "{t} without {field}");
        }
    }

    #[test]
    fn programs_match_case_blind() {
        // sing-box compares process_name case-sensitively: the names go as patterns on the path instead
        let d = match_fields(&json!({"process_name": ["Chrome.exe", "notepad++.exe"]})).unwrap();
        assert!(d.get("process_name").is_none());
        assert_eq!(
            d["process_path_regex"],
            json!([r"(?i)(?:^|[\\/])Chrome\.exe$", r"(?i)(?:^|[\\/])notepad\+\+\.exe$"])
        );
        let re = |n: &str| regex_lite::Regex::new(&program_regex(n)).unwrap();
        let chrome = re("Chrome.exe");
        assert!(chrome.is_match(r"C:\Program Files\Google\Chrome\Application\chrome.exe"));
        assert!(chrome.is_match("/opt/google/CHROME.EXE"));
        assert!(chrome.is_match("chrome.exe"));
        assert!(!chrome.is_match(r"C:\x\mychrome.exe"));
        assert!(!chrome.is_match(r"C:\x\chromeXexe"));
        assert!(!chrome.is_match(r"C:\x\chrome.exe.bak"));
        assert!(re("notepad++.exe").is_match(r"C:\Program Files\Notepad++\notepad++.exe"));
    }

    #[test]
    fn multiplex_and_brutal() {
        let ob = json!({"type": "trojan", "host": "h", "port": 443, "password": "p", "sni": "h", "tls_verify": true,
            "mux": "smux", "mux_max_conns": 2, "mux_padding": true, "mux_brutal_up": 50, "mux_brutal_down": 100});
        let o = outbound(&ob, "out").unwrap();
        assert_eq!(
            o["multiplex"],
            json!({"enabled": true, "protocol": "smux", "max_connections": 2, "padding": true,
                   "brutal": {"enabled": true, "up_mbps": 50, "down_mbps": 100}})
        );
        let mut one = ob.clone();
        one["mux_brutal_down"] = json!(0);
        assert!(outbound(&one, "out").is_err(), "Brutal needs both speeds");
        let vision = json!({"type": "vless", "host": "h", "port": 443, "uuid": "0b5b8d9e-0000-4000-8000-000000000000",
            "vless_flow": "xtls-rprx-vision", "mux": "h2mux"});
        assert!(outbound(&vision, "out").is_err());
        // not for the others
        let hy = json!({"type": "socks5", "host": "h", "port": 1, "mux": "h2mux"});
        assert!(outbound(&hy, "out").unwrap().get("multiplex").is_none());
    }

    #[test]
    fn ssh_exit() {
        let key = "-----BEGIN OPENSSH PRIVATE KEY----- b3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAAEbm9uZQ== -----END OPENSSH PRIVATE KEY-----";
        let ob = json!({"type": "ssh", "host": "h.example", "port": 22, "username": " me ", "password": "",
            "ssh_private_key": key, "ssh_key_passphrase": "pp", "ssh_host_key": "ssh-ed25519 AAAAC3Nz, ssh-rsa AAAAB3"});
        let o = outbound(&ob, "out").unwrap();
        assert_eq!(o["type"], "ssh");
        assert_eq!(o["user"], "me");
        assert!(o.get("password").is_none());
        assert_eq!(
            o["private_key"],
            json!([
                "-----BEGIN OPENSSH PRIVATE KEY-----",
                "b3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAAEbm9uZQ==",
                "-----END OPENSSH PRIVATE KEY-----"
            ])
        );
        assert_eq!(o["private_key_passphrase"], "pp");
        assert_eq!(o["host_key"], json!(["ssh-ed25519 AAAAC3Nz", "ssh-rsa AAAAB3"]));
        // a file, a password
        let ob = json!({"type": "ssh", "host": "h", "port": 22, "username": "me", "password": "pw",
            "ssh_private_key": "\"C:/keys/id_ed25519\"", "ssh_host_key": ""});
        let o = outbound(&ob, "out").unwrap();
        assert_eq!(o["private_key_path"], "C:/keys/id_ed25519");
        assert_eq!(o["password"], "pw");
        assert!(o.get("host_key").is_none());
        assert!(ssh_key("-----BEGIN OPENSSH PRIVATE KEY----- !!! -----END OPENSSH PRIVATE KEY-----").is_err());
        assert!(ssh_key("-----BEGIN CERTIFICATE----- AAAA -----END CERTIFICATE-----").is_err());
    }

    #[test]
    fn router_rules_for_some_cards_and_clients() {
        let g = crate::graph::validate(&json!({
            "inbounds": [
                {"id": "a", "name": "Phone", "inbound": {"type": "socks5", "port": 1080}, "target": "r"},
                {"id": "b", "name": "PC", "inbound": {"type": "socks5", "port": 1081}, "target": "r"}
            ],
            "outbounds": [{"id": "d", "outbound": {"type": "direct"}}, {"id": "x", "outbound": {"type": "block"}}],
            "routers": [{"id": "r", "default": "d", "rules": [
                {"id": "1", "match": {"inbound": ["phone"], "source_ip_cidr": ["192.168.0.10"]}, "target": "x"}
            ]}]
        }));
        // the card's name as typed is kept as its id
        assert_eq!(g["routers"][0]["rules"][0]["match"]["inbound"], json!(["a"]));
        let cards = crate::graph::compile(&g);
        let routes = |i: usize| cards[i]["routes"].as_array().cloned().unwrap_or_default();
        assert_eq!(routes(1).len(), 0, "the PC card skips the phone's rule");
        let r = routes(0);
        assert_eq!(r.len(), 1);
        let rule = route_rule(r[0]["match"].as_array().unwrap()).unwrap();
        assert_eq!(rule, json!({"source_ip_cidr": ["192.168.0.10/32"]}));
        // a DNS lookup has no client address: not a DNS rule
        assert!(dns_conditions(&r[0]).is_none());
    }

    #[test]
    fn tls_fragment_and_ech() {
        let ob = |v: Value| Value::Object(crate::config::validate_outbound(&v));
        let base = json!({"type": "trojan", "host": "s.example", "port": 443, "password": "p"});
        let mut o = base.clone();
        o["tls_fragment"] = json!("both");
        o["ech"] = json!(true);
        let t = tls_full(&ob(o.clone()), None).unwrap();
        assert_eq!((t["fragment"].clone(), t["record_fragment"].clone()), (json!(true), json!(true)));
        assert_eq!(t["ech"], json!({"enabled": true}));
        // a bare base64 config becomes PEM lines; anything else is refused
        o["ech_config"] = json!("AEX+DQBBpQAgACCAAQABAAEAAQAB");
        let t = tls_full(&ob(o.clone()), None).unwrap();
        assert_eq!(t["ech"]["config"][1], json!("AEX+DQBBpQAgACCAAQABAAEAAQAB"));
        assert_eq!(t["ech"]["config"][0], json!("-----BEGIN ECH CONFIGS-----"));
        o["ech_config"] = json!("not base64!");
        assert!(tls_full(&ob(o.clone()), None).is_err());
        // not over QUIC, not with REALITY
        let hy2 = ob(json!({"type": "hysteria2", "host": "h", "port": 1, "tls_fragment": "packet"}));
        assert!(tls(&hy2).unwrap().get("fragment").is_none());
        let reality = ob(json!({"type": "vless", "security": "reality", "tls_fragment": "record", "ech": true}));
        let t = tls(&reality).unwrap();
        assert!(t.get("record_fragment").is_none() && t.get("ech").is_none());
        // off by default
        let t = tls(&ob(base)).unwrap();
        assert!(t.get("fragment").is_none() && t.get("ech").is_none());
    }

    #[test]
    fn block_exits_refuse_drop_or_answer() {
        use crate::singbox::sink::{self, Mode};
        let cond = json!({"domain_suffix": ["example.com"]});
        let reject = block_rules(cond.clone(), &json!({"type": "block"}));
        assert_eq!(reject, vec![json!({"domain_suffix": ["example.com"], "action": "reject"})]);
        let drop = block_rules(json!({}), &json!({"type": "block", "block_method": "drop"}));
        assert_eq!(drop, vec![json!({"action": "reject", "method": "drop"})]);
        // FIN: TCP to ProxyDock's sink, UDP refused
        let fin = block_rules(cond.clone(), &json!({"type": "block", "block_method": "fin"}));
        assert_eq!(fin.len(), 2);
        assert_eq!(fin[0]["outbound"], json!(SINK_TAG));
        assert_eq!(fin[0]["rules"][1], json!({"network": "tcp"}));
        assert_eq!(fin[0]["override_port"], json!(sink::port(Mode::Fin).unwrap()));
        assert_eq!(fin[1]["action"], json!("reject"));
        let all = block_rules(json!({}), &json!({"type": "block", "block_method": "fin"}));
        assert_eq!(all[0]["network"], json!("tcp"));
        // a tarpit drops UDP; each way (and each status / alert) has a sink of its own
        let tar = block_rules(json!({}), &json!({"type": "block", "block_method": "tarpit"}));
        assert_eq!(tar[1], json!({"action": "reject", "method": "drop"}));
        let st =
            |c| block_rules(json!({}), &json!({"type": "block", "block_method": "http_status", "block_status": c}));
        assert_eq!(st(451)[0]["override_port"], json!(sink::port(Mode::Http(451)).unwrap()));
        assert_ne!(st(451)[0]["override_port"], st(404)[0]["override_port"]);
        let alert = json!({"type": "block", "block_method": "tls_alert", "block_alert": "unrecognized_name"});
        assert_eq!(sink_mode(&alert), Some(Mode::Alert(112)));
        assert_eq!(sink_mode(&json!({"type": "block", "block_method": "tls_alert"})), Some(Mode::Alert(49)));
        assert_eq!(sink_mode(&json!({"type": "block", "block_method": "http_empty"})), Some(Mode::Http(200)));
        // a DNS way refuses the connections themselves
        let nx = block_rules(cond, &json!({"type": "block", "block_method": "nxdomain"}));
        assert_eq!(nx, vec![json!({"domain_suffix": ["example.com"], "action": "reject"})]);
    }

    #[test]
    fn block_exits_answer_lookups_in_a_tun_card() {
        let block = |m: &str| json!({"type": "block", "block_method": m});
        let proxy = |routes: Value, ob: Value| json!({"inbound": {"type": "tun"}, "routes": routes, "outbound": ob});
        let ads = json!({"name": "ads", "block": "b", "match": [{"geosite": ["category-ads"]}], "outbound": block("nxdomain")});
        let p = proxy(json!([ads]), json!({"type": "direct"}));
        let rules = dns_blocks(&p);
        assert_eq!(rules.len(), 1);
        assert_eq!(
            rules[0].0,
            json!({"rule_set": ["geosite-category-ads"], "action": "predefined", "rcode": "NXDOMAIN"})
        );
        assert_eq!(rules[0].1, Reason::Rule("ads".into()));
        assert_eq!(dns_reasons(&p, &json!({})), vec![Some(Reason::Rule("ads".into()))]);
        // 0.0.0.0 / :: for addresses, an empty answer for the rest
        let null_rule =
            json!({"name": "n", "block": "b", "match": [{"domain": ["a.com"]}], "outbound": block("null_ip")});
        let rules = dns_blocks(&proxy(json!([null_rule]), json!({"type": "direct"})));
        assert_eq!(rules[0].0["query_type"], json!(["A"]));
        assert_eq!(rules[0].0["answer"], json!(["*. IN A 0.0.0.0"]));
        assert_eq!(rules[1].0["answer"], json!(["*. IN AAAA ::"]));
        assert_eq!(rules[2].0, json!({"domain": ["a.com"], "action": "predefined", "rcode": "NOERROR"}));
        // an address / app condition cannot be told from a lookup: connections refused only
        let by_ip =
            json!({"name": "ip", "block": "b", "match": [{"ip_cidr": ["1.2.3.0/24"]}], "outbound": block("nxdomain")});
        assert!(dns_blocks(&proxy(json!([by_ip]), json!({"type": "direct"}))).is_empty());
        // the default answers what the other rules' exits do not take...
        let work = json!({"name": "w", "block": "o", "match": [{"domain_suffix": ["corp.com"]}], "outbound": {"type": "direct"}});
        let rules = dns_blocks(&proxy(json!([work]), block("nxdomain")));
        assert_eq!(rules[0].0["invert"], json!(true));
        assert_eq!(rules[0].0["rules"], json!([{"domain_suffix": ["corp.com"]}]));
        assert_eq!(rules[0].1, Reason::Rule("default".into()));
        assert_eq!(
            dns_blocks(&proxy(json!([]), block("nxdomain")))[0].0,
            json!({"action": "predefined", "rcode": "NXDOMAIN"})
        );
        // ...unless one of them needs the address
        let geo = json!({"name": "g", "block": "o", "match": [{"geoip": ["kr"]}], "outbound": {"type": "direct"}});
        assert!(dns_blocks(&proxy(json!([geo]), block("null_ip"))).is_empty());
        // not a TUN card: no lookups to answer
        let p = json!({"inbound": {"type": "socks5"}, "routes": [], "outbound": block("nxdomain")});
        assert!(dns_reasons(&p, &json!({})).is_empty());
    }

    #[test]
    fn openvpn_server_card() {
        use crate::{graph, ovpn};
        let mut g = graph::empty();
        let id = crate::edit::add_inbound(&mut g, "openvpn", 0.0, 0.0);
        let exit = crate::edit::add_outbound(&mut g, "direct", None, None, 0.0, 0.0);
        crate::edit::set_target(&mut g, &id, Some(&exit)).unwrap();
        let ib = &mut g["inbounds"][0]["inbound"];
        assert_eq!((&ib["host"], &ib["port"], &ib["sniff"]), (&json!("0.0.0.0"), &json!(1194), &json!(true)));
        ib["ovpn_pki"] = json!(ovpn::new_pki().unwrap());
        let env = BuildEnv {
            bans_path: "bans.json",
            api_port: 1,
            api_secret: "s",
            cert: None,
            rulesets: &[],
            exclude_paths: &[],
            app_switch: None,
            bypass: &[],
            ip_auto: None,
        };
        let cfg = |g: &crate::graph::Obj| {
            let p = Value::Object(graph::compile(g).remove(0));
            let cfg = crate::config::resolve(&p, &crate::config::global_defaults());
            build(&p, &Value::Object(cfg), &env)
        };
        assert!(cfg(&g).is_err(), "no devices: never a server that takes every certificate");
        let d = ovpn::new_device(&g["inbounds"][0]["inbound"], "phone").unwrap();
        g["inbounds"][0]["inbound"]["ovpn_peers"] = json!(json!([d]).to_string());
        let (c, reasons) = cfg(&g).unwrap();
        let e = &c["endpoints"][0];
        assert_eq!((&e["type"], c["inbounds"].as_array().unwrap().len()), (&json!("openvpn-server"), 0));
        assert_eq!(e["tls"]["peer_fingerprint"], json!([ovpn::fingerprint(st(&d["cert"])).unwrap()]));
        assert_eq!(e["push"]["dns"], json!(["10.77.0.1"]));
        // names answered here with IPv4, IPv6 refused, both before the sniffing; a new card keeps devices off the LAN
        let rules = c["route"]["rules"].as_array().unwrap();
        assert_eq!(rules[0], json!({"port": 53, "action": "hijack-dns"}));
        assert_eq!(rules[1], json!({"ip_version": 6, "action": "reject"}));
        assert_eq!(rules[2], json!({"action": "sniff"}));
        assert_eq!(c["dns"]["strategy"], json!("ipv4_only"));
        assert!(reasons.iter().flatten().any(|r| matches!(r, Reason::Private)));
        g["inbounds"][0]["inbound"]["ovpn_ipv6"] = json!("allow");
        let (c, _) = cfg(&g).unwrap();
        assert_eq!(c["route"]["rules"][1], json!({"action": "sniff"}), "IPv6 goes on to the card's rules");
        assert_ne!(c["dns"]["strategy"], json!("ipv4_only"));
    }

    #[test]
    fn wireguard_server_card_answers_names() {
        let build = |address: &str| {
            let ib = crate::config::validate_inbound(&json!({"type": "wireguard", "host": "0.0.0.0", "port": 51820,
                "sniff": true, "wg_address": address, "wg_private_key": crate::wg::keypair().0}));
            let p = json!({"id": "w", "inbound": ib, "outbound": {"type": "direct"}, "routes": []});
            let cfg = Value::Object(crate::config::resolve(&p, &crate::config::global_defaults()));
            let env = BuildEnv {
                bans_path: "bans.json",
                api_port: 1,
                api_secret: "s",
                cert: None,
                rulesets: &[],
                exclude_paths: &[],
                app_switch: None,
                bypass: &[],
                ip_auto: None,
            };
            build(&p, &cfg, &env).unwrap().0
        };
        let c = build("10.66.0.1/24");
        assert_eq!(c["route"]["rules"][0], json!({"port": 53, "action": "hijack-dns"}));
        assert_eq!((&c["dns"]["final"], &c["dns"]["strategy"]), (&json!(LOCAL_DNS), &json!("ipv4_only")));
        assert_ne!(build("fd00::1/64")["dns"]["strategy"], json!("ipv4_only"));
    }

    #[test]
    fn bypass_exits() {
        use crate::bypass::hub::Endpoint;
        let with = |defaults: serde_json::Map<String, Value>, v: Value| {
            let mut m = defaults;
            m.extend(v.as_object().unwrap().clone());
            Value::Object(m)
        };
        let ob = |v| with(crate::config::outbound_defaults(), v);
        let proxy = json!({
            "id": "p",
            "inbound": with(crate::config::inbound_defaults(), json!({"type": "socks5", "port": 1080})),
            "outbound": ob(json!({"type": "socks5", "host": "10.0.0.1", "port": 1, "interface": "@bypass:game", "via": null})),
            "routes": [{"block": "d", "name": "r", "match": [{"domain": ["a.com"]}],
                        "outbound": ob(json!({"type": "direct", "interface": "@bypass", "via": null}))}],
        });
        let cfg = Value::Object(crate::config::resolve(&proxy, &crate::config::global_defaults()));
        let ep = |port| Endpoint { port, user: "u".into(), pass: "p".into() };
        let eps = [("".to_string(), ep(5001)), ("game".to_string(), ep(5002))];
        let env = BuildEnv {
            bans_path: "B",
            api_port: 1,
            api_secret: "s",
            cert: None,
            rulesets: &[],
            exclude_paths: &[],
            bypass: &eps,
            app_switch: None,
            ip_auto: None,
        };
        let (conf, _) = build(&proxy, &cfg, &env).unwrap();
        let obs = conf["outbounds"].as_array().unwrap();
        let by_tag = |t: &str| obs.iter().find(|o| o["tag"] == json!(t)).cloned().unwrap();
        assert_eq!(by_tag("out0")["detour"], json!("bypass:game"));
        assert!(by_tag("out0").get("bind_interface").is_none());
        // a Direct exit becomes an alias of the VM's outbound (sing-box has no detour on direct)
        assert_eq!(by_tag("r0_0"), json!({"type": "selector", "tag": "r0_0", "outbounds": ["bypass"]}));
        let vm = by_tag("bypass");
        assert_eq!((vm["type"].clone(), vm["server_port"].clone()), (json!("socks"), json!(5001)));
        assert_eq!(vm["udp_over_tcp"]["enabled"], json!(true));
        assert_eq!(by_tag("bypass:game")["username"], json!("u"));
        // ProxyDock's own switch: two rules first, the starting mode in the Clash API settings
        let env_off = BuildEnv { app_switch: Some(false), ..env };
        let (conf_off, reasons_off) = build(&proxy, &cfg, &env_off).unwrap();
        let rules = conf_off["route"]["rules"].as_array().unwrap();
        assert_eq!(rules[0], json!({"clash_mode": "kill", "action": "reject"}));
        assert_eq!(rules[1]["clash_mode"], json!("on"));
        assert_eq!((reasons_off[0].clone(), reasons_off[1].clone()), (Some(Reason::Off), None));
        assert_eq!(rules.len(), reasons_off.len());
        assert_eq!(conf_off["experimental"]["clash_api"]["default_mode"], json!("kill"));
        assert!(conf["experimental"]["clash_api"].get("default_mode").is_none(), "None: as the Python app");
        // a card whose VM is not running cannot be built
        let env = BuildEnv { bypass: &eps[..1], ..env };
        assert!(build(&proxy, &cfg, &env).is_err());
        // an ordinary interface is still bind_interface
        let wifi = ob(json!({"type": "direct", "interface": "Wi-Fi", "via": null}));
        assert_eq!(outbounds(&wifi, "o").unwrap()[0]["bind_interface"], json!("Wi-Fi"));
    }

    #[test]
    fn direct_ip_versions() {
        let ob = |v: Value| {
            let mut m = crate::config::outbound_defaults();
            m.extend(v.as_object().unwrap().clone());
            Value::Object(crate::config::validate_outbound(&Value::Object(m)))
        };
        // "auto" is left out of the saved block; other types never keep it
        assert!(ob(json!({"type": "direct", "ip_version": "auto"})).get("ip_version").is_none());
        assert_eq!(ob(json!({"type": "direct", "ip_version": "ipv6"}))["ip_version"], json!("ipv6"));
        assert!(ob(json!({"type": "socks5", "ip_version": "ipv4"})).get("ip_version").is_none());
        let proxy = json!({
            "id": "p",
            "inbound": Value::Object(crate::config::inbound_defaults()),
            "outbound": ob(json!({"type": "direct"})),
            "routes": [{"block": "d", "name": "r", "match": [{"domain": ["a.com"]}],
                        "outbound": ob(json!({"type": "direct", "ip_version": "ipv4"}))}],
        });
        let cfg = Value::Object(crate::config::resolve(&proxy, &crate::config::global_defaults()));
        let (r, reasons) = route(
            &proxy,
            &cfg,
            "B",
            &[],
            &[ExitTag { block: "d".into(), ruled: true, prefix: "r0_".into() }],
            &[],
            false,
        )
        .unwrap();
        let rules = r["rules"].as_array().unwrap();
        assert_eq!(rules.len(), reasons.len());
        let at = rules.iter().position(|x| x["outbound"] == json!("r0_0")).unwrap();
        // the rule's exit: looked up IPv4 only right before it
        assert_eq!(rules[at - 1]["action"], json!("resolve"));
        assert_eq!(rules[at - 1]["strategy"], json!("ipv4_only"));
        assert_eq!(rules[at - 1]["domain"], json!(["a.com"]));
        // the default exit (automatic): IPv4 first, last
        assert_eq!(rules.last().unwrap(), &json!({"action": "resolve", "strategy": "prefer_ipv4"}));
        // automatic with the rule-sets: IPv4 first, then (a later resolve wins) IPv6 first for the names in its set
        let mut auto = proxy.clone();
        auto["routes"][0]["outbound"] = ob(json!({"type": "direct", "interface": "@bypass:vm"}));
        let exits = auto_ip_exits(&auto);
        assert_eq!(
            exits.iter().map(|e| (e.tag.as_str(), e.leaf.as_str())).collect::<Vec<_>>(),
            [("out0", "out0"), ("r0_0", "bypass:vm")]
        );
        assert_eq!(exits[1].way, "@bypass:vm|");
        let (r3, _) = route(
            &auto,
            &cfg,
            "B",
            &[],
            &[ExitTag { block: "d".into(), ruled: true, prefix: "r0_".into() }],
            &[],
            true,
        )
        .unwrap();
        let rules = r3["rules"].as_array().unwrap();
        let at = rules.iter().position(|x| x["outbound"] == json!("r0_0")).unwrap();
        assert_eq!(
            (rules[at - 2]["strategy"].clone(), rules[at - 2]["domain"].clone()),
            (json!("prefer_ipv4"), json!(["a.com"]))
        );
        assert_eq!(rules[at - 1]["strategy"], json!("prefer_ipv6"));
        assert_eq!(rules[at - 1]["rules"], json!([{"domain": ["a.com"]}, {"rule_set": ["ip6_1"]}]));
        let n = rules.len();
        assert_eq!(rules[n - 2], json!({"action": "resolve", "strategy": "prefer_ipv4"}));
        assert_eq!(rules[n - 1], json!({"rule_set": ["ip6_0"], "action": "resolve", "strategy": "prefer_ipv6"}));
        // fixed choices: no rule-set
        let mut fixed = proxy.clone();
        fixed["outbound"] = ob(json!({"type": "direct", "ip_version": "prefer_ipv6"}));
        assert!(auto_ip_exits(&fixed).is_empty());
        let (r4, _) = route(
            &fixed,
            &cfg,
            "B",
            &[],
            &[ExitTag { block: "d".into(), ruled: true, prefix: "r0_".into() }],
            &[],
            true,
        )
        .unwrap();
        assert_eq!(
            r4["rules"].as_array().unwrap().last().unwrap(),
            &json!({"action": "resolve", "strategy": "prefer_ipv6"})
        );
        // a proxy exit: no lookup here
        let mut p2 = proxy.clone();
        p2["outbound"] = ob(json!({"type": "socks5", "host": "10.0.0.1", "port": 1}));
        let (r2, _) =
            route(&p2, &cfg, "B", &[], &[ExitTag { block: "d".into(), ruled: true, prefix: "r0_".into() }], &[], false)
                .unwrap();
        assert_ne!(r2["rules"].as_array().unwrap().last().unwrap()["action"], json!("resolve"));
    }

    #[test]
    fn cidr_like_python() {
        assert_eq!(cidr("10.1.2.3/8").unwrap(), "10.0.0.0/8");
        assert_eq!(cidr("2001:DB8::1/32").unwrap(), "2001:db8::/32");
        assert_eq!(cidr("192.168.0.1").unwrap(), "192.168.0.1/32");
        assert!(cidr("10.0.0.0/33").is_err());
    }

    #[test]
    fn python_numbers() {
        assert_eq!(py_int(" +8_0 ").unwrap(), 80);
        assert!(py_int("8__0").is_err());
        assert_eq!(py_str(&json!(30.0)), "30.0");
        assert_eq!(py_str(&json!(1e16)), "1e+16");
        assert_eq!(py_str(&json!(30)), "30");
    }
}
