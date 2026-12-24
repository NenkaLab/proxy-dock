//! What the canvas says of a card ("not connected" or not) against where its traffic goes once compiled: every inbound
//! type over every kind of way to an exit, wired as the window does it (`edit::connect`).

use routedock_core::graph::{self, Obj};
use routedock_core::{canvas, checks, config, edit, manager};
use serde_json::{Value, json};

const UUID: &str = "0b5b8d9e-1234-4567-89ab-0123456789ab";

/// a card's settings, complete enough to start
fn inbound(t: &str, port: i64) -> Value {
    json!({"type": t, "host": "127.0.0.1", "port": port, "ss_password": "MDEyMzQ1Njc4OTAxMjM0NTY3ODkwMTIzNDU2Nzg5MDE=",
        "hy2_password": "hpw", "srv_uuid": UUID, "srv_password": "pw", "fwd_host": "192.0.2.1", "fwd_port": 22})
}

/// Card "c" of type `t`, a card of every type to relay into ("to-<type>"), two exits, and blocks for every way.
fn board(t: &str) -> Obj {
    let mut cards = vec![json!({"id": "c", "name": "Card", "inbound": inbound(t, 1080)})];
    for (i, k) in config::INBOUND_TYPES.iter().enumerate() {
        cards.push(json!({"id": format!("to-{k}"), "name": format!("To {k}"), "inbound": inbound(k, 2000 + i as i64),
            "target": "direct"}));
    }
    let rule = |id: &str| json!([{"id": id, "name": "a rule", "match": {"domain": ["a.test"]}}]);
    let port = |id: &str, name: &str| json!({"id": id, "name": name, "inputs": [{"id": format!("{id}-lane")}]});
    graph::validate(&json!({
        "inbounds": cards,
        "outbounds": [
            {"id": "exit", "name": "Exit", "outbound": {"type": "socks5", "host": "192.0.2.9", "port": 1081}},
            {"id": "direct", "name": "Direct", "outbound": {"type": "direct"}},
        ],
        "routers": [
            {"id": "router", "name": "Router", "rules": rule("x1")},
            {"id": "if", "name": "Sites", "style": "if", "rules": rule("x2")},
            {"id": "on", "name": "On", "style": "if", "switch": true, "switch_on": true, "rules": rule("x3")},
            {"id": "off", "name": "Off", "style": "if", "switch": true, "switch_on": false, "rules": rule("x4")},
        ],
        "relays": [
            {"id": "pass", "name": "Pass", "inputs": [{"id": "p1"}, {"id": "p2"}]},
            {"id": "air", "name": "Air in", "name_out": "Air out", "wireless": true, "number": 1,
                "inputs": [{"id": "air-lane"}]},
            {"id": "dns", "name": "Lookups", "inputs": [{"id": "dns-lane"}],
                "dns": {"servers": [{"id": "s", "address": "1.1.1.1"}], "final": "s"}},
            port("outer", "In"), port("inner", "In"),
        ],
        "groups": [
            {"id": "g1", "name": "Outside", "members": ["router", "if"], "collapsed": true,
                "ports": {"in": ["outer"], "out": []}},
            {"id": "g2", "name": "Inside", "members": ["on", "off"], "ports": {"in": ["inner"], "out": []}},
        ],
    }))
}

fn compiled(g: &Obj, id: &str) -> Value {
    graph::compile(g).into_iter().map(Value::Object).find(|p| p["id"] == json!(id)).unwrap()
}

/// the lines of card `id`'s block that warn, as the controller has the canvas built
fn warnings(g: &Obj, id: &str) -> Vec<String> {
    let unlinked = compiled(g, id)["unlinked"] == json!(true);
    let v = canvas::build(g, &|_| String::new(), &|c| c == id && unlinked);
    let n = v.nodes.iter().find(|n| n.key == id).unwrap();
    // (the first line is the type and the address)
    n.lines[1..].iter().map(|l| l.0.clone()).collect()
}

/// a way from the card: its links in order (block, output, block, input)
type Links = &'static [(&'static str, usize, &'static str, usize)];

const TO_EXIT: [(&str, Links); 10] = [
    ("straight to the exit", &[("c", 0, "exit", 0)]),
    ("router", &[("c", 0, "router", 0), ("router", 0, "direct", 0), ("router", 1, "exit", 0)]),
    ("IF, both sides", &[("c", 0, "if", 0), ("if", 0, "direct", 0), ("if", 1, "exit", 0)]),
    ("switch on (then)", &[("c", 0, "on", 0), ("on", 0, "exit", 0)]),
    ("switch off (else)", &[("c", 0, "off", 0), ("off", 1, "exit", 0)]),
    ("group port", &[("c", 0, "outer", 0), ("outer", 0, "router", 0), ("router", 1, "exit", 0)]),
    (
        "a group's port into another's",
        &[("c", 0, "outer", 0), ("outer", 0, "inner", 0), ("inner", 0, "on", 0), ("on", 0, "exit", 0)],
    ),
    ("pass-through", &[("c", 0, "pass", 1), ("pass", 1, "exit", 0)]),
    ("wireless pair", &[("c", 0, "air", 0), ("air/out", 0, "exit", 0)]),
    ("DNS block", &[("c", 0, "dns", 0), ("dns", 0, "exit", 0)]),
];

/// ways that are wired at the card and end before an exit, and the block where they do
const CUT: [(&str, Links, &str); 8] = [
    (
        "router with a rule and no default",
        &[("c", 0, "outer", 0), ("outer", 0, "router", 0), ("router", 0, "exit", 0)],
        "Router",
    ),
    ("IF without its else", &[("c", 0, "if", 0), ("if", 0, "exit", 0)], "Sites"),
    ("switch on, only else wired", &[("c", 0, "on", 0), ("on", 1, "exit", 0)], "On"),
    ("switch off, only then wired", &[("c", 0, "off", 0), ("off", 0, "exit", 0)], "Off"),
    ("group port to nothing", &[("c", 0, "outer", 0)], "Outside"),
    ("pass-through to nothing", &[("c", 0, "pass", 0), ("pass", 1, "exit", 0)], "Pass"),
    ("wireless pair to nothing", &[("c", 0, "air", 0)], "Air out"),
    ("DNS block to nothing", &[("c", 0, "dns", 0)], "Lookups"),
];

fn wire(g: &mut Obj, links: Links) {
    for (from, out, to, inp) in links {
        edit::connect(g, from, *out, to, *inp).unwrap_or_else(|e| panic!("{from}:{out} -> {to}:{inp}: {e}"));
    }
}

/// Several cards into one group's input port, as many as there are types: each leads where the port does, and each
/// says so when that is nowhere.
#[test]
fn cards_of_every_type_share_one_group_port() {
    let mut g = board("socks5");
    for t in config::INBOUND_TYPES {
        edit::connect(&mut g, &format!("to-{t}"), 0, "outer", 0).unwrap();
    }
    wire(&mut g, &[("outer", 0, "router", 0), ("router", 0, "direct", 0)]);
    for t in config::INBOUND_TYPES.iter().filter(|t| **t != "dns") {
        let id = format!("to-{t}");
        assert_eq!(compiled(&g, &id)["unlinked"], json!(true), "{t}");
        let said = warnings(&g, &id).join(" / ");
        assert!(said.contains("Outside › Router") && said.contains("Default"), "{t}: {said}");
    }
    wire(&mut g, &[("router", 1, "exit", 0)]);
    for t in config::INBOUND_TYPES.iter().filter(|t| **t != "dns") {
        let id = format!("to-{t}");
        assert_eq!(compiled(&g, &id)["exit"], json!("exit"), "{t}");
        assert_eq!(warnings(&g, &id), Vec::<String>::new(), "{t}");
    }
}

#[test]
fn every_type_over_every_way_to_an_exit() {
    for t in config::INBOUND_TYPES {
        for (way, links) in TO_EXIT {
            let mut g = board(t);
            wire(&mut g, links);
            // (as it comes back from the settings file)
            let g = graph::validate(&Value::Object(g));
            let p = compiled(&g, "c");
            let at = format!("{t}, {way}");
            assert_eq!((&p["unlinked"], warnings(&g, "c").len()), (&json!(false), 0), "{at}");
            if t == "dns" {
                // it answers lookups itself: no exit, but the settings of a DNS block on its way
                assert_eq!((&p["exit"], p["dns"].is_object()), (&Value::Null, way == "DNS block"), "{at}");
                continue;
            }
            assert_eq!((&p["exit"], &p["outbound"]["host"]), (&json!("exit"), &json!("192.0.2.9")), "{at}");
            assert_eq!(p["dns"].is_object(), way == "DNS block", "{at}");
            assert!(manager::summary(&p).ends_with("192.0.2.9:1081"), "{at}: {}", manager::summary(&p));
        }
    }
}

#[test]
fn every_type_says_where_its_way_is_cut() {
    for t in config::INBOUND_TYPES {
        for (way, links, end) in CUT {
            let mut g = board(t);
            wire(&mut g, links);
            let p = compiled(&g, "c");
            let (at, said) = (format!("{t}, {way}"), warnings(&g, "c"));
            if t == "dns" {
                assert_eq!((&p["unlinked"], said.len()), (&json!(false), 0), "{at}: a DNS server needs no exit");
                continue;
            }
            assert_eq!((&p["unlinked"], &p["exit"]), (&json!(true), &Value::Null), "{at}");
            assert!(said.len() == 2 && said[0].contains(end), "{at}: {said:?}");
            assert!(!said.contains(&"not connected".to_string()), "{at}: it is wired");
            // the list and the error at the start say the same, not "Direct"
            assert!(manager::summary(&p).ends_with("→ not connected"), "{at}: {}", manager::summary(&p));
            assert!(checks::check_proxy(&p, &[]).iter().any(|e| e.contains(end)), "{at}");
        }
        // no link at all
        let g = board(t);
        let said: &[&str] = if t == "dns" { &[] } else { &["not connected"] };
        assert_eq!(warnings(&g, "c"), said, "{t}");
    }
}

/// A card into another card: the outbound made for it can sign in there, or the link is refused with the reason.
#[test]
fn every_type_relays_into_every_type() {
    const NO: [&str; 5] = ["wireguard", "openvpn", "forward", "tun", "dns"];
    for t in config::INBOUND_TYPES {
        for to in config::INBOUND_TYPES {
            let (at, id) = (format!("{t} into {to}"), format!("to-{to}"));
            let mut g = board(t);
            let r = edit::connect(&mut g, "c", 0, &id, 0);
            if NO.contains(&to) {
                let e = r.expect_err(&at);
                assert!(e.contains("cannot relay into it"), "{at}: {e}");
                assert_eq!(graph::find(&g, "c").unwrap().1["target"], Value::Null, "{at}");
                // a settings file that has the link already: no way out, and never Direct in silence
                edit_target(&mut g, &id);
                let p = compiled(&g, "c");
                assert_eq!(p["unlinked"], json!(t != "dns"), "{at}");
                assert_eq!(warnings(&g, "c").len(), if t == "dns" { 0 } else { 2 }, "{at}");
                continue;
            }
            r.unwrap_or_else(|e| panic!("{at}: {e}"));
            let p = compiled(&g, "c");
            assert_eq!((&p["unlinked"], warnings(&g, "c").len()), (&json!(false), 0), "{at}");
            if t == "dns" {
                continue;
            }
            let ob = &p["outbound"];
            let kind = if to == "mixed" { "socks5" } else { to };
            let port = &graph::find(&g, &id).unwrap().1["inbound"]["port"];
            assert_eq!((&ob["type"], &ob["port"]), (&json!(kind), port), "{at}");
            assert_eq!(checks::outbound_errors(ob), Vec::<String>::new(), "{at}");
        }
    }
}

fn edit_target(g: &mut Obj, to: &str) {
    let cards = g["inbounds"].as_array_mut().unwrap();
    cards.iter_mut().find(|n| n["id"] == json!("c")).unwrap()["target"] = json!(to);
}

/// what cannot go behind a group's port or a router says why
#[test]
fn a_port_or_a_rule_into_a_card_is_refused_with_the_reason() {
    for t in config::INBOUND_TYPES {
        let mut g = board("socks5");
        for from in ["outer", "pass", "air/out", "dns", "router", "if"] {
            let e = edit::connect(&mut g, from, 0, &format!("to-{t}"), 0).unwrap_err();
            assert!(e.len() > "Cannot connect: ".len(), "{from} into {t}: {e}");
        }
    }
}

/// the block's line, the list's line and a new card's name write a type the same way
#[test]
fn types_are_named_alike_everywhere() {
    for (t, name) in
        [("vless", "VLESS"), ("vmess", "VMess"), ("trojan", "Trojan"), ("tuic", "TUIC"), ("anytls", "AnyTLS")]
    {
        assert_eq!(edit::inbound_label(t), name);
    }
    for t in config::INBOUND_TYPES {
        let mut g = board("socks5");
        let id = edit::add_inbound(&mut g, t, 0.0, 0.0);
        let label = edit::inbound_label(t);
        assert_eq!(graph::find(&g, &id).unwrap().1["name"], json!(label));
        assert!(manager::summary(&compiled(&g, &id)).starts_with(&format!("{label} ")), "{t}");
    }
}

/// The connection and speed tests of a card: through the card itself, or, where it is no proxy, by the same way out;
/// never Direct in silence.
#[test]
fn a_cards_test_goes_its_way_or_says_why_not() {
    for t in config::INBOUND_TYPES {
        let mut g = board(t);
        wire(&mut g, &[("c", 0, "router", 0), ("router", 0, "direct", 0), ("router", 1, "exit", 0)]);
        let p = compiled(&g, "c");
        let bridge = routedock_core::probe::bridge_as(&p, 4000, "test");
        if t == "forward" || t == "dns" {
            assert!(bridge.is_err_and(|e| e.contains("cannot be tested")), "{t}");
            continue;
        }
        let b = bridge.unwrap();
        assert_eq!(
            (&b["id"], &b["inbound"]["type"], &b["inbound"]["port"]),
            (&json!("test"), &json!("socks5"), &json!(4000))
        );
        if ["tun", "wireguard", "openvpn"].contains(&t) {
            assert_eq!((&b["outbound"], &b["routes"], &b["dns"]), (&p["outbound"], &p["routes"], &p["dns"]), "{t}");
            assert_eq!(b["routes"].as_array().unwrap().len(), 1, "{t}");
        } else {
            assert_eq!((&b["outbound"]["host"], &b["outbound"]["port"]), (&json!("127.0.0.1"), &json!(1080)), "{t}");
        }
        assert_eq!(checks::outbound_errors(&b["outbound"]), Vec::<String>::new(), "{t}");
    }
}
