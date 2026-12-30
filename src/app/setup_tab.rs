//! The Set up tab, in beta and shown once turned on in Settings, for a new PC or one just reset: the drivers to
//! download, the Windows settings, the apps winget installs and what to set in them, from the top down in the
//! order to do them, each ticked off once done.

use std::collections::BTreeSet;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use eframe::egui;
use egui::{Id, Rect, Role, Sense, Ui, Vec2, WidgetInfo, pos2, vec2};

use super::checklist::{capitalized, winget_text};
use super::{Action, AfterWinget, App, Console, Dialog, Page, Tab, Task, finished};
use crate::display::Display;
use crate::folders::{self, Progress, Whereabouts};
use crate::setup::{self, Found, Guide, Offer, Setting, Source, Tweak};
use crate::sound::{Device, Kind};
use crate::ui::{self, Look};
use crate::{app_installer, applog, changes, system, winget};

/// What the consoles and pages the tab opens are filed under, so the tab looks again once they are done.
pub(super) const SETUP: &str = "setup";
/// A look this recent is still right when the tab is opened again.
const FRESH_FOR: Duration = Duration::from_secs(5);
const INSTALL: &str = "Install selected";
const FILES: &str = "Where your files are saved";
/// How long a setting is made before the footer says so. Most are made by then, and the text would only flicker.
const SAID_AFTER: Duration = Duration::from_millis(500);
/// How long a new refresh rate waits to be kept. As long as Windows waits, for someone who sees nothing anymore.
const KEEP_WITHIN: Duration = Duration::from_secs(15);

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
    setting: Option<Task<Made>>,
    /// What it changes and since when, for the footer. The trial of a refresh rate and the folders say it themselves.
    changing: Option<(&'static str, Instant)>,
    /// The refresh rate `setting` is trying out.
    trial: Option<Trial>,
    /// A look into the user's folders and at the drives, to ask where the files are to be.
    asking: Option<Task<Result<folders::Offer, String>>>,
}

/// Monitors raised to a rate the user has yet to say is right. The task waits for that and goes back without an
/// answer, whatever becomes of the window meanwhile.
struct Trial {
    displays: Vec<Display>,
    /// Tells once they are raised, and until when an answer counts.
    raised: Receiver<Instant>,
    keep: Sender<bool>,
}

/// How making a setting went.
struct Made {
    title: String,
    /// What to tick off now that it is made, by key. Most settings show by themselves that they are.
    ticks: Option<&'static str>,
    /// What to say about it, as the title and the text of a message.
    says: Option<(String, String)>,
    result: Result<(), String>,
}

/// What was clicked in a list of settings.
#[derive(Default)]
struct Clicked {
    set: Option<Tweak>,
    choose: Option<(Kind, Vec<Device>, &'static str)>,
    raise: Option<Vec<Display>>,
    place: Option<Whereabouts>,
    toggle: Option<&'static str>,
    open: Option<String>,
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

    /// Whether closing has to wait. A refresh rate on trial goes back on closing instead.
    pub(super) fn changing_setting(&self) -> bool {
        self.setup.setting.is_some() && self.setup.trial.is_none()
    }

    /// Whether a setting is being made or asked about, so nothing else should be changed.
    pub(super) fn setup_busy(&self) -> bool {
        self.setup.setting.is_some() || self.setup.asking.is_some()
    }

    /// Raises the monitors that aren't at their best, and asks once they are.
    fn raise_rates(&mut self, displays: Vec<Display>) {
        let (tell, raised) = channel();
        let (keep, answer) = channel();
        let (asked, ctx) = (displays.clone(), self.ctx.clone());
        let made = move || {
            let looks_right = || {
                let _ = tell.send(Instant::now() + KEEP_WITHIN);
                ctx.request_repaint();
                answer.recv_timeout(KEEP_WITHIN).unwrap_or(false)
            };
            let result = setup::raise_rates(&asked, looks_right);
            Made { title: "Refresh rate".to_owned(), ticks: None, says: None, result }
        };
        self.setup.setting = Some(Task::spawn(&self.ctx, "refresh rate", made));
        self.setup.trial = Some(Trial { displays, raised, keep });
    }

    /// Whether the monitors keep the rate they are on trial with.
    pub(super) fn keep_rate(&self, keep: bool) {
        if let Some(trial) = &self.setup.trial {
            let _ = trial.keep.send(keep);
        }
    }

    /// Without the window there is nobody to keep a rate on trial, so it goes back before the app ends.
    pub(super) fn end_trial(&mut self) {
        if self.setup.trial.take().is_some()
            && let Some(task) = self.setup.setting.take()
        {
            let _ = task.receiver.recv();
        }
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
        if let Some(offer) = finished(&mut self.setup.asking) {
            match offer.unwrap_or_else(|| Err("Looking into the folders stopped unexpectedly.".to_owned())) {
                // Starts on the other drive with the most room, as they are where they are without this.
                Ok(offer) => self.push_dialog(Dialog::ChooseDrive { offer, picked: 0 }),
                Err(error) => {
                    applog::warning("setup", format!("Couldn't offer to move the folders: {error}"));
                    self.message("Your files can't be moved right now", error);
                }
            }
        }
        if let Some(Trial { displays, raised, .. }) = &self.setup.trial
            && let Ok(until) = raised.try_recv()
        {
            // In front of any other, as this one doesn't wait.
            self.dialogs.push_front(Dialog::KeepRate { displays: displays.clone(), until });
            self.dialog_focus_pending = true;
        }
        if let Some(result) = finished(&mut self.setup.setting) {
            self.setup.changing = None;
            // Nobody answered in time.
            if self.setup.trial.take().is_some() && matches!(self.dialogs.front(), Some(Dialog::KeepRate { .. })) {
                self.dialogs.pop_front();
                self.dialog_focus_pending = !self.dialogs.is_empty();
            }
            self.follow_own_files();
            match result {
                Some(Made { title, ticks, says, result: Ok(()) }) => {
                    applog::info("setup", format!("Finished with {title}."));
                    if let Some(key) = ticks {
                        self.state.setup_done.insert(key.to_owned());
                        self.save();
                    }
                    if let Some((title, text)) = says {
                        self.message(title, text);
                    }
                }
                Some(Made { title, result: Err(error), .. }) => {
                    applog::warning("setup", format!("Couldn't set {title}: {error}"));
                    self.message(format!("Couldn't change \u{201c}{title}\u{201d}"), error);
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
        let settings = || windows.iter().chain(app_settings).filter(|setting| setting.counts());
        let done = drivers.iter().filter(|offer| offer.installed).count()
            + settings().filter(|setting| setting.is_done(setup_done)).count();
        let total = drivers.len() + settings().count();

        ui::card(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let title = if done == total { "All set up".to_owned() } else { format!("{done} of {total} done") };
            ui::text(ui, title, ui::bold(14.0), p.text);
            ui.add_space(2.0);
            ui::text(ui, "For a new PC or one just reset. Best done from the top down.", ui::regular(12.0), p.muted);
        });

        let mut clicked = Clicked::default();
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
                    (!offer.installed).then_some(("Download", Look::Quiet)),
                    true,
                ) && let Source::Page(page) = &offer.source
                {
                    clicked.open = Some((*page).to_owned());
                }
            });
        }

        ui::section(ui, "Windows", 18.0);
        let enabled = !self.setup_busy() && !self.undoing_change();
        card_of(ui, windows, |ui, setting| setting_row(ui, setting, setup_done, enabled, &mut clicked));

        ui::section(ui, "Apps", 18.0);
        let selected = &mut self.setup.selected;
        card_of(ui, apps, |ui, offer| {
            if offer.installed {
                status_row(ui, Id::unique(("app", offer.key)), true, offer.name, "Installed", None, false);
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

        if !app_settings.is_empty() {
            ui::section(ui, "App settings", 18.0);
            card_of(ui, app_settings, |ui, setting| setting_row(ui, setting, setup_done, enabled, &mut clicked));
        }

        let Clicked { set, choose, raise, place, toggle, open } = clicked;
        if let Some(tweak) = set {
            let made = move || Made { title: tweak.title().to_owned(), ticks: None, says: None, result: tweak.set() };
            self.setup.setting = Some(Task::spawn(&self.ctx, "setting", made));
            self.setup.changing = Some((tweak.title(), Instant::now()));
        }
        if let Some((kind, devices, key)) = choose {
            // Starts on the one in use, which is right for most.
            let picked = devices.iter().position(|device| device.for_sound).unwrap_or(0);
            self.push_dialog(Dialog::ChooseDevice { kind, devices, key, picked });
        }
        if let Some(displays) = raise {
            self.raise_rates(displays);
        }
        if let Some(found) = place {
            self.setup.asking = Some(Task::spawn(&self.ctx, "folders look", move || folders::offer(&found)));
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

    /// Makes the device the user picked the default, and ticks off that they did.
    pub(super) fn use_device(&mut self, kind: Kind, device: Device, key: &'static str) {
        let made = move || {
            let result = setup::use_for_all(kind, &device);
            Made { title: device.name, ticks: Some(key), says: None, result }
        };
        self.setup.setting = Some(Task::spawn(&self.ctx, "sound device", made));
        self.setup.changing = Some(("the default device", Instant::now()));
    }

    /// Moves the user's files to the drive picked, or ticks off that they stay where they are.
    pub(super) fn move_files(&mut self, offer: folders::Offer, picked: usize) {
        let Some(drive) = offer.choices.get(picked) else { return };
        let (letter, used) = (drive.letter, drive.used);
        let ticks = drive.is_with_windows().then_some(setup::FOLDERS);
        if used {
            if let Some(key) = ticks {
                self.state.setup_done.insert(key.to_owned());
                self.save();
            }
            return;
        }
        let (before, after) = offer.moves_to(letter);
        let made = move || {
            let title = format!("Moved your files to {letter}:");
            let detail = format!("{}, from {}.", folders::names(&before), folders::drives(&before));
            let (ticks, says, result) = match changes::journal().move_folders(&title, &detail, before, after) {
                Ok(note) => {
                    (ticks, note.map(|note| (format!("Windows now saves your files on {letter}:"), note)), Ok(()))
                }
                Err(error) if folders::was_stopped(&error) => {
                    applog::info("setup", "Moving the files was cancelled.");
                    (None, None, Ok(()))
                }
                Err(error) => (None, None, Err(error.to_string())),
            };
            Made { title: FILES.to_owned(), ticks, says, result }
        };
        self.setup.setting = Some(Task::spawn(&self.ctx, "folders", made));
    }

    /// The winget packages of the apps ticked and not installed, by name.
    fn chosen_setup_apps(&self) -> Vec<(&'static str, String)> {
        self.setup.lists.as_ref().map_or_else(Vec::new, |lists| ticked(&lists.apps, &self.setup.selected))
    }

    /// The Set up tab's footer, which installs what is ticked and stays in view however far the list scrolls.
    pub(super) fn setup_footer(&mut self, ui: &mut Ui) {
        let chosen = self.chosen_setup_apps();
        let names: Vec<&str> = chosen.iter().map(|(name, _)| *name).collect();
        let progress = self.winget_progress();
        let winget = self.winget_setup.as_ref().map(|_| capitalized(&winget_text(progress)));
        let enabled = winget.is_none() && !chosen.is_empty();
        let changing = || {
            let (title, since) = self.setup.changing?;
            change_note(title, since.elapsed()).map_err(|left| ui.request_repaint_after(left)).ok()
        };
        let busy = winget.or_else(changing);
        let (title, text) = install_note(&names, self.registry.winget_missing, busy);
        let id = Id::unique("install-apps");
        if progress.is_some_and(app_installer::Progress::stoppable) {
            if super::button_row(ui, id, &title, &text, "Cancel", Look::Secondary, true).clicked() {
                self.actions.push(Action::CancelWinget);
            }
        } else if super::button_row(ui, id, &title, &text, INSTALL, Look::Primary, enabled).clicked() {
            self.install_apps();
        }
    }

    /// Installs what is ticked now, which may have changed since the click if winget had to be set up first.
    pub(super) fn install_apps(&mut self) {
        let packages: Vec<String> = self.chosen_setup_apps().into_iter().map(|(_, package)| package).collect();
        if packages.is_empty() {
            return;
        }
        if winget::missing() {
            self.set_up_winget(AfterWinget::Install);
            return;
        }
        let command = setup::install_command(&packages);
        applog::info("setup", format!("Installing {}.", packages.join(", ")));
        match system::open_action(&command) {
            Ok(Some(process)) => {
                self.consoles.push(Console::start(&self.ctx, SETUP, process));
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
fn setting_row(ui: &mut Ui, setting: &Setting, setup_done: &BTreeSet<String>, enabled: bool, clicked: &mut Clicked) {
    match setting {
        Setting::Made(tweak, made) => {
            let id = Id::unique(("tweak", tweak.key()));
            let look = if tweak.only_opens() { Look::Quiet } else { Look::Secondary };
            let button = (!made).then_some((tweak.button(), look));
            let note = if *made { tweak.note().to_owned() } else { tweak.before() };
            if status_row(ui, id, *made, tweak.title(), &note, button, enabled) {
                clicked.set = Some(*tweak);
            }
        }
        Setting::ByHand(guide) => guide_row(ui, guide, setup_done.contains(guide.key), clicked),
        Setting::Sound(kind, devices) => {
            let (key, done) = (setting.key(), setting.is_done(setup_done));
            let title = match kind {
                Kind::Speakers => "Headphones or speakers",
                Kind::Microphones => "Microphone",
            };
            let used = setup::used_now(devices);
            let note = if done || used.is_empty() { used } else { format!("Now {used}") };
            // With only one there is nothing to choose.
            let button = match done {
                _ if devices.len() == 1 => None,
                true => Some(("Change", Look::Quiet)),
                false => Some(("Choose", Look::Secondary)),
            };
            if status_row(ui, Id::unique(key), done, title, &note, button, enabled) {
                clicked.choose = Some((*kind, devices.clone(), key));
            }
        }
        Setting::RefreshRate(displays) => {
            let (key, done) = (setting.key(), setting.is_done(setup_done));
            let button = (!done).then_some(("Raise", Look::Secondary));
            if status_row(ui, Id::unique(key), done, "Refresh rate", &setup::rates_now(displays), button, enabled) {
                clicked.raise = Some(displays.iter().filter(|display| !display.is_at_best()).cloned().collect());
            }
        }
        Setting::Folders(found) => {
            let (id, done) = (Id::unique(setting.key()), setting.is_done(setup_done));
            if let Some(progress) = folders::progress() {
                let button = progress.stoppable.then_some(("Cancel", Look::Secondary));
                if status_row(ui, id, false, FILES, &moving_text(progress), button, true) {
                    folders::stop();
                }
                return;
            }
            let drives = folders::drives(&found.places);
            let (note, button) = match done {
                true => (format!("On {drives}"), ("Change", Look::Quiet)),
                false => (format!("Now on {drives}, the drive with Windows"), ("Choose", Look::Secondary)),
            };
            if status_row(ui, id, done, FILES, &note, Some(button), enabled) {
                clicked.place = Some(found.clone());
            }
        }
    }
}

/// How far the move of the user's files is.
pub(super) fn moving_text(progress: Progress) -> String {
    let Progress { done, total, stoppable } = progress;
    match total {
        _ if !stoppable => "Almost done\u{2026}".to_owned(),
        0 => "Moving\u{2026}".to_owned(),
        _ => format!("Moving\u{2026} {} of {}", system::size(done), system::size(total)),
    }
}

/// A row ticked off by hand, with a button that opens where it is done.
fn guide_row(ui: &mut Ui, guide: &Guide, done: bool, clicked: &mut Clicked) {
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
                clicked.open = Some(target.clone());
            }
            row
        }
        None => ui::check_row(ui, &mut on, guide.title, guide.text),
    };
    if row.clicked() {
        clicked.toggle = Some(guide.key);
    }
}

/// What a device is used for now, beside its name.
pub(super) fn use_text(device: &Device) -> &'static str {
    match (device.for_sound, device.for_calls) {
        (true, true) => "Used now",
        (true, false) => "Used for sound",
        (false, true) => "Used for calls",
        (false, false) => "",
    }
}

/// A row with a box that ticks itself, in green, once what it is about is done, and at its right end a button, if
/// there is something to do. Returns whether that was clicked.
fn status_row(
    ui: &mut Ui,
    id: Id,
    done: bool,
    title: &str,
    note: &str,
    button: Option<(&str, Look)>,
    enabled: bool,
) -> bool {
    let p = ui::palette(ui.ctx());
    let width = ui.available_width();
    let size = button.map(|(label, look)| ui::button_size(ui, label, look));
    let room = size.map_or(0.0, |size| size.x + 16.0);
    let text_width = (width - ui::CHECK_SIZE - 12.0 - room).max(80.0);
    let painter = ui.painter().clone();
    let title_text = painter.layout(title.to_owned(), ui::regular(13.0), p.text, text_width);
    let note_text = (!note.is_empty()).then(|| painter.layout(note.to_owned(), ui::regular(12.0), p.muted, text_width));
    let texts_height = title_text.size().y + note_text.as_ref().map_or(0.0, |note| note.size().y + 1.0);
    let height = texts_height.max(ui::CHECK_SIZE).max(size.map_or(0.0, |size| size.y));
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    response.widget_info(|| WidgetInfo::selected(Role::CheckBox, false, done, ui::spoken(title, note)));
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
    let (Some((label, look)), Some(size)) = (button, size) else { return false };
    let place = Rect::from_min_size(pos2(rect.right() - size.x, rect.center().y - size.y / 2.0), size);
    let button = ui::named_button(ui, place, id, label, || ui::spoken(label, title), look, enabled);
    ui::keep_row_in_view(ui, rect, &button);
    button.clicked()
}

/// The names and winget packages of the apps in `selected` that aren't installed.
fn ticked(apps: &[Offer], selected: &BTreeSet<String>) -> Vec<(&'static str, String)> {
    apps.iter()
        .filter(|offer| !offer.installed && selected.contains(offer.key))
        .filter_map(|offer| match &offer.source {
            Source::Winget(package) => Some((offer.name, package.clone())),
            Source::Page(_) => None,
        })
        .collect()
}

/// What the footer says about the apps ticked, by their names, and what winget does with them. `winget_missing` is
/// whether it has to be set up first, and `busy` what to say instead while that or a setting is being done.
fn install_note(chosen: &[&str], winget_missing: bool, busy: Option<String>) -> (String, String) {
    let title = match chosen {
        [] => "Nothing selected".to_owned(),
        [name] => format!("{name} selected"),
        _ => format!("{} apps selected", chosen.len()),
    };
    let text = match (chosen.len(), winget_missing) {
        _ if busy.is_some() => "",
        (0, _) => "Tick the apps you want above.",
        (1, false) => "winget installs it in a window of its own.",
        (1, true) => "Sets winget up first, which then installs it in a window of its own.",
        (_, false) => "winget installs them one after another, in a window of its own.",
        (_, true) => "Sets winget up first, which then installs them one after another, in a window of its own.",
    };
    (title, busy.unwrap_or_else(|| text.to_owned()))
}

/// What the footer says about a setting that has been in the making this long, or how long it still keeps quiet.
fn change_note(title: &str, so_far: Duration) -> Result<String, Duration> {
    match SAID_AFTER.saturating_sub(so_far) {
        Duration::ZERO => Ok(format!("Changing {title}…")),
        left => Err(left),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_ticked_when_it_starts_gets_installed() {
        let app = |key, source| Offer { key, name: key, note: "", source, installed: false };
        let package = |id: &str| Source::Winget(id.to_owned());
        let mut apps = vec![
            app("steam", package("Valve.Steam")),
            app("discord", package("Discord.Discord")),
            app("vlc", package("VideoLAN.VLC")),
            app("driver", Source::Page("https://example.com")),
        ];
        let packages = |apps: &[Offer], selected: &[&str]| -> Vec<String> {
            let selected = selected.iter().map(|key| (*key).to_owned()).collect();
            ticked(apps, &selected).into_iter().map(|(_, package)| package).collect()
        };
        assert_eq!(packages(&apps, &["discord", "steam"]), ["Valve.Steam", "Discord.Discord"]);
        // One unticked and one ticked while winget was being set up.
        assert_eq!(packages(&apps, &["discord", "vlc", "driver"]), ["Discord.Discord", "VideoLAN.VLC"]);
        apps[1].installed = true;
        assert_eq!(packages(&apps, &["discord", "vlc"]), ["VideoLAN.VLC"]);
        assert!(packages(&apps, &[]).is_empty());
    }

    #[test]
    fn the_footer_says_when_winget_has_to_be_set_up_first() {
        let text = |chosen: &[&str], winget_missing| install_note(chosen, winget_missing, None);
        assert_eq!(text(&[], true), text(&[], false));
        assert_eq!(text(&["Steam"], false).0, "Steam selected");
        assert_eq!(text(&["Steam", "Discord"], false).0, "2 apps selected");
        for chosen in [&["Steam"][..], &["Steam", "Discord"]] {
            assert!(text(chosen, false).1.starts_with("winget installs"));
            assert!(text(chosen, true).1.starts_with("Sets winget up first"));
        }
        // Meanwhile it says nothing else, whatever is ticked.
        for chosen in [&["Steam"][..], &[]] {
            assert_eq!(install_note(chosen, true, Some("Getting winget ready".to_owned())).1, "Getting winget ready");
        }
    }

    #[test]
    fn the_footer_says_what_is_changed_once_it_takes_longer() {
        let after = |millis| change_note("Steam", Duration::from_millis(millis));
        assert_eq!(after(0), Err(SAID_AFTER));
        assert_eq!(after(499), Err(Duration::from_millis(1)));
        assert_eq!(after(500), Ok("Changing Steam…".to_owned()));
        assert_eq!(after(9000), Ok("Changing Steam…".to_owned()));
    }
}
