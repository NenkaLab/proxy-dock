//! The window's pure calculations (the charts' lines and scales, the largest window size), here in the library
//! so they are tested without building the window program for tests: that build is the slowest of all (the
//! generated UI code), so the window binary has `test = false`.

use proxydock_core::log::fmt_size;

/// The graph's top: four grid steps of 1, 2, 2.5 or 5 × 10^k in the unit the values are shown in (B, KB, MB, GB
/// per second), so the lines read as round numbers
pub fn nice_top(top: f64) -> f64 {
    let mut unit = 1.0;
    while top / unit >= 1024.0 && unit < 1024f64.powi(4) {
        unit *= 1024.0;
    }
    let step = (top / unit / 4.0).max(1e-9);
    let mag = 10f64.powf(step.log10().floor());
    let m = [1.0, 2.0, 2.5, 5.0, 10.0].into_iter().find(|m| m * mag >= step * (1.0 - 1e-9)).unwrap_or(10.0);
    4.0 * m * mag * unit
}

/// a rate on the graph ("250 KB/s", not "250.0 KB/s")
pub fn axis_rate(b: f64) -> String {
    format!("{}/s", fmt_size(b).replace(".0 ", " "))
}

/// One chart's line as drawn: Mbps at evenly spaced places across the whole width and the chart's top, moving
/// from `from` to `to` over SPEED_MOVE once a point came (each new point squeezes the ones before to the left)
#[derive(Clone, Debug, Default)]
pub struct SpeedLine {
    pub from: Vec<f64>,
    pub from_top: f64,
    pub to: Vec<f64>,
    pub to_top: f64,
    pub since: Option<std::time::Instant>,
}

/// how long a chart takes to move to its new shape
pub const SPEED_MOVE: std::time::Duration = std::time::Duration::from_millis(250);

/// `vals` at `k` evenly spaced places from the first to the last (one value: the same everywhere)
pub fn speed_resample(vals: &[f64], k: usize) -> Vec<f64> {
    match vals.len() {
        0 => vec![],
        1 => vec![vals[0]; k],
        n => (0..k)
            .map(|j| {
                let x = j as f64 / (k.max(2) - 1) as f64 * (n - 1) as f64;
                let i = (x.floor() as usize).min(n - 2);
                vals[i] + (vals[i + 1] - vals[i]) * (x - i as f64)
            })
            .collect(),
    }
}

/// a chart's top for its values: a tenth over the highest (at least 1 Mbps)
pub fn speed_top(vals: &[f64]) -> f64 {
    vals.iter().copied().fold(1.0, f64::max) * 1.1
}

impl SpeedLine {
    /// how far the move is (0..1, eased out)
    pub fn progress(&self) -> f64 {
        let t = self.since.map_or(1.0, |s| (s.elapsed().as_secs_f64() / SPEED_MOVE.as_secs_f64()).min(1.0));
        1.0 - (1.0 - t).powi(3)
    }

    pub fn moving(&self) -> bool {
        self.since.is_some_and(|s| s.elapsed() < SPEED_MOVE)
    }

    /// the values and the top as they stand now
    pub fn now(&self) -> (Vec<f64>, f64) {
        let e = self.progress();
        if e >= 1.0 || self.from.len() != self.to.len() {
            return (self.to.clone(), self.to_top);
        }
        let vals = self.from.iter().zip(&self.to).map(|(a, b)| a + (b - a) * e).collect();
        (vals, self.from_top + (self.to_top - self.from_top) * e)
    }

    /// Move to `vals` at `k` places; `smooth`: from where it stands (the first points and a new size: at once)
    pub fn aim(&mut self, vals: &[f64], k: usize, smooth: bool) {
        let to = speed_resample(vals, k);
        let top = speed_top(vals);
        let (now, now_top) = self.now();
        if smooth && now.len() == k && !to.is_empty() {
            (self.from, self.from_top, self.since) = (now, now_top, Some(std::time::Instant::now()));
        } else {
            (self.from, self.from_top, self.since) = (vec![], top, None);
        }
        (self.to, self.to_top) = (to, top);
    }

    /// the SVG path across a w x h box (y down), "" with nothing to draw
    pub fn path(&self, w: f64, h: f64) -> String {
        let (vals, top) = self.now();
        if vals.len() < 2 {
            return String::new();
        }
        let step = w / (vals.len() - 1) as f64;
        vals.iter()
            .enumerate()
            .map(|(i, v)| {
                let y = (h - v / top.max(0.001) * h).clamp(1.0, h - 1.0);
                format!("{} {:.1} {:.1}", if i == 0 { "M" } else { "L" }, i as f64 * step, y)
            })
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// The largest window side (physical px). The GPU renderer's surface can't be larger than its biggest
/// texture (16384 on Direct3D 12, and wgpu panics on a larger one), but Windows lets another program
/// resize the window up to 65535 px with SetWindowPos, which crashed the window.
pub const MAX_SIDE: i32 = 16384;

/// the largest size Windows (and winit, from the layout) allow, made no larger than `MAX_SIDE`
pub fn cap_max_track(max: (i32, i32)) -> (i32, i32) {
    let cap = |v: i32| if v <= 0 { MAX_SIDE } else { v.min(MAX_SIDE) };
    (cap(max.0), cap(max.1))
}

/// a new window size, made no larger than `MAX_SIDE`
pub fn cap_size(size: (i32, i32)) -> (i32, i32) {
    (size.0.min(MAX_SIDE), size.1.min(MAX_SIDE))
}

#[cfg(test)]
mod chart_tests {
    use super::*;

    #[test]
    fn speed_lines_span_the_whole_width() {
        // one point: flat across; more: the first and the last at the ends, straight between
        assert_eq!(speed_resample(&[], 5), Vec::<f64>::new());
        assert_eq!(speed_resample(&[3.0], 4), vec![3.0; 4]);
        assert_eq!(speed_resample(&[0.0, 10.0], 5), vec![0.0, 2.5, 5.0, 7.5, 10.0]);
        assert_eq!(speed_resample(&[1.0, 5.0, 3.0], 3), vec![1.0, 5.0, 3.0]);
        // the first aim is at once; the next moves from where the line stood and ends at the new shape
        let mut l = SpeedLine::default();
        l.aim(&[10.0], 8, true);
        assert!(!l.moving() && l.now().0 == vec![10.0; 8]);
        l.aim(&[10.0, 20.0], 8, true);
        assert!(l.moving() && l.from == vec![10.0; 8]);
        assert_eq!(l.to.last().copied(), Some(20.0));
        assert!((l.to_top - 22.0).abs() < 1e-9);
        l.since = Some(std::time::Instant::now() - SPEED_MOVE);
        assert_eq!(l.now(), (l.to.clone(), l.to_top));
        assert!(l.path(100.0, 50.0).starts_with("M 0.0 "));
        // a new size: at once
        l.aim(&[10.0, 20.0], 12, true);
        assert!(!l.moving() && l.to.len() == 12);
    }

    #[test]
    fn graph_tops_are_round() {
        assert_eq!(nice_top(1024.0), 1024.0);
        assert_eq!(nice_top(900.0), 1000.0);
        assert_eq!(nice_top(3.1 * 1024.0 * 1024.0), 4.0 * 1024.0 * 1024.0);
        assert_eq!(nice_top(1100.0 * 1024.0), 2.0 * 1024.0 * 1024.0);
        assert_eq!(axis_rate(250.0 * 1024.0), "250 KB/s");
        assert_eq!(axis_rate(2.5 * 1024.0 * 1024.0), "2.5 MB/s");
    }
}

#[cfg(test)]
mod max_size_tests {
    use super::{MAX_SIDE, cap_max_track, cap_size};

    #[test]
    fn window_never_outgrows_the_gpu_surface() {
        // Windows' own limit for a window moved by another program (it crashed the renderer at 65535)
        assert_eq!(cap_max_track((65535, 65535)), (MAX_SIDE, MAX_SIDE));
        // a smaller maximum (the screen, or the layout's) stays
        assert_eq!(cap_max_track((2576, 1456)), (2576, 1456));
        // none given: the cap
        assert_eq!(cap_max_track((0, -1)), (MAX_SIDE, MAX_SIDE));
        // a SetWindowPos height that was a window handle by mistake (4590222)
        assert_eq!(cap_size((1100, 4_590_222)), (1100, MAX_SIDE));
        assert_eq!(cap_size((1100, 1050)), (1100, 1050));
    }
}
