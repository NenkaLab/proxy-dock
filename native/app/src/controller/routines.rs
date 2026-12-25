//! Running the routines (`routedock_core::routines`): looked at every second against the networks, the time, the
//! cards and what answers; one that starts has its steps done in order, one whose state is over its `end`. Which are
//! active and what they changed is kept in `routines.json` beside the settings, so an end still puts things back
//! after a restart.

use super::*;
use routedock_core::reach::{self, Answers, Ask};
use routedock_core::routines::{self, Active, End, Group, Moment, Next, Now, Routine, Run, Step, Undo, Why};
use std::cell::RefCell;

/// a routine that starts more often than this within a minute is left alone for the rest of it
const STARTS_A_MINUTE: usize = 10;
/// how long a moment waits for the answers its conditions need (milliseconds)
const MOMENT_WAITS: u64 = 15_000;

pub(super) struct Routines {
    /// the ids of the active ones
    pub active: HashSet<String>,
    /// steps on their way (one routine's once)
    runs: Vec<Run>,
    /// what active routines changed, by id, to put it back
    undo: HashMap<String, Undo>,
    answers: Answers,
    /// the zero of the clock
    began: Instant,
    /// the minute looked at last
    minute: (u32, u32),
    /// `routines.json` was read (the first look)
    read: bool,
    /// moments since the last look
    happened: Vec<Moment>,
    /// routines a moment starts once their conditions are known, and since when
    waiting: Vec<(String, u64)>,
    /// when each started in the last minute
    starts: HashMap<String, Vec<u64>>,
    /// the routine that loaded a profile at this look: it is the one that counts
    loaded: Option<String>,
}

impl Routines {
    pub fn new() -> Self {
        Routines {
            active: HashSet::new(),
            runs: vec![],
            undo: HashMap::new(),
            answers: Answers::default(),
            began: Instant::now(),
            minute: log::local_clock(),
            read: false,
            happened: vec![Moment::AppStart],
            waiting: vec![],
            starts: HashMap::new(),
            loaded: None,
        }
    }

    pub fn card_failed(&mut self, id: &str) {
        self.happened.push(Moment::CardFailed(id.into()));
    }

    /// The network is another one: what answered may not any more.
    pub fn network_changed(&mut self) {
        self.answers.stale();
    }

    /// the ids of those whose steps are not done yet
    pub fn running(&self) -> Vec<&str> {
        self.runs.iter().map(|r| r.id.as_str()).collect()
    }

    fn now(&self) -> u64 {
        self.began.elapsed().as_millis() as u64
    }

    /// The minutes since the last look (at most two hours back: a PC that slept longer goes on from now)
    fn minutes(&mut self, clock: (u32, u32)) -> Vec<Moment> {
        let day = 24 * 60;
        let of = |(weekday, minute): (u32, u32)| weekday * day + minute;
        let (last, now) = (of(self.minute), of(clock));
        self.minute = clock;
        let past = (now + 7 * day - last) % (7 * day);
        let past = if past > 120 { 1 } else { past };
        (0..past)
            .rev()
            .map(|back| (now + 7 * day - back) % (7 * day))
            .map(|m| Moment::Minute { weekday: m / day, minute: m % day })
            .collect()
    }

    /// Whether the routine may start: not in a circle with another ("card stops: start it").
    fn may_start(&mut self, id: &str, at: u64) -> bool {
        let s = self.starts.entry(id.into()).or_default();
        s.retain(|t| at - t < 60_000);
        s.push(at);
        s.len() <= STARTS_A_MINUTE
    }
}

impl Controller {
    fn routines_path(&self) -> PathBuf {
        self.config_path.with_file_name("routines.json")
    }

    fn save_active(&self) {
        let r = &self.routines;
        let v = json!({"active": r.active, "undo": serde_json::to_value(&r.undo).unwrap_or_default()});
        let _ = std::fs::write(self.routines_path(), v.to_string());
    }

    fn read_active(&mut self) {
        let v = std::fs::read_to_string(self.routines_path()).ok();
        let v: Value = v.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        self.routines.active = serde_json::from_value(v["active"].clone()).unwrap_or_default();
        self.routines.undo = serde_json::from_value(v["undo"].clone()).unwrap_or_default();
    }

    /// What `f` says about the conditions as things are now; `reach` answers what is asked of the network.
    fn with_now<T>(&self, reach: &dyn Fn(&Ask) -> Option<bool>, f: impl FnOnce(&Now) -> T) -> T {
        let none = Default::default();
        let (weekday, minute) = log::local_clock();
        let switches = self.quick.locked().switches.clone();
        f(&Now {
            net: self.net_last.as_ref().unwrap_or(&none),
            weekday,
            minute,
            card: &|id| matches!(self.manager.state(id), State::Running | State::Starting),
            switch: &|name| switches.iter().any(|(id, n, on)| *on && is_named(id, n, name)),
            reach,
        })
    }

    /// Looks at the routines (every second, and when something they hang on changed): what is over ends, what
    /// holds now starts, and the steps that are due are done.
    pub(super) fn routines_look(&mut self) {
        // (nothing is known about the networks yet)
        if self.net_last.is_none() {
            return;
        }
        let list = routines::load(&self.glob);
        let first = !std::mem::replace(&mut self.routines.read, true);
        if first {
            self.read_active();
        }
        let clock = log::local_clock();
        let mut moments = self.routines.minutes(clock);
        moments.append(&mut self.routines.happened);
        if list.is_empty() && self.routines.active.is_empty() && self.routines.runs.is_empty() {
            self.routines.waiting.clear();
            return;
        }
        let at = self.routines.now();
        self.routines.loaded = None;
        // (one deleted or turned off goes no further, unless it was run by hand)
        self.routines.runs.retain(|run| list.iter().any(|r| r.id == run.id && (r.on || run.why == Why::ByHand)));

        let was = self.routines.active.clone();
        let up = |a: &Ask| self.routines.answers.up(a);
        let active = self.with_now(&up, |now| routines::evaluate(&list, now, &was));
        self.routines.active = active.clone();
        let changed = active != was;
        // (what ends before what starts: a routine that starts finds things as they were)
        for id in was.difference(&active) {
            self.routine_over(list.iter().find(|r| r.id == *id), id);
        }
        // (at the first look those that were active before start too: their steps are done again)
        for r in list.iter().filter(|r| active.contains(&r.id) && (first || !was.contains(&r.id))) {
            self.routine_start(r, at);
        }
        for m in moments {
            for i in routines::fired(&list, &m) {
                let id = &list[i].id;
                if !self.routines.waiting.iter().any(|w| w.0 == *id) {
                    self.routines.waiting.push((id.clone(), at));
                }
            }
        }
        for (id, since) in std::mem::take(&mut self.routines.waiting) {
            let Some(r) = list.iter().find(|r| r.id == id && r.on) else { continue };
            let up = |a: &Ask| self.routines.answers.up(a);
            let me = Active { ids: &active, me: &id };
            match self.with_now(&up, |now| routines::group_holds(&r.only, now, me, true)) {
                Some(true) => self.routine_start(r, at),
                None if at < since + MOMENT_WAITS => self.routines.waiting.push((id, since)),
                _ => {}
            }
        }
        let busy = self.routines.runs.len();
        self.routine_steps(&list);
        self.ask_network(&list);
        if changed || first {
            self.save_active();
        }
        if changed || first || busy != self.routines.runs.len() {
            self.send_settings();
        }
    }

    /// Asks the network what the routines want to know, each question on a thread of its own.
    fn ask_network(&mut self, list: &[Routine]) {
        let Some(net) = self.net_last.clone() else { return };
        let running: HashSet<String> = self.routines.runs.iter().map(|r| r.id.clone()).collect();
        let wanted = routines::asks(list, &|id| running.contains(id));
        let at = self.routines.now();
        let net = Arc::new(net);
        for ask in self.routines.answers.due(wanted, at) {
            let tx = self.tx.clone();
            reach::spawn(ask, net.clone(), move |ask, r| {
                let _ = tx.send(Msg::Work(Box::new(move |c: &mut Controller| {
                    c.routines.answers.take(&ask, at, r.is_ok());
                    c.routines_look();
                })));
            });
        }
    }

    fn routine_log(&mut self, r: &Routine, text: &str) {
        self.app_log(Level::Setting, &tr(text).replace("{name}", &routines::title(r)));
    }

    fn routine_start(&mut self, r: &Routine, at: u64) {
        if !self.routines.may_start(&r.id, at) {
            if self.routines.starts[&r.id].len() == STARTS_A_MINUTE + 1 {
                let msg = tr("Routine '{name}' starts over and over: left alone for a minute");
                self.app_log(Level::Warn, &msg.replace("{name}", &routines::title(r)));
            }
            return;
        }
        self.routine_log(r, "Routine '{name}' started");
        self.routines.runs.retain(|x| x.id != r.id);
        self.routines.runs.push(Run::new(r, &r.steps, Why::Started));
    }

    /// The state of a routine is over (or it was turned off or deleted: then nothing is put back).
    fn routine_over(&mut self, r: Option<&Routine>, id: &str) {
        self.routines.runs.retain(|x| x.id != id);
        let undo = self.routines.undo.remove(id).unwrap_or_default();
        let Some(r) = r.filter(|r| r.on) else { return };
        self.routine_log(r, "Routine '{name}' stopped");
        match &r.end {
            End::Keep => {}
            End::Steps { steps } => self.routines.runs.push(Run::new(r, steps, Why::Over)),
            End::Restore => {
                for c in undo.iter().rev() {
                    let now = self.as_it_is(&c.set);
                    if let Some(s) = routines::back(c, now, self.routines.undo.values_mut()) {
                        self.routine_do(&s);
                    }
                }
            }
        }
    }

    /// Does the steps that are due.
    fn routine_steps(&mut self, list: &[Routine]) {
        let mut runs = std::mem::take(&mut self.routines.runs);
        runs.retain_mut(|run| {
            loop {
                let at = self.routines.now();
                let me = run.id.clone();
                // (what an "if" needs to know and does not)
                let open = RefCell::new((vec![], at));
                let next = {
                    let holds = |g: &Group, since: u64| {
                        let new = |a: &Ask| {
                            let up = self.routines.answers.since(a, since);
                            if up.is_none() {
                                let mut open = open.borrow_mut();
                                open.0.push(a.clone());
                                open.1 = since;
                            }
                            up
                        };
                        let me = Active { ids: &self.routines.active, me: &me };
                        self.with_now(&new, |now| routines::group_holds(g, now, me, false))
                    };
                    run.next(at, list, &holds)
                };
                let (asks, since) = open.into_inner();
                self.routines.answers.renew(&asks, since);
                match next {
                    Next::Do(s) => self.routine_step(list, run, s),
                    Next::Later => return true,
                    Next::Done => return false,
                }
            }
        });
        // (a step may have started none: the list is only changed by a look)
        self.routines.runs = runs;
    }

    fn routine_step(&mut self, list: &[Routine], run: &Run, s: Step) {
        // (two routines starting at once and wanting a profile each: the first one's)
        if matches!(s, Step::Profile { .. }) && run.why != Why::Over {
            match &self.routines.loaded {
                Some(id) if *id != run.id => {
                    let Step::Profile { name } = &s else { return };
                    let msg = tr("Profile '{name}' was not loaded: another routine loaded one just now");
                    self.app_log(Level::Info, &msg.replace("{name}", name));
                    return;
                }
                _ => self.routines.loaded = Some(run.id.clone()),
            }
        }
        let back = run.why != Why::Over
            && self.routines.active.contains(&run.id)
            && list.iter().any(|r| r.id == run.id && r.end == End::Restore);
        let before = if back { self.as_it_is(&s) } else { None };
        self.routine_do(&s);
        // (only what came to be: a profile that is gone changed nothing)
        if let Some(before) = before.filter(|_| self.as_it_is(&s).as_ref() == Some(&s)) {
            routines::note(self.routines.undo.entry(run.id.clone()).or_default(), s, before);
            self.save_active();
        }
    }

    /// The thing a step is about as it is now, as the step that would make it so (None: there is no such thing)
    fn as_it_is(&self, s: &Step) -> Option<Step> {
        let q = self.quick.locked();
        Some(match s {
            Step::Profile { .. } => {
                let name = self.glob["profile"].as_str().filter(|n| !n.is_empty())?;
                Step::Profile { name: name.into() }
            }
            Step::Switch { name, .. } => {
                let on = q.switches.iter().find(|(id, n, _)| is_named(id, n, name))?.2;
                Step::Switch { name: name.clone(), on }
            }
            Step::Power { .. } => Step::Power { on: self.app_on },
            Step::Card { id, .. } => {
                self.proxy(id)?;
                let start = matches!(self.manager.state(id), State::Running | State::Starting);
                Step::Card { id: id.clone(), start }
            }
            Step::Member { group, .. } => {
                let member = q.groups.iter().find(|g| g.0 == *group)?.3.clone();
                Step::Member { group: group.clone(), member }
            }
            _ => return None,
        })
    }

    fn routine_do(&mut self, s: &Step) {
        match s {
            Step::Profile { name } => {
                if !name.is_empty()
                    && self.glob["profile"].as_str() != Some(name.as_str())
                    && let Err(e) = self.profile_command("profile_load", name)
                {
                    self.app_log(Level::Warn, &e);
                }
            }
            Step::Switch { name, on } => {
                let found = self.quick.locked().switches.iter().find(|(id, n, _)| is_named(id, n, name)).cloned();
                match found {
                    Some((id, _, cur)) if cur != *on => {
                        self.platform_command(&json!({"cmd": "set_switch", "id": id, "on": on}));
                    }
                    None if !name.is_empty() => {
                        self.app_log(Level::Warn, &tr("There is no switch '{name}'").replace("{name}", name))
                    }
                    _ => {}
                }
            }
            Step::Power { on } => self.home_power(*on),
            Step::Card { id, start } => {
                let Some(p) = self.proxy(id).cloned() else {
                    if !id.is_empty() {
                        self.app_log(Level::Warn, &tr("A routine's card is no longer on the board"));
                    }
                    return;
                };
                let running = matches!(self.manager.state(id), State::Running | State::Starting);
                if *start && !running {
                    self.card_log(&p, Level::Info, &tr("Started by a routine"));
                    self.restart_at.remove(id);
                    let _ = self.manager.start(&p, &self.glob);
                } else if !start && running {
                    self.restart_at.remove(id);
                    self.waiting_link.remove(id);
                    let _ = self.manager.stop_because(id, &tr("by a routine"));
                }
            }
            Step::Member { group, member } => {
                self.platform_command(&json!({"cmd": "select_member", "group": group, "member": member}));
            }
            Step::Notify { text } if !text.trim().is_empty() => self.notify_user(text.trim()),
            // (the others are `Run`'s own)
            _ => {}
        }
    }

    /// The routine run by hand: its steps from the first one, whatever its conditions say
    pub(super) fn routine_run(&mut self, id: &str) -> Result<String, String> {
        let list = routines::load(&self.glob);
        let r = list.iter().find(|r| r.id == id || r.name.trim().eq_ignore_ascii_case(id.trim()));
        let r = r.ok_or_else(|| tr("No routine '{name}'").replace("{name}", id))?;
        self.routine_log(r, "Routine '{name}' run by hand");
        self.routines.runs.retain(|x| x.id != r.id);
        self.routines.runs.push(Run::new(r, &r.steps, Why::ByHand));
        self.routines.loaded = None;
        self.routine_steps(&list);
        self.ask_network(&list);
        self.send_settings();
        Ok(tr("Routine '{name}' run by hand").replace("{name}", &routines::title(r)))
    }

    /// Whether an address answers, for the editor's "Check now": the answer goes to the client that asked.
    pub(super) fn reach_check(&mut self, n: u64, v: &Value) {
        let text = |k: &str| v[k].as_str().unwrap_or("").trim().to_string();
        let ask = Ask { target: text("target"), via: text("via") };
        let net = Arc::new(self.net_last.clone().unwrap_or_default());
        let tx = self.tx.clone();
        reach::spawn(ask, net, move |ask, r| {
            let _ = tx.send(Msg::Work(Box::new(move |c: &mut Controller| {
                let (ok, text) = match r {
                    Ok(t) => (true, t),
                    Err(e) => (false, e),
                };
                c.send_to(n, &json!({"ev": "reach", "target": ask.target, "via": ask.via, "ok": ok, "text": text}));
            })));
        });
    }
}

/// a switch by its id or its name
fn is_named(id: &str, name: &str, want: &str) -> bool {
    id == want || name.eq_ignore_ascii_case(want)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_minutes_since_the_last_look() {
        let mut r = Routines::new();
        let m = |weekday, minute| Moment::Minute { weekday, minute };
        r.minute = (6, 1438);
        assert_eq!(r.minutes((6, 1438)), []);
        assert_eq!(r.minutes((0, 1)), [m(6, 1439), m(0, 0), m(0, 1)]);
        // (asleep for longer than two hours)
        assert_eq!(r.minutes((0, 300)), [m(0, 300)]);
    }

    #[test]
    fn one_that_starts_over_and_over_is_left_alone() {
        let mut r = Routines::new();
        assert!((0..STARTS_A_MINUTE).all(|i| r.may_start("a", i as u64)));
        assert!(!r.may_start("a", 100) && r.may_start("b", 100));
        assert!(r.may_start("a", 70_000));
    }
}
