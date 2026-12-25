//! The block editor as an M3 side sheet: the core's form (`model`) as fields — text fields, switches,
//! drop-down choices, buttons, list rows, read-only text and headings — with Cancel / Save at the bottom. The core
//! keeps the draft: what is typed goes along with every command and the form comes back with it applied.
//!
//! It is on the right of a wide window, the whole window on a narrow one (the owner places it). Escape closes it
//! when nothing is unsaved; Cancel always does (the changes are dropped).

use std::{cell::Cell, collections::HashMap, rc::Rc};

use gpui::{
    App, AppContext, Bounds, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, ParentElement, Pixels,
    Point, Render, Role, ScrollHandle, SharedString, Styled, Subscription, Window, anchored, canvas, deferred, div,
    prelude::*, px,
};
use routedock_core::i18n::tr;
use serde_json::{Value, json};

use super::{
    model::{Draft, Field, FieldKind, Form, WindowSide, window_side},
    picker_dialog::{PickerDialog, PickerDone},
};
use crate::{
    panel::link::Sender,
    theme::{ColorRoles, Theme, shape, typescale},
    ui::{
        Button, ButtonStyle, Icon, IconButton, ListItem, StyledExt, cut, elevation, focus,
        menu::{ContextMenu, MenuEntry},
        select::Select,
        switch::Switch,
        text_field::{TextChanged, TextField},
    },
};

/// The sheet is done (saved or closed): its owner takes it away.
pub struct SheetClosed;

pub struct EditorSheet {
    draft: Draft,
    core: Sender,
    focus: FocusHandle,
    scroll: ScrollHandle,
    /// the text fields, by field key (kept over the form coming again, so typing goes on)
    inputs: HashMap<String, (Entity<TextField>, Subscription)>,
    /// an open choice: its menu and where, and whose (the field's key)
    menu: Option<(Entity<ContextMenu>, Point<Pixels>, Subscription)>,
    menu_for: String,
    /// where the buttons with a menu were last drawn, by field key
    menu_places: HashMap<String, Rc<Cell<Option<Bounds<Pixels>>>>>,
    /// the focus to give back when it closes
    focus_before: Option<FocusHandle>,
    /// the program picker a "Choose..." button opened, and whether it is going
    picker: Option<(Entity<PickerDialog>, Subscription)>,
    picker_closing: bool,
}

impl EventEmitter<SheetClosed> for EditorSheet {}

impl Focusable for EditorSheet {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl EditorSheet {
    pub fn new(form: Form, core: Sender, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        let focus_before = window.focused(cx);
        // (after the event that opened it)
        let f = focus.clone();
        window.defer(cx, move |window, cx| window.focus(&f, cx));
        Self {
            draft: Draft::new(form),
            core,
            focus,
            scroll: ScrollHandle::new(),
            inputs: HashMap::new(),
            menu: None,
            menu_for: String::new(),
            menu_places: HashMap::new(),
            focus_before,
            picker: None,
            picker_closing: false,
        }
    }

    /// The core sent the form again (after a preview, an action, or another block's "edit").
    pub fn update(&mut self, form: Form, cx: &mut Context<Self>) {
        if form.id != self.draft.form.id {
            self.inputs.clear();
        }
        self.draft.update(form);
        cx.notify();
    }

    /// The app lock's question about its last command was given up.
    pub fn refused(&mut self) {
        self.draft.refused();
    }

    /// What the core says is wrong with the save.
    pub fn errors(&mut self, errors: Vec<String>, cx: &mut Context<Self>) {
        self.draft.errors = errors;
        cx.notify();
    }

    pub fn block(&self) -> &str {
        &self.draft.form.id
    }

    /// Whether it has changes that are not saved.
    pub fn dirty(&self) -> bool {
        self.draft.dirty()
    }

    /// Closes it (the core drops its draft) and gives the focus back.
    pub fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.core.send(&Draft::close());
        self.done(window, cx);
    }

    /// Saved: the core closed the draft itself.
    pub fn done(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(f) = self.focus_before.take() {
            window.focus(&f, cx);
        }
        cx.emit(SheetClosed);
    }

    fn set(&mut self, key: &str, value: Value, cx: &mut Context<Self>) {
        if let Some(msg) = self.draft.set(key, value) {
            self.core.send(&msg);
        }
        cx.notify();
    }

    fn press(&mut self, action: &str, window: &mut Window, cx: &mut Context<Self>) {
        match window_side(action) {
            Some(WindowSide::Pick(field)) => return self.open_picker(&field, window, cx),
            Some(WindowSide::Browse(field)) => return self.browse(field, cx),
            Some(WindowSide::WgImport) => return self.wg_import(cx),
            Some(WindowSide::Unknown) => return,
            None => {}
        }
        let clipboard = (action == "link.paste").then(|| cx.read_from_clipboard().and_then(|i| i.text())).flatten();
        self.core.send(&self.draft.action(action, clipboard));
    }

    /// Whether its program picker is open.
    pub fn picking(&self) -> bool {
        self.picker.is_some()
    }

    /// The program picker for `field`.
    pub fn open_picker(&mut self, field: &str, window: &mut Window, cx: &mut Context<Self>) {
        let text = self
            .inputs
            .get(field)
            .map(|(e, _)| e.read(cx).text().to_string())
            .unwrap_or_else(|| self.draft.text(field));
        let field_key = field.to_string();
        let dialog = cx.new(|cx| PickerDialog::new(field, &text, window, cx));
        let sub = cx.subscribe_in(&dialog, window, move |this, d, ev: &PickerDone, window, cx| {
            if let Some(text) = &ev.0 {
                let msg = this.draft.preview_with(&field_key, text);
                this.core.send(&msg);
                if let Some((input, _)) = this.inputs.get(&field_key) {
                    input.update(cx, |f, cx| f.set_text(text, cx));
                }
            }
            // (it fades away, then goes)
            d.update(cx, |d, cx| d.hide(cx));
            this.picker_closing = true;
            window.focus(&this.focus, cx);
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(crate::ui::motion::EXIT).await;
                let _ = this.update(cx, |this, cx| {
                    if this.picker_closing {
                        this.picker = None;
                        this.picker_closing = false;
                        cx.notify();
                    }
                });
            })
            .detach();
            cx.notify();
        });
        self.picker = Some((dialog, sub));
        self.picker_closing = false;
        cx.notify();
    }

    /// "Browse": a file's path into `field`
    fn browse(&mut self, field: String, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr("Choose file").into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let path = path.to_string_lossy().into_owned();
            let _ = this.update(cx, |this, cx| {
                let msg = this.draft.preview_with(&field, &path);
                this.core.send(&msg);
                if let Some((input, _)) = this.inputs.get(&field) {
                    input.update(cx, |f, cx| f.set_text(&path, cx));
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// "Import": a WireGuard file's text and name to the core (read on a background thread)
    fn wg_import(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr("Choose file").into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let read = cx
                .background_executor()
                .spawn(async move { std::fs::read(&path).map(|b| String::from_utf8_lossy(&b).into_owned()) })
                .await;
            let _ = this.update(cx, |this, cx| {
                match read {
                    Ok(text) => {
                        let msg = this.draft.wg_import(&text, &name);
                        this.core.send(&msg);
                    }
                    Err(e) => this.draft.errors = vec![format!("{}: {e}", tr("Cannot import"))],
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Ctrl+S.
    pub fn save_now(&mut self, cx: &mut Context<Self>) {
        if self.draft.dirty() && self.picker.is_none() {
            self.save(cx);
        }
    }

    pub fn save(&mut self, cx: &mut Context<Self>) {
        self.draft.errors.clear();
        self.core.send(&self.draft.save());
        cx.notify();
    }

    /// The text field for `f`, made the first time, its text kept in step with the form unless it is being typed in.
    fn input(&mut self, f: &Field, window: &Window, cx: &mut Context<Self>) -> Entity<TextField> {
        let key = f.key.clone();
        let input = match self.inputs.get(&key) {
            Some((e, _)) => e.clone(),
            None => {
                let e = cx.new(|cx| TextField::new(f.label.clone(), cx));
                let k = key.clone();
                let sub = cx.subscribe(&e, move |this, _, ev: &TextChanged, cx| this.set(&k, json!(ev.0), cx));
                self.inputs.insert(key.clone(), (e.clone(), sub));
                e
            }
        };
        let text = self.draft.text(&key);
        let (label, desc) = (f.label.clone(), f.desc.clone());
        let range = match f.kind {
            FieldKind::Int { min, max } => Some(format!("{min}–{max}")),
            _ => None,
        };
        let secret = f.kind == FieldKind::Secret;
        input.update(cx, |t, cx| {
            t.set_label(label);
            t.set_secret(secret);
            let help = match (desc.is_empty(), range) {
                (true, None) => None,
                (true, Some(r)) => Some(r),
                (false, None) => Some(desc),
                (false, Some(r)) => Some(format!("{desc} ({r})")),
            };
            t.set_supporting(help.map(SharedString::from), false);
            if !t.is_focused(window) {
                t.set_text(&text, cx);
            }
        });
        input
    }

    /// A choice's options in a menu below where it was pressed.
    fn open_choice(&mut self, key: &str, field: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let at = crate::ui::select::menu_at(&field);
        let (options, acts) = match self.draft.field(key).map(|f| f.kind.clone()) {
            Some(FieldKind::Choice(options)) => (options, false),
            Some(FieldKind::Menu(options)) => (options, true),
            _ => return,
        };
        let now = self.draft.chosen(key).map(|c| c.value.clone());
        let page = cx.entity().downgrade();
        let entries: Vec<MenuEntry> = options
            .iter()
            .map(|o| {
                if o.caption {
                    return MenuEntry::caption(o.label.clone());
                }
                let (page, key, value) = (page.clone(), key.to_string(), o.value.clone());
                MenuEntry::item(o.label.clone(), move |window, cx| {
                    let _ = page.update(cx, |s, cx| match acts {
                        true => s.press(&value, window, cx),
                        false => s.set(&key, json!(value), cx),
                    });
                })
                .checked(now.as_deref() == Some(o.value.as_str()))
            })
            .collect();
        let current = options.iter().position(|o| !o.caption && now.as_deref() == Some(o.value.as_str()));
        let height = (f32::from(window.viewport_size().height) - f32::from(at.y) - 16.0).max(200.0);
        let menu = cx.new(|cx| {
            let m = ContextMenu::new(entries, window, cx).max_height(px(height.min(480.))).min_width(field.size.width);
            match current {
                Some(i) => m.highlight(i),
                None => m,
            }
        });
        let sub = cx.subscribe_in(&menu, window, |this, _, _: &gpui::DismissEvent, window, cx| {
            this.menu = None;
            window.focus(&this.focus, cx);
            cx.notify();
        });
        self.menu = Some((menu, at, sub));
        self.menu_for = key.to_string();
        cx.notify();
    }

    fn field(&mut self, i: usize, f: &Field, window: &Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let c = *Theme::colors(cx);
        let key = f.key.clone();
        let id = |part: &str| SharedString::from(format!("ed-{part}-{i}"));
        match &f.kind {
            FieldKind::Heading => div()
                .id(id("heading"))
                .pt(px(8.))
                .type_style(typescale::TITLE_SMALL)
                .text_color(c.primary)
                .role(Role::Heading)
                .child(f.label.clone())
                .when(!f.desc.is_empty(), |d| d.child(said(&f.desc, f.tone, 0., &c)))
                .into_any_element(),
            FieldKind::Caption => div()
                .type_style(typescale::LABEL_LARGE)
                .text_color(c.on_surface_variant)
                .child(f.label.clone())
                .into_any_element(),
            FieldKind::Text if !f.buttons.is_empty() => {
                let input = self.input(f, window, cx);
                let buttons = f.buttons.iter().enumerate().map(|(j, (action, label))| {
                    let icon = action_icon(action).unwrap_or("more_vert");
                    let action = action.clone();
                    IconButton::new(id(&format!("beside-{j}")), icon, label.clone())
                        .on_click(cx.listener(move |this, _, window, cx| this.press(&action, window, cx)))
                });
                div()
                    .flex()
                    .items_start()
                    .gap(px(4.))
                    .child(div().flex_1().min_w_0().child(input))
                    // (beside the field's box, not its supporting text)
                    .child(div().h(px(56.)).flex().flex_none().items_center().children(buttons))
                    .into_any_element()
            }
            FieldKind::Menu(_) => {
                let place = self.menu_places.entry(key.clone()).or_default().clone();
                let slot = place.clone();
                div()
                    .flex()
                    .child(
                        div()
                            .relative()
                            .child(canvas(move |b, _, _| slot.set(Some(b)), |_, _, _, _| {}).absolute().size_full())
                            .child(
                                Button::new(id("menu"), f.label.clone())
                                    .icon("add")
                                    .style(ButtonStyle::Tonal)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        if let Some(b) = place.get() {
                                            this.open_choice(&key, b, window, cx);
                                        }
                                    })),
                            ),
                    )
                    .into_any_element()
            }
            FieldKind::Text | FieldKind::Secret | FieldKind::Int { .. } => {
                div().w_full().child(self.input(f, window, cx)).into_any_element()
            }
            FieldKind::Bool => {
                let on = self.draft.value(&key) == Value::Bool(true);
                div()
                    .flex()
                    .items_center()
                    .gap(px(16.))
                    .min_h(px(56.))
                    .child(label_and_desc(f, &c))
                    .child(
                        Switch::new(id("switch"), f.label.clone(), on)
                            .on_toggle(cx.listener(move |this, on: &bool, _, cx| this.set(&key, json!(*on), cx))),
                    )
                    .into_any_element()
            }
            FieldKind::Choice(_) => {
                let shown = self.draft.chosen(&key).map(|o| o.label.clone()).unwrap_or_default();
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        Select::new(id("choice"), f.label.clone(), shown)
                            .open(self.menu.is_some() && self.menu_for == key)
                            .on_open(cx.listener({
                                let key = key.clone();
                                move |this, b: &Bounds<Pixels>, window, cx| this.open_choice(&key, *b, window, cx)
                            })),
                    )
                    .when(!f.desc.is_empty(), |d| d.child(supporting(&f.desc, f.tone, &c)))
                    .into_any_element()
            }
            FieldKind::Button => {
                let not_here = window_side(&key) == Some(WindowSide::Unknown);
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(px(4.))
                    .child(
                        Button::new(id("button"), f.label.clone())
                            .style(ButtonStyle::Outlined)
                            .disabled(f.busy || not_here)
                            .on_click(cx.listener(move |this, _, window, cx| this.press(&key, window, cx))),
                    )
                    .when(not_here, |d| d.child(said(&tr("Not available in this window yet"), None, 0., &c)))
                    .when(!f.desc.is_empty(), |d| d.child(said(&f.desc, f.tone, 0., &c)))
                    .into_any_element()
            }
            FieldKind::Item(buttons) => {
                let value = f.text();
                let line = [f.desc.as_str(), value.as_str()].into_iter().filter(|s| !s.is_empty());
                let line = line.collect::<Vec<_>>().join(" · ");
                ListItem::new(id("row"), f.label.clone())
                    .segment(c.surface_container, true, true)
                    .when(!line.is_empty(), |r| r.supporting(line))
                    // (nothing to press: a note, whole)
                    .when(buttons.is_empty(), |r| r.wrap())
                    .actions(buttons.iter().enumerate().map(|(j, (action, label))| {
                        let action = action.clone();
                        let icon = action_icon(&action);
                        let b = Button::new(id(&format!("item-{j}")), label.clone())
                            .style(ButtonStyle::Text)
                            .disabled(window_side(&action) == Some(WindowSide::Unknown))
                            .on_click(cx.listener(move |this, _, window, cx| this.press(&action, window, cx)));
                        match icon {
                            Some(i) => b.icon(i),
                            None => b,
                        }
                    }))
                    .into_any_element()
            }
            FieldKind::Info => div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(div().type_style(typescale::BODY_SMALL).text_color(c.on_surface_variant).child(f.label.clone()))
                .child(div().type_style(typescale::BODY_MEDIUM).text_color(c.on_surface).child(f.text()))
                .when(!f.desc.is_empty(), |d| d.child(said(&f.desc, f.tone, 0., &c)))
                .into_any_element(),
        }
    }
}

/// The icon of a list row's button, by the word in its action that says what it does ("wgdev.save.0"); None: one
/// that is not known here, which keeps its name.
fn action_icon(action: &str) -> Option<&'static str> {
    action.split('.').find_map(|word| {
        Some(match word {
            "up" => "arrow_upward",
            "down" => "arrow_downward",
            "conf" => "content_copy",
            "qr" => "qr_code",
            "save" => "save",
            "del" => "delete",
            "pick" => "search",
            _ => return None,
        })
    })
}

/// a row's label and its description (a switch's)
fn label_and_desc(f: &Field, c: &ColorRoles) -> impl IntoElement + use<> {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w(px(0.))
        .child(div().type_style(typescale::BODY_LARGE).text_color(c.on_surface).child(f.label.clone()))
        .when(!f.desc.is_empty(), |d| d.child(said(&f.desc, f.tone, 0., c)))
}

/// the text under a field, in its tone (a probe's result: good, warning, bad)
/// (in line with the text in a field)
fn supporting(text: &str, tone: Option<i64>, c: &ColorRoles) -> impl IntoElement + use<> {
    said(text, tone, 16., c)
}

fn said(text: &str, tone: Option<i64>, inset: f32, c: &ColorRoles) -> impl IntoElement + use<> {
    let color = match tone {
        Some(1) => c.primary,
        Some(2) => c.tertiary,
        Some(3) => c.error,
        _ => c.on_surface_variant,
    };
    div().px(px(inset)).type_style(typescale::BODY_SMALL).text_color(color).child(text.to_string())
}

impl Render for EditorSheet {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *Theme::colors(cx);
        let fields: Vec<Field> = self.draft.form.fields.iter().filter(|f| f.visible).cloned().collect();
        let rows: Vec<_> = fields.iter().enumerate().map(|(i, f)| self.field(i, f, window, cx)).collect();
        let width = f32::from(window.viewport_size().width);
        let whole = crate::layout::SizeClass::of(width).nav() == crate::layout::NavKind::Modal;
        let dirty = self.draft.dirty();
        let title = self.draft.form.title.clone();
        div()
            .id("editor-sheet")
            .role(Role::Dialog)
            .aria_label(SharedString::from(title.clone()))
            // (over all of the content, Tab stays in it as in a dialog)
            .map(|d| if whole { focus::trap(d, &self.focus) } else { d.track_focus(&self.focus) })
            .occlude()
            .on_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, window, cx| {
                if e.keystroke.key == "escape" && this.menu.is_none() && this.picker.is_none() && !this.draft.dirty() {
                    cx.stop_propagation();
                    this.close(window, cx);
                }
            }))
            .size_full()
            .flex()
            .flex_col()
            .bg(c.surface_container_low)
            // (over the content: round towards it, unless it is the whole of it)
            .when(!whole, |d| d.rounded_l(shape::LARGE))
            .shadow(elevation(&c, 1))
            .child(
                // the headline and the close button
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .h(px(72.))
                    .pl(px(24.))
                    .pr(px(12.))
                    .flex_none()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .type_style(typescale::TITLE_LARGE)
                            .text_color(c.on_surface_variant)
                            .child(cut("editor-title", title)),
                    )
                    .child(
                        crate::ui::IconButton::new("editor-close", "close", tr("Close"))
                            .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
                    ),
            )
            .child(
                div()
                    .id("editor-fields")
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(div().flex().flex_col().gap(px(20.)).px(px(24.)).pt(px(12.)).pb(px(24.)).children(rows)),
            )
            .child(crate::ui::scrollbar::over("editor-fields", &self.scroll).behind(c.surface_container_low))
            .when(!self.draft.errors.is_empty(), |d| {
                // (rises in again when what is wrong changes)
                let key = self.draft.errors.join("\n");
                d.child(crate::ui::motion::changed(
                    div()
                        .id("editor-errors")
                        .role(Role::Alert)
                        .flex()
                        .gap(px(12.))
                        .mx(px(24.))
                        .mb(px(8.))
                        .p(px(12.))
                        .rounded(shape::MEDIUM)
                        .bg(c.error_container)
                        .text_color(c.on_error_container)
                        .type_style(typescale::BODY_MEDIUM)
                        .child(Icon::new("warning").size(px(20.)).color(c.on_error_container))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w(px(0.))
                                .gap(px(4.))
                                .children(self.draft.errors.clone()),
                        ),
                    "editor-errors-in",
                    &key,
                ))
            })
            .child(
                div()
                    .flex()
                    .flex_none()
                    .gap(px(8.))
                    .px(px(24.))
                    .pt(px(16.))
                    .pb(px(24.))
                    .child(
                        Button::new("editor-save", tr("Save"))
                            .icon("save")
                            .disabled(!dirty)
                            .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                    )
                    .child(
                        Button::new("editor-cancel", tr("Cancel"))
                            .style(ButtonStyle::Outlined)
                            .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
                    ),
            )
            .when_some(self.menu.as_ref(), |d, (menu, at, _)| {
                d.child(
                    deferred(anchored().position(*at).snap_to_window_with_margin(px(8.)).child(menu.clone()))
                        .priority(1),
                )
            })
            .when_some(self.picker.as_ref(), |d, (p, _)| d.child(p.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_s_buttons_have_icons_by_what_they_do() {
        for (action, icon) in [
            ("wgdev.save.0", Some("save")),
            ("dns.rules.up.1", Some("arrow_upward")),
            ("lane.del.inputs.2", Some("delete")),
            ("rule.cond.del.0.port", Some("delete")),
            ("ui.pick.rules.0.match.process_name", Some("search")),
            ("wgdev.renew.0", None),
        ] {
            assert_eq!(action_icon(action), icon, "{action}");
        }
    }
}
