//! The Tidy up tab: an overview of what can be tidied up on this PC, by area, and a page for each area. Before
//! anything is done, a question says what happens, what it brings, what it costs and the way back.

use std::collections::HashMap;

use eframe::egui;
use egui::{Id, Rect, Sense, Ui, UiBuilder, pos2, vec2};

use super::{Action, App, Dialog, Page, Tab, Task, button_row, finished};
use crate::applog;
use crate::system;
use crate::tidy::{self, Area, Control, Group, Item};
use crate::ui::{self, Look};

#[derive(Default)]
pub(super) struct TidyPage {
    /// What was last found in each area, or why it couldn't be looked at.
    found: HashMap<Area, Result<Vec<Item>, String>>,
    looking: HashMap<Area, Task<Result<Vec<Item>, String>>>,
    running: Option<(Area, Task<Result<String, String>>)>,
    /// What the last thing done came to, on the page it was done on.
    result: Option<(Area, String)>,
}

impl App {
    pub(super) fn tidy_visited(&mut self) {
        Area::ALL.into_iter().for_each(|area| self.look_at(area));
    }

    pub(super) fn area_visited(&mut self, area: Area) {
        self.tidy.result = None;
        self.look_at(area);
    }

    pub(super) fn tidy_focus_gained(&mut self) {
        match (self.page, self.tab) {
            (Page::Main, Tab::Tidy) => self.tidy_visited(),
            (Page::Tidy(area), _) => self.look_at(area),
            _ => {}
        }
    }

    /// How many programs that are gone the firewall still lets through, once looked at.
    pub(super) fn left_in_firewall(&self) -> Option<Result<usize, ()>> {
        self.tidy.found.get(&Area::Firewall).map(|found| found.as_ref().map(Vec::len).map_err(|_| ()))
    }

    pub(super) fn look_at(&mut self, area: Area) {
        if !self.tidy.looking.contains_key(&area) {
            self.tidy.looking.insert(area, Task::spawn(&self.ctx, "tidy", move || tidy::look(area)));
        }
    }

    pub(super) fn tidying(&self) -> bool {
        self.tidy.running.is_some()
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
                    if let Err(error) = &found {
                        applog::warning("tidy", format!("Couldn't look at {area:?}: {error}"));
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
                // A look under way may have been before the change.
                self.tidy.looking.remove(&area);
                if area == Area::Space {
                    self.space_changed();
                }
                self.look_at(area);
            }
        }
    }

    pub(super) fn tidy_tab(&mut self, ui: &mut Ui) {
        let p = ui::palette(ui.ctx());
        ui::card(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            for area in Area::ALL {
                let text = match self.tidy.found.get(&area) {
                    None => "Looking\u{2026}".to_owned(),
                    Some(Ok(items)) => tidy::headline(area, items),
                    Some(Err(_)) => "Couldn't look at it.".to_owned(),
                };
                let id = Id::unique(("tidy", area));
                if button_row(ui, id, area.title(), &text, "Open", Look::Secondary, true).clicked() {
                    self.actions.push(Action::Page(Page::Tidy(area)));
                }
                separator(ui);
            }
            let text = "What Update Check changed on this PC, and a way to undo it.";
            if button_row(ui, Id::unique("tidy-changes"), "Changes", text, "Open", Look::Secondary, true).clicked() {
                self.actions.push(Action::Page(Page::Changes));
            }
        });
        ui.add_space(12.0);
        let text = "Nothing is done before you have seen what happens and said yes. Antivirus, firewall, security \
                    updates and drivers are never offered to be turned off.";
        ui::text(ui, text, ui::regular(12.0), p.muted);
    }

    pub(super) fn area_page(&mut self, ui: &mut Ui, area: Area) {
        let p = ui::palette(ui.ctx());
        ui::text(ui, area.intro(), ui::regular(13.0), p.muted);
        ui.add_space(14.0);
        if let Some((done, text)) = &self.tidy.result
            && *done == area
        {
            ui::text(ui, text, ui::bold(13.0), p.success_text);
            ui.add_space(12.0);
        }
        let running = self.tidy.running.as_ref().is_some_and(|(now, _)| *now == area);
        let items = match self.tidy.found.get(&area) {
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
                let (title, button) = match area {
                    Area::Space => {
                        let size = system::size(together.iter().map(Item::size).sum());
                        let button = if running { "Cleaning up\u{2026}" } else { "Clean up all" };
                        (format!("{size} safe to delete"), button)
                    }
                    Area::Firewall => {
                        let button = if running { "Removing\u{2026}" } else { "Remove all" };
                        (format!("{} programs that are gone", together.len()), button)
                    }
                    _ => {
                        let button = if running { "Turning off\u{2026}" } else { "Turn off all" };
                        (format!("{} best turned off", together.len()), button)
                    }
                };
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
            let text = match area {
                Area::Firewall => "Nothing to remove: every program allowed through is still there.",
                Area::Schedule => "No other program runs on a schedule.",
                _ => "There is nothing here.",
            };
            ui::text(ui, text, ui::regular(13.0), p.muted);
        }
        let several = items.iter().any(|item| item.group != items[0].group);
        for group in Group::ALL {
            let items: Vec<&Item> = items.iter().filter(|item| item.group == group).collect();
            if items.is_empty() {
                continue;
            }
            if several {
                ui::section(ui, group.title(area), 12.0);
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

/// A line between two rows of a card.
fn separator(ui: &mut Ui) {
    let p = ui::palette(ui.ctx());
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 25.0), Sense::hover());
    ui.painter().hline(rect.x_range(), rect.center().y, egui::Stroke::new(1.0, p.border));
}

/// An item with its switch or button on the right. Returns whether that was clicked.
fn item_row(ui: &mut Ui, item: &Item, enabled: bool) -> bool {
    let button = match item.control {
        Control::Remove => "Remove",
        Control::Open(_) => "Open",
        _ => "Clean up",
    };
    let size = match item.control {
        Control::Clean(_) | Control::Remove | Control::Open(_) => ui::button_size(ui, button, Look::Secondary),
        Control::Uses(_) => vec2(64.0, 20.0),
        Control::Switch(_) | Control::Fixed => vec2(40.0, 22.0),
    };
    let p = ui::palette(ui.ctx());
    let width = ui.available_width();
    let top = ui.cursor().min;
    let place = UiBuilder::new().max_rect(Rect::from_min_size(top, vec2(width - size.x - 20.0, f32::INFINITY)));
    let used = ui
        .scope_builder(place, |ui| {
            ui::text(ui, &item.name, ui::bold(14.0), p.text);
            ui.add_space(2.0);
            ui::text(ui, &item.about, ui::regular(12.0), p.muted);
            if !item.fact.is_empty() {
                ui::text(ui, &item.fact, ui::regular(12.0), p.text);
            }
        })
        .response
        .rect;
    let place = Rect::from_min_size(pos2(top.x + width - size.x, used.center().y - size.y / 2.0), size);
    let on = match item.control {
        Control::Fixed => return false,
        Control::Uses(memory) => {
            let right = egui::Layout::right_to_left(egui::Align::Center);
            let mut child = ui.new_child(UiBuilder::new().max_rect(place).layout(right));
            ui::text(&mut child, system::size(memory), ui::bold(13.0), p.text);
            return false;
        }
        Control::Clean(_) if !item.on() => return false,
        Control::Clean(_) | Control::Remove | Control::Open(_) => {
            let id = Id::unique(("tidy-clean", &item.id));
            return ui::button_at(ui, place, id, button, Look::Secondary, enabled).clicked();
        }
        Control::Switch(on) => on,
    };
    let mut child = ui.new_child(UiBuilder::new().max_rect(place).id_salt(("tidy-switch", &item.id)));
    child.add_enabled_ui(enabled, |ui| ui::switch(ui, on, &item.name).clicked()).inner
}

/// The title and the confirming button of the question before it is done.
pub(super) fn question(area: Area, items: &[Item], on: bool) -> (String, String) {
    if area == Area::Space {
        let title = match items {
            [one] => format!("Clean up \u{201c}{}\u{201d}?", one.name),
            _ => format!("Clean up {} things?", items.len()),
        };
        return (title, format!("Delete {}", system::size(items.iter().map(Item::size).sum())));
    }
    if area == Area::Firewall {
        let title = match items {
            [one] => format!("Remove the firewall rules of \u{201c}{}\u{201d}?", one.name),
            _ => format!("Remove the firewall rules of {} programs?", items.len()),
        };
        return (title, "Remove".to_owned());
    }
    let word = if on { "on" } else { "off" };
    let at = if area == Area::Startup { " at startup" } else { "" };
    let title = match items {
        [one] if area == Area::Schedule => format!("Turn {word} the schedule of \u{201c}{}\u{201d}?", one.name),
        [one] => format!("Turn {word} \u{201c}{}\u{201d}{at}?", one.name),
        _ if area == Area::Startup => format!("Turn {word} {} programs{at}?", items.len()),
        _ if area == Area::Schedule => format!("Turn {word} {} scheduled tasks?", items.len()),
        _ => format!("Turn {word} {} things?", items.len()),
    };
    (title, format!("Turn {word}"))
}

impl App {
    pub(super) fn ask_tidy(&mut self, area: Area, items: Vec<Item>, on: bool) {
        if self.tidy.running.is_none() && !items.is_empty() {
            self.push_dialog(Dialog::Tidy { area, items, on });
        }
    }
}
