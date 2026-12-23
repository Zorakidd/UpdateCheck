//! The pages of what can be tidied up: Startup and Privacy, opened from the Apps tab, and the developer build's big
//! folders. The checklist's Free up space and Firewall do their part here too. Before anything is done, a question
//! says what happens, what it brings, what it costs and the way back.

use std::collections::HashMap;

use eframe::egui;
use egui::{CornerRadius, Id, Rect, Sense, StrokeKind, Ui, UiBuilder, pos2, vec2};

use super::{Action, App, Dialog, Page, Task, button_row, finished};
use crate::tidy::{self, Area, Control, Group, Item};
use crate::ui::{self, Look};
use crate::{applog, schedule, system};

/// Less than this isn't worth cleaning up from the checklist.
const WORTH_CLEANING: u64 = 100 << 20;

#[derive(Default)]
pub(super) struct TidyPage {
    /// What was last found in each area, or why it couldn't be looked at.
    found: HashMap<Area, Result<Vec<Item>, String>>,
    looking: HashMap<Area, Task<Result<Vec<Item>, String>>>,
    running: Option<(Area, Task<Result<String, String>>)>,
    /// What the last thing done came to, shown where it was done.
    result: Option<(Area, String)>,
    /// What cleaning up had to leave, as programs had it open, which isn't offered again.
    left: u64,
    /// Whether the next look at the space says what is left.
    cleaned: bool,
}

impl App {
    pub(super) fn area_visited(&mut self, area: Area) {
        self.tidy.result = None;
        self.look_at(area);
    }

    pub(super) fn tidy_focus_gained(&mut self) {
        if let Page::Tidy(area) = self.page {
            self.look_at(area);
        }
    }

    pub(super) fn look_at(&mut self, area: Area) {
        if !self.tidy.looking.contains_key(&area) {
            self.tidy.looking.insert(area, Task::spawn(&self.ctx, "tidy", move || tidy::look(area)));
        }
    }

    /// Whether the area has been looked at or is being looked at.
    pub(super) fn looked_at(&self, area: Area) -> bool {
        self.tidy.found.contains_key(&area) || self.tidy.looking.contains_key(&area)
    }

    /// What was found in the area, once looked at, or why it couldn't be.
    pub(super) fn found_in(&self, area: Area) -> Option<&Result<Vec<Item>, String>> {
        self.tidy.found.get(&area)
    }

    /// What the last thing done in the area came to.
    pub(super) fn tidied(&self, area: Area) -> Option<&str> {
        self.tidy.result.as_ref().filter(|(done, _)| *done == area).map(|(_, text)| text.as_str())
    }

    /// What the checklist's button would clean up in the area. For space only if it is enough to be worth it, and
    /// more than the last time had to leave.
    pub(super) fn to_clean_up(&self, area: Area) -> Vec<Item> {
        let Some(Ok(items)) = self.tidy.found.get(&area) else { return Vec::new() };
        let items: Vec<Item> = items.iter().filter(|item| item.on()).cloned().collect();
        let enough = area != Area::Space || total(&items) >= self.tidy.left + WORTH_CLEANING;
        if enough { items } else { Vec::new() }
    }

    pub(super) fn tidying(&self) -> bool {
        self.tidy.running.is_some()
    }

    pub(super) fn tidying_in(&self, area: Area) -> bool {
        self.tidy.running.as_ref().is_some_and(|(now, _)| *now == area)
    }

    pub(super) fn ask_tidy(&mut self, area: Area, items: Vec<Item>, on: bool) {
        if self.tidy.running.is_none() && !items.is_empty() {
            self.push_dialog(Dialog::Tidy { area, items, on });
        }
    }

    pub(super) fn start_tidying(&mut self, area: Area, items: Vec<Item>, on: bool) {
        if self.tidy.running.is_none() {
            self.tidy.result = None;
            let task = Task::spawn(&self.ctx, "tidy-up", move || tidy::run(area, &items, on));
            self.tidy.running = Some((area, task));
        }
    }

    pub(super) fn collect_tidy(&mut self) {
        for area in Area::ALL {
            let Some(task) = self.tidy.looking.remove(&area) else { continue };
            let mut slot = Some(task);
            match finished(&mut slot) {
                Some(found) => {
                    let found = found.unwrap_or_else(|| Err("Looking at it stopped unexpectedly.".to_owned()));
                    match &found {
                        Ok(items) if area == Area::Space && std::mem::take(&mut self.tidy.cleaned) => {
                            self.tidy.left = total(items);
                        }
                        Ok(_) => {}
                        Err(error) => applog::warning("tidy", format!("Couldn't look at {area:?}: {error}")),
                    }
                    self.tidy.found.insert(area, found);
                }
                None => {
                    self.tidy.looking.extend(slot.map(|task| (area, task)));
                }
            }
        }
        let Some((area, task)) = self.tidy.running.take() else { return };
        let mut slot = Some(task);
        match finished(&mut slot) {
            None => self.tidy.running = slot.map(|task| (area, task)),
            Some(result) => {
                match result.unwrap_or_else(|| Err("It stopped unexpectedly.".to_owned())) {
                    Ok(text) => self.tidy.result = Some((area, text)),
                    Err(error) => self.message("That didn't work", error),
                }
                if area == Area::Space {
                    self.storage = system::system_drive_space();
                    self.tidy.cleaned = true;
                }
                // A look under way may have been before the change.
                self.tidy.looking.remove(&area);
                self.look_at(area);
            }
        }
    }

    /// The Apps tab's way to the programs that start by themselves and to what Windows notes down.
    pub(super) fn tidy_rows(&mut self, ui: &mut Ui) {
        ui::card(ui::palette(ui.ctx())).show(ui, |ui| {
            ui.set_width(ui.available_width());
            for (index, area) in [Area::Startup, Area::Privacy].into_iter().enumerate() {
                if index > 0 {
                    separator(ui);
                }
                let text = match self.found_in(area) {
                    None => "Looking\u{2026}".to_owned(),
                    Some(Ok(items)) => tidy::headline(area, items),
                    Some(Err(_)) => "Couldn't look at it.".to_owned(),
                };
                let id = Id::unique(("tidy", area));
                if button_row(ui, id, area.title(), &text, "Open", Look::Secondary, true).clicked() {
                    self.actions.push(Action::Page(Page::Tidy(area)));
                }
            }
        });
    }

    pub(super) fn area_page(&mut self, ui: &mut Ui, area: Area) {
        let p = ui::palette(ui.ctx());
        ui::text(ui, area.intro(), ui::regular(13.0), p.muted);
        ui.add_space(14.0);
        if let Some(text) = self.tidied(area) {
            ui::text(ui, text, ui::bold(13.0), p.success_text);
            ui.add_space(12.0);
        }
        let items = match self.found_in(area) {
            None => {
                ui::text(ui, "Looking\u{2026}", ui::regular(13.0), p.muted);
                return;
            }
            Some(Err(error)) => {
                ui::text(ui, format!("Couldn't look at it: {error}"), ui::regular(13.0), p.text);
                return;
            }
            Some(Ok(items)) => items.clone(),
        };
        let enabled = self.tidy.running.is_none();
        let mut ask = None;
        let together: Vec<Item> = items.iter().filter(|item| item.recommended()).cloned().collect();
        if together.len() > 1 {
            ui::card(p).show(ui, |ui| {
                ui.set_width(ui.available_width());
                let title = format!("{} best turned off", together.len());
                let button = if self.tidying_in(area) { "Turning off\u{2026}" } else { "Turn off all" };
                let id = Id::unique(("tidy-all", area));
                if button_row(ui, id, &title, "Together, or one by one below.", button, Look::Primary, enabled)
                    .clicked()
                {
                    ask = Some((together, false));
                }
            });
            ui.add_space(12.0);
        }
        if items.is_empty() {
            ui::text(ui, "There is nothing here.", ui::regular(13.0), p.muted);
        }
        let several = items.iter().any(|item| item.group != items[0].group);
        for group in Group::ALL {
            let items: Vec<&Item> = items.iter().filter(|item| item.group == group).collect();
            if items.is_empty() {
                continue;
            }
            if several {
                ui::section(ui, group.title(), 12.0);
            }
            ui::card(p).show(ui, |ui| {
                ui.set_width(ui.available_width());
                for (index, item) in items.into_iter().enumerate() {
                    if index > 0 {
                        separator(ui);
                    }
                    if !item_row(ui, item, enabled) {
                        continue;
                    }
                    if let Control::Open(_) = item.control {
                        self.actions.push(Action::OpenUrl(item.id.clone()));
                    } else {
                        let on = item.control == Control::Switch(false);
                        ask = Some((vec![item.clone()], on));
                    }
                }
            });
        }
        if let Some((items, on)) = ask {
            self.actions.push(Action::AskTidy(area, items, on));
        }
    }
}

/// The room the items take together, in bytes.
pub(super) fn total(items: &[Item]) -> u64 {
    items.iter().map(Item::size).sum()
}

/// A line between two rows of a card.
fn separator(ui: &mut Ui) {
    let p = ui::palette(ui.ctx());
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 25.0), Sense::hover());
    ui.painter().hline(rect.x_range(), rect.center().y, egui::Stroke::new(1.0, p.border));
}

/// An item with its switch or button on the right. Returns whether that was clicked.
fn item_row(ui: &mut Ui, item: &Item, enabled: bool) -> bool {
    const OPEN: &str = "Open";
    let size = match item.control {
        Control::Open(_) => ui::button_size(ui, OPEN, Look::Secondary),
        _ => vec2(40.0, 22.0),
    };
    let p = ui::palette(ui.ctx());
    let width = ui.available_width();
    let top = ui.cursor().min;
    let place = UiBuilder::new().max_rect(Rect::from_min_size(top, vec2(width - size.x - 20.0, f32::INFINITY)));
    let used = ui
        .scope_builder(place, |ui| {
            if item.not_recommended() {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(8.0, 4.0);
                    ui::text(ui, &item.name, ui::bold(14.0), p.text);
                    label(ui, "Not recommended to turn off");
                });
            } else {
                ui::text(ui, &item.name, ui::bold(14.0), p.text);
            }
            ui.add_space(2.0);
            ui::text(ui, &item.about, ui::regular(12.0), p.muted);
            if !item.fact.is_empty() {
                ui::text(ui, &item.fact, ui::regular(12.0), p.text);
            }
        })
        .response
        .rect;
    let place = Rect::from_min_size(pos2(top.x + width - size.x, used.center().y - size.y / 2.0), size);
    match item.control {
        Control::Open(_) => {
            let id = Id::unique(("tidy-open", &item.id));
            ui::button_at(ui, place, id, OPEN, Look::Secondary, enabled).clicked()
        }
        Control::Switch(on) => {
            let mut child = ui.new_child(UiBuilder::new().max_rect(place).id_salt(("tidy-switch", &item.id)));
            child.add_enabled_ui(enabled, |ui| ui::switch(ui, on, &item.name).clicked()).inner
        }
        Control::Fixed | Control::Clean(_) | Control::Remove => false,
    }
}

/// A few words in a frame, beside a name.
fn label(ui: &mut Ui, text: &str) {
    let p = ui::palette(ui.ctx());
    let text = ui.painter().layout_no_wrap(text.to_owned(), ui::regular(11.0), p.muted);
    let (rect, _) = ui.allocate_exact_size(text.size() + vec2(12.0, 4.0), Sense::hover());
    let edge = egui::Stroke::new(1.0, p.border);
    ui.painter().rect(rect, CornerRadius::same(5), p.bg, edge, StrokeKind::Inside);
    ui.painter().galley(rect.min + vec2(6.0, 2.0), text, p.muted);
}

/// The title and the confirming button of the question before it is done.
pub(super) fn question(area: Area, items: &[Item], on: bool) -> (String, String) {
    let word = if on { "on" } else { "off" };
    match (area, items) {
        (Area::Space, _) => {
            let size = system::size(total(items));
            (format!("Clean up {size}?"), format!("Delete {size}"))
        }
        (Area::Firewall, [one]) => {
            (format!("Remove the firewall rules of \u{201c}{}\u{201d}?", one.name), "Remove".to_owned())
        }
        (Area::Firewall, _) => (format!("Remove the firewall rules of {} programs?", items.len()), "Remove".to_owned()),
        (Area::Startup, [one]) if schedule::is_task(&one.id) => {
            (format!("Turn {word} the schedule of \u{201c}{}\u{201d}?", one.name), format!("Turn {word}"))
        }
        (Area::Startup, [one]) => {
            (format!("Turn {word} \u{201c}{}\u{201d} at startup?", one.name), format!("Turn {word}"))
        }
        (_, [one]) => (format!("Turn {word} \u{201c}{}\u{201d}?", one.name), format!("Turn {word}")),
        (Area::Startup, _) => (format!("Turn {word} {} programs?", items.len()), format!("Turn {word}")),
        _ => (format!("Turn {word} {} things?", items.len()), format!("Turn {word}")),
    }
}
