//! A settings file (`.routedock`), in a dialog over any page: the password it is saved under; the password that
//! opens it, then what is in it and what to do with that. The core reads and writes it (controller/setfile.rs).

use std::path::PathBuf;

use gpui::{
    AnyElement, AppContext, Context, Entity, FocusHandle, Focusable, IntoElement, KeyDownEvent, ParentElement, Styled,
    Subscription, Window, div, prelude::*, px,
};
use routedock_core::{i18n::tr, lock::MIN_PASSWORD};
use serde_json::{Value, json};

use crate::{
    panel::link::Sender,
    theme::{Theme, typescale},
    ui::{Icon, ListItem, StyledExt, TextField, dialog::Dialog, list, motion, text_field::TextChanged},
};

#[derive(Clone, Debug, PartialEq)]
enum Stage {
    /// saving one: a password, twice; the folder the file dialog starts in and the file's name
    New { dir: PathBuf, name: String },
    /// opening one: its password (`asked`: sent, not answered yet)
    Locked { path: String, made: String, asked: bool },
    /// what is in it
    Ready { path: String, made: String, holds: String, servers: String, cautions: Vec<String> },
}

pub struct FileView {
    core: Option<Sender>,
    stage: Option<Stage>,
    /// the password, and again
    fields: Option<([Entity<TextField>; 2], [Subscription; 2])>,
    /// shown, or on its way out
    shown: bool,
    /// where the keyboard was before it
    back: Option<FocusHandle>,
}

/// "RouteDock 4.6.0, 2026-12-26 14:03"
fn made_by(meta: &Value) -> String {
    let when = meta["created"].as_i64().map(routedock_core::log::local_minute).unwrap_or_default();
    let who = format!("{} {}", meta["app"].as_str().unwrap_or(""), meta["app_version"].as_str().unwrap_or(""));
    [who.trim(), when.trim()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ")
}

impl FileView {
    pub fn new(core: Option<Sender>) -> Self {
        Self { core, stage: None, fields: None, shown: false, back: None }
    }

    fn send(&self, v: Value) {
        if let Some(c) = &self.core {
            c.send(&v);
        }
    }

    /// "file" from the core (a file to be opened) or from the settings (one to be saved).
    pub fn event(&mut self, v: &Value, cx: &mut Context<Self>) {
        let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
        match s("stage").as_str() {
            "new" => {
                self.start(Stage::New { dir: s("dir").into(), name: s("name") }, cx);
            }
            "locked" => {
                self.start(Stage::Locked { path: s("path"), made: made_by(&v["meta"]), asked: false }, cx);
            }
            "refused" => {
                if let (Some(Stage::Locked { path, asked, .. }), Some((f, _))) = (&mut self.stage, &self.fields)
                    && *path == s("path")
                {
                    *asked = false;
                    f[0].update(cx, |f, _| f.set_supporting(Some(s("text").into()), true));
                }
            }
            "ready" => {
                // (put away while it was being read)
                if matches!(self.stage, Some(Stage::Locked { .. })) && !self.shown {
                    return self.send(json!({"cmd": "file_close"}));
                }
                let n = |k: &str| v[k].as_u64().unwrap_or(0).to_string();
                let holds = [(tr("Cards"), "cards"), (tr("Exits"), "exits"), (tr("Other blocks"), "others")]
                    .map(|(label, k)| format!("{label} {}", n(k)))
                    .join("  ·  ");
                let list = |k: &str| v[k].as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from);
                self.fields = None;
                self.stage = Some(Stage::Ready {
                    path: s("path"),
                    made: made_by(&v["meta"]),
                    holds,
                    servers: s("servers"),
                    cautions: list("cautions").collect(),
                });
                self.shown = true;
            }
            _ => {}
        }
        cx.notify();
    }

    fn start(&mut self, stage: Stage, cx: &mut Context<Self>) {
        let label = if matches!(stage, Stage::New { .. }) { "Password (at least 8 characters)" } else { "Password" };
        let fields = [label, "Type it again"].map(|label| {
            cx.new(|cx| {
                let mut f = TextField::new(tr(label), cx);
                f.set_secret(true);
                f
            })
        });
        let changes = [0, 1].map(|i| {
            cx.subscribe(&fields[i], |this, _, _: &TextChanged, cx| {
                this.check(cx);
                cx.notify();
            })
        });
        self.fields = Some((fields, changes));
        self.stage = Some(stage);
        self.shown = true;
    }

    fn typed(&self, cx: &gpui::App) -> [String; 2] {
        self.fields.as_ref().map(|(f, _)| [0, 1].map(|i| f[i].read(cx).text().to_string())).unwrap_or_default()
    }

    /// Says under the fields what is wrong with them.
    fn check(&mut self, cx: &mut Context<Self>) {
        let [one, two] = self.typed(cx);
        let new = matches!(self.stage, Some(Stage::New { .. }));
        let Some((f, _)) = &self.fields else { return };
        let short = new && !one.is_empty() && one.chars().count() < MIN_PASSWORD;
        let differ = new && !two.is_empty() && !one.starts_with(&two);
        for (f, wrong) in [
            (&f[0], short.then(|| tr("The password needs at least 8 characters"))),
            (&f[1], differ.then(|| tr("The two entries are not the same"))),
        ] {
            let is = wrong.is_some();
            f.update(cx, |f, _| f.set_supporting(wrong.map(Into::into), is));
        }
    }

    /// The main button can be pressed.
    fn ready(&self, cx: &gpui::App) -> bool {
        let [one, two] = self.typed(cx);
        match &self.stage {
            Some(Stage::New { .. }) => one.chars().count() >= MIN_PASSWORD && one == two,
            Some(Stage::Locked { asked, .. }) => !asked && !one.is_empty(),
            Some(Stage::Ready { .. }) => true,
            None => false,
        }
    }

    fn next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.shown || !self.ready(cx) {
            return;
        }
        let [password, _] = self.typed(cx);
        match self.stage.clone() {
            Some(Stage::New { dir, name }) => {
                let path = cx.prompt_for_new_path(&dir, Some(&name));
                cx.spawn_in(window, async move |this, cx| {
                    let Some(path) = path.await.ok().and_then(Result::ok).flatten() else { return };
                    let _ = this.update_in(cx, |this, window, cx| {
                        this.send(json!({"cmd": "backup", "path": path.to_string_lossy(), "password": password}));
                        this.close(window, cx);
                    });
                })
                .detach();
            }
            Some(Stage::Locked { path, .. }) => {
                if let Some(Stage::Locked { asked, .. }) = &mut self.stage {
                    *asked = true;
                }
                self.send(json!({"cmd": "file_open", "path": path, "password": password}));
                cx.notify();
            }
            Some(Stage::Ready { .. }) => self.apply("replace", window, cx),
            None => {}
        }
    }

    fn apply(&mut self, how: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.shown {
            self.send(json!({"cmd": "file_apply", "how": how}));
            self.close(window, cx);
        }
    }

    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.shown {
            self.send(json!({"cmd": "file_close"}));
            self.close(window, cx);
        }
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.shown = false;
        if let Some(f) = self.back.take() {
            window.focus(&f, cx);
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(motion::EXIT).await;
            let _ = this.update(cx, |this, cx| {
                if !this.shown {
                    this.put_away();
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Gone at once, with what was typed (the lock screen comes).
    pub fn put_away(&mut self) {
        (self.stage, self.fields, self.shown, self.back) = (None, None, false, None);
    }

    pub fn dialog(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let stage = self.stage.clone()?;
        if self.back.is_none() && self.shown {
            self.back = window.focused(cx);
        }
        let c = *Theme::colors(cx);
        let file = |path: &str| {
            let name = std::path::Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned());
            div().type_style(typescale::TITLE_MEDIUM).text_color(c.on_surface).child(name.unwrap_or_default())
        };
        let content = div().w(px(440.)).max_w_full().flex().flex_col().gap(px(16.));
        let fields = self.fields.as_ref().map(|(f, _)| f.clone());
        let (title, page, content) = match &stage {
            Stage::New { .. } => (
                tr("Back up the settings"),
                0,
                content
                    .child(tr(
                        "The file is encrypted with this password, passwords and keys in it too. Without the password nobody can open it, and it cannot be recovered.",
                    ))
                    .children(fields.into_iter().flatten()),
            ),
            Stage::Locked { path, made, .. } => (
                tr("Open a settings file"),
                1,
                content.child(file(path)).child(made.clone()).children(fields.map(|[one, _]| one)),
            ),
            Stage::Ready { path, made, holds, servers, cautions } => {
                // (short, so that what to know before replacing is seen without scrolling)
                let mut row = ListItem::new("file-holds", holds.clone()).wrap();
                if !servers.is_empty() {
                    row = row.supporting(format!("{}: {servers}", tr("Servers")));
                }
                let notes = cautions.iter().enumerate().map(|(i, text)| {
                    ListItem::new(format!("file-caution-{i}"), text.clone())
                        .leading_element(Icon::new("warning").size(px(24.)).color(c.error))
                        .wrap()
                });
                let notes: Vec<_> = notes.collect();
                (
                    tr("Use these settings?"),
                    2,
                    content
                        .child(file(path))
                        .when(!made.is_empty(), |d| d.child(made.clone()))
                        .child(list(c.surface_container_highest, [row]))
                        .when(!notes.is_empty(), |d| {
                            d.child(tr("If you replace yours, know that:")).child(list(c.surface_container_highest, notes))
                        })
                        .child(tr(
                            "Replace: every block, card and setting becomes the file's; Undo brings the blocks back. Add: its blocks go under yours, not started, and your settings stay. Use only files from people you trust: your traffic goes where the file says.",
                        )),
                )
            }
        };
        let dialog = Dialog::new("file", title)
            .page(page)
            .child(content)
            .shown(self.shown)
            .ready(self.ready(cx))
            .action(tr("Cancel"), cx.listener(|this, _, window, cx| this.cancel(window, cx)));
        let next = match stage {
            Stage::New { .. } => tr("Save"),
            Stage::Locked { .. } => tr("Open"),
            Stage::Ready { .. } => tr("Replace"),
        };
        let dialog = if page == 2 {
            dialog.action(tr("Add"), cx.listener(|this, _, window, cx| this.apply("add", window, cx)))
        } else {
            dialog
        };
        let dialog = dialog.action(next, cx.listener(|this, _, window, cx| this.next(window, cx)));
        Some(
            div()
                .absolute()
                .inset_0()
                .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| match e.keystroke.key.as_str() {
                    "escape" => {
                        cx.stop_propagation();
                        this.cancel(window, cx);
                    }
                    "enter" if this.in_field(window, cx) => {
                        cx.stop_propagation();
                        this.next(window, cx);
                    }
                    _ => {}
                }))
                .child(dialog)
                .into_any_element(),
        )
    }

    fn in_field(&self, window: &Window, cx: &gpui::App) -> bool {
        let focused = |e: &Entity<TextField>| e.read(cx).focus_handle(cx).is_focused(window);
        self.fields.as_ref().is_some_and(|(f, _)| f.iter().any(focused))
    }

    /// which step is shown (0 saving, 1 its password, 2 what is in it)
    #[cfg(test)]
    pub fn at(&self) -> Option<usize> {
        self.stage.as_ref().filter(|_| self.shown).map(|s| match s {
            Stage::New { .. } => 0,
            Stage::Locked { .. } => 1,
            Stage::Ready { .. } => 2,
        })
    }
}
