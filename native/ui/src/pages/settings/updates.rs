//! The update's dialogs: what is new, its download, installing it, one that failed. Drawn by the window.

use gpui::{AnyElement, Context, IntoElement, ParentElement, Styled, Window, div, prelude::*, px};
use proxydock_core::i18n::tr;
use serde_json::{Value, json};

use super::SettingsPage;
use crate::{
    theme::typescale,
    ui::{LinearProgress, StyledExt, dialog::Dialog, motion},
    work::updates::{Stage, Updates},
};

impl SettingsPage {
    /// "update" (also in the core's "hello"), "update_dialog", "update_progress", "update_ready".
    pub fn update_event(&mut self, v: &Value, cx: &mut Context<Self>) {
        let before = self.settings.updates.stage.clone();
        if v["update"].is_object() {
            self.settings.updates.read(&v["update"]);
        }
        self.settings.updates.event(v);
        self.staged(before, cx);
    }

    fn stage(&mut self, stage: Option<Stage>, cx: &mut Context<Self>) {
        let before = std::mem::replace(&mut self.settings.updates.stage, stage);
        self.staged(before, cx);
    }

    /// The open question changed from `before`: the last one is drawn going away.
    fn staged(&mut self, before: Option<Stage>, cx: &mut Context<Self>) {
        cx.notify();
        if self.settings.updates.stage.is_some() {
            self.update_leaving = None;
        } else if before.is_some() {
            self.update_leaving = before;
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(motion::EXIT).await;
                let _ = this.update(cx, |this, cx| {
                    this.update_leaving = None;
                    cx.notify();
                });
            })
            .detach();
        }
    }

    /// The version to get, as the title bar's button names it (none: nothing newer, as far as the core knows).
    pub fn update_waiting(&self) -> Option<String> {
        self.settings.updates.has_release().then(|| self.settings.updates.title())
    }

    pub fn show_update(&mut self, cx: &mut Context<Self>) {
        self.stage(Some(Stage::Release), cx);
    }

    fn get_update(&mut self, cx: &mut Context<Self>) {
        match self.settings.updates.get().0 {
            Some(page) => {
                cx.open_url(&page);
                self.stage(None, cx);
            }
            None => {
                self.stage(Some(Stage::Getting(0.0, 0.0)), cx);
                self.send(json!({"cmd": "update_download"}));
            }
        }
    }

    /// Put away: the core is told where it waits for that.
    fn leave_update(&mut self, cx: &mut Context<Self>) {
        match self.settings.updates.stage {
            // (its answer, "update_ready" without a file, closes it)
            Some(Stage::Getting(..)) => self.send(json!({"cmd": "update_cancel"})),
            Some(Stage::Failed(..)) => {
                self.send(json!({"cmd": "update_failure_seen"}));
                self.stage(None, cx);
            }
            _ => self.stage(None, cx),
        }
    }

    pub fn update_dialog(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let updates = &self.settings.updates;
        let shown = updates.stage.is_some();
        let stage = updates.stage.clone().or(self.update_leaving.clone())?;
        let page = cx.entity().downgrade();
        let press = move |f: fn(&mut Self, &mut Context<Self>)| {
            let page = page.clone();
            move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut gpui::App| {
                let _ = page.update(cx, f);
            }
        };
        let leave = || press(|p, cx| p.leave_update(cx));
        let dialog = match &stage {
            Stage::Release => {
                let notes = updates.notes().into_iter().map(|(heading, line)| {
                    div().when(heading, |d| d.pt(px(8.)).type_style(typescale::TITLE_SMALL)).child(line)
                });
                Dialog::new("update-release", updates.title())
                    .child(updates.installed())
                    .child(div().flex().flex_col().gap(px(4.)).children(notes))
                    .action(tr("Later"), leave())
                    .action(updates.get().1, press(|p, cx| p.get_update(cx)))
                    .on_dismiss(leave())
            }
            Stage::Getting(done, total) => {
                let (part, text) = Updates::progress(*done, *total);
                Dialog::new("update-getting", tr("Downloading the update"))
                    .child(updates.file())
                    .child(
                        div()
                            .w(px(360.))
                            .max_w_full()
                            .child(LinearProgress::new("update-progress", tr("Downloading the update"), part).wavy()),
                    )
                    .child(div().figures().child(text))
                    // (a click beside it does not stop it)
                    .action(tr("Cancel"), leave())
            }
            Stage::Ready(path) => Dialog::new("update-ready", tr("Install"))
                .child(div().max_w(px(420.)).child(Updates::install_text(path)))
                .action(tr("Later"), leave())
                .action(
                    tr("Install"),
                    press(|p, cx| {
                        if let Some(Stage::Ready(path)) = p.settings.updates.stage.clone() {
                            p.send(json!({"cmd": "update_install", "path": path}));
                        }
                        p.stage(None, cx);
                    }),
                )
                .on_dismiss(leave()),
            Stage::Failed(text, way) => {
                let mut d = Dialog::new("update-failed", tr("Update failed"))
                    .child(div().max_w(px(420.)).child(text.clone()))
                    .action(tr("Close"), leave())
                    .on_dismiss(leave());
                if let Some(way) = way {
                    d = d.action(
                        way.clone(),
                        press(|p, cx| {
                            // (the installer is got as the update was, once its release is known)
                            let gets = p.settings.updates.has_release();
                            p.settings.updates.awaited = !gets;
                            p.send(json!({"cmd": "update_fallback"}));
                            p.stage(gets.then_some(Stage::Getting(0.0, 0.0)), cx);
                        }),
                    );
                }
                d
            }
        };
        Some(
            div()
                .absolute()
                .inset_0()
                .on_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, _, cx| {
                    if e.keystroke.key == "escape" {
                        cx.stop_propagation();
                        this.leave_update(cx);
                    }
                }))
                .child(dialog.shown(shown))
                .into_any_element(),
        )
    }
}
