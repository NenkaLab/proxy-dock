//! The routines as the page shows and edits them, pure: the core's list (routedock_core::routines), which are active,
//! what conditions and actions can pick, and the one being edited. An edit is a draft: the core acts on a routine
//! only once it is saved, so a half-made one never runs.

use routedock_core::{
    i18n::tr,
    routines::{Action, Cond, CondKind, Group, Routine, ensure_ids, problems, title},
};
use serde_json::{Value, json};

pub const CONDS: [&str; 9] = [
    "Wired network",
    "Wi-Fi",
    "Network name",
    "Address is in",
    "Gateway is",
    "No network",
    "Time",
    "Days of the week",
    "Routine is active",
];
pub const ACTIONS: [&str; 10] = [
    "Load profile",
    "Turn switch on",
    "Turn switch off",
    "Turn RouteDock on",
    "Turn RouteDock off",
    "Start card",
    "Stop card",
    "Pick group member",
    "Show notification",
    "Run routine",
];
pub const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

/// (id, name)
type Named = (String, String);

/// What conditions and actions can pick, and the network this PC is on.
#[derive(Default, Clone)]
pub struct Targets {
    pub profiles: Vec<String>,
    switches: Vec<String>,
    cards: Vec<Named>,
    groups: Vec<(String, String, Vec<Named>)>,
    ssid: String,
    network: String,
    ip: String,
    gateway: String,
}

#[derive(Default)]
pub struct Routines {
    pub list: Vec<Routine>,
    active: Vec<String>,
    pub targets: Targets,
    /// the networks now, as a line of text
    pub network: String,
    pub draft: Option<Draft>,
}

/// A text entered in the draft.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Field {
    Name,
    /// of the condition at this path; of a time: whether its end
    Cond(Vec<usize>, bool),
    /// of an action of "then" (or, false, "otherwise")
    Action(bool, usize),
}

/// The routine being edited.
pub struct Draft {
    /// as it was ("" for its id: a new one)
    was: Routine,
    pub now: Routine,
    /// the list sent to be saved: once the core has it, the draft is done
    sent: Option<Value>,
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

    /// The other routines `me` can look at or run ("any other network" cannot be).
    fn others(&self, me: &str) -> Vec<Named> {
        self.list.iter().filter(|r| r.id != me && !r.fallback).map(|r| (r.id.clone(), title(r))).collect()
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
        let j = if up { i.checked_sub(1)? } else { i + 1 };
        let mut list = self.list.clone();
        (i < list.len() && j < list.len()).then(|| {
            list.swap(i, j);
            save(&list)
        })
    }

    // ---- the draft ----

    /// Starts editing the routine `id` (None: a new one).
    pub fn edit(&mut self, id: Option<&str>) {
        let r = id.and_then(|id| self.list.iter().find(|r| r.id == id)).cloned().unwrap_or_else(|| Routine {
            when: Group { all: true, items: vec![Cond::new(CondKind::Wifi { name: String::new() })] },
            then: vec![Action::Profile { name: String::new() }],
            ..Default::default()
        });
        self.draft = Some(Draft { was: r.clone(), now: r, sent: None });
    }

    /// What saves the draft (None: nothing was changed in it).
    pub fn save(&mut self) -> Option<Value> {
        let d = self.draft.as_mut()?;
        if !d.changed() && !d.is_new() {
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

    /// What a condition on the routine `id` can look at instead, and which is chosen (`usize::MAX`: none).
    pub fn cond_choices(&self, id: &str) -> (Vec<String>, usize) {
        let me = self.draft.as_ref().map_or("", |d| &d.now.id);
        choices(&self.others(me), id)
    }

    /// The same of an action: what it acts on, and (a group) the member it picks.
    pub fn action_choices(&self, a: &Action) -> Vec<(Vec<String>, usize)> {
        let t = &self.targets;
        let names = |l: &[String]| l.iter().map(|n| (n.clone(), n.clone())).collect::<Vec<_>>();
        match a {
            Action::Profile { name } => vec![choices(&names(&t.profiles), name)],
            Action::Switch { name, .. } => vec![choices(&names(&t.switches), name)],
            Action::Card { id, .. } => vec![choices(&t.cards, id)],
            Action::Member { group, member } => {
                let groups: Vec<Named> = t.groups.iter().map(|g| (g.0.clone(), g.1.clone())).collect();
                let members = t.groups.iter().find(|g| g.0 == *group).map(|g| g.2.clone()).unwrap_or_default();
                vec![choices(&groups, group), choices(&members, member)]
            }
            Action::Run { id } => vec![self.cond_choices(id)],
            Action::Power { .. } | Action::Notify { .. } => vec![],
        }
    }

    /// Choice `k` was picked for the condition at `path`.
    pub fn pick_routine(&mut self, path: &[usize], k: usize) {
        let me = self.draft.as_ref().map_or(String::new(), |d| d.now.id.clone());
        let picked = self.others(&me).get(k).map(|r| r.0.clone());
        if let Some(d) = &mut self.draft
            && let (Some(Cond { kind: CondKind::Routine { id }, .. }), Some(p)) = (d.cond(path), picked)
        {
            *id = p;
        }
    }

    /// Choice `k` was picked for action `j` of "then" (or "otherwise"); `member`: of its group.
    pub fn pick_action(&mut self, then: bool, j: usize, member: bool, k: usize) {
        let me = self.draft.as_ref().map_or(String::new(), |d| d.now.id.clone());
        let others = self.others(&me);
        let t = &self.targets;
        let Some(a) = self.draft.as_mut().and_then(|d| d.actions(then).get_mut(j)) else { return };
        // (one no longer there is offered last, as it is: picking it changes nothing)
        let set = |to: &mut String, from: Option<String>| {
            if let Some(f) = from {
                *to = f;
            }
        };
        match a {
            Action::Profile { name } => set(name, t.profiles.get(k).cloned()),
            Action::Switch { name, .. } => set(name, t.switches.get(k).cloned()),
            Action::Card { id, .. } => set(id, t.cards.get(k).map(|c| c.0.clone())),
            Action::Member { group, member: m } if member => {
                let g = t.groups.iter().find(|g| g.0 == *group);
                set(m, g.and_then(|g| g.2.get(k)).map(|x| x.0.clone()));
            }
            Action::Member { group, member: m } => {
                if let Some(g) = t.groups.get(k).filter(|g| g.0 != *group) {
                    *group = g.0.clone();
                    *m = g.2.first().map(|x| x.0.clone()).unwrap_or_default();
                }
            }
            Action::Run { id } => set(id, others.get(k).map(|r| r.0.clone())),
            Action::Power { .. } | Action::Notify { .. } => {}
        }
    }

    /// The condition at `path` takes the network this PC is on.
    pub fn use_now(&mut self, path: &[usize]) {
        let t = &self.targets;
        let Some(c) = self.draft.as_mut().and_then(|d| d.cond(path)) else { return };
        if let Some(now) = t.now(cond_kind(&c.kind)).filter(|n| !n.is_empty()) {
            set_cond_text(&mut c.kind, false, &now);
        }
    }

    /// Whether this PC's network has something for a condition like `c`.
    pub fn has_now(&self, c: &CondKind) -> bool {
        self.targets.now(cond_kind(c)).is_some_and(|n| !n.is_empty())
    }

    // ---- as text ----

    /// "Wi-Fi Home · 22:00–06:00 → Load profile: Work"
    pub fn summary(&self, r: &Routine) -> String {
        let when = if r.fallback { tr("Any other network") } else { self.group_text(&r.when) };
        let acts = |l: &[Action]| l.iter().map(|a| self.action_text(a)).collect::<Vec<_>>().join(", ");
        format!("{when} → {}", acts(if r.then.is_empty() { &r.otherwise } else { &r.then }))
    }

    fn group_text(&self, g: &Group) -> String {
        let all: Vec<String> = g.items.iter().map(|c| self.text_of(c)).collect();
        all.join(if g.all { " · " } else { " / " })
    }

    fn text_of(&self, c: &Cond) -> String {
        let label = |i: usize, text: &str| format!("{} {}", tr(CONDS[i]), text.trim());
        let text = match &c.kind {
            CondKind::Wired | CondKind::Offline => tr(CONDS[cond_kind(&c.kind)]),
            CondKind::Wifi { name } if name.trim().is_empty() => tr("any Wi-Fi"),
            CondKind::Wifi { name: t }
            | CondKind::Network { name: t }
            | CondKind::Range { cidr: t }
            | CondKind::Gateway { ip: t } => label(cond_kind(&c.kind), t),
            CondKind::Time { from, to } => format!("{from}–{to}"),
            CondKind::Days { days } => {
                (0..7).filter(|d| days & (1 << d) != 0).map(|d| tr(DAYS[d])).collect::<Vec<_>>().join(" ")
            }
            CondKind::Routine { id } => {
                let name = self.list.iter().find(|r| r.id == *id).map_or(String::new(), title);
                format!("{}: {name}", tr(CONDS[8]))
            }
            CondKind::Group { group } => format!("({})", self.group_text(group)),
        };
        if c.not { tr("not {what}").replace("{what}", &text) } else { text }
    }

    fn action_text(&self, a: &Action) -> String {
        let kind = tr(ACTIONS[action_kind(a)]);
        let of = match a {
            Action::Notify { text } => text.clone(),
            _ => (self.action_choices(a).iter())
                .filter_map(|(names, at)| names.get(*at).cloned())
                .collect::<Vec<_>>()
                .join(" → "),
        };
        if of.is_empty() { kind } else { format!("{kind}: {of}") }
    }
}

impl Targets {
    /// This PC's network for a condition of kind `k` (None: it is not about one).
    fn now(&self, k: usize) -> Option<String> {
        Some(match k {
            1 => self.ssid.clone(),
            2 => self.network.clone(),
            // (its /24)
            3 => match self.ip.parse::<std::net::Ipv4Addr>() {
                Ok(ip) => {
                    let o = ip.octets();
                    format!("{}.{}.{}.0/24", o[0], o[1], o[2])
                }
                Err(_) => String::new(),
            },
            4 => self.gateway.clone(),
            _ => return None,
        })
    }
}

/// The names of `list`, and which is `cur` (by id or name); one that is not in it is added at the end.
fn choices(list: &[Named], cur: &str) -> (Vec<String>, usize) {
    let mut names: Vec<String> = list.iter().map(|n| n.1.clone()).collect();
    let at = list.iter().position(|(id, n)| !cur.is_empty() && (id == cur || n.eq_ignore_ascii_case(cur)));
    let at = at.unwrap_or_else(|| {
        if cur.is_empty() {
            return usize::MAX;
        }
        names.push(cur.into());
        names.len() - 1
    });
    (names, at)
}

/// Its place in `CONDS` (a group has none: the end).
pub fn cond_kind(c: &CondKind) -> usize {
    match c {
        CondKind::Wired => 0,
        CondKind::Wifi { .. } => 1,
        CondKind::Network { .. } => 2,
        CondKind::Range { .. } => 3,
        CondKind::Gateway { .. } => 4,
        CondKind::Offline => 5,
        CondKind::Time { .. } => 6,
        CondKind::Days { .. } => 7,
        CondKind::Routine { .. } => 8,
        CondKind::Group { .. } => CONDS.len(),
    }
}

/// Its place in `ACTIONS`.
pub fn action_kind(a: &Action) -> usize {
    match a {
        Action::Profile { .. } => 0,
        Action::Switch { on, .. } => 2 - *on as usize,
        Action::Power { on } => 4 - *on as usize,
        Action::Card { start, .. } => 6 - *start as usize,
        Action::Member { .. } => 7,
        Action::Notify { .. } => 8,
        Action::Run { .. } => 9,
    }
}

/// The text in a condition (`end`: a time's end).
fn cond_text(c: &mut CondKind, end: bool) -> Option<&mut String> {
    match c {
        CondKind::Wifi { name } | CondKind::Network { name } => Some(name),
        CondKind::Range { cidr } => Some(cidr),
        CondKind::Gateway { ip } => Some(ip),
        CondKind::Time { from, to } => Some(if end { to } else { from }),
        _ => None,
    }
}

fn set_cond_text(c: &mut CondKind, end: bool, text: &str) {
    if let Some(t) = cond_text(c, end) {
        *t = text.trim().to_string();
    }
}

/// The group at `path` (each step a group in the one before).
fn group_at<'a>(g: &'a mut Group, path: &[usize]) -> Option<&'a mut Group> {
    match path.split_first() {
        None => Some(g),
        Some((k, rest)) => match &mut g.items.get_mut(*k)?.kind {
            CondKind::Group { group } => group_at(group, rest),
            _ => None,
        },
    }
}

impl Draft {
    pub fn is_new(&self) -> bool {
        self.was.id.is_empty()
    }

    pub fn changed(&self) -> bool {
        self.was != self.now
    }

    pub fn group(&mut self, path: &[usize]) -> Option<&mut Group> {
        group_at(&mut self.now.when, path)
    }

    pub fn cond(&mut self, path: &[usize]) -> Option<&mut Cond> {
        let (last, parent) = path.split_last()?;
        self.group(parent)?.items.get_mut(*last)
    }

    pub fn actions(&mut self, then: bool) -> &mut Vec<Action> {
        if then { &mut self.now.then } else { &mut self.now.otherwise }
    }

    pub fn text(&mut self, f: &Field) -> String {
        match f {
            Field::Name => self.now.name.clone(),
            Field::Cond(path, end) => {
                self.cond(path).and_then(|c| cond_text(&mut c.kind, *end).cloned()).unwrap_or_default()
            }
            Field::Action(then, j) => match self.actions(*then).get(*j) {
                Some(Action::Notify { text }) => text.clone(),
                _ => String::new(),
            },
        }
    }

    pub fn set_text(&mut self, f: &Field, to: &str) {
        match f {
            Field::Name => self.now.name = to.trim().into(),
            Field::Cond(path, end) => {
                if let Some(c) = self.cond(path) {
                    set_cond_text(&mut c.kind, *end, to);
                }
            }
            Field::Action(then, j) => {
                if let Some(Action::Notify { text }) = self.actions(*then).get_mut(*j) {
                    *text = to.into();
                }
            }
        }
    }

    /// All of the conditions (0), any of them (1), or "any other network" (2).
    pub fn set_top(&mut self, k: usize) {
        self.now.fallback = k == 2;
        if k < 2 {
            self.now.when.all = k == 0;
        }
    }

    pub fn add_cond(&mut self, path: &[usize], group: bool) {
        let one = Cond::new(CondKind::Wifi { name: String::new() });
        let new =
            if group { Cond::new(CondKind::Group { group: Group { all: false, items: vec![one] } }) } else { one };
        if let Some(g) = self.group(path) {
            g.items.push(new);
        }
    }

    pub fn remove_cond(&mut self, path: &[usize]) {
        if let Some((last, parent)) = path.split_last()
            && let Some(g) = self.group(parent)
            && *last < g.items.len()
        {
            g.items.remove(*last);
        }
    }

    /// The condition becomes one of kind `k` (a name, a range or an address keeps its text).
    pub fn set_cond_kind(&mut self, path: &[usize], k: usize) {
        let Some(c) = self.cond(path).filter(|c| cond_kind(&c.kind) != k) else { return };
        let text = match &mut c.kind {
            CondKind::Time { .. } => String::new(),
            kind => cond_text(kind, false).cloned().unwrap_or_default(),
        };
        c.kind = match k {
            0 => CondKind::Wired,
            1 => CondKind::Wifi { name: text },
            2 => CondKind::Network { name: text },
            3 => CondKind::Range { cidr: text },
            4 => CondKind::Gateway { ip: text },
            5 => CondKind::Offline,
            6 => CondKind::Time { from: "09:00".into(), to: "18:00".into() },
            7 => CondKind::Days { days: 0b001_1111 },
            _ => CondKind::Routine { id: String::new() },
        };
    }

    pub fn turn_day(&mut self, path: &[usize], day: usize) {
        if let Some(Cond { kind: CondKind::Days { days }, .. }) = self.cond(path) {
            *days ^= 1 << day;
        }
    }

    /// The action becomes one of kind `k` (what it acts on stays when only on / off changes).
    pub fn set_action_kind(&mut self, then: bool, j: usize, k: usize) {
        let Some(a) = self.actions(then).get_mut(j).filter(|a| action_kind(a) != k) else { return };
        *a = match (k, &*a) {
            (0, _) => Action::Profile { name: String::new() },
            (1 | 2, Action::Switch { name, .. }) => Action::Switch { name: name.clone(), on: k == 1 },
            (1 | 2, _) => Action::Switch { name: String::new(), on: k == 1 },
            (3 | 4, _) => Action::Power { on: k == 3 },
            (5 | 6, Action::Card { id, .. }) => Action::Card { id: id.clone(), start: k == 5 },
            (5 | 6, _) => Action::Card { id: String::new(), start: k == 5 },
            (7, _) => Action::Member { group: String::new(), member: String::new() },
            (8, _) => Action::Notify { text: String::new() },
            _ => Action::Run { id: String::new() },
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> Value {
        json!({"hotkeys": {"switches": ["Kill"]}, "values": {
            "routines": [
                {"id": "a", "name": "Office", "on": true, "when": {"all": true, "items": [{"if": "wired"},
                    {"if": "group", "group": {"all": false, "items": [{"if": "gateway", "ip": "10.0.0.1"}]}}]},
                    "then": [{"do": "switch", "name": "Kill", "on": true}], "otherwise": []},
                {"id": "b", "on": true, "fallback": true, "when": {"all": true, "items": []},
                    "then": [{"do": "power", "on": false}], "otherwise": []}],
            "routines_active": ["a"], "network_ip": "10.0.0.7", "network_links": [],
            "routine_targets": {"cards": [], "groups": [
                {"id": "g", "name": "Exits", "members": [{"id": "t", "name": "Tokyo"}, {"id": "o", "name": "Osaka"}]}]}}})
    }

    fn page() -> Routines {
        let mut r = Routines::default();
        r.apply(&settings());
        r
    }

    #[test]
    fn a_draft_is_done_once_the_core_has_it() {
        let mut p = page();
        p.edit(Some("a"));
        assert_eq!(p.save(), None);
        let d = p.draft.as_mut().unwrap();
        d.set_cond_kind(&[1, 0], 3);
        assert_eq!(d.text(&Field::Cond(vec![1, 0], false)), "10.0.0.1");
        p.use_now(&[1, 0]);
        assert!(p.has_now(&CondKind::Range { cidr: String::new() }) && !p.has_now(&CondKind::Wired));
        let sent = p.save().unwrap();
        let when = &sent["routines"][0]["when"]["items"][1]["group"]["items"][0];
        assert_eq!(*when, json!({"if": "range", "cidr": "10.0.0.0/24"}));
        // (other news leaves it, a refused save too)
        assert!(!p.apply(&settings()) && p.draft.is_some());
        let mut news = settings();
        news["values"]["routines"] = sent["routines"].clone();
        assert!(p.apply(&news) && p.draft.is_none());
    }

    #[test]
    fn a_new_one_gets_an_id_and_says_what_is_wrong() {
        // (the language is the whole process's, and other tests set it too: always to this one)
        routedock_core::i18n::apply(&json!({"language": "ko"}));
        let mut p = page();
        p.edit(None);
        let d = p.draft.as_mut().unwrap();
        d.set_cond_kind(&[0], 7);
        (0..5).for_each(|day| d.turn_day(&[0], day));
        d.set_action_kind(true, 0, 7);
        p.pick_action(true, 0, false, 0);
        p.pick_action(true, 0, true, 1);
        let now = p.draft.as_ref().unwrap().now.clone();
        assert_eq!(now.then, [Action::Member { group: "g".into(), member: "o".into() }]);
        assert_eq!(p.wrong(&now), [tr("no day is picked")]);
        assert!(p.wrong(&p.list[0]).is_empty());
        let sent = p.save().unwrap();
        assert_eq!(sent["routines"].as_array().unwrap().len(), 3);
        assert!(!sent["routines"][2]["id"].as_str().unwrap().is_empty());
    }

    #[test]
    fn the_list_moves_and_reads_as_text() {
        let p = page();
        assert!(p.moved(0, true).is_none() && p.moved(1, false).is_none());
        assert_eq!(p.moved(0, false).unwrap()["routines"][0]["id"], "b");
        assert_eq!(p.delete("a")["routines"].as_array().unwrap().len(), 1);
        assert_eq!(p.turn("b", false)["routines"][1]["on"], false);
        assert!(p.summary(&p.list[0]).contains("10.0.0.1) → ") && p.summary(&p.list[0]).ends_with(": Kill"));
        assert_eq!(p.active_names(), ["Office"]);
    }
}
