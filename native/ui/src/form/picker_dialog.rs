//! The program picker as an M3 dialog over the whole window (a router rule's "Choose..." button, `ui.pick.<field>`):
//! the rule's programs on top, each with "This file only" and remove, then the running programs to add (searched),
//! and a program file found by hand. The running programs are read on a background thread; Done gives the field's
//! new text, Cancel nothing.

use std::{collections::HashMap, path::PathBuf, sync::Arc};

use gpui::{
    AnyElement, App, AppContext, Context, Entity, EventEmitter, ExternalPaths, Focusable, ImageSource, IntoElement,
    ParentElement, PathPromptOptions, Render, RenderImage, SharedString, Styled, Subscription, Window, anchored,
    deferred, div, img, point, prelude::*, px,
};
use proxydock_core::i18n::tr;

use super::picker::{Picker, Row};
use crate::{
    theme::{Theme, shape, typescale},
    ui::{
        Button, ButtonStyle, FilterChip, IconButton, ListItem, LoadingIndicator, StyledExt,
        dialog::Dialog,
        list as segments,
        text_field::{TextChanged, TextField},
    },
};

/// The picker is done: the field's new text (Done), or nothing (Cancel).
pub struct PickerDone(pub Option<String>);

pub struct PickerDialog {
    picker: Picker,
    search: Entity<TextField>,
    _search: Subscription,
    /// the running programs are still being read
    loading: bool,
    /// a file found by hand that is not a program
    error: Option<String>,
    shown: bool,
    /// program icons by lower-case path (None: the file has none), read on a background thread
    icons: HashMap<String, Option<Arc<RenderImage>>>,
    /// the icons' size in pixels: 32 px at the window's scale
    icon_px: u32,
}

impl EventEmitter<PickerDone> for PickerDialog {}

impl PickerDialog {
    /// for field `key`, whose text is `text` now
    pub fn new(key: &str, text: &str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| TextField::new(tr("Search running programs"), cx));
        // (typing goes to the search at once; Escape there cancels)
        let f = search.read(cx).focus_handle(cx);
        window.defer(cx, move |window, cx| window.focus(&f, cx));
        let sub = cx.subscribe(&search, |_, _, _: &TextChanged, cx| cx.notify());
        let icon_px = (32.0 * window.scale_factor()).ceil().clamp(16.0, 256.0) as u32;
        let read =
            cx.background_executor().spawn(async move { proxydock_core::netinfo::running_programs_with_paths() });
        cx.spawn(async move |this, cx| {
            let running = read.await;
            let _ = this.update(cx, |this, cx| {
                this.picker.set_running(running);
                this.loading = false;
                this.load_icons(cx);
                cx.notify();
            });
        })
        .detach();
        let mut this = Self {
            picker: Picker::new(key, text, vec![]),
            search,
            _search: sub,
            loading: true,
            error: None,
            shown: true,
            icons: HashMap::new(),
            icon_px,
        };
        // (the rule's paths have icons before the running programs are read)
        this.load_icons(cx);
        this
    }

    /// reads the icons of the rows' files not seen yet, on a background thread, then shows them
    fn load_icons(&mut self, cx: &mut Context<Self>) {
        let mut todo: Vec<String> = vec![];
        for r in self.picker.chosen().into_iter().chain(self.picker.running("")) {
            let key = r.path.to_lowercase();
            if !r.path.is_empty() && !self.icons.contains_key(&key) && !todo.iter().any(|t| t.to_lowercase() == key) {
                todo.push(r.path);
            }
        }
        if todo.is_empty() {
            return;
        }
        // (marked as read, so a second call does not read them again)
        for p in &todo {
            self.icons.insert(p.to_lowercase(), None);
        }
        let size = self.icon_px;
        let read = cx.background_executor().spawn(async move {
            todo.into_iter()
                .map(|path| {
                    let img = proxydock_core::progicon::exe_icon(&path, size)
                        .and_then(|(w, h, px)| crate::ui::pixels(w, h, px));
                    (path.to_lowercase(), img)
                })
                .collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let got = read.await;
            let _ = this.update(cx, |this, cx| {
                this.icons.extend(got);
                cx.notify();
            });
        })
        .detach();
    }

    /// program files (or shortcuts to them) found by hand or dropped: onto the rule's side, with their icons. A
    /// shortcut is read through COM, so on a background thread.
    fn add_files(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let read = cx.background_executor().spawn(async move {
            paths
                .into_iter()
                .map(|p| {
                    let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    (name, proxydock_core::progicon::program_of(&p))
                })
                .collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let got = read.await;
            let _ = this.update(cx, |this, cx| {
                this.error = None;
                for (name, program) in got {
                    let added = match program {
                        Some(p) => this.picker.add_file(&p.to_string_lossy()),
                        None => Err(name),
                    };
                    if let Err(name) = added {
                        this.error = Some(tr("{name} is not a program").replace("{name}", &name));
                    }
                }
                this.load_icons(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// a row's leading: the program's icon, or its first letter in a tonal circle
    fn avatar(&self, r: &Row, cx: &App) -> AnyElement {
        let c = Theme::colors(cx);
        match self.icons.get(&r.path.to_lowercase()).cloned().flatten() {
            Some(icon) => img(ImageSource::Render(icon)).size(px(32.)).flex_none().into_any_element(),
            None => div()
                .size(px(32.))
                .flex_none()
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(c.secondary_container)
                .text_color(c.on_secondary_container)
                .type_style(typescale::TITLE_SMALL)
                .child(r.name.chars().next().map(|ch| ch.to_uppercase().to_string()).unwrap_or_default())
                .into_any_element(),
        }
    }

    /// it is going (its owner drops it after the exit motion)
    pub fn hide(&mut self, cx: &mut Context<Self>) {
        self.shown = false;
        cx.notify();
    }

    fn done(&mut self, save: bool, cx: &mut Context<Self>) {
        if self.shown {
            cx.emit(PickerDone(save.then(|| self.picker.text())));
        }
    }

    /// a program file by the system's file dialog
    fn find_file(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr("Find a program...").into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let _ = this.update(cx, |this, cx| this.add_files(paths, cx));
        })
        .detach();
    }

    fn chosen_row(&self, i: usize, r: Row, narrow: bool, cx: &mut Context<Self>) -> ListItem {
        let c = *Theme::colors(cx);
        let (e1, e2) = (r.entry.clone(), r.entry.clone());
        let exact = r.can_exact.then(|| {
            FilterChip::new(SharedString::from(format!("pick-exact-{i}")), tr("This file only"), r.exact).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.picker.exact(&e1, !r.exact);
                    cx.notify();
                }),
            )
        });
        // (its name comes first: with little room the chip goes under it)
        let (below, beside) = if narrow { (exact, None) } else { (None, exact) };
        ListItem::new(SharedString::from(format!("pick-chosen-{i}")), r.name.clone())
            .when_some(below, |d, chip| d.below(chip))
            .leading_element(self.avatar(&r, cx))
            .supporting(where_text(&r))
            .trailing(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .children(beside)
                    .child(
                        IconButton::new(SharedString::from(format!("pick-remove-{i}")), "close", tr("Remove"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.picker.set(&e2, false);
                                cx.notify();
                            })),
                    )
                    .text_color(c.on_surface_variant),
            )
    }
}

/// An elevated window gets no drops from Explorer (Windows keeps them from a normal-level process): it says so.
fn no_drop() -> bool {
    cfg!(windows) && proxydock_core::manager::is_admin()
}

/// where a program runs from (and how many places more), or that it does not run now
fn where_text(r: &Row) -> String {
    match (r.path.is_empty(), r.more) {
        (true, _) if !r.running => tr("Not running"),
        (true, _) => String::new(),
        (false, 0) => r.path.clone(),
        (false, n) => format!("{}  {}", r.path, tr("and {n} more").replace("{n}", &n.to_string())),
    }
}

impl Render for PickerDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *Theme::colors(cx);
        let search = self.search.read(cx).text().to_string();
        let chosen = self.picker.chosen();
        let running = self.picker.running(&search);
        let title =
            |text: String| div().pt(px(4.)).type_style(typescale::TITLE_SMALL).text_color(c.on_surface).child(text);
        let list = |id: &'static str, max: f32| {
            div()
                .id(id)
                .flex()
                .flex_col()
                .max_h(px(max))
                .overflow_y_scroll()
                .rounded(shape::LARGE)
                .bg(c.surface_container)
        };
        let chosen_scroll = crate::ui::focus::scroll("pick-chosen", window, cx);
        let bar = |id: &'static str, scroll: &gpui::ScrollHandle| {
            crate::ui::scrollbar::over(id, scroll)
                .behind(c.surface_container)
                .rounded(shape::LARGE)
                .cut(c.surface_container_high)
        };
        // (files dropped anywhere on it are added; over the rule's list it lights up to say so)
        let mut top = list("pick-chosen", 200.)
            .track_scroll(&chosen_scroll)
            .border_2()
            .border_color(c.surface_container)
            .drag_over::<ExternalPaths>(move |s, _, _, _| {
                s.border_color(c.primary).bg(c.primary_container.opacity(0.4))
            });
        if chosen.is_empty() {
            top =
                top.child(div().p(px(16.)).type_style(typescale::BODY_MEDIUM).text_color(c.on_surface_variant).child(
                    if no_drop() {
                        tr("Pick from the running programs, or find a program file")
                    } else {
                        tr("Pick from the running programs, or drop a program file or a shortcut here")
                    },
                ));
        }
        let n = chosen.len();
        let narrow = window.viewport_size().width < gpui::rems(35.).to_pixels(window.rem_size());
        let rows: Vec<_> = chosen.into_iter().enumerate().map(|(i, r)| self.chosen_row(i, r, narrow, cx)).collect();
        let top = top.child(segments(c.surface, rows));
        // (a moment while the running programs are read: the list's place is kept)
        let scroll = crate::ui::focus::scroll("pick-running", window, cx);
        let bottom = list("pick-running", 240.).track_scroll(&scroll).when(self.loading, |d| d.min_h(px(56.))).child(
            segments(
                c.surface,
                running.into_iter().enumerate().map(|(i, r)| {
                    let e = r.entry.clone();
                    ListItem::new(SharedString::from(format!("pick-run-{i}")), r.name.clone())
                        .leading_element(self.avatar(&r, cx))
                        .supporting(where_text(&r))
                        .trailing(crate::ui::Icon::new("add").color(c.on_surface_variant))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.picker.set(&e, true);
                            cx.notify();
                        }))
                }),
            )
            .scroll(&scroll),
        );
        let bottom = bottom.when(self.loading, |d| {
            let wait = LoadingIndicator::new("pick-loading", tr("Running programs"));
            d.child(div().flex().justify_center().child(wait))
        });
        let page = cx.entity().downgrade();
        let act = move |save: bool| {
            let page = page.clone();
            move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut gpui::App| {
                let _ = page.update(cx, |p, cx| p.done(save, cx));
            }
        };
        let body = div()
            .w(px(500.))
            .max_w_full()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(title(format!("{} ({n})", tr("Programs for this rule"))))
            .child(div().relative().flex().flex_col().child(top).child(bar("pick-chosen", &chosen_scroll)))
            .child(title(tr("Running programs")))
            .child(self.search.clone())
            .child(div().relative().flex().flex_col().child(bottom).child(bar("pick-running", &scroll)))
            .child(
                div().flex().items_center().gap(px(8.)).child(
                    Button::new("pick-find", tr("Find a program..."))
                        .icon("folder_open")
                        .style(ButtonStyle::Text)
                        .on_click(cx.listener(|this, _, _, cx| this.find_file(cx))),
                ),
            )
            .child(
                div()
                    .type_style(typescale::BODY_SMALL)
                    .text_color(if self.error.is_some() { c.error } else { c.on_surface_variant })
                    .child(self.error.clone().unwrap_or_else(|| {
                        tr("A program's name matches it in any folder, and \"This file only\" that one file. It does not need to be running now.")
                    })),
            );
        // over the whole window, whatever holds it (the sheet is narrower)
        let size = window.viewport_size();
        deferred(
            anchored().position(point(px(0.), px(0.))).child(
                div()
                    .w(size.width)
                    .h(size.height)
                    .relative()
                    .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                        this.add_files(paths.paths().to_vec(), cx);
                    }))
                    .on_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, _, cx| {
                        if e.keystroke.key == "escape" {
                            this.done(false, cx);
                            cx.stop_propagation();
                        }
                    }))
                    .child(
                        Dialog::new("program-picker", tr("Choose programs"))
                            .child(body)
                            .action(tr("Cancel"), act(false))
                            .action(tr("Done"), act(true))
                            .on_dismiss(act(false))
                            .shown(self.shown),
                    ),
            ),
        )
        .priority(2)
    }
}
