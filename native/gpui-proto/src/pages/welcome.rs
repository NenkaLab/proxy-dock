//! The first-run guide: ways to start, shown while the board is empty and nothing was chosen here yet (the core's
//! hello says so).

use gpui::{AnyElement, Context, EventEmitter, IntoElement, KeyDownEvent, ParentElement, Styled, div, prelude::*, px};
use proxydock_core::i18n::tr;

use crate::{
    theme::Theme,
    ui::{Icon, ListItem, dialog::Dialog, list_item::list, motion},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Start {
    /// a SOCKS5 proxy that goes straight out
    Local,
    /// the share link on the clipboard
    Link,
    Subscription,
    /// the empty canvas
    Look,
    /// put away without a choice
    Skip,
}

/// (what it does, icon, name, what it is)
const WAYS: [(Start, &str, &str, &str); 4] = [
    (
        Start::Local,
        "login",
        "Make a proxy for this PC",
        "A SOCKS5 proxy on 127.0.0.1:1080 that goes straight out: set it in a browser or app",
    ),
    (
        Start::Link,
        "content_copy",
        "Use a server from a share link",
        "Copy a vless://, vmess://, trojan://, ss://, hysteria2://... link first, then choose this",
    ),
    (
        Start::Subscription,
        "sync",
        "Add a subscription",
        "A subscription address from your provider: its servers become a group to pick from",
    ),
    (
        Start::Look,
        "account_tree",
        "Look around the canvas myself",
        "Right-click the empty canvas to add blocks; Help in Settings explains each one",
    ),
];

/// Emits the way chosen.
#[derive(Default)]
pub struct Welcome {
    /// shown, or on its way out
    open: Option<bool>,
}

impl EventEmitter<Start> for Welcome {}

impl Welcome {
    /// The core's hello: whether the guide is due.
    pub fn due(&mut self, due: bool, cx: &mut Context<Self>) {
        if due != (self.open == Some(true)) {
            self.open = due.then_some(true);
            cx.notify();
        }
    }

    fn choose(&mut self, start: Start, cx: &mut Context<Self>) {
        if self.open != Some(true) {
            return;
        }
        self.open = Some(false);
        cx.emit(start);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(motion::EXIT).await;
            let _ = this.update(cx, |this, cx| {
                if this.open == Some(false) {
                    this.open = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub fn dialog(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let shown = self.open?;
        let c = *Theme::colors(cx);
        let ways = WAYS.map(|(start, icon, name, what)| {
            ListItem::new(format!("welcome-{start:?}"), tr(name))
                .supporting(tr(what))
                .leading_element(Icon::new(icon).size(px(24.)).color(c.primary))
                .wrap()
                .on_click(cx.listener(move |this, _, _, cx| this.choose(start, cx)))
        });
        let dialog = Dialog::new("welcome", tr("Welcome to ProxyDock"))
            .child(tr("ProxyDock runs proxies on this PC: a card takes connections in, blocks on the canvas decide where they go. How would you like to start?"))
            // (on the dialog's own colour the rows need a step more)
            .child(div().pt(px(4.)).child(list(c.surface_container_highest, ways)))
            .action(tr("Skip"), cx.listener(|this, _, _, cx| this.choose(Start::Skip, cx)))
            .shown(shown);
        Some(
            div()
                .absolute()
                .inset_0()
                .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                    if e.keystroke.key == "escape" {
                        cx.stop_propagation();
                        this.choose(Start::Skip, cx);
                    }
                }))
                .child(dialog)
                .into_any_element(),
        )
    }
}
