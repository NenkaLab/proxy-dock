//! Routines: when the networks this PC is on (netwatch.rs), the time and other routines say so, what is done;
//! and what is done when that stops being so. Kept in the settings as `routines`, a JSON list:
//!
//! ```json
//! {"id": "a1b2c3d4", "name": "Office", "on": true,
//!  "when": {"all": true, "items": [{"if": "wired"}, {"if": "gateway", "ip": "10.0.0.1"},
//!                                  {"if": "group", "group": {"all": false, "items": [...]}}]},
//!  "then": [{"do": "profile", "name": "Work"}], "otherwise": [{"do": "switch", "name": "Kill", "on": true}]}
//! ```
//!
//! A routine is active while its conditions hold ("all" of them, or any one); it runs `then` when it becomes
//! active and `otherwise` when it stops. A routine marked `fallback` ("any other network") is active while no
//! other routine is. Routines may look at each other ("the routine Office is active"), never round in a circle.

use crate::i18n::tr;
use crate::netwatch::{LinkKind, NetState};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

fn yes() -> bool {
    true
}
fn is_false(b: &bool) -> bool {
    !*b
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Routine {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default = "yes")]
    pub on: bool,
    /// "any other network": active while no other routine is (its conditions are not looked at)
    #[serde(default, skip_serializing_if = "is_false")]
    pub fallback: bool,
    #[serde(default)]
    pub when: Group,
    #[serde(default)]
    pub then: Vec<Action>,
    #[serde(default)]
    pub otherwise: Vec<Action>,
}

impl Default for Routine {
    fn default() -> Self {
        Routine {
            id: String::new(),
            name: String::new(),
            on: true,
            fallback: false,
            when: Group::default(),
            then: vec![],
            otherwise: vec![],
        }
    }
}

/// Conditions that all hold (`all`) or of which one does; no conditions holds never (a routine being filled in)
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Group {
    #[serde(default = "yes")]
    pub all: bool,
    #[serde(default)]
    pub items: Vec<Cond>,
}

impl Default for Group {
    fn default() -> Self {
        Group { all: true, items: vec![] }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Cond {
    /// the condition turned round ("is not")
    #[serde(default, skip_serializing_if = "is_false")]
    pub not: bool,
    #[serde(flatten)]
    pub kind: CondKind,
}

impl Cond {
    pub fn new(kind: CondKind) -> Self {
        Cond { not: false, kind }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "if", rename_all = "snake_case")]
pub enum CondKind {
    /// a cable network is connected
    Wired,
    /// a Wi-Fi is connected: this one ("" = any)
    Wifi {
        #[serde(default)]
        name: String,
    },
    /// a network of this name (its Wi-Fi name, or the name the system gives it)
    Network {
        #[serde(default)]
        name: String,
    },
    /// this PC's address on a network is in the range ("10.20.0.0/16")
    Range {
        #[serde(default)]
        cidr: String,
    },
    /// a network's gateway is this address (or in this range)
    Gateway {
        #[serde(default)]
        ip: String,
    },
    /// no network at all
    Offline,
    /// between two times of the day ("22:00" to "06:00" goes over midnight); `to` is not included
    Time {
        #[serde(default)]
        from: String,
        #[serde(default)]
        to: String,
    },
    /// on these weekdays: bit 0 Monday ... bit 6 Sunday
    Days {
        #[serde(default)]
        days: u8,
    },
    /// another routine is active
    Routine {
        #[serde(default)]
        id: String,
    },
    /// conditions of their own ("(A and B) or C")
    Group {
        #[serde(default)]
        group: Group,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Action {
    /// load a profile (by name)
    Profile {
        #[serde(default)]
        name: String,
    },
    /// turn an IF switch on or off (by id or name)
    Switch {
        #[serde(default)]
        name: String,
        #[serde(default)]
        on: bool,
    },
    /// ProxyDock's own switch
    Power {
        #[serde(default)]
        on: bool,
    },
    /// start or stop a card (by id)
    Card {
        #[serde(default)]
        id: String,
        #[serde(default)]
        start: bool,
    },
    /// a hand-picked group uses this member (ids)
    Member {
        #[serde(default)]
        group: String,
        #[serde(default)]
        member: String,
    },
    /// a notification
    Notify {
        #[serde(default)]
        text: String,
    },
    /// what another routine does (its `then`)
    Run {
        #[serde(default)]
        id: String,
    },
}

/// What conditions are checked against
pub struct Now<'a> {
    pub net: &'a NetState,
    /// 0 = Monday ... 6 = Sunday
    pub weekday: u32,
    /// minute of the day
    pub minute: u32,
}

/// "8:05" -> minutes of the day
pub fn minute_of(t: &str) -> Option<u32> {
    crate::schedule::minute_of(t)
}

/// the address matches `want`: the same address, or in it when it is a range
fn addr_is(ip: &str, want: &str) -> bool {
    let want = want.trim();
    if want.is_empty() || ip.is_empty() {
        return false;
    }
    if want.contains('/') {
        return ip.parse().ok().is_some_and(|a| crate::ruletest::in_cidr(a, want));
    }
    match (ip.parse::<std::net::IpAddr>(), want.parse::<std::net::IpAddr>()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

fn same(a: &str, b: &str) -> bool {
    !a.is_empty() && a.trim().eq_ignore_ascii_case(b.trim())
}

/// whether one condition holds (`active`: the routines found active so far, by id)
fn holds(c: &CondKind, now: &Now, active: &HashMap<String, bool>) -> bool {
    let links = &now.net.links;
    match c {
        CondKind::Wired => links.iter().any(|l| l.kind == LinkKind::Wired),
        CondKind::Wifi { name } => links.iter().any(|l| {
            l.kind == LinkKind::Wifi && (name.trim().is_empty() || same(&l.ssid, name) || same(&l.name, name))
        }),
        CondKind::Network { name } => {
            !name.trim().is_empty() && links.iter().any(|l| same(&l.ssid, name) || same(&l.name, name))
        }
        CondKind::Range { cidr } => {
            crate::ruletest::parse_cidr(cidr.trim()).is_some() && links.iter().any(|l| addr_is(&l.ip, cidr))
        }
        CondKind::Gateway { ip } => links.iter().any(|l| addr_is(&l.gateway, ip)),
        CondKind::Offline => now.net.offline(),
        CondKind::Time { from, to } => match (minute_of(from), minute_of(to)) {
            (Some(f), Some(t)) if f < t => (f..t).contains(&now.minute),
            (Some(f), Some(t)) if f > t => now.minute >= f || now.minute < t,
            _ => false,
        },
        CondKind::Days { days } => days & (1 << now.weekday.min(6)) != 0,
        CondKind::Routine { id } => active.get(id).copied().unwrap_or(false),
        CondKind::Group { group } => group_holds(group, now, active),
    }
}

fn group_holds(g: &Group, now: &Now, active: &HashMap<String, bool>) -> bool {
    if g.items.is_empty() {
        return false;
    }
    let one = |c: &Cond| holds(&c.kind, now, active) != c.not;
    if g.all { g.items.iter().all(one) } else { g.items.iter().any(one) }
}

/// the routine ids a group looks at (nested groups too)
fn refs(g: &Group, out: &mut Vec<String>) {
    for c in &g.items {
        match &c.kind {
            CondKind::Routine { id } => out.push(id.clone()),
            CondKind::Group { group } => refs(group, out),
            _ => {}
        }
    }
}

/// The routines that look round in a circle (each one in a circle, by index), and the ones that look at a
/// routine that is not there or is "any other network"
fn broken(list: &[Routine]) -> HashSet<usize> {
    let by_id: HashMap<&str, usize> = list.iter().enumerate().map(|(i, r)| (r.id.as_str(), i)).collect();
    let mut bad = HashSet::new();
    // 0 not seen, 1 on the path, 2 done
    fn visit(
        i: usize,
        list: &[Routine],
        by_id: &HashMap<&str, usize>,
        state: &mut [u8],
        bad: &mut HashSet<usize>,
        path: &mut Vec<usize>,
    ) {
        state[i] = 1;
        path.push(i);
        let mut ids = vec![];
        refs(&list[i].when, &mut ids);
        for id in ids {
            match by_id.get(id.as_str()) {
                Some(&j) if list[j].fallback => {
                    bad.insert(i);
                }
                Some(&j) => match state[j] {
                    0 => visit(j, list, by_id, state, bad, path),
                    1 => {
                        let from = path.iter().position(|&p| p == j).unwrap_or(0);
                        bad.extend(path[from..].iter().copied());
                    }
                    _ => {}
                },
                None => {
                    bad.insert(i);
                }
            }
        }
        path.pop();
        state[i] = 2;
    }
    let mut state = vec![0u8; list.len()];
    for i in 0..list.len() {
        if state[i] == 0 && !list[i].fallback {
            visit(i, list, &by_id, &mut state, &mut bad, &mut vec![]);
        }
    }
    bad
}

/// Which routines are active now (by index): each after the routines it looks at; routines that are off, look
/// round in a circle or at nothing are not; then "any other network" while no other one is
pub fn evaluate(list: &[Routine], now: &Now) -> Vec<bool> {
    let bad = broken(list);
    let by_id: HashMap<&str, usize> = list.iter().enumerate().map(|(i, r)| (r.id.as_str(), i)).collect();
    let mut out: Vec<Option<bool>> = vec![None; list.len()];
    let mut active: HashMap<String, bool> = HashMap::new();
    fn eval(
        i: usize,
        list: &[Routine],
        now: &Now,
        bad: &HashSet<usize>,
        by_id: &HashMap<&str, usize>,
        out: &mut Vec<Option<bool>>,
        active: &mut HashMap<String, bool>,
    ) -> bool {
        if let Some(v) = out[i] {
            return v;
        }
        let r = &list[i];
        let v = if !r.on || r.fallback || bad.contains(&i) {
            false
        } else {
            let mut ids = vec![];
            refs(&r.when, &mut ids);
            for id in ids {
                if let Some(&j) = by_id.get(id.as_str()) {
                    let x = eval(j, list, now, bad, by_id, out, active);
                    active.insert(id, x);
                }
            }
            group_holds(&r.when, now, active)
        };
        out[i] = Some(v);
        active.insert(r.id.clone(), v);
        v
    }
    for i in 0..list.len() {
        eval(i, list, now, &bad, &by_id, &mut out, &mut active);
    }
    let any = list.iter().zip(&out).any(|(r, v)| !r.fallback && *v == Some(true));
    list.iter().zip(out).map(|(r, v)| if r.fallback { r.on && !any } else { v.unwrap_or(false) }).collect()
}

/// What runs: the routines that stopped (`otherwise`) first, then the ones that started (`then`), each in list
/// order, as (index, started). On the first look (`first`) only the started ones: nothing was undone. A routine
/// turned off stops without its `otherwise`.
pub fn changes(list: &[Routine], was: &HashSet<String>, now: &[bool], first: bool) -> Vec<(usize, bool)> {
    let stopped = list
        .iter()
        .zip(now)
        .enumerate()
        .filter(|(_, (r, a))| !first && r.on && !**a && was.contains(&r.id))
        .map(|(i, _)| (i, false));
    let started =
        list.iter().zip(now).enumerate().filter(|(_, (r, a))| **a && !was.contains(&r.id)).map(|(i, _)| (i, true));
    stopped.chain(started).collect()
}

/// The actions of `changes`, by routine: "run another routine" opened up (each routine once), one profile in
/// all (the first)
pub fn plan(list: &[Routine], changes: &[(usize, bool)]) -> Vec<(usize, bool, Vec<Action>)> {
    let by_id: HashMap<&str, usize> = list.iter().enumerate().map(|(i, r)| (r.id.as_str(), i)).collect();
    let mut profile = false;
    let mut out = vec![];
    fn expand(
        acts: &[Action],
        list: &[Routine],
        by_id: &HashMap<&str, usize>,
        seen: &mut HashSet<usize>,
        profile: &mut bool,
        out: &mut Vec<Action>,
    ) {
        for a in acts {
            match a {
                Action::Run { id } => {
                    if let Some(&j) = by_id.get(id.as_str())
                        && seen.insert(j)
                    {
                        expand(&list[j].then, list, by_id, seen, profile, out);
                    }
                }
                Action::Profile { .. } if std::mem::replace(profile, true) => {}
                _ => out.push(a.clone()),
            }
        }
    }
    for &(i, started) in changes {
        let r = &list[i];
        let mut acts = vec![];
        let mut seen = HashSet::from([i]);
        expand(if started { &r.then } else { &r.otherwise }, list, &by_id, &mut seen, &mut profile, &mut acts);
        out.push((i, started, acts));
    }
    out
}

/// whether any routine that is on looks at the time (then routines are looked at every minute)
pub fn uses_time(list: &[Routine]) -> bool {
    fn g(x: &Group) -> bool {
        x.items.iter().any(|c| match &c.kind {
            CondKind::Time { .. } | CondKind::Days { .. } => true,
            CondKind::Group { group } => g(group),
            _ => false,
        })
    }
    list.iter().any(|r| r.on && !r.fallback && g(&r.when))
}

/// Each routine an id of its own (a new one, or two with the same id after a copy)
pub fn ensure_ids(list: &mut [Routine]) -> bool {
    let mut seen = HashSet::new();
    let mut changed = false;
    for r in list.iter_mut() {
        if r.id.is_empty() || !seen.insert(r.id.clone()) {
            loop {
                let id = crate::util::random_hex(4);
                if seen.insert(id.clone()) {
                    r.id = id;
                    break;
                }
            }
            changed = true;
        }
    }
    changed
}

/// The routines in the settings (`routines`; one that cannot be read is left out), or, before they were moved
/// (`routines_moved`, config.rs does it once), the 3.12 rule text
pub fn load(glob: &serde_json::Map<String, serde_json::Value>) -> Vec<Routine> {
    let list: Vec<Routine> = glob
        .get("routines")
        .and_then(|v| v.as_array())
        .into_iter()
        .flatten()
        .filter_map(|r| serde_json::from_value(r.clone()).ok())
        .collect();
    if list.is_empty() && glob.get("routines_moved").and_then(|v| v.as_bool()) != Some(true) {
        return from_legacy(glob.get("network_rules").and_then(|v| v.as_str()).unwrap_or(""));
    }
    list
}

/// The 3.12 rule text as routines: a network name, an address range, or any other network; profiles and switches
pub fn from_legacy(text: &str) -> Vec<Routine> {
    use crate::netwatch::legacy::{self, When};
    let mut out: Vec<Routine> = legacy::routines(text)
        .into_iter()
        .map(|l| {
            let (name, fallback, when) = match l.when {
                When::Name(n) => (n.clone(), false, vec![Cond::new(CondKind::Network { name: n })]),
                When::Range(c) => (c.clone(), false, vec![Cond::new(CondKind::Range { cidr: c })]),
                When::Other => (String::new(), true, vec![]),
            };
            let then = l
                .actions
                .into_iter()
                .map(|a| match a {
                    legacy::Action::Profile(name) => Action::Profile { name },
                    legacy::Action::Switch(name, on) => Action::Switch { name, on },
                })
                .collect();
            Routine {
                id: String::new(),
                name,
                on: l.on,
                fallback,
                when: Group { all: true, items: when },
                then,
                otherwise: vec![],
            }
        })
        .collect();
    ensure_ids(&mut out);
    out
}

/// What is wrong with the routines, a line each ("Routine 'Office': ..."), for the log
pub fn problems(list: &[Routine]) -> Vec<String> {
    let mut out = vec![];
    let bad = broken(list);
    let ids: HashSet<&str> = list.iter().map(|r| r.id.as_str()).collect();
    for (i, r) in list.iter().enumerate() {
        let mut why: Vec<String> = vec![];
        if !r.fallback {
            if r.when.items.is_empty() {
                why.push(tr("it has no conditions"));
            }
            check_group(&r.when, &mut why);
        }
        if bad.contains(&i) {
            why.push(tr("it looks at a routine that is missing, is \"any other network\", or looks back at it"));
        }
        for a in r.then.iter().chain(&r.otherwise) {
            if let Action::Run { id } = a
                && !ids.contains(id.as_str())
            {
                why.push(tr("it runs a routine that is missing"));
            }
        }
        if r.then.is_empty() && r.otherwise.is_empty() {
            why.push(tr("it does nothing"));
        }
        for w in why {
            out.push(tr("Routine '{name}': {why}").replace("{name}", &title(r)).replace("{why}", &w));
        }
    }
    out
}

fn check_group(g: &Group, why: &mut Vec<String>) {
    for c in &g.items {
        match &c.kind {
            CondKind::Range { cidr } if crate::ruletest::parse_cidr(cidr.trim()).is_none() => {
                why.push(tr("'{v}' is not an address range").replace("{v}", cidr))
            }
            CondKind::Gateway { ip }
                if ip.trim().parse::<std::net::IpAddr>().is_err()
                    && crate::ruletest::parse_cidr(ip.trim()).is_none() =>
            {
                why.push(tr("'{v}' is not an address").replace("{v}", ip))
            }
            CondKind::Time { from, to }
                if minute_of(from).is_none() || minute_of(to).is_none() || from.trim() == to.trim() =>
            {
                why.push(tr("the times are written as HH:MM, two different ones"))
            }
            CondKind::Days { days } if days & 0x7f == 0 => why.push(tr("no day is picked")),
            CondKind::Network { name } if name.trim().is_empty() => why.push(tr("a network name is empty")),
            CondKind::Group { group } => {
                if group.items.is_empty() {
                    why.push(tr("a group of conditions is empty"));
                }
                check_group(group, why);
            }
            _ => {}
        }
    }
}

/// a routine's name, or what it is when it has none
pub fn title(r: &Routine) -> String {
    if !r.name.trim().is_empty() {
        return r.name.trim().to_string();
    }
    if r.fallback {
        return tr("Any other network");
    }
    tr("New routine")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::netwatch::Link;

    fn net(links: &[(LinkKind, &str, &str, &str)]) -> NetState {
        NetState {
            links: links
                .iter()
                .map(|(k, ssid, ip, gw)| Link {
                    kind: *k,
                    alias: "x".into(),
                    ssid: ssid.to_string(),
                    name: if ssid.is_empty() { "Network 2".into() } else { ssid.to_string() },
                    ip: ip.to_string(),
                    gateway: gw.to_string(),
                })
                .collect(),
        }
    }

    fn r(id: &str, all: bool, items: Vec<Cond>, then: Vec<Action>) -> Routine {
        Routine { id: id.into(), name: id.into(), when: Group { all, items }, then, ..Default::default() }
    }
    fn c(k: CondKind) -> Cond {
        Cond::new(k)
    }
    fn not(k: CondKind) -> Cond {
        Cond { not: true, kind: k }
    }
    fn profile(n: &str) -> Action {
        Action::Profile { name: n.into() }
    }

    #[test]
    fn conditions() {
        let office = net(&[(LinkKind::Wired, "", "10.0.3.4", "10.0.0.1"), (LinkKind::Wifi, "Guest", "172.16.0.5", "")]);
        let home = net(&[(LinkKind::Wifi, "HomeWiFi", "192.168.0.23", "192.168.0.1")]);
        let off = NetState::default();
        let at = |n: &NetState, k: CondKind| {
            let now = Now { net: n, weekday: 2, minute: 9 * 60 };
            holds(&k, &now, &HashMap::new())
        };
        assert!(at(&office, CondKind::Wired) && !at(&home, CondKind::Wired));
        assert!(
            at(&office, CondKind::Wifi { name: "".into() }) && at(&home, CondKind::Wifi { name: "homewifi".into() })
        );
        assert!(!at(&office, CondKind::Wifi { name: "HomeWiFi".into() }));
        assert!(at(&office, CondKind::Network { name: "Network 2".into() }));
        assert!(at(&office, CondKind::Range { cidr: "10.0.0.0/16".into() }));
        assert!(!at(&office, CondKind::Range { cidr: "nonsense".into() }));
        assert!(
            at(&office, CondKind::Gateway { ip: "10.0.0.1".into() })
                && !at(&home, CondKind::Gateway { ip: "10.0.0.1".into() })
        );
        assert!(at(&home, CondKind::Gateway { ip: "192.168.0.0/24".into() }));
        assert!(at(&off, CondKind::Offline) && !at(&home, CondKind::Offline));
        assert!(!at(&off, CondKind::Wifi { name: "".into() }));
        // 09:00 Wednesday
        assert!(at(&home, CondKind::Time { from: "8:30".into(), to: "18:00".into() }));
        assert!(!at(&home, CondKind::Time { from: "9:01".into(), to: "18:00".into() }));
        assert!(!at(&home, CondKind::Time { from: "22:00".into(), to: "06:00".into() }));
        assert!(at(&home, CondKind::Time { from: "22:00".into(), to: "09:30".into() }));
        assert!(at(&home, CondKind::Days { days: 0b0011111 }) && !at(&home, CondKind::Days { days: 0b1100000 }));
    }

    #[test]
    fn groups_not_and_chains() {
        let office = net(&[(LinkKind::Wired, "", "10.0.3.4", "10.0.0.1")]);
        let now = Now { net: &office, weekday: 0, minute: 600 };
        let list = vec![
            // wired and the office gateway
            r(
                "office",
                true,
                vec![c(CondKind::Wired), c(CondKind::Gateway { ip: "10.0.0.1".into() })],
                vec![profile("Work")],
            ),
            // the office routine and (not Wi-Fi, or offline)
            r(
                "chain",
                true,
                vec![
                    c(CondKind::Routine { id: "office".into() }),
                    c(CondKind::Group {
                        group: Group {
                            all: false,
                            items: vec![not(CondKind::Wifi { name: "".into() }), c(CondKind::Offline)],
                        },
                    }),
                ],
                vec![Action::Switch { name: "Kill".into(), on: false }],
            ),
            // looks at a routine further down (order does not matter)
            r("late", true, vec![c(CondKind::Routine { id: "office2".into() })], vec![]),
            Routine { on: false, ..r("office2", true, vec![c(CondKind::Wired)], vec![]) },
            r("empty", true, vec![], vec![profile("X")]),
            Routine { id: "else".into(), fallback: true, then: vec![profile("Travel")], ..Default::default() },
        ];
        // (office2 is off, so late is not active either)
        assert_eq!(evaluate(&list, &now), [true, true, false, false, false, false]);
        let home = net(&[(LinkKind::Wifi, "Home", "192.168.0.2", "192.168.0.1")]);
        let now = Now { net: &home, weekday: 0, minute: 600 };
        assert_eq!(evaluate(&list, &now), [false, false, false, false, false, true]);
    }

    #[test]
    fn circles_and_missing() {
        let n = net(&[(LinkKind::Wired, "", "10.0.0.2", "10.0.0.1")]);
        let now = Now { net: &n, weekday: 0, minute: 0 };
        let list = vec![
            r("a", true, vec![c(CondKind::Routine { id: "b".into() })], vec![profile("A")]),
            r("b", true, vec![c(CondKind::Routine { id: "a".into() })], vec![profile("B")]),
            Routine { on: false, ..r("c", true, vec![c(CondKind::Routine { id: "a".into() })], vec![profile("C")]) },
            r("d", true, vec![c(CondKind::Routine { id: "gone".into() })], vec![profile("D")]),
            r("e", true, vec![c(CondKind::Routine { id: "f".into() })], vec![profile("E")]),
            Routine { id: "f".into(), fallback: true, then: vec![profile("F")], ..Default::default() },
            r("g", true, vec![c(CondKind::Wired)], vec![profile("G")]),
        ];
        assert_eq!(broken(&list), HashSet::from([0, 1, 3, 4]));
        assert_eq!(evaluate(&list, &now), [false, false, false, false, false, false, true]);
        let p = problems(&list);
        assert!(p.iter().filter(|l| l.contains("looks at a routine")).count() == 4, "{p:?}");
    }

    #[test]
    fn changes_and_plan() {
        let list = vec![
            Routine {
                id: "home".into(),
                then: vec![profile("Home"), Action::Run { id: "safe".into() }],
                otherwise: vec![Action::Power { on: false }],
                ..Default::default()
            },
            Routine {
                id: "work".into(),
                then: vec![profile("Work"), Action::Notify { text: "hi".into() }],
                ..Default::default()
            },
            Routine {
                id: "safe".into(),
                then: vec![Action::Switch { name: "Kill".into(), on: true }, Action::Run { id: "home".into() }],
                ..Default::default()
            },
        ];
        let was = HashSet::from(["home".to_string()]);
        // home stopped, work started
        let ch = changes(&list, &was, &[false, true, false], false);
        assert_eq!(ch, [(0, false), (1, true)]);
        // the first look: only what started
        assert_eq!(changes(&list, &was, &[false, true, false], true), [(1, true)]);
        // turned off: stops quietly
        let mut off = list.clone();
        off[0].on = false;
        assert_eq!(changes(&off, &was, &[false, false, false], false), []);
        let p = plan(&list, &ch);
        assert_eq!(p[0].2, [Action::Power { on: false }]);
        assert_eq!(p[1].2, [profile("Work"), Action::Notify { text: "hi".into() }]);
        // home starting: its profile, then safe's actions (safe running home again is not followed)
        let p = plan(&list, &[(0, true), (1, true)]);
        assert_eq!(p[0].2, [profile("Home"), Action::Switch { name: "Kill".into(), on: true }]);
        // (one profile in all: Work is left out)
        assert_eq!(p[1].2, [Action::Notify { text: "hi".into() }]);
    }

    #[test]
    fn json_and_legacy() {
        let text =
            "HomeWiFi = Home\nHomeWiFi = switch Kill off\n10.20.0.0/16 = Work\n#off Cafe = switch Kill on\n* = Travel";
        let list = from_legacy(text);
        assert_eq!(list.len(), 4);
        assert!(list.iter().all(|r| r.id.len() == 8));
        assert_eq!(list[0].when.items, [c(CondKind::Network { name: "HomeWiFi".into() })]);
        assert_eq!(list[0].then, [profile("Home"), Action::Switch { name: "Kill".into(), on: false }]);
        assert!(!list[2].on && list[3].fallback);
        // the same as 3.12 did on the same networks
        let at = |name: &str, ip: &str| {
            let n = net(&[(LinkKind::Wifi, name, ip, "")]);
            let a = evaluate(&list, &Now { net: &n, weekday: 0, minute: 0 });
            let ch: Vec<(usize, bool)> = a.iter().enumerate().filter(|(_, x)| **x).map(|(i, _)| (i, true)).collect();
            plan(&list, &ch).into_iter().flat_map(|(_, _, a)| a).collect::<Vec<_>>()
        };
        assert_eq!(at("homewifi", "192.168.0.2"), [profile("Home"), Action::Switch { name: "Kill".into(), on: false }]);
        assert_eq!(at("Office", "10.20.3.4"), [profile("Work")]);
        assert_eq!(at("Cafe", "172.16.0.9"), [profile("Travel")]);
        assert_eq!(at("HomeWiFi", "10.20.0.1"), [profile("Home"), Action::Switch { name: "Kill".into(), on: false }]);
        // JSON round trip, with the short forms
        let v = serde_json::to_value(&list).unwrap();
        assert_eq!(v[0]["when"]["items"][0], serde_json::json!({"if": "network", "name": "HomeWiFi"}));
        assert_eq!(v[0]["then"][1], serde_json::json!({"do": "switch", "name": "Kill", "on": false}));
        assert_eq!(serde_json::from_value::<Vec<Routine>>(v).unwrap(), list);
        let one: Routine =
            serde_json::from_value(serde_json::json!({"when": {"items": [{"if": "wired", "not": true}]}})).unwrap();
        assert!(one.on && one.when.all && one.when.items == [not(CondKind::Wired)]);
        // load: the list when there is one, else the old text
        let mut g = serde_json::Map::new();
        g.insert("network_rules".into(), serde_json::json!(text));
        assert_eq!(load(&g).len(), 4);
        g.insert("routines".into(), serde_json::json!([{"id": "x", "fallback": true}, {"when": "junk"}]));
        assert_eq!(load(&g).len(), 1);
        // moved and then all deleted: the old text does not come back
        g.insert("routines".into(), serde_json::json!([]));
        g.insert("routines_moved".into(), serde_json::json!(true));
        assert!(load(&g).is_empty());
        // the settings move it once, with ids that stay
        let v = crate::config::validate_global(&serde_json::json!({"network_rules": text}));
        assert_eq!(v["routines"].as_array().map(Vec::len), Some(4));
        assert_eq!(v["routines_moved"], serde_json::json!(true));
        let again = crate::config::validate_global(&serde_json::Value::Object(v.clone()));
        assert_eq!(again["routines"], v["routines"]);
    }

    #[test]
    fn time_use_and_ids() {
        let mut list = vec![
            r(
                "",
                true,
                vec![c(CondKind::Group { group: Group { all: true, items: vec![c(CondKind::Days { days: 1 })] } })],
                vec![],
            ),
            r("a", true, vec![], vec![]),
            r("a", true, vec![], vec![]),
        ];
        assert!(uses_time(&list));
        list[0].on = false;
        assert!(!uses_time(&list));
        assert!(ensure_ids(&mut list));
        let ids: HashSet<&str> = list.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids.len(), 3);
        assert!(!ensure_ids(&mut list));
    }
}
