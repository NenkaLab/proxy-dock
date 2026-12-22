//! The block editor as an M3 side sheet: the core's form (`model`) as fields — outlined text fields, switches,
//! drop-down choices, buttons, list rows, read-only text and headings — with Cancel / Save at the bottom. The core
//! keeps the draft: what is typed goes along with every command and the form comes back with it applied.
//!
//! It is on the right of a wide window, the whole window on a narrow one (the owner places it). Escape closes it
//! when nothing is unsaved; Cancel always does (the changes are dropped).

use std::collections::HashMap;

use gpui::{
    App, AppContext, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, ParentElement,
    Pixels, Point, Render, Role, ScrollHandle, SharedString, Styled, Subscription, Window, anchored, deferred, div,
    prelude::*, px,
};
use proxydock_core::i18n::tr;
use serde_json::{Value, json};

use super::{
    model::{Draft, Field, FieldKind, Form, WindowSide, window_side},
    picker_dialog::{PickerDialog, PickerDone},
};
use crate::{
    panel::link::Sender,
    theme::{ColorRoles, Theme, shape, typescale},
    ui::{
        Button, ButtonStyle, Icon, StyledExt, elevation,
        menu::{ContextMenu, MenuEntry},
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
    /// an open choice: its menu and where
    menu: Option<(Entity<ContextMenu>, Point<Pixels>, Subscription)>,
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

    /// What the core says is wrong with the save.
    pub fn errors(&mut self, errors: Vec<String>, cx: &mut Context<Self>) {
        self.draft.errors = errors;
        cx.notify();
    }

    pub fn block(&self) -> &str {
        &self.draft.form.id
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

    fn open_picker(&mut self, field: &str, window: &mut Window, cx: &mut Context<Self>) {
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

    fn save(&mut self, cx: &mut Context<Self>) {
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
        let behind = Theme::colors(cx).surface_container_low;
        input.update(cx, |t, cx| {
            t.set_label(label);
            t.set_behind(behind);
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
    fn open_choice(&mut self, key: &str, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(FieldKind::Choice(options)) = self.draft.field(key).map(|f| f.kind.clone()) else { return };
        let now = self.draft.chosen(key).map(|c| c.value.clone());
        let page = cx.entity().downgrade();
        let entries: Vec<MenuEntry> = options
            .iter()
            .map(|o| {
                if o.caption {
                    return MenuEntry::item(o.label.clone(), |_, _| {}).disabled(true);
                }
                let (page, key, value) = (page.clone(), key.to_string(), o.value.clone());
                MenuEntry::item(o.label.clone(), move |_, cx| {
                    let _ = page.update(cx, |s, cx| s.set(&key, json!(value), cx));
                })
                .checked(now.as_deref() == Some(o.value.as_str()))
            })
            .collect();
        let current = options.iter().position(|o| !o.caption && now.as_deref() == Some(o.value.as_str()));
        let height = (f32::from(window.viewport_size().height) - f32::from(at.y) - 16.0).max(200.0);
        let menu = cx.new(|cx| {
            let m = ContextMenu::new(entries, window, cx).max_height(px(height.min(480.)));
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
                .into_any_element(),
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
                        div()
                            .id(id("choice"))
                            .role(Role::ComboBox)
                            .aria_label(SharedString::from(f.label.clone()))
                            .aria_value(SharedString::from(shown.clone()))
                            .tab_stop(true)
                            .cursor_pointer()
                            .relative()
                            .flex()
                            .items_center()
                            .h(px(56.))
                            .px(px(16.))
                            .rounded(shape::EXTRA_SMALL)
                            .border_1()
                            .border_color(c.outline)
                            .hover(|s| s.border_color(c.on_surface))
                            .type_style(typescale::BODY_LARGE)
                            .text_color(c.on_surface)
                            .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                                this.open_choice(&key, e.position(), window, cx)
                            }))
                            .child(div().flex_1().whitespace_nowrap().overflow_hidden().text_ellipsis().child(shown))
                            .child(Icon::new("arrow_drop_down").size(px(24.)).color(c.on_surface_variant))
                            // the label on the border, as an outlined field's
                            .when(!f.label.is_empty(), |d| {
                                d.child(
                                    div()
                                        .absolute()
                                        .top(px(-9.))
                                        .left(px(12.))
                                        .px(px(4.))
                                        .bg(c.surface_container_low)
                                        .type_style(typescale::BODY_SMALL)
                                        .text_color(c.on_surface_variant)
                                        .child(f.label.clone()),
                                )
                            }),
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
                    .when(not_here, |d| d.child(supporting("이 창에서는 아직 안 됩니다", None, &c)))
                    .when(!f.desc.is_empty(), |d| d.child(supporting(&f.desc, f.tone, &c)))
                    .into_any_element()
            }
            FieldKind::Item(buttons) => {
                let value = f.text();
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .min_h(px(56.))
                    .py(px(4.))
                    .pl(px(16.))
                    .pr(px(4.))
                    .rounded(shape::MEDIUM)
                    .bg(c.surface_container)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w(px(0.))
                            .child(
                                div().type_style(typescale::BODY_LARGE).text_color(c.on_surface).child(f.label.clone()),
                            )
                            .when(!f.desc.is_empty() || !value.is_empty(), |d| {
                                let line = [f.desc.as_str(), value.as_str()]
                                    .into_iter()
                                    .filter(|s| !s.is_empty())
                                    .collect::<Vec<_>>()
                                    .join(" · ");
                                d.child(
                                    div()
                                        .type_style(typescale::BODY_SMALL)
                                        .text_color(c.on_surface_variant)
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .child(line),
                                )
                            }),
                    )
                    .children(buttons.iter().enumerate().map(|(j, (action, label))| {
                        let action = action.clone();
                        let icon = if action.contains(".up.") {
                            Some("arrow_upward")
                        } else if action.contains(".down.") {
                            Some("arrow_downward")
                        } else {
                            None
                        };
                        let b = Button::new(id(&format!("item-{j}")), label.clone())
                            .style(ButtonStyle::Text)
                            .disabled(window_side(&action) == Some(WindowSide::Unknown))
                            .on_click(cx.listener(move |this, _, window, cx| this.press(&action, window, cx)));
                        match icon {
                            Some(i) => b.icon(i).icon_only(true),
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
                .when(!f.desc.is_empty(), |d| d.child(supporting(&f.desc, f.tone, &c)))
                .into_any_element(),
        }
    }
}

/// a row's label and its description (a switch's)
fn label_and_desc(f: &Field, c: &ColorRoles) -> impl IntoElement + use<> {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w(px(0.))
        .child(div().type_style(typescale::BODY_LARGE).text_color(c.on_surface).child(f.label.clone()))
        .when(!f.desc.is_empty(), |d| d.child(supporting(&f.desc, f.tone, c)))
}

/// the text under a field, in its tone (a probe's result: good, warning, bad)
fn supporting(text: &str, tone: Option<i64>, c: &ColorRoles) -> impl IntoElement + use<> {
    let color = match tone {
        Some(1) => c.primary,
        Some(2) => c.tertiary,
        Some(3) => c.error,
        _ => c.on_surface_variant,
    };
    div().px(px(4.)).type_style(typescale::BODY_SMALL).text_color(color).child(text.to_string())
}

impl Render for EditorSheet {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *Theme::colors(cx);
        let fields: Vec<Field> = self.draft.form.fields.iter().filter(|f| f.visible).cloned().collect();
        let rows: Vec<_> = fields.iter().enumerate().map(|(i, f)| self.field(i, f, window, cx)).collect();
        let dirty = self.draft.dirty();
        let title = self.draft.form.title.clone();
        div()
            .id("editor-sheet")
            .role(Role::Dialog)
            .aria_label(SharedString::from(title.clone()))
            .track_focus(&self.focus)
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
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .text_ellipsis()
                            .type_style(typescale::TITLE_LARGE)
                            .text_color(c.on_surface)
                            .child(title),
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
                    .justify_end()
                    .gap(px(8.))
                    .px(px(24.))
                    .py(px(16.))
                    .border_t_1()
                    .border_color(c.outline_variant)
                    .child(
                        Button::new("editor-cancel", tr("Cancel"))
                            .style(ButtonStyle::Outlined)
                            .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
                    )
                    .child(
                        Button::new("editor-save", tr("Save"))
                            .icon("save")
                            .disabled(!dirty)
                            .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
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
