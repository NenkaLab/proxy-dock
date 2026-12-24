//! The block editor's model: the core's form (ev "form": `form::Field::to_json` rows, from controller.rs
//! `send_form`) and the values typed into it, and the commands that go back (`edit_preview` when a field the form
//! depends on changes, `edit_action` for buttons, `edit_save`, `edit_close`). Pure, so it is tested on its own.
//!
//! The core keeps the draft: every command carries all values typed so far, and the form comes back with them
//! applied. Whether there is anything unsaved is the core's "dirty", or a field typed into since the form came.

use std::collections::HashSet;

use routedock_core::i18n::tr;
use serde_json::{Map, Value, json};

/// a choice option whose value starts with this is a caption over the options that follow (`form::CAPTION`)
const CAPTION: char = '\u{0}';

#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub value: String,
    pub label: String,
    /// a caption over the options that follow (not choosable)
    pub caption: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum FieldKind {
    Text,
    /// shown masked
    Secret,
    Int {
        min: i64,
        max: i64,
    },
    Bool,
    Choice(Vec<Choice>),
    /// a button; the field's key is its action
    Button,
    /// a line of a list: its label and value text, and buttons (action, label)
    Item(Vec<(String, String)>),
    /// read-only text (a public key)
    Info,
    /// a heading between groups of fields
    Heading,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    pub key: String,
    pub label: String,
    pub desc: String,
    pub kind: FieldKind,
    pub value: Value,
    pub visible: bool,
    /// the form changes when this one does (it is sent at once)
    pub rerender: bool,
    /// a button whose work is running (its label says so)
    pub busy: bool,
    /// the description's tone (a probe's result: 0 normal, 1 good, 2 warning, 3 bad)
    pub tone: Option<i64>,
}

impl Field {
    /// the value as a text field shows it
    pub fn text(&self) -> String {
        text_of(&self.value)
    }
}

fn text_of(v: &Value) -> String {
    match v {
        Value::String(t) => t.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Form {
    /// the block (its key)
    pub id: String,
    /// inbound, outbound, router, relay, group
    pub kind: String,
    pub title: String,
    pub fields: Vec<Field>,
    /// the core's draft differs from the block as it was opened
    pub dirty: bool,
}

/// The form in a core "form" message.
pub fn parse(v: &Value) -> Form {
    let s = |v: &Value, k: &str| v[k].as_str().unwrap_or("").to_string();
    let pairs = |v: &Value| -> Vec<(String, String)> {
        v.as_array()
            .into_iter()
            .flatten()
            .map(|o| (o[0].as_str().unwrap_or("").to_string(), o[1].as_str().unwrap_or("").to_string()))
            .collect()
    };
    let mut fields: Vec<Field> = v["fields"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|f| {
            let kind = match f["kind"].as_str().unwrap_or("text") {
                "secret" => FieldKind::Secret,
                "int" => FieldKind::Int {
                    min: f["options"][0].as_i64().unwrap_or(i64::MIN),
                    max: f["options"][1].as_i64().unwrap_or(i64::MAX),
                },
                "bool" => FieldKind::Bool,
                "choice" => FieldKind::Choice(
                    pairs(&f["options"])
                        .into_iter()
                        .map(|(value, label)| Choice { caption: value.starts_with(CAPTION), value, label })
                        .collect(),
                ),
                "button" => FieldKind::Button,
                "item" => FieldKind::Item(pairs(&f["options"])),
                "info" => FieldKind::Info,
                "heading" => FieldKind::Heading,
                _ => FieldKind::Text,
            };
            Field {
                key: s(f, "key"),
                label: s(f, "label"),
                desc: s(f, "desc"),
                kind,
                value: f["value"].clone(),
                visible: f["visible"] != Value::Bool(false),
                rerender: f["rerender"] == Value::Bool(true),
                busy: f["busy"] == Value::Bool(true),
                tone: f["tone"].as_i64(),
            }
        })
        .collect();
    name_pairs(&mut fields);
    Form { id: s(v, "id"), kind: s(v, "kind"), title: s(v, "title"), fields, dirty: v["dirty"] == Value::Bool(true) }
}

/// The core names fields that go together in the first one ("Server address · port") and leaves the others without a
/// label, for a window that draws them in one row. Here each is a field of its own, so each gets its own name.
fn name_pairs(fields: &mut [Field]) {
    let typed = |f: &Field| {
        matches!(f.kind, FieldKind::Text | FieldKind::Secret | FieldKind::Int { .. } | FieldKind::Choice(_))
    };
    let mut i = 0;
    while i < fields.len() {
        let rest = fields[i + 1..].iter().take_while(|f| f.label.is_empty() && typed(f)).count();
        if rest > 0 && typed(&fields[i]) {
            let whole = fields[i].label.clone();
            let parts: Vec<&str> = whole.split(" · ").collect();
            let split = parts.len() == rest + 1;
            for (n, f) in fields[i..=i + rest].iter_mut().enumerate() {
                f.label = match f.key.as_str() {
                    _ if split => {
                        let mut letters = parts[n].chars();
                        letters.next().map(|c| c.to_uppercase().chain(letters).collect()).unwrap_or_default()
                    }
                    _ if n == 0 => whole.clone(),
                    k if k.ends_with("port") => tr("Port"),
                    k if k.ends_with("password") => tr("Password"),
                    _ => whole.clone(),
                };
            }
        }
        i += rest + 1;
    }
}

/// An open editor: the form the core sent last and the values typed into it.
#[derive(Clone, Debug, Default)]
pub struct Draft {
    pub form: Form,
    /// every value typed so far, by field key (sent with each command)
    values: Map<String, Value>,
    /// an action was sent with these: they are in the core's draft, and the keys mean other things after it (a rule's
    /// or a lane's is its place in the list, and the action may have moved it)
    acted: Option<Map<String, Value>>,
    /// the fields typed into since the form came that now differ from it
    edited: HashSet<String>,
    /// what the core said was wrong with the last save
    pub errors: Vec<String>,
}

impl Draft {
    pub fn new(form: Form) -> Self {
        Self { form, ..Default::default() }
    }

    /// The core sent the form again (after a preview or an action): what was typed is in it now. Another
    /// block's form starts over.
    pub fn update(&mut self, form: Form) {
        if form.id != self.form.id {
            *self = Self::new(form);
            return;
        }
        self.form = form;
        self.edited.clear();
        // (typed again while the action was on its way: kept; and what a new item is to be, which is no value of the
        // block's)
        if let Some(sent) = self.acted.take() {
            self.values.retain(|k, v| sent.get(k) != Some(v) || k == "rule_template");
        }
    }

    pub fn field(&self, key: &str) -> Option<&Field> {
        self.form.fields.iter().find(|f| f.key == key)
    }

    /// a field's value now: as typed, else as the core sent it
    pub fn value(&self, key: &str) -> Value {
        self.values.get(key).cloned().or_else(|| self.field(key).map(|f| f.value.clone())).unwrap_or(Value::Null)
    }

    pub fn text(&self, key: &str) -> String {
        text_of(&self.value(key))
    }

    /// The chosen option of a choice field (None: none of them).
    pub fn chosen(&self, key: &str) -> Option<&Choice> {
        let v = self.text(key);
        match &self.field(key)?.kind {
            FieldKind::Choice(o) => o.iter().find(|c| !c.caption && c.value == v),
            _ => None,
        }
    }

    /// Field `key` now holds `value`; the command to send at once when the form depends on it.
    pub fn set(&mut self, key: &str, value: Value) -> Option<Value> {
        let f = self.field(key)?;
        let (same, rerender) = (f.value == value || text_of(&f.value) == text_of(&value), f.rerender);
        self.values.insert(key.to_string(), value);
        if same {
            self.edited.remove(key);
        } else {
            self.edited.insert(key.to_string());
        }
        rerender.then(|| self.command("edit_preview", None))
    }

    /// Something unsaved: in the core's draft, or typed here.
    pub fn dirty(&self) -> bool {
        self.form.dirty || !self.edited.is_empty()
    }

    /// A button's command (`action`: a plain button's key, or one of an item's buttons); `clipboard` goes along
    /// for "link.paste".
    pub fn action(&mut self, action: &str, clipboard: Option<String>) -> Value {
        self.acted = Some(self.values.clone());
        let mut v = self.command("edit_action", Some(action));
        if action == "link.paste" {
            v["values"]["clipboard"] = json!(clipboard.unwrap_or_default());
        }
        v
    }

    /// `key` set to `value` (a picked file or programs) and the form asked for again with it
    pub fn preview_with(&mut self, key: &str, value: &str) -> Value {
        self.values.insert(key.to_string(), json!(value));
        self.edited.remove(key);
        self.command("edit_preview", None)
    }

    /// A WireGuard file read for "ui.wg.import": its text and name go to the core with the values.
    pub fn wg_import(&mut self, text: &str, name: &str) -> Value {
        self.acted = Some(self.values.clone());
        let mut v = self.command("edit_action", Some("wg.import"));
        v["values"]["conf_text"] = json!(text);
        v["values"]["conf_name"] = json!(name);
        v
    }

    pub fn save(&self) -> Value {
        self.command("edit_save", None)
    }

    pub fn close() -> Value {
        json!({"cmd": "edit_close"})
    }

    fn command(&self, cmd: &str, action: Option<&str>) -> Value {
        let mut v = json!({"cmd": cmd, "id": self.form.id, "values": self.values});
        if let Some(a) = action {
            v["action"] = json!(a);
        }
        v
    }
}

/// A button the window does itself, its result then going into the draft.
#[derive(Clone, Debug, PartialEq)]
pub enum WindowSide {
    /// "ui.pick.<field>": the program picker for that field
    Pick(String),
    /// "ui.browse.<field>": a file's path into that field
    Browse(String),
    /// "ui.wg.import": a WireGuard file's text, to the core
    WgImport,
    /// another "ui.…" this window does not know
    Unknown,
}

pub fn window_side(action: &str) -> Option<WindowSide> {
    let what = action.strip_prefix("ui.")?;
    Some(if let Some(f) = what.strip_prefix("pick.") {
        WindowSide::Pick(f.to_string())
    } else if let Some(f) = what.strip_prefix("browse.") {
        WindowSide::Browse(f.to_string())
    } else if what == "wg.import" {
        WindowSide::WgImport
    } else {
        WindowSide::Unknown
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form() -> Value {
        json!({"ev": "form", "id": "tokyo", "kind": "outbound", "title": "Tokyo", "dirty": false, "fields": [
            {"key": "name", "label": "Name", "desc": "", "kind": "text", "options": null, "value": "Tokyo",
             "visible": true, "rerender": false},
            {"key": "outbound.type", "label": "Type", "desc": "", "kind": "choice",
             "options": [["\u{0}Proxies", "Proxies"], ["vless", "VLESS"], ["socks", "SOCKS"]],
             "value": "vless", "visible": true, "rerender": true},
            {"key": "outbound.port", "label": "Port", "desc": "", "kind": "int", "options": [1, 65535],
             "value": 443, "visible": true, "rerender": false},
            {"key": "outbound.password", "label": "Password", "desc": "", "kind": "secret", "options": null,
             "value": "", "visible": false, "rerender": false},
            {"key": "latency.test", "label": "Testing…", "desc": "", "kind": "button", "options": null,
             "value": null, "visible": true, "rerender": false, "busy": true},
            {"key": "rules.0", "label": "Rule 1", "desc": "kr", "kind": "item",
             "options": [["rule.up.0", "Up"], ["rule.del.0", "Delete"]], "value": "direct", "visible": true,
             "rerender": false},
        ]})
    }

    #[test]
    fn every_field_of_a_pair_has_a_name() {
        // (the language is the whole process's, and other tests set it too: always to this one)
        routedock_core::i18n::apply(&json!({"language": "ko"}));
        let f = |key: &str, label: &str, kind: &str| json!({"key": key, "label": label, "kind": kind});
        let form = parse(&json!({"fields": [
            f("host", "Server address · port", "text"), f("port", "", "int"),
            f("fwd_host", "Forward to", "text"), f("fwd_port", "", "int"),
            f("sub", "Server", "text"), f("sub_selected", "", "choice"),
            f("alone", "Path · host", "text"), f("info", "", "info"),
        ]}));
        let names: Vec<_> = form.fields.iter().map(|f| f.label.as_str()).collect();
        let port = tr("Port");
        assert_eq!(
            names,
            ["Server address", "Port", "Forward to", port.as_str(), "Server", "Server", "Path · host", ""]
        );
    }

    #[test]
    fn the_cores_form_reads_back() {
        let f = parse(&form());
        assert_eq!((f.id.as_str(), f.kind.as_str(), f.title.as_str(), f.dirty), ("tokyo", "outbound", "Tokyo", false));
        assert_eq!(f.fields.len(), 6);
        let FieldKind::Choice(o) = &f.fields[1].kind else { panic!("a choice") };
        assert!(o[0].caption && !o[1].caption);
        assert_eq!(f.fields[2].kind, FieldKind::Int { min: 1, max: 65535 });
        assert_eq!(f.fields[2].text(), "443");
        assert!(!f.fields[3].visible && f.fields[3].kind == FieldKind::Secret);
        assert!(f.fields[4].busy);
        assert_eq!(
            f.fields[5].kind,
            FieldKind::Item(vec![("rule.up.0".into(), "Up".into()), ("rule.del.0".into(), "Delete".into())])
        );
        assert_eq!(parse(&Value::Null), Form::default());
    }

    #[test]
    fn typing_makes_it_dirty_and_a_rerender_field_asks_for_the_form() {
        let mut d = Draft::new(parse(&form()));
        assert!(!d.dirty());
        assert_eq!(d.set("name", json!("Osaka")), None);
        assert!(d.dirty());
        // back to what the core has: not dirty
        assert_eq!(d.set("name", json!("Tokyo")), None);
        assert!(!d.dirty());
        // (the port as typed text is the same value)
        assert_eq!(d.set("outbound.port", json!("443")), None);
        assert!(!d.dirty());
        let preview = d.set("outbound.type", json!("socks")).expect("the form depends on the type");
        assert_eq!(preview["cmd"], "edit_preview");
        assert_eq!(preview["values"]["outbound.type"], "socks");
        assert_eq!(d.chosen("outbound.type").unwrap().label, "SOCKS");
        assert_eq!(d.set("nope", json!(1)), None);
    }

    #[test]
    fn the_form_coming_back_keeps_the_values_and_its_dirt() {
        let mut d = Draft::new(parse(&form()));
        d.set("name", json!("Osaka"));
        let mut again = form();
        again["dirty"] = json!(true);
        again["fields"][0]["value"] = json!("Osaka");
        d.update(parse(&again));
        assert!(d.dirty(), "the core's draft has the change");
        assert_eq!(d.save(), json!({"cmd": "edit_save", "id": "tokyo", "values": {"name": "Osaka"}}));
        // another block: starts over
        let mut other = form();
        other["id"] = json!("osaka");
        d.update(parse(&other));
        assert_eq!(d.save()["values"], json!({}));
    }

    #[test]
    fn what_was_typed_before_an_item_moved_is_not_put_back_in_its_old_place() {
        let list = |a: &str, b: &str| {
            let f = |k: usize, v: &str| json!({"key": format!("inputs.{k}.name"), "kind": "text", "value": v});
            parse(
                &json!({"id": "rl", "kind": "relay", "fields": [f(0, a), f(1, b), {"key": "rule_template", "value": "0"}]}),
            )
        };
        let mut d = Draft::new(list("a", "b"));
        d.set("inputs.0.name", json!("first"));
        d.set("rule_template", json!("3"));
        assert_eq!(d.action("lane.down.inputs.0", None)["values"]["inputs.0.name"], "first");
        d.set("inputs.1.name", json!("typed meanwhile"));
        d.update(list("b", "first"));
        assert_eq!(d.save()["values"], json!({"inputs.1.name": "typed meanwhile", "rule_template": "3"}));
        assert_eq!(d.text("inputs.0.name"), "b");
    }

    #[test]
    fn buttons_send_their_action_with_the_values() {
        let mut d = Draft::new(parse(&form()));
        d.set("name", json!("X"));
        let a = d.action("rule.del.0", None);
        assert_eq!((a["cmd"].as_str(), a["action"].as_str()), (Some("edit_action"), Some("rule.del.0")));
        assert_eq!(a["values"]["name"], "X");
        assert_eq!(d.action("link.paste", Some("vless://x".into()))["values"]["clipboard"], "vless://x");
        assert_eq!(window_side("ui.browse.cert"), Some(WindowSide::Browse("cert".into())));
        assert_eq!(
            window_side("ui.pick.rules.0.match.process_name"),
            Some(WindowSide::Pick("rules.0.match.process_name".into()))
        );
        assert_eq!(window_side("ui.wg.import"), Some(WindowSide::WgImport));
        assert_eq!(window_side("port.check"), None);
        assert_eq!(Draft::close(), json!({"cmd": "edit_close"}));
    }
}
