//! The app theme: the user's choices (seed, light/dark, scheme variant, contrast) and the colour roles they give,
//! kept as a GPUI global that every component reads.

pub mod color;
pub mod look;
pub mod system;
pub mod tokens;

use gpui::{App, Global, WindowAppearance};

pub use color::{ColorRoles, SchemeVariant};
pub use tokens::{motion, shape, space, state, typescale};

/// The colour ProxyDock used so far (Slint app seed).
pub const BRAND_SEED: u32 = 0x0061a4;

/// Where the seed colour comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Seed {
    /// The system accent colour (Material You), falling back to the brand colour.
    System,
    /// A fixed colour (0xRRGGBB).
    Fixed(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThemeSettings {
    pub seed: Seed,
    pub mode: Mode,
    pub variant: SchemeVariant,
    /// -1 … 1 (0 standard)
    pub contrast: f64,
}

impl Default for ThemeSettings {
    fn default() -> Self {
        Self { seed: Seed::System, mode: Mode::System, variant: SchemeVariant::TonalSpot, contrast: 0.0 }
    }
}

/// The current theme, a GPUI global.
pub struct Theme {
    pub settings: ThemeSettings,
    pub dark: bool,
    pub seed: u32,
    pub colors: ColorRoles,
}

impl Global for Theme {}

/// A colour as the core keeps it ("#rrggbb" or "oklch(…)") as 0xRRGGBB.
pub fn hex(color: &str) -> Option<u32> {
    let shown = proxydock_core::colors::display_hex(color)?;
    u32::from_str_radix(shown.trim_start_matches('#'), 16).ok()
}

impl Theme {
    pub fn build(settings: ThemeSettings, appearance: WindowAppearance) -> Self {
        let dark = match settings.mode {
            Mode::Light => false,
            Mode::Dark => true,
            Mode::System => matches!(appearance, WindowAppearance::Dark | WindowAppearance::VibrantDark),
        };
        let seed = match settings.seed {
            Seed::System => system::system_accent().unwrap_or(BRAND_SEED),
            Seed::Fixed(c) => c,
        };
        Self { settings, dark, seed, colors: color::roles(seed, settings.variant, dark, settings.contrast) }
    }

    pub fn get(cx: &App) -> &Self {
        cx.global::<Self>()
    }

    pub fn colors(cx: &App) -> &ColorRoles {
        &cx.global::<Self>().colors
    }

    /// Changes the settings and redraws every window.
    pub fn update(cx: &mut App, f: impl FnOnce(&mut ThemeSettings)) {
        let mut settings = cx.global::<Self>().settings;
        f(&mut settings);
        let theme = Self::build(settings, cx.window_appearance());
        cx.set_global(theme);
        cx.refresh_windows();
    }

    /// The theme of the core's settings (their "values"): theme 0 system / 1 light / 2 dark; theme_color "" (the
    /// app's blue), "system" (the accent colour) or "#rrggbb".
    pub fn from_core(vals: &serde_json::Value, cx: &mut App) {
        let mode = match vals["theme"].as_i64().unwrap_or(0) {
            1 => Mode::Light,
            2 => Mode::Dark,
            _ => Mode::System,
        };
        let now = cx.global::<Self>().settings;
        // (none while it is being typed, and from a locked core: the colour stays)
        let seed = match vals["theme_color"].as_str() {
            None => now.seed,
            Some("system") => Seed::System,
            Some(c) => Seed::Fixed(hex(c).unwrap_or(BRAND_SEED)),
        };
        if (now.mode, now.seed) != (mode, seed) {
            Self::update(cx, |t| {
                t.mode = mode;
                t.seed = seed;
            });
        }
    }

    /// Follows a change of the system's light/dark mode or accent colour.
    pub fn sync_system(cx: &mut App) {
        Self::update(cx, |_| {});
    }
}
