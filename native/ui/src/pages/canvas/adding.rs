//! Putting new blocks on the board: every kind the core offers (hello's "add_menu"), a share link from the
//! clipboard, a config file, a ready-made proxy, a note. The core makes them, sends the board back and opens the
//! editor of those that need filling in. (On the example boards: three plain blocks, made here.)

use gpui::{AppContext, Context, Window};
use routedock_core::i18n::tr;
use serde_json::{Value, json};

use super::{CanvasPage, act};
use crate::{
    canvas::{board::Kind, geom::P},
    ui::menu::MenuEntry,
};

/// The core's list of what can be added.
#[derive(Default)]
pub(super) struct Offer {
    /// (type, name)
    inbounds: Vec<(String, String)>,
    outbounds: Vec<(String, String)>,
    /// ready-made proxies' names
    templates: Vec<String>,
}

/// A block's name without the words in brackets that explain it (a menu's row is too narrow for them).
pub(super) fn short(name: &str) -> String {
    name.split(['(', '（']).next().unwrap_or(name).trim().to_string()
}

/// A proxy is to be made step by step (`pages::wizard`, the window's).
pub struct NewProxy;

impl gpui::EventEmitter<NewProxy> for CanvasPage {}

impl CanvasPage {
    /// What the core offers to add (hello's "add_menu", with the saved snippets).
    pub fn core_add_menu(&mut self, v: &Value) {
        let text = |v: &Value| v.as_str().unwrap_or("").to_string();
        let pairs = |k: &str| -> Option<Vec<(String, String)>> {
            Some(v[k].as_array()?.iter().map(|e| (text(&e[0]), text(&e[1]))).collect())
        };
        if let (Some(inbounds), Some(outbounds)) = (pairs("inbounds"), pairs("outbounds")) {
            let templates = v["templates"].as_array().into_iter().flatten().map(|t| text(&t[0])).collect();
            self.offer = Offer { inbounds, outbounds, templates };
        }
        self.core_snippets(&v["snippets"]);
        self.core_prefabs(&v["prefabs"]);
    }

    /// The menu rows that put something on the board with its top left corner at world point `w`.
    pub(super) fn add_entries(&self, w: P, cx: &mut Context<Self>) -> Vec<MenuEntry> {
        let page = cx.entity().downgrade();
        if !self.on_core() {
            let add = |label: &str, icon: &'static str, kind: Kind| {
                let add = act(page.clone(), move |p| {
                    p.board.add_at(kind, w);
                    true
                });
                MenuEntry::item(tr(label), add).icon(icon)
            };
            return vec![
                add("Inbound", "login", Kind::Inbound),
                add("IF (one condition: then / else)", "alt_route", Kind::Router),
                add("Outbound", "dns", Kind::Outbound),
            ];
        }
        let add = |label: String, what: &'static str, ty: &str| {
            let ty = ty.to_string();
            let add = act(page.clone(), move |p| {
                p.send(json!({"cmd": "add", "what": what, "type": ty, "x": w.0, "y": w.1}));
                false
            });
            MenuEntry::item(label, add)
        };
        let types = |list: &[(String, String)], what| -> Vec<MenuEntry> {
            list.iter().map(|(ty, name)| add(name.clone(), what, ty)).collect()
        };
        let link = {
            let page = page.clone();
            MenuEntry::item(tr("From a share link (clipboard)"), move |_, cx| {
                let text = cx.read_from_clipboard().and_then(|i| i.text()).unwrap_or_default();
                let _ = page.update(cx, |p, _| p.add_link(&text, w));
            })
        };
        let mut outbounds = vec![link.icon("content_copy"), MenuEntry::Separator];
        outbounds.extend(types(&self.offer.outbounds, "outbound"));
        let routers = [
            ("Router (several rules)", "router"),
            ("IF (one condition: then / else)", "if"),
            ("Pass-through (tidy up the wiring)", "relay"),
            ("DNS (servers, rules and records for the cards that pass it)", "dns"),
            ("Wireless pair (linked without a wire)", "wireless"),
        ];
        let routers = routers.map(|(label, what)| add(short(&tr(label)), what, "")).to_vec();
        // (a proxy ready to run: the core finds its place)
        let ready = self.offer.templates.iter().enumerate().map(|(i, name)| {
            let add = act(page.clone(), move |p| {
                p.send(json!({"cmd": "add", "what": "template", "index": i}));
                false
            });
            MenuEntry::item(name.clone(), add)
        });
        let ready: Vec<_> = ready.collect();
        let mut out = vec![
            MenuEntry::submenu(tr("Add inbound"), types(&self.offer.inbounds, "inbound")).icon("login"),
            MenuEntry::submenu(tr("Add outbound"), outbounds).icon("dns"),
            MenuEntry::submenu(tr("Add router"), routers).icon("alt_route"),
        ];
        let steps = page.clone();
        let steps = MenuEntry::item(tr("New card, step by step..."), move |_, cx| {
            let _ = steps.update(cx, |_, cx| cx.emit(NewProxy));
        });
        out.insert(0, steps.icon("add"));
        if !ready.is_empty() {
            out.push(MenuEntry::submenu(tr("New card"), ready).icon("bolt"));
        }
        out.push(MenuEntry::Separator);
        out.push(self.snippets_menu(w, cx));
        out.push(self.prefabs_menu(w, cx));
        let to = page.clone();
        let import = move |_: &mut Window, cx: &mut gpui::App| {
            let _ = to.update(cx, |p, cx| p.import_file(w, cx));
        };
        let core = self.core.clone();
        let open = move |_: &mut Window, cx: &mut gpui::App| {
            if let Some(core) = core.clone() {
                crate::pages::setfile::pick(move |v| core.send(&v), cx);
            }
        };
        out.extend([
            add(tr("Note"), "note", "").icon("sticky_note"),
            MenuEntry::item(tr("Import a Clash / sing-box config..."), import).icon("folder_open"),
            MenuEntry::item(tr("Open a RouteDock file…"), open).icon("folder_open"),
        ]);
        out
    }

    /// The next block that comes is brought into view (a proxy made elsewhere in the window).
    pub fn show_new(&mut self) {
        self.fit_new = true;
    }

    /// The first-run guide was answered: the core keeps that.
    pub fn welcomed(&self) {
        self.send(json!({"cmd": "welcome_done"}));
    }

    fn add_link(&self, text: &str, w: P) {
        self.send(json!({"cmd": "add", "what": "link", "type": "", "text": text, "x": w.0, "y": w.1}));
    }

    /// Asks for a config file and gives its text to the core, which says what it could not use.
    fn import_file(&mut self, w: P, cx: &mut Context<Self>) {
        let asked = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        let read = cx.background_spawn(async move {
            let path = asked.await.ok()?.ok()??.into_iter().next()?;
            let name = path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            // (a file that is no text: empty, which the core refuses with its reason)
            Some((name, std::fs::read_to_string(&path).unwrap_or_default()))
        });
        cx.spawn(async move |this, cx| {
            let Some((name, text)) = read.await else { return };
            let _ = this.update(cx, |p, _| {
                p.send(json!({"cmd": "add", "what": "import", "text": text, "name": name, "x": w.0, "y": w.1}));
            });
        })
        .detach();
    }

    /// Where the toolbar's button puts a new block: the middle of what is seen, each a little further on.
    pub(super) fn add_place(&self) -> P {
        let ((w, h), z) = (self.open_part(), self.view.zoom);
        let on = (self.board.nodes.len() % 5) as f32 * 24.0;
        let at = self.view.to_world((w / 2.0 - 120.0 * z, h / 2.0 - 54.0 * z));
        (at.0 + on, at.1 + on)
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;

    #[gpui::test]
    fn what_the_first_run_guide_adds_is_in_view(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let t = crate::theme::Theme::build(Default::default(), cx.window_appearance());
            cx.set_global(t);
        });
        let (page, cx) = cx.add_window_view(|_, cx| CanvasPage::new(cx));
        let pc = json!({"key": "pc", "kind": 4, "title": "PC"});
        let new = json!({"key": "a", "kind": 0, "title": "New", "x": -2000, "y": 900});
        page.update(cx, |p, cx| p.core_canvas(&json!({"nodes": [pc.clone()], "links": []}), cx));
        cx.run_until_parked();
        page.update(cx, |p, cx| {
            p.show_new();
            // (the same board first: it waits on)
            p.core_canvas(&json!({"nodes": [pc.clone()], "links": []}), cx);
            p.core_canvas(&json!({"nodes": [pc, new], "links": []}), cx);
            cx.notify();
        });
        cx.run_until_parked();
        page.read_with(cx, |p, _| {
            let (w, h) = p.size();
            for n in &p.board.nodes {
                let r = p.view.rect_to_screen(&n.rect());
                assert!(r.x >= 0.0 && r.y >= 0.0 && r.x + r.w <= w && r.y + r.h <= h, "{r:?}");
            }
        });
    }

    #[gpui::test]
    fn an_offer_stays_until_another_comes(cx: &mut TestAppContext) {
        let page = cx.new(CanvasPage::new);
        page.update(cx, |p, cx| {
            p.core_add_menu(&json!({"inbounds": [["http", "HTTP"]], "outbounds": [["direct", "Direct"]],
                "templates": [["Local HTTP", "for browsers"]], "snippets": ["a"]}));
            // (a hello without it)
            p.core_add_menu(&Value::Null);
            assert_eq!(p.offer.inbounds, [("http".to_string(), "HTTP".to_string())]);
            assert_eq!((p.offer.templates.len(), p.snippets.len()), (1, 1));
            // the example boards: made here, nothing asked of the core
            assert_eq!(p.add_entries((0.0, 0.0), cx).len(), 3);
        });
    }

    #[test]
    fn a_blocks_name_goes_without_its_explanation() {
        assert_eq!(short("Router (several rules)"), "Router");
        assert_eq!(short("路由（多条规则）"), "路由");
        assert_eq!(short("DNS"), "DNS");
    }
}
