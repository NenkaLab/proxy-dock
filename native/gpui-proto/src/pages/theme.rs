//! Theme: the seed (system accent = Material You, or a fixed colour), light/dark, scheme variant and contrast,
//! with the resulting colour roles. Changes apply to the whole window at once.

use gpui::{Context, Hsla, IntoElement, ParentElement, Render, Rgba, Styled, Window, div, px};

use proxydock_core::i18n::tr;

use super::{page_title, section};
use crate::{
    layout::{card_width, columns},
    theme::{BRAND_SEED, Mode, SchemeVariant, Seed, Theme, shape, space, system, typescale},
    ui::{ButtonGroup, FilterChip, StyledExt, chips},
};

const SEEDS: [(&str, u32); 5] =
    [("ProxyDock", BRAND_SEED), ("Red", 0xb3261e), ("Green", 0x386a20), ("Purple", 0x6750a4), ("Orange", 0xe8710a)];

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
        let accent = system::system_accent();

        let mut seeds = vec![
            FilterChip::new(
                "seed-sys",
                if accent.is_some() {
                    tr("System accent colour")
                } else {
                    format!("{} ({})", tr("System accent colour"), tr("None"))
                },
                s.seed == Seed::System,
            )
            .swatch(swatch(accent.unwrap_or(BRAND_SEED)))
            .on_click(|_, _, cx| Theme::update(cx, |t| t.seed = Seed::System)),
        ];
        for (i, (name, hex)) in SEEDS.into_iter().enumerate() {
            seeds.push(
                FilterChip::new(format!("seed-{i}"), tr(name), s.seed == Seed::Fixed(hex))
                    .swatch(swatch(hex))
                    .on_click(move |_, _, cx| Theme::update(cx, |t| t.seed = Seed::Fixed(hex))),
            );
        }

        let mode = ButtonGroup::new(
            "mode",
            tr("Brightness"),
            match s.mode {
                Mode::System => 0,
                Mode::Light => 1,
                Mode::Dark => 2,
            },
        )
        .item(tr("System"), Some("devices"))
        .item(tr("Light"), Some("opacity"))
        .item(tr("Dark"), Some("bolt"))
        .icon_only(narrow)
        .on_select(|i: &usize, _, cx| Theme::update(cx, |t| t.mode = [Mode::System, Mode::Light, Mode::Dark][*i]));

        let mut variant = ButtonGroup::new(
            "variant",
            tr("Colour scheme"),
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
        let contrast = ButtonGroup::new("contrast", tr("Contrast"), contrast_idx)
            .item(tr("Standard"), None)
            .item(tr("Medium"), None)
            .item(tr("High"), None)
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
            .child(page_title(tr("Theme"), cx))
            .child(section(tr("Theme colour"), cx).child(chips(seeds)))
            .child(section(tr("Brightness"), cx).child(div().max_w(px(420.)).child(mode)))
            .child(section(tr("Colour scheme"), cx).child(div().max_w(px(560.)).child(variant)))
            .child(section(tr("Contrast"), cx).child(div().max_w(px(360.)).child(contrast)))
            .child(section(tr("Colour roles"), cx).child(div().flex().flex_wrap().gap(px(12.)).children(
                roles.into_iter().map(|(name, bg, fg)| {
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
                }),
            )))
    }
}
