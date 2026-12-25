//! The block editor as data (Python: `ui/proxies.EditorInterface`, `ui/router.RouterSection`,
//! `ui/relay.RelaySection` - their rows, `_sync` for which rows show, `collect` and `_errors` for saving, and the
//! buttons: key generation, WireGuard devices, group members, rules, lanes).
//!
//! The controller keeps a draft of the block being edited: the window sends the values typed so far, they go into
//! the draft (`apply`), and the form is built again from the draft. Buttons (`act`) change the draft too (add a
//! rule, a device, a member, a key), so list indexes always refer to the draft the window is showing.

use crate::graph::{self, Obj};
use crate::i18n::tr;
use serde_json::{Map, Value, json};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

/// the router editor's view, shared by every router while the app runs (Python `router.MODE`): false = simple
/// (a row per condition in use), true = advanced (every condition field)
pub static ROUTER_ADVANCED: AtomicBool = AtomicBool::new(false);
/// conditions added in the simple view that are still empty: (rule id, condition key)
static SHOWN: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());
/// the network interfaces the editors offer (read again by `refresh_ifaces`)
static IFACES: Mutex<Vec<crate::netinfo::Iface>> = Mutex::new(Vec::new());

/// read the PC's network interfaces again (when an editor opens and on "Refresh the list")
pub fn refresh_ifaces() {
    *IFACES.lock().unwrap() = crate::netinfo::interfaces();
}

/// the interface `name` is up but has no route to the internet (Python `ifaces_unrouted`)
pub fn iface_unrouted(name: &str) -> bool {
    IFACES.lock().unwrap().iter().any(|i| i.name == name && !i.routed)
}

/// the "Network interface" choices: automatic, the ones up (with their IPv4 and a warning when they have no
/// internet route), and the saved one when it is not up now (Python `_fill_ifaces`)
fn iface_choices(current: &str) -> Kind {
    let mut o = vec![(String::new(), tr("Automatic"))];
    // the Direct line VMs the user made (Windows: Hyper-V, Linux: a network namespace, macOS: a small VM)
    {
        let store = crate::bypass::Store::load();
        for n in store.instances.iter().map(|i| i.name.clone()) {
            let mut label = tr("Direct line ({name})").replace("{name}", &crate::bypass::label(&n));
            if !store.get(&n).is_some_and(|i| i.ready(crate::bypass::likely())) {
                label += &format!(" · {}", tr("set up in Settings > Direct line"));
            }
            o.push((crate::bypass::iface_for(&n), label));
        }
    }
    for i in IFACES.lock().unwrap().iter() {
        let mut label = if i.ip.is_empty() { i.name.clone() } else { format!("{} · {}", i.name, i.ip) };
        if !i.routed {
            label += &format!(" · {}", tr("no internet route"));
        }
        o.push((i.name.clone(), label));
    }
    if !current.is_empty() && !o.iter().any(|(v, _)| v == current) {
        let shown = match crate::bypass::instance_of(current) {
            Some(n) => tr("Direct line ({name})").replace("{name}", &crate::bypass::label(&n)),
            None => current.to_string(),
        };
        o.push((current.to_string(), tr("{name} (not connected)").replace("{name}", &shown)));
    }
    Kind::Choice(o)
}

/// what an address list holds for a typed address
const TYPED: &str = "typed";

/// the settings chosen from an address list: `apply` makes one setting of the list ("<key>_from") and its box ("<key>")
const ADDRESSES: [(&str, &str); 4] =
    [("inbound", "host"), ("inbound", "wg_endpoint"), ("inbound", "ovpn_endpoint"), ("outbound", "bind")];

/// `setting` is one of the list's own (not a typed address, nor "Type an address" with nothing typed yet)
fn in_list(k: &str, setting: &str) -> bool {
    let this_pc = || IFACES.lock().unwrap().iter().any(|i| i.ip == setting);
    match k {
        "host" => matches!(setting, "127.0.0.1" | "0.0.0.0") || (!setting.is_empty() && this_pc()),
        "bind" => setting.is_empty() || this_pc(),
        _ => setting.is_empty() || setting.starts_with(crate::wg::CARD),
    }
}

/// An address chosen from a list: `fixed` ones, this PC's network cards (kept as `card` gives them), or one typed in a
/// box of its own.
fn address_fields(
    b: &mut Builder,
    k: &str,
    (label, desc): (&str, &str),
    fixed: Vec<(String, String)>,
    card: fn(&crate::netinfo::Iface) -> String,
    visible: bool,
) {
    let now = b.node[b.prefix][k].as_str().unwrap_or("").to_string();
    let mut o = fixed;
    if visible {
        // (the address first: a long name is cut at the end)
        let cards = IFACES.lock().unwrap();
        o.extend(cards.iter().filter(|i| !i.ip.is_empty()).map(|i| (card(i), format!("{} · {}", i.ip, i.name))));
    }
    if let Some(name) = now.strip_prefix(crate::wg::CARD).filter(|_| !o.iter().any(|(v, _)| *v == now)) {
        o.push((now.clone(), tr("{name} (not connected)").replace("{name}", name)));
    }
    let typed = !in_list(k, &now);
    o.push((TYPED.into(), tr("Type an address")));
    let key = format!("{}.{k}", b.prefix);
    let from = json!(if typed { TYPED } else { &now });
    b.push(field(&format!("{key}_from"), label, desc, Kind::Choice(o), from, visible)).rerender = true;
    let text = if typed && now != crate::wg::UNTYPED { now } else { String::new() };
    b.push(field(&key, "Address", "", Kind::Text, json!(text), visible && typed));
}

/// "Address for devices" of a VPN server card
fn endpoint_fields(b: &mut Builder, k: &str, visible: bool) {
    let mut auto = tr("Automatic");
    if visible {
        auto += &format!(" · {}", crate::wg::local_lan_ip());
    }
    address_fields(
        b,
        k,
        (
            "Address for devices",
            "Where devices reach this PC. Automatic: its address on the router's network. To connect over the internet, type your public IP or DDNS name and forward the port on the router. Devices need the config again after a change",
        ),
        vec![(String::new(), auto)],
        |i| format!("{}{}", crate::wg::CARD, i.name),
        visible,
    );
    b.push(field("iface.refresh", "Refresh the list", "", Kind::Button, json!(null), visible));
}

/// the address a device's config gets
fn device_host(ib: &Value, k: &str) -> Result<String, String> {
    let setting = s(ib, k);
    crate::wg::endpoint(setting, &crate::wg::local_lan_ip()).ok_or_else(|| {
        tr("{name} (not connected)").replace("{name}", setting.strip_prefix(crate::wg::CARD).unwrap_or(setting))
    })
}

/// the router conditions: (key, label, example) as the Python router editor
const CONDS: [(&str, &str, &str); 11] = [
    ("domain_suffix", "Domain (with subdomains)", "example.com, ads.example.net"),
    ("domain", "Domain (exact)", "www.example.com"),
    ("domain_keyword", "Domain keyword", "google"),
    ("ip_cidr", "IP / range", "10.0.0.0/8, 1.1.1.1"),
    ("geoip", "GeoIP country", "kr, jp, us"),
    ("geosite", "Geosite category", "google, netflix, category-ads-all"),
    ("port", "Destination port", "443, 8000-9000"),
    ("process_name", "Program", "chrome.exe, C:\\Games\\game.exe"),
    ("source_ip_cidr", "Client IP / range", "192.168.0.10, 10.0.0.0/24"),
    ("inbound", "From cards", ""),
    ("rule_list", "Rule list (URL or file)", "https://example.com/ads.txt, C:\\lists\\work.srs"),
];

/// "Add rule"'s templates (Python `router.templates`): menu label, rule name, conditions, target block type
type Template = (String, Option<String>, Value, Option<&'static str>);

fn rule_templates() -> Vec<Template> {
    vec![
        (tr("Empty rule"), None, json!({}), None),
        (tr("Programs..."), Some(tr("Programs")), json!({"process_name": []}), None),
        (tr("Ads and trackers (Geosite)"), Some(tr("Ads")), json!({"geosite": ["category-ads-all"]}), Some("block")),
        (
            tr("Local network (LAN, private IPs)"),
            Some(tr("Local network")),
            json!({"ip_private": true}),
            Some("direct"),
        ),
        (
            tr("Sites of one country (GeoIP + Geosite)"),
            Some(tr("Country")),
            json!({"geoip": ["kr"], "geosite": ["kr"]}),
            None,
        ),
        (tr("One device (client IP)"), Some(tr("Device")), json!({"source_ip_cidr": []}), None),
    ]
}

/// the outbound blocks a group can still take as members (not itself, groups, Block or ones it has)
fn addable_members(g: &Obj, node: &Value) -> Vec<(String, String)> {
    let id = s(node, "id");
    let members: Vec<&str> = node["members"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    list(g, "outbounds")
        .filter(|x| {
            s(x, "id") != id
                && !members.contains(&s(x, "id"))
                && !matches!(x["outbound"]["type"].as_str(), Some("group" | "block"))
        })
        .map(|x| (s(x, "id").into(), s(x, "name").into()))
        .collect()
}

/// a card's name for a rule's "From cards" (an id no card has: as it is)
fn card_name(g: &Obj, id: &str) -> String {
    list(g, "inbounds").find(|n| s(n, "id") == id).map_or_else(|| id.to_string(), |n| s(n, "name").to_string())
}

/// the example under a condition; "From cards" lists the cards there are
fn cond_example(g: &Obj, k: &str, example: &str) -> String {
    if k != "inbound" {
        return example.into();
    }
    let names: Vec<&str> = list(g, "inbounds").map(|n| s(n, "name")).filter(|n| !n.is_empty()).collect();
    format!("{} {}", tr("Card names, comma separated. Other cards skip this rule. Cards:"), names.join(", "))
}

/// the conditions a rule shows in the simple view: the ones in use and the ones just added (a new rule: domain)
fn simple_conds(r: &Value) -> Vec<&'static str> {
    let rid = s(r, "id");
    let shown = SHOWN.lock().unwrap();
    let on = |k: &str| shown.iter().any(|(id, c)| id == rid && c == k);
    let mut out: Vec<&'static str> = CONDS
        .iter()
        .map(|c| c.0)
        .filter(|k| r["match"][*k].as_array().is_some_and(|a| !a.is_empty()) || on(k))
        .collect();
    if r["match"]["ip_private"] == json!(true) || on("ip_private") {
        out.push("ip_private");
    }
    if out.is_empty() {
        out.push("domain_suffix");
    }
    out
}

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Text,
    /// shown masked
    Secret,
    Int {
        min: i64,
        max: i64,
    },
    Bool,
    /// (value, label)
    Choice(Vec<(String, String)>),
    /// a button; the field's key is the action
    Button,
    /// a line of a list: label and value text, with buttons (action, label)
    Item(Vec<(String, String)>),
    /// read-only text that can be selected (a public key)
    Info,
    /// a heading between groups of fields
    Heading,
}

#[derive(Clone, Debug)]
pub struct Field {
    /// "name", "inbound.port", "overrides.timeout", "rules.0.target", or an action for buttons
    pub key: String,
    pub label: String,
    pub desc: String,
    pub kind: Kind,
    pub value: Value,
    pub visible: bool,
    /// the form changes when this one does
    pub rerender: bool,
}

impl Field {
    pub fn to_json(&self) -> Value {
        let (kind, extra) = match &self.kind {
            Kind::Text => ("text", json!(null)),
            Kind::Secret => ("secret", json!(null)),
            Kind::Int { min, max } => ("int", json!([min, max])),
            Kind::Bool => ("bool", json!(null)),
            Kind::Choice(o) => ("choice", json!(o.iter().map(|(v, l)| json!([v, l])).collect::<Vec<_>>())),
            Kind::Button => ("button", json!(null)),
            Kind::Item(b) => ("item", json!(b.iter().map(|(v, l)| json!([v, l])).collect::<Vec<_>>())),
            Kind::Info => ("info", json!(null)),
            Kind::Heading => ("heading", json!(null)),
        };
        json!({"key": self.key, "label": self.label, "desc": self.desc, "kind": kind, "options": extra,
               "value": self.value, "visible": self.visible, "rerender": self.rerender})
    }
}

fn choice(pairs: &[(&str, String)]) -> Kind {
    Kind::Choice(pairs.iter().map(|(v, l)| (v.to_string(), l.clone())).collect())
}

/// a choice option whose value starts with this is a caption over the options that follow (not choosable)
pub const CAPTION: char = '\u{0}';

/// a choice in groups, each under a caption: (caption, [(value, label)]); captions and labels are translated
fn grouped(groups: &[(&str, &[(&str, &str)])]) -> Kind {
    let mut o = vec![];
    for (caption, items) in groups {
        o.push((format!("{CAPTION}{caption}"), tr(caption)));
        o.extend(items.iter().map(|(v, l)| (v.to_string(), tr(l))));
    }
    Kind::Choice(o)
}

/// what a Block exit's way of refusing does (translated)
fn block_method_desc(method: &str) -> String {
    let text = match method {
        "drop" => {
            "No answer at all, so the app waits until it gives up (with a TUN card; an HTTP / SOCKS card still ends the request at once)."
        }
        "fin" => "TCP connections are accepted and closed at once, the polite way (a FIN); UDP is refused.",
        "tarpit" => {
            "TCP connections are accepted and then held without a word, so the app waits until it gives up (at most 15 minutes); UDP gets no answer."
        }
        "nxdomain" => "Lookups of the names this exit takes are answered 'no such name'.",
        "null_ip" => {
            "Lookups of the names this exit takes are answered with the address 0.0.0.0 (IPv6 ::), so the app cannot connect."
        }
        "tls_alert" => {
            "A TLS connection (HTTPS) gets the TLS alert chosen below and is closed; other TCP connections are closed with a FIN. UDP is refused (a browser then tries again over TCP)."
        }
        "cert" => {
            "A TLS connection (HTTPS) gets a certificate RouteDock makes for the name asked, which the app does not trust: a browser shows a certificate error. Plain HTTP gets '403 Forbidden'. UDP is refused."
        }
        "http_status" => {
            "Plain HTTP gets the status code chosen below with a short text. HTTPS cannot be answered without a certificate the app trusts: it gets the TLS alert 'access denied'. UDP is refused."
        }
        "http_empty" => {
            "Plain HTTP gets an empty page (200, nothing in it): a blocked script or image simply loads empty. HTTPS gets the TLS alert 'access denied'. UDP is refused."
        }
        _ => "TCP is reset, UDP gets 'port unreachable'.",
    };
    let mut d = tr(text);
    if matches!(method, "nxdomain" | "null_ip") {
        d.push('\n');
        d.push_str(&tr("Only TUN, WireGuard server and OpenVPN server cards answer lookups, and only for name conditions (domain, geosite); the connections that still come are refused."));
    }
    d
}

fn plain(values: &[&str]) -> Kind {
    Kind::Choice(values.iter().map(|v| (v.to_string(), v.to_string())).collect())
}

fn field(key: &str, label: &str, desc: &str, kind: Kind, value: Value, visible: bool) -> Field {
    Field {
        key: key.into(),
        label: if label.is_empty() { String::new() } else { tr(label) },
        desc: if desc.is_empty() { String::new() } else { tr(desc) },
        kind,
        value,
        visible,
        rerender: false,
    }
}

struct Builder<'a> {
    node: &'a Value,
    prefix: &'a str,
    out: Vec<Field>,
}

impl Builder<'_> {
    fn add(&mut self, key: &str, label: &str, desc: &str, kind: Kind, visible: bool) -> &mut Field {
        let full = if matches!(key, "name" | "autostart" | "auto_restart") {
            key.to_string()
        } else {
            format!("{}.{key}", self.prefix)
        };
        let value = match full.split_once('.') {
            Some((a, b)) => self.node[a][b].clone(),
            None => self.node[key].clone(),
        };
        self.out.push(field(&full, label, desc, kind, value, visible));
        self.out.last_mut().unwrap()
    }

    fn push(&mut self, f: Field) -> &mut Field {
        self.out.push(f);
        self.out.last_mut().unwrap()
    }
}

/// A block's schedule fields (`schedule.*`): the days, then the times when it is on (cards and switches: on / off
/// at; groups: members by time)
fn schedule_fields(node: &Value, on: &str, off: &str, slots: bool, visible: bool) -> Vec<Field> {
    let sc = &node["schedule"];
    let days = sc["days"].as_str().unwrap_or("");
    let set = visible && !days.is_empty();
    let mut out = vec![field("", "Schedule", "", Kind::Heading, json!(null), visible)];
    let mut d = field(
        "schedule.days",
        "On these days",
        "Uses this PC's clock; checked every minute while RouteDock runs",
        choice(&[
            ("", tr("Off")),
            ("all", tr("Every day")),
            ("weekdays", tr("Weekdays (Mon–Fri)")),
            ("weekend", tr("Weekend (Sat, Sun)")),
        ]),
        json!(days),
        visible,
    );
    d.rerender = true;
    out.push(d);
    if slots {
        out.push(field(
            "schedule.slots",
            "Members by time",
            "HH:MM and a member's name, separated by commas, e.g. 08:00 Work, 18:00 Home",
            Kind::Text,
            sc["slots"].clone(),
            set,
        ));
    } else {
        out.push(field(
            "schedule.on",
            on,
            "HH:MM, e.g. 09:00. Empty = not at a set time",
            Kind::Text,
            sc["on"].clone(),
            set,
        ));
        out.push(field("schedule.off", off, "HH:MM, e.g. 18:00", Kind::Text, sc["off"].clone(), set));
    }
    out
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}

fn name_of(g: &Obj, id: &str) -> String {
    graph::find(g, id).map(|(_, n)| s(n, "name").to_string()).unwrap_or_default()
}

/// "Wireless #3" / "Pass-through · lane 2" for a pass-through input lane (Python `lane_label`)
fn lane_choices(g: &Obj) -> Vec<(String, String)> {
    let mut out = vec![];
    for r in g.get("relays").and_then(Value::as_array).into_iter().flatten() {
        if r.get("broken").is_some_and(|b| !b.is_null()) {
            continue;
        }
        for (i, x) in r["inputs"].as_array().into_iter().flatten().enumerate() {
            let label = if r["wireless"] == json!(true) {
                tr("Wireless {name}").replace("{name}", &format!("#{}", r["number"].as_i64().unwrap_or(0)))
            } else {
                tr("{name} · lane {n}").replace("{name}", s(r, "name")).replace("{n}", &(i + 1).to_string())
            };
            out.push((s(x, "id").to_string(), label));
        }
    }
    out
}

fn list<'a>(g: &'a Obj, key: &str) -> impl Iterator<Item = &'a Value> {
    g.get(key).and_then(Value::as_array).into_iter().flatten()
}

/// where an inbound block can send its traffic (Python `_after_fill`)
fn inbound_targets(g: &Obj, own: &str) -> Kind {
    let mut o = vec![(String::new(), tr("(not connected)"))];
    o.extend(list(g, "outbounds").map(|x| (s(x, "id").into(), s(x, "name").into())));
    o.extend(list(g, "routers").map(|x| (s(x, "id").into(), tr("Router {name}").replace("{name}", s(x, "name")))));
    o.extend(
        list(g, "inbounds")
            .filter(|x| s(x, "id") != own)
            .map(|x| (s(x, "id").into(), tr("relay → {name}").replace("{name}", s(x, "name")))),
    );
    o.extend(lane_choices(g));
    Kind::Choice(o)
}

/// where a router output or a pass-through output can go: outbound blocks, other routers, pass-through lanes
fn router_targets(g: &Obj, own: &str) -> Kind {
    let mut o = vec![(String::new(), tr("(not connected)"))];
    o.extend(list(g, "outbounds").map(|x| (s(x, "id").into(), s(x, "name").into())));
    o.extend(
        list(g, "routers")
            .filter(|x| s(x, "id") != own)
            .map(|x| (s(x, "id").into(), tr("Router {name}").replace("{name}", s(x, "name")))),
    );
    o.extend(lane_choices(g).into_iter().filter(|(id, _)| {
        !own.is_empty()
            && !graph::find(g, own)
                .is_some_and(|(_, n)| n["inputs"].as_array().is_some_and(|a| a.iter().any(|x| x["id"] == json!(id))))
    }));
    Kind::Choice(o)
}

fn inbound_types() -> Kind {
    choice(&[
        ("socks5", "SOCKS5".into()),
        ("socks4", "SOCKS4".into()),
        ("http", "HTTP".into()),
        ("https", "HTTPS".into()),
        ("mixed", "SOCKS5 + HTTP".into()),
        ("shadowsocks", "Shadowsocks".into()),
        ("hysteria2", "Hysteria2".into()),
        ("vless", "VLESS".into()),
        ("vmess", "VMess".into()),
        ("trojan", "Trojan".into()),
        ("tuic", "TUIC".into()),
        ("anytls", "AnyTLS".into()),
        ("wireguard", "WireGuard".into()),
        ("openvpn", "OpenVPN".into()),
        ("forward", tr("Port forward")),
        ("tun", "TUN".into()),
        ("dns", tr("DNS server")),
    ])
}

fn outbound_types() -> Kind {
    let types = [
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
    Kind::Choice(types.iter().map(|t| (t.to_string(), graph::outbound_label(t))).collect())
}

fn ss_methods() -> Kind {
    plain(&crate::checks::SS_METHODS.iter().map(|m| m.0).collect::<Vec<_>>())
}

/// the keys a card can set for itself instead of the global settings (Python `OVERRIDABLE`)
pub const OVERRIDABLE: [(&str, &str, &str); 7] = [
    ("allowed_domains", "Allowed domains", "Comma separated · * = all · *.example.com = including subdomains"),
    ("block_private", "Block private network destinations", "Refuse connections to loopback and private IPs"),
    ("timeout", "Idle timeout (s)", ""),
    ("log_connections", "Log connections", ""),
    ("log_close", "Log connection close details", ""),
    (
        "dns_server",
        "DNS server",
        "Empty = the PC's DNS. Otherwise 1.1.1.1 (UDP), tcp://, tls:// (DoT), https://…/dns-query (DoH), quic:// or h3://. Used where RouteDock looks names up itself (Direct, IP rules, TUN, VPN server and DNS server cards). Needs the sing-box engine",
    ),
    // (several servers in the same field: the extra ones go to dns_extra)
    (
        "dns_via_outbound",
        "DNS through the outbound",
        "The card's own lookups go out through its outbound instead of leaving this PC directly (needs a DNS server above)",
    ),
];

fn peers(ib: &Value) -> Vec<Value> {
    match serde_json::from_str::<Value>(if s(ib, "wg_peers").is_empty() { "[]" } else { s(ib, "wg_peers") }) {
        Ok(Value::Array(a)) => a.into_iter().filter(|x| x.is_object() && x["public_key"].is_string()).collect(),
        _ => vec![],
    }
}

/// The fields of an inbound block (a card).
pub fn inbound_form(g: &Obj, glob: &Map<String, Value>, node: &Value) -> Vec<Field> {
    let ib = &node["inbound"];
    let it = ib["type"].as_str().unwrap_or("socks5");
    let can_auth = crate::config::AUTH_INBOUND_TYPES.contains(&it);
    let auth = ib["auth_enabled"] == json!(true);
    let mut b = Builder { node, prefix: "inbound", out: vec![] };
    b.add("name", "Name", "", Kind::Text, true);
    b.add("autostart", "Start with the app", "Starts this card when RouteDock starts", Kind::Bool, true);
    b.add("auto_restart", "Restart automatically", "If it stops on its own or fails to start (engine exit, port busy), try again after 3 s, then less often up to every minute", Kind::Bool, true);
    for f in schedule_fields(node, "Start at", "Stop at", false, true) {
        b.push(f);
    }
    b.push(field("", "Monthly limit", "", Kind::Heading, json!(null), true));
    b.add(
        "limit_gb",
        "GB per month",
        "Download and upload together, counted from the 1st of the month by this PC's clock. 0 = no limit",
        Kind::Int { min: 0, max: 1_000_000 },
        true,
    )
    .rerender = true;
    b.add(
        "limit_action",
        "When it is reached",
        "",
        choice(&[("notify", tr("Notify")), ("stop", tr("Notify and stop the card"))]),
        ib["limit_gb"].as_i64().unwrap_or(0) > 0,
    );
    b.push(field("", "Inbound (how this PC accepts connections)", "", Kind::Heading, json!(null), true));
    b.add("type", "Protocol", "", inbound_types(), true).rerender = true;
    address_fields(
        &mut b,
        "host",
        ("Listen address", "127.0.0.1 = this PC only, 0.0.0.0 = allow other PCs (check authentication and firewall)"),
        [("127.0.0.1", "This PC only"), ("0.0.0.0", "Every network")]
            .map(|(ip, label)| (ip.to_string(), format!("{} · {ip}", tr(label))))
            .to_vec(),
        |i| i.ip.clone(),
        it != "tun" && it != "wireguard",
    );
    b.add("port", "Port", "", Kind::Int { min: 1, max: 65535 }, it != "tun");
    b.push(field("port.check", "Check availability", "", Kind::Button, json!(null), it != "tun"));
    b.add(
        "tun_stack",
        "Network stack",
        "How sing-box handles the captured packets. Try another one if some apps misbehave",
        choice(&[("mixed", tr("mixed (recommended)")), ("system", "system".into()), ("gvisor", "gvisor".into())]),
        it == "tun",
    );
    b.add(
        "tun_strict_route",
        "Strict route",
        "Also stops traffic that tries to go around the TUN. Can break IPv6 on Windows; leave off unless needed",
        Kind::Bool,
        it == "tun",
    );
    b.add("tun_fakeip", "Fake-IP DNS", "Apps get placeholder addresses (198.18.x.x) at once and the real name is looked up where the traffic leaves (e.g. at the VPN server), so names do not leak to the local network. Needs the sing-box engine", Kind::Bool, it == "tun");
    b.push(field(
        "",
        "DNS server",
        "Other devices (or this PC) use this address as their DNS server. Link the card to a DNS block for its servers, rules and records; without one this PC's DNS answers. Port 53 is the usual one.",
        Kind::Heading,
        json!(null),
        it == "dns",
    ));
    b.add("fwd_host", "Forward to", "Every connection to this port goes to this address, through the outbound below (e.g. a remote desktop or SSH server behind the VPN)", Kind::Text, it == "forward");
    b.add("fwd_port", "Port", "", Kind::Int { min: 0, max: 65535 }, it == "forward");
    b.add(
        "fwd_network",
        "Protocol",
        "",
        choice(&[("tcp", "TCP".into()), ("udp", "UDP".into()), ("both", "TCP + UDP".into())]),
        it == "forward",
    );
    b.add(
        "sniff",
        "Detect site names",
        "Reads the site name from the start of each connection (TLS, HTTP, QUIC), so domain rules and allowed domains also work for apps that connect by IP address",
        Kind::Bool,
        !matches!(it, "tun" | "dns"),
    );
    b.add(
        "pac_port",
        "PAC file port",
        "While the card runs, http://<card address>:<this port>/proxy.pac tells browsers and phones set to automatic proxy to use this card (local addresses go direct). 0 = off",
        Kind::Int { min: 0, max: 65535 },
        crate::pac::PAC_TYPES.contains(&it),
    );
    // WireGuard server: key, network, devices
    let wg = it == "wireguard";
    b.add("wg_private_key", "Server private key", "Generated automatically. Keep it secret", Kind::Secret, wg);
    b.push(field("gen.inbound.wg_private_key", "Generate", "", Kind::Button, json!(null), wg));
    b.add("wg_address", "Tunnel network", "Devices get addresses from this network", Kind::Text, wg);
    endpoint_fields(&mut b, "wg_endpoint", wg);
    let devices = peers(ib);
    b.push(field(
        "",
        "Devices",
        "Each phone or PC gets its own key. Copy or save its config and import it in the WireGuard app on that device",
        Kind::Heading,
        json!(null),
        wg,
    ));
    for (i, p) in devices.iter().enumerate() {
        let buttons = vec![
            (format!("wgdev.conf.{i}"), tr("Copy config")),
            (format!("wgdev.qr.{i}"), tr("QR code")),
            (format!("wgdev.save.{i}"), tr("Save .conf")),
            (format!("wgdev.del.{i}"), tr("Remove")),
        ];
        let name = p.get("name").map_or_else(|| "?".to_string(), crate::singbox::compile::py_str);
        b.push(Field {
            key: format!("wgdev.{i}"),
            label: name,
            desc: String::new(),
            kind: Kind::Item(buttons),
            value: p["address"].clone(),
            visible: wg,
            rerender: false,
        });
    }
    b.push(field("wg_new_name", "Add device", "", Kind::Text, json!(""), wg));
    b.push(field("wgdev.add", "Add", "", Kind::Button, json!(null), wg));
    // OpenVPN server: transport, network, devices
    let ovpn = it == "openvpn";
    b.add(
        "ovpn_network",
        "Transport",
        "UDP is faster. TCP gets through networks that block UDP. Devices need a new .ovpn file after a change here, of the port or of the address",
        choice(&[("udp", "UDP".into()), ("tcp", "TCP".into())]),
        ovpn,
    );
    b.add(
        "ovpn_address",
        "Tunnel network",
        "Devices get addresses from this network, in the order they connect",
        Kind::Text,
        ovpn,
    );
    endpoint_fields(&mut b, "ovpn_endpoint", ovpn);
    b.add(
        "ovpn_ipv6",
        "IPv6 of the devices",
        "Refuse: sites open over IPv4, and no IPv6 leaves the device outside the VPN. Allow: sites are reached over IPv6 too. Allow it only when the exit has IPv6 (Direct: this PC's internet), or sites may not open",
        choice(&[("refuse", tr("Refuse")), ("allow", tr("Allow"))]),
        ovpn,
    );
    b.push(field(
        "",
        "Devices",
        "Each phone or PC gets its own certificate. Save its .ovpn file and open it in the OpenVPN app on that device. The file is the key to this VPN: do not share it. A removed device can no longer connect",
        Kind::Heading,
        json!(null),
        ovpn,
    ));
    for (i, d) in crate::ovpn::devices(ib).iter().enumerate() {
        b.push(Field {
            key: format!("ovdev.{i}"),
            label: s(d, "name").to_string(),
            desc: String::new(),
            kind: Kind::Item(vec![
                (format!("ovdev.save.{i}"), tr("Save .ovpn")),
                (format!("ovdev.conf.{i}"), tr("Copy config")),
                (format!("ovdev.del.{i}"), tr("Remove")),
            ]),
            value: json!(""),
            visible: ovpn,
            rerender: false,
        });
    }
    b.push(field("ov_new_name", "Add device", "", Kind::Text, json!(""), ovpn));
    b.push(field("ovdev.add", "Add", "", Kind::Button, json!(null), ovpn));
    // accounts and secrets
    b.add("auth_enabled", "User authentication", "", Kind::Bool, can_auth).rerender = true;
    b.add("username", "Account", "", Kind::Text, can_auth && auth);
    b.add("password", "Password", "", Kind::Secret, can_auth && auth);
    // a VLESS / VMess / Trojan / TUIC / AnyTLS server
    let srv = matches!(it, "vless" | "vmess" | "trojan" | "tuic" | "anytls");
    let sec = s(ib, "srv_security");
    let reality = it == "vless" && sec == "reality";
    b.add(
        "srv_security",
        "Protection",
        "TLS: a certificate (below). REALITY: borrows a real site's handshake, no certificate needed. None: only inside another tunnel",
        if it == "vless" {
            choice(&[("tls", "TLS".into()), ("reality", "REALITY".into()), ("none", tr("None"))])
        } else {
            choice(&[("tls", "TLS".into()), ("none", tr("None"))])
        },
        matches!(it, "vless" | "vmess"),
    )
    .rerender = true;
    b.add("srv_uuid", "User UUID", "Clients log in with it", Kind::Text, matches!(it, "vless" | "vmess" | "tuic"));
    b.push(field(
        "gen.inbound.srv_uuid",
        "Generate",
        "",
        Kind::Button,
        json!(null),
        matches!(it, "vless" | "vmess" | "tuic"),
    ));
    b.add(
        "srv_password",
        "Password",
        "Clients log in with it",
        Kind::Secret,
        matches!(it, "trojan" | "tuic" | "anytls"),
    );
    b.push(field(
        "gen.inbound.srv_password",
        "Generate",
        "",
        Kind::Button,
        json!(null),
        matches!(it, "trojan" | "tuic" | "anytls"),
    ));
    b.add(
        "srv_flow",
        "Flow",
        "xtls-rprx-vision: less TLS-in-TLS fingerprinting. Clients need the same",
        choice(&[("", tr("None")), ("xtls-rprx-vision", "xtls-rprx-vision".into())]),
        it == "vless" && sec != "none",
    );
    b.add(
        "reality_handshake",
        "Borrowed site",
        "A real HTTPS site (host:port) whose handshake the server shows to anyone else; clients use its name as their SNI",
        Kind::Text,
        reality,
    );
    b.add("reality_private_key", "REALITY private key", "", Kind::Secret, reality);
    b.push(field("gen.inbound.reality_private_key", "Generate", "", Kind::Button, json!(null), reality));
    b.add("reality_public_key", "REALITY public key", "Clients need this one", Kind::Info, reality);
    b.add("reality_short_id", "Short ID", "0-16 hex digits; clients need the same", Kind::Text, reality);
    let _ = srv;
    let tls_files = crate::config::inbound_uses_cert(ib);
    b.add(
        "tls_cert",
        "TLS certificate",
        "PEM format. If empty, a self-signed certificate is generated (clients must skip certificate verification)",
        Kind::Text,
        tls_files,
    );
    b.push(field("ui.browse.inbound.tls_cert", "Browse", "", Kind::Button, json!(null), tls_files));
    b.add("tls_key", "TLS private key", "", Kind::Text, tls_files);
    b.push(field("ui.browse.inbound.tls_key", "Browse", "", Kind::Button, json!(null), tls_files));
    b.add("ss_method", "Cipher", "Must match the client", ss_methods(), it == "shadowsocks").rerender = true;
    b.add(
        "ss_password",
        "Shadowsocks password",
        "2022 ciphers use a base64 key. After a change of the cipher a new one is made when the old one does not fit",
        Kind::Secret,
        it == "shadowsocks",
    );
    b.push(field("gen.inbound.ss_password", "Generate", "", Kind::Button, json!(null), it == "shadowsocks"));
    b.add(
        "mux_accept",
        "Accept multiplex",
        "Clients may carry many connections inside one (smux, yamux, h2mux; TCP Brutal too)",
        Kind::Bool,
        it == "shadowsocks",
    );
    b.add("hy2_password", "Hysteria2 password", "At least 8 characters", Kind::Secret, it == "hysteria2");
    b.push(field("gen.inbound.hy2_password", "Generate", "", Kind::Button, json!(null), it == "hysteria2"));
    b.add(
        "hy2_obfs_password",
        "Salamander obfuscation",
        "Makes the traffic look like random data. Clients need the same password. Needs the sing-box engine",
        Kind::Secret,
        it == "hysteria2",
    );
    b.add(
        "hy2_up_mbps",
        "Upload limit (Mbps)",
        "Upper limit per client. 0 = no limit",
        Kind::Int { min: 0, max: 100000 },
        it == "hysteria2",
    );
    b.add("hy2_down_mbps", "Download limit (Mbps)", "", Kind::Int { min: 0, max: 100000 }, it == "hysteria2");
    // where it goes
    b.push(field("", "Connect to", "", Kind::Heading, json!(null), true));
    let id = s(node, "id");
    b.push(field(
        "target",
        "Outbound block",
        "Where this inbound sends its traffic. Choosing another inbound relays into it. Also editable on the canvas.",
        inbound_targets(g, id),
        json!(node["target"].as_str().unwrap_or("")),
        true,
    ));
    // this card's own settings instead of the global ones
    b.push(field("", "Check connection", "", Kind::Heading, json!(null), true));
    b.push(field("probe", "Check connection", "Tests the current, unsaved settings: connects to an HTTPS site through the outbound and checks that the inbound port can be opened (including the certificate).", Kind::Button, json!(null), true));
    b.push(field("", "Settings for this card only", "", Kind::Heading, json!(null), true));
    let usual = crate::config::global_defaults();
    for (key, label, desc) in OVERRIDABLE {
        let own = &node["overrides"][key];
        let follow = own.is_null();
        let global = glob.get(key).cloned().unwrap_or_else(|| usual[key].clone());
        let text = |v: &Value, extra: &Value| match key {
            "allowed_domains" => v
                .as_array()
                .map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "))
                .unwrap_or_default(),
            // the main DNS server and the extra ones (they race it) in one field
            "dns_server" => crate::config::dns_list_text(v.as_str().unwrap_or(""), extra),
            _ => v.as_i64().map(|n| n.to_string()).unwrap_or_default(),
        };
        let use_global = |v: &str| tr("Use global ({value})").replace("{value}", v);
        // on or off: one list says it all (a switch "use global" that is on reads like the setting being on)
        if !matches!(key, "allowed_domains" | "timeout" | "dns_server") {
            let word = |on: bool| tr(if on { "Switched on" } else { "Switched off" });
            let o = vec![
                (String::new(), use_global(&word(global == json!(true)))),
                ("true".to_string(), word(true)),
                ("false".to_string(), word(false)),
            ];
            let now = own.as_bool().map(|b| b.to_string()).unwrap_or_default();
            b.push(field(&format!("own.{key}"), label, desc, Kind::Choice(o), json!(now), true));
            continue;
        }
        let of_all = text(&global, glob.get("dns_extra").unwrap_or(&Value::Null));
        let shown = if of_all.is_empty() { tr("this PC's DNS") } else { of_all.clone() };
        let o = vec![("true".to_string(), use_global(&shown)), ("false".to_string(), tr("Own value"))];
        let f = b.push(field(&format!("follow.{key}"), label, desc, Kind::Choice(o), json!(follow.to_string()), true));
        f.rerender = true;
        if key == "dns_server" {
            f.desc = format!(
                "{} {}",
                f.desc,
                tr("Several servers (separated by commas): all are asked at once and the first answer is used.")
            );
        }
        let value = if follow { of_all } else { text(own, &node["overrides"]["dns_extra"]) };
        let (kind, value) = match value.parse::<i64>() {
            Ok(n) if key == "timeout" => (Kind::Int { min: 10, max: 86400 }, json!(n)),
            _ => (Kind::Text, json!(value)),
        };
        b.push(field(&format!("overrides.{key}"), label, "", kind, value, !follow));
    }
    b.out
}

/// The fields of an outbound block.
pub fn outbound_form(g: &Obj, node: &Value) -> Vec<Field> {
    let ob = &node["outbound"];
    let st = |k: &str| ob[k].as_str().unwrap_or("").to_string();
    let ot = st("type");
    let ot = ot.as_str();
    let sec = st("security");
    let remote = !matches!(ot, "direct" | "block" | "subscription" | "group");
    let tls = matches!(ot, "https" | "hysteria2" | "hysteria" | "trojan" | "anytls" | "tuic")
        || (matches!(ot, "vless" | "vmess") && sec != "none");
    let has_via = node["via"].is_string() && !matches!(ot, "direct" | "hysteria2" | "hysteria" | "block");
    let fp = (matches!(ot, "vless" | "vmess" | "trojan") && sec != "none") || matches!(ot, "tuic" | "anytls");
    let tr_kind = st("transport");
    let gm = st("group_mode");
    let id = s(node, "id");
    let members: Vec<String> =
        node["members"].as_array().into_iter().flatten().filter_map(|m| m.as_str().map(String::from)).collect();
    let mut b = Builder { node, prefix: "outbound", out: vec![] };
    b.add("name", "Name", "", Kind::Text, true);
    b.add(
        "type",
        "Type",
        "Direct = connect straight from this PC. The others go through another proxy/server",
        outbound_types(),
        true,
    )
    .rerender = true;
    b.push(field("link.paste", "Paste share link", "", Kind::Button, json!(null), true));
    // a Block exit: how it refuses (the explanation of the way chosen), with a way's own setting
    let method = ob["block_method"].as_str().unwrap_or("reject");
    let mut f = field(
        "outbound.block_method",
        "How to refuse",
        "",
        grouped(&[
            (
                "Connection",
                &[
                    ("reject", "Refuse (reset / unreachable)"),
                    ("drop", "Drop (no answer)"),
                    ("fin", "Close (TCP FIN)"),
                    ("tarpit", "Hold open (tarpit)"),
                ],
            ),
            (
                "DNS (TUN and VPN server cards)",
                &[("nxdomain", "No such name (NXDOMAIN)"), ("null_ip", "Null address (0.0.0.0)")],
            ),
            ("TLS", &[("tls_alert", "TLS alert"), ("cert", "Own certificate (certificate error)")]),
            ("HTTP", &[("http_status", "HTTP status code"), ("http_empty", "Empty page (200)")]),
        ]),
        json!(method),
        ot == "block",
    );
    f.desc = block_method_desc(method);
    f.rerender = true;
    b.push(f);
    b.push(field(
        "outbound.block_status",
        "Status code",
        "",
        Kind::Choice(crate::config::BLOCK_STATUSES.iter().map(|(c, r)| (c.to_string(), format!("{c} {r}"))).collect()),
        json!(ob["block_status"].as_u64().unwrap_or(403).to_string()),
        ot == "block" && method == "http_status",
    ));
    b.push(field(
        "outbound.block_alert",
        "TLS alert",
        "",
        choice(&[
            ("access_denied", format!("{} (49)", tr("Access denied"))),
            ("handshake_failure", format!("{} (40)", tr("Handshake failure"))),
            ("unrecognized_name", format!("{} (112)", tr("Unrecognized name"))),
            ("internal_error", format!("{} (80)", tr("Internal error"))),
        ]),
        json!(ob["block_alert"].as_str().unwrap_or("access_denied")),
        ot == "block" && method == "tls_alert",
    ));
    b.add("host", "Server address", "", Kind::Text, remote);
    b.add("port", "Port", "", Kind::Int { min: 0, max: 65535 }, remote);
    // through another block
    let mut vias = vec![(String::new(), tr("(directly)"))];
    vias.extend(
        list(g, "outbounds")
            .filter(|x| s(x, "id") != id && !matches!(x["outbound"]["type"].as_str(), Some("direct" | "group")))
            .map(|x| (s(x, "id").into(), s(x, "name").into())),
    );
    b.push(field("via", "Through", "Connect to this server through another outbound block (e.g. a tunnel through the company proxy). Also editable on the canvas.",
        Kind::Choice(vias), json!(node["via"].as_str().unwrap_or("")), !matches!(ot, "direct" | "hysteria2" | "hysteria" | "block" | "subscription" | "group"))).rerender = true;
    address_fields(
        &mut b,
        "bind",
        (
            "Source address",
            "Connect from this address of the PC. To always leave through the same network card or VPN, choose it in 'Network interface' instead: its address can change",
        ),
        vec![(String::new(), tr("Automatic"))],
        |i| i.ip.clone(),
        ot == "direct",
    );
    let iface_shown = !matches!(ot, "block" | "group") && !has_via;
    let iface_desc = "Leave through this network card, e.g. Tailscale, WireGuard, a VPN app or Wi-Fi, without changing the PC's routes. Needs the sing-box engine.";
    let f = b.add("interface", "Network interface", iface_desc, iface_choices(&st("interface")), iface_shown);
    f.rerender = true;
    // a Direct line VM: the warning under the field's description (wrapped, not in a box)
    if crate::bypass::Store::load().instances.is_empty() {
        f.desc = format!(
            "{}

{}",
            tr(iface_desc),
            tr("Direct line: make a VM in Settings > Direct line, then pick it here.")
        );
    }
    if crate::bypass::instance_of(&st("interface")).is_some() {
        f.desc = format!(
            "{}

{}",
            tr(iface_desc),
            tr(
                "This exit goes straight out through the network card, past any VPN, TUN or other app holding this PC's network: the sites it reaches and your internet provider see your real IP address, and a VPN's kill switch and DNS protection do not apply to it."
            )
        );
    }
    b.push(field("iface.refresh", "Refresh the list", "", Kind::Button, json!(null), iface_shown));
    b.push(field(
        "outbound.ip_version",
        "IP version",
        "Which addresses of a site it connects to. Automatic: now and then RouteDock measures each site over IPv4 and IPv6 through this exit and uses the faster one first (IPv4 until it knows; measured again when it fails or after a day)",
        choice(&[
            ("auto", tr("Automatic (measured per site)")),
            ("prefer_ipv4", tr("IPv4 first")),
            ("prefer_ipv6", tr("IPv6 first")),
            ("ipv4", tr("IPv4 only")),
            ("ipv6", tr("IPv6 only")),
        ]),
        json!(ob["ip_version"].as_str().unwrap_or("auto")),
        ot == "direct",
    ));
    let user_shown = matches!(ot, "http" | "https" | "socks4" | "socks5" | "ssh");
    b.add("username", if ot == "ssh" { "SSH user" } else { "Upstream proxy account" }, "", Kind::Text, user_shown);
    b.add(
        "password",
        "Password",
        if ot == "ssh" { "Empty when signing in with a private key" } else { "" },
        Kind::Secret,
        matches!(ot, "http" | "https" | "socks5" | "trojan" | "anytls" | "tuic" | "ssh"),
    );
    b.add(
        "ssh_private_key",
        "Private key",
        "Paste the key (-----BEGIN … PRIVATE KEY-----) or give the path of its file. Empty = password only",
        Kind::Secret,
        ot == "ssh",
    );
    b.add("ssh_key_passphrase", "Key passphrase", "Only for a key that has one", Kind::Secret, ot == "ssh");
    b.add(
        "ssh_host_key",
        "Server host key",
        "The server's public key line(s), e.g. ssh-ed25519 AAAA…, comma separated. Empty = any server is accepted, so a server in the middle could pretend to be yours",
        Kind::Text,
        ot == "ssh",
    );
    // subscription
    let servers: Vec<(String, String)> = crate::singbox::compile::servers_of(ob)
        .iter()
        .filter_map(|x| x["name"].as_str().map(|n| (n.to_string(), n.to_string())))
        .collect();
    let updated = ob["sub_updated"].as_i64().unwrap_or(0);
    let when = if updated > 0 { crate::log::local_minute(updated) } else { "-".into() };
    let mut desc =
        tr("{count} servers · updated {when}").replace("{count}", &servers.len().to_string()).replace("{when}", &when);
    // what the provider says of the plan (subscription-userinfo)
    let (used, total, expire) = (
        ob["sub_used"].as_i64().unwrap_or(0),
        ob["sub_total"].as_i64().unwrap_or(0),
        ob["sub_expire"].as_i64().unwrap_or(0),
    );
    if total > 0 {
        desc += " · ";
        desc += &tr("{used} of {total} used")
            .replace("{used}", &crate::log::fmt_size(used as f64))
            .replace("{total}", &crate::log::fmt_size(total as f64));
    }
    if expire > 0 {
        desc += " · ";
        desc += &tr("until {date}").replace("{date}", crate::log::local_minute(expire).get(..10).unwrap_or(""));
    }
    b.add("sub_url", "Subscription address", "", Kind::Secret, ot == "subscription").desc = desc;
    b.push(field("sub.update", "Update now", "", Kind::Button, json!(null), ot == "subscription"));
    b.add(
        "sub_mode",
        "Choose",
        "Fastest automatically measures the servers every few minutes and moves away from ones that stop working",
        choice(&[("auto", tr("Fastest automatically")), ("select", tr("Pick a server"))]),
        ot == "subscription",
    )
    .rerender = true;
    let servers = if servers.is_empty() { vec![(String::new(), tr("(no servers yet)"))] } else { servers };
    b.add("sub_selected", "Server", "", Kind::Choice(servers), ot == "subscription" && st("sub_mode") == "select");
    b.add(
        "sub_ua",
        "Fetch as",
        "Some providers send another server list to another app. Try Clash if the list comes back empty",
        choice(&[("", "RouteDock".into()), ("clash", "Clash".into()), ("v2rayn", "v2rayN".into())]),
        ot == "subscription",
    );
    b.add(
        "sub_interval",
        "Update every (hours)",
        "0 = only when you click 'Update now'",
        Kind::Int { min: 0, max: 720 },
        ot == "subscription",
    );
    // group: mode and members
    let grp = ot == "group";
    b.add("group_mode", "Choose", match gm.as_str() {
        "failover" => "Uses the first member that works; when it stops working, the next one. It stays there until that one fails too",
        "select" => "Uses the member you choose. Switch it here or from the block's right-click menu (running cards restart)",
        _ => "Uses the member that answers fastest, and moves away from members that stop working",
    }, choice(&[("auto", tr("Fastest automatically")), ("failover", tr("Failover in order")), ("select", tr("Manual (choose one)"))]), grp).rerender = true;
    b.add(
        "group_selected",
        "Member",
        "",
        Kind::Choice(members.iter().map(|m| (m.clone(), name_of(g, m))).collect()),
        grp && gm == "select",
    );
    for f in schedule_fields(node, "", "", true, grp && gm == "select") {
        b.push(f);
    }
    b.push(field("", "Members", "Outbound blocks this group uses, first one on top. You can also connect them on the canvas from the group's 'members' output.", Kind::Heading, json!(null), grp));
    for (i, m) in members.iter().enumerate() {
        let buttons = vec![
            (format!("member.up.{i}"), tr("Move up")),
            (format!("member.down.{i}"), tr("Move down")),
            (format!("member.del.{i}"), tr("Remove")),
        ];
        b.push(Field {
            key: format!("member.{i}"),
            label: format!("{}. {}", i + 1, name_of(g, m)),
            desc: String::new(),
            kind: Kind::Item(buttons),
            value: json!(""),
            visible: grp,
            rerender: false,
        });
    }
    let addable = addable_members(g, node);
    let first = addable.first().map_or(String::new(), |a| a.0.clone());
    b.push(field("member_new", "Add a member", "", Kind::Choice(addable), json!(first), grp));
    b.push(field("member.add", "Add", "", Kind::Button, json!(null), grp));
    b.add(
        "group_test_url",
        "Test address",
        "Each member is measured by loading this address through it",
        Kind::Text,
        grp && gm != "select",
    );
    b.add("group_interval", "Test interval (s)", "", Kind::Int { min: 10, max: 3600 }, grp && gm != "select");
    b.add(
        "group_tolerance",
        "Tolerance (ms)",
        "Switch only when another member is at least this much faster (avoids switching back and forth)",
        Kind::Int { min: 0, max: 5000 },
        grp && gm == "auto",
    );
    // VMess / VLESS / TUIC / Trojan
    b.add(
        "vmess_cipher",
        "Encryption",
        "Use what the server expects. alterId 0 = current servers (AEAD)",
        Kind::Choice(
            crate::checks::VMESS_CIPHERS
                .iter()
                .enumerate()
                .map(|(i, c)| (c.to_string(), if i == 0 { tr("auto (recommended)") } else { c.to_string() }))
                .collect(),
        ),
        ot == "vmess",
    );
    b.add("vmess_alter_id", "alterId", "", Kind::Int { min: 0, max: 65535 }, ot == "vmess");
    b.add("uuid", "User UUID", "", Kind::Text, matches!(ot, "vless" | "vmess" | "tuic"));
    let secs: Vec<(&str, String)> = if ot == "vmess" {
        vec![("none", tr("None")), ("tls", "TLS".into())]
    } else {
        vec![("none", tr("None")), ("tls", "TLS".into()), ("reality", "REALITY".into())]
    };
    b.add(
        "security",
        "Security",
        if ot == "vless" {
            "Use what the server is set up with (REALITY usually with xtls-rprx-vision)"
        } else {
            "Use what the server is set up with"
        },
        choice(&secs),
        matches!(ot, "vless" | "vmess"),
    )
    .rerender = true;
    b.add(
        "vless_flow",
        "Flow",
        "",
        choice(&[("", tr("(no flow)")), ("xtls-rprx-vision", "xtls-rprx-vision".into())]),
        ot == "vless",
    );
    b.add(
        "reality_public_key",
        "REALITY public key",
        "The server's public key and short ID. SNI = the site the server imitates",
        Kind::Text,
        ot == "vless" && sec == "reality",
    );
    b.add("reality_short_id", "Short ID", "", Kind::Text, ot == "vless" && sec == "reality");
    let fps = ["", "chrome", "firefox", "safari", "edge", "ios", "android", "random", "randomized"];
    b.add(
        "fingerprint",
        "Fingerprint",
        "Look like this browser's TLS (uTLS). Empty ALPN = default",
        Kind::Choice(
            fps.iter().map(|f| (f.to_string(), if f.is_empty() { tr("(none)") } else { f.to_string() })).collect(),
        ),
        fp && ot != "tuic",
    );
    b.add("alpn", "ALPN", "", Kind::Text, fp);
    b.add(
        "transport",
        "Transport",
        "WebSocket, HTTPUpgrade and gRPC are used behind CDNs. Then the path (the service name for gRPC) and the host name",
        choice(&crate::transport::KINDS.iter().map(|k| (k.0, k.1.to_string())).collect::<Vec<_>>()),
        matches!(ot, "vless" | "vmess" | "trojan"),
    )
    .rerender = true;
    let v2 = matches!(ot, "vless" | "vmess" | "trojan");
    let path = if tr_kind == "grpc" { "Service name" } else { "Path" };
    b.add("transport_path", path, "", Kind::Text, v2 && crate::transport::has_path(&tr_kind));
    b.add("transport_host", "Host name", "", Kind::Text, v2 && crate::transport::has_host(&tr_kind));
    b.add(
        "tuic_congestion",
        "Congestion control",
        "Use what the TUIC server expects",
        plain(&["bbr", "cubic", "new_reno"]),
        ot == "tuic",
    );
    b.add("tuic_udp_relay", "UDP relay", "", plain(&["native", "quic"]), ot == "tuic");
    // TLS
    b.add(
        "tls_verify",
        "Verify server certificate",
        "Turn off for servers with self-signed certificates (pinning the fingerprint is recommended)",
        Kind::Bool,
        tls && !(ot == "vless" && sec == "reality"),
    );
    b.add("sni", "SNI (server name)", "Servers that check the name (e.g. the official Hysteria2 server) refuse a wrong one. Connecting by IP? Click 'Detect from server'.", Kind::Text, tls);
    b.push(field(
        "sni.detect",
        "Detect from server",
        "Read the server's certificate and use its name",
        Kind::Button,
        json!(null),
        tls,
    ));
    let reality = ot == "vless" && sec == "reality";
    let quic = matches!(ot, "hysteria2" | "hysteria" | "tuic");
    b.add(
        "tls_fragment",
        "Split TLS handshake",
        "Splits the first TLS message so filters that read the site name in it miss it. Slightly slower to connect. Try TCP segments first",
        choice(&[
            ("", tr("Off")),
            ("packet", tr("TCP segments")),
            ("record", tr("TLS records")),
            ("both", tr("Both")),
        ]),
        tls && !quic && !reality,
    );
    b.add(
        "ech",
        "Encrypted Client Hello (ECH)",
        "Hides the site name in the TLS handshake. The server must support it. Empty config = look it up in the server name's DNS HTTPS record",
        Kind::Bool,
        tls && !reality,
    )
    .rerender = true;
    b.add(
        "ech_config",
        "ECH config",
        "base64 or PEM (-----BEGIN ECH CONFIGS-----)",
        Kind::Text,
        tls && !reality && ob["ech"] == json!(true),
    );
    b.add(
        "pin_sha256",
        "Pin certificate fingerprint",
        "If set, only a certificate with this fingerprint is accepted",
        Kind::Text,
        ot == "hysteria2",
    );
    // Shadowsocks / Hysteria2
    b.add("ss_method", "Cipher", "Must match the server", ss_methods(), ot == "shadowsocks");
    b.add("ss_password", "Shadowsocks password", "", Kind::Secret, ot == "shadowsocks");
    b.add(
        "ss_plugin",
        "Plugin",
        "Only if the server uses one. Options as in the link, e.g. obfs=http;obfs-host=example.com, or for ShadowTLS host=www.microsoft.com;password=...;version=3",
        choice(&[
            ("", tr("(none)")),
            ("obfs-local", "obfs (simple-obfs)".into()),
            ("v2ray-plugin", "v2ray-plugin".into()),
            ("shadow-tls", "ShadowTLS".into()),
        ]),
        ot == "shadowsocks",
    )
    .rerender = true;
    b.add("ss_plugin_opts", "Plugin options", "", Kind::Text, ot == "shadowsocks" && !st("ss_plugin").is_empty());
    // multiplex (sing-box's; the server must have it on too)
    let mux_ok = crate::singbox::compile::MUX_TYPES.contains(&ot);
    let mux_on = mux_ok && !st("mux").is_empty();
    b.add(
        "mux",
        "Multiplex",
        "Carries many connections inside a few to the server: fewer handshakes, faster page loads. The server must have the same multiplex on",
        choice(&[
            ("", tr("Off")),
            ("h2mux", "h2mux".into()),
            ("smux", "smux".into()),
            ("yamux", "yamux".into()),
        ]),
        mux_ok,
    )
    .rerender = true;
    b.add("mux_max_conns", "Connections at most", "0 = automatic", Kind::Int { min: 0, max: 64 }, mux_on);
    b.add("mux_padding", "Padding", "Hides the size of the traffic (the server must allow it)", Kind::Bool, mux_on);
    b.add(
        "mux_brutal_up",
        "TCP Brutal upload (Mbps)",
        "Sends at a fixed speed whatever the losses, for lines that drop packets. Set both to your line's real speeds; 0 = off. The server needs the Brutal kernel module (Linux)",
        Kind::Int { min: 0, max: 100000 },
        mux_on,
    );
    b.add("mux_brutal_down", "TCP Brutal download (Mbps)", "", Kind::Int { min: 0, max: 100000 }, mux_on);
    // (Hysteria 1 uses the same fields: its auth string, its obfs password, its speeds)
    let hy1 = ot == "hysteria";
    let hy = hy1 || ot == "hysteria2";
    b.add(
        "hy2_password",
        if hy1 { "Authentication (auth)" } else { "Hysteria2 password" },
        if hy1 { "Empty if the server asks for none" } else { "" },
        Kind::Secret,
        hy,
    );
    b.add(
        "hy2_obfs_password",
        if hy1 { "Obfuscation password" } else { "Salamander obfuscation" },
        if hy1 {
            "Only if the server uses it (obfs or obfsParam in the link)"
        } else {
            "Only if the server uses it (obfs-password in the link)"
        },
        Kind::Secret,
        hy,
    );
    b.add(
        "hy2_up_mbps",
        "Upload bandwidth (Mbps)",
        if hy1 {
            "Your real line speed: Hysteria 1 sends at the speed given here (both are needed)"
        } else {
            "Brutal: enter your real line speed to push through lossy networks. 0 = automatic (BBR)"
        },
        Kind::Int { min: 0, max: 100000 },
        hy,
    );
    b.add("hy2_down_mbps", "Download bandwidth (Mbps)", "", Kind::Int { min: 0, max: 100000 }, hy);
    b.add(
        "hy2_ports",
        "Port hopping",
        "Ports the server listens on, e.g. 20000-30000 or 443,5000-6000. Empty = off",
        Kind::Text,
        ot == "hysteria2",
    );
    b.add("hy2_hop_interval", "Port change interval (s)", "", Kind::Int { min: 5, max: 3600 }, ot == "hysteria2");
    // WireGuard
    let wg = ot == "wireguard";
    b.push(field(
        "ui.wg.import",
        "Import .conf…",
        "Fill everything in from a .conf file from your VPN provider or WireGuard server",
        Kind::Button,
        json!(null),
        wg,
    ));
    b.add("wg_private_key", "Private key", "", Kind::Secret, wg);
    b.push(field("gen.outbound.wg_private_key", "Generate", "", Kind::Button, json!(null), wg));
    b.push(field("wg_public", "Public key", "", Kind::Info, json!(crate::wg::public_of(&st("wg_private_key"))), wg));
    b.add(
        "wg_address",
        "Tunnel address",
        "This side's address inside the tunnel (Address in the .conf)",
        Kind::Text,
        wg,
    );
    b.add("wg_peer_public_key", "Server public key", "PublicKey of the [Peer]", Kind::Text, wg);
    b.add("wg_preshared_key", "Preshared key", "", Kind::Secret, wg);
    b.add(
        "wg_allowed_ips",
        "Allowed IPs",
        "Destinations sent into the tunnel. 0.0.0.0/0, ::/0 = everything",
        Kind::Text,
        wg,
    );
    b.add("wg_mtu", "MTU", "", Kind::Int { min: 576, max: 9200 }, wg);
    b.add(
        "wg_keepalive",
        "Keepalive (s)",
        "Keepalive 0 = off. 25 helps behind NAT",
        Kind::Int { min: 0, max: 3600 },
        wg,
    );
    b.push(field("", "Check connection", "", Kind::Heading, json!(null), true));
    b.push(field(
        "probe",
        "Check connection",
        "Tests the current, unsaved settings: connects to an HTTPS site through this outbound.",
        Kind::Button,
        json!(null),
        true,
    ));
    b.out
}

/// The fields of a router / IF block: its name, then per rule its name, conditions and target; the default.
pub fn router_form(g: &Obj, node: &Value) -> Vec<Field> {
    let id = s(node, "id");
    let is_if = node["style"] == json!("if");
    let switch = is_if && node["switch"] == json!(true);
    let targets = router_targets(g, id);
    let mut out = vec![field("name", "Name", "", Kind::Text, node["name"].clone(), true)];
    if is_if {
        out.push(field(
            "switch",
            "Manual switch",
            "No condition: switched on, everything goes to 'then'; off, to 'else' (a kill switch)",
            Kind::Bool,
            json!(node["switch"] == json!(true)),
            true,
        ));
        out.last_mut().unwrap().rerender = true;
        out.push(field("switch_on", "Switched on", "", Kind::Bool, json!(node["switch_on"] == json!(true)), switch));
        out.extend(schedule_fields(node, "Turn on at", "Turn off at", false, switch));
    }
    let advanced = ROUTER_ADVANCED.load(Ordering::Relaxed);
    // Simple / Advanced (Python's segmented switch above the rules); advanced shows the long note
    let mut view = field(
        "router_view",
        if is_if { "Condition" } else { "Rules (checked from the top; the first match wins)" },
        "",
        choice(&[("simple", tr("Simple")), ("advanced", tr("Advanced"))]),
        json!(if advanced { "advanced" } else { "simple" }),
        !switch,
    );
    if advanced {
        view.desc = tr(
            "Inside one rule, any one of the address conditions (domains, IPs, GeoIP, Geosite, private network) is enough; port and program must also match. Separate several values with commas. Program rules work for connections from this PC. GeoIP and Geosite data is downloaded once a day.",
        );
    }
    view.rerender = true;
    out.push(view);
    let rules: Vec<&Value> = node["rules"].as_array().into_iter().flatten().collect();
    for (i, r) in rules.iter().enumerate() {
        let base = format!("rules.{i}");
        let title = if is_if { "IF".to_string() } else { tr("Rule {n}").replace("{n}", &(i + 1).to_string()) };
        let buttons = if is_if {
            vec![]
        } else {
            vec![
                (format!("rule.up.{i}"), tr("Move up")),
                (format!("rule.down.{i}"), tr("Move down")),
                (format!("rule.del.{i}"), tr("Remove")),
            ]
        };
        out.push(Field {
            key: format!("rule.{i}"),
            label: title,
            desc: String::new(),
            kind: Kind::Item(buttons),
            value: json!(""),
            visible: true,
            rerender: false,
        });
        if !is_if {
            out.push(field(&format!("{base}.name"), "Name", "", Kind::Text, r["name"].clone(), true));
        }
        // (the cards are kept by id and shown by name)
        let text_of = |k: &str| {
            r["match"][k]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(|x| if k == "inbound" { card_name(g, x) } else { x.to_string() })
                        .collect::<Vec<_>>()
                        .join(", ")
                })
                .unwrap_or_default()
        };
        let private = json!(r["match"]["ip_private"] == json!(true));
        if advanced {
            for (k, label, example) in CONDS {
                out.push(Field {
                    key: format!("{base}.match.{k}"),
                    label: tr(label),
                    desc: cond_example(g, k, example),
                    kind: Kind::Text,
                    value: json!(text_of(k)),
                    visible: !switch,
                    rerender: false,
                });
                if k == "process_name" {
                    out.push(field(
                        &format!("ui.pick.{base}.match.process_name"),
                        "Choose...",
                        "",
                        Kind::Button,
                        json!(null),
                        !switch,
                    ));
                }
            }
            out.push(field(
                &format!("{base}.match.ip_private"),
                "Private network addresses",
                "",
                Kind::Bool,
                private,
                !switch,
            ));
        } else {
            // a row per condition in use, each with its remove button (Python `CondRow`)
            let used = simple_conds(r);
            for k in &used {
                if *k == "ip_private" {
                    out.push(field(
                        &format!("{base}.match.ip_private"),
                        "Private network addresses",
                        "LAN, loopback and other private IPs",
                        Kind::Bool,
                        private.clone(),
                        !switch,
                    ));
                } else {
                    let (_, label, example) = CONDS.iter().find(|c| c.0 == *k).copied().unwrap();
                    out.push(Field {
                        key: format!("{base}.match.{k}"),
                        label: tr(label),
                        desc: cond_example(g, k, example),
                        kind: Kind::Text,
                        value: json!(text_of(k)),
                        visible: !switch,
                        rerender: false,
                    });
                    if *k == "process_name" {
                        out.push(field(
                            &format!("ui.pick.{base}.match.process_name"),
                            "Choose...",
                            "",
                            Kind::Button,
                            json!(null),
                            !switch,
                        ));
                    }
                }
                out.push(field(
                    &format!("rule.cond.del.{i}.{k}"),
                    "Remove condition",
                    "",
                    Kind::Button,
                    json!(null),
                    !switch,
                ));
            }
            let free: Vec<(String, String)> = CONDS
                .iter()
                .filter(|c| !used.contains(&c.0))
                .map(|c| (c.0.to_string(), tr(c.1)))
                .chain(
                    (!used.contains(&"ip_private"))
                        .then(|| ("ip_private".to_string(), tr("Private network addresses"))),
                )
                .collect();
            if !free.is_empty() {
                let first = free[0].0.clone();
                out.push(field(
                    &format!("{base}.cond_new"),
                    "Add condition",
                    "One matching website / IP / country condition is enough; ports and programs must also match.",
                    Kind::Choice(free),
                    json!(first),
                    !switch,
                ));
                out.push(field(&format!("rule.cond.add.{i}"), "Add", "", Kind::Button, json!(null), !switch));
            }
        }
        out.push(field(
            &format!("{base}.target"),
            if is_if { "then" } else { "then →" },
            "",
            targets.clone(),
            json!(r["target"].as_str().unwrap_or("")),
            true,
        ));
    }
    if !is_if {
        let templates: Vec<(String, String)> =
            rule_templates().into_iter().enumerate().map(|(i, t)| (i.to_string(), t.0)).collect();
        out.push(field("rule_template", "Add rule", "", Kind::Choice(templates), json!("0"), true));
        out.push(field("rule.add", "Add", "", Kind::Button, json!(null), true));
    }
    out.push(field(
        "default",
        if is_if { "else" } else { "Default" },
        "Where traffic goes when no rule matches",
        targets,
        json!(node["default"].as_str().unwrap_or("")),
        true,
    ));
    out
}

/// The fields of a DNS block: its servers, rules and records (a list each, a row per item with its settings
/// under it), its lanes and where each goes, and the cards it answers for.
pub fn dns_form(g: &Obj, node: &Value) -> Vec<Field> {
    let id = s(node, "id");
    let d = &node["dns"];
    let lanes: Vec<&Value> = node["outputs"].as_array().into_iter().flatten().collect();
    let servers: Vec<&Value> = d["servers"].as_array().into_iter().flatten().collect();
    let mut out = vec![field("name", "Name", "", Kind::Text, node["name"].clone(), true)];
    // the cards whose lookups it answers
    let cards: Vec<String> = graph::dns_cards(g, id).iter().map(|c| name_of(g, c)).collect();
    let mut f = field("", "Answers for", "", Kind::Heading, json!(null), true);
    f.desc = if cards.is_empty() {
        tr(
            "No card yet: link a card (or a DNS server card) straight into it. Behind a router or an outbound it changes nothing.",
        )
    } else {
        format!(
            "{}\n{}",
            cards.join(", "),
            tr("Their lookups use this block instead of their DNS settings; their traffic passes straight through.")
        )
    };
    out.push(f);
    let row = |key: String, label: String, list: &str, i: usize, n: usize| {
        let mut buttons = vec![];
        if i > 0 {
            buttons.push((format!("dns.{list}.up.{i}"), tr("Move up")));
        }
        if i + 1 < n {
            buttons.push((format!("dns.{list}.down.{i}"), tr("Move down")));
        }
        buttons.push((format!("dns.{list}.del.{i}"), tr("Remove")));
        Field {
            key,
            label,
            desc: String::new(),
            kind: Kind::Item(buttons),
            value: json!(""),
            visible: true,
            rerender: false,
        }
    };
    // servers
    out.push(field(
        "",
        "Servers",
        "Where names are asked: 1.1.1.1, tcp://1.1.1.1, tls://dns.google, https://dns.google/dns-query, quic://dns.adguard-dns.com, or local (this PC's DNS). Without servers this PC's DNS answers.",
        Kind::Heading,
        json!(null),
        true,
    ));
    let mut vias = vec![(String::new(), tr("(directly)"))];
    vias.extend(
        list(g, "outbounds")
            .filter(|x| x["outbound"]["type"] != json!("block"))
            .map(|x| (s(x, "id").to_string(), s(x, "name").to_string())),
    );
    for (i, sv) in servers.iter().enumerate() {
        let base = format!("dns.servers.{i}");
        let label = match (s(sv, "name"), s(sv, "address")) {
            ("", "") => format!("{}. {}", i + 1, tr("this PC's DNS")),
            ("", a) => format!("{}. {a}", i + 1),
            (n, _) => format!("{}. {n}", i + 1),
        };
        out.push(row(format!("dns.server.{i}"), label, "servers", i, servers.len()));
        out.push(field(&format!("{base}.name"), "Name", "", Kind::Text, sv["name"].clone(), true));
        out.push(field(&format!("{base}.address"), "Address", "", Kind::Text, sv["address"].clone(), true));
        out.push(field(
            &format!("{base}.via"),
            "Through",
            "Ask it through an outbound block (e.g. the company DNS through the company VPN)",
            Kind::Choice(vias.clone()),
            json!(sv["via"].as_str().unwrap_or("")),
            true,
        ));
    }
    out.push(field("dns.add.servers", "Add server", "", Kind::Button, json!(null), true));
    let names: Vec<(String, String)> = servers
        .iter()
        .enumerate()
        .map(|(i, sv)| {
            let n = match (s(sv, "name"), s(sv, "address")) {
                ("", "") => tr("this PC's DNS"),
                ("", a) => a.to_string(),
                (n, _) => n.to_string(),
            };
            (s(sv, "id").to_string(), format!("{}. {n}", i + 1))
        })
        .collect();
    out.push(field(
        "dns.final",
        "Default server",
        "Answers what no rule or record takes",
        Kind::Choice(names.clone()),
        json!(d["final"].as_str().or(names.first().map(|n| n.0.as_str())).unwrap_or("")),
        servers.len() > 1,
    ));
    out.push(field(
        "dns.race",
        "Ask all servers at once",
        "The first real answer is used (the fastest server wins); otherwise the default server answers",
        Kind::Bool,
        json!(d["race"] == json!(true)),
        servers.len() > 1,
    ));
    out.push(field(
        "dns.strategy",
        "Addresses",
        "Which addresses lookups give",
        choice(&[
            ("", tr("IPv4 and IPv6")),
            ("ipv4_only", tr("IPv4 only")),
            ("ipv6_only", tr("IPv6 only")),
            ("prefer_ipv4", tr("IPv4 first")),
            ("prefer_ipv6", tr("IPv6 first")),
        ]),
        json!(d["strategy"].as_str().unwrap_or("")),
        true,
    ));
    // rules
    out.push(field(
        "",
        "Rules",
        "Checked from the top; the first match wins (records come first). Separate several values with commas.",
        Kind::Heading,
        json!(null),
        true,
    ));
    let rules: Vec<&Value> = d["rules"].as_array().into_iter().flatten().collect();
    for (i, r) in rules.iter().enumerate() {
        let base = format!("dns.rules.{i}");
        let name = s(r, "name");
        let label =
            if name.is_empty() { tr("Rule {n}").replace("{n}", &(i + 1).to_string()) } else { name.to_string() };
        out.push(row(format!("dns.rule.{i}"), label, "rules", i, rules.len()));
        out.push(field(&format!("{base}.name"), "Name", "", Kind::Text, r["name"].clone(), true));
        for k in crate::dns::MATCH_KEYS {
            let (_, label, example) = CONDS.iter().find(|c| c.0 == k).copied().unwrap();
            let text = r["match"][k]
                .as_array()
                .map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "))
                .unwrap_or_default();
            out.push(Field {
                key: format!("{base}.match.{k}"),
                label: tr(label),
                desc: example.into(),
                kind: Kind::Text,
                value: json!(text),
                visible: true,
                rerender: false,
            });
        }
        let mut f = field(
            &format!("{base}.action"),
            "Then",
            "",
            choice(&[
                ("server", tr("Ask a server")),
                ("nxdomain", tr("No such name (NXDOMAIN)")),
                ("null_ip", tr("Null address (0.0.0.0)")),
            ]),
            json!(s(r, "action")),
            true,
        );
        f.rerender = true;
        out.push(f);
        out.push(field(
            &format!("{base}.server"),
            "Server",
            "",
            Kind::Choice(names.clone()),
            json!(r["server"].as_str().unwrap_or("")),
            s(r, "action") == "server",
        ));
    }
    out.push(field("dns.add.rules", "Add rule", "", Kind::Button, json!(null), true));
    // records
    out.push(field(
        "",
        "Records",
        "Fixed answers, like a hosts file (nas.home → 192.168.0.10). *.dev.test takes the names under dev.test. They count for every connection of the card, also through a tunnel.",
        Kind::Heading,
        json!(null),
        true,
    ));
    let records: Vec<&Value> = d["records"].as_array().into_iter().flatten().collect();
    for (i, r) in records.iter().enumerate() {
        let base = format!("dns.records.{i}");
        let label = match s(r, "name") {
            "" => tr("Record {n}").replace("{n}", &(i + 1).to_string()),
            n => format!("{n}  {}  {}", s(r, "type"), s(r, "value")),
        };
        out.push(row(format!("dns.record.{i}"), label, "records", i, records.len()));
        out.push(field(&format!("{base}.name"), "Name", "nas.home, *.dev.test", Kind::Text, r["name"].clone(), true));
        out.push(field(&format!("{base}.type"), "Type", "", plain(&crate::dns::RECORD_TYPES), r["type"].clone(), true));
        out.push(field(&format!("{base}.value"), "Value", "", Kind::Text, r["value"].clone(), true));
    }
    out.push(field("dns.add.records", "Add record", "", Kind::Button, json!(null), true));
    // the lanes: traffic passes straight through
    out.push(field("", "Lanes", "One lane per card that passes it", Kind::Heading, json!(null), true));
    out.push(field(
        "lanes_in",
        "Lanes",
        "",
        Kind::Int { min: 1, max: graph::MAX_LANES as i64 },
        json!(lanes.len()),
        true,
    ));
    out.last_mut().unwrap().rerender = true;
    let targets = router_targets(g, id);
    for (k, o) in lanes.iter().enumerate() {
        let mut f =
            field(&format!("out.{k}.target"), "", "", targets.clone(), json!(o["target"].as_str().unwrap_or("")), true);
        f.label = tr("Output {n}").replace("{n}", &(k + 1).to_string());
        out.push(f);
    }
    out
}

/// The fields of a pass-through block (Python `RelaySection`): lanes, wiring and where each output goes; a
/// wireless pair: its titles and number.
pub fn relay_form(g: &Obj, node: &Value) -> Vec<Field> {
    if graph::is_dns(node) {
        return dns_form(g, node);
    }
    let id = s(node, "id");
    let wireless = node["wireless"] == json!(true);
    let routed = node["routed"] == json!(true);
    let ins: Vec<&Value> = node["inputs"].as_array().into_iter().flatten().collect();
    let outs: Vec<&Value> = node["outputs"].as_array().into_iter().flatten().collect();
    let mut out = vec![field(
        "name",
        "Name",
        if wireless { "The name above is the input block's title." } else { "" },
        Kind::Text,
        node["name"].clone(),
        true,
    )];
    if wireless {
        out.push(field("name_out", "Output block title", "", Kind::Text, node["name_out"].clone(), true));
        out.push(field("number", "Pair number", "", Kind::Int { min: 1, max: 999 }, node["number"].clone(), true));
    } else {
        out.push(field(
            "routed",
            "Wiring",
            "",
            choice(&[("false", tr("Straight")), ("true", tr("Routed (wire lanes freely)"))]),
            json!(routed.to_string()),
            true,
        ));
        out.last_mut().unwrap().rerender = true;
        out.push(field(
            "lanes_in",
            "Inputs",
            "",
            Kind::Int { min: 1, max: graph::MAX_LANES as i64 },
            json!(ins.len()),
            true,
        ));
        out.last_mut().unwrap().rerender = true;
        out.push(field(
            "lanes_out",
            "Outputs",
            "",
            Kind::Int { min: 1, max: graph::MAX_LANES as i64 },
            json!(outs.len()),
            routed,
        ));
        out.last_mut().unwrap().rerender = true;
        if routed {
            let mut wiring = vec![(String::new(), tr("(not wired)"))];
            wiring.extend(
                outs.iter()
                    .enumerate()
                    .map(|(k, o)| (s(o, "id").to_string(), tr("→ output {n}").replace("{n}", &(k + 1).to_string()))),
            );
            for (i, x) in ins.iter().enumerate() {
                out.push(field(
                    &format!("in.{i}.out"),
                    "",
                    "",
                    Kind::Choice(wiring.clone()),
                    json!(x["out"].as_str().unwrap_or("")),
                    true,
                ));
                out.last_mut().unwrap().label = tr("Input {n}").replace("{n}", &(i + 1).to_string());
            }
        }
    }
    if !wireless {
        // each lane: move it up / down, remove it (a straight block's lanes go in pairs)
        // a lane's row: its number, its name, and where it goes (an input lane of a routed block: which output)
        let lane_name = |l: &Value, k: usize| {
            let name = g.get("lane_names").and_then(|m| m.get(s(l, "id"))).and_then(Value::as_str);
            let out_of = |oid: &str| outs.iter().position(|o| s(o, "id") == oid);
            let goes = match l.get("out") {
                Some(Value::String(o)) if routed => {
                    out_of(o).map(|m| tr("→ output {n}").replace("{n}", &(m + 1).to_string()))
                }
                Some(_) if routed => Some(tr("(not wired)")),
                _ => {
                    // an output lane (or a straight lane: its output lane): the block behind it
                    let o: Option<&Value> = if l.get("target").is_some() { Some(l) } else { outs.get(k).copied() };
                    o.and_then(|o| o["target"].as_str()).map(|t| format!("→ {}", name_of(g, t)))
                }
            };
            let mut text = (k + 1).to_string();
            if let Some(n) = name {
                text = format!("{text}. {n}");
            }
            if let Some(gz) = goes {
                text = format!("{text}  {gz}");
            }
            text
        };
        let sides: Vec<(&str, &str, &Vec<&Value>)> = if routed {
            vec![("inputs", "Inputs", &ins), ("outputs", "Outputs", &outs)]
        } else {
            vec![("inputs", "Lanes", &ins)]
        };
        for (side, head, lanes) in sides {
            out.push(field("", head, "", Kind::Heading, json!(null), true));
            for (k, l) in lanes.iter().enumerate() {
                let mut buttons = vec![
                    (format!("lane.up.{side}.{k}"), tr("Move up")),
                    (format!("lane.down.{side}.{k}"), tr("Move down")),
                ];
                if lanes.len() > 1 {
                    buttons.push((format!("lane.del.{side}.{k}"), tr("Remove")));
                }
                out.push(Field {
                    key: format!("lane.{side}.{k}"),
                    label: lane_name(l, k),
                    desc: String::new(),
                    kind: Kind::Item(buttons),
                    value: json!(""),
                    visible: true,
                    rerender: false,
                });
            }
        }
    }
    let targets = router_targets(g, id);
    for (k, o) in outs.iter().enumerate() {
        let mut f =
            field(&format!("out.{k}.target"), "", "", targets.clone(), json!(o["target"].as_str().unwrap_or("")), true);
        f.label = tr("Output {n}").replace("{n}", &(k + 1).to_string());
        out.push(f);
    }
    out
}

/// A canvas group's settings: its name and the order of its ports (input ports on the left of its block, output
/// ports on the right, top first). Ports are added from the group's header.
pub fn group_form(g: &Obj, node: &Value) -> Vec<Field> {
    let mut out = vec![field("name", "Name", "", Kind::Text, node["name"].clone(), true)];
    for (side, head) in [("in", "Input ports"), ("out", "Output ports")] {
        let ports: Vec<String> =
            node["ports"][side].as_array().into_iter().flatten().filter_map(|p| p.as_str().map(String::from)).collect();
        out.push(field("", head, "", Kind::Heading, json!(null), true));
        if ports.is_empty() {
            out.push(Field {
                key: format!("gport.{side}.none"),
                label: tr("None yet: add one from the group's header"),
                desc: String::new(),
                kind: Kind::Item(vec![]),
                value: json!(""),
                visible: true,
                rerender: false,
            });
        }
        for (k, p) in ports.iter().enumerate() {
            let name = graph::find(g, p).and_then(|(_, n)| n["name"].as_str().map(String::from)).unwrap_or_default();
            out.push(Field {
                key: format!("gport.{side}.{k}"),
                label: format!("{}. {name}", k + 1),
                desc: String::new(),
                kind: Kind::Item(vec![
                    (format!("gport.up.{side}.{k}"), tr("Move up")),
                    (format!("gport.down.{side}.{k}"), tr("Move down")),
                    (format!("gport.del.{side}.{k}"), tr("Remove")),
                ]),
                value: json!(""),
                visible: true,
                rerender: false,
            });
        }
    }
    out
}

/// The editor fields of a block of the given kind.
pub fn form(g: &Obj, glob: &Map<String, Value>, kind: &str, node: &Value) -> Vec<Field> {
    match kind {
        "inbound" => inbound_form(g, glob, node),
        "outbound" => outbound_form(g, node),
        "router" => router_form(g, node),
        "group" => group_form(g, node),
        _ => relay_form(g, node),
    }
}

/// a typed value in the field's type (numbers from text boxes, booleans from switches)
fn typed(old: &Value, new: &Value) -> Value {
    match (old, new) {
        (Value::Number(_), Value::String(t)) => crate::py::int(t).map_or_else(|| old.clone(), |n| json!(n)),
        (Value::Bool(_), Value::String(t)) => json!(t == "true"),
        _ => new.clone(),
    }
}

fn opt_id(v: &Value) -> Value {
    match v.as_str() {
        Some(t) if !t.is_empty() => json!(t),
        _ => Value::Null,
    }
}

fn truth(v: &Value) -> bool {
    v == &json!(true) || v == &json!("true")
}

fn port_of(v: &Value) -> Option<i64> {
    v.as_i64().or_else(|| v.as_str().and_then(crate::py::int)).filter(|p| (0..=65535).contains(p))
}

/// The typed numbers that are none, or out of their field's range (`apply` keeps the old value or the nearest one).
pub fn number_errors(fields: &[Field], values: &Map<String, Value>) -> Vec<String> {
    let mut errs = vec![];
    for f in fields.iter().filter(|f| f.visible) {
        let (Kind::Int { min, max }, Some(v)) = (&f.kind, values.get(&f.key)) else { continue };
        let n = v.as_i64().or_else(|| v.as_str().and_then(crate::py::int));
        if !n.is_some_and(|n| (*min..=*max).contains(&n)) {
            errs.push(
                tr("{name}: enter a number from {min} to {max}")
                    .replace("{name}", &f.label)
                    .replace("{min}", &min.to_string())
                    .replace("{max}", &max.to_string()),
            );
        }
    }
    errs
}

/// A setting that no longer follows the global one starts from it: its value goes into `values` (as the window shows
/// it), unless one is there or the card has its own.
pub fn start_own(glob: &Map<String, Value>, node: &Value, values: &mut Map<String, Value>) {
    for k in ["allowed_domains", "timeout", "dns_server"] {
        let key = format!("overrides.{k}");
        let starts = values.get(&format!("follow.{k}")).is_some_and(|v| !truth(v));
        if !starts || !node["overrides"][k].is_null() || values.contains_key(&key) {
            continue;
        }
        let v = match (k, glob.get(k)) {
            ("allowed_domains", Some(Value::Array(a))) => {
                json!(a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "))
            }
            ("dns_server", v) => json!(crate::config::dns_list_text(
                v.and_then(Value::as_str).unwrap_or(""),
                glob.get("dns_extra").unwrap_or(&Value::Null)
            )),
            (_, Some(v)) => v.clone(),
            _ => continue,
        };
        values.insert(key, v);
    }
}

/// Python `graph.set_lane_count`: grow or shrink a side (straight blocks keep both sides equal)
pub fn set_lane_count(n: &mut Value, side: &str, count: usize) {
    let count = if n["wireless"] == json!(true) { 1 } else { count.clamp(1, graph::MAX_LANES) };
    let routed = n["routed"] == json!(true);
    let sides: Vec<&str> = if routed { vec![side] } else { vec!["inputs", "outputs"] };
    for sd in sides {
        let key = if sd == "inputs" { "out" } else { "target" };
        let arr = n[sd].as_array_mut().unwrap();
        while arr.len() < count {
            arr.push(Value::Object(graph::new_lane(key)));
        }
        arr.truncate(count);
    }
    let out_ids: Vec<Value> = n["outputs"].as_array().unwrap().iter().map(|o| o["id"].clone()).collect();
    let outs = n["outputs"].clone();
    for (i, x) in n["inputs"].as_array_mut().unwrap().iter_mut().enumerate() {
        if !routed {
            x["out"] = outs[i]["id"].clone();
        } else if !out_ids.contains(&x["out"]) {
            x["out"] = Value::Null;
        }
    }
    if !routed {
        let gaps: Vec<Value> = n["inputs"].as_array().unwrap().iter().map(|x| x["gap"].clone()).collect();
        for (o, gap) in n["outputs"].as_array_mut().unwrap().iter_mut().zip(gaps) {
            o["gap"] = gap;
        }
    }
}

/// The draft with the values typed so far put in (Python `collect`), validated like a loaded block; links stay.
pub fn apply(kind: &str, node: &Value, values: &Map<String, Value>) -> Value {
    let mut n = node.clone();
    let strip_keys = [
        "host",
        "tls_cert",
        "tls_key",
        "ss_password",
        "fwd_host",
        "wg_private_key",
        "wg_address",
        "wg_endpoint",
        "ovpn_endpoint",
        "sni",
        "pin_sha256",
        "hy2_ports",
        "bind",
        "interface",
        "group_test_url",
        "wg_peer_public_key",
        "wg_preshared_key",
        "wg_allowed_ips",
        "uuid",
        "reality_public_key",
        "reality_short_id",
        "alpn",
        "transport_path",
        "transport_host",
        "sub_url",
    ];
    let mut follows: Vec<(String, bool)> = vec![];
    let mut lanes: Vec<(&str, usize)> = vec![];
    for (key, v) in values {
        let parts: Vec<&str> = key.split('.').collect();
        match parts.as_slice() {
            ["name"] => n["name"] = json!(v.as_str().unwrap_or("").trim()),
            ["name_out"] => n["name_out"] = json!(crate::py::head(v.as_str().unwrap_or("").trim(), 60)),
            [k @ ("autostart" | "auto_restart" | "switch" | "switch_on")] => n[*k] = json!(truth(v)),
            ["schedule", k @ ("days" | "on" | "off" | "slots")] => {
                let text = v.as_str().unwrap_or("").trim().to_string();
                if !n["schedule"].is_object() {
                    n["schedule"] = json!({});
                }
                n["schedule"][*k] = json!(text);
                if *k == "days" && text.is_empty() {
                    n.as_object_mut().unwrap().remove("schedule");
                }
            }
            ["number"] => n["number"] = typed(&json!(0), v),
            ["routed"] => {
                let routed = truth(v);
                if routed != (n["routed"] == json!(true)) {
                    n["routed"] = json!(routed);
                    if !routed {
                        let k = n["inputs"].as_array().map_or(1, Vec::len);
                        if let Some(o) = n["outputs"].as_array_mut() {
                            o.truncate(k);
                        }
                    }
                }
            }
            ["router_view"] => ROUTER_ADVANCED.store(v.as_str() == Some("advanced"), Ordering::Relaxed),
            ["lanes_in"] => lanes.push(("inputs", typed(&json!(0), v).as_u64().unwrap_or(1) as usize)),
            ["lanes_out"] => lanes.push(("outputs", typed(&json!(0), v).as_u64().unwrap_or(1) as usize)),
            [k @ ("target" | "via" | "default")] => n[*k] = opt_id(v),
            ["in", i, "out"] => {
                if let Some(x) = i.parse::<usize>().ok().and_then(|i| n["inputs"].get_mut(i)) {
                    x["out"] = opt_id(v);
                }
            }
            ["out", i, "target"] => {
                if let Some(x) = i.parse::<usize>().ok().and_then(|i| n["outputs"].get_mut(i)) {
                    x["target"] = opt_id(v);
                }
            }
            ["outbound", "block_method"] => {
                let m = v.as_str().unwrap_or("");
                if crate::config::BLOCK_METHODS.contains(&m) {
                    n["outbound"]["block_method"] = json!(m);
                } else if let Some(o) = n["outbound"].as_object_mut() {
                    o.remove("block_method");
                }
            }
            ["outbound", "block_status"] => {
                let c =
                    v.as_str().and_then(|t| t.parse::<u16>().ok()).or(v.as_u64().and_then(|c| u16::try_from(c).ok()));
                match c.filter(|c| *c != 403 && crate::config::BLOCK_STATUSES.iter().any(|(s, _)| s == c)) {
                    Some(c) => n["outbound"]["block_status"] = json!(c),
                    None => {
                        if let Some(o) = n["outbound"].as_object_mut() {
                            o.remove("block_status");
                        }
                    }
                }
            }
            ["outbound", "ip_version"] => {
                let x = v.as_str().unwrap_or("");
                if crate::config::IP_VERSIONS[1..].contains(&x) {
                    n["outbound"]["ip_version"] = json!(x);
                } else if let Some(o) = n["outbound"].as_object_mut() {
                    o.remove("ip_version");
                }
            }
            ["outbound", "block_alert"] => {
                let a = v.as_str().unwrap_or("");
                if a != "access_denied" && crate::config::BLOCK_ALERTS.iter().any(|(n, _)| *n == a) {
                    n["outbound"]["block_alert"] = json!(a);
                } else if let Some(o) = n["outbound"].as_object_mut() {
                    o.remove("block_alert");
                }
            }
            // (with the address itself, below)
            [section, k] if k.strip_suffix("_from").is_some_and(|k| ADDRESSES.contains(&(section, k))) => {}
            // (a port that is none keeps the old one, not the usual one of the app; `number_errors` says so)
            ["inbound" | "outbound", "port"] if port_of(v).is_none() => {}
            [section @ ("inbound" | "outbound"), k] => {
                let mut v = typed(&n[*section][*k], v);
                if strip_keys.contains(k)
                    && let Some(t) = v.as_str()
                {
                    v = json!(crate::py::strip(t));
                }
                n[*section][*k] = v;
            }
            ["follow", k] => follows.push((k.to_string(), truth(v))),
            ["own", k] => {
                n["overrides"][*k] = match v.as_str() {
                    Some(t @ ("true" | "false")) => json!(t == "true"),
                    _ => Value::Null,
                }
            }
            ["overrides", k] => {
                let value = match *k {
                    "allowed_domains" => {
                        let items = crate::singbox::compile::split(v.as_str().unwrap_or(""));
                        if items.is_empty() { json!(["*"]) } else { json!(items) }
                    }
                    "timeout" => typed(&json!(0), v),
                    "dns_server" => {
                        let text = v.as_str().unwrap_or("");
                        match crate::config::parse_dns_list(text) {
                            Ok((main, extra)) => {
                                n["overrides"]["dns_extra"] = json!(extra);
                                json!(main)
                            }
                            // (kept as typed: the check names it)
                            Err(_) => {
                                n["overrides"]["dns_extra"] = json!([]);
                                json!(crate::py::strip(text))
                            }
                        }
                    }
                    _ => json!(truth(v)),
                };
                n["overrides"][*k] = value;
            }
            ["dns", k @ ("final" | "strategy")] => n["dns"][*k] = json!(v.as_str().unwrap_or("")),
            ["dns", "race"] => n["dns"]["race"] = json!(truth(v)),
            ["dns", list @ ("servers" | "rules" | "records"), i, rest @ ..] => {
                let Some(x) = i.parse::<usize>().ok().and_then(|i| n["dns"][*list].get_mut(i)) else { continue };
                match rest {
                    [k @ ("via" | "server")] => x[*k] = opt_id(v),
                    ["match", k] => x["match"][*k] = json!(crate::singbox::compile::split(v.as_str().unwrap_or(""))),
                    [k] => x[*k] = json!(v.as_str().unwrap_or("").trim()),
                    _ => {}
                }
            }
            ["rules", i, "name"] => {
                if let Some(r) = i.parse::<usize>().ok().and_then(|i| n["rules"].get_mut(i)) {
                    r["name"] = json!(v.as_str().unwrap_or("").trim());
                }
            }
            ["rules", i, "target"] => {
                if let Some(r) = i.parse::<usize>().ok().and_then(|i| n["rules"].get_mut(i)) {
                    r["target"] = opt_id(v);
                }
            }
            ["rules", i, "match", k] => {
                let Some(r) = i.parse::<usize>().ok().and_then(|i| n["rules"].get_mut(i)) else { continue };
                if *k == "ip_private" {
                    r["match"][*k] = json!(truth(v));
                } else {
                    r["match"][*k] = json!(crate::singbox::compile::split(v.as_str().unwrap_or("")));
                }
            }
            _ => {}
        }
    }
    for (section, k) in ADDRESSES {
        let before = s(&node[section], k);
        let typed = !in_list(k, before);
        let text = values.get(&format!("{section}.{k}")).and_then(Value::as_str).map(crate::py::strip);
        let from = match values.get(&format!("{section}.{k}_from")).and_then(Value::as_str) {
            Some(f) => f,
            // (only the box: emptied, it is still the box that counts)
            None if text.is_some() && typed => TYPED,
            None => continue,
        };
        n[section][k] = json!(match from {
            TYPED => match text.unwrap_or(if typed { before } else { "" }) {
                "" => crate::wg::UNTYPED,
                t => t,
            },
            f => f,
        });
    }
    // a card following the global value has null; switching "use global" off starts from the shown value
    for (k, follow) in follows {
        if follow {
            n["overrides"][&k] = Value::Null;
            if k == "dns_server" {
                n["overrides"]["dns_extra"] = Value::Null;
            }
        } else if n["overrides"][&k].is_null() {
            n["overrides"][&k] = values.get(&format!("overrides.{k}")).cloned().unwrap_or(json!(""));
            if k == "dns_server" && n["overrides"]["dns_extra"].is_null() {
                n["overrides"]["dns_extra"] = json!([]);
            }
        }
    }
    for (side, count) in lanes {
        set_lane_count(&mut n, side, count);
    }
    match kind {
        "group" => {
            n["name"] = json!(crate::py::head(crate::py::strip(n["name"].as_str().unwrap_or("")), 60));
            n
        }
        "inbound" => {
            let ib_type = s(&n["inbound"], "type").to_string();
            if !crate::config::AUTH_INBOUND_TYPES.contains(&ib_type.as_str()) {
                n["inbound"]["auth_enabled"] = json!(false);
            }
            let was = s(&node["inbound"], "type");
            let ib = &mut n["inbound"];
            // (a box left empty that is no longer shown)
            for (k, t, usual) in
                [("host", "", "127.0.0.1"), ("wg_endpoint", "wireguard", ""), ("ovpn_endpoint", "openvpn", "")]
            {
                let shown = if k == "host" { !matches!(ib_type.as_str(), "tun" | "wireguard") } else { ib_type == t };
                if !shown && s(ib, k) == crate::wg::UNTYPED {
                    ib[k] = json!(usual);
                }
            }
            // the key of a cipher that takes another kind, and the public key of the private one
            let method = s(ib, "ss_method").to_string();
            if ib_type == "shadowsocks"
                && method != s(&node["inbound"], "ss_method")
                && crate::checks::ss_key_error(&method, s(ib, "ss_password")).is_some()
            {
                ib["ss_password"] = json!(ss_password(&method));
            }
            if ib["reality_private_key"] != node["inbound"]["reality_private_key"] {
                ib["reality_public_key"] = json!(crate::wg::reality_public_of(s(ib, "reality_private_key")));
            }
            // another protocol: its keys and passwords are made at once, not when the editor opens again
            if ib_type != was {
                on_open("inbound", &mut n);
            }
            let target = n["target"].clone();
            let mut v = Value::Object(graph::validate_inbound_node(&n));
            v["target"] = target;
            v
        }
        "outbound" => {
            let ot = s(&n["outbound"], "type").to_string();
            if ot == "socks4" {
                n["outbound"]["password"] = json!("");
            }
            // (left empty, the box says so when saving)
            if ot != "direct" {
                n["outbound"]["bind"] = json!("");
            }
            if matches!(ot.as_str(), "block" | "group") {
                n["outbound"]["interface"] = json!("");
            }
            if ["direct", "hysteria2", "block", "subscription", "group"].contains(&ot.as_str()) {
                n["via"] = Value::Null;
            }
            if ot != "group" {
                n["members"] = json!([]);
            }
            if n["via"].is_string() {
                n["outbound"]["interface"] = json!("");
            }
            Value::Object(graph::validate_outbound_node(&n))
        }
        "router" => {
            // empty names stay, so the check can report them
            let names: Vec<Value> = n["rules"].as_array().into_iter().flatten().map(|r| r["name"].clone()).collect();
            let name = n["name"].clone();
            let mut v = Value::Object(graph::validate_router_node(&n));
            v["name"] = name;
            for (r, nm) in v["rules"].as_array_mut().into_iter().flatten().zip(names) {
                r["name"] = nm;
            }
            v
        }
        _ => {
            let (name, name_out) = (n["name"].clone(), n["name_out"].clone());
            let mut v = Value::Object(graph::validate_relay_node(&n));
            v["name"] = name;
            if v["wireless"] == json!(true) {
                v["name_out"] = name_out;
            }
            v
        }
    }
}

/// a REALITY short id: 8 hex digits
fn short_id() -> String {
    crate::util::random_bytes(4).iter().map(|b| format!("{b:02x}")).collect()
}

/// a random password for Hysteria2 (Python `secrets.token_urlsafe(18)`)
fn token() -> String {
    use base64::Engine;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(crate::util::random_bytes(18))
}

/// Python `ss_generate_password`: a base64 key for 2022 ciphers, a random password otherwise
fn ss_password(method: &str) -> String {
    use base64::Engine;
    match crate::checks::SS_METHODS.iter().find(|m| m.0 == method) {
        Some((_, len, true)) => base64::engine::general_purpose::STANDARD.encode(crate::util::random_bytes(*len)),
        _ => token(),
    }
}

/// Fill in what Python fills in when it opens a card: a Shadowsocks / Hysteria2 password, a WireGuard key.
pub fn on_open(kind: &str, node: &mut Value) {
    if kind != "inbound" {
        return;
    }
    let ib = &mut node["inbound"];
    let t = ib["type"].as_str().unwrap_or("").to_string();
    match Some(t.as_str()) {
        Some("shadowsocks") if s(ib, "ss_password").is_empty() => {
            ib["ss_password"] = json!(ss_password(s(ib, "ss_method")))
        }
        Some("hysteria2") if s(ib, "hy2_password").is_empty() => ib["hy2_password"] = json!(token()),
        Some(t @ ("vless" | "vmess" | "trojan" | "tuic" | "anytls")) => {
            if matches!(t, "vless" | "vmess" | "tuic") && s(ib, "srv_uuid").is_empty() {
                ib["srv_uuid"] = json!(crate::wg::uuid4());
            }
            if matches!(t, "trojan" | "tuic" | "anytls") && s(ib, "srv_password").is_empty() {
                ib["srv_password"] = json!(token());
            }
            if t == "vless" && s(ib, "reality_private_key").is_empty() {
                let (private, public) = crate::wg::reality_keypair();
                ib["reality_private_key"] = json!(private);
                ib["reality_public_key"] = json!(public);
                ib["reality_short_id"] = json!(short_id());
            }
        }
        Some("wireguard") if s(ib, "wg_private_key").is_empty() => ib["wg_private_key"] = json!(crate::wg::keypair().0),
        // (devices of an authority that is gone could not connect any more)
        Some("openvpn") if crate::ovpn::pki(ib).is_none() => {
            ib["ovpn_pki"] = json!(crate::ovpn::new_pki().unwrap_or_default());
            ib["ovpn_peers"] = json!("");
        }
        _ => {}
    }
}

/// What a button did: the changed draft, text to show (a device's config), a message (ok, title, text).
pub struct Acted {
    pub node: Value,
    pub show: Option<(String, String)>,
    /// text for the window to show as a QR code: title, text (a WireGuard device's config)
    pub qr: Option<(String, String)>,
    pub notice: Option<(bool, String, String)>,
    /// a file for the window to save: suggested name, text (a WireGuard device's .conf)
    pub save: Option<(String, String)>,
    /// the window opens the program picker for this field (the "Programs..." rule template)
    pub pick: Option<String>,
}

/// "Paste share link": the outbound from the link (the subscription's servers stay), the link's name when the
/// block still has an empty or type name (Python `_paste_link`)
fn paste_link(n: &mut Value, clipboard: &str) -> (bool, String, String) {
    let (fields, name) = match crate::links::parse(clipboard) {
        Ok(x) => x,
        Err(e) => {
            let text = format!(
                "{e}
{}",
                tr("Copy a vless://, vmess://, trojan://, tuic://, ss:// or hysteria2:// link first")
            );
            return (false, tr("Cannot use the clipboard"), text);
        }
    };
    let old = n["outbound"].clone();
    let mut ob = crate::config::outbound_defaults();
    for k in ["sub_servers", "sub_updated"] {
        if let Some(v) = old.get(k) {
            ob.insert(k.into(), v.clone());
        }
    }
    for (k, v) in fields {
        ob.insert(k, v);
    }
    n["outbound"] = Value::Object(ob);
    let current = py_strip(s(n, "name"));
    let Kind::Choice(types) = outbound_types() else { unreachable!() };
    if current.is_empty() || types.iter().any(|(_, label)| current.starts_with(label.as_str())) {
        n["name"] = json!(crate::py::head(&name, 60));
    }
    (true, tr("Filled in from the link"), name)
}

fn py_strip(t: &str) -> String {
    crate::py::strip(t).to_string()
}

/// the name typed for a new device, else "Device 3"
fn device_name(values: &Map<String, Value>, key: &str, have: usize) -> String {
    let typed = crate::py::head(values.get(key).and_then(Value::as_str).unwrap_or("").trim(), 40);
    if typed.is_empty() { tr("Device {n}").replace("{n}", &(have + 1).to_string()) } else { typed }
}

/// a device's name as a file name (Python `_wgi_save`: only letters, digits, - and _)
fn device_file(dev: &Value) -> String {
    let name = dev.get("name").map_or_else(String::new, crate::singbox::compile::py_str);
    let safe: String =
        name.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    if safe.is_empty() { "device".to_string() } else { safe }
}

/// A button of the editor (`action` = the button field's key), on the draft with the typed values already in.
pub fn act(g: &Obj, kind: &str, node: &Value, action: &str, values: &Map<String, Value>) -> Result<Acted, String> {
    let mut n = node.clone();
    let mut show = None;
    let mut qr = None;
    let mut notice = None;
    let mut save = None;
    let mut pick = None;
    let parts: Vec<&str> = action.split('.').collect();
    let idx = |p: &str| p.parse::<usize>().ok();
    match parts.as_slice() {
        ["gen", section, k] => {
            let v = match *k {
                "ss_password" => ss_password(s(&n[*section], "ss_method")),
                "hy2_password" | "srv_password" => token(),
                "srv_uuid" => crate::wg::uuid4(),
                "reality_private_key" => {
                    let (private, public) = crate::wg::reality_keypair();
                    n[*section]["reality_public_key"] = json!(public);
                    if s(&n[*section], "reality_short_id").is_empty() {
                        n[*section]["reality_short_id"] = json!(short_id());
                    }
                    private
                }
                _ => crate::wg::keypair().0,
            };
            n[*section][*k] = json!(v);
        }
        ["wgdev", "add"] => {
            let ib = &n["inbound"];
            let mut devs = peers(ib);
            let used: Vec<String> = devs.iter().filter_map(|x| x["address"].as_str().map(String::from)).collect();
            let Some(addr) = crate::wg::next_peer_address(s(ib, "wg_address"), &used) else {
                return Err(tr("WireGuard server: the tunnel address must be like 10.66.0.1/24"));
            };
            let (private, public) = crate::wg::keypair();
            let name = device_name(values, "wg_new_name", devs.len());
            devs.push(json!({"name": name, "private_key": private, "public_key": public, "address": addr}));
            n["inbound"]["wg_peers"] = json!(serde_json::to_string(&devs).unwrap());
        }
        ["wgdev", "del", i] => {
            let mut devs = peers(&n["inbound"]);
            if let Some(i) = idx(i).filter(|i| *i < devs.len()) {
                devs.remove(i);
            }
            n["inbound"]["wg_peers"] =
                json!(if devs.is_empty() { String::new() } else { serde_json::to_string(&devs).unwrap() });
        }
        ["wgdev", which @ ("conf" | "qr"), i] => {
            let devs = peers(&n["inbound"]);
            let Some(p) = idx(i).and_then(|i| devs.get(i)) else { return Err(String::new()) };
            let endpoint = device_host(&n["inbound"], "wg_endpoint")?;
            let title = p.get("name").map_or_else(|| "?".to_string(), crate::singbox::compile::py_str);
            let shown = Some((title, crate::wg::client_conf(&n["inbound"], p, &endpoint)));
            if *which == "qr" {
                qr = shown;
            } else {
                show = shown;
            }
        }
        ["wgdev", "save", i] => {
            let devs = peers(&n["inbound"]);
            let Some(p) = idx(i).and_then(|i| devs.get(i)) else { return Err(String::new()) };
            let endpoint = device_host(&n["inbound"], "wg_endpoint")?;
            save = Some((format!("{}.conf", device_file(p)), crate::wg::client_conf(&n["inbound"], p, &endpoint)));
        }
        ["ovdev", "add"] => {
            let mut devs = crate::ovpn::devices(&n["inbound"]);
            devs.push(crate::ovpn::new_device(&n["inbound"], &device_name(values, "ov_new_name", devs.len()))?);
            n["inbound"]["ovpn_peers"] = json!(serde_json::to_string(&devs).unwrap());
        }
        ["ovdev", "del", i] => {
            let mut devs = crate::ovpn::devices(&n["inbound"]);
            if let Some(i) = idx(i).filter(|i| *i < devs.len()) {
                devs.remove(i);
            }
            n["inbound"]["ovpn_peers"] =
                json!(if devs.is_empty() { String::new() } else { serde_json::to_string(&devs).unwrap() });
        }
        ["ovdev", which @ ("conf" | "save"), i] => {
            let devs = crate::ovpn::devices(&n["inbound"]);
            let Some(d) = idx(i).and_then(|i| devs.get(i)) else { return Err(String::new()) };
            let host = device_host(&n["inbound"], "ovpn_endpoint")?;
            let text = crate::ovpn::client_conf(&n["inbound"], d, &host);
            if *which == "save" {
                save = Some((format!("{}.ovpn", device_file(d)), text));
            } else {
                show = Some((s(d, "name").to_string(), text));
            }
        }
        ["wg", "import"] => {
            let text = values.get("conf_text").and_then(Value::as_str).unwrap_or("");
            let file = values.get("conf_name").and_then(Value::as_str).unwrap_or("");
            match crate::wg::parse_conf(text.strip_prefix('\u{feff}').unwrap_or(text)) {
                Ok((fields, notes)) => {
                    for (k, v) in fields {
                        n["outbound"][&k] = v;
                    }
                    // a new block still named after its type takes the file's name (Python `_wg_import`)
                    let current = py_strip(s(&n, "name"));
                    if current.is_empty() || current.starts_with(&graph::outbound_label("wireguard")) {
                        let stem = std::path::Path::new(file)
                            .file_stem()
                            .map(|x| x.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        n["name"] = json!(crate::py::head(&stem, 60));
                    }
                    let text = if notes.is_empty() { file.to_string() } else { notes.join("\n") };
                    notice = Some((true, tr("Imported"), text));
                }
                Err(e) => notice = Some((false, tr("Cannot import"), e)),
            }
        }
        ["iface", "refresh"] => refresh_ifaces(),
        ["rule", "cond", "add", i] => {
            let Some(r) = idx(i).and_then(|i| n["rules"].get_mut(i)) else { return Err(String::new()) };
            // (untouched, the list shows its first condition not in use)
            let used = simple_conds(r);
            let first_free = CONDS.iter().map(|c| c.0).chain(["ip_private"]).find(|c| !used.contains(c)).unwrap_or("");
            let k =
                values.get(&format!("rules.{i}.cond_new")).and_then(Value::as_str).unwrap_or(first_free).to_string();
            if k == "ip_private" {
                r["match"]["ip_private"] = json!(true);
            } else if CONDS.iter().any(|c| c.0 == k) {
                // the rule's current rows stay shown even while empty
                let rid = s(r, "id").to_string();
                let current = simple_conds(r);
                let mut shown = SHOWN.lock().unwrap();
                for c in current {
                    if !shown.contains(&(rid.clone(), c.to_string())) {
                        shown.push((rid.clone(), c.to_string()));
                    }
                }
                shown.push((rid, k));
            }
        }
        ["rule", "cond", "del", i, k] => {
            let Some(r) = idx(i).and_then(|i| n["rules"].get_mut(i)) else { return Err(String::new()) };
            r["match"][*k] = if *k == "ip_private" { json!(false) } else { json!([]) };
            let rid = s(r, "id").to_string();
            SHOWN.lock().unwrap().retain(|(id, c)| !(*id == rid && c == k));
        }
        ["member", "add"] => {
            // (untouched, the list shows the first block it can add)
            let first = addable_members(g, &n).first().map_or(String::new(), |a| a.0.clone());
            if let Some(m) = values
                .get("member_new")
                .and_then(Value::as_str)
                .or(Some(first.as_str()))
                .filter(|m| !m.is_empty())
                .map(String::from)
            {
                let m = m.as_str();
                let members = n["members"].as_array_mut().unwrap();
                if !members.contains(&json!(m)) {
                    members.push(json!(m));
                }
            }
        }
        // a pass-through's lane moved or removed (a straight block's input and output lane together)
        ["lane", dir @ ("up" | "down" | "del"), side @ ("inputs" | "outputs"), i] => {
            let routed = n["routed"] == json!(true);
            let sides: Vec<&str> = if routed { vec![*side] } else { vec!["inputs", "outputs"] };
            let Some(i) = idx(i) else { return Err(String::new()) };
            let mut gone: Vec<Value> = vec![];
            for sd in sides {
                let Some(items) = n[sd].as_array_mut() else { continue };
                if i >= items.len() {
                    continue;
                }
                match *dir {
                    "up" if i > 0 => items.swap(i, i - 1),
                    "down" if i + 1 < items.len() => items.swap(i, i + 1),
                    "del" if items.len() > 1 => {
                        let l = items.remove(i);
                        if sd == "outputs" {
                            gone.push(l["id"].clone());
                        }
                    }
                    _ => {}
                }
            }
            // inputs wired to a removed output lane are left unwired
            for x in n["inputs"].as_array_mut().into_iter().flatten() {
                if gone.contains(&x["out"]) {
                    x["out"] = Value::Null;
                }
            }
        }
        // a group's port moved or removed (removing it joins up what ran through it, on save)
        ["gport", dir @ ("up" | "down" | "del"), side @ ("in" | "out"), i] => {
            let Some(items) = n["ports"][*side].as_array_mut() else { return Err(String::new()) };
            if let Some(i) = idx(i).filter(|i| *i < items.len()) {
                match *dir {
                    "up" if i > 0 => items.swap(i, i - 1),
                    "down" if i + 1 < items.len() => items.swap(i, i + 1),
                    "del" => {
                        items.remove(i);
                    }
                    _ => {}
                }
            }
        }
        [list @ ("member" | "rule"), dir @ ("up" | "down" | "del"), i] => {
            let key = if *list == "member" { "members" } else { "rules" };
            let items = n[key].as_array_mut().unwrap();
            if let Some(i) = idx(i).filter(|i| *i < items.len()) {
                match *dir {
                    "up" if i > 0 => items.swap(i, i - 1),
                    "down" if i + 1 < items.len() => items.swap(i, i + 1),
                    "del" => {
                        items.remove(i);
                    }
                    _ => {}
                }
            }
        }
        ["dns", "add", list @ ("servers" | "rules" | "records")] => {
            let k = n["dns"][*list].as_array().map_or(0, Vec::len);
            let first_server = n["dns"]["servers"].get(0).and_then(|x| x["id"].as_str()).map(String::from);
            let item = match *list {
                "servers" => json!({"name": tr("Server {n}").replace("{n}", &(k + 1).to_string()), "address": ""}),
                "rules" => json!({
                    "name": tr("Rule {n}").replace("{n}", &(k + 1).to_string()), "match": {},
                    "action": if first_server.is_some() { "server" } else { "nxdomain" }, "server": first_server,
                }),
                _ => json!({"name": "", "type": "A", "value": ""}),
            };
            if let Some(a) = n["dns"][*list].as_array_mut() {
                a.push(item);
            }
        }
        ["dns", list @ ("servers" | "rules" | "records"), dir @ ("up" | "down" | "del"), i] => {
            let Some(items) = n["dns"][*list].as_array_mut() else { return Err(String::new()) };
            if let Some(i) = idx(i).filter(|i| *i < items.len()) {
                match *dir {
                    "up" if i > 0 => items.swap(i, i - 1),
                    "down" if i + 1 < items.len() => items.swap(i, i + 1),
                    "del" => {
                        items.remove(i);
                    }
                    _ => {}
                }
            }
        }
        ["link", "paste"] => {
            notice = Some(paste_link(&mut n, values.get("clipboard").and_then(Value::as_str).unwrap_or("")));
        }
        ["rule", "add"] => {
            // from the chosen template (Python `RouterSection.add_rule`): its target is the first block of its type
            let k = n["rules"].as_array().map_or(0, Vec::len);
            let pick_t =
                values.get("rule_template").and_then(Value::as_str).and_then(|t| t.parse::<usize>().ok()).unwrap_or(0);
            let (_, name, m, target_type) =
                rule_templates().into_iter().nth(pick_t).unwrap_or_else(|| rule_templates().remove(0));
            let target = target_type
                .and_then(|t| list(g, "outbounds").find(|x| x["outbound"]["type"] == json!(t)))
                .map_or(Value::Null, |x| x["id"].clone());
            let id = crate::ids::new_id();
            if m.get("process_name").is_some() {
                SHOWN.lock().unwrap().push((id.clone(), "process_name".into()));
                pick = Some(format!("rules.{k}.match.process_name"));
            }
            if m.get("source_ip_cidr").is_some() {
                SHOWN.lock().unwrap().push((id.clone(), "source_ip_cidr".into()));
            }
            let name = name.unwrap_or_else(|| tr("Rule {n}").replace("{n}", &(k + 1).to_string()));
            n["rules"]
                .as_array_mut()
                .unwrap()
                .push(json!({"id": id, "name": name, "match": m, "target": target, "color": ""}));
        }
        _ => return Err(String::new()),
    }
    let node = apply(kind, &n, &Map::new());
    Ok(Acted { node, show, qr, notice, save, pick })
}

/// A group's ports of one side put in a new order: their chips on the canvas change places, so the first is the top one.
fn place_ports(g: &mut Obj, was: &Value, now: &Value) {
    let ids = |v: &Value| -> Vec<String> {
        v.as_array().into_iter().flatten().filter_map(|p| p.as_str().map(String::from)).collect()
    };
    let now = ids(now);
    let kept: Vec<String> = ids(was).into_iter().filter(|p| now.contains(p)).collect();
    if kept == now {
        return;
    }
    let at = |p: &String| graph::find(g, p).map(|(_, n)| n["pos"].clone());
    let mut spots: Vec<Value> = now.iter().filter_map(at).collect();
    let xy = |v: &Value| (v[1].as_f64().unwrap_or(0.0), v[0].as_f64().unwrap_or(0.0));
    spots.sort_by(|a, b| xy(a).partial_cmp(&xy(b)).unwrap_or(std::cmp::Ordering::Equal));
    let mut spots = spots.into_iter();
    for p in &now {
        let relays = g.get_mut("relays").and_then(Value::as_array_mut).into_iter().flatten();
        if let Some(r) = relays.into_iter().find(|r| r["id"] == json!(p))
            && let Some(spot) = spots.next()
        {
            r["pos"] = spot;
        }
    }
}

/// The graph with node replaced (same id).
pub fn with_node(g: &Obj, kind: &str, node: &Value) -> Obj {
    let mut g = g.clone();
    if kind == "group" {
        let ports = |row: &Value| -> Vec<String> {
            ["in", "out"]
                .iter()
                .flat_map(|k| row["ports"][k].as_array().cloned().unwrap_or_default())
                .filter_map(|p| p.as_str().map(String::from))
                .collect()
        };
        let mut dropped = vec![];
        let was = list(&g, "groups").find(|x| x["id"] == node["id"]).cloned().unwrap_or(Value::Null);
        for x in g.get_mut("groups").and_then(Value::as_array_mut).into_iter().flatten() {
            if x["id"] == node["id"] {
                let kept = ports(node);
                dropped = ports(x).into_iter().filter(|p| !kept.contains(p)).collect();
                *x = node.clone();
            }
        }
        for p in &dropped {
            crate::edit::delete(&mut g, p);
        }
        for side in ["in", "out"] {
            place_ports(&mut g, &was["ports"][side], &node["ports"][side]);
        }
        graph::clean_groups(&mut g);
        return g;
    }
    if let Some(list) = g.get_mut(&format!("{kind}s")).and_then(Value::as_array_mut) {
        for x in list.iter_mut() {
            if x["id"] == node["id"] {
                *x = node.clone();
            }
        }
    }
    // links into lanes a pass-through no longer has are cut (Python drop_dead_lane_links)
    if kind == "relay" {
        let lanes = graph::lane_index(&g);
        let blocks: Vec<String> = ["inbounds", "outbounds", "routers"]
            .iter()
            .flat_map(|k| list(&g, k))
            .filter_map(|n| n["id"].as_str().map(String::from))
            .collect();
        let alive = |t: &Value| -> Value {
            match t.as_str() {
                Some(t) if lanes.is_input(t) || blocks.iter().any(|b| b == t) => json!(t),
                _ => Value::Null,
            }
        };
        let fix = |g: &mut Obj, key: &str, f: &dyn Fn(&mut Value)| {
            for x in g.get_mut(key).and_then(Value::as_array_mut).into_iter().flatten() {
                f(x);
            }
        };
        fix(&mut g, "inbounds", &|n| n["target"] = alive(&n["target"]));
        fix(&mut g, "routers", &|r| {
            r["default"] = alive(&r["default"]);
            for x in r["rules"].as_array_mut().into_iter().flatten() {
                x["target"] = alive(&x["target"]);
            }
        });
        fix(&mut g, "relays", &|r| {
            for x in r["outputs"].as_array_mut().into_iter().flatten() {
                x["target"] = alive(&x["target"]);
            }
        });
    }
    g
}

/// What has to be fixed before the edited node can be saved (Python `EditorInterface._errors`).
pub fn errors(g: &Obj, kind: &str, node: &Value) -> Vec<String> {
    errors_for(g, kind, node, false)
}

/// What has to be fixed before the connection check (an unconnected card cannot be checked)
pub fn check_errors(g: &Obj, kind: &str, node: &Value) -> Vec<String> {
    errors_for(g, kind, node, true)
}

/// The proxy the connection check uses for the edited block (Python `_as_proxy`): a card as compiled with the
/// draft, or for an outbound block one that leaves through it (its chain and group members included).
pub fn as_proxy(g: &Obj, kind: &str, node: &Value) -> Option<Value> {
    let g2 = with_node(g, kind, node);
    match kind {
        "inbound" => graph::compile(&g2).into_iter().map(Value::Object).find(|p| p["id"] == node["id"]),
        "outbound" => {
            let mut p = Value::Object(crate::config::validate_proxy(
                &json!({"id": "__edit__", "name": node["name"], "outbound": node["outbound"]}),
            ));
            let resolved = graph::resolve_outbound(&g2, s(node, "id"));
            p["outbound"]["via"] = resolved.get("via").cloned().unwrap_or(Value::Null);
            if let Some(m) = resolved.get("members") {
                p["outbound"]["members"] = m.clone();
            }
            Some(p)
        }
        _ => None,
    }
}

fn errors_for(g: &Obj, kind: &str, node: &Value, for_check: bool) -> Vec<String> {
    if kind == "group" {
        return vec![];
    }
    let g2 = with_node(g, kind, node);
    let id = s(node, "id");
    let sched = crate::schedule::errors(&g2, node);
    if !sched.is_empty() {
        return sched;
    }
    match kind {
        "inbound" => {
            let mut errs = vec![];
            if let Some(t) = node["target"].as_str() {
                errs.extend(graph::find(&g2, t).and_then(|(_, n)| graph::no_relay(s(&n["inbound"], "type"))));
            }
            let compiled: Vec<Value> = graph::compile(&g2).into_iter().map(Value::Object).collect();
            let Some(p) = compiled.iter().find(|p| p["id"] == node["id"]) else { return errs };
            let others: Vec<Value> = compiled.iter().filter(|o| o["id"] != node["id"]).cloned().collect();
            let unlinked = crate::checks::unlinked_error(p);
            // an unconnected inbound can be saved, it just cannot start
            errs.extend(
                crate::checks::check_proxy(p, &others)
                    .into_iter()
                    .filter(|e| for_check || p["unlinked"] != json!(true) || *e != unlinked),
            );
            errs
        }
        "outbound" => {
            let name = s(node, "name");
            let mut errs = if name.is_empty() { vec![tr("Enter a name")] } else { vec![] };
            if graph::via_loop(&g2, id) {
                let mut names = graph::chain_names(&g2, s(node, "via"));
                names.push(name.to_string());
                errs.push(format!("{}{}", tr("The chain loops: "), names.join(" → ")));
                return errs;
            }
            errs.extend(crate::checks::outbound_errors(&graph::resolve_outbound(&g2, id)));
            errs
        }
        "router" => {
            let is_if = node["style"] == json!("if");
            let mut errs = if s(node, "name").is_empty() { vec![tr("Enter a name")] } else { vec![] };
            if node["default"].is_null() {
                errs.push(tr("Choose the default target (where traffic goes when no rule matches)"));
            }
            for (i, r) in node["rules"].as_array().into_iter().flatten().enumerate() {
                let rname = r["name"]
                    .as_str()
                    .filter(|n| !n.is_empty())
                    .map(String::from)
                    .unwrap_or_else(|| (i + 1).to_string());
                if s(r, "name").is_empty() && !is_if {
                    errs.push(tr("Rule {n}: enter a name").replace("{n}", &(i + 1).to_string()));
                }
                let empty_match = r["match"].as_object().is_none_or(|m| m.is_empty());
                if is_if && node["switch"] == json!(true) {
                    if r["target"].is_null() {
                        errs.push(tr("IF: choose where 'then' goes"));
                    }
                    continue;
                }
                if is_if && empty_match {
                    errs.push(tr("IF: add at least one condition"));
                } else if is_if && r["target"].is_null() {
                    errs.push(tr("IF: choose where 'then' goes"));
                } else if !r["target"].is_null() && empty_match {
                    errs.push(tr("Rule '{name}': add at least one condition").replace("{name}", &rname));
                }
                errs.extend(crate::checks::match_errors(&rname, &r["match"]));
            }
            if graph::router_loop(&g2, id) {
                errs.push(tr("The routers point at each other in a loop"));
            }
            errs
        }
        _ => {
            let mut errs = if s(node, "name").is_empty() { vec![tr("Enter a name")] } else { vec![] };
            if node["wireless"] == json!(true) {
                if s(node, "name_out").is_empty() {
                    errs.push(tr("Enter the output block's title"));
                }
                let number = node["number"].clone();
                if list(&g2, "relays")
                    .any(|r| r["wireless"] == json!(true) && r["number"] == number && r["id"] != node["id"])
                {
                    errs.push(
                        tr("#{n} is already used by another wireless pair")
                            .replace("{n}", &crate::singbox::compile::py_str(&number)),
                    );
                }
            }
            let lanes = graph::lane_index(&g2);
            let looped = node["outputs"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|x| x["target"].as_str().is_some_and(|t| lanes.lane_loop(t)))
                || list(&g2, "routers").filter_map(|r| r["id"].as_str()).any(|rid| graph::router_loop(&g2, rid));
            if looped {
                errs.push(tr("The links would go round in a circle"));
            }
            if graph::is_dns(node) {
                errs.extend(crate::dns::errors(&node["dns"]));
            }
            errs
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn g() -> Obj {
        graph::validate(&json!({
            "inbounds": [{"id": "a", "name": "A", "inbound": {"type": "socks5", "port": 1080}, "target": "d"}],
            "outbounds": [
                {"id": "d", "name": "Direct", "outbound": {"type": "direct"}},
                {"id": "v", "name": "V", "outbound": {"type": "vless", "host": "h", "port": 443}},
                {"id": "grp", "name": "G", "outbound": {"type": "group"}, "members": ["d"]},
            ],
            "routers": [{"id": "r", "name": "R", "rules": [{"id": "x", "name": "kr", "match": {"geoip": ["kr"]}, "target": "d"}], "default": "d"}],
            "relays": [{"id": "rl", "name": "L", "inputs": [{"id": "L1"}, {"id": "L2"}]}],
        }))
    }

    fn node(g: &Obj, id: &str) -> Value {
        graph::find(g, id).unwrap().1.clone()
    }

    fn f<'a>(fs: &'a [Field], key: &str) -> &'a Field {
        fs.iter().find(|x| x.key == key).unwrap_or_else(|| panic!("{key}"))
    }

    fn vals(pairs: &[(&str, Value)]) -> Map<String, Value> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()
    }

    /// The editor has unsaved changes while its draft differs from the block as it was opened: the opened draft must
    /// come back the same from a preview with no values, or with every field's value as the window sends it.
    #[test]
    fn opened_draft_is_unchanged() {
        let g = g();
        let glob = crate::config::validate_global(&json!({}));
        for (kind, id) in [
            ("inbound", "a"),
            ("outbound", "d"),
            ("outbound", "v"),
            ("outbound", "grp"),
            ("router", "r"),
            ("relay", "rl"),
        ] {
            let mut n = node(&g, id);
            on_open(kind, &mut n);
            let base = apply(kind, &n, &Map::new());
            assert_eq!(apply(kind, &base, &Map::new()), base, "{id}: empty preview");
            let sent: Map<String, Value> = form(&g, &glob, kind, &base)
                .into_iter()
                .filter(|f| {
                    matches!(f.kind, Kind::Text | Kind::Secret | Kind::Int { .. } | Kind::Bool | Kind::Choice(_))
                })
                .map(|f| {
                    let v = match (&f.kind, &f.value) {
                        (Kind::Bool, v) => json!(v == &json!(true)),
                        (_, Value::String(t)) => json!(t),
                        (_, Value::Null) => json!(""),
                        (_, other) => json!(other.to_string()),
                    };
                    (f.key, v)
                })
                .collect();
            assert_eq!(apply(kind, &base, &sent), base, "{id}: every field as shown");
        }
    }

    /// What the editor hides as a password is saved encrypted too: a new field of that kind belongs in
    /// `SECRET_FIELDS`
    #[test]
    fn hidden_fields_are_saved_sealed() {
        let g = g();
        let glob = crate::config::validate_global(&json!({}));
        let mut seen = std::collections::HashSet::new();
        for (kind, id, types) in
            [("inbound", "a", &crate::config::INBOUND_TYPES[..]), ("outbound", "d", &crate::config::OUTBOUND_TYPES[..])]
        {
            for t in types {
                let mut n = node(&g, id);
                n[kind]["type"] = json!(t);
                for f in form(&g, &glob, kind, &n).into_iter().filter(|f| matches!(f.kind, Kind::Secret)) {
                    let name = f.key.rsplit('.').next().unwrap().to_string();
                    assert!(crate::secret::SECRET_FIELDS.contains(&name.as_str()), "{t}: {} is saved as it is", f.key);
                    seen.insert(name);
                }
            }
        }
        assert!(seen.contains("srv_password") && seen.contains("ssh_key_passphrase"), "{seen:?}");
    }

    #[test]
    fn cards_targets_and_overrides() {
        let g = g();
        let glob = crate::config::validate_global(&json!({"timeout": 300}));
        let n = node(&g, "a");
        let fs = inbound_form(&g, &glob, &n);
        assert!(!f(&fs, "inbound.username").visible);
        assert_eq!(f(&fs, "target").value, "d");
        assert!(
            matches!(&f(&fs, "target").kind, Kind::Choice(o) if o.iter().any(|(v, l)| v == "L2" && l.contains("L")))
        );
        assert!(!f(&fs, "overrides.timeout").visible);
        assert_eq!(f(&fs, "overrides.timeout").value, 300);
        // own timeout, then back to the global one
        let n2 = apply(
            "inbound",
            &n,
            &vals(&[("follow.timeout", json!(false)), ("overrides.timeout", json!("600")), ("target", json!("r"))]),
        );
        assert_eq!(n2["overrides"]["timeout"], 600);
        assert_eq!(n2["target"], "r");
        let n3 = apply("inbound", &n2, &vals(&[("follow.timeout", json!(true))]));
        assert!(n3["overrides"]["timeout"].is_null());
        let n4 = apply(
            "inbound",
            &n,
            &vals(&[("follow.allowed_domains", json!(false)), ("overrides.allowed_domains", json!("a.com; *.b.com"))]),
        );
        assert_eq!(n4["overrides"]["allowed_domains"], json!(["a.com", "*.b.com"]));
    }

    #[test]
    fn keys_devices_members_rules() {
        let g = g();
        // a WireGuard server: key on open, two devices with their own addresses and configs
        let mut n = apply(
            "inbound",
            &node(&g, "a"),
            &vals(&[("inbound.type", json!("wireguard")), ("inbound.port", json!("51820"))]),
        );
        on_open("inbound", &mut n);
        assert!(crate::checks::valid_wg_key(n["inbound"]["wg_private_key"].as_str().unwrap()));
        let n = act(&g, "inbound", &n, "wgdev.add", &vals(&[("wg_new_name", json!("phone"))])).unwrap().node;
        let n = act(&g, "inbound", &n, "wgdev.add", &Map::new()).unwrap().node;
        let devs = peers(&n["inbound"]);
        assert_eq!((devs[0]["name"].as_str(), devs[0]["address"].as_str()), (Some("phone"), Some("10.66.0.2/32")));
        assert_eq!(devs[1]["address"], "10.66.0.3/32");
        let conf = act(&g, "inbound", &n, "wgdev.conf.0", &Map::new()).unwrap().show.unwrap().1;
        // the same config as a QR code (shown by the window, not put on the clipboard)
        let qr = act(&g, "inbound", &n, "wgdev.qr.0", &Map::new()).unwrap();
        assert!(qr.show.is_none() && qr.qr.as_ref().is_some_and(|q| q.1 == conf));
        assert!(
            conf.contains("Address = 10.66.0.2/32")
                && conf.contains(":51820")
                && conf.contains(&crate::wg::public_of(n["inbound"]["wg_private_key"].as_str().unwrap()))
        );
        assert!(errors(&g, "inbound", &n).iter().all(|e| !e.contains("WireGuard")), "{:?}", errors(&g, "inbound", &n));
        let n = act(&g, "inbound", &n, "wgdev.del.0", &Map::new()).unwrap().node;
        assert_eq!(peers(&n["inbound"]).len(), 1);
        // an OpenVPN server: keys on open, a certificate per device, and its file
        let mut o = apply("inbound", &node(&g, "a"), &vals(&[("inbound.type", json!("openvpn"))]));
        assert!(errors(&g, "inbound", &o).iter().any(|e| e.contains("OpenVPN")), "no keys and no devices yet");
        on_open("inbound", &mut o);
        let keys = o["inbound"]["ovpn_pki"].clone();
        let o = act(&g, "inbound", &o, "ovdev.add", &vals(&[("ov_new_name", json!("내 폰/1"))])).unwrap().node;
        let mut o = act(&g, "inbound", &o, "ovdev.add", &Map::new()).unwrap().node;
        on_open("inbound", &mut o);
        assert_eq!(o["inbound"]["ovpn_pki"], keys, "opened again: the same keys");
        assert!(errors(&g, "inbound", &o).iter().all(|e| !e.contains("OpenVPN")), "{:?}", errors(&g, "inbound", &o));
        let (file, text) = act(&g, "inbound", &o, "ovdev.save.0", &Map::new()).unwrap().save.unwrap();
        assert_eq!(file, "내_폰_1.ovpn");
        assert_eq!(act(&g, "inbound", &o, "ovdev.conf.0", &Map::new()).unwrap().show.unwrap().1, text);
        assert_ne!(act(&g, "inbound", &o, "ovdev.conf.1", &Map::new()).unwrap().show.unwrap().1, text);
        let o = act(&g, "inbound", &o, "ovdev.del.0", &Map::new()).unwrap().node;
        assert_eq!(crate::ovpn::devices(&o["inbound"]).len(), 1);
        // 2022 key of the right length
        let ss = apply(
            "inbound",
            &node(&g, "a"),
            &vals(&[("inbound.type", json!("shadowsocks")), ("inbound.ss_method", json!("2022-blake3-aes-128-gcm"))]),
        );
        let ss = act(&g, "inbound", &ss, "gen.inbound.ss_password", &Map::new()).unwrap().node;
        assert!(
            crate::checks::ss_key_error("2022-blake3-aes-128-gcm", ss["inbound"]["ss_password"].as_str().unwrap())
                .is_none()
        );
        // group members: add, order, remove
        let gn =
            act(&g, "outbound", &node(&g, "grp"), "member.add", &vals(&[("member_new", json!("v"))])).unwrap().node;
        assert_eq!(gn["members"], json!(["d", "v"]));
        let gn = act(&g, "outbound", &gn, "member.up.1", &Map::new()).unwrap().node;
        assert_eq!(gn["members"], json!(["v", "d"]));
        // rules: add, name, target, order, delete
        let r = act(&g, "router", &node(&g, "r"), "rule.add", &Map::new()).unwrap().node;
        let r = apply(
            "router",
            &r,
            &vals(&[("rules.1.match.domain_suffix", json!("ads.example")), ("rules.1.target", json!("v"))]),
        );
        let r = act(&g, "router", &r, "rule.up.1", &Map::new()).unwrap().node;
        assert_eq!(r["rules"][0]["target"], "v");
        assert_eq!(r["rules"][0]["match"]["domain_suffix"], json!(["ads.example"]));
        let r = act(&g, "router", &r, "rule.del.1", &Map::new()).unwrap().node;
        assert_eq!(r["rules"].as_array().unwrap().len(), 1);
        assert!(errors(&g, "router", &r).is_empty(), "{:?}", errors(&g, "router", &r));
    }

    #[test]
    fn rule_templates_simple_view_wg_files() {
        let g = g();
        // "Local network": private addresses to the first Direct block
        let r = act(&g, "router", &node(&g, "r"), "rule.add", &vals(&[("rule_template", json!("3"))])).unwrap().node;
        let last = r["rules"].as_array().unwrap().last().unwrap().clone();
        assert_eq!((last["match"]["ip_private"].clone(), last["target"].clone()), (json!(true), json!("d")));
        // "Programs...": the window is asked to open the picker; the simple view shows the program row
        let n = r["rules"].as_array().unwrap().len();
        let a = act(&g, "router", &r, "rule.add", &vals(&[("rule_template", json!("1"))])).unwrap();
        assert_eq!(a.pick, Some(format!("rules.{n}.match.process_name")));
        let has = |node: &Value, key: &str| router_form(&g, node).iter().any(|x| x.key == key);
        assert!(has(&a.node, &format!("ui.pick.rules.{n}.match.process_name")));
        // a condition added stays while empty, and goes again with its remove button
        let b = act(
            &g,
            "router",
            &a.node,
            &format!("rule.cond.add.{n}"),
            &vals(&[(&format!("rules.{n}.cond_new"), json!("geoip"))]),
        )
        .unwrap()
        .node;
        assert!(has(&b, &format!("rules.{n}.match.geoip")) && has(&b, &format!("rules.{n}.match.process_name")));
        let c = act(&g, "router", &b, &format!("rule.cond.del.{n}.geoip"), &Map::new()).unwrap().node;
        assert!(!has(&c, &format!("rules.{n}.match.geoip")));
        // a .conf fills a WireGuard outbound and names a new block after the file
        let w = apply("outbound", &node(&g, "v"), &vals(&[("outbound.type", json!("wireguard")), ("name", json!(""))]));
        let conf =
            "[Interface]\nPrivateKey = k\nAddress = 10.0.0.2/32\n[Peer]\nPublicKey = p\nEndpoint = vpn.example:51820\n";
        let w = act(
            &g,
            "outbound",
            &w,
            "wg.import",
            &vals(&[("conf_text", json!(conf)), ("conf_name", json!("home-vpn.conf"))]),
        )
        .unwrap();
        assert_eq!(
            (w.node["outbound"]["host"].clone(), w.node["outbound"]["port"].clone(), w.node["name"].clone()),
            (json!("vpn.example"), json!(51820), json!("home-vpn"))
        );
        assert!(w.notice.unwrap().0);
        // a server's device saved as a file, named after the device
        let mut s = apply("inbound", &node(&g, "a"), &vals(&[("inbound.type", json!("wireguard"))]));
        on_open("inbound", &mut s);
        let s = act(&g, "inbound", &s, "wgdev.add", &vals(&[("wg_new_name", json!("my phone"))])).unwrap().node;
        let saved = act(&g, "inbound", &s, "wgdev.save.0", &Map::new()).unwrap().save.unwrap();
        assert_eq!(saved.0, "my_phone.conf");
        assert!(saved.1.starts_with("[Interface]"));
    }

    #[test]
    fn every_field_has_a_name() {
        let g = g();
        let named = |fs: Vec<Field>, what: &str| {
            for f in fs.iter().filter(|f| f.visible) {
                assert!(!f.label.is_empty(), "{what}: {} has no name", f.key);
                assert!(!f.label.contains(" · "), "{what}: {} has the name of two: {}", f.key, f.label);
            }
        };
        let types = |k: Kind| match k {
            Kind::Choice(o) => o.into_iter().map(|(v, _)| v).filter(|v| !v.starts_with(CAPTION)).collect::<Vec<_>>(),
            _ => vec![],
        };
        for t in types(inbound_types()) {
            let own =
                [("follow.timeout", "false"), ("follow.allowed_domains", "false"), ("follow.dns_server", "false")];
            let mut v = vals(&own.map(|(k, v)| (k, json!(v))));
            v.extend(vals(&[("inbound.type", json!(t)), ("inbound.auth_enabled", json!(true))]));
            named(inbound_form(&g, &Map::new(), &apply("inbound", &node(&g, "a"), &v)), &t);
        }
        for t in types(outbound_types()) {
            for (sec, transport) in [("none", "tcp"), ("tls", "ws"), ("reality", "grpc")] {
                let v = vals(&[
                    ("outbound.type", json!(t)),
                    ("outbound.security", json!(sec)),
                    ("outbound.transport", json!(transport)),
                    ("outbound.mux", json!("smux")),
                    ("outbound.ss_plugin", json!("obfs-local")),
                    ("outbound.sub_mode", json!("select")),
                    ("outbound.group_mode", json!("select")),
                ]);
                named(outbound_form(&g, &apply("outbound", &node(&g, "v"), &v)), &t);
            }
        }
    }

    #[test]
    fn listen_and_source_address() {
        let g = g();
        let shown = |fs: Vec<Field>, k: &str| {
            (f(&fs, &format!("{k}_from")).value.clone(), f(&fs, k).value.clone(), f(&fs, k).visible)
        };
        let card = |v: &[(&str, &str)], n: &Value| {
            apply("inbound", n, &v.iter().map(|(k, v)| (k.to_string(), json!(v))).collect())
        };
        let host = |n: &Value| shown(inbound_form(&g, &Map::new(), n), "inbound.host");
        let a = node(&g, "a");
        assert_eq!(host(&a), (json!("127.0.0.1"), json!(""), false));
        let all = card(&[("inbound.host_from", "0.0.0.0")], &a);
        assert_eq!((all["inbound"]["host"].clone(), host(&all).2), (json!("0.0.0.0"), false));
        // typed: the box is empty at first (not the address chosen before) and cannot stay so
        let ask = card(&[("inbound.host_from", "typed")], &all);
        assert_eq!(host(&ask), (json!("typed"), json!(""), true));
        assert!(!errors(&g, "inbound", &ask).is_empty());
        let own = card(&[("inbound.host_from", "typed"), ("inbound.host", "::1")], &ask);
        assert_eq!(host(&own), (json!("typed"), json!("::1"), true));
        assert!(errors(&g, "inbound", &own).is_empty());
        // (chosen again: what is there stays)
        assert_eq!(card(&[("inbound.host_from", "typed")], &own)["inbound"]["host"], "::1");
        // a box left empty does not stay behind in a protocol without it
        assert_eq!(card(&[("inbound.type", "wireguard")], &ask)["inbound"]["host"], "127.0.0.1");
        let out = |v: &[(&str, &str)]| {
            apply("outbound", &node(&g, "d"), &v.iter().map(|(k, v)| (k.to_string(), json!(v))).collect())
        };
        assert_eq!(shown(outbound_form(&g, &out(&[])), "outbound.bind"), (json!(""), json!(""), false));
        assert!(!errors(&g, "outbound", &out(&[("outbound.bind_from", "typed")])).is_empty());
        let own = out(&[("outbound.bind_from", "typed"), ("outbound.bind", "10.9.8.7")]);
        assert_eq!(shown(outbound_form(&g, &own), "outbound.bind"), (json!("typed"), json!("10.9.8.7"), true));
    }

    #[test]
    fn a_new_protocol_has_its_keys_and_wrong_numbers_are_named() {
        let g = g();
        let a = node(&g, "a");
        let to = |t: &str| apply("inbound", &a, &vals(&[("inbound.type", json!(t))]));
        for (t, k) in [
            ("wireguard", "wg_private_key"),
            ("openvpn", "ovpn_pki"),
            ("vless", "srv_uuid"),
            ("trojan", "srv_password"),
            ("hysteria2", "hy2_password"),
            ("shadowsocks", "ss_password"),
        ] {
            assert!(!s(&to(t)["inbound"], k).is_empty(), "{t}");
        }
        // a cipher that takes another key: a new one, else the same
        let ss = to("shadowsocks");
        let cipher = |n: &Value, m: &str| apply("inbound", n, &vals(&[("inbound.ss_method", json!(m))]));
        let short = cipher(&ss, "2022-blake3-aes-128-gcm");
        assert!(crate::checks::ss_key_error("2022-blake3-aes-128-gcm", s(&short["inbound"], "ss_password")).is_none());
        assert_eq!(cipher(&short, "aes-256-gcm")["inbound"]["ss_password"], short["inbound"]["ss_password"]);
        // REALITY: the public key is the private one's
        let (private, public) = crate::wg::reality_keypair();
        let r = apply("inbound", &to("vless"), &vals(&[("inbound.reality_private_key", json!(private))]));
        assert_eq!(r["inbound"]["reality_public_key"], json!(public));
        // a port that is none: the old one stays, and saving says so
        let v = vals(&[("inbound.port", json!("70000")), ("inbound.limit_gb", json!("x"))]);
        let n = apply("inbound", &a, &v);
        assert_eq!(n["inbound"]["port"], 1080);
        let errs = number_errors(&inbound_form(&g, &Map::new(), &n), &v);
        assert!(errs.len() == 2 && errs.iter().any(|e| e.contains("65535")), "{errs:?}");
        assert!(number_errors(&inbound_form(&g, &Map::new(), &n), &vals(&[("inbound.port", json!("81"))])).is_empty());
    }

    #[test]
    fn a_cards_own_value_starts_from_the_global_one() {
        let g = g();
        let a = node(&g, "a");
        let glob = vals(&[
            ("timeout", json!(300)),
            ("allowed_domains", json!(["a.com", "b.com"])),
            ("log_close", json!(true)),
        ]);
        for (k, own) in [("timeout", json!(300)), ("allowed_domains", json!(["a.com", "b.com"]))] {
            let mut v = vals(&[(&format!("follow.{k}"), json!("false"))]);
            start_own(&glob, &a, &mut v);
            assert_eq!(apply("inbound", &a, &v)["overrides"][k], own);
        }
        // (a global value that is not there: the usual one)
        let fs = inbound_form(&g, &Map::new(), &a);
        let Kind::Choice(o) = &f(&fs, "follow.timeout").kind else { panic!() };
        assert!(o[0].1.contains("120"), "{o:?}");
        let fs = inbound_form(&g, &glob, &a);
        let Kind::Choice(o) = &f(&fs, "own.log_close").kind else { panic!() };
        assert_eq!(o.len(), 3);
        for (v, want) in [("true", json!(true)), ("false", json!(false)), ("", Value::Null)] {
            assert_eq!(apply("inbound", &a, &vals(&[("own.log_close", json!(v))]))["overrides"]["log_close"], want);
        }
    }

    #[test]
    fn address_for_devices() {
        let g = g();
        for (t, k) in [("wireguard", "wg_endpoint"), ("openvpn", "ovpn_endpoint")] {
            let (from, text) = (format!("inbound.{k}_from"), format!("inbound.{k}"));
            let set = |n: &Value, v: &[(&str, &str)]| {
                let v: Map<String, Value> = v.iter().map(|(k, v)| (k.to_string(), json!(v))).collect();
                apply("inbound", n, &v)
            };
            let shown = |n: &Value| {
                let fs = inbound_form(&g, &Map::new(), n);
                (f(&fs, &from).value.clone(), f(&fs, &text).value.clone(), f(&fs, &text).visible)
            };
            let asks = |n: &Value| errors(&g, "inbound", n).iter().any(|e| e.contains("choose Automatic"));
            let auto = set(&node(&g, "a"), &[("inbound.type", t)]);
            assert_eq!(shown(&auto), (json!(""), json!(""), false));
            // "Type an address": a box, which must not stay empty
            let empty = set(&auto, &[(&from, "typed")]);
            assert_eq!(shown(&empty), (json!("typed"), json!(""), true));
            assert!(asks(&empty) && !asks(&auto));
            let own = set(&empty, &[(&from, "typed"), (&text, " vpn.example.com ")]);
            assert_eq!(own["inbound"][k], "vpn.example.com");
            assert_eq!(shown(&own), (json!("typed"), json!("vpn.example.com"), true));
            assert!(!asks(&own) && asks(&set(&own, &[(&text, "")])));
            // another choice counts, whatever was typed before; a card that is gone stays in the list
            let card = set(&own, &[(&from, "iface:Gone"), (&text, "vpn.example.com")]);
            assert_eq!(card["inbound"][k], "iface:Gone");
            assert_eq!(shown(&card), (json!("iface:Gone"), json!(""), false));
            let Kind::Choice(o) = &f(&inbound_form(&g, &Map::new(), &card), &from).kind.clone() else { panic!() };
            assert!(o.iter().any(|(v, l)| v == "iface:Gone" && l.contains("not connected")));
            assert_eq!(set(&card, &[(&from, "")])["inbound"][k], "");
            // no config with a wrong address in it
            let (add, get) =
                if t == "wireguard" { ("wgdev.add", "wgdev.conf.0") } else { ("ovdev.add", "ovdev.conf.0") };
            let mut card = card;
            on_open("inbound", &mut card);
            let card = act(&g, "inbound", &card, add, &Map::new()).unwrap().node;
            assert!(act(&g, "inbound", &card, get, &Map::new()).err().unwrap().contains("Gone"));
            let own =
                act(&g, "inbound", &set(&card, &[(&from, "typed"), (&text, "vpn.example.com")]), get, &Map::new());
            assert!(own.unwrap().show.unwrap().1.contains("vpn.example.com"));
        }
    }

    #[test]
    fn pass_through_lanes() {
        let g = g();
        let n = node(&g, "rl");
        let fs = relay_form(&g, &n);
        assert_eq!(f(&fs, "lanes_in").value, 2);
        assert!(!f(&fs, "lanes_out").visible);
        let n = apply("relay", &n, &vals(&[("lanes_in", json!("3")), ("out.0.target", json!("d"))]));
        assert_eq!(n["inputs"].as_array().unwrap().len(), 3);
        assert_eq!(n["outputs"].as_array().unwrap().len(), 3);
        assert_eq!(n["outputs"][0]["target"], "d");
        let n = apply("relay", &n, &vals(&[("routed", json!("true"))]));
        let n = apply("relay", &n, &vals(&[("lanes_out", json!("1")), ("in.2.out", json!(""))]));
        assert_eq!(n["outputs"].as_array().unwrap().len(), 1);
        assert!(n["inputs"][2]["out"].is_null());
        assert!(errors(&g, "relay", &n).is_empty());
    }

    #[test]
    fn dns_block_edits() {
        let g = graph::validate(&json!({
            "inbounds": [{"id": "c", "name": "web", "inbound": {"type": "socks5"}, "target": "L1"},
                         {"id": "c2", "name": "late", "inbound": {"type": "socks5"}, "target": "r"}],
            "routers": [{"id": "r", "name": "R", "rules": [], "default": "L2"}],
            "relays": [{"id": "d", "inputs": [{"id": "L1", "out": "O1"}, {"id": "L2", "out": "O2"}],
                        "outputs": [{"id": "O1", "target": "o"}, {"id": "O2", "target": "o"}],
                        "dns": crate::dns::new_settings()}],
            "outbounds": [{"id": "o", "name": "Direct", "outbound": {"type": "direct"}}],
        }));
        let id = "d".to_string();
        assert_eq!(node(&g, &id)["name"], json!("DNS"));
        // straight from a card it answers; behind a router it changes nothing
        assert_eq!(graph::dns_cards(&g, &id), vec!["c".to_string()]);
        let cards = graph::compile(&g);
        assert_eq!(cards[0]["dns"]["block"], json!(id));
        assert_eq!(cards[0]["exit"], json!("o"));
        assert!(cards[1].get("dns").is_none());
        let n = node(&g, &id);
        let fs = form(&g, &Map::new(), "relay", &n);
        assert_eq!(f(&fs, "dns.servers.0.address").value, json!("1.1.1.1"));
        assert!(!f(&fs, "dns.final").visible, "one server: nothing to choose");
        // add a rule, a record and a server; edit them; move and remove
        let n = act(&g, "relay", &n, "dns.add.rules", &Map::new()).unwrap().node;
        let n = act(&g, "relay", &n, "dns.add.records", &Map::new()).unwrap().node;
        let n = act(&g, "relay", &n, "dns.add.servers", &Map::new()).unwrap().node;
        assert_eq!(n["dns"]["rules"][0]["server"], n["dns"]["servers"][0]["id"]);
        let n = apply(
            "relay",
            &n,
            &vals(&[
                ("dns.rules.0.match.domain_suffix", json!("Ads.com, ads.net")),
                ("dns.rules.0.action", json!("nxdomain")),
                ("dns.records.0.name", json!("NAS.home")),
                ("dns.records.0.value", json!("192.168.0.10")),
                ("dns.servers.1.address", json!("tls://dns.google")),
                ("dns.servers.1.via", json!("o")),
                ("dns.final", json!(n["dns"]["servers"][1]["id"].clone())),
                ("dns.race", json!(true)),
            ]),
        );
        assert_eq!(n["dns"]["rules"][0]["match"]["domain_suffix"], json!(["ads.com", "ads.net"]));
        assert_eq!(n["dns"]["records"][0]["name"], json!("nas.home"));
        assert_eq!(n["dns"]["servers"][1]["via"], json!("o"));
        assert_eq!(n["dns"]["final"], n["dns"]["servers"][1]["id"]);
        assert!(errors(&g, "relay", &n).is_empty(), "{:?}", errors(&g, "relay", &n));
        let fs = form(&g, &Map::new(), "relay", &n);
        assert!(!f(&fs, "dns.rules.0.server").visible, "a blocking rule asks no server");
        assert!(f(&fs, "dns.final").visible);
        let n = act(&g, "relay", &n, "dns.servers.up.1", &Map::new()).unwrap().node;
        assert_eq!(n["dns"]["servers"][0]["address"], json!("tls://dns.google"));
        let n = act(&g, "relay", &n, "dns.records.del.0", &Map::new()).unwrap().node;
        assert_eq!(n["dns"]["records"], json!([]));
        // a wrong record value is reported
        let n = act(&g, "relay", &n, "dns.add.records", &Map::new()).unwrap().node;
        let n = apply(
            "relay",
            &n,
            &vals(&[("dns.records.0.name", json!("x.test")), ("dns.records.0.value", json!("nope"))]),
        );
        assert_eq!(errors(&g, "relay", &n).len(), 1);
    }
}
