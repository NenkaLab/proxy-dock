//! A proxy made step by step: where it is used, where it goes, its name and port; then the core makes and runs it and
//! says whether a site answered. Pure: `pages::wizard` draws it, the core's `routedock_core::wizard` does the making.

use routedock_core::{i18n::tr, wizard};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Use {
    /// apps told its address
    #[default]
    App,
    /// a phone or another device on the same network
    Lan,
    /// everything that keeps to the PC's proxy setting
    Pc,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Exit {
    #[default]
    Direct,
    Link,
    Subscription,
    Server,
    /// one on the board
    Block,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Step {
    #[default]
    Use,
    Exit,
    Name,
    /// asked of the core
    Making,
    Done,
}

/// How the proxy made is doing.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Health {
    #[default]
    Checking,
    /// a site answered through it, or what is wrong
    Good(String),
    Bad(String),
}

/// What is in the fields.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Typed {
    pub link: String,
    pub url: String,
    pub host: String,
    pub host_port: String,
    pub user: String,
    pub pass: String,
    pub name: String,
    pub port: String,
    pub lan_user: String,
    pub lan_pass: String,
}

/// What a client is told: the core's {name, host, port, username, password, url}.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Address {
    pub name: String,
    pub host: String,
    pub port: i64,
    pub username: String,
    pub password: String,
    pub url: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Wizard {
    pub step: Step,
    pub to: Use,
    pub exit: Exit,
    /// the typed server's kind (in `wizard::TYPED`), the exit on the board (in `exits`)
    pub server: usize,
    pub block: usize,
    /// others on the network are asked for a username and password
    pub auth: bool,
    /// what the core said to start from
    pub exits: Vec<(String, String)>,
    pub pc: String,
    pub pc_can: bool,
    /// why the core did not make it
    pub error: String,
    pub id: String,
    pub address: Address,
    pub health: Health,
}

fn number(s: &str) -> Option<i64> {
    s.trim().parse().ok()
}

impl Wizard {
    pub fn new() -> Self {
        Self { auth: true, ..Self::default() }
    }

    /// The core's "wizard_info": the exits on the board and the PC's proxy now.
    pub fn info(&mut self, v: &Value) {
        let text = |v: &Value| v.as_str().unwrap_or("").to_string();
        self.exits = v["exits"].as_array().into_iter().flatten().map(|e| (text(&e[0]), text(&e[1]))).collect();
        self.block = self.block.min(self.exits.len().saturating_sub(1));
        self.pc = text(&v["pc"]);
        self.pc_can = v["pc_can"] == json!(true);
    }

    /// What the core says of the making. Whether it changed anything here.
    pub fn apply(&mut self, v: &Value) -> bool {
        let s = |v: &Value| v.as_str().unwrap_or("").to_string();
        // (of another one, made before this was opened again)
        let mine = self.step == Step::Done && v["id"] == json!(self.id);
        match v["stage"].as_str().unwrap_or("") {
            "refused" if self.step == Step::Making => {
                self.error = s(&v["error"]);
                // (back where it can be put right)
                self.step = if self.exit == Exit::Subscription { Step::Exit } else { Step::Name };
            }
            "made" => {
                let a = &v["address"];
                self.step = Step::Done;
                self.id = s(&v["id"]);
                self.health = Health::Checking;
                self.address = Address {
                    name: s(&a["name"]),
                    host: s(&a["host"]),
                    port: a["port"].as_i64().unwrap_or(0),
                    username: s(&a["username"]),
                    password: s(&a["password"]),
                    url: s(&a["url"]),
                };
            }
            "failed" if mine => self.health = Health::Bad(s(&v["error"])),
            "checked" if mine => {
                let text = s(&v["text"]);
                self.health = if v["ok"] == json!(true) { Health::Good(text) } else { Health::Bad(text) };
            }
            _ => return false,
        }
        true
    }

    fn exit_spec(&self, t: &Typed) -> Value {
        match self.exit {
            Exit::Direct => json!({"kind": "direct"}),
            Exit::Link => json!({"kind": "link", "text": t.link}),
            Exit::Subscription => json!({"kind": "subscription", "url": t.url}),
            Exit::Server => json!({"kind": "server", "type": wizard::TYPED[self.server], "host": t.host,
                "port": number(&t.host_port), "username": t.user, "password": t.pass}),
            Exit::Block => json!({"kind": "block", "id": self.exits.get(self.block).map_or("", |e| &e.0)}),
        }
    }

    /// What is typed for the exit: usable (what it is), wrong (why), or not there yet.
    pub fn look(&self, t: &Typed) -> Option<Result<String, String>> {
        wizard::look(&self.exit_spec(t))
    }

    /// What is wrong with the port, if anything.
    pub fn port_error(&self, t: &Typed) -> Option<String> {
        (!t.port.trim().is_empty() && !number(&t.port).is_some_and(|p| (1..=65535).contains(&p)))
            .then(|| tr("Invalid inbound port"))
    }

    /// Whether the step is filled in.
    pub fn ready(&self, t: &Typed) -> bool {
        match self.step {
            Step::Use => self.to != Use::Pc || self.pc_can,
            Step::Exit => (self.exit != Exit::Block || !self.exits.is_empty()) && matches!(self.look(t), Some(Ok(_))),
            Step::Name => {
                let named = !t.lan_user.trim().is_empty() && !t.lan_pass.is_empty();
                !t.port.trim().is_empty()
                    && self.port_error(t).is_none()
                    && (self.to != Use::Lan || !self.auth || named)
            }
            Step::Making => false,
            Step::Done => true,
        }
    }

    /// The next step; what the core is asked for after the last one.
    pub fn next(&mut self, t: &Typed) -> Option<Value> {
        if !self.ready(t) {
            return None;
        }
        self.error.clear();
        match self.step {
            Step::Use => self.step = Step::Exit,
            Step::Exit => self.step = Step::Name,
            Step::Name => {
                self.step = Step::Making;
                let auth = self.to == Use::Lan && self.auth;
                return Some(json!({
                    "cmd": "wizard_make",
                    "use": match self.to { Use::App => "app", Use::Lan => "lan", Use::Pc => "pc" },
                    "name": if t.name.trim().is_empty() { self.usual_name() } else { t.name.trim().to_string() },
                    "port": number(&t.port),
                    "username": if auth { t.lan_user.trim() } else { "" },
                    "password": if auth { t.lan_pass.as_str() } else { "" },
                    "exit": self.exit_spec(t),
                }));
            }
            Step::Making | Step::Done => {}
        }
        None
    }

    pub fn back(&mut self) {
        self.error.clear();
        self.step = match self.step {
            Step::Exit => Step::Use,
            Step::Name => Step::Exit,
            // (the core is slow to answer, or the change was not confirmed)
            Step::Making => Step::Name,
            s => s,
        };
    }

    /// Whether `name` is none the user gave: empty, or the usual one of any use.
    pub fn unnamed(name: &str) -> bool {
        let usual = |to| Self { to, ..Self::default() }.usual_name();
        name.trim().is_empty() || [Use::App, Use::Lan, Use::Pc].into_iter().any(|to| usual(to) == name.trim())
    }

    /// The name it gets when none is typed.
    pub fn usual_name(&self) -> String {
        tr(match self.to {
            Use::App => "Apps on this PC",
            Use::Lan => "Phone and other devices",
            Use::Pc => "Whole PC",
        })
    }

    /// Where it goes, in a few words.
    pub fn exit_name(&self, t: &Typed) -> String {
        match self.exit {
            Exit::Direct => tr("Straight out"),
            Exit::Link => self.look(t).and_then(Result::ok).unwrap_or_default(),
            Exit::Subscription => tr("Subscription"),
            Exit::Server => format!("{}:{}", t.host.trim(), t.host_port.trim()),
            Exit::Block => self.exits.get(self.block).map(|e| e.1.clone()).unwrap_or_default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed() -> Typed {
        Typed { port: "7890".into(), lan_user: "me".into(), lan_pass: "x".into(), ..Default::default() }
    }

    #[test]
    fn three_steps_make_it() {
        let (mut w, t) = (Wizard::new(), typed());
        assert_eq!(w.next(&t), None);
        assert_eq!(w.next(&t), None);
        let v = w.next(&t).unwrap();
        assert_eq!((&v["use"], &v["exit"]["kind"], &v["port"]), (&json!("app"), &json!("direct"), &json!(7890)));
        assert_eq!(v["username"], json!(""), "only others on the network are asked");
        assert_eq!(w.step, Step::Making);
        assert!(w.apply(&json!({"stage": "made", "id": "a", "address": {"host": "127.0.0.1", "port": 7890}})));
        assert_eq!((w.step, w.address.port, &w.health), (Step::Done, 7890, &Health::Checking));
        assert!(!w.apply(&json!({"stage": "checked", "id": "old", "ok": true})));
        assert!(w.apply(&json!({"stage": "checked", "id": "a", "ok": false, "text": "no"})));
        assert_eq!(w.health, Health::Bad("no".into()));
    }

    #[test]
    fn a_step_waits_for_what_it_needs() {
        let (mut w, mut t) = (Wizard::new(), typed());
        w.to = Use::Pc;
        assert!(!w.ready(&t), "not every system has a proxy setting to take");
        w.info(&json!({"pc_can": true, "exits": [["x", "Tokyo"]], "pc": "Old"}));
        assert!(w.ready(&t));
        w.next(&t);
        w.exit = Exit::Link;
        assert!(!w.ready(&t) && w.look(&t).is_none());
        t.link = "hello".into();
        assert!(!w.ready(&t) && w.look(&t).unwrap().is_err());
        t.link = "trojan://pw@a.example:443#T".into();
        assert!(w.ready(&t));
        w.exit = Exit::Server;
        (t.host, t.host_port) = ("a".into(), "x".into());
        assert!(!w.ready(&t));
        w.exit = Exit::Block;
        assert!(w.ready(&t));
        assert_eq!(w.exit_name(&t), "Tokyo");
        w.next(&t);
        t.port = "99999".into();
        assert!(!w.ready(&t) && w.port_error(&t).is_some());
        t.port = "80".into();
        (w.to, t.lan_pass) = (Use::Lan, String::new());
        assert!(!w.ready(&t));
        w.auth = false;
        assert!(w.ready(&t));
    }

    #[test]
    fn a_refusal_goes_back_to_where_it_can_be_put_right() {
        for (exit, step) in [(Exit::Subscription, Step::Exit), (Exit::Direct, Step::Name)] {
            let mut w = Wizard { step: Step::Making, exit, ..Wizard::new() };
            assert!(w.apply(&json!({"stage": "refused", "error": "why"})));
            assert_eq!((w.step, w.error.as_str()), (step, "why"));
            w.back();
            assert!(w.error.is_empty());
        }
    }
}
