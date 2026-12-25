//! Routines: when something starts one, what it does, step by step, and what is done when it ends. Kept in the
//! settings as `routines`, a JSON list:
//!
//! ```json
//! {"id": "a1b2c3d4", "name": "Office", "on": true,
//!  "start": [{"at": "while", "cond": {"if": "wifi", "name": "Office"}}, {"at": "time", "time": "9:00", "days": 31}],
//!  "only": {"all": true, "items": [{"if": "days", "days": 31}]},
//!  "steps": [{"do": "profile", "name": "Work"}, {"do": "wait", "secs": 5},
//!            {"do": "if", "when": {"items": [{"if": "reach", "target": "10.0.0.1:443"}]}, "then": [...], "other": [...]}],
//!  "end": {"do": "restore"}}
//! ```
//!
//! Any one of its starts is enough. A start is a state ("while this Wi-Fi is connected") or a moment (a time of the
//! day, RouteDock starting, a card failing). With a state the routine is active from when its state and its `only`
//! conditions first hold until the state is over; then its `end` is done. A moment runs the steps once, if `only`
//! holds just then. A routine without a start is run by hand.
//!
//! `evaluate` says which are active, `fired` which a moment starts, `Run` goes through one's steps (each action the
//! controller's to do), `Undo` remembers what they changed.

use crate::i18n::tr;
use crate::netwatch::{LinkKind, NetState};
use crate::reach::Ask;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};

fn yes() -> bool {
    true
}
fn is_false(b: &bool) -> bool {
    !*b
}
fn every_day() -> u8 {
    0x7f
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Routine {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default = "yes")]
    pub on: bool,
    /// any one of these starts it
    #[serde(default)]
    pub start: Vec<Start>,
    /// and only when these hold (none: always)
    #[serde(default)]
    pub only: Group,
    #[serde(default)]
    pub steps: Vec<Step>,
    /// when its state is over
    #[serde(default)]
    pub end: End,
}

impl Default for Routine {
    fn default() -> Self {
        Routine {
            id: String::new(),
            name: String::new(),
            on: true,
            start: vec![],
            only: Group::default(),
            steps: vec![],
            end: End::Keep,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "at", rename_all = "snake_case")]
pub enum Start {
    /// for as long as this holds
    While { cond: Cond },
    /// at a time of the day, on these weekdays (bit 0 Monday)
    Time {
        #[serde(default)]
        time: String,
        #[serde(default = "every_day")]
        days: u8,
    },
    /// RouteDock starts
    AppStart,
    /// a card stops with an error (by id; "" = any)
    CardFailed {
        #[serde(default)]
        id: String,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum End {
    /// what was done stays
    #[default]
    Keep,
    /// what the steps changed is as it was before (what was changed since by hand is left alone)
    Restore,
    /// these are done
    Steps {
        #[serde(default)]
        steps: Vec<Step>,
    },
}

/// Conditions that all hold (`all`) or of which one does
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
    /// the network adapter of this name ("Ethernet 2", "en0") is connected
    Adapter {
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
    /// the gateway answers (of the adapter `via`; "" = the main network's)
    GatewayUp {
        #[serde(default)]
        via: String,
    },
    /// an address answers (`reach::Target`: a ping, a TCP port, a TLS or web server, a DNS server), asked through
    /// the adapter `via` ("" = as the system would)
    Reach {
        #[serde(default)]
        target: String,
        #[serde(default)]
        via: String,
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
    /// a card is running (by id)
    Card {
        #[serde(default)]
        id: String,
    },
    /// an IF switch is on (by id or name)
    Switch {
        #[serde(default)]
        name: String,
    },
    /// another routine is active
    Routine {
        #[serde(default)]
        id: String,
    },
    /// no other routine is active ("any other network")
    NoOther,
    /// conditions of their own ("(A and B) or C")
    Group {
        #[serde(default)]
        group: Group,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Step {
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
    /// RouteDock's own switch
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
    /// the steps of another routine
    Run {
        #[serde(default)]
        id: String,
    },
    /// go on after so many seconds
    Wait {
        #[serde(default)]
        secs: u32,
    },
    /// one or the other
    If {
        #[serde(default)]
        when: Group,
        #[serde(default)]
        then: Vec<Step>,
        #[serde(default)]
        other: Vec<Step>,
    },
    /// the steps after this are not done
    Stop,
}

/// the longest wait: a day
pub const MOST_WAIT: u32 = 86_400;

/// What conditions are checked against. The questions that take the controller (or the network) are functions; one
/// that is not answered yet is None, and what hangs on it is not known either.
pub struct Now<'a> {
    pub net: &'a NetState,
    /// 0 = Monday ... 6 = Sunday
    pub weekday: u32,
    /// minute of the day
    pub minute: u32,
    pub card: &'a dyn Fn(&str) -> bool,
    pub switch: &'a dyn Fn(&str) -> bool,
    pub reach: &'a dyn Fn(&Ask) -> Option<bool>,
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

/// what a condition asks the network (None: it does not)
fn ask_of(c: &CondKind) -> Option<Ask> {
    match c {
        CondKind::GatewayUp { via } => Some(Ask { target: String::new(), via: via.trim().into() }),
        CondKind::Reach { target, via } if crate::reach::parse(target).is_ok() => {
            Some(Ask { target: target.trim().into(), via: via.trim().into() })
        }
        _ => None,
    }
}

/// Which routines are active, for the conditions about them.
#[derive(Clone, Copy)]
pub struct Active<'a> {
    pub ids: &'a HashSet<String>,
    /// the routine that asks: it is no "other" one
    pub me: &'a str,
}

/// Whether one condition holds (None: not known yet)
fn holds(c: &CondKind, now: &Now, active: Active) -> Option<bool> {
    let links = &now.net.links;
    Some(match c {
        CondKind::Wired => links.iter().any(|l| l.kind == LinkKind::Wired),
        CondKind::Wifi { name } => links.iter().any(|l| {
            l.kind == LinkKind::Wifi && (name.trim().is_empty() || same(&l.ssid, name) || same(&l.name, name))
        }),
        CondKind::Network { name } => {
            !name.trim().is_empty() && links.iter().any(|l| same(&l.ssid, name) || same(&l.name, name))
        }
        CondKind::Adapter { name } => links.iter().any(|l| same(&l.alias, name)),
        CondKind::Range { cidr } => {
            crate::ruletest::parse_cidr(cidr.trim()).is_some() && links.iter().any(|l| addr_is(&l.ip, cidr))
        }
        CondKind::Gateway { ip } => links.iter().any(|l| addr_is(&l.gateway, ip)),
        CondKind::GatewayUp { .. } | CondKind::Reach { .. } => {
            return ask_of(c).map_or(Some(false), |a| (now.reach)(&a));
        }
        CondKind::Offline => now.net.offline(),
        CondKind::Time { from, to } => match (minute_of(from), minute_of(to)) {
            (Some(f), Some(t)) if f < t => (f..t).contains(&now.minute),
            (Some(f), Some(t)) if f > t => now.minute >= f || now.minute < t,
            _ => false,
        },
        CondKind::Days { days } => days & (1 << now.weekday.min(6)) != 0,
        CondKind::Card { id } => (now.card)(id),
        CondKind::Switch { name } => (now.switch)(name),
        CondKind::Routine { id } => active.ids.contains(id),
        CondKind::NoOther => !active.ids.iter().any(|id| id != active.me),
        CondKind::Group { group } => return group_holds(group, now, active, false),
    })
}

/// Whether a group holds; one without conditions is `empty`. What is known may be enough: one that fails of all,
/// one that holds of any.
pub fn group_holds(g: &Group, now: &Now, active: Active, empty: bool) -> Option<bool> {
    if g.items.is_empty() {
        return Some(empty);
    }
    decided(g.all, g.items.iter().map(|c| holds(&c.kind, now, active).map(|h| h != c.not)))
}

fn decided(all: bool, each: impl Iterator<Item = Option<bool>>) -> Option<bool> {
    let mut known = true;
    for x in each {
        match x {
            Some(x) if x != all => return Some(x),
            Some(_) => {}
            None => known = false,
        }
    }
    known.then_some(all)
}

/// every condition of a group, those in its groups too
fn each<'a>(g: &'a Group, f: &mut impl FnMut(&'a CondKind)) {
    for c in &g.items {
        each_in(&c.kind, f);
    }
}

fn each_in<'a>(c: &'a CondKind, f: &mut impl FnMut(&'a CondKind)) {
    f(c);
    if let CondKind::Group { group } = c {
        each(group, f);
    }
}

impl Routine {
    /// the conditions that make it active: its states and `only`
    fn each_cond<'a>(&'a self, f: &mut impl FnMut(&'a CondKind)) {
        for s in &self.start {
            if let Start::While { cond } = s {
                each_in(&cond.kind, f);
            }
        }
        each(&self.only, f);
    }

    /// Whether it can be active: one of its starts is a state (so it can end).
    pub fn lasts(&self) -> bool {
        self.start.iter().any(|s| matches!(s, Start::While { .. }))
    }

    /// It is about the others: it is looked at after them, and none can look at it.
    fn after_others(&self) -> bool {
        let mut any = false;
        self.each_cond(&mut |c| any |= *c == CondKind::NoOther);
        any
    }
}

/// every step, those in branches too
fn each_step<'a>(steps: &'a [Step], f: &mut impl FnMut(&'a Step)) {
    for s in steps {
        f(s);
        if let Step::If { then, other, .. } = s {
            each_step(then, f);
            each_step(other, f);
        }
    }
}

/// The routines that look round in a circle (each one in a circle, by index), and the ones that look at a
/// routine that is not there or that is about "no other routine"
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
        for id in refs(&list[i]) {
            match by_id.get(id) {
                Some(&j) if list[j].after_others() => {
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
        if state[i] == 0 {
            visit(i, list, &by_id, &mut state, &mut bad, &mut vec![]);
        }
    }
    bad
}

/// the routine ids a routine looks at
fn refs(r: &Routine) -> Vec<&str> {
    let mut out = vec![];
    r.each_cond(&mut |c| {
        if let CondKind::Routine { id } = c {
            out.push(id.as_str());
        }
    });
    out
}

/// Which routines are active now (their ids), after `was`: one starts when its state and its `only` conditions
/// hold, and stays until its state is over (what is not known yet changes nothing). Each is looked at after the
/// routines it looks at; those about "no other routine" last.
pub fn evaluate(list: &[Routine], now: &Now, was: &HashSet<String>) -> HashSet<String> {
    fn eval(
        i: usize,
        list: &[Routine],
        now: &Now,
        was: &HashSet<String>,
        by_id: &HashMap<&str, usize>,
        seen: &mut [bool],
        active: &mut HashSet<String>,
    ) {
        if std::mem::replace(&mut seen[i], true) {
            return;
        }
        let r = &list[i];
        for id in refs(r) {
            if let Some(&j) = by_id.get(id) {
                eval(j, list, now, was, by_id, seen, active);
            }
        }
        let me = Active { ids: active, me: &r.id };
        let states = r.start.iter().filter_map(|s| match s {
            Start::While { cond } => Some(holds(&cond.kind, now, me).map(|h| h != cond.not)),
            _ => None,
        });
        let was = was.contains(&r.id);
        let on = match decided(false, states) {
            Some(true) => was || group_holds(&r.only, now, me, true) == Some(true),
            Some(false) => false,
            None => was,
        };
        if on {
            active.insert(r.id.clone());
        }
    }
    let bad = broken(list);
    let by_id: HashMap<&str, usize> = list.iter().enumerate().map(|(i, r)| (r.id.as_str(), i)).collect();
    // (those that are off or cannot be looked at are not active)
    let mut seen: Vec<bool> = list.iter().enumerate().map(|(i, r)| !r.on || bad.contains(&i)).collect();
    let mut active = HashSet::new();
    for last in [false, true] {
        let mut found = active.clone();
        for (i, r) in list.iter().enumerate() {
            if r.after_others() == last {
                // (two about "no other": the first of them does not keep the second away)
                let mut mine = if last { active.clone() } else { std::mem::take(&mut found) };
                eval(i, list, now, was, &by_id, &mut seen, &mut mine);
                found.extend(mine);
            }
        }
        active = found;
    }
    active
}

/// Something that happens
#[derive(Clone, Debug, PartialEq)]
pub enum Moment {
    /// this minute of the day has come, on this weekday
    Minute {
        weekday: u32,
        minute: u32,
    },
    AppStart,
    /// the card of this id failed
    CardFailed(String),
}

/// The routines a moment starts (by index), whose `only` conditions are the controller's to look at.
pub fn fired(list: &[Routine], what: &Moment) -> Vec<usize> {
    let by = |s: &Start| match (s, what) {
        (Start::Time { time, days }, Moment::Minute { weekday, minute }) => {
            minute_of(time) == Some(*minute) && days & (1 << (*weekday).min(6)) != 0
        }
        (Start::AppStart, Moment::AppStart) => true,
        (Start::CardFailed { id }, Moment::CardFailed(card)) => id.is_empty() || id == card,
        _ => false,
    };
    list.iter().enumerate().filter(|(_, r)| r.on && r.start.iter().any(by)).map(|(i, _)| i).collect()
}

/// What the network has to be asked for the routines that are on: for their starts and `only`, and for the steps of
/// those that are `running`.
pub fn asks(list: &[Routine], running: &dyn Fn(&str) -> bool) -> Vec<Ask> {
    let mut out: Vec<Ask> = vec![];
    let mut add = |c: &CondKind| {
        if let Some(a) = ask_of(c).filter(|a| !out.contains(a)) {
            out.push(a);
        }
    };
    for r in list {
        if r.on {
            r.each_cond(&mut add);
        }
        if running(&r.id) {
            // (another routine's steps, run by this one, too)
            let mut steps = vec![&r.steps];
            if let End::Steps { steps: s } = &r.end {
                steps.push(s);
            }
            let mut others = HashSet::new();
            for s in steps {
                step_conds(s, list, &mut others, &mut add);
            }
        }
    }
    out
}

fn step_conds<'a>(
    steps: &'a [Step],
    list: &'a [Routine],
    others: &mut HashSet<&'a str>,
    f: &mut impl FnMut(&'a CondKind),
) {
    for s in steps {
        match s {
            Step::If { when, then, other } => {
                each(when, f);
                step_conds(then, list, others, f);
                step_conds(other, list, others, f);
            }
            Step::Run { id } if others.insert(id) => {
                if let Some(r) = list.iter().find(|r| r.id == *id) {
                    step_conds(&r.steps, list, others, f);
                }
            }
            _ => {}
        }
    }
}

/// How long a step's question may go unanswered before it counts as "no"
const ANSWER_WITHIN: u64 = 15_000;

/// What a run is of
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Why {
    /// the routine started
    Started,
    /// it is over: its `end`
    Over,
    /// run by hand
    ByHand,
}

/// A routine's steps on their way.
#[derive(Clone, Debug)]
pub struct Run {
    /// the routine
    pub id: String,
    pub why: Why,
    left: VecDeque<Step>,
    /// not before this (milliseconds, of the clock `next` is given)
    until: u64,
    /// when the "if" it is at was reached: its answers are to be newer
    asked: Option<u64>,
    /// the routines whose steps it has taken in
    ran: HashSet<String>,
}

/// What a run comes to
#[derive(Clone, Debug, PartialEq)]
pub enum Next {
    /// this is to be done, then `next` again
    Do(Step),
    /// nothing now: later
    Later,
    Done,
}

impl Run {
    pub fn new(r: &Routine, steps: &[Step], why: Why) -> Run {
        Run {
            id: r.id.clone(),
            why,
            left: steps.iter().cloned().collect(),
            until: 0,
            asked: None,
            ran: HashSet::from([r.id.clone()]),
        }
    }

    /// The next step. `holds` says whether an "if" holds, from answers no older than the time it is given.
    pub fn next(&mut self, at: u64, list: &[Routine], holds: &dyn Fn(&Group, u64) -> Option<bool>) -> Next {
        // (steps that come to nothing do not go round for ever: each is taken away, and each routine comes in once)
        loop {
            if at < self.until {
                return Next::Later;
            }
            match self.left.pop_front() {
                None | Some(Step::Stop) => {
                    self.left.clear();
                    return Next::Done;
                }
                Some(Step::Wait { secs }) => self.until = at + u64::from(secs.min(MOST_WAIT)) * 1000,
                Some(Step::Run { id }) => {
                    if self.ran.insert(id.clone())
                        && let Some(r) = list.iter().find(|r| r.id == id)
                    {
                        self.first(&r.steps);
                    }
                }
                Some(Step::If { when, then, other }) => {
                    let since = *self.asked.get_or_insert(at);
                    let yes = match holds(&when, since) {
                        None if at < since + ANSWER_WITHIN => {
                            self.left.push_front(Step::If { when, then, other });
                            return Next::Later;
                        }
                        known => known.unwrap_or(false),
                    };
                    self.asked = None;
                    self.first(if yes { &then } else { &other });
                }
                Some(s) => return Next::Do(s),
            }
        }
    }

    fn first(&mut self, steps: &[Step]) {
        for s in steps.iter().rev() {
            self.left.push_front(s.clone());
        }
    }
}

/// Something a step changed: the step that did, and the one that puts it back
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Change {
    pub set: Step,
    pub before: Step,
}

/// What a routine's steps have changed, in order
pub type Undo = Vec<Change>;

/// whether both steps are about the same thing (the same card, switch, group, ...)
fn same_thing(a: &Step, b: &Step) -> bool {
    match (a, b) {
        (Step::Switch { name: a, .. }, Step::Switch { name: b, .. }) => a == b,
        (Step::Card { id: a, .. }, Step::Card { id: b, .. }) => a == b,
        (Step::Member { group: a, .. }, Step::Member { group: b, .. }) => a == b,
        (Step::Profile { .. }, Step::Profile { .. }) | (Step::Power { .. }, Step::Power { .. }) => true,
        _ => false,
    }
}

/// Notes that `set` was done where things were as `before`: something changed twice goes back to how it was first.
pub fn note(undo: &mut Undo, set: Step, before: Step) {
    match undo.iter_mut().find(|c| same_thing(&c.set, &set)) {
        Some(c) => c.set = set,
        None => undo.push(Change { set, before }),
    }
}

/// The step that takes a change back, when the thing is still as it left it (`now`): one changed since by hand is
/// left alone. When another active routine has built on the change, that one is to go back to before it instead.
pub fn back<'a>(c: &Change, now: Option<Step>, others: impl Iterator<Item = &'a mut Undo>) -> Option<Step> {
    let mut later = false;
    for o in others.flatten().filter(|o| o.before == c.set && same_thing(&o.set, &c.set)) {
        o.before = c.before.clone();
        later = true;
    }
    (!later && now.as_ref() == Some(&c.set)).then(|| c.before.clone())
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

/// The routines in the settings (`routines`; one that cannot be read, or is of the form before 4.6, is left out)
pub fn load(glob: &serde_json::Map<String, serde_json::Value>) -> Vec<Routine> {
    glob.get("routines")
        .and_then(|v| v.as_array())
        .into_iter()
        .flatten()
        .filter(|r| r.get("when").is_none())
        .filter_map(|r| serde_json::from_value(r.clone()).ok())
        .collect()
}

/// What is wrong with the routines, a line each ("Routine 'Office': ..."), for the log
pub fn problems(list: &[Routine]) -> Vec<String> {
    let mut out = vec![];
    let bad = broken(list);
    let ids: HashSet<&str> = list.iter().map(|r| r.id.as_str()).collect();
    for (i, r) in list.iter().enumerate() {
        let mut why: Vec<String> = vec![];
        for s in &r.start {
            match s {
                Start::While { cond } => check_cond(&cond.kind, &mut why),
                Start::Time { time, .. } if minute_of(time).is_none() => {
                    why.push(tr("the time to start at is written as HH:MM"))
                }
                Start::Time { days, .. } if days & 0x7f == 0 => why.push(tr("no day is picked")),
                _ => {}
            }
        }
        check_group(&r.only, &mut why);
        if bad.contains(&i) {
            why.push(tr("it looks at a routine that is missing, waits for no other to be active, or looks back at it"));
        }
        let end: &[Step] = if let End::Steps { steps } = &r.end { steps } else { &[] };
        for steps in [&r.steps[..], end] {
            each_step(steps, &mut |s| match s {
                Step::Run { id } if !ids.contains(id.as_str()) => why.push(tr("it runs a routine that is missing")),
                Step::If { when, .. } => {
                    if when.items.is_empty() {
                        why.push(tr("an \"if\" among its steps has no conditions"));
                    }
                    check_group(when, &mut why);
                }
                _ => {}
            });
        }
        if r.steps.is_empty() && end.is_empty() {
            why.push(tr("it does nothing"));
        }
        why.dedup();
        for w in why {
            out.push(tr("Routine '{name}': {why}").replace("{name}", &title(r)).replace("{why}", &w));
        }
    }
    out
}

fn check_group(g: &Group, why: &mut Vec<String>) {
    for c in &g.items {
        check_cond(&c.kind, why);
    }
}

fn check_cond(c: &CondKind, why: &mut Vec<String>) {
    match c {
        CondKind::Range { cidr } if crate::ruletest::parse_cidr(cidr.trim()).is_none() => {
            why.push(tr("'{v}' is not an address range").replace("{v}", cidr))
        }
        CondKind::Gateway { ip }
            if ip.trim().parse::<std::net::IpAddr>().is_err() && crate::ruletest::parse_cidr(ip.trim()).is_none() =>
        {
            why.push(tr("'{v}' is not an address").replace("{v}", ip))
        }
        CondKind::Reach { target, .. } => {
            if let Err(e) = crate::reach::parse(target) {
                why.push(e);
            }
        }
        CondKind::Time { from, to }
            if minute_of(from).is_none() || minute_of(to).is_none() || from.trim() == to.trim() =>
        {
            why.push(tr("the times are written as HH:MM, two different ones"))
        }
        CondKind::Days { days } if days & 0x7f == 0 => why.push(tr("no day is picked")),
        CondKind::Network { name } if name.trim().is_empty() => why.push(tr("a network name is empty")),
        CondKind::Adapter { name } if name.trim().is_empty() => why.push(tr("no network adapter is picked")),
        CondKind::Card { id } if id.is_empty() => why.push(tr("no card is picked")),
        CondKind::Switch { name } if name.is_empty() => why.push(tr("no switch is picked")),
        CondKind::Group { group } => {
            if group.items.is_empty() {
                why.push(tr("a group of conditions is empty"));
            }
            check_group(group, why);
        }
        _ => {}
    }
}

/// a routine's name, or what it is when it has none
pub fn title(r: &Routine) -> String {
    match r.name.trim() {
        "" => tr("New routine"),
        name => name.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::netwatch::Link;
    use serde_json::json;

    fn net(links: &[(LinkKind, &str, &str, &str)]) -> NetState {
        NetState {
            links: links
                .iter()
                .map(|(k, ssid, ip, gw)| Link {
                    kind: *k,
                    alias: format!("nic {ip}"),
                    ssid: ssid.to_string(),
                    name: if ssid.is_empty() { "Network 2".into() } else { ssid.to_string() },
                    ip: ip.to_string(),
                    gateway: gw.to_string(),
                })
                .collect(),
        }
    }

    fn at(net: &NetState) -> Now<'_> {
        // 09:00 Wednesday
        Now { net, weekday: 2, minute: 540, card: &|id| id == "up", switch: &|n| n == "Kill", reach: &|_| None }
    }
    fn c(k: CondKind) -> Cond {
        Cond::new(k)
    }
    fn not(k: CondKind) -> Cond {
        Cond { not: true, kind: k }
    }
    fn all(items: Vec<Cond>) -> Group {
        Group { all: true, items }
    }
    /// active while all of these hold
    fn r(id: &str, items: Vec<Cond>) -> Routine {
        let cond = c(CondKind::Group { group: all(items) });
        Routine { id: id.into(), name: id.into(), start: vec![Start::While { cond }], ..Default::default() }
    }
    fn of(id: &str) -> Cond {
        c(CondKind::Routine { id: id.into() })
    }
    fn wifi() -> Cond {
        c(CondKind::Wifi { name: "".into() })
    }
    fn profile(n: &str) -> Step {
        Step::Profile { name: n.into() }
    }
    fn say(t: &str) -> Step {
        Step::Notify { text: t.into() }
    }
    fn ids(list: &[&str]) -> HashSet<String> {
        list.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn conditions() {
        let office = net(&[(LinkKind::Wired, "", "10.0.3.4", "10.0.0.1"), (LinkKind::Wifi, "Guest", "172.16.0.5", "")]);
        let home = net(&[(LinkKind::Wifi, "HomeWiFi", "192.168.0.23", "192.168.0.1")]);
        let off = NetState::default();
        let is = |n: &NetState, k: CondKind| holds(&k, &at(n), Active { ids: &ids(&["x"]), me: "x" }).unwrap();
        assert!(is(&office, CondKind::Wired) && !is(&home, CondKind::Wired));
        assert!(is(&office, wifi().kind) && is(&home, CondKind::Wifi { name: "homewifi".into() }));
        assert!(!is(&office, CondKind::Wifi { name: "HomeWiFi".into() }));
        assert!(is(&office, CondKind::Network { name: "Network 2".into() }));
        assert!(is(&office, CondKind::Adapter { name: "NIC 10.0.3.4".into() }));
        assert!(!is(&home, CondKind::Adapter { name: "".into() }));
        assert!(is(&office, CondKind::Range { cidr: "10.0.0.0/16".into() }));
        assert!(!is(&office, CondKind::Range { cidr: "nonsense".into() }));
        assert!(is(&office, CondKind::Gateway { ip: "10.0.0.1".into() }));
        assert!(!is(&home, CondKind::Gateway { ip: "10.0.0.1".into() }));
        assert!(is(&home, CondKind::Gateway { ip: "192.168.0.0/24".into() }));
        assert!(is(&off, CondKind::Offline) && !is(&home, CondKind::Offline));
        assert!(!is(&off, wifi().kind));
        assert!(is(&home, CondKind::Time { from: "8:30".into(), to: "18:00".into() }));
        assert!(!is(&home, CondKind::Time { from: "9:01".into(), to: "18:00".into() }));
        assert!(!is(&home, CondKind::Time { from: "22:00".into(), to: "06:00".into() }));
        assert!(is(&home, CondKind::Time { from: "22:00".into(), to: "09:30".into() }));
        assert!(is(&home, CondKind::Days { days: 0b0011111 }) && !is(&home, CondKind::Days { days: 0b1100000 }));
        assert!(is(&home, CondKind::Card { id: "up".into() }) && !is(&home, CondKind::Card { id: "down".into() }));
        assert!(is(&home, CondKind::Switch { name: "Kill".into() }));
        assert!(is(&home, of("x").kind) && !is(&home, of("y").kind));
        assert!(is(&home, CondKind::NoOther), "itself is no other");
    }

    #[test]
    fn what_is_not_known_yet_decides_nothing() {
        let n = net(&[(LinkKind::Wired, "", "10.0.0.2", "10.0.0.1")]);
        let none = ids(&[]);
        let is = |g: Group| group_holds(&g, &at(&n), Active { ids: &none, me: "" }, true);
        let ask = || c(CondKind::Reach { target: "10.0.0.9".into(), via: "".into() });
        let any = |items| Group { all: false, items };
        assert_eq!(is(all(vec![c(CondKind::Wired), ask()])), None);
        assert_eq!(is(all(vec![ask(), wifi()])), Some(false));
        assert_eq!(is(any(vec![ask(), c(CondKind::Wired)])), Some(true));
        assert_eq!(is(any(vec![ask(), wifi()])), None);
        assert_eq!(is(all(vec![not(ask().kind)])), None);
        assert_eq!(is(all(vec![])), Some(true));
        // (an address that is none is never asked: no)
        assert_eq!(is(all(vec![c(CondKind::Reach { target: "".into(), via: "".into() })])), Some(false));
        // active or not, it stays so until there is an answer
        let list = [r("a", vec![ask()])];
        assert_eq!(evaluate(&list, &at(&n), &none), none);
        assert_eq!(evaluate(&list, &at(&n), &ids(&["a"])), ids(&["a"]));
        let up = |x: bool| evaluate(&list, &Now { reach: &|_| Some(x), ..at(&n) }, &ids(&["a"]));
        assert_eq!((up(true), up(false)), (ids(&["a"]), none));
    }

    #[test]
    fn groups_not_and_chains() {
        let office = net(&[(LinkKind::Wired, "", "10.0.3.4", "10.0.0.1")]);
        let any = Group { all: false, items: vec![not(wifi().kind), c(CondKind::Offline)] };
        let list = vec![
            r("office", vec![c(CondKind::Wired), c(CondKind::Gateway { ip: "10.0.0.1".into() })]),
            r("chain", vec![of("office"), c(CondKind::Group { group: any })]),
            // looks at a routine further down (order does not matter)
            r("late", vec![of("office2")]),
            r("later", vec![of("chain2")]),
            Routine { on: false, ..r("office2", vec![c(CondKind::Wired)]) },
            r("chain2", vec![of("office")]),
            Routine { id: "by hand".into(), ..Default::default() },
            r("else", vec![c(CondKind::NoOther)]),
            r("else too", vec![c(CondKind::NoOther), c(CondKind::Wifi { name: "".into() })]),
        ];
        assert_eq!(evaluate(&list, &at(&office), &ids(&[])), ids(&["office", "chain", "later", "chain2"]));
        let home = net(&[(LinkKind::Wifi, "Home", "192.168.0.2", "192.168.0.1")]);
        assert_eq!(evaluate(&list, &at(&home), &ids(&["office"])), ids(&["else", "else too"]));
    }

    #[test]
    fn it_starts_only_when_and_stays_until_its_state_is_over() {
        let n = net(&[(LinkKind::Wired, "", "10.0.0.2", "10.0.0.1")]);
        let mut a = r("a", vec![c(CondKind::Wired)]);
        a.only = all(vec![c(CondKind::Time { from: "9:00".into(), to: "18:00".into() })]);
        let list = [a];
        let is = |n: &NetState, minute: u32, was: bool| {
            let was = if was { ids(&["a"]) } else { ids(&[]) };
            !evaluate(&list, &Now { minute, ..at(n) }, &was).is_empty()
        };
        // connected before nine: it starts at nine, and does not end at six
        assert!(!is(&n, 500, false) && is(&n, 540, false) && is(&n, 1200, true));
        assert!(!is(&NetState::default(), 1200, true));
        assert!(!is(&n, 1200, false));
    }

    #[test]
    fn circles_and_missing() {
        let n = net(&[(LinkKind::Wired, "", "10.0.0.2", "10.0.0.1")]);
        let list = vec![
            r("a", vec![of("b")]),
            r("b", vec![of("a")]),
            Routine { on: false, ..r("c", vec![of("a")]) },
            r("d", vec![of("gone")]),
            r("e", vec![of("f")]),
            r("f", vec![c(CondKind::NoOther)]),
            r("g", vec![c(CondKind::Wired)]),
        ];
        assert_eq!(broken(&list), HashSet::from([0, 1, 3, 4]));
        assert_eq!(evaluate(&list, &at(&n), &ids(&["a", "d"])), ids(&["g"]));
        let p = problems(&list);
        assert!(p.iter().filter(|l| l.contains("looks at a routine")).count() == 4, "{p:?}");
    }

    #[test]
    fn moments() {
        let start = |s: Start| Routine { start: vec![s], ..Default::default() };
        let list = [
            start(Start::Time { time: "9:00".into(), days: 0b1 }),
            start(Start::CardFailed { id: "".into() }),
            start(Start::CardFailed { id: "b".into() }),
            start(Start::AppStart),
            Routine { on: false, ..start(Start::AppStart) },
        ];
        let minute = |weekday, minute| fired(&list, &Moment::Minute { weekday, minute });
        assert_eq!((minute(0, 540), minute(1, 540), minute(0, 541)), (vec![0], vec![], vec![]));
        assert_eq!(fired(&list, &Moment::CardFailed("a".into())), [1]);
        assert_eq!(fired(&list, &Moment::CardFailed("b".into())), [1, 2]);
        assert_eq!(fired(&list, &Moment::AppStart), [3]);
        assert!(!list[0].lasts() && r("a", vec![]).lasts());
    }

    /// everything a run does from `at` on, with `yes` as the answer to every "if"
    fn go(run: &mut Run, at: u64, list: &[Routine], yes: Option<bool>) -> (Vec<Step>, Next) {
        let mut out = vec![];
        loop {
            match run.next(at, list, &|_, _| yes) {
                Next::Do(s) => out.push(s),
                other => return (out, other),
            }
        }
    }

    #[test]
    fn steps_in_order_with_waits_branches_and_other_routines() {
        let branch = |then, other| Step::If { when: all(vec![wifi()]), then, other };
        let list = [
            Routine {
                id: "a".into(),
                steps: vec![
                    say("1"),
                    Step::Wait { secs: 5 },
                    branch(vec![say("2"), Step::Run { id: "b".into() }], vec![say("no"), Step::Stop]),
                    say("4"),
                ],
                ..Default::default()
            },
            // (running the first again is not followed)
            Routine {
                id: "b".into(),
                steps: vec![say("3"), Step::Run { id: "a".into() }, Step::Run { id: "gone".into() }],
                ..Default::default()
            },
        ];
        let run = || Run::new(&list[0], &list[0].steps, Why::Started);
        let mut a = run();
        assert_eq!(go(&mut a, 1000, &list, Some(true)), (vec![say("1")], Next::Later));
        assert_eq!(go(&mut a, 5999, &list, Some(true)), (vec![], Next::Later));
        assert_eq!(go(&mut a, 6000, &list, Some(true)), (vec![say("2"), say("3"), say("4")], Next::Done));
        let mut b = run();
        go(&mut b, 0, &list, None);
        // no answer yet: it waits for one, then goes on as if it were no
        assert_eq!(go(&mut b, 5000, &list, None), (vec![], Next::Later));
        assert_eq!(b.next(6000, &list, &|_, since| (since == 5000).then_some(true)), Next::Do(say("2")));
        let mut b = run();
        go(&mut b, 0, &list, None);
        go(&mut b, 5000, &list, None);
        assert_eq!(go(&mut b, 5000 + ANSWER_WITHIN, &list, None), (vec![say("no")], Next::Done));
    }

    #[test]
    fn what_was_changed_goes_back_unless_changed_since() {
        let mut u = Undo::new();
        note(&mut u, profile("Work"), profile("Home"));
        note(&mut u, Step::Power { on: true }, Step::Power { on: false });
        note(&mut u, profile("Lab"), profile("Work"));
        assert_eq!(u[0], Change { set: profile("Lab"), before: profile("Home") });
        assert_eq!(u.len(), 2);
        let none = || std::iter::empty::<&mut Undo>();
        assert_eq!(back(&u[0], Some(profile("Lab")), none()), Some(profile("Home")));
        assert_eq!(back(&u[0], Some(profile("Other")), none()), None, "by hand");
        assert_eq!(back(&u[0], None, none()), None, "gone");
        // another routine loaded one on top: it goes back to Home when it ends
        let mut other = vec![Change { set: profile("Night"), before: profile("Lab") }];
        assert_eq!(back(&u[0], Some(profile("Night")), std::iter::once(&mut other)), None);
        assert_eq!(back(&other[0], Some(profile("Night")), none()), Some(profile("Home")));
        // (the same one: it stays for as long as either is active)
        let mut same = vec![Change { set: profile("Lab"), before: profile("Lab") }];
        assert_eq!(back(&u[0], Some(profile("Lab")), std::iter::once(&mut same)), None);
        assert_eq!(same[0].before, profile("Home"));
        let v = serde_json::to_value(&u).unwrap();
        assert_eq!(serde_json::from_value::<Undo>(v).unwrap(), u);
    }

    #[test]
    fn what_is_asked_of_the_network() {
        let ask = |t: &str| c(CondKind::Reach { target: t.into(), via: "".into() });
        let step = |t: &str| Step::If { when: all(vec![ask(t)]), then: vec![], other: vec![] };
        let mut a = r("a", vec![ask("10.0.0.1"), c(CondKind::GatewayUp { via: "en0".into() })]);
        a.only = all(vec![ask("10.0.0.1"), ask("not an address")]);
        a.steps = vec![Step::Run { id: "b".into() }];
        let b = Routine { id: "b".into(), steps: vec![step("example.com:443")], ..Default::default() };
        let off = Routine { on: false, ..r("off", vec![ask("10.0.0.2")]) };
        let list = [a, b, off];
        let texts = |running: &dyn Fn(&str) -> bool| {
            asks(&list, running).into_iter().map(|a| format!("{}|{}", a.target, a.via)).collect::<Vec<_>>()
        };
        assert_eq!(texts(&|_| false), ["10.0.0.1|", "|en0"]);
        assert_eq!(texts(&|id| id == "a"), ["10.0.0.1|", "|en0", "example.com:443|"]);
    }

    #[test]
    fn json_and_what_is_wrong() {
        let v = json!([{"id": "x", "name": "Office", "on": true,
            "start": [{"at": "while", "cond": {"not": true, "if": "wifi", "name": "Home"}}, {"at": "time", "time": "9:00", "days": 31}, {"at": "app_start"}],
            "only": {"all": true, "items": [{"if": "days", "days": 31}, {"if": "no_other"}]},
            "steps": [{"do": "profile", "name": "Work"}, {"do": "wait", "secs": 5},
                      {"do": "if", "when": {"all": false, "items": [{"if": "gateway_up", "via": ""}]}, "then": [{"do": "stop"}], "other": []}],
            "end": {"do": "restore"}}]);
        let list: Vec<Routine> = serde_json::from_value(v.clone()).unwrap();
        assert_eq!(serde_json::to_value(&list).unwrap(), v);
        assert!(problems(&list).is_empty(), "{:?}", problems(&list));
        // the settings: what cannot be read and the older form are left out
        let mut g = serde_json::Map::new();
        g.insert("routines".into(), json!([v[0], {"start": "junk"}, {"id": "old", "when": {"items": []}, "then": []}]));
        assert_eq!(load(&g), list);
        let kept = crate::config::validate_global(&serde_json::Value::Object(g));
        assert_eq!(kept["routines"], v);
        // a short one has the rest by default
        let one: Routine = serde_json::from_value(json!({"start": [{"at": "time", "time": "x"}]})).unwrap();
        assert!(one.on && one.only.all && one.end == End::Keep);
        assert_eq!(one.start, [Start::Time { time: "x".into(), days: 0x7f }]);
        assert_eq!(problems(&[one]).len(), 2);
        let steps =
            vec![Step::If { when: Group::default(), then: vec![Step::Run { id: "gone".into() }], other: vec![] }];
        assert_eq!(problems(&[Routine { steps, ..Default::default() }]).len(), 2);
    }

    #[test]
    fn every_routine_has_its_own_id() {
        let mut list = vec![r("", vec![]), r("a", vec![]), r("a", vec![])];
        assert!(ensure_ids(&mut list));
        assert_eq!(list.iter().map(|r| r.id.as_str()).collect::<HashSet<_>>().len(), 3);
        assert!(!ensure_ids(&mut list));
    }
}
