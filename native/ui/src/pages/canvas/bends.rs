//! The menus of a link's line: its shape and the points it bends at (`canvas::bends`), and the board's shape.

use gpui::WeakEntity;
use routedock_core::i18n::tr;

use super::{CanvasPage, act};
use crate::{
    canvas::geom::{P, Shape},
    ui::menu::MenuEntry,
};

fn name(shape: Shape) -> &'static str {
    match shape {
        Shape::Curve => "Curves",
        Shape::Square => "Right angles",
        Shape::Straight => "Straight lines",
    }
}

impl CanvasPage {
    /// The menu of link `id`, opened at `w` (world), or (`point`) on one of its points.
    pub(super) fn link_menu(&self, id: u32, point: Option<usize>, w: P, page: &WeakEntity<Self>) -> Vec<MenuEntry> {
        let Some(l) = self.board.link(id) else { return vec![] };
        let (own, any) = (l.shape, !l.points.is_empty());
        let shape = |shape: Option<Shape>, text: &str| {
            MenuEntry::item(tr(text), act(page.clone(), move |p| p.board.shape_link(id, shape))).checked(own == shape)
        };
        let shapes = [shape(None, "Same as the canvas")].into_iter().chain(Shape::ALL.map(|s| shape(Some(s), name(s))));
        let here = match point {
            Some(i) => MenuEntry::item(
                tr("Remove the bend point"),
                act(page.clone(), move |p| {
                    p.board.pick_link(id, Some(i));
                    p.board.delete_selected()
                }),
            )
            .icon("remove")
            .shortcut("Delete"),
            None => {
                MenuEntry::item(tr("Add a bend point"), act(page.clone(), move |p| p.board.add_bend(id, w))).icon("add")
            }
        };
        let delete = act(page.clone(), move |p| {
            p.board.pick_link(id, None);
            p.board.delete_selected()
        });
        let delete = MenuEntry::item(tr("Delete the link"), delete).icon("delete").danger();
        vec![
            here,
            MenuEntry::item(tr("Remove all bend points"), act(page.clone(), move |p| p.board.clear_bends(id)))
                .icon("close")
                .disabled(!any),
            MenuEntry::submenu(tr("Line shape"), shapes.collect()).icon("tune"),
            MenuEntry::Separator,
            // (on a point the key takes the point)
            if point.is_none() { delete.shortcut("Delete") } else { delete },
        ]
    }

    /// The board's shape, for the empty canvas's menu and the folded toolbar's.
    pub(super) fn shape_entry(&self, page: &WeakEntity<Self>) -> MenuEntry {
        let now = self.board.shape;
        let one = |s: Shape| {
            MenuEntry::item(tr(name(s)), act(page.clone(), move |p| p.board.shape_board(s))).checked(now == s)
        };
        MenuEntry::submenu(tr("Line shape"), Shape::ALL.map(one).into()).icon("tune")
    }
}
