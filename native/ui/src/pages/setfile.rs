//! RouteDock's files (the settings, a profile, a snippet, a prefab), in a dialog over any page: the password one is
//! saved under; the password that opens it, then what is in it and what to do with that. The core reads and writes
//! them (controller/setfile.rs).

use std::path::PathBuf;

use gpui::{
    AnyElement, App, AppContext, Context, Entity, FocusHandle, Focusable, IntoElement, KeyDownEvent, ParentElement,
    Styled, Subscription, Window, div, prelude::*, px,
};
use routedock_core::{i18n::tr, lock::MIN_PASSWORD, setfile::Content};
use serde_json::{Value, json};

use crate::{
    panel::link::Sender,
    theme::{Theme, typescale},
    ui::{Icon, ListItem, StyledExt, TextField, dialog::Dialog, list, motion, text_field::TextChanged},
};

#[derive(Clone, Debug, PartialEq)]
enum Stage {
    /// saving one: a password, twice (`sealed`: it needs one); the folder the file dialog starts in and the file's
    /// name; what the core is to save, and whether there are passwords in it
    New { kind: Content, what: Value, dir: PathBuf, name: String, sealed: bool, secrets: bool, holds: Holds },
    /// opening one: its password (`asked`: sent, not answered yet)
    Locked { path: String, made: String, asked: bool },
    /// what is in it (`there`: there is this prefab already)
    Ready { kind: Content, path: String, made: String, holds: Holds, cautions: Vec<String>, there: bool },
}

/// What a file holds: its name, how many blocks, the servers' addresses.
#[derive(Clone, Debug, PartialEq)]
struct Holds {
    title: String,
    blocks: String,
    servers: String,
    /// a whole backup's: how many profiles, snippets and prefabs ("": it says nothing of them)
    kept: String,
}

impl Holds {
    fn read(v: &Value) -> Self {
        let n = |k: &str| v[k].as_u64().unwrap_or(0).to_string();
        let blocks = [(tr("Cards"), "cards"), (tr("Exits"), "exits"), (tr("Other blocks"), "others")]
            .map(|(label, k)| format!("{label} {}", n(k)))
            .join("  ·  ");
        let kept = [(tr("Profiles"), "profiles"), (tr("Snippets"), "snippets"), (tr("Prefabs"), "prefabs")]
            .into_iter()
            .filter(|(_, k)| v[*k].is_u64())
            .map(|(label, k)| format!("{label} {}", n(k)))
            .collect::<Vec<_>>()
            .join("  ·  ");
        let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
        Self { title: s("title"), blocks, servers: s("servers"), kept }
    }

    fn row(&self) -> ListItem {
        // (short, so that what to know before replacing is seen without scrolling)
        let row = ListItem::new("file-holds", self.blocks.clone()).wrap();
        let servers = Some(&self.servers).filter(|s| !s.is_empty()).map(|s| format!("{}: {s}", tr("Servers")));
        let more: Vec<String> = Some(self.kept.clone()).filter(|k| !k.is_empty()).into_iter().chain(servers).collect();
        if more.is_empty() { row } else { row.supporting(more.join("\n")) }
    }
}

/// What the buttons of an opened file do (`file_apply`'s "how", the label), the main one last.
fn uses(kind: Content, there: bool) -> Vec<(&'static str, String)> {
    match kind {
        Content::Settings => vec![("add", tr("Add")), ("replace", tr("Replace"))],
        Content::Snippet => vec![("add", tr("Keep as a snippet")), ("insert", tr("Put on the board"))],
        Content::Prefab if there => vec![("add", tr("Add as new")), ("replace", tr("Replace"))],
        Content::Profile | Content::Prefab => vec![("add", tr("Add"))],
    }
}

/// Asks for a file, which the core then looks at (and the dialog comes).
pub fn pick(send: impl FnOnce(Value) + 'static, cx: &mut App) {
    let asked = cx.prompt_for_paths(gpui::PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: Some(tr("Open").into()),
    });
    cx.spawn(async move |_| {
        let path = asked.await.ok().and_then(Result::ok).flatten().and_then(|p| p.into_iter().next());
        if let Some(path) = path {
            send(json!({"cmd": "file_look", "path": path.to_string_lossy()}));
        }
    })
    .detach();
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
        let kind = Content::of_key(&s("kind")).unwrap_or(Content::Settings);
        match s("stage").as_str() {
            "new" => {
                let dir = Some(s("dir")).filter(|d| !d.is_empty()).map(PathBuf::from);
                let new = Stage::New {
                    kind,
                    what: v["what"].clone(),
                    dir: dir.or_else(std::env::home_dir).unwrap_or_default(),
                    name: s("name"),
                    sealed: v["sealed"] == json!(true),
                    secrets: v["secrets"] == json!(true),
                    holds: Holds::read(v),
                };
                self.start(new, cx);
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
                let list = |k: &str| v[k].as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from);
                self.fields = None;
                self.stage = Some(Stage::Ready {
                    kind,
                    path: s("path"),
                    made: made_by(&v["meta"]),
                    holds: Holds::read(v),
                    cautions: list("cautions").collect(),
                    there: v["there"] == json!(true),
                });
                self.shown = true;
            }
            _ => {}
        }
        cx.notify();
    }

    fn start(&mut self, stage: Stage, cx: &mut Context<Self>) {
        let label = match stage {
            Stage::New { sealed: true, .. } => "Password (at least 8 characters)",
            Stage::New { .. } => "Password (at least 8 characters, or none)",
            _ => "Password",
        };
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
            Some(Stage::New { sealed, .. }) => {
                one == two && (one.chars().count() >= MIN_PASSWORD || (one.is_empty() && !sealed))
            }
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
            Some(Stage::New { kind, what, dir, name, holds, .. }) => {
                let path = cx.prompt_for_new_path(&dir, Some(&name));
                cx.spawn_in(window, async move |this, cx| {
                    let Some(path) = path.await.ok().and_then(Result::ok).flatten() else { return };
                    let _ = this.update_in(cx, |this, window, cx| {
                        this.send(json!({"cmd": "file_save", "kind": kind.key(), "what": what, "title": holds.title,
                            "path": path.to_string_lossy(), "password": password}));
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
            Some(Stage::Ready { kind, there, .. }) => {
                if let Some((how, _)) = uses(kind, there).pop() {
                    self.apply(how, window, cx);
                }
            }
            None => {}
        }
    }

    pub fn apply(&mut self, how: &str, window: &mut Window, cx: &mut Context<Self>) {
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
        let heading = |text: String| div().type_style(typescale::TITLE_MEDIUM).text_color(c.on_surface).child(text);
        let file = |path: &str| {
            let name = std::path::Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned());
            heading(name.unwrap_or_default())
        };
        let content = div().w(px(440.)).max_w_full().flex().flex_col().gap(px(16.));
        let fields = self.fields.as_ref().map(|(f, _)| f.clone());
        let (title, page, content) = match &stage {
            Stage::New { kind, sealed, secrets, holds, .. } => (
                if *kind == Content::Settings { tr("Back up the settings") } else { tr("Save to a file") },
                0,
                content
                    .when(*kind != Content::Settings, |d| d.child(heading(holds.title.clone())))
                    .child(list(c.surface_container_highest, [holds.row()]))
                    .child(if *sealed {
                        tr(
                            "The file is encrypted with this password, passwords and keys in it too. Without the password nobody can open it, and it cannot be recovered.",
                        )
                    } else {
                        tr(
                            "Without a password anyone who gets the file can open it and see the server addresses in it. With one it is encrypted, and it cannot be opened without the password.",
                        )
                    })
                    .when(*secrets, |d| {
                        d.child(tr("The passwords and keys of its blocks go into the file only with a password."))
                    })
                    .children(fields.into_iter().flatten()),
            ),
            Stage::Locked { path, made, .. } => (
                tr("Open a file"),
                1,
                content.child(file(path)).child(made.clone()).children(fields.map(|[one, _]| one)),
            ),
            Stage::Ready { kind, path, made, holds, cautions, there } => {
                let trust = "Use only files from people you trust: your traffic goes where the file says.";
                let (title, know, says) = match kind {
                    Content::Settings => (
                        tr("Use these settings?"),
                        tr("If you replace yours, know that:"),
                        tr(
                            "Replace: every block, card and setting becomes the file's; Undo brings the blocks back. Add: its blocks go under yours, not started, and your settings stay. Use only files from people you trust: your traffic goes where the file says.",
                        ),
                    ),
                    Content::Profile => (
                        tr("Add this profile?"),
                        tr("When you switch to it, know that:"),
                        format!("{} {}", tr("It is added to your profiles. The board stays as it is until you switch to it."), tr(trust)),
                    ),
                    Content::Snippet => (
                        tr("Use this snippet?"),
                        tr("Before you use it, know that:"),
                        format!("{} {}", tr("Its blocks go under yours, not started, or into your snippets."), tr(trust)),
                    ),
                    Content::Prefab => (
                        tr("Add this prefab?"),
                        tr("Before you use it, know that:"),
                        if *there {
                            format!("{} {}", tr("You have this prefab. Replace: yours becomes the file's, and its copies change with it. Add as new: yours stays, and this one comes beside it."), tr(trust))
                        } else {
                            format!("{} {}", tr("It is added to your prefabs. Put it on the board from the canvas menu."), tr(trust))
                        },
                    ),
                };
                let notes = cautions.iter().enumerate().map(|(i, text)| {
                    ListItem::new(format!("file-caution-{i}"), text.clone())
                        .leading_element(Icon::new("warning").size(px(24.)).color(c.error))
                        .wrap()
                });
                let notes: Vec<_> = notes.collect();
                let named = if *kind == Content::Settings { file(path) } else { heading(holds.title.clone()) };
                (
                    title,
                    2,
                    content
                        .child(named)
                        .when(!made.is_empty(), |d| d.child(made.clone()))
                        .child(list(c.surface_container_highest, [holds.row()]))
                        .when(!notes.is_empty(), |d| {
                            d.child(know).child(list(c.surface_container_highest, notes))
                        })
                        .child(says)
                        .when(!holds.kept.is_empty(), |d| {
                            d.child(tr(
                                "Its profiles, snippets and prefabs come along. Replace: they take the place of yours of the same name. Add: yours stay as they are, and what differs comes beside them. Neither removes any of your others.",
                            ))
                        }),
                )
            }
        };
        let dialog = Dialog::new("file", title)
            .page(page)
            .child(content)
            .shown(self.shown)
            .ready(self.ready(cx))
            .action(tr("Cancel"), cx.listener(|this, _, window, cx| this.cancel(window, cx)));
        let dialog = match stage {
            Stage::Ready { kind, there, .. } => uses(kind, there).into_iter().fold(dialog, |d, (how, label)| {
                d.action(label, cx.listener(move |this, _, window, cx| this.apply(how, window, cx)))
            }),
            Stage::New { .. } => dialog.action(tr("Save"), cx.listener(|this, _, window, cx| this.next(window, cx))),
            Stage::Locked { .. } => dialog.action(tr("Open"), cx.listener(|this, _, window, cx| this.next(window, cx))),
        };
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
