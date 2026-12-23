//! The rows only Remote access has: an address with its buttons, a password's box, a file's box, the key file.

use std::path::PathBuf;

use gpui::{AnyElement, Context, IntoElement, ParentElement, SharedString, Styled, div, prelude::*, px};
use proxydock_core::i18n::tr;
use serde_json::{Value, json};

use super::{SettingsPage, Tell, actions::one_path};
use crate::{
    ui::{Button, ButtonStyle, FilterChip, IconButton, ListItem, field},
    work::settings::{Row, remote::Address},
};

impl SettingsPage {
    /// "web_cert", "web_acme".
    pub fn remote_event(&mut self, v: &Value, cx: &mut Context<Self>) {
        self.settings.remote_event(v);
        cx.notify();
    }

    /// An address to copy, to show as a QR code, or to replace.
    pub(super) fn address(&self, row: Row, which: Address, cx: &Context<Self>) -> ListItem {
        let button = |what: &str, icon, label: &str| {
            IconButton::new(format!("{what}-{}", row.key), icon, format!("{}: {}", tr(label), which.title()))
        };
        let (copied, shown) = (row.desc.clone(), row.desc.clone());
        let buttons = div()
            .flex()
            .flex_none()
            .child(button("copy", "content_copy", "Copy").on_click(cx.listener(move |_, _, _, cx| {
                cx.emit(Tell(json!({"ev": "show_text", "text": copied})));
            })))
            .when(which == Address::Dashboard, |d| {
                d.child(button("qr", "smartphone", "QR code").on_click(cx.listener(move |_, _, _, cx| {
                    cx.emit(Tell(json!({"ev": "show_qr", "title": which.title(), "text": shown})));
                })))
            })
            .child(button("new", "sync", "New address").on_click(cx.listener(move |this, _, window, cx| {
                let (text, command) = which.renew();
                this.ask(text, tr("New address"), command, window.focused(cx), cx);
            })));
        ListItem::new(format!("set-{}", row.key), row.label.clone())
            .mark(self.find.mark(row.key))
            .wrap()
            .supporting(row.desc.clone())
            .trailing(buttons)
    }

    /// The key file: one is made (saved where the user says), or the one there is stops working.
    pub(super) fn key_file(&self, row: Row, set: bool, cx: &Context<Self>) -> ListItem {
        let make = Button::new("make-key", tr("Make key file")).style(ButtonStyle::Tonal).icon("key").on_click(
            cx.listener(|_, _, _, cx| {
                let start = std::env::home_dir().unwrap_or_default();
                let path = cx.prompt_for_new_path(&start, Some("proxydock-dashboard.key"));
                cx.spawn(async move |this, cx| {
                    let Some(path) = path.await.ok().and_then(Result::ok).flatten() else { return };
                    let _ = this.update(cx, |this, _| {
                        this.send(json!({"cmd": "web_ui_key_make", "path": path.to_string_lossy()}));
                    });
                })
                .detach();
            }),
        );
        let buttons = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .child(make)
            .when(set, |d| d.child(self.clear_button("key", &row.label, cx)));
        ListItem::new(format!("set-{}", row.key), row.label)
            .mark(self.find.mark(row.key))
            .wrap()
            .supporting(row.desc)
            .trailing(buttons)
    }

    /// Takes the password or the key file (`what`) away, once asked.
    fn clear_button(&self, what: &'static str, label: &str, cx: &Context<Self>) -> IconButton {
        let label = label.to_string();
        IconButton::new(format!("clear-{what}"), "delete", format!("{}: {label}", tr("Remove"))).on_click(cx.listener(
            move |this, _, window, cx| {
                let command = json!({"cmd": "web_ui_auth_clear", "what": what});
                this.ask(format!("{label}: {}?", tr("Remove")), tr("Remove"), command, window.focused(cx), cx);
            },
        ))
    }

    /// A box for something never shown again; with a button that takes away what is saved.
    pub(super) fn secret(&mut self, row: &Row, clear: Option<&'static str>, cx: &mut Context<Self>) -> AnyElement {
        let field = self.field(row, cx);
        let wrong = self.settings.value(row.key).is_null() && self.settings.edited(row.key);
        let help = if wrong { tr("The dashboard password needs at least 8 characters") } else { row.desc.clone() };
        field.update(cx, |f, _| {
            f.set_secret(true);
            f.set_label(row.label.clone());
            f.set_supporting(Some(SharedString::from(help)).filter(|h| !h.is_empty()), wrong);
        });
        beside(field, clear.map(|what| self.clear_button(what, &row.label, cx)))
    }

    /// A file's path, typed or chosen.
    pub(super) fn file(&mut self, row: &Row, cx: &mut Context<Self>) -> AnyElement {
        let field = self.field(row, cx);
        field.update(cx, |f, _| f.set_label(row.label.clone()));
        let key = row.key;
        let to = field.clone();
        let browse =
            IconButton::new(format!("browse-{key}"), "folder_open", format!("{}: {}", tr("Browse"), row.label))
                .on_click(cx.listener(move |_, _, _, cx| {
                    let options = gpui::PathPromptOptions {
                        files: true,
                        directories: false,
                        multiple: false,
                        prompt: Some(tr("Choose a file").into()),
                    };
                    let (path, to) = (one_path(options, cx), to.clone());
                    cx.spawn(async move |this, cx| {
                        let Some(path) = path.await.map(|p: PathBuf| p.to_string_lossy().into_owned()) else { return };
                        let _ = this.update(cx, |this, cx| {
                            to.update(cx, |f, cx| f.set_text(&path, cx));
                            this.settings.set(key, json!(path));
                            this.edited(cx);
                        });
                    })
                    .detach();
                }));
        beside(field, Some(browse))
    }

    /// A box with the usual values beside it to pick.
    pub(super) fn picks(&mut self, row: &Row, picks: &[(String, &'static str)], cx: &mut Context<Self>) -> AnyElement {
        let field = self.field(row, cx);
        field.update(cx, |f, _| {
            f.set_label(row.label.clone());
            f.set_supporting(Some(row.desc.clone().into()), false);
        });
        let (key, now) = (row.key, self.settings.text(row.key).unwrap_or_default());
        let chips = picks.iter().map(|(name, value)| {
            let (value, to) = (*value, field.clone());
            FilterChip::new(format!("set-{key}-{value}"), name.clone(), now.trim() == value).on_click(cx.listener(
                move |this, _, _, cx| {
                    to.update(cx, |f, cx| f.set_text(value, cx));
                    this.settings.set(key, json!(value));
                    this.edited(cx);
                },
            ))
        });
        let chips = div().flex().flex_wrap().gap(px(8.)).children(chips.collect::<Vec<_>>());
        div().flex().flex_col().gap(px(8.)).child(chips).child(field).into_any_element()
    }

    /// The core refused something: a save may be it (what was typed as a secret stays).
    pub fn save_refused(&mut self) {
        self.settings.saving(false);
    }
}

/// A box and the button at its end.
fn beside(field: impl IntoElement, button: Option<IconButton>) -> AnyElement {
    let button = button.map(|b| div().flex_none().h(field::HEIGHT).flex().items_center().child(b));
    div()
        .flex()
        .items_start()
        .gap(px(8.))
        .child(div().flex_1().min_w(px(0.)).child(field))
        .children(button)
        .into_any_element()
}
