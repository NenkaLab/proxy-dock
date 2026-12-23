//! What the settings do at once: folders chosen and opened, the settings backed up and restored, the saved logs
//! deleted (asked first), a backup now, a restart. The core does the work; here is what is asked and sent.

use std::path::{Path, PathBuf};

use gpui::{AnyElement, Context, FocusHandle, IntoElement, ParentElement, Styled, Task, Window, div, prelude::*, px};
use proxydock_core::i18n::tr;
use serde_json::{Value, json};

use super::SettingsPage;
use crate::{
    ui::{Button, ButtonStyle, IconButton, ListItem, dialog::Dialog, motion},
    work::settings::{Do, Row},
};

/// A question before something that replaces or deletes.
pub struct Ask {
    text: String,
    yes: String,
    /// what is sent on "yes"
    command: Value,
    closing: bool,
    /// where the keys were before it
    before: Option<FocusHandle>,
}

/// Where a file dialog starts: the folder in use, or the nearest one above it that is there.
fn start_in(dir: &str) -> PathBuf {
    Path::new(dir).ancestors().find(|p| p.is_dir()).map_or_else(|| std::env::home_dir().unwrap_or_default(), Into::into)
}

/// The one path a dialog gave, if any.
pub(super) fn one_path(options: gpui::PathPromptOptions, cx: &mut Context<SettingsPage>) -> Task<Option<PathBuf>> {
    let paths = cx.prompt_for_paths(options);
    cx.background_spawn(async move { paths.await.ok()?.ok()??.into_iter().next() })
}

impl SettingsPage {
    /// A row with a button for what it does.
    pub(super) fn action(&self, row: Row, what: Do, cx: &Context<Self>) -> ListItem {
        let button = Button::new(format!("do-{}", row.key), tr(what.button()))
            .style(ButtonStyle::Tonal)
            .icon(what.icon())
            .disabled(!row.enabled)
            .on_click(cx.listener(move |this, _, window, cx| this.run(what, window, cx)));
        let item = ListItem::new(format!("set-{}", row.key), row.label)
            .mark(self.find.mark(row.key))
            .wrap()
            .waiting(row.waiting)
            .trailing(button);
        if row.desc.is_empty() { item } else { item.supporting(row.desc) }
    }

    /// A folder: where it is, with buttons to open it, to choose another and to go back to the app's own.
    pub(super) fn folder(&self, row: Row, default: &str, cx: &Context<Self>) -> ListItem {
        let chosen = self.settings.value(row.key).as_str().unwrap_or("").trim().to_string();
        let dir = if chosen.is_empty() { default.to_string() } else { chosen.clone() };
        let (key, open, start) = (row.key, dir.clone(), dir.clone());
        // (the reader hears which folder it is for)
        let button = |what: &str, icon, label: &str| {
            IconButton::new(format!("folder-{what}-{key}"), icon, format!("{}: {}", tr(label), row.label))
        };
        let buttons = div()
            .flex()
            .flex_none()
            .when(!chosen.is_empty(), |d| {
                d.child(button("own", "undo", "Back to the default folder").on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.settings.set(key, json!(""));
                        this.edited(cx);
                    },
                )))
            })
            .child(button("open", "folder_open", "Open folder").on_click(cx.listener(move |_, _, _, cx| {
                let dir = PathBuf::from(&open);
                let made = cx.background_spawn({
                    let dir = dir.clone();
                    async move { std::fs::create_dir_all(&dir) }
                });
                cx.spawn(async move |this, cx| {
                    let made = made.await;
                    let _ = this.update(cx, |_, cx| match made {
                        Ok(()) => cx.open_with_system(&dir),
                        Err(e) => cx.emit(super::Tell(json!({
                            "ev": "error", "message": format!("{}: {e}", tr("Cannot open the folder"))
                        }))),
                    });
                })
                .detach();
            })))
            .child(button("change", "edit", "Change").on_click(cx.listener(move |_, _, _, cx| {
                let path = one_path(
                    gpui::PathPromptOptions {
                        files: false,
                        directories: true,
                        multiple: false,
                        prompt: Some(tr("Choose a folder").into()),
                    },
                    cx,
                );
                let now = start.clone();
                cx.spawn(async move |this, cx| {
                    let Some(path) = path.await.map(|p| p.to_string_lossy().into_owned()) else { return };
                    let _ = this.update(cx, |this, cx| {
                        if path != now {
                            this.settings.set(key, json!(path));
                            this.edited(cx);
                        }
                    });
                })
                .detach();
            })));
        ListItem::new(format!("set-{key}"), row.label.clone())
            .mark(self.find.mark(key))
            .wrap()
            .supporting(dir)
            .trailing(buttons)
    }

    fn run(&mut self, what: Do, window: &mut Window, cx: &mut Context<Self>) {
        match what {
            Do::LogsNow => self.send(json!({"cmd": "backup_now", "what": "logs"})),
            Do::SettingsNow => self.send(json!({"cmd": "backup_now", "what": "settings"})),
            Do::CheckUpdate => self.send(json!({"cmd": "update_check"})),
            Do::ShowUpdate => self.show_update(cx),
            Do::GetCert => self.send(json!({"cmd": "web_ui_acme_issue"})),
            Do::ReadCert => self.send(json!({"cmd": "web_ui_cert_read", "path": self.settings.cert_to_read()})),
            Do::SignOutAll => self.ask(
                tr("Sign out every browser from the dashboard?"),
                tr("Sign out every device"),
                json!({"cmd": "web_ui_sign_out_all"}),
                window.focused(cx),
                cx,
            ),
            Do::Restart => self.send(json!({"cmd": "restart", "app": true})),
            Do::DeleteLogs => self.ask(
                tr("Delete all saved log files? This cannot be undone."),
                tr("Delete"),
                json!({"cmd": "log_files_delete"}),
                window.focused(cx),
                cx,
            ),
            Do::Backup => {
                let day: String = proxydock_core::log::now_text().chars().take(10).collect();
                let name = format!("ProxyDock-backup-{day}.json");
                let path = cx.prompt_for_new_path(&start_in(&self.settings.backup_dir()), Some(&name));
                cx.spawn(async move |this, cx| {
                    let Some(path) = path.await.ok().and_then(Result::ok).flatten() else { return };
                    let _ = this.update(cx, |this, _| {
                        this.send(json!({"cmd": "backup", "path": path.to_string_lossy()}));
                    });
                })
                .detach();
            }
            Do::Restore => {
                let before = window.focused(cx);
                let path = one_path(
                    gpui::PathPromptOptions {
                        files: true,
                        directories: false,
                        multiple: false,
                        prompt: Some(tr("Restore from a backup").into()),
                    },
                    cx,
                );
                cx.spawn(async move |this, cx| {
                    let Some(path) = path.await else { return };
                    let file = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    let text = tr("Replace every block, card and setting with the backup \"{file}\"?")
                        .replace("{file}", &file);
                    let command = json!({"cmd": "restore", "path": path.to_string_lossy()});
                    let _ = this.update(cx, |this, cx| this.ask(text, tr("Restore"), command, before, cx));
                })
                .detach();
            }
        }
    }

    pub(super) fn ask(
        &mut self,
        text: String,
        yes: String,
        command: Value,
        before: Option<FocusHandle>,
        cx: &mut Context<Self>,
    ) {
        self.question = Some(Ask { text, yes, command, closing: false, before });
        cx.notify();
    }

    /// The question is answered (or, locked, put away): `yes` sends what it was about.
    pub fn answer(&mut self, yes: bool, window: Option<&mut Window>, cx: &mut Context<Self>) {
        let Some(q) = self.question.as_mut().filter(|q| !q.closing) else { return };
        q.closing = true;
        let command = q.command.clone();
        if let (Some(before), Some(window)) = (q.before.take(), window) {
            window.focus(&before, cx);
        }
        if yes {
            self.send(command);
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(motion::EXIT).await;
            let _ = this.update(cx, |this, cx| {
                this.question = this.question.take().filter(|q| !q.closing);
                cx.notify();
            });
        })
        .detach();
    }

    /// The open question, drawn by the window over everything.
    pub fn dialog(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let q = self.question.as_ref()?;
        let page = cx.entity().downgrade();
        let press = move |yes: bool| {
            let page = page.clone();
            move |_: &gpui::ClickEvent, window: &mut Window, cx: &mut gpui::App| {
                let _ = page.update(cx, |p, cx| p.answer(yes, Some(window), cx));
            }
        };
        let dialog = Dialog::new("settings-ask", q.yes.clone())
            .shown(!q.closing)
            .child(div().max_w(px(420.)).child(q.text.clone()))
            .action(tr("Cancel"), press(false))
            .action(q.yes.clone(), press(true))
            .on_dismiss(press(false));
        Some(
            div()
                .absolute()
                .inset_0()
                .on_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, window, cx| {
                    if e.keystroke.key == "escape" {
                        cx.stop_propagation();
                        this.answer(false, Some(window), cx);
                    }
                }))
                .child(dialog)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dialog_starts_in_a_folder_that_is_there() {
        let here = std::env::temp_dir();
        let deep = here.join("proxydock-none").join("backups");
        assert_eq!(start_in(&deep.to_string_lossy()), here.ancestors().next().unwrap());
        assert!(start_in("").is_dir());
    }
}
