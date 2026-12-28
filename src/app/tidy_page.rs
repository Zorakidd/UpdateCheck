//! The pages of what can be tidied up: Privacy, opened from the Apps tab, and the developer build's big folders. The
//! checklist's Free up space and Firewall do their part here too. Before anything is done, a question says what
//! happens, what it brings, what it costs and the way back.

use std::collections::HashMap;

use eframe::egui;
use egui::{Color32, CornerRadius, Id, Rect, Role, Sense, StrokeKind, Ui, UiBuilder, WidgetInfo, pos2, vec2};

use super::{Action, App, Dialog, Page, Registry, Task, finished};
use crate::tidy::{self, Area, Control, Group, Item};
use crate::ui::{self, Look};
use crate::{applog, cleanup, options, pending, system, tweaks};

/// Less than this isn't worth cleaning up from the checklist.
const WORTH_CLEANING: u64 = 100 << 20;
const SET_BACK: &str = "Set back";

#[derive(Default)]
pub(super) struct TidyPage {
    /// What was last found in each area, or why it couldn't be looked at.
    found: HashMap<Area, Result<Vec<Item>, String>>,
    looking: HashMap<Area, Task<Result<Vec<Item>, String>>>,
    running: HashMap<Area, Task<Result<String, String>>>,
    /// What the last thing done in each area came to, shown there.
    results: HashMap<Area, String>,
    /// What cleaning up had to leave, as programs had it open, which isn't offered again.
    left: u64,
    /// The items just cleaned up, of which the next look at the space says what is left.
    cleaned: Option<Vec<String>>,
}

impl App {
    pub(super) fn area_visited(&mut self, area: Area) {
        self.tidy.results.remove(&area);
        self.look_at(area);
    }

    pub(super) fn tidy_focus_gained(&mut self) {
        if let Page::Tidy(area) = self.page {
            self.look_at(area);
        }
        // Coming back after closing the program its cache was waiting for.
        if let Some(Ok(items)) = self.tidy.found.get(&Area::Space)
            && items.iter().any(cleanup::no_longer_waits)
        {
            self.look_at(Area::Space);
        }
    }

    pub(super) fn look_at(&mut self, area: Area) {
        if !self.tidy.looking.contains_key(&area) {
            self.tidy.looking.insert(area, Task::spawn(&self.ctx, "tidy", move || tidy::look(area)));
        }
    }

    /// Looks again at those areas that were looked at before, as something else changed what is there.
    pub(super) fn look_again(&mut self, areas: impl IntoIterator<Item = Area>) {
        for area in areas {
            // What was done there may be undone by now.
            self.tidy.results.remove(&area);
            if self.looked_at(area) {
                // A look under way may have been before the change.
                self.tidy.looking.remove(&area);
                self.look_at(area);
            }
        }
    }

    /// What was found for the checklist's own steps is out of date, and what programs had open may be free by now.
    pub(super) fn forget_what_the_steps_found(&mut self) {
        for area in [Area::Space, Area::Windows, Area::Firewall, Area::Updates] {
            self.tidy.found.remove(&area);
            self.tidy.results.remove(&area);
        }
        self.tidy.left = 0;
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
        self.tidy.results.get(&area).map(String::as_str)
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
        !self.tidy.running.is_empty()
    }

    pub(super) fn tidying_in(&self, area: Area) -> bool {
        self.tidy.running.contains_key(&area)
    }

    /// Whether something under way keeps the area from being tidied up. The two that make room measure how much, so
    /// they go one after the other. The rest needn't wait for Windows, which can take minutes.
    pub(super) fn tidy_waits(&self, area: Area) -> bool {
        match area {
            Area::Space | Area::Windows => self.tidying_in(Area::Space) || self.tidying_in(Area::Windows),
            area => self.tidying_in(area),
        }
    }

    pub(super) fn ask_tidy(&mut self, area: Area, items: Vec<Item>, on: bool) {
        if !self.tidy_waits(area) && !items.is_empty() {
            self.push_dialog(Dialog::Tidy { area, items, on });
        }
    }

    pub(super) fn start_tidying(&mut self, area: Area, items: Vec<Item>, on: bool) {
        if !self.tidy_waits(area) {
            self.tidy.results.remove(&area);
            if area == Area::Space {
                self.tidy.cleaned = Some(items.iter().map(|item| item.id.clone()).collect());
            }
            let task = Task::spawn(&self.ctx, "tidy-up", move || tidy::run(area, &items, on));
            self.tidy.running.insert(area, task);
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
                        // One while it is still being cleaned up says nothing yet.
                        Ok(items) if area == Area::Space && !self.tidying_in(area) => {
                            if let Some(cleaned) = self.tidy.cleaned.take() {
                                self.tidy.left = left_of(&cleaned, items);
                            }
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
        for area in Area::ALL {
            let Some(task) = self.tidy.running.remove(&area) else { continue };
            let mut slot = Some(task);
            let Some(result) = finished(&mut slot) else {
                self.tidy.running.extend(slot.map(|task| (area, task)));
                continue;
            };
            match result.unwrap_or_else(|| Err("It stopped unexpectedly.".to_owned())) {
                Ok(text) => {
                    self.tidy.results.insert(area, text);
                }
                Err(error) => self.message("That didn't work", error),
            }
            if matches!(area, Area::Space | Area::Windows) {
                self.storage = system::system_drive_space();
            }
            if matches!(area, Area::Updates | Area::Windows) {
                // Windows may wait for a restart now.
                self.registry = Registry::read();
            }
            if area == Area::Updates {
                self.recheck_step(pending::WINDOWS_UPDATE);
            }
            // A look under way may have been before the change.
            self.tidy.looking.remove(&area);
            self.look_at(area);
        }
    }

    /// The Apps tab's way to what Windows notes down: a small button, and beside it what there is to do.
    pub(super) fn privacy_row(&mut self, ui: &mut Ui) {
        let area = Area::Privacy;
        let text = match self.found_in(area) {
            None => String::new(),
            Some(Ok(items)) => tidy::privacy_line(items),
            Some(Err(_)) => "Couldn't look at it.".to_owned(),
        };
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            if ui::button(ui, area.title(), Look::Secondary).clicked() {
                self.actions.push(Action::Page(Page::Tidy(area)));
            }
            ui::text(ui, text, ui::regular(12.0), ui::palette(ui.ctx()).muted);
        });
    }

    /// What old tuning guides changed, only where there is something to set back or something was just now.
    pub(super) fn tweaks_row(&mut self, ui: &mut Ui) {
        let area = Area::Tweaks;
        let items = match self.found_in(area) {
            Some(Ok(items)) => items.clone(),
            _ => Vec::new(),
        };
        let p = ui::palette(ui.ctx());
        if items.is_empty() {
            if let Some(done) = self.tidied(area) {
                ui::text(ui, done, ui::regular(12.0), p.success_text);
            }
            return;
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            let free = !self.tidy_waits(area);
            if ui::button_with(ui, SET_BACK, Look::Secondary, free).clicked() {
                self.actions.push(Action::AskTidy(area, items.clone(), false));
            }
            let text = if self.tidying_in(area) { "Setting back\u{2026}" } else { tweaks::FOUND };
            ui::text(ui, text, ui::regular(12.0), p.muted);
        });
    }

    /// The top of an area's page. Privacy has the button for all that is recommended there, which stays when there
    /// is nothing left for it to do, so nobody looks for it in vain.
    pub(super) fn area_header(&mut self, ui: &mut Ui, area: Area) {
        const LABEL: &str = "Turn off recommended";
        self.sub_header(ui, area.title());
        if area != Area::Privacy {
            return;
        }
        let title = ui.min_rect();
        let size = ui::button_size(ui, LABEL, Look::Primary);
        // On the title's line, which is the last one so far.
        let line = ui.painter().layout_no_wrap(area.title().to_owned(), ui::bold(26.0), Color32::WHITE).size().y;
        let place = pos2(ui.max_rect().right() - size.x, title.bottom() - (line + size.y) / 2.0);
        let items = self.recommended_in(area);
        let enabled = !items.is_empty() && !self.tidy_waits(area);
        let id = Id::unique(("tidy-all", area));
        if ui::button_at(ui, Rect::from_min_size(place, size), id, LABEL, Look::Primary, enabled).clicked() {
            self.actions.push(Action::AskTidy(area, items, false));
        }
    }

    /// What is still on in the area and recommended to turn off.
    fn recommended_in(&self, area: Area) -> Vec<Item> {
        let Some(Ok(items)) = self.found_in(area) else { return Vec::new() };
        items.iter().filter(|item| item.recommended()).cloned().collect()
    }

    pub(super) fn area_page(&mut self, ui: &mut Ui, area: Area) {
        let p = ui::palette(ui.ctx());
        ui::text(ui, area.intro(), ui::regular(13.0), p.muted);
        ui.add_space(14.0);
        let nothing_left =
            area == Area::Privacy && matches!(self.found_in(area), Some(Ok(items)) if recommended_is_off(items));
        let done = self.tidied(area).or(nothing_left.then_some("Everything recommended is turned off."));
        if let Some(text) = done {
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
        let enabled = !self.tidy_waits(area);
        let mut ask = None;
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

/// The room still taken by what was cleaned up. What only became free to go meanwhile, as when its program was closed,
/// isn't left over: it was never tried.
fn left_of(cleaned: &[String], items: &[Item]) -> u64 {
    items.iter().filter(|item| cleaned.contains(&item.id)).map(Item::size).sum()
}

/// Whether nothing is left on that is better off. What a policy keeps on isn't turned off, though it has no switch.
fn recommended_is_off(items: &[Item]) -> bool {
    items.iter().all(|item| !item.recommended() && (item.group != Group::Off || item.fact != options::KEPT_ON))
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
        Control::Open(_) => ui::button_size(ui, OPEN, Look::Quiet),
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
    let control = match item.control {
        Control::Open(_) => {
            let id = Id::unique(("tidy-open", &item.id));
            ui::named_button(ui, place, id, OPEN, || ui::spoken(OPEN, &item.name), Look::Quiet, enabled)
        }
        Control::Switch(on) => {
            // Its id doesn't depend on what is above it, so the keyboard stays on it when a message comes or goes there.
            let id = Id::unique(("tidy-switch", &item.id));
            let mut child = ui.new_child(UiBuilder::new().max_rect(place).scope_id(id));
            ui::switch_with(&mut child, on, &item.name, enabled)
        }
        Control::Fixed | Control::Clean(_) | Control::Remove => return false,
    };
    ui::keep_row_in_view(ui, used.union(place), &control);
    control.clicked()
}

/// A few words in a frame, beside a name.
fn label(ui: &mut Ui, text: &str) {
    let p = ui::palette(ui.ctx());
    let text = ui.painter().layout_no_wrap(text.to_owned(), ui::regular(11.0), p.muted);
    let (rect, response) = ui.allocate_exact_size(text.size() + vec2(12.0, 4.0), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, text.text()));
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
        (Area::Windows, _) => ("Clean up Windows?".to_owned(), "Clean up".to_owned()),
        (Area::Firewall, [one]) => {
            (format!("Remove the firewall rules of \u{201c}{}\u{201d}?", one.name), "Remove".to_owned())
        }
        (Area::Firewall, _) => (format!("Remove the firewall rules of {} programs?", items.len()), "Remove".to_owned()),
        (Area::Tweaks, [one]) => (format!("Set back \u{201c}{}\u{201d}?", one.name), SET_BACK.to_owned()),
        (Area::Tweaks, _) => ("Set these settings back?".to_owned(), SET_BACK.to_owned()),
        (_, [one]) => (format!("Turn {word} \u{201c}{}\u{201d}?", one.name), format!("Turn {word}")),
        _ => (format!("Turn {word} {} things?", items.len()), format!("Turn {word}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tidy::Preview;

    fn item(id: &str, control: Control) -> Item {
        Item {
            id: id.to_owned(),
            name: id.to_owned(),
            about: String::new(),
            fact: String::new(),
            control,
            group: Group::Off,
            preview: Preview::default(),
        }
    }

    #[test]
    fn a_switch_keeps_the_keyboard_when_a_message_comes_above_it() {
        let ctx = egui::Context::default();
        ui::install(&ctx);
        let item = item("search-highlights", Control::Switch(true));
        // One frame with the switch, below a message or not. Returns whether the key pressed it.
        let frame = |message: bool, key: egui::Key| {
            let modifiers = egui::Modifiers::NONE;
            let press = egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers };
            let input = egui::RawInput { events: vec![press], ..Default::default() };
            let mut pressed = false;
            let mut output = ctx.run_ui(input, |ui| {
                if message {
                    ui.label("Turned off: Search highlights.");
                }
                pressed = item_row(ui, &item, true);
            });
            output.textures_delta.clear();
            pressed
        };
        frame(false, egui::Key::Tab);
        frame(false, egui::Key::Tab);
        assert!(frame(false, egui::Key::Space));
        assert!(frame(true, egui::Key::Space));
        assert!(frame(false, egui::Key::Space));
    }

    #[test]
    fn only_what_is_recommended_has_to_be_off() {
        let kept_on = |group| Item { fact: options::KEPT_ON.to_owned(), group, ..item("policy", Control::Fixed) };
        let switch = |on, group| Item { group, ..item("switch", Control::Switch(on)) };
        for (items, off) in [
            (vec![switch(false, Group::Off), switch(true, Group::Choice), switch(true, Group::Keep)], true),
            (vec![switch(true, Group::Off)], false),
            (vec![switch(false, Group::Off), kept_on(Group::Off)], false),
            (vec![switch(false, Group::Off), kept_on(Group::Choice)], true),
        ] {
            assert_eq!(recommended_is_off(&items), off, "{items:?}");
        }
    }

    #[test]
    fn what_became_free_to_go_meanwhile_is_not_left_over() {
        let item = |id: &str, size: u64| item(id, Control::Clean(size));
        // Spotify was open when the rest was cleaned up, and closed before the next look.
        let found = [item("temp", 40 << 20), item("spotify", 2 << 30), item("crash-reports", 0)];
        let cleaned = ["temp".to_owned(), "crash-reports".to_owned()];
        assert_eq!(left_of(&cleaned, &found), 40 << 20);
    }
}
