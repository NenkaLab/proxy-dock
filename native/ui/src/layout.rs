//! Responsive layout: the M3 window size classes and what each one means for navigation, margins and columns.
//! Pure functions of the window width, so the rules are tested without a window.

/// M3 window size classes (by width).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum SizeClass {
    /// under 600
    Compact,
    /// 600 … 839
    Medium,
    /// 840 … 1199
    Expanded,
    /// 1200 … 1599
    Large,
    /// 1600 and wider
    ExtraLarge,
}

/// Which navigation component the window shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NavKind {
    /// An expanded rail over the content, opened with the title bar's menu button (narrow windows).
    Modal,
    /// A collapsed rail: icons over labels, 96 wide.
    Rail,
    /// An expanded rail: icon and label side by side.
    ExpandedRail,
}

impl SizeClass {
    pub fn of(width: f32) -> Self {
        match width {
            w if w < 600.0 => Self::Compact,
            w if w < 840.0 => Self::Medium,
            w if w < 1200.0 => Self::Expanded,
            w if w < 1600.0 => Self::Large,
            _ => Self::ExtraLarge,
        }
    }

    pub fn nav(self) -> NavKind {
        match self {
            Self::Compact => NavKind::Modal,
            Self::Medium | Self::Expanded => NavKind::Rail,
            Self::Large | Self::ExtraLarge => NavKind::ExpandedRail,
        }
    }

    /// Margin between the window (or the navigation) and the content.
    pub fn margin(self) -> f32 {
        if self == Self::Compact { 16.0 } else { 24.0 }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Compact => "Compact",
            Self::Medium => "Medium",
            Self::Expanded => "Expanded",
            Self::Large => "Large",
            Self::ExtraLarge => "Extra-large",
        }
    }
}

/// How many columns of cards fit in `width` (content width) when a card wants at least `min_card` and the
/// gap between them is `gap`; at most `max_cols`.
pub fn columns(width: f32, min_card: f32, gap: f32, max_cols: usize) -> usize {
    if width <= min_card {
        return 1;
    }
    let n = ((width + gap) / (min_card + gap)).floor() as usize;
    n.clamp(1, max_cols.max(1))
}

/// The width of one card in a row of `cols` columns.
pub fn card_width(width: f32, cols: usize, gap: f32) -> f32 {
    let cols = cols.max(1) as f32;
    ((width - gap * (cols - 1.0)) / cols).max(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn breakpoints_follow_m3() {
        assert_eq!(SizeClass::of(360.0), SizeClass::Compact);
        assert_eq!(SizeClass::of(599.9), SizeClass::Compact);
        assert_eq!(SizeClass::of(600.0), SizeClass::Medium);
        assert_eq!(SizeClass::of(840.0), SizeClass::Expanded);
        assert_eq!(SizeClass::of(1200.0), SizeClass::Large);
        assert_eq!(SizeClass::of(1600.0), SizeClass::ExtraLarge);
    }

    #[test]
    fn a_narrow_windows_rail_is_behind_its_menu_button() {
        assert_eq!(SizeClass::Compact.nav(), NavKind::Modal);
        assert_eq!(SizeClass::Medium.nav(), NavKind::Rail);
        assert_eq!(SizeClass::Large.nav(), NavKind::ExpandedRail);
    }

    #[test]
    fn columns_fill_the_width() {
        assert_eq!(columns(300.0, 320.0, 16.0, 4), 1);
        assert_eq!(columns(656.0, 320.0, 16.0, 4), 2);
        assert_eq!(columns(655.0, 320.0, 16.0, 4), 1);
        assert_eq!(columns(5000.0, 320.0, 16.0, 3), 3);
        let w = card_width(656.0, 2, 16.0);
        assert!((w - 320.0).abs() < 1e-3);
    }
}
