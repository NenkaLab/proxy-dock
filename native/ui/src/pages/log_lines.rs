//! How the log's lines scroll, in both ways they are shown: each on one line, all as high (scrolled sideways to a
//! long one's end), or wrapped, each as high as it needs.

use gpui::{
    Bounds, ListAlignment, ListOffset, ListState, Pixels, ScrollHandle, ScrollStrategy, UniformListScrollHandle, point,
    px,
};

use crate::ui::scrollbar::Scrolls;

pub struct Lines {
    wrap: bool,
    pub plain: UniformListScrollHandle,
    /// (kept up only while they are wrapped)
    pub wrapped: ListState,
    /// one line's height
    line: Pixels,
    /// how wide they were wrapped
    width: Pixels,
}

impl Lines {
    pub fn new() -> Self {
        let wrapped = ListState::new(0, ListAlignment::Top, px(200.));
        Self { wrap: false, plain: UniformListScrollHandle::new(), wrapped, line: px(20.), width: px(0.) }
    }

    pub fn wrap(&self) -> bool {
        self.wrap
    }

    pub fn base(&self) -> ScrollHandle {
        self.plain.0.borrow().base_handle.clone()
    }

    pub fn scrolls(&self) -> Scrolls {
        if self.wrap { (&self.wrapped).into() } else { (&self.base()).into() }
    }

    /// How they are to be shown now, `n` of them; the line at the top stays there.
    pub fn show(&mut self, wrap: bool, line: Pixels, n: usize) {
        if self.line != line {
            self.line = line;
            self.wrapped.remeasure();
        }
        if self.wrap == wrap {
            let width = self.wrapped.viewport_bounds().size.width;
            if wrap && self.width != width {
                // (wrapped anew at another width: GPUI forgets how high those out of view may be)
                self.width = width;
                let end = self.at_end();
                self.guess();
                if end {
                    self.to_end();
                }
            }
            return;
        }
        let (end, top) = (self.at_end(), self.top());
        self.wrap = wrap;
        if wrap {
            self.wrapped.reset_with_uniform_height(n, line);
            self.wrapped.scroll_to(ListOffset { item_ix: top, offset_in_item: px(0.) });
        } else {
            self.plain.scroll_to_item(top, ScrollStrategy::Top);
        }
        if end {
            self.to_end();
        }
    }

    /// Lines not measured yet count as one line high, for the scrollbar.
    fn guess(&self) {
        let _ = self.wrapped.clone().with_uniform_item_height(self.line);
    }

    /// the first line in view
    fn top(&self) -> usize {
        if self.wrap {
            return self.wrapped.logical_scroll_top().item_ix;
        }
        (-self.base().offset().y / self.line).max(0.) as usize
    }

    /// The last line is in view (or all of them).
    pub fn at_end(&self) -> bool {
        if !self.wrap {
            let base = self.base();
            return base.max_offset().y + base.offset().y < px(4.);
        }
        let (n, view) = (self.wrapped.item_count(), self.wrapped.viewport_bounds());
        n == 0
            || self.wrapped.logical_scroll_top().item_ix >= n
            || self.wrapped.bounds_for_item(n - 1).is_some_and(|b| b.bottom() < view.bottom() + px(4.))
    }

    pub fn to_end(&self) {
        if self.wrap { self.wrapped.scroll_to_end() } else { self.plain.scroll_to_bottom() }
    }

    /// They are others now, `n` of them: at the newest.
    pub fn reset(&self, n: usize) {
        if self.wrap {
            self.wrapped.reset_with_uniform_height(n, self.line);
        }
        self.to_end();
    }

    /// `gone` went at the top and there are `n` now, the new ones at the end: what is being read stays in place.
    pub fn changed(&self, gone: usize, n: usize) {
        if self.wrap {
            self.wrapped.splice(0..gone.min(self.wrapped.item_count()), 0);
            let old = self.wrapped.item_count();
            self.wrapped.splice(old.min(n)..old, n.saturating_sub(old));
            self.guess();
        } else if gone > 0 {
            let base = self.base();
            let at = base.offset();
            base.set_offset(point(at.x, (at.y + self.line * gone as f32).min(px(0.))));
        }
    }

    /// Brings line `i` into view.
    pub fn reveal(&self, i: usize) {
        if !self.wrap {
            self.plain.scroll_to_item(i, ScrollStrategy::Nearest);
        } else if i + 1 >= self.wrapped.item_count() {
            self.wrapped.scroll_to_end();
        } else if i <= self.top() || self.wrapped.bounds_for_item(i).is_some() {
            self.wrapped.scroll_to_reveal_item(i);
        } else {
            // (how high those before it are is not known yet: it goes to the top)
            self.wrapped.scroll_to(ListOffset { item_ix: i, offset_in_item: px(0.) });
        }
    }

    /// How many lines a page is.
    pub fn page(&self) -> usize {
        let view = self.view();
        let whole = if self.wrap {
            let inside = |i: &usize| self.wrapped.bounds_for_item(*i).is_some_and(|b| b.bottom() <= view.bottom());
            (self.top()..self.wrapped.item_count()).take_while(inside).count()
        } else {
            (view.size.height / self.line) as usize
        };
        whole.saturating_sub(1).max(1)
    }

    pub fn view(&self) -> Bounds<Pixels> {
        if self.wrap { self.wrapped.viewport_bounds() } else { self.base().bounds() }
    }

    /// Where line `i` ends, within what is in view (it may still have to be scrolled to).
    pub fn under(&self, i: usize) -> Pixels {
        let view = self.view();
        let y = if self.wrap {
            self.wrapped.bounds_for_item(i).map_or(view.bottom(), |b| b.bottom())
        } else {
            view.top() + self.line * (i + 1) as f32 + self.base().offset().y
        };
        y.clamp(view.top(), view.bottom())
    }

    /// To the left (less than 0) or the right.
    pub fn sideways(&self, by: Pixels) {
        if !self.wrap {
            let base = self.base();
            let at = base.offset();
            base.set_offset(point((at.x - by).clamp(-base.max_offset().x, px(0.)), at.y));
        }
    }
}
