//! The routines as the page shows and edits them, pure: the core's list (routedock_core::routines), which are active,
//! what conditions and steps can pick, and the one being edited. An edit is a draft: the core acts on a routine
//! only once it is saved, so a half-made one never runs.

use std::collections::HashMap;

use routedock_core::{
    i18n::tr,
    routines::{Cond, CondKind, End, Group, MOST_WAIT, Routine, Start, Step, ensure_ids, problems, title},
};
use serde_json::{Value, json};

pub const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const WORKDAYS: u8 = 0b001_1111;

/// (id, name)
type Named = (String, String);

/// What conditions and steps can pick, and the network this PC is on.
#[derive(Default, Clone)]
pub struct Targets {
    pub profiles: Vec<String>,
    switches: Vec<String>,
    cards: Vec<Named>,
    groups: Vec<(String, String, Vec<Named>)>,
    /// the adapters with a network now
    adapters: Vec<String>,
    ssid: String,
    network: String,
    ip: String,
    gateway: String,
}

/// What came of asking whether an address answers (None: not yet)
type Answer = Option<(bool, String)>;

#[derive(Default)]
pub struct Routines {
    pub list: Vec<Routine>,
    active: Vec<String>,
    /// with steps still to do
    running: Vec<String>,
    pub targets: Targets,
    /// the networks now, as a line of text
    pub network: String,
    pub draft: Option<Draft>,
    /// by the address and the adapter
    answers: HashMap<(String, String), Answer>,
}

// ---- places in the draft ----

/// Some steps: the routine's, or (`end`) those for when it is over; then into the "if" at a place among them, its
/// "then" (true) or "otherwise", and so on.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Steps {
    pub end: bool,
    pub into: Vec<(usize, bool)>,
}

impl Steps {
    pub fn branch(&self, i: usize, then: bool) -> Steps {
        let mut to = self.clone();
        to.into.push((i, then));
        to
    }
}

/// Where conditions start from
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Root {
    /// the condition of the start at this place (itself the empty path)
    Start(usize),
    Only,
    /// those of an "if" among the steps
    Step(Steps, usize),
}

/// Something in the draft
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum At {
    Start(usize),
    /// a condition, or the group that is at the path
    Cond(Root, Vec<usize>),
    Step(Steps, usize),
}

/// A text entered in the draft.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Field {
    Name,
    /// of the thing there; of a time between two: whether its end
    Of(At, bool),
}

/// Something to pick one of
#[derive(Clone, Debug, PartialEq)]
pub struct Pick {
    pub label: &'static str,
    pub names: Vec<String>,
    pub ids: Vec<String>,
    /// `usize::MAX`: none
    pub at: usize,
}

/// The routine being edited.
pub struct Draft {
    /// as it was ("" for its id: a new one)
    was: Routine,
    pub now: Routine,
    /// the list sent to be saved: once the core has it, the draft is done
    sent: Option<Value>,
}

// ---- what there is to add ----

/// The conditions to add, by what they are about
pub fn all_conds() -> Vec<(&'static str, &'static str, Vec<CondKind>)> {
    let none = String::new;
    vec![
        (
            "Network",
            "devices",
            vec![
                CondKind::Wifi { name: none() },
                CondKind::Wired,
                CondKind::Adapter { name: none() },
                CondKind::Network { name: none() },
                CondKind::Range { cidr: none() },
                CondKind::Gateway { ip: none() },
                CondKind::Offline,
            ],
        ),
        (
            "Reachable",
            "network_check",
            vec![CondKind::GatewayUp { via: none() }, CondKind::Reach { target: none(), via: none() }],
        ),
        (
            "Time",
            "history",
            vec![CondKind::Time { from: "09:00".into(), to: "18:00".into() }, CondKind::Days { days: WORKDAYS }],
        ),
        (
            "RouteDock",
            "tune",
            vec![
                CondKind::Card { id: none() },
                CondKind::Switch { name: none() },
                CondKind::Routine { id: none() },
                CondKind::NoOther,
            ],
        ),
    ]
}

/// Conditions of their own, to add
pub fn new_group(all: bool) -> CondKind {
    CondKind::Group { group: Group { all, items: vec![] } }
}

/// The moments that can start a routine
pub fn all_moments() -> Vec<Start> {
    vec![Start::Time { time: "09:00".into(), days: 0x7f }, Start::AppStart, Start::CardFailed { id: String::new() }]
}

/// The steps to add: those that do something, then those that lead the others
pub fn all_steps() -> [Vec<Step>; 2] {
    let none = String::new;
    [
        vec![
            Step::Profile { name: none() },
            Step::Switch { name: none(), on: true },
            Step::Card { id: none(), start: true },
            Step::Member { group: none(), member: none() },
            Step::Power { on: true },
            Step::Notify { text: none() },
            Step::Run { id: none() },
        ],
        vec![Step::Wait { secs: 5 }, Step::If { when: Group::default(), then: vec![], other: vec![] }, Step::Stop],
    ]
}

/// What a condition is called, and its icon
pub fn cond_name(c: &CondKind) -> (&'static str, &'static str) {
    match c {
        CondKind::Wired => ("Wired network", "devices"),
        CondKind::Wifi { .. } => ("Wi-Fi", "devices"),
        CondKind::Network { .. } => ("Network name", "devices"),
        CondKind::Adapter { .. } => ("Network adapter", "devices"),
        CondKind::Range { .. } => ("Address range", "devices"),
        CondKind::Gateway { .. } => ("Gateway address", "devices"),
        CondKind::Offline => ("No network", "devices"),
        CondKind::GatewayUp { .. } => ("The gateway answers", "network_check"),
        CondKind::Reach { .. } => ("An address answers", "network_check"),
        CondKind::Time { .. } => ("Between two times", "history"),
        CondKind::Days { .. } => ("Days of the week", "history"),
        CondKind::Card { .. } => ("A card is running", "play_arrow"),
        CondKind::Switch { .. } => ("A switch is on", "alt_route"),
        CondKind::Routine { .. } => ("Routine is active", "bolt"),
        CondKind::NoOther => ("No other routine is active", "bolt"),
        CondKind::Group { group } => (if group.all { "All of these" } else { "Any of these" }, "account_tree"),
    }
}

pub fn start_name(s: &Start) -> (&'static str, &'static str) {
    match s {
        Start::While { cond } => cond_name(&cond.kind),
        Start::Time { .. } => ("At a time", "history"),
        Start::AppStart => ("RouteDock starts", "power_settings_new"),
        Start::CardFailed { .. } => ("A card stops with an error", "warning"),
    }
}

pub fn step_name(s: &Step) -> (&'static str, &'static str) {
    match s {
        Step::Profile { .. } => ("Load profile", "folder_open"),
        Step::Switch { .. } => ("Turn a switch on or off", "alt_route"),
        Step::Power { .. } => ("Turn RouteDock on or off", "power_settings_new"),
        Step::Card { .. } => ("Start or stop a card", "play_arrow"),
        Step::Member { .. } => ("Pick group member", "swap_horiz"),
        Step::Notify { .. } => ("Show notification", "info"),
        Step::Run { .. } => ("Run routine", "bolt"),
        Step::Wait { .. } => ("Wait", "pause"),
        Step::If { .. } => ("If… otherwise…", "account_tree"),
        Step::Stop => ("Stop here", "stop_circle"),
    }
}

fn s(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

fn named(v: &Value) -> Vec<Named> {
    v.as_array().into_iter().flatten().map(|c| (s(&c["id"]), s(&c["name"]))).collect()
}

fn save(list: &[Routine]) -> Value {
    json!({"cmd": "routines_save", "routines": list})
}

impl Routines {
    /// The settings' news. Whether the draft was saved with it.
    pub fn apply(&mut self, settings: &Value) -> bool {
        let v = &settings["values"];
        if !v["routines"].is_array() {
            return false;
        }
        self.list = serde_json::from_value(v["routines"].clone()).unwrap_or_default();
        self.active = v["routines_active"].as_array().into_iter().flatten().map(s).collect();
        self.running = v["routines_running"].as_array().into_iter().flatten().map(s).collect();
        self.network = s(&v["network_now"]);
        let t = &v["routine_targets"];
        let links = v["network_links"].as_array().cloned().unwrap_or_default();
        self.targets = Targets {
            profiles: std::mem::take(&mut self.targets.profiles),
            switches: settings["hotkeys"]["switches"].as_array().into_iter().flatten().map(s).collect(),
            cards: named(&t["cards"]),
            groups: (t["groups"].as_array().into_iter().flatten())
                .map(|g| (s(&g["id"]), s(&g["name"]), named(&g["members"])))
                .collect(),
            adapters: links.iter().map(|l| s(&l["alias"])).filter(|a| !a.is_empty()).collect(),
            ssid: links.iter().map(|l| s(&l["ssid"])).find(|x| !x.is_empty()).unwrap_or_default(),
            network: s(&v["network_name"]),
            ip: s(&v["network_ip"]),
            gateway: s(&v["network_gateway"]),
        };
        let saved = self.draft.as_ref().is_some_and(|d| d.sent.as_ref() == Some(&json!(self.list)));
        if saved {
            self.draft = None;
        }
        saved
    }

    pub fn active(&self, r: &Routine) -> bool {
        self.active.contains(&r.id)
    }

    /// Its steps are being done.
    pub fn running(&self, r: &Routine) -> bool {
        self.running.contains(&r.id)
    }

    /// The names of those active now.
    pub fn active_names(&self) -> Vec<String> {
        self.list.iter().filter(|r| self.active(r)).map(title).collect()
    }

    /// What is wrong with routine `r` among the others.
    pub fn wrong(&self, r: &Routine) -> Vec<String> {
        let mut list: Vec<Routine> = self.list.iter().filter(|x| x.id != r.id).cloned().collect();
        // (told apart from one of the same name)
        let mut me = r.clone();
        me.name = "\u{1}".into();
        let before = tr("Routine '{name}': {why}").replace("{name}", "\u{1}").replace("{why}", "");
        list.push(me);
        problems(&list).iter().filter_map(|p| p.strip_prefix(&before).map(String::from)).collect()
    }

    // ---- the list ----

    pub fn turn(&self, id: &str, on: bool) -> Value {
        let mut list = self.list.clone();
        list.iter_mut().filter(|r| r.id == id).for_each(|r| r.on = on);
        save(&list)
    }

    pub fn delete(&self, id: &str) -> Value {
        save(&self.list.iter().filter(|r| r.id != id).cloned().collect::<Vec<_>>())
    }

    /// Routine `i` one place up or down (None: it is the last there).
    pub fn moved(&self, i: usize, up: bool) -> Option<Value> {
        let mut list = self.list.clone();
        shift(&mut list, i, up).then(|| save(&list))
    }

    // ---- the draft ----

    /// Starts editing the routine `id` (None: a new one).
    pub fn edit(&mut self, id: Option<&str>) {
        let r = id.and_then(|id| self.list.iter().find(|r| r.id == id)).cloned().unwrap_or_default();
        self.answers.clear();
        self.draft = Some(Draft { was: r.clone(), now: r, sent: None });
    }

    /// What saves the draft (None: nothing was changed in it).
    pub fn save(&mut self) -> Option<Value> {
        let d = self.draft.as_mut()?;
        if !d.changed() {
            return None;
        }
        let mut list = self.list.clone();
        match list.iter_mut().find(|r| !d.is_new() && r.id == d.was.id) {
            Some(r) => *r = d.now.clone(),
            None => list.push(d.now.clone()),
        }
        ensure_ids(&mut list);
        d.sent = Some(json!(list));
        Some(save(&list))
    }

    /// The other routines the draft can look at or run
    fn others(&self) -> Vec<Named> {
        let me = self.draft.as_ref().map_or("", |d| &d.now.id);
        self.list.iter().filter(|r| r.id != me).map(|r| (r.id.clone(), title(r))).collect()
    }

    pub fn start_pick(&self, s: &Start) -> Option<Pick> {
        let Start::CardFailed { id } = s else { return None };
        let mut cards = vec![(String::new(), tr("Any card"))];
        cards.extend(self.targets.cards.clone());
        Some(pick("Card", cards, id))
    }

    /// What a condition is about, to pick
    pub fn cond_pick(&self, c: &CondKind) -> Option<Pick> {
        let t = &self.targets;
        let adapters = |any: Option<&str>| {
            let any = any.map(|a| (String::new(), tr(a)));
            any.into_iter().chain(same_names(&t.adapters)).collect::<Vec<_>>()
        };
        Some(match c {
            CondKind::Adapter { name } => pick("Network adapter", adapters(None), name),
            CondKind::GatewayUp { via } => pick("Through", adapters(Some("The main network")), via),
            CondKind::Reach { via, .. } => pick("Through", adapters(Some("As other programs do")), via),
            CondKind::Card { id } => pick("Card", t.cards.clone(), id),
            CondKind::Switch { name } => pick("Switches", same_names(&t.switches), name),
            CondKind::Routine { id } => pick("Routines", self.others(), id),
            _ => return None,
        })
    }

    /// The same of a step (a group: then its member too)
    pub fn step_picks(&self, a: &Step) -> Vec<Pick> {
        let t = &self.targets;
        let turn = |on: bool, names: [&str; 2]| Pick {
            label: "Action",
            names: names.map(tr).into(),
            ids: ["on", "off"].map(String::from).into(),
            at: !on as usize,
        };
        match a {
            Step::Profile { name } => vec![pick("Profiles", same_names(&t.profiles), name)],
            Step::Switch { name, on } => {
                vec![pick("Switches", same_names(&t.switches), name), turn(*on, ["Turn on", "Turn off"])]
            }
            Step::Power { on } => vec![turn(*on, ["Turn on", "Turn off"])],
            Step::Card { id, start } => vec![pick("Card", t.cards.clone(), id), turn(*start, ["Start", "Stop"])],
            Step::Member { group, member } => {
                let groups: Vec<Named> = t.groups.iter().map(|g| (g.0.clone(), g.1.clone())).collect();
                let members = t.groups.iter().find(|g| g.0 == *group).map(|g| g.2.clone()).unwrap_or_default();
                vec![pick("Group", groups, group), pick("Members", members, member)]
            }
            Step::Run { id } => vec![pick("Routines", self.others(), id)],
            Step::Notify { .. } | Step::Wait { .. } | Step::If { .. } | Step::Stop => vec![],
        }
    }

    /// `id` was picked for the thing there, in its `n`th pick.
    pub fn picked(&mut self, at: &At, n: usize, id: &str) {
        let first = |group: &str| {
            let g = self.targets.groups.iter().find(|g| g.0 == group);
            g.and_then(|g| g.2.first()).map(|m| m.0.clone()).unwrap_or_default()
        };
        let Some(d) = &mut self.draft else { return };
        let id = id.to_string();
        match at {
            At::Start(i) => {
                if let Some(Start::CardFailed { id: card }) = d.now.start.get_mut(*i) {
                    *card = id;
                }
            }
            At::Cond(root, path) => {
                if let Some(
                    CondKind::Adapter { name: x }
                    | CondKind::GatewayUp { via: x }
                    | CondKind::Reach { via: x, .. }
                    | CondKind::Card { id: x }
                    | CondKind::Switch { name: x }
                    | CondKind::Routine { id: x },
                ) = d.cond(root, path).map(|c| &mut c.kind)
                {
                    *x = id;
                }
            }
            At::Step(steps, i) => match d.steps(steps).and_then(|s| s.get_mut(*i)) {
                Some(Step::Switch { on, .. } | Step::Card { start: on, .. }) if n == 1 => *on = id == "on",
                Some(Step::Power { on }) => *on = id == "on",
                Some(Step::Member { member, .. }) if n == 1 => *member = id,
                Some(Step::Member { group, member }) if *group != id => {
                    *member = first(&id);
                    *group = id;
                }
                Some(
                    Step::Profile { name: x }
                    | Step::Switch { name: x, .. }
                    | Step::Card { id: x, .. }
                    | Step::Run { id: x },
                ) => *x = id,
                _ => {}
            },
        }
    }

    /// The condition there takes the network this PC is on.
    pub fn use_now(&mut self, at: &At) {
        let At::Cond(root, path) = at else { return };
        let Some(c) = self.draft.as_mut().and_then(|d| d.cond(root, path)) else { return };
        if let Some(now) = self.targets.now(&c.kind)
            && let Some(t) = cond_text(&mut c.kind, false)
        {
            *t = now;
        }
    }

    /// Whether this PC's network has something for a condition like `c`.
    pub fn has_now(&self, c: &CondKind) -> bool {
        self.targets.now(c).is_some()
    }

    // ---- whether an address answers ----

    /// Asks now (None: it is being asked).
    pub fn check(&mut self, target: &str, via: &str) -> Option<Value> {
        let key = (target.to_string(), via.to_string());
        if self.answers.get(&key) == Some(&None) {
            return None;
        }
        self.answers.insert(key, None);
        Some(json!({"cmd": "reach_check", "target": target, "via": via}))
    }

    /// The core's answer
    pub fn checked(&mut self, v: &Value) {
        let key = (s(&v["target"]), s(&v["via"]));
        if let Some(a) = self.answers.get_mut(&key) {
            *a = Some((v["ok"] == json!(true), s(&v["text"])));
        }
    }

    /// The last answer (Some(None): asked, none yet)
    pub fn answer(&self, target: &str, via: &str) -> Option<&Answer> {
        self.answers.get(&(target.to_string(), via.to_string()))
    }

    // ---- as text ----

    /// "Wi-Fi Home, 09:00 Mon Tue → Load profile: Work, Wait 5 s"
    pub fn summary(&self, r: &Routine) -> String {
        let mut when: Vec<String> = r.start.iter().map(|s| self.start_text(s)).collect();
        if when.is_empty() {
            when.push(tr("Run by hand"));
        }
        let mut when = when.join(" / ");
        if !r.only.items.is_empty() {
            when = format!("{when} ({})", tr("only if {what}").replace("{what}", &self.group_text(&r.only)));
        }
        let end: &[Step] = if let End::Steps { steps } = &r.end { steps } else { &[] };
        let steps = if r.steps.is_empty() { end } else { &r.steps };
        format!("{when} → {}", steps.iter().map(|s| self.step_text(s)).collect::<Vec<_>>().join(", "))
    }

    fn start_text(&self, s: &Start) -> String {
        match s {
            Start::While { cond } => self.cond_text(cond),
            Start::Time { time, days } if days & 0x7f == 0x7f => time.clone(),
            Start::Time { time, days } => format!("{time} {}", days_text(*days)),
            Start::CardFailed { id } if !id.is_empty() => {
                let card = self.start_pick(s).and_then(|p| p.now()).unwrap_or_default();
                format!("{}: {card}", tr(start_name(s).0))
            }
            _ => tr(start_name(s).0),
        }
    }

    fn group_text(&self, g: &Group) -> String {
        let all: Vec<String> = g.items.iter().map(|c| self.cond_text(c)).collect();
        all.join(if g.all { " · " } else { " / " })
    }

    fn cond_text(&self, c: &Cond) -> String {
        let name = tr(cond_name(&c.kind).0);
        let text = match &c.kind {
            CondKind::Wifi { name } if name.trim().is_empty() => tr("any Wi-Fi"),
            CondKind::Wifi { name: t }
            | CondKind::Network { name: t }
            | CondKind::Range { cidr: t }
            | CondKind::Gateway { ip: t } => format!("{name} {}", t.trim()),
            CondKind::Reach { target, .. } => format!("{name}: {}", target.trim()),
            CondKind::Time { from, to } => format!("{from}–{to}"),
            CondKind::Days { days } => days_text(*days),
            CondKind::Group { group } => format!("({})", self.group_text(group)),
            CondKind::GatewayUp { via } if via.is_empty() => name,
            kind => match self.cond_pick(kind).and_then(|p| p.now()) {
                Some(of) => format!("{name}: {of}"),
                None => name,
            },
        };
        if c.not { tr("not {what}").replace("{what}", &text) } else { text }
    }

    fn step_text(&self, a: &Step) -> String {
        let of = |k: usize| self.step_picks(a).get(k).and_then(Pick::now).unwrap_or_default();
        let named = |name: &str, of: String| if of.is_empty() { tr(name) } else { format!("{}: {of}", tr(name)) };
        match a {
            Step::Switch { on, .. } => named(if *on { "Turn switch on" } else { "Turn switch off" }, of(0)),
            Step::Power { on } => tr(if *on { "Turn RouteDock on" } else { "Turn RouteDock off" }),
            Step::Card { start, .. } => named(if *start { "Start card" } else { "Stop card" }, of(0)),
            Step::Member { .. } => named(step_name(a).0, format!("{} → {}", of(0), of(1))),
            Step::Notify { text } => named(step_name(a).0, text.clone()),
            Step::Wait { secs } => tr("Wait {n} s").replace("{n}", &secs.to_string()),
            Step::If { when, .. } => tr("if {what}: …").replace("{what}", &self.group_text(when)),
            _ => named(step_name(a).0, of(0)),
        }
    }
}

fn days_text(days: u8) -> String {
    (0..7).filter(|d| days & (1 << d) != 0).map(|d| tr(DAYS[d])).collect::<Vec<_>>().join(" ")
}

impl Targets {
    /// This PC's network for a condition like `c` (None: it is not about one, or there is none).
    fn now(&self, c: &CondKind) -> Option<String> {
        let now = match c {
            CondKind::Wifi { .. } => self.ssid.clone(),
            CondKind::Network { .. } => self.network.clone(),
            // (its /24)
            CondKind::Range { .. } => {
                let o = self.ip.parse::<std::net::Ipv4Addr>().ok()?.octets();
                format!("{}.{}.{}.0/24", o[0], o[1], o[2])
            }
            CondKind::Gateway { .. } => self.gateway.clone(),
            _ => return None,
        };
        (!now.is_empty()).then_some(now)
    }
}

impl Pick {
    /// the name of the one picked
    fn now(&self) -> Option<String> {
        self.names.get(self.at).cloned()
    }
}

/// things whose name is their id
fn same_names(list: &[String]) -> Vec<Named> {
    list.iter().map(|n| (n.clone(), n.clone())).collect()
}

/// One of `list`, `cur` by its id or name; one that is not in it is added at the end.
fn pick(label: &'static str, mut list: Vec<Named>, cur: &str) -> Pick {
    let is = |(id, n): &Named| id == cur || (!cur.is_empty() && n.eq_ignore_ascii_case(cur));
    let at = match list.iter().position(is) {
        Some(at) => at,
        None if cur.is_empty() => usize::MAX,
        None => {
            list.push((cur.into(), cur.into()));
            list.len() - 1
        }
    };
    let (ids, names) = list.into_iter().unzip();
    Pick { label, names, ids, at }
}

/// Entry `i` one place up or down; whether there is one.
fn shift<T>(list: &mut [T], i: usize, up: bool) -> bool {
    let j = if up { i.checked_sub(1) } else { Some(i + 1) };
    match j.filter(|j| i < list.len() && *j < list.len()) {
        Some(j) => {
            list.swap(i, j);
            true
        }
        None => false,
    }
}

/// The text in a condition (`end`: a time's end).
fn cond_text(c: &mut CondKind, end: bool) -> Option<&mut String> {
    match c {
        CondKind::Wifi { name } | CondKind::Network { name } => Some(name),
        CondKind::Range { cidr } => Some(cidr),
        CondKind::Gateway { ip } => Some(ip),
        CondKind::Reach { target, .. } => Some(target),
        CondKind::Time { from, to } => Some(if end { to } else { from }),
        _ => None,
    }
}

/// The group at `path` (each step a group in the one before).
fn group_at<'a>(g: &'a mut Group, path: &[usize]) -> Option<&'a mut Group> {
    match path.split_first() {
        None => Some(g),
        Some((k, rest)) => group_in(g.items.get_mut(*k)?, rest),
    }
}

fn group_in<'a>(c: &'a mut Cond, path: &[usize]) -> Option<&'a mut Group> {
    match &mut c.kind {
        CondKind::Group { group } => group_at(group, path),
        _ => None,
    }
}

impl Draft {
    pub fn is_new(&self) -> bool {
        self.was.id.is_empty()
    }

    pub fn changed(&self) -> bool {
        self.was != self.now
    }

    /// The conditions at `path` from `root` (None: there is no group there).
    pub fn group(&mut self, root: &Root, path: &[usize]) -> Option<&mut Group> {
        match root {
            Root::Only => group_at(&mut self.now.only, path),
            Root::Start(i) => match self.now.start.get_mut(*i)? {
                Start::While { cond } => group_in(cond, path),
                _ => None,
            },
            Root::Step(steps, i) => match self.steps(steps)?.get_mut(*i)? {
                Step::If { when, .. } => group_at(when, path),
                _ => None,
            },
        }
    }

    pub fn cond(&mut self, root: &Root, path: &[usize]) -> Option<&mut Cond> {
        match (root, path.split_last()) {
            (_, Some((last, parent))) => self.group(root, parent)?.items.get_mut(*last),
            (Root::Start(i), None) => match self.now.start.get_mut(*i)? {
                Start::While { cond } => Some(cond),
                _ => None,
            },
            _ => None,
        }
    }

    pub fn steps(&mut self, at: &Steps) -> Option<&mut Vec<Step>> {
        let mut steps = match (at.end, &mut self.now.end) {
            (false, _) => &mut self.now.steps,
            (true, End::Steps { steps }) => steps,
            _ => return None,
        };
        for (i, yes) in &at.into {
            steps = match steps.get_mut(*i)? {
                Step::If { then, .. } if *yes => then,
                Step::If { other, .. } => other,
                _ => return None,
            };
        }
        Some(steps)
    }

    pub fn text(&mut self, f: &Field) -> String {
        match f {
            Field::Name => self.now.name.clone(),
            Field::Of(At::Start(i), _) => match self.now.start.get(*i) {
                Some(Start::Time { time, .. }) => time.clone(),
                _ => String::new(),
            },
            Field::Of(At::Cond(root, path), end) => {
                self.cond(root, path).and_then(|c| cond_text(&mut c.kind, *end).cloned()).unwrap_or_default()
            }
            Field::Of(At::Step(steps, i), _) => match self.steps(steps).and_then(|s| s.get(*i)) {
                Some(Step::Notify { text }) => text.clone(),
                Some(Step::Wait { secs }) => secs.to_string(),
                _ => String::new(),
            },
        }
    }

    pub fn set_text(&mut self, f: &Field, to: &str) {
        match f {
            Field::Name => self.now.name = to.trim().into(),
            Field::Of(At::Start(i), _) => {
                if let Some(Start::Time { time, .. }) = self.now.start.get_mut(*i) {
                    *time = to.trim().into();
                }
            }
            Field::Of(At::Cond(root, path), end) => {
                if let Some(t) = self.cond(root, path).and_then(|c| cond_text(&mut c.kind, *end)) {
                    *t = to.trim().into();
                }
            }
            Field::Of(At::Step(steps, i), _) => match self.steps(steps).and_then(|s| s.get_mut(*i)) {
                Some(Step::Notify { text }) => *text = to.into(),
                Some(Step::Wait { secs }) => *secs = to.trim().parse().map_or(0, |n: u32| n.min(MOST_WAIT)),
                _ => {}
            },
        }
    }

    pub fn add_start(&mut self, s: Start) {
        self.now.start.push(s);
    }

    /// Adds a condition to the group there.
    pub fn add_cond(&mut self, root: &Root, path: &[usize], kind: CondKind) {
        if let Some(g) = self.group(root, path) {
            g.items.push(Cond::new(kind));
        }
    }

    pub fn add_step(&mut self, to: &Steps, s: Step) {
        if let Some(steps) = self.steps(to) {
            steps.push(s);
        }
    }

    pub fn remove(&mut self, at: &At) {
        fn take<T>(list: &mut Vec<T>, i: usize) {
            if i < list.len() {
                list.remove(i);
            }
        }
        match at {
            At::Start(i) => take(&mut self.now.start, *i),
            At::Cond(root, path) => match (path.split_last(), root) {
                (Some((last, parent)), _) => {
                    if let Some(g) = self.group(root, parent) {
                        take(&mut g.items, *last);
                    }
                }
                (None, Root::Start(i)) => take(&mut self.now.start, *i),
                _ => {}
            },
            At::Step(steps, i) => {
                if let Some(s) = self.steps(steps) {
                    take(s, *i);
                }
            }
        }
    }

    pub fn move_step(&mut self, steps: &Steps, i: usize, up: bool) {
        if let Some(s) = self.steps(steps) {
            shift(s, i, up);
        }
    }

    /// The days of a time to start at, or of the condition there
    pub fn turn_day(&mut self, at: &At, day: usize) {
        let days = match at {
            At::Start(i) => match self.now.start.get_mut(*i) {
                Some(Start::Time { days, .. }) => Some(days),
                _ => None,
            },
            At::Cond(root, path) => match self.cond(root, path).map(|c| &mut c.kind) {
                Some(CondKind::Days { days }) => Some(days),
                _ => None,
            },
            At::Step(..) => None,
        };
        if let Some(days) = days {
            *days ^= 1 << day;
        }
    }

    /// What is done when it is over: nothing (0), everything back (1), steps (2).
    pub fn set_end(&mut self, k: usize) {
        if k != end_kind(&self.now.end) {
            self.now.end = match k {
                0 => End::Keep,
                1 => End::Restore,
                _ => End::Steps { steps: vec![] },
            };
        }
    }
}

pub fn end_kind(e: &End) -> usize {
    match e {
        End::Keep => 0,
        End::Restore => 1,
        End::Steps { .. } => 2,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> Value {
        json!({"hotkeys": {"switches": ["Kill"]}, "values": {
            "routines": [
                {"id": "a", "name": "Office", "on": true, "start": [{"at": "while", "cond": {"if": "group", "group":
                    {"all": true, "items": [{"if": "wired"}, {"if": "gateway", "ip": "10.0.0.1"}]}}}],
                    "only": {"all": true, "items": []},
                    "steps": [{"do": "switch", "name": "Kill", "on": true}], "end": {"do": "keep"}},
                {"id": "b", "name": "", "on": true, "start": [], "only": {"all": true, "items": []},
                    "steps": [{"do": "power", "on": false}, {"do": "wait", "secs": 5}], "end": {"do": "keep"}}],
            "routines_active": ["a"], "routines_running": ["b"], "network_ip": "10.0.0.7",
            "network_links": [{"alias": "Ethernet", "ssid": ""}],
            "routine_targets": {"cards": [{"id": "c1", "name": "Web"}], "groups": [
                {"id": "g", "name": "Exits", "members": [{"id": "t", "name": "Tokyo"}, {"id": "o", "name": "Osaka"}]}]}}})
    }

    fn page() -> Routines {
        // (the language is the whole process's, and other tests set it too: always to this one)
        routedock_core::i18n::apply(&json!({"language": "ko"}));
        let mut r = Routines::default();
        r.apply(&settings());
        r
    }

    #[test]
    fn a_draft_is_done_once_the_core_has_it() {
        let mut p = page();
        p.edit(Some("a"));
        assert_eq!(p.save(), None);
        let (root, at) = (Root::Start(0), At::Cond(Root::Start(0), vec![2]));
        let d = p.draft.as_mut().unwrap();
        d.add_cond(&root, &[], CondKind::Range { cidr: String::new() });
        p.use_now(&at);
        assert!(p.has_now(&CondKind::Range { cidr: String::new() }) && !p.has_now(&CondKind::Wired));
        let d = p.draft.as_mut().unwrap();
        assert_eq!(d.text(&Field::Of(at.clone(), false)), "10.0.0.0/24");
        d.remove(&At::Cond(root, vec![0]));
        let sent = p.save().unwrap();
        let items = &sent["routines"][0]["start"][0]["cond"]["group"]["items"];
        assert_eq!(*items, json!([{"if": "gateway", "ip": "10.0.0.1"}, {"if": "range", "cidr": "10.0.0.0/24"}]));
        // (other news leaves it, a refused save too)
        assert!(!p.apply(&settings()) && p.draft.is_some());
        let mut news = settings();
        news["values"]["routines"] = sent["routines"].clone();
        assert!(p.apply(&news) && p.draft.is_none());
    }

    #[test]
    fn a_new_one_is_put_together() {
        let mut p = page();
        p.edit(None);
        assert_eq!(p.save(), None, "nothing in it yet");
        let top = Steps::default();
        let d = p.draft.as_mut().unwrap();
        d.add_start(all_moments()[0].clone());
        (0..7).for_each(|day| d.turn_day(&At::Start(0), day));
        d.add_step(&top, all_steps()[0][3].clone());
        d.add_step(&top, all_steps()[1][1].clone());
        let then = top.branch(1, true);
        d.add_step(&then, Step::Wait { secs: 1 });
        d.add_step(&then, all_steps()[0][1].clone());
        d.move_step(&then, 1, true);
        d.set_text(&Field::Of(At::Step(then.clone(), 1), false), "90");
        d.add_cond(&Root::Step(top.clone(), 1), &[], CondKind::Card { id: String::new() });
        p.picked(&At::Cond(Root::Step(top.clone(), 1), vec![0]), 0, "c1");
        p.picked(&At::Step(top.clone(), 0), 0, "g");
        p.picked(&At::Step(top.clone(), 0), 1, "o");
        p.picked(&At::Step(then.clone(), 0), 0, "Kill");
        p.picked(&At::Step(then, 0), 1, "off");
        let now = p.draft.as_ref().unwrap().now.clone();
        let branch = Step::If {
            when: Group { all: true, items: vec![Cond::new(CondKind::Card { id: "c1".into() })] },
            then: vec![Step::Switch { name: "Kill".into(), on: false }, Step::Wait { secs: 90 }],
            other: vec![],
        };
        assert_eq!(now.steps, [Step::Member { group: "g".into(), member: "o".into() }, branch]);
        assert_eq!(p.wrong(&now), [tr("no day is picked")]);
        assert!(p.wrong(&p.list[0]).is_empty());
        let sent = p.save().unwrap();
        assert_eq!(sent["routines"].as_array().unwrap().len(), 3);
        assert!(!sent["routines"][2]["id"].as_str().unwrap().is_empty());
    }

    #[test]
    fn its_end_and_what_is_no_longer_there() {
        let mut p = page();
        p.edit(Some("a"));
        let d = p.draft.as_mut().unwrap();
        let end = Steps { end: true, into: vec![] };
        d.add_step(&end, Step::Stop);
        assert!(!d.changed());
        d.set_end(2);
        d.add_step(&end, Step::Profile { name: "Gone".into() });
        d.set_end(2);
        assert_eq!(d.steps(&end).unwrap().len(), 1);
        let gone = &p.step_picks(&Step::Profile { name: "Gone".into() })[0];
        assert_eq!((gone.at, &gone.names[..]), (0, &["Gone".to_string()][..]));
        let any = p.start_pick(&Start::CardFailed { id: String::new() }).unwrap();
        assert_eq!((any.at, any.ids.len()), (0, 2));
        assert_eq!(p.cond_pick(&CondKind::Adapter { name: String::new() }).unwrap().at, usize::MAX);
    }

    #[test]
    fn an_address_is_asked_once_at_a_time() {
        let mut p = page();
        assert!(p.answer("nas", "").is_none());
        assert_eq!(p.check("nas", "").unwrap()["target"], "nas");
        assert!(p.check("nas", "").is_none() && p.answer("nas", "") == Some(&None));
        p.checked(&json!({"target": "nas", "via": "", "ok": true, "text": "It answers"}));
        assert_eq!(p.answer("nas", ""), Some(&Some((true, "It answers".into()))));
        assert!(p.check("nas", "").is_some());
    }

    #[test]
    fn the_list_moves_and_reads_as_text() {
        let p = page();
        assert!(p.moved(0, true).is_none() && p.moved(1, false).is_none());
        assert_eq!(p.moved(0, false).unwrap()["routines"][0]["id"], "b");
        assert_eq!(p.delete("a")["routines"].as_array().unwrap().len(), 1);
        assert_eq!(p.turn("b", false)["routines"][1]["on"], false);
        assert!(p.summary(&p.list[0]).contains("10.0.0.1) → ") && p.summary(&p.list[0]).ends_with(": Kill"));
        assert!(p.summary(&p.list[1]).starts_with(&tr("Run by hand")));
        assert!(p.running(&p.list[1]) && !p.running(&p.list[0]));
        assert_eq!(p.active_names(), ["Office"]);
    }
}
