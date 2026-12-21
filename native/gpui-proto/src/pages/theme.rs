//! Theme: the seed (system accent = Material You, or a fixed colour), light/dark, scheme variant and contrast,
//! with the resulting colour roles. Changes apply to the whole window at once.

use gpui::{Context, Hsla, IntoElement, ParentElement, Render, Rgba, Styled, Window, div, px};

use super::{page_title, section};
use crate::{
    layout::{card_width, columns},
    theme::{BRAND_SEED, Mode, SchemeVariant, Seed, Theme, accent, shape, space, typescale},
    ui::{ButtonGroup, FilterChip, StyledExt},
};

const SEEDS: [(&str, u32); 5] =
    [("ProxyDock 파랑", BRAND_SEED), ("빨강", 0xb3261e), ("초록", 0x386a20), ("보라", 0x6750a4), ("주황", 0xe8710a)];

pub struct ThemePage;

fn swatch(hex: u32) -> Hsla {
    Rgba {
        r: ((hex >> 16) & 0xff) as f32 / 255.,
        g: ((hex >> 8) & 0xff) as f32 / 255.,
        b: (hex & 0xff) as f32 / 255.,
        a: 1.,
    }
    .into()
}

impl Render for ThemePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let s = theme.settings;
        let c = theme.colors;
        let narrow = super::content_width(window) < 560.0;
        let accent = accent::system_accent();

        let mut seeds = div().flex().flex_wrap().gap(px(8.)).child(
            FilterChip::new(
                "seed-sys",
                if accent.is_some() { "시스템 강조색" } else { "시스템 (없음)" },
                s.seed == Seed::System,
            )
            .swatch(swatch(accent.unwrap_or(BRAND_SEED)))
            .on_click(|_, _, cx| Theme::update(cx, |t| t.seed = Seed::System)),
        );
        for (i, (name, hex)) in SEEDS.into_iter().enumerate() {
            seeds = seeds.child(
                FilterChip::new(format!("seed-{i}"), name, s.seed == Seed::Fixed(hex))
                    .swatch(swatch(hex))
                    .on_click(move |_, _, cx| Theme::update(cx, |t| t.seed = Seed::Fixed(hex))),
            );
        }

        let mode = ButtonGroup::new(
            "mode",
            "밝기",
            match s.mode {
                Mode::System => 0,
                Mode::Light => 1,
                Mode::Dark => 2,
            },
        )
        .item("시스템", Some("devices"))
        .item("밝게", Some("opacity"))
        .item("어둡게", Some("bolt"))
        .icon_only(narrow)
        .on_select(|i: &usize, _, cx| Theme::update(cx, |t| t.mode = [Mode::System, Mode::Light, Mode::Dark][*i]));

        let mut variant = ButtonGroup::new(
            "variant",
            "색 구성",
            SchemeVariant::ALL.iter().position(|v| *v == s.variant).unwrap_or(0),
        )
        .on_select(|i: &usize, _, cx| Theme::update(cx, |t| t.variant = SchemeVariant::ALL[*i]));
        for v in SchemeVariant::ALL {
            variant = variant.item(v.label(), None);
        }

        let contrast_idx = if s.contrast >= 0.75 {
            2
        } else if s.contrast >= 0.25 {
            1
        } else {
            0
        };
        let contrast = ButtonGroup::new("contrast", "대비", contrast_idx)
            .item("표준", None)
            .item("중간", None)
            .item("높게", None)
            .on_select(|i: &usize, _, cx| Theme::update(cx, |t| t.contrast = [0.0, 0.5, 1.0][*i]));

        let roles: [(&str, Hsla, Hsla); 10] = [
            ("Primary", c.primary, c.on_primary),
            ("Primary container", c.primary_container, c.on_primary_container),
            ("Secondary", c.secondary, c.on_secondary),
            ("Secondary container", c.secondary_container, c.on_secondary_container),
            ("Tertiary", c.tertiary, c.on_tertiary),
            ("Tertiary container", c.tertiary_container, c.on_tertiary_container),
            ("Error", c.error, c.on_error),
            ("Surface", c.surface, c.on_surface),
            ("Surface container high", c.surface_container_high, c.on_surface),
            ("Inverse surface", c.inverse_surface, c.inverse_on_surface),
        ];
        let width = super::content_width(window);
        let cols = columns(width, 180.0, 12.0, 5);
        let w = card_width(width, cols, 12.0);

        div()
            .flex()
            .flex_col()
            .gap(space::XL)
            .child(page_title("테마", cx))
            .child(section("씨앗 색 (Material You)", cx).child(seeds))
            .child(section("밝기", cx).child(div().max_w(px(420.)).child(mode)))
            .child(section("색 구성 (scheme variant)", cx).child(div().max_w(px(560.)).child(variant)))
            .child(section("대비", cx).child(div().max_w(px(360.)).child(contrast)))
            .child(section("색 역할", cx).child(div().flex().flex_wrap().gap(px(12.)).children(roles.into_iter().map(
                |(name, bg, fg)| {
                    div()
                        .w(px(w))
                        .h(px(72.))
                        .p(px(12.))
                        .rounded(shape::MEDIUM)
                        .bg(bg)
                        .border_1()
                        .border_color(c.outline_variant)
                        .text_color(fg)
                        .type_style(typescale::LABEL_LARGE)
                        .child(name)
                },
            ))))
    }
}
