//! Where the panel opens: by the clicked tray icon, inside its display's work area (the taskbar at any edge), a
//! gap from the edges (as routedock-ui.rs `panel_place`). Physical pixels in, physical pixels out.

/// ROUTEDOCK_PANEL="x y": the click on the icon, in physical pixels.
pub fn anchor() -> Option<(i32, i32)> {
    let v = std::env::var("ROUTEDOCK_PANEL").ok()?;
    let mut it = v.split_whitespace();
    Some((it.next()?.parse().ok()?, it.next()?.parse().ok()?))
}

/// The work area (left, top, right, bottom) of the display at `at`.
#[cfg(windows)]
fn work_area(at: (i32, i32)) -> Option<(i32, i32, i32, i32)> {
    use windows_sys::Win32::{Foundation::POINT, Graphics::Gdi::*};
    // SAFETY: plain Win32 queries with a correctly sized struct
    unsafe {
        let mon = MonitorFromPoint(POINT { x: at.0, y: at.1 }, MONITOR_DEFAULTTONEAREST);
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        (GetMonitorInfoW(mon, &mut mi) != 0).then_some((
            mi.rcWork.left,
            mi.rcWork.top,
            mi.rcWork.right,
            mi.rcWork.bottom,
        ))
    }
}

#[cfg(not(windows))]
fn work_area(_: (i32, i32)) -> Option<(i32, i32, i32, i32)> {
    None
}

/// The panel's top-left for a `size` panel clicked open at `at`.
pub fn place(at: (i32, i32), size: (i32, i32), gap: i32) -> (i32, i32) {
    let (w, h) = size;
    let Some((left, top, right, bottom)) = work_area(at) else { return (at.0 - w / 2, at.1 - h) };
    fit(at, size, gap, (left, top, right, bottom))
}

/// `place` with the work area given (pure, tested).
pub fn fit(
    at: (i32, i32),
    (w, h): (i32, i32),
    gap: i32,
    (left, top, right, bottom): (i32, i32, i32, i32),
) -> (i32, i32) {
    let x = if at.0 >= right {
        right - w - gap
    } else if at.0 < left {
        left + gap
    } else {
        (at.0 - w / 2).clamp(left + gap, (right - w - gap).max(left + gap))
    };
    let y = if at.1 >= bottom {
        bottom - h - gap
    } else if at.1 < top {
        top + gap
    } else {
        (at.1 - h / 2).clamp(top + gap, (bottom - h - gap).max(top + gap))
    };
    (x, y)
}

#[cfg(test)]
mod tests {
    use super::fit;

    const AREA: (i32, i32, i32, i32) = (0, 0, 1920, 1032); // taskbar at the bottom (48px)

    #[test]
    fn above_a_bottom_taskbar_by_the_icon() {
        assert_eq!(fit((1700, 1050), (360, 600), 12, AREA), (1520, 420));
        // near the right edge it stays inside
        assert_eq!(fit((1900, 1050), (360, 600), 12, AREA), (1548, 420));
    }

    #[test]
    fn beside_a_right_taskbar() {
        assert_eq!(fit((1950, 900), (360, 600), 12, (0, 0, 1872, 1080)), (1500, 468));
    }
}
