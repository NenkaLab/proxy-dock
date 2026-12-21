//! Components: every control in its states, plus Korean IME text fields.

use gpui::{AppContext, Context, Entity, IntoElement, ParentElement, Render, Styled, Window, div, prelude::*, px};

use super::{page_title, section};
use crate::{
    theme::{Theme, space, typescale},
    ui::{
        Button, ButtonGroup, ButtonSize, ButtonStyle, Card, CardStyle, FilterChip, IconButton, ListItem, StyledExt,
        Switch, TextField, icon_button::IconButtonStyle,
    },
};

pub struct GalleryPage {
    name: Entity<TextField>,
    server: Entity<TextField>,
    wifi: bool,
    autostart: bool,
    favourite: bool,
    group: usize,
    chips: [bool; 4],
    clicks: u32,
}

impl GalleryPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            name: cx.new(|cx| TextField::new("프로필 이름", cx).supporting("한글 조합(IME)이 밑줄로 보이는지 확인")),
            server: cx.new(|cx| TextField::new("서버 주소", cx)),
            wifi: true,
            autostart: false,
            favourite: false,
            group: 0,
            chips: [true, false, true, false],
            clicks: 0,
        }
    }
}

impl Render for GalleryPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *Theme::colors(cx);
        let narrow = super::content_width(window) < 560.0;
        let row = || div().flex().flex_wrap().items_center().gap(px(8.));

        let styles = [
            (ButtonStyle::Filled, "Filled"),
            (ButtonStyle::Tonal, "Tonal"),
            (ButtonStyle::Elevated, "Elevated"),
            (ButtonStyle::Outlined, "Outlined"),
            (ButtonStyle::Text, "Text"),
        ];
        let sizes = [
            (ButtonSize::ExtraSmall, "XS"),
            (ButtonSize::Small, "S"),
            (ButtonSize::Medium, "M"),
            (ButtonSize::Large, "L"),
        ];

        div()
            .flex()
            .flex_col()
            .gap(space::XL)
            .child(page_title("구성 요소", cx))
            .child(
                section("버튼 (누르면 모서리가 스프링으로 바뀜)", cx)
                    .child(row().children(styles.into_iter().map(|(s, name)| {
                        Button::new(format!("b-{name}"), name).style(s).icon_only(narrow).icon("add").on_click(
                            cx.listener(|this, _, _, cx| {
                                this.clicks += 1;
                                cx.notify();
                            }),
                        )
                    })))
                    .child(row().children(sizes.into_iter().map(|(s, name)| {
                        Button::new(format!("bs-{name}"), format!("크기 {name}"))
                            .size(s)
                            .style(ButtonStyle::Tonal)
                            .icon("bolt")
                    })))
                    .child(
                        row()
                            .child(Button::new("b-square", "Square").square(true))
                            .child(Button::new("b-dis", "Disabled").disabled(true))
                            .child(
                                Button::new("b-toggle", if self.favourite { "고정됨" } else { "고정" })
                                    .icon("push_pin")
                                    .selected(self.favourite)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.favourite = !this.favourite;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .type_style(typescale::BODY_MEDIUM)
                                    .text_color(c.on_surface_variant)
                                    .child(format!("클릭 {}회", self.clicks)),
                            ),
                    ),
            )
            .child(
                section("아이콘 버튼", cx).child(
                    row()
                        .child(IconButton::new("ib-1", "edit", "편집"))
                        .child(IconButton::new("ib-2", "save", "저장").style(IconButtonStyle::Filled))
                        .child(IconButton::new("ib-3", "delete", "삭제").style(IconButtonStyle::Tonal))
                        .child(IconButton::new("ib-4", "more_vert", "더 보기").style(IconButtonStyle::Outlined))
                        .child(
                            IconButton::new("ib-5", "push_pin", "맨 위 고정")
                                .style(IconButtonStyle::Tonal)
                                .selected(self.favourite)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.favourite = !this.favourite;
                                    cx.notify();
                                })),
                        )
                        .child(
                            IconButton::new("ib-6", "settings", "설정")
                                .size(ButtonSize::Medium)
                                .style(IconButtonStyle::Filled),
                        ),
                ),
            )
            .child(
                section("연결된 버튼 그룹 · 필터 칩", cx)
                    .child(
                        div().max_w(px(480.)).child(
                            ButtonGroup::new("grp", "보기", self.group)
                                .item("일", Some("home"))
                                .item("주", Some("receipt_long"))
                                .item("월", Some("monitoring"))
                                .icon_only(narrow)
                                .on_select(cx.listener(|this, i: &usize, _, cx| {
                                    this.group = *i;
                                    cx.notify();
                                })),
                        ),
                    )
                    .child(row().children(["Hysteria2", "VLESS", "WireGuard", "SOCKS"].into_iter().enumerate().map(
                        |(i, n)| {
                            FilterChip::new(format!("chip-{i}"), n, self.chips[i]).on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.chips[i] = !this.chips[i];
                                    cx.notify();
                                },
                            ))
                        },
                    ))),
            )
            .child(
                section("입력 (한글 IME)", cx).child(
                    div()
                        .flex()
                        .when(narrow, |d| d.flex_col())
                        .gap(px(16.))
                        .child(div().flex_1().child(self.name.clone()))
                        .child(div().flex_1().child(self.server.clone())),
                ),
            )
            .child(
                section("목록 · 스위치", cx).child(
                    Card::new(CardStyle::Outlined)
                        .flex()
                        .flex_col()
                        .py(px(8.))
                        .child(
                            ListItem::new("li-wifi", "Wi‑Fi 바뀌면 다시 연결")
                                .supporting("네트워크가 바뀔 때 엔진을 다시 시작")
                                .leading("alt_route")
                                .trailing(Switch::new("sw-wifi", "Wi‑Fi 바뀌면 다시 연결", self.wifi).on_toggle(
                                    cx.listener(|this, on: &bool, _, cx| {
                                        this.wifi = *on;
                                        cx.notify();
                                    }),
                                )),
                        )
                        .child(ListItem::new("li-auto", "로그인할 때 시작").leading("play_arrow").trailing(
                            Switch::new("sw-auto", "로그인할 때 시작", self.autostart).on_toggle(cx.listener(
                                |this, on: &bool, _, cx| {
                                    this.autostart = *on;
                                    cx.notify();
                                },
                            )),
                        ))
                        .child(
                            ListItem::new("li-dis", "관리자 모드 (꺼짐)")
                                .leading("lock")
                                .trailing(Switch::new("sw-dis", "관리자 모드", false).disabled(true)),
                        ),
                ),
            )
    }
}
