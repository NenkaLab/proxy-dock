//! The global hotkeys' names, as the core keeps them and the tray registers them ("Ctrl+Alt+P"; controller.rs
//! `hotkey_name`).

/// The keys held with the one pressed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Held {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    /// Windows' key, macOS's Cmd
    pub system: bool,
}

/// What a key pressed in a hotkey's box means.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pressed {
    /// it is the hotkey now ("": none)
    Key(String),
    /// it cannot be one: go on waiting
    Wait,
}

/// `key` (GPUI's name for it) as the hotkeys call it.
fn key_name(key: &str) -> Option<String> {
    let mut chars = key.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        if c.is_ascii_alphanumeric() {
            return Some(c.to_ascii_uppercase().to_string());
        }
        // (Shift with a digit on a US keyboard)
        if let Some(i) = ")!@#$%^&*(".find(c) {
            return Some(i.to_string());
        }
    }
    let name = match key {
        "space" | " " => "Space",
        "tab" => "Tab",
        "enter" => "Enter",
        "-" | "_" => "Minus",
        "=" | "+" => "Equal",
        "," | "<" => "Comma",
        "." | ">" => "Period",
        "/" | "?" => "Slash",
        ";" | ":" => "Semicolon",
        "'" | "\"" => "Quote",
        "[" | "{" => "BracketLeft",
        "]" | "}" => "BracketRight",
        "\\" | "|" => "Backslash",
        "`" | "~" => "Backquote",
        "up" => "Up",
        "down" => "Down",
        "left" => "Left",
        "right" => "Right",
        "insert" => "Insert",
        "delete" => "Delete",
        "home" => "Home",
        "end" => "End",
        "pageup" => "PageUp",
        "pagedown" => "PageDown",
        _ => {
            let n = key.strip_prefix('f')?.parse::<u8>().ok().filter(|n| (1..=24).contains(n))?;
            return Some(format!("F{n}"));
        }
    };
    Some(name.into())
}

/// The hotkey pressed: Backspace or Delete alone clears it, and only F1-F24 may stand without Ctrl, Alt or Win.
pub fn pressed(key: &str, held: Held) -> Pressed {
    let free = !(held.ctrl || held.alt || held.system);
    if free && matches!(key, "backspace" | "delete") {
        return Pressed::Key(String::new());
    }
    let Some(name) = key_name(key) else { return Pressed::Wait };
    if free && !(name.len() > 1 && name.starts_with('F')) {
        return Pressed::Wait;
    }
    let system = if cfg!(target_os = "macos") { "Cmd" } else { "Win" };
    let mods = [(held.ctrl, "Ctrl"), (held.alt, "Alt"), (held.shift, "Shift"), (held.system, system)];
    let mut parts: Vec<&str> = mods.into_iter().filter(|(on, _)| *on).map(|(_, n)| n).collect();
    parts.push(&name);
    Pressed::Key(parts.join("+"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_as_the_tray_reads_them() {
        let ctrl = Held { ctrl: true, ..Held::default() };
        let key = |s: &str| Pressed::Key(s.into());
        assert_eq!(pressed("p", Held { alt: true, ..ctrl }), key("Ctrl+Alt+P"));
        assert_eq!(pressed("!", Held { shift: true, ..ctrl }), key("Ctrl+Shift+1"));
        assert_eq!(pressed("pageup", ctrl), key("Ctrl+PageUp"));
        assert_eq!(pressed("f8", Held::default()), key("F8"));
    }

    #[test]
    fn typing_is_no_hotkey_and_backspace_clears() {
        let shift = Held { shift: true, ..Held::default() };
        assert_eq!(pressed("p", shift), Pressed::Wait);
        assert_eq!(pressed("f", Held::default()), Pressed::Wait);
        assert_eq!(pressed("f25", Held::default()), Pressed::Wait);
        assert_eq!(pressed("backspace", Held::default()), Pressed::Key(String::new()));
        assert_eq!(pressed("control", Held { ctrl: true, ..Held::default() }), Pressed::Wait);
    }
}
