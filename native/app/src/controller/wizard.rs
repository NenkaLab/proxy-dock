//! The step-by-step maker's side of the controller: what it starts from, making the blocks (`routedock_core::wizard`),
//! running the card, and whether a site answers through it. Everything goes to the window that asked, as
//! {"ev": "wizard", "stage": "refused" | "made" | "failed" | "checked", ..}.

use super::*;
use routedock_core::{probe, wizard};

impl Controller {
    /// What the steps start from: a free port, the exits there are, the card that is the PC's proxy now.
    pub(super) fn wizard_info(&mut self, n: u64) {
        let pc = self.graph["pc"]["inbound"].as_str().and_then(|id| self.proxy(id)).map(name_of).unwrap_or_default();
        let msg = json!({
            "ev": "wizard_info",
            "port": wizard::port(&self.graph, |p| probe::check_port("127.0.0.1", p, false).0),
            "exits": wizard::exits(&self.graph),
            "pc": pc,
            "pc_can": routedock_core::platform::system_proxy_supported(),
            "password": routedock_core::util::random_hex(5),
        });
        self.send_to(n, &msg);
    }

    pub(super) fn wizard_make(&mut self, n: u64, spec: &Value) {
        let Some((url, ua)) = wizard::subscription(spec) else { return self.wizard_made(n, spec, None) };
        // (its servers first: without them there is nothing to make)
        let (tx, spec) = (self.tx.clone(), spec.clone());
        std::thread::spawn(move || {
            let got = routedock_core::subscription::update(&url, &ua);
            let _ = tx.send(Msg::Work(Box::new(move |c: &mut Controller| match got {
                Ok((fields, _)) => c.wizard_made(n, &spec, Some(&fields)),
                Err(e) => c.send_to(n, &json!({"ev": "wizard", "stage": "refused", "error": e})),
            })));
        });
    }

    fn wizard_made(&mut self, n: u64, spec: &Value, fetched: Option<&Map<String, Value>>) {
        let id = match wizard::make(&mut self.graph, spec, fetched) {
            Ok(id) => id,
            Err(e) => return self.send_to(n, &json!({"ev": "wizard", "stage": "refused", "error": e})),
        };
        // (the first-run guide has its answer)
        self.glob.insert("welcome_done".into(), json!(true));
        *self.shared_glob.locked() = self.glob.clone();
        let name = graph::find(&self.graph, &id).map(|(_, n)| name_of(n)).unwrap_or_default();
        self.app_log(Level::Setting, &tr("Created proxy '{name}'").replace("{name}", &name));
        self.graph_changed();
        let Some(card) = self.proxy(&id).cloned() else { return };
        let address = wizard::address(&card, &routedock_core::wg::local_lan_ip());
        self.send_to(n, &json!({"ev": "wizard", "stage": "made", "id": id, "address": address}));
        self.wizard = Some((n, id));
        let _ = self.manager.start(&card, &self.glob);
    }

    /// Card `id` runs or could not start: when it is the one just made, its window hears how it went.
    pub(super) fn wizard_status(&mut self, id: &str, st: &State) {
        let Some((n, _)) = self.wizard.as_ref().filter(|(_, card)| card == id) else { return };
        let n = *n;
        match st {
            State::Error(e) => {
                self.wizard = None;
                self.send_to(n, &json!({"ev": "wizard", "stage": "failed", "id": id, "error": e}));
            }
            State::Running => {
                self.wizard = None;
                let Some(card) = self.proxy(id).cloned() else { return };
                if !self.app_on {
                    let text = tr("RouteDock is switched off, so it refuses every connection: turn it on at Home");
                    return self
                        .send_to(n, &json!({"ev": "wizard", "stage": "checked", "id": id, "ok": false, "text": text}));
                }
                let (tx, remote, glob, id) =
                    (self.tx.clone(), self.manager.remote(), self.glob.clone(), id.to_string());
                std::thread::spawn(move || {
                    let out = probe::check_outbound(&remote, &card, &glob, &format!("__wizard_{n}__"));
                    let kind = card["outbound"]["type"].as_str().unwrap_or("direct");
                    let (ok, text) = probe::result_text(kind, &out, None);
                    let _ = tx.send(Msg::Work(Box::new(move |c: &mut Controller| {
                        c.send_to(n, &json!({"ev": "wizard", "stage": "checked", "id": id, "ok": ok, "text": text}))
                    })));
                });
            }
            _ => {}
        }
    }
}
