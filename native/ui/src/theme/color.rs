//! Dynamic colour: the M3 colour roles of one seed colour (Material You), from Google's material-color-utilities
//! (the `material-colors` port) with the 2025 spec that M3 Expressive uses. Pure: no GPUI state, only values.

use gpui::{Hsla, Rgba};
use material_colors::{
    color::Rgb,
    dynamic_color::{DynamicScheme, Platform, SpecVersion, variant::Variant},
    hct::Hct,
};

/// How the scheme turns the seed into palettes (M3 "scheme variants").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SchemeVariant {
    /// The default Material You scheme: calm, the seed's hue stays recognisable.
    TonalSpot,
    /// More colourful containers.
    Vibrant,
    /// Playful: the hues move away from the seed.
    Expressive,
    /// Almost grey.
    Neutral,
}

impl SchemeVariant {
    pub const ALL: [SchemeVariant; 4] = [Self::TonalSpot, Self::Vibrant, Self::Expressive, Self::Neutral];

    pub fn label(self) -> &'static str {
        match self {
            Self::TonalSpot => "Tonal spot",
            Self::Vibrant => "Vibrant",
            Self::Expressive => "Expressive",
            Self::Neutral => "Neutral",
        }
    }

    fn to_mcu(self) -> Variant {
        match self {
            Self::TonalSpot => Variant::TonalSpot,
            Self::Vibrant => Variant::Vibrant,
            Self::Expressive => Variant::Expressive,
            Self::Neutral => Variant::Neutral,
        }
    }
}

/// The M3 colour roles the components use (names as in the spec).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColorRoles {
    pub primary: Hsla,
    pub on_primary: Hsla,
    pub primary_container: Hsla,
    pub on_primary_container: Hsla,
    pub secondary: Hsla,
    pub on_secondary: Hsla,
    pub secondary_container: Hsla,
    pub on_secondary_container: Hsla,
    pub tertiary: Hsla,
    pub on_tertiary: Hsla,
    pub tertiary_container: Hsla,
    pub on_tertiary_container: Hsla,
    pub error: Hsla,
    pub on_error: Hsla,
    pub error_container: Hsla,
    pub on_error_container: Hsla,
    pub surface: Hsla,
    pub surface_dim: Hsla,
    pub surface_bright: Hsla,
    pub surface_container_lowest: Hsla,
    pub surface_container_low: Hsla,
    pub surface_container: Hsla,
    pub surface_container_high: Hsla,
    pub surface_container_highest: Hsla,
    pub on_surface: Hsla,
    pub on_surface_variant: Hsla,
    pub outline: Hsla,
    pub outline_variant: Hsla,
    pub inverse_surface: Hsla,
    pub inverse_on_surface: Hsla,
    pub inverse_primary: Hsla,
    pub shadow: Hsla,
    pub scrim: Hsla,
}

fn hsla(c: Rgb) -> Hsla {
    Rgba { r: c.red as f32 / 255.0, g: c.green as f32 / 255.0, b: c.blue as f32 / 255.0, a: 1.0 }.into()
}

/// `0xRRGGBB` → the library's colour.
pub fn rgb(hex: u32) -> Rgb {
    Rgb::new((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

/// A user's own colour (a block's, a link's) placed in the theme as M3 custom colours are: its hue harmonized a
/// little toward the seed, then the tones of the colour roles.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Custom {
    /// links, marks and names on the surface
    pub accent: Hsla,
    /// content on the accent
    pub on_accent: Hsla,
    pub container: Hsla,
    pub on_container: Hsla,
}

/// `contrast` as in `roles`: standard, medium (from 0.25) or high (from 0.75).
pub fn custom(color: u32, seed: u32, dark: bool, contrast: f64) -> Custom {
    let h: Hct = material_colors::blend::harmonize(rgb(color), rgb(seed)).into();
    let p = material_colors::palette::TonalPalette::of(h.get_hue(), h.get_chroma());
    let level = if contrast >= 0.75 { 2 } else { usize::from(contrast >= 0.25) };
    let t = |light: [i32; 3], dark_tones: [i32; 3]| hsla(p.tone(if dark { dark_tones } else { light }[level]));
    Custom {
        accent: t([40, 30, 20], [80, 90, 95]),
        on_accent: t([100, 100, 100], [20, 10, 0]),
        container: t([90, 40, 30], [30, 60, 80]),
        on_container: t([30, 100, 100], [90, 0, 0]),
    }
}

/// The colours of a graph's own lines. They are the same in every theme, not taken from its seed: lines are told
/// apart by them, and two roles of one seed can be nearly the same colour. Checked against the surfaces of tinted
/// themes, for eyes that do not see red or green too.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Series {
    pub down: Hsla,
    pub up: Hsla,
    pub ping: Hsla,
    pub jitter: Hsla,
}

/// `contrast` as in `roles`: from 0.25 the lines stand out more.
pub fn series(dark: bool, contrast: f64) -> Series {
    let [down, up, ping, jitter] = match (dark, contrast >= 0.25) {
        (false, false) => [0x1a5fd0, 0xc2410c, 0x007a55, 0xa21caf],
        (false, true) => [0x0b3f9e, 0x9a2f00, 0x005c3f, 0x7d1088],
        (true, false) => [0x5b9bff, 0xf07a2b, 0x12a594, 0xd66be0],
        (true, true) => [0x8ab8ff, 0xff9a4d, 0x3fd0b8, 0xeb96f2],
    }
    .map(|hex| hsla(rgb(hex)));
    Series { down, up, ping, jitter }
}

/// The colour roles of `seed` (0xRRGGBB). `contrast` is -1 (lower) … 0 (standard) … 1 (highest).
pub fn roles(seed: u32, variant: SchemeVariant, dark: bool, contrast: f64) -> ColorRoles {
    let source: Hct = rgb(seed).into();
    let s = DynamicScheme::from_spec(
        source,
        variant.to_mcu(),
        dark,
        Some(contrast.clamp(-1.0, 1.0)),
        Platform::Phone,
        SpecVersion::Spec2025,
    );
    ColorRoles {
        primary: hsla(s.primary()),
        on_primary: hsla(s.on_primary()),
        primary_container: hsla(s.primary_container()),
        on_primary_container: hsla(s.on_primary_container()),
        secondary: hsla(s.secondary()),
        on_secondary: hsla(s.on_secondary()),
        secondary_container: hsla(s.secondary_container()),
        on_secondary_container: hsla(s.on_secondary_container()),
        tertiary: hsla(s.tertiary()),
        on_tertiary: hsla(s.on_tertiary()),
        tertiary_container: hsla(s.tertiary_container()),
        on_tertiary_container: hsla(s.on_tertiary_container()),
        error: hsla(s.error()),
        on_error: hsla(s.on_error()),
        error_container: hsla(s.error_container()),
        on_error_container: hsla(s.on_error_container()),
        surface: hsla(s.surface()),
        surface_dim: hsla(s.surface_dim()),
        surface_bright: hsla(s.surface_bright()),
        surface_container_lowest: hsla(s.surface_container_lowest()),
        surface_container_low: hsla(s.surface_container_low()),
        surface_container: hsla(s.surface_container()),
        surface_container_high: hsla(s.surface_container_high()),
        surface_container_highest: hsla(s.surface_container_highest()),
        on_surface: hsla(s.on_surface()),
        on_surface_variant: hsla(s.on_surface_variant()),
        outline: hsla(s.outline()),
        outline_variant: hsla(s.outline_variant()),
        inverse_surface: hsla(s.inverse_surface()),
        inverse_on_surface: hsla(s.inverse_on_surface()),
        inverse_primary: hsla(s.inverse_primary()),
        shadow: hsla(s.shadow()),
        scrim: hsla(s.scrim()),
    }
}

/// WCAG contrast ratio of two opaque colours (1 … 21).
pub fn contrast_ratio(a: Hsla, b: Hsla) -> f32 {
    fn lum(c: Hsla) -> f32 {
        let c = c.to_rgb();
        let ch = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
        0.2126 * ch(c.r) + 0.7152 * ch(c.g) + 0.0722 * ch(c.b)
    }
    let (la, lb) = (lum(a), lum(b));
    let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEEDS: [u32; 4] = [0x0061a4, 0xb3261e, 0x386a20, 0x7d5260];

    #[test]
    fn text_on_its_container_is_readable_in_every_scheme() {
        for seed in SEEDS {
            for variant in SchemeVariant::ALL {
                for dark in [false, true] {
                    let r = roles(seed, variant, dark, 0.0);
                    let pairs = [
                        (r.on_primary, r.primary),
                        (r.on_primary_container, r.primary_container),
                        (r.on_secondary_container, r.secondary_container),
                        (r.on_surface, r.surface),
                        (r.on_surface_variant, r.surface_container_highest),
                        (r.on_error, r.error),
                    ];
                    for (fg, bg) in pairs {
                        let ratio = contrast_ratio(fg, bg);
                        assert!(ratio >= 4.5, "{seed:06x} {variant:?} dark={dark}: {ratio}");
                    }
                }
            }
        }
    }

    #[test]
    fn dark_surfaces_are_dark_and_light_ones_light() {
        let light = roles(0x0061a4, SchemeVariant::TonalSpot, false, 0.0);
        let dark = roles(0x0061a4, SchemeVariant::TonalSpot, true, 0.0);
        assert!(light.surface.l > 0.9);
        assert!(dark.surface.l < 0.12);
    }

    #[test]
    fn surface_containers_step_away_from_the_surface() {
        let r = roles(0x0061a4, SchemeVariant::TonalSpot, false, 0.0);
        let ls = [
            r.surface_container_low.l,
            r.surface_container.l,
            r.surface_container_high.l,
            r.surface_container_highest.l,
        ];
        assert!(ls.windows(2).all(|w| w[0] >= w[1]), "{ls:?}");
    }

    #[test]
    fn higher_contrast_raises_the_ratio() {
        let std = roles(0x0061a4, SchemeVariant::TonalSpot, false, 0.0);
        let hi = roles(0x0061a4, SchemeVariant::TonalSpot, false, 1.0);
        assert!(
            contrast_ratio(hi.on_surface_variant, hi.surface) > contrast_ratio(std.on_surface_variant, std.surface)
        );
    }

    #[test]
    fn custom_colours_read_on_their_containers_and_the_surface() {
        for color in [0xe5534b, 0x4f8ef7, 0xf2c94c, 0x2ecc71, 0x777777] {
            for (dark, contrast) in [false, true].into_iter().flat_map(|d| [0.0, 0.5, 1.0].map(|c| (d, c))) {
                let r = roles(0x6750a4, SchemeVariant::TonalSpot, dark, contrast);
                let c = custom(color, 0x6750a4, dark, contrast);
                let of = format!("{color:06x} dark={dark} contrast={contrast}");
                let least = if contrast == 1.0 { 7.0 } else { 4.5 };
                assert!(contrast_ratio(c.on_container, c.container) >= least, "{of}");
                let quiet = contrast_ratio(
                    c.container.blend(c.on_container.opacity(crate::theme::tokens::state::QUIET)),
                    c.container,
                );
                assert!(quiet >= 4.5, "{of}: {quiet}");
                // (a group's name is in the accent, on the surface)
                assert!(contrast_ratio(c.accent, r.surface) >= least, "{of}");
                // (a filled block's icon on its accent badge)
                assert!(contrast_ratio(c.on_accent, c.accent) >= least, "{of}");
            }
        }
    }

    #[test]
    fn graph_lines_stand_out_in_every_theme() {
        // (0 to 180: how far round the colour circle two are)
        let apart = |a: Hsla, b: Hsla| ((a.h - b.h).abs() * 360.0).min(360.0 - (a.h - b.h).abs() * 360.0);
        for (dark, contrast) in [false, true].into_iter().flat_map(|d| [0.0, 0.5, 1.0].map(|c| (d, c))) {
            let s = series(dark, contrast);
            assert!(apart(s.down, s.up) > 120.0 && apart(s.ping, s.jitter) > 100.0, "dark={dark} {contrast}");
            for (seed, variant) in SEEDS.into_iter().flat_map(|s| SchemeVariant::ALL.map(|v| (s, v))) {
                let r = roles(seed, variant, dark, contrast);
                for behind in [r.surface, r.surface_container, r.surface_container_high, r.surface_container_highest] {
                    for line in [s.down, s.up, s.ping, s.jitter] {
                        let ratio = contrast_ratio(line, behind);
                        assert!(ratio >= 3.0, "{seed:06x} {variant:?} dark={dark} {contrast}: {ratio}");
                    }
                }
            }
        }
    }
}
