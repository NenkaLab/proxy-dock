//! Assets compiled into the exe: the Material Symbols Rounded icons the app already ships
//! (`native/ui/icons`, Apache-2.0). Loaded as `icons/<name>.svg`.

use std::borrow::Cow;

use gpui::{AssetSource, SharedString};

macro_rules! icons {
    ($($name:literal),* $(,)?) => {
        &[$(($name, include_bytes!(concat!("../icons/", $name, ".svg")))),*]
    };
}

const ICONS: &[(&str, &[u8])] = icons![
    // (the app's own icon, in its colours: drawn with `img`, not `Icon`)
    "app_squircle",
    "search",
    "sticky_note",
    "menu",
    "minimap",
    "download",
    "home",
    "terminal",
    "tune",
    "monitoring",
    "palette",
    "settings",
    "power_settings_new",
    "speed",
    "network_check",
    "add",
    "check",
    "close",
    "remove",
    "more_vert",
    "dns",
    "shield",
    "bolt",
    "play_arrow",
    "pause",
    "sync",
    "info",
    "warning",
    "memory",
    "receipt_long",
    "edit",
    "delete",
    "save",
    "lock",
    "push_pin",
    "opacity",
    "alt_route",
    "devices",
    "swap_vert",
    "stop_circle",
    "text_fields",
    "help",
    "chevron_left",
    "chevron_right",
    "content_copy",
    "account_tree",
    "swap_horiz",
    "description",
    "login",
    "logout",
    "unfold_more",
    "undo",
    "redo",
    "arrow_back",
    "arrow_downward",
    "arrow_drop_down",
    "arrow_upward",
    "key",
    "open_in_new",
    "history",
    "folder_open",
    "unfold_less",
    "drag_indicator",
    "password",
    "pin",
    "visibility",
    "visibility_off",
    "fingerprint",
    "passkey",
    "smartphone",
    "qr_code",
    "home_filled",
    "account_tree_filled",
    "speed_filled",
    "palette_filled",
    "description_filled",
    "settings_filled",
    "push_pin_filled",
];

/// Whether icon `name` has a filled version (`<name>_filled`), for one that is chosen.
pub fn has_filled(name: &str) -> bool {
    ICONS.iter().any(|(k, _)| k.strip_suffix("_filled") == Some(name))
}

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        let name = path.strip_prefix("icons/").and_then(|p| p.strip_suffix(".svg"));
        Ok(name.and_then(|n| ICONS.iter().find(|(k, _)| *k == n)).map(|(_, b)| Cow::Borrowed(*b)))
    }

    fn list(&self, path: &str) -> anyhow::Result<Vec<SharedString>> {
        Ok(if path.trim_end_matches('/') == "icons" {
            ICONS.iter().map(|(n, _)| format!("icons/{n}.svg").into()).collect()
        } else {
            Vec::new()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_filled_icon_goes_with_its_outline() {
        assert!(has_filled("home") && has_filled("push_pin") && !has_filled("tune"));
        for (name, _) in ICONS {
            if let Some(line) = name.strip_suffix("_filled") {
                assert!(ICONS.iter().any(|(k, _)| *k == line), "{line}");
            }
        }
    }
}
