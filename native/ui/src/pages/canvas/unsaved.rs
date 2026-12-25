//! What another block's settings or a menu wait for: the editor beside the canvas has changes that are not saved,
//! so the window asks about them first (the question it asks before another page), and what was wanted comes after.

use gpui::{Context, Entity, WeakEntity, Window};

use super::CanvasPage;
use crate::form::sheet::EditorSheet;

/// Something on the canvas waits for the answer about the editor's changes.
pub struct Waits;

impl gpui::EventEmitter<Waits> for CanvasPage {}

pub(super) type Then = Box<dyn FnOnce(&mut CanvasPage, &mut Window, &mut Context<CanvasPage>)>;

impl CanvasPage {
    /// The editor beside the canvas (None: it has gone, or is going).
    pub fn beside(&mut self, editor: Option<&Entity<EditorSheet>>) {
        self.editor = editor.map(Entity::downgrade);
    }

    fn unsaved(&self, cx: &Context<Self>) -> Option<Entity<EditorSheet>> {
        self.editor.as_ref().and_then(WeakEntity::upgrade).filter(|e| e.read(cx).dirty())
    }

    /// Whether the editor has unsaved changes to the block `key` ("id", or "id/out").
    pub(super) fn changing(&self, key: &str, cx: &Context<Self>) -> bool {
        self.unsaved(cx).is_some_and(|e| e.read(cx).block() == key.strip_suffix("/out").unwrap_or(key))
    }

    /// Does `then`: now, or once the editor's unsaved changes are saved or given up. (By then the board may have
    /// come anew with other block numbers: `then` looks for its block itself.)
    pub(super) fn after_unsaved(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if self.unsaved(cx).is_none() {
            return then(self, window, cx);
        }
        self.waiting = Some(Box::new(then));
        cx.emit(Waits);
    }

    /// The question was answered: what waited is done (`go`), or forgotten.
    pub fn answered(&mut self, go: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(then) = self.waiting.take().filter(|_| go) {
            then(self, window, cx);
            cx.notify();
        }
    }

    #[cfg(test)]
    pub fn open_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.board.nodes.iter().find(|n| n.key == key).unwrap().id;
        self.open_block(id, window, cx);
        self.flush();
    }

    #[cfg(test)]
    pub fn menu_open(&self) -> bool {
        self.menu.is_some()
    }
}
