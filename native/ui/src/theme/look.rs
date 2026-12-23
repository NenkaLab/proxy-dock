//! How text looks in every window: its size, the interface's font and the log's. The type scale is in rems
//! (`StyledExt::type_style`), and `frame` makes a window's rem follow the chosen size, so all text grows at once;
//! what holds text is given at least its M3 height with `tall`.

use std::borrow::Cow;

use gpui::{App, Global, Pixels, SharedString, Window, px};
use proxydock_core::config::TEXT_SIZES;
use serde_json::Value;

/// the size of the type scale as M3 gives it (the core's default)
const OWN_SIZE: f32 = 115.0;
/// the largest text (M3 asks for 200%)
const LARGEST: f32 = 2.0;
/// one rem at the scale's own size
const REM: f32 = 16.0;

/// the interface's own font for Korean, and the log's: they come with the app
pub const PRETENDARD: &str = "Pretendard Variable";
pub const JETBRAINS_MONO: &str = "JetBrains Mono";

#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    /// the chosen size, in percent
    size: i64,
    /// how much larger than the type scale text is
    pub scale: f32,
    /// the user's fonts ("": the app's own)
    font: SharedString,
    mono: SharedString,
    /// the log's text
    pub log: Pixels,
}

impl Global for Look {}

impl Default for Look {
    fn default() -> Self {
        Self { size: OWN_SIZE as i64, scale: 1.0, font: "".into(), mono: "".into(), log: px(12.) }
    }
}

/// The text's scale from the chosen percentage and the system's own text size (100 … 225).
fn scale(size: i64, system: u32) -> f32 {
    (size as f32 / OWN_SIZE * system as f32 / 100.0).clamp(0.8, LARGEST)
}

impl Look {
    pub fn get(cx: &App) -> Self {
        cx.try_global::<Self>().cloned().unwrap_or_default()
    }

    /// The look of the core's settings (their "values"; what they lack stays: a locked core tells only some, and a
    /// number being typed is none).
    pub fn from_core(vals: &Value, cx: &mut App) {
        let mut new = Self::get(cx);
        if let Some(size) = vals["text_size"].as_u64().and_then(|i| TEXT_SIZES.get(i as usize)) {
            new.size = *size;
        }
        for (key, font) in [("ui_font", &mut new.font), ("mono_font", &mut new.mono)] {
            if let Some(name) = vals[key].as_str() {
                *font = name.to_string().into();
            }
        }
        if let Some(size) = vals["log_font_size"].as_i64() {
            new.log = px(size.clamp(8, 20) as f32 * 1.2);
        }
        new.show(cx);
    }

    /// Follows a change of the system's text size.
    pub fn sync_system(cx: &mut App) {
        Self::get(cx).show(cx);
    }

    fn show(mut self, cx: &mut App) {
        self.scale = scale(self.size, super::system::text_size());
        if Self::get(cx) != self {
            cx.set_global(self);
            cx.refresh_windows();
        }
    }

    /// The interface's font: the user's, else the language's.
    pub fn font(&self) -> SharedString {
        if self.font.is_empty() { language_font(&proxydock_core::i18n::current()).into() } else { self.font.clone() }
    }

    pub fn mono(&self) -> SharedString {
        if self.mono.is_empty() { JETBRAINS_MONO.into() } else { self.mono.clone() }
    }
}

/// A window's root calls it first: its text takes the chosen size. Gives the font for the root.
pub fn frame(window: &mut Window, cx: &App) -> SharedString {
    let look = Look::get(cx);
    window.set_rem_size(px(REM * look.scale));
    super::tokens::lines_for(&proxydock_core::i18n::current());
    look.font()
}

/// `height`, more with larger text: what holds a line or two of it.
pub fn tall(height: f32, cx: &App) -> Pixels {
    px(height * cx.try_global::<Look>().map_or(1.0, |l| l.scale).max(1.0))
}

/// The font a language is shown in: the app's own for Korean, the system's for the others (a CJK one where the
/// system's own has no such letters).
pub fn language_font(code: &str) -> &'static str {
    let one = |windows, mac, linux| match std::env::consts::OS {
        "windows" => windows,
        "macos" => mac,
        _ => linux,
    };
    match code {
        "ko" => PRETENDARD,
        "ja" => one("Yu Gothic UI", "Hiragino Sans", "Noto Sans CJK JP"),
        "zh_CN" => one("Microsoft YaHei UI", "PingFang SC", "Noto Sans CJK SC"),
        "zh_TW" => one("Microsoft JhengHei UI", "PingFang TC", "Noto Sans CJK TC"),
        _ => ".SystemUIFont",
    }
}

/// What "built-in" is called for the language.
pub fn language_font_name(code: &str) -> &'static str {
    match language_font(code) {
        ".SystemUIFont" if cfg!(windows) => "Segoe UI",
        ".SystemUIFont" if cfg!(target_os = "macos") => "SF Pro",
        ".SystemUIFont" => "Sans",
        name => name,
    }
}

/// The app's own fonts, made known to GPUI.
pub fn load_fonts(cx: &App) {
    let fonts: [&'static [u8]; 2] = [
        include_bytes!("../../../../fonts/PretendardVariable.ttf"),
        include_bytes!("../../../../fonts/JetBrainsMono.ttf"),
    ];
    if let Err(e) = cx.text_system().add_fonts(fonts.map(Cow::Borrowed).to_vec()) {
        eprintln!("the app's fonts: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_follows_the_choice_and_the_system() {
        assert_eq!(scale(115, 100), 1.0);
        assert!(scale(100, 100) < 1.0 && scale(150, 100) > 1.3);
        assert_eq!(scale(115, 150), 1.5);
        // (both large: no more than the layouts are made for)
        assert_eq!(scale(150, 225), LARGEST);
    }

    #[gpui::test]
    fn settings_without_a_size_give_the_scale_s_own(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            Look::from_core(&Value::Null, cx);
            assert_eq!(Look::get(cx).log, px(12.));
            Look::from_core(&serde_json::json!({"text_size": 3, "mono_font": "Consolas"}), cx);
            let l = Look::get(cx);
            assert!(l.scale > 1.2 && l.mono() == "Consolas" && tall(40., cx) > px(50.));
        });
    }
}
