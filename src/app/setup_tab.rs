//! The Set up tab, for a new PC or one just reset: the Windows settings it makes itself, the apps it installs
//! with winget, the drivers to download, and what is left to set by hand, each ticked off once done.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use eframe::egui;
use egui::{Id, Rect, Role, Sense, Ui, Vec2, WidgetInfo, pos2, vec2};

use super::{Action, App, Console, Page, Tab, Task, finished};
use crate::setup::{self, Found, Guide, Source, Tweak};
use crate::ui::{self, Look};
use crate::{applog, system};

/// What the consoles and pages the tab opens are filed under, so the tab looks again once they are done.
pub(super) const SETUP: &str = "setup";
/// A look this recent is still right when the tab is opened again.
const FRESH_FOR: Duration = Duration::from_secs(5);
const INSTALL: &str = "Install selected (beta)";

#[derive(Default)]
pub(super) struct SetupPage {
    found: Option<Found>,
    looking: Option<Task<Found>>,
    looked_at: Option<Instant>,
    /// Whether to look again once the look running ends, since what it finds may be out of date by then.
    again: bool,
    /// The apps ticked for installing, by key.
    selected: BTreeSet<String>,
    /// A Windows setting being made, which tells every window and may wait a moment for each.
    setting: Option<Task<(Tweak, Result<(), String>)>>,
}

impl App {
    pub(super) fn look_at_pc(&mut self) {
        if self.setup.looking.is_some() {
            self.setup.again = true;
            return;
        }
        self.setup.looking = Some(Task::spawn(&self.ctx, "setup look", setup::look));
    }

    pub(super) fn setup_visited(&mut self) {
        if self.setup.looked_at.is_none_or(|at| at.elapsed() > FRESH_FOR) {
            self.look_at_pc();
        }
    }

    /// Coming back to the window on the tab looks again, as an app may have been installed in the meantime.
    pub(super) fn setup_focus_gained(&mut self) {
        if self.page == Page::Main && self.tab == Tab::Setup {
            self.setup_visited();
        }
    }

    pub(super) fn collect_setup(&mut self) {
        if let Some(result) = finished(&mut self.setup.looking) {
            match result {
                Some(found) => {
                    // What got installed is no longer to install.
                    let installed: Vec<String> =
                        found.apps().into_iter().filter(|offer| offer.installed).map(|offer| offer.key.to_owned()).collect();
                    self.setup.selected.retain(|key| !installed.contains(key));
                    self.setup.found = Some(found);
                }
                None => applog::error("setup", "Looking at the PC stopped unexpectedly."),
            }
            self.setup.looked_at = Some(Instant::now());
            if std::mem::take(&mut self.setup.again) {
                self.look_at_pc();
            }
        }
        if let Some(result) = finished(&mut self.setup.setting) {
            match result {
                Some((tweak, Ok(()))) => applog::info("setup", format!("Set {}.", tweak.title())),
                Some((tweak, Err(error))) => {
                    applog::warning("setup", format!("Couldn't set {}: {error}", tweak.title()));
                    self.message(format!("Couldn't change \u{201c}{}\u{201d}", tweak.title()), error);
                }
                None => applog::error("setup", "Changing a setting stopped unexpectedly."),
            }
            self.look_at_pc();
        }
    }

    pub(super) fn setup_tab(&mut self, ui: &mut Ui) {
        let p = ui::palette(ui.ctx());
        let Some(found) = self.setup.found.clone() else {
            ui::card(p).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui::text(ui, "Looking at this PC\u{2026}", ui::bold(15.0), p.text);
            });
            return;
        };
        let settings_guides = setup::settings_guides();
        let app_guides = found.app_guides();
        let drivers = found.drivers();
        let guides_done = settings_guides.iter().chain(&app_guides).filter(|guide| self.state.setup_done.contains(guide.key)).count();
        let done = found.tweaks.iter().filter(|(_, set)| *set).count()
            + drivers.iter().filter(|offer| offer.installed).count()
            + guides_done;
        let total = found.tweaks.len() + drivers.len() + settings_guides.len() + app_guides.len();

        ui::card(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui::text(ui, "Set up this PC", ui::bold(15.0), p.text);
            ui.add_space(2.0);
            let text = "For a new PC, or one just reset: what to set once. What the app can see ticks itself off, \
                        the rest you tick off when it is done.";
            ui::text(ui, text, ui::regular(12.0), p.muted);
            ui.add_space(10.0);
            ui::text(ui, format!("{done} of {total} done"), ui::bold(13.0), p.text);
            ui.add_space(6.0);
            let color = if done == total { p.success } else { p.accent };
            ui::progress(ui, Id::unique("setup-progress"), done as f32 / total.max(1) as f32, color);
        });

        let mut set = None;
        ui::section(ui, "Windows", 18.0);
        ui::card(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let enabled = self.setup.setting.is_none();
            for (index, (tweak, is_set)) in found.tweaks.iter().enumerate() {
                if index > 0 {
                    ui.add_space(8.0);
                }
                let id = Id::unique(("tweak", tweak.key()));
                if status_row(ui, id, *is_set, tweak.title(), tweak.note(), tweak.button(), enabled) {
                    set = Some(*tweak);
                }
            }
        });

        ui::section(ui, "Apps (beta)", 18.0);
        ui::text(ui, "Tick the apps you want, then install them with the button below.", ui::regular(12.0), p.muted);
        ui.add_space(6.0);
        ui::card(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            for (index, offer) in found.apps().iter().enumerate() {
                if index > 0 {
                    ui.add_space(8.0);
                }
                if offer.installed {
                    status_row(ui, Id::unique(("app", offer.key)), true, offer.name, "Installed", "", false);
                    continue;
                }
                let mut on = self.setup.selected.contains(offer.key);
                if ui::check_row(ui, &mut on, offer.name, offer.note).clicked() {
                    if on {
                        self.setup.selected.insert(offer.key.to_owned());
                    } else {
                        self.setup.selected.remove(offer.key);
                    }
                }
            }
        });

        let mut open = None;
        if !drivers.is_empty() {
            ui::section(ui, "Drivers", 18.0);
            ui::text(ui, "From their makers' websites, as winget doesn't have them.", ui::regular(12.0), p.muted);
            ui.add_space(6.0);
            ui::card(p).show(ui, |ui| {
                ui.set_width(ui.available_width());
                for (index, offer) in drivers.iter().enumerate() {
                    if index > 0 {
                        ui.add_space(8.0);
                    }
                    let note = if offer.installed { "Installed" } else { offer.note };
                    let clicked = status_row(ui, Id::unique(("driver", offer.key)), offer.installed, offer.name, note, "Download", true);
                    if let (true, Source::Page(page)) = (clicked, &offer.source) {
                        open = Some((*page).to_owned());
                    }
                }
            });
        }

        let mut toggle = None;
        ui::section(ui, "In Settings", 18.0);
        ui::text(ui, "Open each, set it up, then tick it off.", ui::regular(12.0), p.muted);
        ui.add_space(6.0);
        self.guide_list(ui, &settings_guides, &mut toggle, &mut open);
        if !app_guides.is_empty() {
            ui::section(ui, "In your apps", 18.0);
            ui::text(ui, "For the apps installed, once each.", ui::regular(12.0), p.muted);
            ui.add_space(6.0);
            self.guide_list(ui, &app_guides, &mut toggle, &mut open);
        }

        if let Some(tweak) = set {
            self.setup.setting = Some(Task::spawn(&self.ctx, "setting", move || (tweak, tweak.set())));
        }
        if let Some(target) = open {
            self.actions.push(Action::OpenForStep { target, step: SETUP });
        }
        if let Some(key) = toggle {
            if !self.state.setup_done.remove(key) {
                self.state.setup_done.insert(key.to_owned());
            }
            self.save();
        }
    }

    /// The guides in one card, each a check row to tick off by hand with a button that opens where it is done.
    fn guide_list(&self, ui: &mut Ui, guides: &[Guide], toggle: &mut Option<&'static str>, open: &mut Option<String>) {
        let p = ui::palette(ui.ctx());
        ui::card(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            for (index, guide) in guides.iter().enumerate() {
                if index > 0 {
                    ui.add_space(8.0);
                }
                let mut on = self.state.setup_done.contains(guide.key);
                let row = match &guide.open {
                    Some((target, label)) => {
                        let id = Id::unique(("guide", guide.key));
                        let (row, button) = ui::check_row_with_button(ui, &mut on, guide.title, guide.text, id, label);
                        if button.clicked() {
                            *open = Some(target.clone());
                        }
                        row
                    }
                    None => ui::check_row(ui, &mut on, guide.title, guide.text),
                };
                if row.clicked() {
                    *toggle = Some(guide.key);
                }
            }
        });
    }

    /// The winget packages of the apps ticked and not installed, by name.
    fn chosen_setup_apps(&self) -> Vec<(&'static str, String)> {
        let Some(found) = &self.setup.found else { return Vec::new() };
        found
            .apps()
            .into_iter()
            .filter(|offer| !offer.installed && self.setup.selected.contains(offer.key))
            .filter_map(|offer| match offer.source {
                Source::Winget(package) => Some((offer.name, package)),
                Source::Page(_) => None,
            })
            .collect()
    }

    /// The Set up tab's footer, which installs what is ticked and stays in view however far the list scrolls.
    pub(super) fn setup_footer(&mut self, ui: &mut Ui) {
        let chosen = self.chosen_setup_apps();
        let count = chosen.len();
        let (title, text) = match count {
            0 => ("Nothing selected".to_owned(), "Tick the apps you want above."),
            1 => (format!("{} selected", chosen[0].0), "winget installs it in a window of its own."),
            _ => (format!("{count} apps selected"), "winget installs them one after another, in a window of its own."),
        };
        if super::button_row(ui, Id::unique("install-apps"), &title, text, INSTALL, Look::Primary, count > 0).clicked() {
            self.install_apps(chosen.into_iter().map(|(_, package)| package).collect());
        }
    }

    fn install_apps(&mut self, packages: Vec<String>) {
        let command = setup::install_command(&packages);
        applog::info("setup", format!("Installing {}.", packages.join(", ")));
        match system::open_action(&command) {
            Ok(Some(process)) => {
                self.consoles.push(Console { step: SETUP.to_owned(), process, busy: false, rechecked: false, before: None });
                self.consoles_checked = Instant::now();
                self.setup.selected.clear();
            }
            Ok(None) => {}
            Err(error) => {
                applog::warning("setup", format!("Couldn't start winget: {error}"));
                self.message("Couldn't start winget", error);
            }
        }
    }
}

/// A row with a box that ticks itself, in green, once what it is about is done, and a button at its right end
/// while it isn't. Returns whether the button was clicked.
fn status_row(ui: &mut Ui, id: Id, done: bool, title: &str, note: &str, button: &str, enabled: bool) -> bool {
    let p = ui::palette(ui.ctx());
    let width = ui.available_width();
    let size = ui::button_size(ui, button, Look::Secondary);
    let room = if done { 0.0 } else { size.x + 16.0 };
    let text_width = (width - ui::CHECK_SIZE - 12.0 - room).max(80.0);
    let painter = ui.painter().clone();
    let title_text = painter.layout(title.to_owned(), ui::regular(13.0), p.text, text_width);
    let note_text = (!note.is_empty()).then(|| painter.layout(note.to_owned(), ui::regular(12.0), p.muted, text_width));
    let texts_height = title_text.size().y + note_text.as_ref().map_or(0.0, |note| note.size().y + 1.0);
    let height = texts_height.max(ui::CHECK_SIZE).max(if done { 0.0 } else { size.y });
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    response.widget_info(|| WidgetInfo::selected(Role::CheckBox, false, done, title));
    let top = rect.center().y - texts_height / 2.0;
    let first_line = title_text.rows.first().map_or(ui::CHECK_SIZE, |row| row.height());
    let check = Rect::from_min_size(pos2(rect.left(), top + (first_line - ui::CHECK_SIZE) / 2.0), Vec2::splat(ui::CHECK_SIZE));
    ui::paint_check(ui, check, done, false, p.success);
    let left = rect.left() + ui::CHECK_SIZE + 12.0;
    let title_height = title_text.size().y;
    painter.galley(pos2(left, top), title_text, p.text);
    if let Some(note) = note_text {
        painter.galley(pos2(left, top + title_height + 1.0), note, p.muted);
    }
    if done {
        return false;
    }
    let place = Rect::from_min_size(pos2(rect.right() - size.x, rect.center().y - size.y / 2.0), size);
    ui::button_at(ui, place, id, button, Look::Secondary, enabled).clicked()
}
