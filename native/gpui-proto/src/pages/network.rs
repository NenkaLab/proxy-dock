//! Network test: the connection test and the speed test, a tab each.

use gpui::{AppContext, Context, Entity, IntoElement, ParentElement, Render, Styled, Window, div, px};
use proxydock_core::i18n::tr;

use super::{conn::ConnPage, page_title, speed::SpeedPage};
use crate::ui::{Tabs, motion};

pub struct NetworkPage {
    pub conn: Entity<ConnPage>,
    pub speed: Entity<SpeedPage>,
    tab: usize,
}

impl NetworkPage {
    pub fn new(speed: Entity<SpeedPage>, cx: &mut Context<Self>) -> Self {
        Self { conn: cx.new(ConnPage::new), speed, tab: 0 }
    }

    /// (a run started from a block's menu)
    pub fn show_speed(&mut self, cx: &mut Context<Self>) {
        self.tab = 1;
        cx.notify();
    }
}

impl Render for NetworkPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tabs = Tabs::new("network-tabs", tr("Network test"), self.tab)
            .item(tr("Connection test"))
            .item(tr("Speed test"))
            .on_select(cx.listener(|this, i: &usize, _, cx| {
                this.tab = *i;
                cx.notify();
            }));
        let page = div().w_full();
        let page = if self.tab == 0 { page.child(self.conn.clone()) } else { page.child(self.speed.clone()) };
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(page_title(tr("Network test"), cx))
            .child(tabs)
            .child(motion::appear(page, ("network-tab", self.tab), true, motion::From::Below(16.)))
    }
}
