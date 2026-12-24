//! Direct line: the VMs that take chosen blocks out past a VPN. All of it is done at once by the core, one VM at a
//! time; making one asks for the user's consent first (`vm_dialog`, drawn by the window).

use std::collections::HashMap;

use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, FocusHandle, Focusable, IntoElement, KeyDownEvent, ParentElement,
    SharedString, Styled, Subscription, Window, div, prelude::*, px,
};
use routedock_core::i18n::tr;
use serde_json::{Value, json};

use super::SettingsPage;
use crate::{
    pages::group,
    theme::{Theme, shape, typescale},
    ui::{
        Button, ButtonStyle, Checkbox, Dropdown, Icon, IconButton, LinearProgress, ListItem, StyledExt, TextField,
        dialog::Dialog, list_item::list, mark, motion, row_actions::with_field, text_field::TextChanged,
    },
    work::settings::bypass::{
        Address, Files, Mode, Tone, Vm, Vms, amounts, check_address, consent_text, set_address, texts,
    },
};

/// A VM's address as it is being chosen.
struct Editing {
    /// what the core has (its news of the same leaves what is typed)
    known: (bool, Address),
    /// "Fixed address" is chosen: its boxes are shown
    fixed: bool,
    boxes: [Entity<TextField>; 3],
    wrong: Option<(usize, String)>,
    _subs: [Subscription; 3],
}

/// The warning before a VM is made.
struct Consent {
    name: String,
    text: Vec<String>,
    agreed: bool,
    closing: bool,
}

/// What the tab keeps besides the core's state.
#[derive(Default)]
pub struct State {
    name: Option<(Entity<TextField>, Subscription)>,
    name_wrong: Option<String>,
    /// sent to be added: its box is emptied once it is there
    adding: Option<String>,
    editing: HashMap<String, Editing>,
    consent: Option<Consent>,
    /// where the keys were when a VM was to be made
    before: Option<FocusHandle>,
    /// the VM whose button was pressed last: what is being done is told there
    asked: Option<String>,
}

fn note(text: String, icon: &'static str, color: gpui::Hsla) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .type_style(typescale::BODY_MEDIUM)
        .text_color(color)
        .child(Icon::new(icon).size(px(20.)).color(color))
        .child(div().flex_1().min_w(px(0.)).child(text))
}

/// What the core is doing now; how far it is, it does not say.
fn progress(id: &'static str, text: &str, cx: &App) -> gpui::Div {
    let c = Theme::colors(cx);
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(div().type_style(typescale::BODY_MEDIUM).text_color(c.on_surface_variant).child(text.to_string()))
        .child(LinearProgress::new(id, text.to_string(), None).wavy())
}

impl SettingsPage {
    /// The VMs as the core has them, for the home page.
    pub fn direct_lines(&self) -> Vms {
        self.settings.vms()
    }

    /// "bypass_consent": the core asks before it makes a VM.
    pub fn vm_consent(&mut self, v: &Value, cx: &mut Context<Self>) {
        let name = v["name"].as_str().unwrap_or("").to_string();
        self.vms.consent = Some(Consent { name, text: consent_text(v), agreed: false, closing: false });
        cx.notify();
    }

    /// The core's settings came: a VM that was added leaves the name's box, an address that changed fills its boxes.
    pub(super) fn vm_news(&mut self, cx: &mut Context<Self>) {
        let vms = self.settings.vms();
        if self.vms.adding.as_ref().is_some_and(|n| vms.get(n).is_some()) {
            self.vms.adding = None;
            if let Some((name, _)) = &self.vms.name {
                name.update(cx, |f, cx| f.set_text("", cx));
            }
        }
        self.vms.editing.retain(|name, e| {
            let Some(vm) = vms.get(name) else { return false };
            let now = (vm.fixed, vm.address.clone());
            if e.known != now {
                for (field, text) in e.boxes.iter().zip(&now.1) {
                    field.update(cx, |f, cx| f.set_text(text, cx));
                }
                (e.fixed, e.known, e.wrong) = (vm.fixed, now, None);
            }
            true
        });
    }

    fn vm_name(&mut self, cx: &mut Context<Self>) -> Entity<TextField> {
        let (field, _) = self.vms.name.get_or_insert_with(|| {
            let field = cx.new(|cx| TextField::new(tr("VM name"), cx));
            let sub = cx.subscribe(&field, |this, _, _: &TextChanged, cx| {
                this.vms.name_wrong = None;
                cx.notify();
            });
            (field, sub)
        });
        field.clone()
    }

    fn add_vm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let field = self.vm_name(cx);
        let typed = field.read(cx).text().to_string();
        match self.settings.vms().new_name(&typed) {
            Ok(name) => {
                self.send(json!({"cmd": "bypass_add", "name": name}));
                self.vms.adding = Some(name);
            }
            Err(e) => {
                self.vms.name_wrong = Some(e);
                window.focus(&field.focus_handle(cx), cx);
            }
        }
        cx.notify();
    }

    fn editing(&mut self, vm: &Vm, cx: &mut Context<Self>) -> &mut Editing {
        self.vms.editing.entry(vm.name.clone()).or_insert_with(|| {
            let boxes = std::array::from_fn(|i| {
                let label = [tr("Address"), tr("Gateway"), tr("DNS servers")][i].clone();
                let field = cx.new(|cx| TextField::new(label, cx));
                field.update(cx, |f, cx| f.set_text(&vm.address[i], cx));
                field
            });
            let subs = boxes.each_ref().map(|f| {
                let name = vm.name.clone();
                cx.subscribe(f, move |this, _, _: &TextChanged, cx| {
                    if let Some(e) = this.vms.editing.get_mut(&name) {
                        e.wrong = None;
                    }
                    cx.notify();
                })
            });
            let known = (vm.fixed, vm.address.clone());
            Editing { known, fixed: vm.fixed, boxes, wrong: None, _subs: subs }
        })
    }

    fn save_address(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(e) = self.vms.editing.get_mut(name) else { return };
        let address = e.boxes.each_ref().map(|f| f.read(cx).text().trim().to_string());
        e.wrong = check_address(&address).err();
        match &e.wrong {
            Some((i, _)) => window.focus(&e.boxes[*i].focus_handle(cx), cx),
            None => self.send(set_address(name, true, &address)),
        }
        cx.notify();
    }

    pub(super) fn vm_groups(&mut self, window: &Window, cx: &mut Context<Self>) -> Vec<(usize, AnyElement)> {
        let vms = self.settings.vms();
        let mut groups = vec![(if vms.shows_qemu() { 9 } else { 5 }, self.vm_intro(&vms, window, cx))];
        groups.push((2, self.vm_add(window, cx)));
        for (i, vm) in vms.items.iter().enumerate() {
            // (its address' boxes make it higher)
            let boxes = self.editing(vm, cx).fixed;
            groups.push((if boxes { 12 } else { 8 }, self.vm(&vms, vm, i == 0, window, cx)));
        }
        groups
    }

    /// Something for all the VMs: how far it is, is told at the top.
    fn send_for_all(&mut self, v: Value) {
        self.vms.asked = None;
        self.send(v);
    }

    /// QEMU: what it is, and what it needs on this PC with where to get it.
    fn vm_qemu(&self, vms: &Vms, cx: &mut Context<Self>) -> AnyElement {
        let c = *Theme::colors(cx);
        let q = &vms.qemu;
        let state = |ok: bool| {
            let (icon, color) = if ok { ("check", c.primary) } else { ("download", c.on_surface_variant) };
            Icon::new(icon).size(px(24.)).color(color)
        };
        let about = match q.files {
            _ if q.getting => vms.progress.clone(),
            Files::Ready => tr("Downloaded"),
            Files::Old => {
                tr("Downloaded by another version of RouteDock. It works; download it again to have the newest")
            }
            Files::None => tr("An additional download is needed (about 50 MB, once)"),
        };
        let mut files = ListItem::new("vm-qemu-files", "QEMU").wrap().supporting(about);
        files = files.leading_element(state(q.files != Files::None));
        let button = |id: &'static str, label: String, style: ButtonStyle| Button::new(id, label).style(style);
        files = if q.getting {
            files.trailing(
                button("vm-qemu-cancel", tr("Cancel"), ButtonStyle::Text)
                    .on_click(cx.listener(|this, _, _, _| this.send_for_all(json!({"cmd": "bypass_qemu_cancel"})))),
            )
        } else if q.files == Files::Ready {
            files.trailing(
                button("vm-qemu-remove", tr("Remove"), ButtonStyle::Text)
                    .icon("delete")
                    .disabled(vms.working)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.vms.asked = None;
                        let text = tr("Delete the downloaded QEMU? Direct line VMs that run in it stop, and it has to be downloaded again before it can be used.");
                        let command = json!({"cmd": "bypass_qemu_remove"});
                        this.ask(text, tr("Remove"), command, window.focused(cx), cx);
                    })),
            )
        } else {
            let style = if q.files == Files::None { ButtonStyle::Filled } else { ButtonStyle::Tonal };
            files.trailing(
                button("vm-qemu-get", tr("Download"), style)
                    .icon("download")
                    .disabled(vms.working)
                    .on_click(cx.listener(|this, _, _, _| this.send_for_all(json!({"cmd": "bypass_qemu_get"})))),
            )
        };
        let mut npcap = ListItem::new("vm-qemu-npcap", tr("Network driver (Npcap)"))
            .wrap()
            .leading_element(state(q.npcap))
            .supporting(if q.npcap {
                tr("Installed")
            } else {
                tr("Not installed. Get it from npcap.com and install it yourself (RouteDock may not bring it along), then press Check again")
            });
        if !q.npcap {
            let page = q.page.clone();
            npcap = npcap.trailing(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        IconButton::new("vm-npcap-again", "sync", tr("Check again"))
                            .on_click(cx.listener(|this, _, _, _| this.send(json!({"cmd": "bypass_refresh"})))),
                    )
                    .child(
                        button("vm-npcap-page", "npcap.com".into(), ButtonStyle::Tonal)
                            .icon("open_in_new")
                            .on_click(move |_, _, cx| cx.open_url(&page)),
                    ),
            );
        }
        let text = tr(
            "QEMU is a free program that runs the same small VM without Hyper-V, also on Windows Home and where virtualization is turned off. The traffic still leaves straight through the network card, past the VPN.\n• Each VM takes about 250 to 400 MB of memory. Without virtualization it is slower.\n• Nothing is changed in Hyper-V, and you can go back or delete the download here at any time.",
        );
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .px(px(16.))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .type_style(typescale::TITLE_SMALL)
                            .text_color(c.on_surface)
                            .child(Mode::Compatible.name()),
                    )
                    .child(
                        div()
                            .type_style(typescale::BODY_MEDIUM)
                            .text_color(c.on_surface_variant)
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .children(text.lines().map(|l| div().child(l.to_string()))),
                    ),
            )
            .child(list(c.surface_container, [files, npcap]))
            .into_any_element()
    }

    fn vm_intro(&self, vms: &Vms, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let c = *Theme::colors(cx);
        // (what is done to a VM is told at it, if it is still there)
        let here = vms.working && !self.vms.asked.as_ref().is_some_and(|n| vms.get(n).is_some());
        let about = div()
            .p(px(16.))
            .rounded(shape::LARGE)
            .bg(c.surface_container)
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div().type_style(typescale::BODY_MEDIUM).text_color(c.on_surface_variant).child(tr(
                    "Sends chosen blocks straight out through a network card, past a VPN, a TUN or any other app that takes over the whole PC's network, without needing its split tunnelling: a small virtual machine connected directly to the card carries their traffic. Make a VM here (as many as you need), then choose it by name as a block's network interface.",
                )),
            )
            .children(vms.trouble().map(|t| note(t, "warning", c.error)))
            .when(here && !vms.qemu.getting, |d| d.child(progress("vm-progress", &vms.progress, cx)));
        let page = cx.entity().downgrade();
        let (label, desc) = texts("vm-keep");
        let keep = ListItem::new("vm-keep", label).mark(self.find.mark("vm-keep")).wrap().supporting(desc).switch(
            vms.keep,
            true,
            move |on, _, cx| {
                let _ = page.update(cx, |p, _| p.send(json!({"cmd": "bypass_keep", "on": on})));
            },
        );
        let mode = vms.windows.then(|| {
            let page = cx.entity().downgrade();
            let at = Mode::ALL.iter().position(|m| *m == vms.mode).unwrap_or(0);
            let pick = Dropdown::new("vm-mode", texts("vm-mode").0, &Mode::ALL.map(Mode::name), at)
                .supporting(vms.mode_text())
                .disabled(vms.working)
                .on_pick(move |i, _, cx| {
                    let mode = Mode::ALL[*i].key();
                    let _ = page.update(cx, |p, _| p.send_for_all(json!({"cmd": "bypass_mode", "mode": mode})));
                });
            mark::around(pick, self.find.mark("vm-mode"), window, cx)
        });
        let qemu = vms.shows_qemu().then(|| self.vm_qemu(vms, cx));
        group(tr("Direct line"), None, cx)
            .child(about)
            .children(mode)
            .children(qemu)
            .child(list(c.surface_container, [keep]))
            .into_any_element()
    }

    fn vm_add(&mut self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let field = self.vm_name(cx);
        let wrong = self.vms.name_wrong.clone();
        let (title, help) = texts("vm-add");
        let help = wrong.clone().unwrap_or(help);
        field.update(cx, |f, _| f.set_supporting(Some(help.into()), wrong.is_some()));
        let empty = field.read(cx).text().trim().is_empty();
        let typing = field.clone();
        let add = Button::new("vm-add", tr("Add"))
            .icon("add")
            .style(ButtonStyle::Tonal)
            .disabled(empty)
            .on_click(cx.listener(|this, _, window, cx| this.add_vm(window, cx)));
        let row = div()
            .on_key_down(cx.listener(move |this, e: &KeyDownEvent, window, cx| {
                if e.keystroke.key == "enter" && typing.read(cx).is_focused(window) {
                    cx.stop_propagation();
                    this.add_vm(window, cx);
                }
            }))
            .child(with_field("vm-add-row", field, add));
        let row = mark::around(row, self.find.mark("vm-add"), window, cx);
        group(title, None, cx).child(row).into_any_element()
    }

    /// How a VM is, with a button to have it looked at now.
    fn vm_status(&self, vm: &Vm, cx: &mut Context<Self>) -> ListItem {
        let c = *Theme::colors(cx);
        let (icon, color) = match vm.tone {
            _ if !vm.ready => ("memory", c.on_surface_variant),
            Tone::Good => ("check", c.primary),
            Tone::Busy => ("sync", c.primary),
            Tone::Warn => ("warning", c.tertiary),
            Tone::Bad => ("warning", c.error),
            Tone::Off => ("power_settings_new", c.on_surface_variant),
        };
        let id = format!("vm-{}-status", vm.name);
        let state = if vm.ready { vm.state.clone() } else { tr("not set up") };
        let mut item = ListItem::new(id, state)
            .wrap()
            .leading_element(Icon::new(icon).size(px(24.)).color(color))
            .waiting(vm.ready && vm.tone == Tone::Busy);
        let about = vm.about();
        if vm.ready && !about.is_empty() {
            item = item.supporting(about);
        }
        if vm.running && vm.tone != Tone::Busy {
            let name = vm.name.clone();
            item = item.trailing(
                IconButton::new(
                    format!("vm-{name}-check"),
                    "network_check",
                    format!("{}: {}", tr("Check now"), vm.label),
                )
                .on_click(cx.listener(move |this, _, _, _| {
                    this.send(json!({"cmd": "bypass_check", "name": name}));
                })),
            );
        }
        item
    }

    /// `first`: what the search leads to is in this one.
    fn vm(&mut self, vms: &Vms, vm: &Vm, first: bool, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let found = |p: &Self, key| p.find.mark(key).filter(|_| first);
        let c = *Theme::colors(cx);
        let page = cx.entity().downgrade();
        let id = |what: &str| SharedString::from(format!("vm-{}-{what}", vm.name));
        // (a command for this VM, with one value)
        let set = |cmd: &'static str, key: &'static str| {
            let (page, name) = (page.clone(), vm.name.clone());
            move |v: Value, cx: &mut App| {
                let _ = page.update(cx, |p, _| {
                    if cmd == "bypass_enable" {
                        p.vms.asked = Some(name.clone());
                    }
                    p.send(json!({"cmd": cmd, "name": name, key: v}))
                });
            }
        };
        // what needs the VM stopped
        let still = !vms.working && !vm.in_use;

        let on = set("bypass_enable", "on");
        let mut rows = vec![
            self.vm_status(vm, cx),
            ListItem::new(id("on"), texts("vm-on").0)
                .mark(found(self, "vm-on"))
                .wrap()
                .supporting(texts("vm-on").1)
                .switch(vm.enabled && vm.ready, vm.ready && vms.available && !vms.working, move |v, _, cx| {
                    on(json!(v), cx)
                }),
        ];
        if vms.windows {
            let auto = set("bypass_auto", "on");
            rows.push(
                ListItem::new(id("auto"), texts("vm-auto").0)
                    .mark(found(self, "vm-auto"))
                    .wrap()
                    .supporting(texts("vm-auto").1)
                    .switch(vm.auto_recover, true, move |v, _, cx| auto(json!(v), cx)),
            );
        }

        let (cards, card) = vms.cards(vm);
        let gone = !vm.adapter.is_empty() && !vms.has_card(vm);
        let (pick, names) = (set("bypass_set", "adapter"), cards.clone());
        let cards = Dropdown::new(id("adapter"), texts("vm-card").0, &cards, card)
            .supporting(if gone { tr("Network card not connected") } else { texts("vm-card").1 })
            .disabled(!vms.available || !still || vms.adapters.is_empty())
            .on_pick(move |i, _, cx| pick(json!(names[*i]), cx));

        let (sizes, size) = amounts(&vms.memories, vm.memory);
        let names: Vec<_> = sizes.iter().map(|m| format!("{m} MB")).collect();
        let pick = set("bypass_set", "memory_mb");
        let memory = Dropdown::new(id("memory"), texts("vm-memory").0, &names, size)
            .supporting(texts("vm-memory").1)
            .disabled(!still)
            .on_pick(move |i, _, cx| pick(json!(sizes[*i]), cx));

        let speed = vms.windows.then(|| {
            let (limits, limit) = amounts(&vms.bandwidths, vm.mbps);
            let names: Vec<_> =
                limits.iter().map(|m| if *m == 0 { tr("No limit") } else { format!("{m} Mbps") }).collect();
            let pick = set("bypass_bandwidth", "mbps");
            Dropdown::new(id("speed"), texts("vm-speed").0, &names, limit)
                .supporting(texts("vm-speed").1)
                .disabled(vms.working)
                .on_pick(move |i, _, cx| pick(json!(limits[*i]), cx))
        });

        let end = vm.in_use.then(|| {
            let label = div().type_style(typescale::LABEL_LARGE).text_color(c.on_surface_variant).child(tr("in use"));
            label.into_any_element()
        });
        let busy = vms.working && self.vms.asked.as_ref() == Some(&vm.name);
        group(vm.label.clone(), end, cx)
            .when(busy, |d| d.child(progress("vm-progress", &vms.progress, cx)))
            .child(list(c.surface_container, rows))
            // (why what is under it cannot change now)
            .when(vm.in_use, |d| {
                d.child(note(tr("Stop the cards that use this direct line first"), "info", c.on_surface_variant))
            })
            .child(mark::around(cards, found(self, "vm-card"), window, cx))
            .child(mark::around(memory, found(self, "vm-memory"), window, cx))
            .children(speed.map(|s| mark::around(s, found(self, "vm-speed"), window, cx)))
            .child({
                let address = self.vm_address(vm, still, cx);
                mark::around(address, found(self, "vm-address"), window, cx)
            })
            .child(self.vm_buttons(vms, vm, still, cx))
            .into_any_element()
    }

    /// From the router, or a fixed address with its boxes.
    fn vm_address(&mut self, vm: &Vm, still: bool, cx: &mut Context<Self>) -> AnyElement {
        let page = cx.entity().downgrade();
        let e = self.editing(vm, cx);
        let of = vm.clone();
        let modes = [tr("Automatic (DHCP)"), tr("Fixed address")];
        let mode =
            Dropdown::new(format!("vm-{}-address", vm.name), texts("vm-address").0, &modes, usize::from(e.fixed))
                .supporting(texts("vm-address").1)
                .disabled(!still)
                .on_pick(move |i, _, cx| {
                    let fixed = *i == 1;
                    let _ = page.update(cx, |p, cx| {
                        if !fixed && of.fixed {
                            // (the boxes go once the core has it so)
                            return p.send(set_address(&of.name, false, &of.address));
                        }
                        p.editing(&of, cx).fixed = fixed;
                        cx.notify();
                    });
                });
        let mut out = div().flex().flex_col().gap(px(12.)).child(mode);
        if e.fixed {
            let examples = ["192.168.0.50/24", "192.168.0.1", "1.1.1.1, 8.8.8.8"];
            for (i, field) in e.boxes.iter().enumerate() {
                let wrong = e.wrong.as_ref().filter(|(at, _)| *at == i).map(|(_, text)| text.clone());
                let bad = wrong.is_some();
                let help = wrong.unwrap_or_else(|| tr("e.g. {value}").replace("{value}", examples[i]));
                field.update(cx, |f, _| f.set_supporting(Some(help.into()), bad));
                out = out.child(field.clone());
            }
            let typed = e.boxes.each_ref().map(|f| f.read(cx).text().trim().to_string());
            let changed = e.known != (true, typed);
            let name = vm.name.clone();
            out = out.child(
                div().flex().justify_end().child(
                    Button::new(format!("vm-{name}-save"), tr("Save"))
                        .style(ButtonStyle::Tonal)
                        .disabled(!still || !changed)
                        .on_click(cx.listener(move |this, _, window, cx| this.save_address(&name, window, cx))),
                ),
            );
        }
        out.into_any_element()
    }

    fn vm_buttons(&self, vms: &Vms, vm: &Vm, still: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (name, label) = (vm.name.clone(), vm.label.clone());
        let remove = Button::new(format!("vm-{name}-remove"), tr("Remove"))
            .style(ButtonStyle::Text)
            .icon("delete")
            .disabled(!still)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.vms.asked = Some(name.clone());
                let text = tr("Delete the VM \"{name}\"? Blocks that use it need another network interface before they work again.").replace("{name}", &label);
                let command = json!({"cmd": "bypass_remove", "name": name});
                this.ask(text, tr("Remove"), command, window.focused(cx), cx);
            }));
        let name = vm.name.clone();
        let make = Button::new(format!("vm-{name}-make"), if vm.ready { tr("Apply again") } else { tr("Create") })
            .style(if vm.ready { ButtonStyle::Tonal } else { ButtonStyle::Filled })
            .disabled(!still || !vms.available || !vms.has_card(vm))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.vms.asked = Some(name.clone());
                this.vms.before = window.focused(cx);
                this.send(json!({"cmd": "bypass_prepare", "name": name}));
            }));
        div().flex().flex_wrap().justify_end().gap(px(8.)).child(remove).child(make)
    }

    /// The warning is answered (or, locked, put away): agreed, the VM is made.
    pub fn answer_consent(&mut self, yes: bool, window: Option<&mut Window>, cx: &mut Context<Self>) {
        let Some(q) = self.vms.consent.as_mut().filter(|q| !q.closing && (!yes || q.agreed)) else { return };
        q.closing = true;
        let name = q.name.clone();
        if let (Some(before), Some(window)) = (self.vms.before.take(), window) {
            window.focus(&before, cx);
        }
        if yes {
            self.send(json!({"cmd": "bypass_prepare", "name": name, "consent": true}));
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(motion::EXIT).await;
            let _ = this.update(cx, |this, cx| {
                this.vms.consent = this.vms.consent.take().filter(|q| !q.closing);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn consent_asks(&self) -> bool {
        self.vms.consent.is_some()
    }

    pub fn vm_dialog(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let q = self.vms.consent.as_ref()?;
        let page = cx.entity().downgrade();
        let agree = page.clone();
        let press = move |yes: bool| {
            let page = page.clone();
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                let _ = page.update(cx, |p, cx| p.answer_consent(yes, Some(window), cx));
            }
        };
        let understood = Checkbox::new(
            "vm-agree",
            tr("I understand the above and agree that I am responsible for what follows"),
            q.agreed,
        )
        .on_toggle(move |on, _, cx| {
            let _ = agree.update(cx, |p, cx| {
                if let Some(q) = p.vms.consent.as_mut().filter(|q| !q.closing) {
                    q.agreed = *on;
                }
                cx.notify();
            });
        });
        let dialog = Dialog::new("vm-consent", tr("An exit that does not go through the VPN"))
            .shown(!q.closing)
            .child(div().flex().flex_col().gap(px(8.)).children(q.text.iter().map(|t| div().child(t.clone()))))
            .child(understood)
            .action(tr("Cancel"), press(false))
            .action(tr("Create"), press(true))
            .ready(q.agreed)
            .on_dismiss(press(false));
        Some(
            div()
                .absolute()
                .inset_0()
                .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                    if e.keystroke.key == "escape" {
                        cx.stop_propagation();
                        this.answer_consent(false, Some(window), cx);
                    }
                }))
                .child(dialog)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use gpui::{TestAppContext, VisualTestContext};

    use super::*;
    use crate::work::settings::Tab;

    fn core(address: &str, items: &[&str]) -> Value {
        let items: Vec<_> = items
            .iter()
            .map(|n| {
                json!({"name": n, "label": n, "adapter": "Ethernet", "memory_mb": 200, "ready": false,
                    "ip_mode": if address.is_empty() { "dhcp" } else { "static" }, "address": address,
                    "gateway": "10.0.0.1", "dns": "1.1.1.1"})
            })
            .collect();
        json!({"values": {}, "windows": true, "bypass": {"available": true, "adapters": ["Ethernet"],
            "memories": [200], "bandwidths": [0], "items": items}})
    }

    type Sent = Rc<RefCell<Vec<Value>>>;

    fn page(cx: &mut TestAppContext) -> (Entity<SettingsPage>, Sent, &mut VisualTestContext) {
        cx.update(|cx| {
            let t = Theme::build(Default::default(), cx.window_appearance());
            cx.set_global(t);
            crate::ui::text_field::bind_keys(cx);
        });
        let sent = Sent::default();
        let to = sent.clone();
        let (page, cx) = cx.add_window_view(|_, cx| SettingsPage::new(cx));
        page.update(cx, |p, cx| {
            p.core = Some(Rc::new(move |v| to.borrow_mut().push(v)));
            p.core_settings(&core("", &["a"]), cx);
            p.show(Tab::Bypass, cx);
        });
        cx.run_until_parked();
        sent.borrow_mut().clear();
        (page, sent, cx)
    }

    #[gpui::test]
    fn a_vm_is_made_only_once_agreed(cx: &mut TestAppContext) {
        let (page, sent, cx) = page(cx);
        page.update_in(cx, |p, window, cx| {
            p.vm_consent(&json!({"name": "a", "adapter": "Ethernet"}), cx);
            assert!(p.vm_dialog(cx).is_some());
            p.answer_consent(true, Some(window), cx);
            assert!(sent.borrow().is_empty() && !p.vms.consent.as_ref().unwrap().closing);
            p.vms.consent.as_mut().unwrap().agreed = true;
            p.answer_consent(true, Some(window), cx);
            assert_eq!(sent.borrow()[..], [json!({"cmd": "bypass_prepare", "name": "a", "consent": true})]);
        });
        cx.executor().advance_clock(motion::EXIT * 2);
        cx.run_until_parked();
        page.update(cx, |p, cx| assert!(p.vm_dialog(cx).is_none()));
    }

    #[gpui::test]
    fn how_the_vms_run_is_chosen_and_qemu_got(cx: &mut TestAppContext) {
        let (page, sent, cx) = page(cx);
        let mut news = core("", &["a"]);
        news["bypass"]["mode"] = json!("qemu");
        news["bypass"]["qemu"] = json!({"files": "none", "npcap": false, "page": "https://npcap.com/"});
        page.update(cx, |p, cx| {
            p.vms.asked = Some("a".into());
            p.core_settings(&news, cx);
            p.send_for_all(json!({"cmd": "bypass_qemu_get"}));
            // (its progress is told at the top, not at the VM asked for before)
            assert!(p.vms.asked.is_none() && p.settings.vms().shows_qemu());
        });
        assert_eq!(sent.borrow()[..], [json!({"cmd": "bypass_qemu_get"})]);
        for files in ["none", "old", "ready"] {
            news["bypass"]["qemu"]["files"] = json!(files);
            page.update(cx, |p, cx| p.core_settings(&news, cx));
            cx.run_until_parked();
        }
    }

    #[gpui::test]
    fn a_name_leaves_its_box_once_its_vm_is_there(cx: &mut TestAppContext) {
        let (page, sent, cx) = page(cx);
        page.update_in(cx, |p, window, cx| {
            let field = p.vm_name(cx);
            window.focus(&field.focus_handle(cx), cx);
        });
        let text = |p: &mut SettingsPage, cx: &mut Context<SettingsPage>| p.vm_name(cx).read(cx).text().to_string();
        cx.simulate_input("a");
        cx.simulate_keystrokes("enter");
        page.update(cx, |p, _| assert!(p.vms.name_wrong.is_some() && sent.borrow().is_empty()));
        cx.simulate_input("b");
        cx.simulate_keystrokes("enter");
        page.update(cx, |p, cx| {
            assert_eq!(sent.borrow()[..], [json!({"cmd": "bypass_add", "name": "ab"})]);
            p.core_settings(&core("", &["a"]), cx);
            assert_eq!(text(p, cx), "ab");
            p.core_settings(&core("", &["a", "ab"]), cx);
            assert_eq!(text(p, cx), "");
        });
    }

    #[gpui::test]
    fn an_address_being_typed_stays_until_the_core_has_another(cx: &mut TestAppContext) {
        let (page, sent, cx) = page(cx);
        page.update_in(cx, |p, window, cx| {
            let vm = p.settings.vms().items[0].clone();
            let e = p.editing(&vm, cx);
            e.fixed = true;
            let field = e.boxes[0].clone();
            window.focus(&field.focus_handle(cx), cx);
        });
        cx.simulate_input("10.0.0.9");
        let first = |p: &SettingsPage, cx: &App| p.vms.editing["a"].boxes[0].read(cx).text().to_string();
        page.update_in(cx, |p, window, cx| {
            p.save_address("a", window, cx);
            assert!(p.vms.editing["a"].wrong.is_some() && sent.borrow().is_empty());
            p.core_settings(&core("", &["a"]), cx);
            assert!(p.vms.editing["a"].fixed && first(p, cx) == "10.0.0.9");
        });
        cx.simulate_input("/8");
        page.update_in(cx, |p, window, cx| {
            p.save_address("a", window, cx);
            assert_eq!(sent.borrow()[0]["address"], "10.0.0.9/8");
            p.core_settings(&core("10.0.0.7/8", &["a"]), cx);
            assert_eq!(first(p, cx), "10.0.0.7/8");
        });
        cx.run_until_parked();
    }
}
