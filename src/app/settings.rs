//! Settings: when the reminder comes, how the window looks, the checklist's steps, the app's own updates and
//! the tools for when Windows misbehaves.

use std::time::{Duration, Instant};

use eframe::egui;
use egui::{ComboBox, Id, Key, Rect, RichText, Role, Sense, Ui, WidgetInfo, pos2, vec2};

use super::{Action, App, Page, Task, finished};
use crate::state::{self, Step};
use crate::ui::{self, Look};
use crate::{cleanup, system, updater};

pub(super) struct SettingsPage {
    title: String,
    detail: String,
    action: String,
    /// Whether Add was pressed without a title, which the title field then asks for.
    missing_title: bool,
    focus_title: bool,
    /// The step just moved with the keyboard, to be brought into view at its new place.
    moved: Option<String>,
    update: Option<Task<updater::Outcome>>,
    /// What the last look for an update found, and whether it installed one.
    update_text: Option<(String, bool)>,
    /// From when on to look for a newer version without being asked: a new week began in the open window, or the last
    /// look got nowhere.
    pub(super) update_wanted: Option<Instant>,
    files: Option<Task<Result<bool, String>>>,
    files_text: Option<String>,
    repair: Option<Task<Result<bool, String>>>,
    repair_text: Option<String>,
    dns: Option<Task<Result<bool, String>>>,
    dns_text: Option<String>,
}

impl SettingsPage {
    pub(super) fn new() -> SettingsPage {
        SettingsPage {
            title: String::new(),
            detail: String::new(),
            action: String::new(),
            missing_title: false,
            focus_title: false,
            moved: None,
            update: None,
            update_text: None,
            update_wanted: None,
            files: None,
            files_text: None,
            repair: None,
            repair_text: None,
            dns: None,
            dns_text: None,
        }
    }

    /// Whether a tool waits for administrator rights, during which no other one starts.
    fn tool_running(&self) -> bool {
        self.files.is_some() || self.repair.is_some() || self.dns.is_some()
    }
}

/// What a step's Open button opens, in words for the places the default steps open.
fn opens_text(action: &str) -> String {
    let place = match action {
        "ms-settings:windowsupdate" => "Windows Update in Settings",
        "ms-settings:windowsupdate-optionalupdates" => "optional updates in Settings",
        "ms-settings:storagesense" => "Storage in Settings",
        "ms-windows-store://downloadsandupdates" => "Updates & downloads in the Microsoft Store",
        "windowsdefender://threat" => "Virus & threat protection",
        "winget upgrade --all" => return "Updates desktop apps with winget".to_owned(),
        other => other,
    };
    format!("Opens {place}")
}

/// What starting a tool in a console of its own as administrator came to.
fn started_text(result: Option<Result<bool, String>>) -> Result<String, String> {
    match result {
        Some(Ok(true)) => Ok("Started in a new window. Follow its progress there.".to_owned()),
        Some(Ok(false)) => Ok("Nothing started: Windows didn't get administrator rights.".to_owned()),
        Some(Err(error)) => Err(error),
        None => Ok("It stopped unexpectedly. The log has the details.".to_owned()),
    }
}

/// How long after a look that got nowhere the next one comes. The first minute after standby often has no network yet.
const LOOK_AGAIN: Duration = Duration::from_secs(60 * 60);

/// Whether to look for a newer version now, if one is `wanted` and its time has come. During a full-screen game nothing
/// is downloaded, and it stays wanted until that is over. `due` is asked last, as it notes the try. If it says no, as
/// after a download that failed, it is asked again later, for a window that stays open.
fn looks_now(
    wanted: &mut Option<Instant>,
    possible: bool,
    busy: impl FnOnce() -> bool,
    due: impl FnOnce() -> bool,
) -> bool {
    if wanted.is_none_or(|from| Instant::now() < from) || (possible && busy()) {
        return false;
    }
    if !possible {
        *wanted = None;
        return false;
    }
    let looks = due();
    *wanted = (!looks).then(|| Instant::now() + LOOK_AGAIN);
    looks
}

impl App {
    /// Lets the window ask for a newer version after a while. For one whose start didn't, as the last try was too
    /// recent, and for a look that got nowhere.
    pub(super) fn look_for_update_later(&mut self) {
        self.settings.update_wanted = Some(Instant::now() + LOOK_AGAIN);
    }

    /// Looks for a newer version once a week while the window stays open, as only a start looks otherwise.
    pub(super) fn look_for_update_in_new_week(&mut self) {
        let installed = matches!(self.settings.update_text, Some((_, true)));
        let possible =
            system::is_release() && self.registry.self_update_allowed && self.settings.update.is_none() && !installed;
        let due = || self.path.parent().is_some_and(|data_dir| updater::due(data_dir, &state::local_now()));
        if looks_now(&mut self.settings.update_wanted, possible, system::user_is_busy, due) {
            self.look_for_update();
        }
    }

    /// Looks for a newer version of the app and installs it, which Settings then says. The next start uses it, or
    /// "Restart now" there.
    pub(super) fn look_for_update(&mut self) {
        self.settings.update_text = None;
        let data_dir = self.path.parent().map(std::path::Path::to_path_buf).unwrap_or_default();
        self.settings.update = Some(Task::spawn(&self.ctx, "self update", move || updater::self_update(&data_dir)));
    }

    pub(super) fn collect_settings(&mut self) {
        if let Some(outcome) = finished(&mut self.settings.update) {
            self.settings.update_text = Some(match outcome {
                Some(updater::Outcome::Installed) => ("An update was installed. Restart to use it.".to_owned(), true),
                Some(updater::Outcome::UpToDate) => ("This is the newest version.".to_owned(), false),
                Some(updater::Outcome::HeldBack) => (
                    "There is a newer version, but installing it didn't work on this PC. The log has the details."
                        .to_owned(),
                    false,
                ),
                Some(updater::Outcome::Failed) | None => {
                    self.look_for_update_later();
                    ("Couldn't look for updates. The log has the details.".to_owned(), false)
                }
            });
        }
        if let Some(result) = finished(&mut self.settings.files) {
            match started_text(result) {
                Ok(text) => self.settings.files_text = Some(text),
                Err(error) => self.message("Couldn't start the check", error),
            }
        }
        if let Some(result) = finished(&mut self.settings.repair) {
            match started_text(result) {
                Ok(text) => self.settings.repair_text = Some(text),
                Err(error) => self.message("Couldn't start the repair", error),
            }
        }
        if let Some(result) = finished(&mut self.settings.dns) {
            match result {
                Some(Ok(true)) => self.settings.dns_text = Some("Cleared.".to_owned()),
                Some(Ok(false)) => {
                    self.settings.dns_text =
                        Some("Nothing changed: Windows didn't get administrator rights.".to_owned());
                }
                Some(Err(error)) => self.message("Couldn't clear the DNS cache", error),
                None => self.settings.dns_text = Some("It stopped unexpectedly. The log has the details.".to_owned()),
            }
        }
    }

    pub(super) fn settings_page(&mut self, ui: &mut Ui) {
        self.reminder_settings(ui);
        self.appearance_settings(ui);
        self.beta_settings(ui);
        self.step_settings(ui);
        self.new_step(ui);
        self.app_settings(ui);
        self.troubleshooting(ui);
    }

    fn reminder_settings(&mut self, ui: &mut Ui) {
        let p = ui::palette(ui.ctx());
        let settings = self.state.settings.clone();
        let autostart = self.autostart;
        ui::section(ui, "Reminder", 4.0);
        ui::card(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let switch =
                    ui.add_enabled_ui(system::is_release(), |ui| ui::switch(ui, autostart, "Automatic reminder")).inner;
                if switch.on_disabled_hover_text("Only the installed app can start with Windows.").clicked() {
                    self.actions.push(Action::SetAutostart(!autostart));
                }
                ui.add_space(8.0);
                ui.vertical(|ui| {
                    ui::text(ui, "Automatic reminder", ui::bold(14.0), p.text);
                    let text = if !system::is_release() {
                        "Only the installed app can start with Windows."
                    } else if autostart && self.autostart_held_back {
                        "Opens the checklist when it is time. Its start with Windows is turned off in Task Manager. \
                         To bring that back, turn this off and on again."
                    } else {
                        "Starts with Windows and opens the checklist when it is time."
                    };
                    ui::text(ui, text, ui::regular(12.0), p.muted);
                });
            });
            ui.add_space(14.0);
            let mut weekday = settings.weekday % 7;
            let mut hour = settings.hour % 24;
            schedule(ui, &mut weekday, &mut hour);
            if (weekday, hour) != (settings.weekday % 7, settings.hour % 24) {
                self.actions.push(Action::Schedule { weekday, hour });
            }
            ui.add_space(10.0);
            let note = "The checklist starts over at this time each week. Until it is done, the reminder comes \
                        again at most once a day.";
            ui::text(ui, note, ui::regular(12.0), p.muted);
        });
    }

    fn appearance_settings(&mut self, ui: &mut Ui) {
        ui::section(ui, "Appearance", 18.0);
        let appearance = &self.state.settings.appearance;
        let picked = state::APPEARANCES.iter().position(|option| option == appearance).unwrap_or(0);
        if let Some(index) = ui::segmented(ui, Id::unique("appearance"), &state::APPEARANCES, picked) {
            self.actions.push(Action::Appearance(state::APPEARANCES[index].to_owned()));
        }
    }

    fn beta_settings(&mut self, ui: &mut Ui) {
        let p = ui::palette(ui.ctx());
        let on = self.state.settings.setup_tab;
        ui::section(ui, "Beta", 18.0);
        ui::card(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                if ui::switch(ui, on, "Set up tab").clicked() {
                    self.actions.push(Action::ShowSetupTab(!on));
                }
                ui.add_space(8.0);
                ui.vertical(|ui| {
                    ui::text(ui, "Set up tab", ui::bold(14.0), p.text);
                    let text = "For a new PC: drivers, Windows settings and apps, set up once.";
                    ui::text(ui, text, ui::regular(12.0), p.muted);
                });
            });
        });
    }

    fn step_settings(&mut self, ui: &mut Ui) {
        let p = ui::palette(ui.ctx());
        ui::section(ui, "Checklist", 18.0);
        let steps = self.state.steps.clone();
        ui::card(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            if steps.is_empty() {
                ui::text(ui, "No steps. Add one below, or restore the default steps.", ui::regular(13.0), p.muted);
            }
            for (index, step) in steps.iter().enumerate() {
                if index > 0 {
                    ui.add_space(6.0);
                    ui.separator();
                    ui.add_space(6.0);
                }
                self.step_row(ui, index, steps.len(), step);
            }
        });
    }

    /// A step's title and what its Open button does, with buttons that move it up or down or remove it.
    fn step_row(&mut self, ui: &mut Ui, index: usize, count: usize, step: &Step) {
        let p = ui::palette(ui.ctx());
        let width = ui.available_width();
        let remove = ui::button_size(ui, "Remove", Look::Quiet);
        let arrow = vec2(remove.y, remove.y);
        let buttons = arrow.x * 2.0 + remove.x + 4.0;
        let text_width = (width - buttons - 16.0).max(80.0);
        let painter = ui.painter().clone();
        let title = painter.layout(step.title.clone(), ui::bold(14.0), p.text, text_width);
        let what = match step.id.as_str() {
            state::GRAPHICS_STEP => "Checks your graphics drivers".to_owned(),
            state::APPS_STEP => "Opens the Apps tab".to_owned(),
            state::FIREWALL_STEP => "Finds rules of removed programs".to_owned(),
            _ if step.action.trim().is_empty() => "No Open button".to_owned(),
            _ => opens_text(step.action.trim()),
        };
        let what = painter.layout(what, ui::regular(12.0), p.muted, text_width);
        let text_height = title.size().y + 2.0 + what.size().y;
        let height = text_height.max(arrow.y);
        let (rect, texts) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        if self.settings.moved.take_if(|id| *id == step.id).is_some() {
            ui::bring_row_into_view(ui, rect);
        }
        texts.widget_info(|| WidgetInfo::labeled(Role::Label, true, ui::spoken(&step.title, what.text())));
        let title_height = title.size().y;
        let y = rect.center().y - text_height / 2.0;
        painter.galley(pos2(rect.left(), y), title, p.text);
        painter.galley(pos2(rect.left(), y + title_height + 2.0), what, p.muted);

        // From the left: the Tab key goes by the order they are drawn in.
        let mut x = rect.right() - buttons;
        let middle = rect.center().y;
        let id = ui.scope_id().with(("step", &step.id));
        let up = Rect::from_min_size(pos2(x, middle - arrow.y / 2.0), arrow);
        let name = || ui::spoken("Move up", &step.title);
        let response = ui::named_button(ui, up, id.with("up"), "\u{2191}", name, Look::Quiet, index > 0);
        ui::keep_row_in_view(ui, rect, &response);
        if response.on_hover_text("Move up").clicked() {
            self.move_step(ui, step, index, index - 1);
        }
        x += arrow.x + 2.0;
        let down = Rect::from_min_size(pos2(x, middle - arrow.y / 2.0), arrow);
        let name = || ui::spoken("Move down", &step.title);
        let response = ui::named_button(ui, down, id.with("down"), "\u{2193}", name, Look::Quiet, index + 1 < count);
        ui::keep_row_in_view(ui, rect, &response);
        if response.on_hover_text("Move down").clicked() {
            self.move_step(ui, step, index, index + 1);
        }
        x += arrow.x + 2.0;
        let place = Rect::from_min_size(pos2(x, middle - remove.y / 2.0), remove);
        let name = || ui::spoken("Remove", &step.title);
        let response = ui::named_button(ui, place, id.with("remove"), "Remove", name, Look::Quiet, true);
        ui::keep_row_in_view(ui, rect, &response);
        if response.clicked() {
            self.actions.push(Action::RemoveStep(index));
        }
    }

    /// Moves a step. With the mouse, the page stays as it is, so that nothing jumps away under the pointer.
    fn move_step(&mut self, ui: &Ui, step: &Step, from: usize, to: usize) {
        if !ui.input(|input| input.pointer.any_click()) {
            self.settings.moved = Some(step.id.clone());
        }
        self.actions.push(Action::MoveStep { from, to });
    }

    fn new_step(&mut self, ui: &mut Ui) {
        let p = ui::palette(ui.ctx());
        ui::section(ui, "Add a step", 18.0);
        let mut add = false;
        let mut restore = false;
        ui::card(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let page = &mut self.settings;
            let title = ui::text_field(ui, &mut page.title, "Title, such as Router firmware");
            if std::mem::take(&mut page.focus_title) {
                title.request_focus();
            }
            if title.changed() {
                page.missing_title = false;
            }
            if page.missing_title {
                ui.add_space(2.0);
                ui::text(ui, "Give the step a title first.", ui::regular(12.0), p.danger_text);
            }
            ui.add_space(6.0);
            let detail = ui::text_field(ui, &mut page.detail, "What to check (optional)");
            ui.add_space(6.0);
            let action = ui::text_field(ui, &mut page.action, "What Open opens (optional)");
            ui.add_space(3.0);
            let hint = "A web address, a page of Settings such as ms-settings:display, or a command.";
            ui::text(ui, hint, ui::regular(12.0), p.muted);
            let enter = ui.input(|input| input.key_pressed(Key::Enter));
            add = enter && [&title, &detail, &action].iter().any(|field| field.lost_focus());
            // Enter takes the keyboard off its field, and the next step may be typed right away.
            page.focus_title = add;
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                add |= ui::button(ui, "Add step", Look::Primary).clicked();
                ui.add_space(4.0);
                restore = ui::button(ui, "Restore default steps", Look::Secondary).clicked();
            });
        });
        if add {
            let page = &mut self.settings;
            let title = page.title.trim();
            if title.is_empty() {
                page.missing_title = true;
                page.focus_title = true;
            } else {
                let step = Step::new(title, page.detail.trim(), page.action.trim());
                page.title.clear();
                page.detail.clear();
                page.action.clear();
                page.missing_title = false;
                self.actions.push(Action::AddStep(step));
            }
        }
        if restore {
            self.actions.push(Action::AskRestoreDefaults);
        }
    }

    fn app_settings(&mut self, ui: &mut Ui) {
        let p = ui::palette(ui.ctx());
        ui::section(ui, "This app", 18.0);
        let checking = self.settings.update.is_some();
        // Until the restart, there is nothing newer to look for.
        let installed = matches!(self.settings.update_text, Some((_, true)));
        let mut check = false;
        let mut restart = false;
        ui::card(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let build = if cleanup::DEVELOPER { " for developers" } else { "" };
            let title = format!("Version {}{build}", system::VERSION);
            let (text, allowed) = if !system::is_release() {
                ("Only the installed app updates itself, not a development build.", false)
            } else if !self.registry.self_update_allowed {
                ("Your organization keeps this app up to date.", false)
            } else {
                ("Looks for a new version once a day when it starts, and once a week while it stays open.", true)
            };
            let label = if checking { "Checking\u{2026}" } else { "Check now" };
            check = super::button_row(
                ui,
                Id::unique(("settings", "update")),
                &title,
                text,
                label,
                Look::Secondary,
                allowed && !checking && !installed,
            )
            .clicked();
            if let Some((text, installed)) = &self.settings.update_text {
                ui.add_space(10.0);
                if *installed {
                    restart = super::button_row(
                        ui,
                        Id::unique(("settings", "restart")),
                        text,
                        "",
                        "Restart now",
                        Look::Primary,
                        true,
                    )
                    .clicked();
                } else {
                    ui::text(ui, text.as_str(), ui::regular(12.0), p.muted);
                }
            }
        });
        if check && !checking && !installed {
            self.look_for_update();
        }
        if restart {
            self.actions.push(Action::Restart);
        }
    }

    fn troubleshooting(&mut self, ui: &mut Ui) {
        let p = ui::palette(ui.ctx());
        ui::section(ui, "When Windows misbehaves", 18.0);
        let running = self.settings.tool_running();
        let waiting = "Waiting for administrator permission\u{2026}";
        let mut check_files = false;
        let mut repair = false;
        let mut dns = false;
        let mut usb = false;
        let mut changes = false;
        ui::card(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let page = &self.settings;
            let text = "Finds damaged Windows files and repairs them. Takes about 15 minutes.";
            let label = if page.files.is_some() { "Waiting\u{2026}" } else { "Check files" };
            check_files = super::button_row(
                ui,
                Id::unique(("settings", "files")),
                "Check system files",
                text,
                label,
                Look::Secondary,
                !running,
            )
            .clicked();
            result_line(ui, if page.files.is_some() { Some(waiting) } else { page.files_text.as_deref() });
            ui.add_space(8.0);
            ui.separator();
            ui.add_space(8.0);
            let text = "Repairs Windows' own copy of its files first, then the files. Use it when checking the \
                        files isn't enough. Takes up to an hour.";
            let label = if page.repair.is_some() { "Waiting\u{2026}" } else { "Start repair" };
            repair = super::button_row(
                ui,
                Id::unique(("settings", "repair")),
                "Repair Windows",
                text,
                label,
                Look::Secondary,
                !running,
            )
            .clicked();
            result_line(ui, if page.repair.is_some() { Some(waiting) } else { page.repair_text.as_deref() });
            ui.add_space(8.0);
            ui.separator();
            ui.add_space(8.0);
            let text = "Forgets the website addresses Windows remembered. Helps when a site won't load or opens the \
                        wrong page. Nothing else changes.";
            let label = if page.dns.is_some() { "Waiting\u{2026}" } else { "Clear" };
            dns = super::button_row(
                ui,
                Id::unique(("settings", "dns")),
                "Clear DNS cache",
                text,
                label,
                Look::Secondary,
                !running,
            )
            .clicked();
            result_line(ui, if page.dns.is_some() { Some(waiting) } else { page.dns_text.as_deref() });
            ui.add_space(8.0);
            ui.separator();
            ui.add_space(8.0);
            let text = "Erases a USB stick or memory card and sets it up again, for when it acts up.";
            usb = super::button_row(
                ui,
                Id::unique(("settings", "usb")),
                "Reset a USB drive",
                text,
                "Open",
                Look::Quiet,
                true,
            )
            .clicked();
            ui.add_space(8.0);
            ui.separator();
            ui.add_space(8.0);
            let text = "What Update Check changed on this PC, and a way to undo it.";
            let id = Id::unique(("settings", "changes"));
            changes = super::button_row(ui, id, "Changes", text, "Open", Look::Quiet, true).clicked();
        });
        if check_files && !self.settings.tool_running() {
            self.settings.files_text = None;
            self.settings.files = Some(Task::spawn(&self.ctx, "check files", system::check_system_files));
        }
        if repair && !self.settings.tool_running() {
            self.settings.repair_text = None;
            self.settings.repair = Some(Task::spawn(&self.ctx, "repair", system::repair_windows));
        }
        if dns && !self.settings.tool_running() {
            self.settings.dns_text = None;
            self.settings.dns = Some(Task::spawn(&self.ctx, "clear dns", system::flush_dns));
        }
        if usb {
            self.actions.push(Action::Page(Page::Usb));
        }
        if changes {
            self.actions.push(Action::Page(Page::Changes));
        }
    }
}

/// The room it takes to have the reminder's day and time side by side.
const SIDE_BY_SIDE: f32 = 330.0;

/// Puts the keyboard back on a list that Escape closes. egui would leave it nowhere, and Tab start over at the top.
fn keep_the_keyboard(ui: &Ui, list: &egui::InnerResponse<Option<()>>) {
    if list.inner.is_some() && ui.input(|input| input.key_pressed(Key::Escape)) {
        list.response.request_focus();
    }
}

/// The day and the time of the reminder, each to pick from a list, one below the other on a narrow page.
fn schedule(ui: &mut Ui, weekday: &mut u32, hour: &mut u32) {
    let muted = ui::palette(ui.ctx()).muted;
    let label = |ui: &mut Ui, text| ui.label(RichText::new(text).font(ui::regular(13.0)).color(muted)).id;
    let mut day = |ui: &mut Ui| {
        let label = label(ui, "Day");
        let picked = state::WEEKDAYS[*weekday as usize];
        let days = ComboBox::from_id_salt("weekday").width(140.0).selected_text(picked).show_ui(ui, |ui| {
            for (index, name) in state::WEEKDAYS.iter().enumerate() {
                ui::keep_in_view(&ui.selectable_value(weekday, index as u32, *name));
            }
        });
        keep_the_keyboard(ui, &days);
        ui::keep_in_view(&days.response.labelled_by(label));
    };
    let mut time = |ui: &mut Ui| {
        let label = label(ui, "Time");
        let picked = format!("{hour:02}:00");
        let hours = ComboBox::from_id_salt("hour").width(90.0).selected_text(picked).show_ui(ui, |ui| {
            for option in 0..24 {
                ui::keep_in_view(&ui.selectable_value(hour, option, format!("{option:02}:00")));
            }
        });
        keep_the_keyboard(ui, &hours);
        ui::keep_in_view(&hours.response.labelled_by(label));
    };
    if ui.available_width() < SIDE_BY_SIDE {
        ui.horizontal(day);
        ui.horizontal(time);
    } else {
        ui.horizontal(|ui| {
            day(ui);
            ui.add_space(16.0);
            time(ui);
        });
    }
}

/// What came of a tool, under its row.
fn result_line(ui: &mut Ui, text: Option<&str>) {
    if let Some(text) = text {
        let p = ui::palette(ui.ctx());
        ui.add_space(6.0);
        ui::text(ui, text, ui::regular(12.0), p.accent_label);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::tests::temp_dir;

    #[test]
    fn the_list_of_hours_follows_the_keyboard() {
        let ctx = egui::Context::default();
        ui::install(&ctx);
        let mut time = 0.0;
        let mut frame = |key: Option<Key>| {
            let window = Rect::from_min_size(pos2(0.0, 0.0), vec2(460.0, 520.0));
            let press = |key| egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            };
            let events = key.into_iter().map(press).collect();
            let input = egui::RawInput { screen_rect: Some(window), time: Some(time), events, ..Default::default() };
            time += 0.1;
            let mut output = ctx.run_ui(input, |ui| schedule(ui, &mut 0, &mut 9));
            output.textures_delta.clear();
            ctx.memory(|memory| memory.focused())
        };
        frame(None);
        frame(Some(Key::Tab));
        let hours = frame(Some(Key::Tab));
        frame(Some(Key::Escape));
        // To the time, then its list opened and gone through.
        for key in [&[Key::Tab, Key::Tab, Key::Space][..], &[Key::Tab; 24]].concat() {
            frame(Some(key));
            for _ in 0..10 {
                frame(None);
            }
            let focused = ctx.memory(|memory| memory.focused()).and_then(|id| ctx.read_response(id)).unwrap();
            assert_eq!(focused.interact_rect, focused.rect, "cut off");
        }
        assert!(egui::Popup::is_any_open(&ctx));
        // Closed without picking anything, the list still has the keyboard.
        frame(Some(Key::Escape));
        assert!(!egui::Popup::is_any_open(&ctx));
        assert!(hours.is_some());
        assert_eq!([frame(None), frame(None)], [hours; 2]);
    }

    #[test]
    fn day_and_time_fit_a_narrow_page() {
        let ctx = egui::Context::default();
        ui::install(&ctx);
        let size = |width: f32| {
            let window = Rect::from_min_size(pos2(0.0, 0.0), vec2(width, 400.0));
            let input = egui::RawInput { screen_rect: Some(window), ..Default::default() };
            let mut size = vec2(0.0, 0.0);
            let mut output =
                ctx.run_ui(input, |ui| size = ui.scope(|ui| schedule(ui, &mut 2, &mut 9)).response.rect.size());
            output.textures_delta.clear();
            size
        };
        let (wide, narrow) = (size(SIDE_BY_SIDE), size(200.0));
        assert!(wide.x <= SIDE_BY_SIDE, "{wide}");
        assert!(narrow.x <= 200.0, "{narrow}");
        assert!(narrow.y > wide.y * 1.5, "{narrow} below each other, {wide} side by side");
    }

    #[test]
    fn a_screen_reader_hears_which_list_is_which() {
        let ctx = egui::Context::default();
        ui::install(&ctx);
        ctx.enable_accesskit();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| schedule(ui, &mut 0, &mut 9));
        output.textures_delta.clear();
        let nodes = output.platform_output.accesskit_update.take().unwrap().nodes;
        let labels: Vec<&str> = nodes
            .iter()
            .filter(|(_, node)| node.role() == egui::accesskit::Role::ComboBox)
            .flat_map(|(_, list)| list.labelled_by())
            .filter_map(|id| nodes.iter().find(|(other, _)| other == id)?.1.value())
            .collect();
        assert_eq!(labels, ["Day", "Time"]);
    }

    #[test]
    fn a_step_says_what_it_opens() {
        assert_eq!(opens_text("ms-settings:windowsupdate"), "Opens Windows Update in Settings");
        assert_eq!(opens_text("winget upgrade --all"), "Updates desktop apps with winget");
        assert_eq!(opens_text("https://example.com"), "Opens https://example.com");
    }

    #[test]
    fn a_tool_says_whether_it_started() {
        assert_eq!(started_text(Some(Ok(true))).unwrap(), "Started in a new window. Follow its progress there.");
        assert_eq!(started_text(Some(Ok(false))).unwrap(), "Nothing started: Windows didn't get administrator rights.");
        assert_eq!(started_text(Some(Err("No cmd.exe".to_owned()))).unwrap_err(), "No cmd.exe");
        assert!(started_text(None).is_ok());
    }

    #[test]
    fn in_a_new_week_a_newer_version_is_looked_for_once() {
        // Wanted, possible, busy and due, then whether it looks, whether it is still wanted, and whether it asked
        // when the last look was.
        for (case, expected) in [
            ((true, true, false, true), (true, false, true)),
            ((true, true, false, false), (false, true, true)),
            ((true, true, true, true), (false, true, false)),
            ((true, false, false, true), (false, false, false)),
            ((true, false, true, true), (false, false, false)),
            ((false, true, false, true), (false, false, false)),
        ] {
            let (wanted, possible, busy, due) = case;
            let mut wanted = wanted.then(Instant::now);
            let mut asked = false;
            let looks = looks_now(
                &mut wanted,
                possible,
                || busy,
                || {
                    asked = true;
                    due
                },
            );
            assert_eq!((looks, wanted.is_some(), asked), expected, "{case:?}");
        }
        let later = Some(Instant::now() + LOOK_AGAIN);
        let mut wanted = later;
        assert!(!looks_now(&mut wanted, true, || false, || panic!("it isn't time yet")));
        assert_eq!(wanted, later);
    }

    #[test]
    fn a_game_puts_the_look_off_without_noting_a_try() {
        let dir = temp_dir("update-in-a-game");
        let mut wanted = Some(Instant::now());
        let due = || updater::due(&dir, &state::local_now());
        assert!(!looks_now(&mut wanted, true, || true, due));
        assert_eq!(std::fs::read_dir(&*dir).unwrap().count(), 0);
        assert!(looks_now(&mut wanted, true, || false, due));
        assert_eq!(std::fs::read_dir(&*dir).unwrap().count(), 1);
    }
}
