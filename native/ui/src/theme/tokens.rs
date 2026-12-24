//! M3 Expressive design tokens other than colour: type scale, shape (corner) scale, spacing and motion springs.
//! Everything here is a constant or a tiny pure function, used by every component.

use gpui::{FontWeight, Pixels, SpringConfig, px};

/// One step of the type scale.
#[derive(Clone, Copy, Debug)]
pub struct TypeStyle {
    pub size: Pixels,
    pub line_height: Pixels,
    /// the same for a script with high letters (Korean, Japanese, Chinese: M3's "medium" language height)
    pub high_line: Pixels,
    pub weight: FontWeight,
}

const fn ts(size: f32, line: f32, high: f32, weight: f32) -> TypeStyle {
    TypeStyle { size: px(size), line_height: px(line), high_line: px(high), weight: FontWeight(weight) }
}

/// The M3 type scale (baseline). The Expressive "emphasized" styles are the same sizes, one weight up.
pub mod typescale {
    use super::{TypeStyle, ts};
    pub const DISPLAY_LARGE: TypeStyle = ts(57.0, 64.0, 73.0, 400.0);
    pub const DISPLAY_MEDIUM: TypeStyle = ts(45.0, 52.0, 56.0, 400.0);
    pub const DISPLAY_SMALL: TypeStyle = ts(36.0, 44.0, 47.0, 400.0);
    pub const HEADLINE_LARGE: TypeStyle = ts(32.0, 40.0, 42.0, 400.0);
    pub const HEADLINE_MEDIUM: TypeStyle = ts(28.0, 36.0, 38.0, 400.0);
    pub const HEADLINE_SMALL: TypeStyle = ts(24.0, 32.0, 35.0, 400.0);
    pub const TITLE_LARGE: TypeStyle = ts(22.0, 28.0, 31.0, 400.0);
    pub const TITLE_MEDIUM: TypeStyle = ts(16.0, 24.0, 27.0, 500.0);
    pub const TITLE_SMALL: TypeStyle = ts(14.0, 20.0, 23.0, 500.0);
    pub const BODY_LARGE: TypeStyle = ts(16.0, 24.0, 27.0, 400.0);
    pub const BODY_MEDIUM: TypeStyle = ts(14.0, 20.0, 23.0, 400.0);
    pub const BODY_SMALL: TypeStyle = ts(12.0, 16.0, 18.0, 400.0);
    pub const LABEL_LARGE: TypeStyle = ts(14.0, 20.0, 23.0, 500.0);
    pub const LABEL_MEDIUM: TypeStyle = ts(12.0, 16.0, 18.0, 500.0);
    pub const LABEL_SMALL: TypeStyle = ts(11.0, 16.0, 18.0, 500.0);
}

thread_local! {
    /// The interface's language has high letters. (Of the thread that draws: `look::frame` sets it.)
    static HIGH: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Its fonts have no weight between regular and bold (Microsoft YaHei, JhengHei): 500 is drawn as 400.
    static TWO_WEIGHTS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Lines are as high as the language `code` needs from now on.
pub fn lines_for(code: &str) {
    HIGH.set(matches!(code, "ko" | "ja" | "zh_CN" | "zh_TW"));
    TWO_WEIGHTS.set(matches!(code, "zh_CN" | "zh_TW"));
}

impl TypeStyle {
    /// How high a line is in the interface's language.
    pub fn line(self) -> Pixels {
        if HIGH.get() { self.high_line } else { self.line_height }
    }

    /// The Expressive emphasized version of this style.
    pub fn emphasized(self) -> Self {
        let w = if self.weight.0 >= 500.0 || TWO_WEIGHTS.get() { 700.0 } else { 500.0 };
        TypeStyle { weight: FontWeight(w), ..self }
    }
}

/// The M3 Expressive corner scale.
pub mod shape {
    use gpui::{Pixels, px};
    pub const EXTRA_SMALL: Pixels = px(4.0);
    pub const SMALL: Pixels = px(8.0);
    pub const MEDIUM: Pixels = px(12.0);
    pub const LARGE: Pixels = px(16.0);
    pub const LARGE_INCREASED: Pixels = px(20.0);
    pub const EXTRA_LARGE: Pixels = px(28.0);
    pub const EXTRA_LARGE_INCREASED: Pixels = px(32.0);
    pub const EXTRA_EXTRA_LARGE: Pixels = px(48.0);
    /// "Full": half the height of anything up to this size.
    pub const FULL: Pixels = px(999.0);
}

/// Spacing on the 4px grid, and the pane margins of the size classes.
pub mod space {
    use gpui::{Pixels, px};
    pub const XS: Pixels = px(4.0);
    pub const S: Pixels = px(8.0);
    pub const M: Pixels = px(12.0);
    pub const L: Pixels = px(16.0);
    pub const XL: Pixels = px(24.0);
    pub const XXL: Pixels = px(32.0);
}

/// State layer opacities (hover, focus, pressed, dragged) and the disabled ones.
pub mod state {
    pub const HOVER: f32 = 0.08;
    pub const FOCUS: f32 = 0.10;
    pub const PRESSED: f32 = 0.10;
    /// Less weighty text on a colour of the user's own (there is no on-container-variant role): still 4.5:1.
    pub const QUIET: f32 = 0.85;
    pub const DISABLED_CONTENT: f32 = 0.38;
    pub const DISABLED_CONTAINER: f32 = 0.10;
}

/// A spring from the spec's damping ratio and stiffness (mass 1), as GPUI takes the damping coefficient.
pub const fn spring(damping_ratio: f32, stiffness: f32) -> SpringConfig {
    // c = 2ζ√(km); a const fn has no sqrt, so the stiffnesses used below are given with their roots
    SpringConfig::new(stiffness, damping_ratio * 2.0 * const_sqrt(stiffness), 1.0)
}

const fn const_sqrt(x: f32) -> f32 {
    // Newton's method, enough steps for the stiffness range of the motion scheme (100 … 10000)
    let mut g = x / 2.0;
    let mut i = 0;
    while i < 20 {
        g = 0.5 * (g + x / g);
        i += 1;
    }
    g
}

/// The M3 Expressive motion scheme. Spatial springs (position, size, shape) may overshoot; effect springs
/// (colour, opacity) never do.
pub mod motion {
    use super::spring;
    use gpui::SpringConfig;
    pub const SPATIAL_FAST: SpringConfig = spring(0.6, 800.0);
    pub const SPATIAL_DEFAULT: SpringConfig = spring(0.8, 380.0);
    pub const SPATIAL_SLOW: SpringConfig = spring(0.8, 200.0);
    pub const EFFECTS_FAST: SpringConfig = spring(1.0, 3800.0);
    pub const EFFECTS_DEFAULT: SpringConfig = spring(1.0, 1600.0);
    pub const EFFECTS_SLOW: SpringConfig = spring(1.0, 800.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn springs_have_the_spec_damping_ratio() {
        for (cfg, ratio) in [(motion::SPATIAL_FAST, 0.6), (motion::SPATIAL_SLOW, 0.8), (motion::EFFECTS_DEFAULT, 1.0)] {
            let (_, z) = cfg.canonical();
            assert!((z - ratio).abs() < 1e-3, "{z}");
        }
    }

    #[test]
    fn emphasized_is_heavier() {
        assert!(typescale::BODY_LARGE.emphasized().weight.0 > typescale::BODY_LARGE.weight.0);
        assert!(typescale::LABEL_LARGE.emphasized().weight.0 > typescale::LABEL_LARGE.weight.0);
    }
}
