//! The Set up tab, in beta and shown once turned on in Settings, for a new PC or one just reset: the drivers to
//! download, the Windows settings, the apps winget installs and what to set in them, from the top down in the
//! order to do them, each ticked off once done.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use eframe::egui;
use egui::{Id, Rect, Role, Sense, Ui, Vec2, WidgetInfo, pos2, vec2};

use super::{Action, App, Console, Page, Tab, Task, finished};
use crate::setup::{self, Found, Guide, Offer, Setting, Source, Tweak};
use crate::ui::{self, Look};
use crate::{applog, system};

/// What the consoles and pages the tab opens are filed under, so the tab looks again once they are done.
pub(super) const SETUP: &str = "setup";
/// A look this recent is still right when the tab is opened again.
const FRESH_FOR: Duration = Duration::from_secs(5);
const INSTALL: &str = "Install selected";

#[derive(Default)]
pub(super) struct SetupPage {
    lists: Option<Lists>,
    looking: Option<Task<Found>>,
    looked_at: Option<Instant>,
    /// Whether to look again once the look running ends, since what it finds may be out of date by then.
    again: bool,
    /// The apps ticked for installing, by key.
    selected: BTreeSet<String>,
    /// A setting being made, which tells every window and may wait a moment for each, or closes Steam first.
    setting: Option<Task<(Tweak, Result<(), String>)>>,
}

/// What the tab lists, made once from a look rather than for each frame.
struct Lists {
    drivers: Vec<Offer>,
    windows: Vec<Setting>,
    apps: Vec<Offer>,
    app_settings: Vec<Setting>,
}

impl App {
    pub(super) fn look_at_pc(&mut self) {
        if self.setup.looking.is_some() {
            self.setup.again = true;
            return;
        }
        self.setup.looking = Some(Task::spawn(&self.ctx, "setup look", setup::look));
    }

    pub(super) fn changing_setting(&self) -> bool {
        self.setup.setting.is_some()
    }

    /// A look running, as one an Open just started on coming back to the window, is as fresh as needed.
    pub(super) fn setup_visited(&mut self) {
        if self.setup.looking.is_none() && self.setup.looked_at.is_none_or(|at| at.elapsed() > FRESH_FOR) {
            self.look_at_pc();
        }
    }

    /// Something the tab shows may have been changed elsewhere, so the next visit looks again.
    pub(super) fn setup_changed(&mut self) {
        self.setup.looked_at = None;
        // A look under way may have been before the change.
        self.setup.again = self.setup.looking.is_some();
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
                    let apps = found.apps();
                    // What got installed is no longer to install.
                    self.setup.selected.retain(|key| !apps.iter().any(|offer| offer.installed && offer.key == key));
                    self.setup.lists = Some(Lists {
                        drivers: found.drivers(),
                        windows: found.windows(),
                        apps,
                        app_settings: found.app_settings(),
                    });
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
        let Some(Lists { drivers, windows, apps, app_settings }) = &self.setup.lists else {
            ui::card(p).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui::text(ui, "Looking at this PC\u{2026}", ui::bold(15.0), p.text);
            });
            return;
        };
        let setup_done = &self.state.setup_done;
        let made = |setting: &Setting| match setting {
            Setting::Made(_, made) => *made,
            Setting::ByHand(guide) => setup_done.contains(guide.key),
        };
        let done = drivers.iter().filter(|offer| offer.installed).count()
            + windows.iter().chain(app_settings).filter(|setting| made(setting)).count();
        let total = drivers.len() + windows.len() + app_settings.len();

        ui::card(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let title = if done == total { "All set up".to_owned() } else { format!("{done} of {total} done") };
            ui::text(ui, title, ui::bold(14.0), p.text);
            ui.add_space(2.0);
            ui::text(ui, "For a new PC or one just reset. Best done from the top down.", ui::regular(12.0), p.muted);
        });

        let mut set = None;
        let mut open = None;
        let mut toggle = None;
        if !drivers.is_empty() {
            ui::section(ui, "Drivers", 18.0);
            card_of(ui, drivers, |ui, offer| {
                let note = if offer.installed { "Installed" } else { offer.note };
                if status_row(
                    ui,
                    Id::unique(("driver", offer.key)),
                    offer.installed,
                    offer.name,
                    note,
                    "Download",
                    true,
                ) && let Source::Page(page) = &offer.source
                {
                    open = Some((*page).to_owned());
                }
            });
        }

        ui::section(ui, "Windows", 18.0);
        let enabled = self.setup.setting.is_none();
        card_of(ui, windows, |ui, setting| {
            setting_row(ui, setting, setup_done, enabled, &mut set, &mut toggle, &mut open)
        });

        ui::section(ui, "Apps", 18.0);
        let selected = &mut self.setup.selected;
        card_of(ui, apps, |ui, offer| {
            if offer.installed {
                status_row(ui, Id::unique(("app", offer.key)), true, offer.name, "Installed", "", false);
                return;
            }
            let mut on = selected.contains(offer.key);
            if ui::check_row(ui, &mut on, offer.name, offer.note).clicked() {
                if on {
                    selected.insert(offer.key.to_owned());
                } else {
                    selected.remove(offer.key);
                }
            }
        });

        ui::section(ui, "App settings", 18.0);
        card_of(ui, app_settings, |ui, setting| {
            setting_row(ui, setting, setup_done, enabled, &mut set, &mut toggle, &mut open)
        });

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

    /// The winget packages of the apps ticked and not installed, by name.
    fn chosen_setup_apps(&self) -> Vec<(&'static str, String)> {
        let Some(lists) = &self.setup.lists else { return Vec::new() };
        lists
            .apps
            .iter()
            .filter(|offer| !offer.installed && self.setup.selected.contains(offer.key))
            .filter_map(|offer| match &offer.source {
                Source::Winget(package) => Some((offer.name, package.clone())),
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
        if super::button_row(ui, Id::unique("install-apps"), &title, text, INSTALL, Look::Primary, count > 0).clicked()
        {
            self.install_apps(chosen.into_iter().map(|(_, package)| package).collect());
        }
    }

    fn install_apps(&mut self, packages: Vec<String>) {
        let command = setup::install_command(&packages);
        applog::info("setup", format!("Installing {}.", packages.join(", ")));
        match system::open_action(&command) {
            Ok(Some(process)) => {
                self.consoles.push(Console::start(&self.ctx, SETUP, process, None));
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

/// A card with a row for each item.
fn card_of<T>(ui: &mut Ui, items: &[T], mut row: impl FnMut(&mut Ui, &T)) {
    let p = ui::palette(ui.ctx());
    ui::card(p).show(ui, |ui| {
        ui.set_width(ui.available_width());
        for (index, item) in items.iter().enumerate() {
            if index > 0 {
                ui.add_space(8.0);
            }
            row(ui, item);
        }
    });
}

/// A setting the page makes, with the button that makes it, or one ticked off by hand.
fn setting_row(
    ui: &mut Ui,
    setting: &Setting,
    setup_done: &BTreeSet<String>,
    enabled: bool,
    set: &mut Option<Tweak>,
    toggle: &mut Option<&'static str>,
    open: &mut Option<String>,
) {
    match setting {
        Setting::Made(tweak, made) => {
            let id = Id::unique(("tweak", tweak.key()));
            if status_row(ui, id, *made, tweak.title(), tweak.note(), tweak.button(), enabled) {
                *set = Some(*tweak);
            }
        }
        Setting::ByHand(guide) => guide_row(ui, guide, setup_done.contains(guide.key), toggle, open),
    }
}

/// A row ticked off by hand, with a button that opens where it is done.
fn guide_row(ui: &mut Ui, guide: &Guide, done: bool, toggle: &mut Option<&'static str>, open: &mut Option<String>) {
    let mut on = done;
    let row = match &guide.open {
        Some(target) => {
            let (row, button) = ui::check_row_with_button(
                ui,
                &mut on,
                guide.title,
                guide.text,
                Id::unique(("guide", guide.key)),
                "Open",
            );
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
    let check =
        Rect::from_min_size(pos2(rect.left(), top + (first_line - ui::CHECK_SIZE) / 2.0), Vec2::splat(ui::CHECK_SIZE));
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
