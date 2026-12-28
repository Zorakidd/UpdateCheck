//! The Apps tab: the apps that came with Windows or the PC and can still go, ticked off and removed for this
//! account in one go, and how to remove the few that only Settings can. Services and features of the whole PC,
//! and what Windows installs in new accounts, go with them, as administrator.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use eframe::egui;
use egui::{Id, Rect, Role, Sense, Ui, WidgetInfo, pos2, vec2};

use super::checklist::Tone;
use super::{Action, App, Page, Registry, Tab, Task, finished};
use crate::apps::{self, Scan};
use crate::tidy::Area;
use crate::ui::{self, Look};
use crate::{applog, state};

/// A scan this recent is still right when the tab is opened again.
const FRESH_FOR: Duration = Duration::from_secs(5);
/// Away from the tab, coming back to the window looks again after this long: apps may have been installed or
/// removed in the meantime.
const FOCUS_RESCAN: Duration = Duration::from_secs(60);
/// A scan usually takes a second or two. After this long the tab says that Windows is slow to answer; the window draws
/// itself about once a minute anyway.
const SLOW: Duration = Duration::from_secs(60);
/// The page in Settings that removes the apps the guides are about.
const INSTALLED_APPS: &str = "ms-settings:appsfeatures";
const IGNORE_HINT: &str =
    "Keep this app: the tab no longer offers it, and nothing counts it. It is listed at the end, to show again.";

/// What a button in the summary at the top ticks.
#[derive(Clone, Copy)]
enum Selection {
    All,
    Recommended,
    Nothing,
}

#[derive(Default)]
pub(super) struct AppsPage {
    scan: Option<Result<Scan, String>>,
    scanning: Option<Task<Result<Scan, String>>>,
    /// When the scan running began.
    scanning_since: Option<Instant>,
    scanned_at: Option<Instant>,
    /// Whether to look again once the scan running ends, since what it finds may be out of date by then.
    again: bool,
    /// The apps ticked for removal, by package.
    selected: BTreeSet<String>,
    removal: Option<Task<Vec<apps::Outcome>>>,
    /// Which of the apps being removed is being removed now.
    removal_at: Arc<AtomicUsize>,
    removal_names: Vec<String>,
    result: Option<String>,
    /// Turning Resume or the startup apps on again.
    turning_on: Option<Task<(apps::Switch, std::io::Result<()>)>>,
    /// Whether the end of the tab shows what is turned off, and what is ignored.
    off_shown: bool,
    ignored_shown: bool,
}

impl App {
    /// Whether the window shows what the scan finds: on the Apps tab, or on the checklist's step for it.
    pub(super) fn apps_shown(&self) -> bool {
        self.tab == Tab::Apps || self.state.steps.iter().any(|step| step.id == state::APPS_STEP)
    }

    pub(super) fn start_scan(&mut self) {
        if self.apps.removal.is_some() {
            // Removing ends with a scan of its own.
            return;
        }
        if self.apps.scanning.is_some() {
            self.apps.again = true;
            return;
        }
        self.apps.scanning = Some(Task::spawn(&self.ctx, "app scan", apps::scan));
        self.apps.scanning_since = Some(Instant::now());
        // Whether removed apps can come back from it.
        self.look_for_store();
    }

    /// Forgets what the last scan found, and looks again where the window shows it.
    pub(super) fn forget_the_apps_found(&mut self) {
        if self.apps.removal.is_some() {
            // Removing ends with a scan of its own.
            return;
        }
        self.apps.scan = None;
        self.apps.scanned_at = None;
        if self.apps_shown() {
            self.start_scan();
        }
    }

    /// A scan running, as one an Open just started on coming back to the window, is as fresh as needed.
    pub(super) fn apps_visited(&mut self) {
        if self.apps.scanning.is_none() && self.apps.scanned_at.is_none_or(|at| at.elapsed() > FRESH_FOR) {
            self.start_scan();
        }
        self.look_at(Area::Privacy);
        // Once is enough: nothing changes these behind the app's back.
        if !self.looked_at(Area::Tweaks) {
            self.look_at(Area::Tweaks);
        }
    }

    pub(super) fn apps_focus_gained(&mut self) {
        let on_tab = self.page == Page::Main && self.tab == Tab::Apps;
        let fresh = if on_tab { FRESH_FOR } else { FOCUS_RESCAN };
        if self.apps_shown()
            && self.apps.scanning.is_none()
            && self.apps.scanned_at.is_none_or(|at| at.elapsed() > fresh)
        {
            self.start_scan();
        }
        if on_tab {
            self.look_at(Area::Privacy);
        }
    }

    pub(super) fn removing_apps(&self) -> bool {
        self.apps.removal.is_some()
    }

    pub(super) fn collect_apps(&mut self) {
        if let Some(result) = finished(&mut self.apps.scanning) {
            let scan = result.unwrap_or_else(|| Err("Looking for apps stopped unexpectedly.".to_owned()));
            match &scan {
                Ok(scan) => match &scan.unlisted {
                    // The apps are most likely still there, so what was ticked stays ticked for when they come back.
                    Some(error) => applog::warning("apps", error),
                    None => {
                        let installed: BTreeSet<&str> = scan.apps.iter().map(|app| app.package.as_str()).collect();
                        self.apps.selected.retain(|package| installed.contains(package.as_str()));
                    }
                },
                Err(error) => applog::warning("apps", format!("Couldn't look for apps: {error}")),
            }
            self.apps.scan = Some(scan);
            self.apps.scanned_at = Some(Instant::now());
            if std::mem::take(&mut self.apps.again) {
                self.start_scan();
            }
        }
        if let Some(outcomes) = finished(&mut self.apps.removal) {
            self.apps.result = Some(match outcomes {
                Some(outcomes) => apps::result_text(&self.apps.removal_names, &outcomes),
                None => "Removing apps stopped unexpectedly. The log may say how far it got.".to_owned(),
            });
            self.apps.selected.clear();
            self.apps.removal_names.clear();
            // Windows may wait for a restart now.
            self.registry = Registry::read();
            self.start_scan();
        }
        if let Some(result) = finished(&mut self.apps.turning_on) {
            match result {
                Some((_, Ok(()))) => {}
                Some((switch, Err(error))) => {
                    let name = switch.name();
                    let them = if switch == apps::Switch::Startup { "them" } else { "it" };
                    applog::warning("apps", format!("Couldn't turn on {name}: {error}"));
                    let text = format!("Windows couldn't turn {them} on: {error}");
                    self.message(format!("Couldn't turn on {name}"), text);
                }
                None => self.message("Couldn't turn it on", "Turning it on stopped unexpectedly."),
            }
            self.start_scan();
        }
    }

    pub(super) fn start_removal(&mut self, chosen: Vec<apps::App>, no_store: bool) {
        if self.apps.removal.is_some() || chosen.is_empty() {
            return;
        }
        self.apps.result = None;
        self.apps.removal_names = chosen.iter().map(|app| app.name.clone()).collect();
        let at = self.apps.removal_at.clone();
        at.store(0, Ordering::Relaxed);
        let ctx = self.ctx.clone();
        self.apps.removal = Some(Task::spawn(&self.ctx, "app removal", move || {
            apps::remove_all(&chosen, no_store, |index| {
                at.store(index, Ordering::Relaxed);
                ctx.request_repaint();
            })
        }));
    }

    /// The part of the checklist's line for the apps step, such as "5 apps can still be removed".
    pub(super) fn apps_meta(&self) -> Option<(String, Tone)> {
        if self.apps.removal.is_some() {
            return Some(("removing apps\u{2026}".to_owned(), Tone::Plain));
        }
        match &self.apps.scan {
            Some(Ok(scan)) => found_text(&scan.without(&self.state.ignored_apps)),
            // The tab says what went wrong; the checklist has nothing to add that would help.
            Some(Err(_)) => None,
            None => self.apps.scanning.is_some().then(|| ("looking for apps\u{2026}".to_owned(), Tone::Plain)),
        }
    }

    /// The apps ticked for removal, in the order the tab lists them.
    fn chosen_apps(&self) -> Vec<apps::App> {
        match &self.apps.scan {
            Some(Ok(scan)) => scan
                .apps
                .iter()
                .filter(|app| self.apps.selected.contains(&app.package) && !app.is_ignored(&self.state.ignored_apps))
                .cloned()
                .collect(),
            _ => Vec::new(),
        }
    }

    /// Sets an app aside: the tab no longer offers it, and neither the tab nor the checklist counts it.
    fn ignore_app(&mut self, key: String) {
        self.apps.selected.remove(&key);
        self.state.ignored_apps.insert(key);
        self.save();
    }

    fn offer_again(&mut self, keys: &[String]) {
        for key in keys {
            self.state.ignored_apps.remove(key);
        }
        self.save();
    }

    pub(super) fn apps_tab(&mut self, ui: &mut Ui) {
        let p = ui::palette(ui.ctx());
        let removal = self.apps.removal.as_ref().map(|_| {
            let total = self.apps.removal_names.len();
            let index = self.apps.removal_at.load(Ordering::Relaxed).min(total.saturating_sub(1));
            (self.apps.removal_names.get(index).cloned().unwrap_or_default(), index, total)
        });
        let removing = removal.is_some();
        let scanning = self.apps.scanning.is_some();
        // What the scan found, less the apps set aside with Ignore.
        let offered = match &self.apps.scan {
            Some(Ok(scan)) => Some(scan.without(&self.state.ignored_apps)),
            _ => None,
        };
        let recommended: Vec<String> = offered
            .iter()
            .flat_map(|scan| scan.apps.iter().filter(|app| app.recommended).map(|app| app.package.clone()))
            .collect();
        let mut retry = false;
        let mut open_log = false;
        let mut select = None;
        let rescan_row = |ui: &mut Ui, title: &str, error: &str| {
            let id = Id::unique("rescan");
            super::button_row(ui, id, title, error, "Try again", Look::Secondary, !scanning).clicked()
        };

        ui::card(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            if let Some((name, index, total)) = &removal {
                ui::text(ui, format!("Removing {name}\u{2026}"), ui::bold(15.0), p.text);
                ui.add_space(2.0);
                let text = format!("App {} of {total}. Keep the window open until it is done.", index + 1);
                ui::text(ui, text, ui::regular(12.0), p.muted);
                ui.add_space(10.0);
                ui::progress(ui, Id::unique("removal"), *index as f32 / (*total).max(1) as f32, p.accent);
                return;
            }
            match (&offered, &self.apps.scan) {
                (None, Some(Err(error))) => {
                    retry = rescan_row(ui, "Couldn't look for apps", error);
                }
                (None, _) => {
                    let since = self.apps.scanning_since.map(|since| since.elapsed());
                    ui::text(ui, looking_text(since.unwrap_or_default()), ui::bold(15.0), p.text);
                }
                (Some(scan), _) => {
                    if let Some(error) = &scan.unlisted {
                        retry = rescan_row(ui, "Couldn't look for all apps", error);
                        ui.add_space(12.0);
                        ui.separator();
                        ui.add_space(8.0);
                    }
                    // Select all, while not every app is, and one button that selects the recommended apps or
                    // clears what is selected.
                    let mut buttons = Vec::new();
                    if !scan.apps.iter().all(|app| self.apps.selected.contains(&app.package)) {
                        buttons.push(("Select all", Selection::All));
                    }
                    if scan.apps.iter().any(|app| self.apps.selected.contains(&app.package)) {
                        buttons.push(("Clear selection", Selection::Nothing));
                    } else if !recommended.is_empty() && recommended.len() < scan.apps.len() {
                        // With every app recommended, Select all selects the same.
                        buttons.push(("Select recommended", Selection::Recommended));
                    }
                    let breakdown = scan.breakdown();
                    if !buttons.is_empty() {
                        let looks: Vec<_> = buttons.iter().map(|&(label, _)| (label, Look::Secondary)).collect();
                        let responses =
                            super::buttons_row(ui, Id::unique("select"), &scan.summary(), &breakdown, &looks, true);
                        let clicked = responses.iter().position(|response| response.clicked());
                        select = clicked.map(|index| buttons[index].1);
                    } else {
                        ui::text(ui, scan.summary(), ui::bold(14.0), p.text);
                        if !breakdown.is_empty() {
                            ui.add_space(2.0);
                            ui::text(ui, breakdown, ui::regular(12.0), p.muted);
                        }
                    }
                }
            }
            if let Some(result) = &self.apps.result {
                ui.add_space(12.0);
                ui.separator();
                ui.add_space(8.0);
                open_log =
                    super::button_row(ui, Id::unique("open-log"), result, "", "Open log", Look::Quiet, true).clicked();
            }
        });

        if retry {
            self.start_scan();
        }
        if open_log {
            self.actions.push(Action::OpenUrl(apps::log_path().display().to_string()));
        }
        match (select, &offered) {
            (Some(Selection::All), Some(scan)) => {
                self.apps.selected.extend(scan.apps.iter().map(|app| app.package.clone()))
            }
            (Some(Selection::Recommended), _) => self.apps.selected.extend(recommended),
            (Some(Selection::Nothing), _) => self.apps.selected.clear(),
            _ => {}
        }

        ui.add_space(12.0);
        self.privacy_row(ui);
        self.tweaks_row(ui);

        let Some(scan) = offered else { return };
        let ignored = match &self.apps.scan {
            Some(Ok(scan)) => scan.ignored(&self.state.ignored_apps),
            _ => Vec::new(),
        };
        let mut ignore = None;
        let (pc, account): (Vec<apps::App>, Vec<apps::App>) =
            scan.apps.into_iter().partition(apps::App::is_for_whole_pc);
        let (recommended, others): (Vec<apps::App>, Vec<apps::App>) =
            account.into_iter().partition(|app| app.recommended);
        if !recommended.is_empty() {
            ui::section(ui, "Recommended to remove", 18.0);
            ignore = ignore.or(self.app_list(ui, &recommended, !removing));
        }
        if !others.is_empty() {
            ui::section(ui, "Other apps", 18.0);
            ui::text(ui, "Remove these only if you don't use them.", ui::regular(12.0), p.muted);
            ui.add_space(6.0);
            ignore = ignore.or(self.app_list(ui, &others, !removing));
        }
        if !pc.is_empty() {
            ui::section(ui, "For the whole PC", 18.0);
            let text = "Services, features and apps for every account on this PC. Windows asks once for \
                        administrator rights.";
            ui::text(ui, text, ui::regular(12.0), p.muted);
            ui.add_space(6.0);
            ignore = ignore.or(self.app_list(ui, &pc, !removing));
        }
        if !scan.pc_leaving.is_empty() {
            let names: Vec<&str> = scan.pc_leaving.iter().map(|part| part.name()).collect();
            let (are, whose) = if names.len() == 1 { ("is", "Its") } else { ("are", "Their") };
            ui.add_space(if pc.is_empty() { 18.0 } else { 8.0 });
            ui::card(p).show(ui, |ui| {
                ui.set_width(ui.available_width());
                let title = format!("{} {are} removed", apps::and_list(&names));
                ui::text(ui, title, ui::bold(14.0), p.text);
                ui.add_space(2.0);
                let text = format!("{whose} last files go when you restart the PC. Choose Restart, not Shut down.");
                ui::text(ui, text, ui::regular(12.0), p.muted);
            });
        }
        if !scan.guides.is_empty() {
            ui::section(ui, "Remove in Settings", 18.0);
            ui::text(ui, "Only Settings can remove these. Open it, then follow the steps.", ui::regular(12.0), p.muted);
            ui.add_space(6.0);
            let mut open_settings = false;
            for (index, guide) in scan.guides.iter().enumerate() {
                if index > 0 {
                    ui.add_space(8.0);
                }
                ui::card(p).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui::text(ui, &guide.name, ui::bold(14.0), p.text);
                    ui.add_space(2.0);
                    ui::text(ui, &guide.steps, ui::regular(12.0), p.muted);
                    if !guide.note.is_empty() {
                        ui.add_space(6.0);
                        ui::text(ui, guide.note, ui::regular(12.0), p.muted);
                    }
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        open_settings |= ui::button(ui, "Open Settings", Look::Secondary).clicked();
                        ui.add_space(4.0);
                        if ui::button(ui, "Ignore", Look::Quiet).on_hover_text(IGNORE_HINT).clicked() {
                            ignore = Some(guide.name.clone());
                        }
                    });
                });
            }
            if open_settings {
                self.actions.push(Action::OpenForStep { target: INSTALLED_APPS.to_owned(), step: state::APPS_STEP });
            }
        }
        let mut turn_on = None;
        let mut turned_off = Vec::new();
        if scan.resume_off {
            let text = "Part of Windows, so turned off for your account. Windows starts it again at the next sign-in \
                        after you turn it on."
                .to_owned();
            turned_off.push((apps::Switch::Resume, text));
        }
        if !scan.startup_off.is_empty() {
            let (verb, them) = if scan.startup_off.len() == 1 { ("starts", "it") } else { ("start", "them") };
            let names = apps::and_list(&scan.startup_off);
            let text = format!(
                "{names} no longer {verb} with Windows, and {verb} again at the next sign-in after you turn {them} on."
            );
            turned_off.push((apps::Switch::Startup, text));
        }
        if !turned_off.is_empty() {
            ui.add_space(18.0);
            let title = format!("Turned off ({})", turned_off.len());
            let text = "Turned off instead of removed, to turn on again.";
            ui::card(p).show(ui, |ui| {
                ui.set_width(ui.available_width());
                let enabled = !removing && self.apps.turning_on.is_none();
                fold(ui, "turned-off", &title, text, &mut self.apps.off_shown);
                for (switch, text) in turned_off.iter().filter(|_| self.apps.off_shown) {
                    ui.add_space(12.0);
                    let id = Id::unique(("turn-on", switch.name()));
                    if super::button_row(ui, id, switch.name(), text, "Turn on", Look::Secondary, enabled).clicked() {
                        turn_on = Some(*switch);
                    }
                }
            });
        }
        let mut show_again = None;
        if !ignored.is_empty() {
            ui.add_space(if turned_off.is_empty() { 18.0 } else { 8.0 });
            let title = format!("Ignored ({})", ignored.len());
            ui::card(p).show(ui, |ui| {
                ui.set_width(ui.available_width());
                let text = "Kept, and no longer offered or counted.";
                fold(ui, "ignored", &title, text, &mut self.apps.ignored_shown);
                for (keys, name) in ignored.iter().filter(|_| self.apps.ignored_shown) {
                    ui.add_space(8.0);
                    if ignored_row(ui, Id::unique(("show-again", keys)), name) {
                        show_again = Some(keys.clone());
                    }
                }
            });
        }
        if let Some(key) = ignore {
            self.ignore_app(key);
        }
        if let Some(keys) = show_again {
            self.offer_again(&keys);
        }
        if let Some(switch) = turn_on {
            self.turn_on(switch);
        }
    }

    /// Turns Resume or the startup apps on in the background.
    fn turn_on(&mut self, switch: apps::Switch) {
        if self.apps.turning_on.is_none() {
            let work = move || (switch, switch.turn_on());
            self.apps.turning_on = Some(Task::spawn(&self.ctx, &format!("turning on {}", switch.name()), work));
        }
    }

    /// The apps of one list, each with its check box and an Ignore button. Returns the app to ignore, if one was.
    fn app_list(&mut self, ui: &mut Ui, list: &[apps::App], enabled: bool) -> Option<String> {
        let p = ui::palette(ui.ctx());
        let mut ignore = None;
        ui::card(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add_enabled_ui(enabled, |ui| {
                for (index, app) in list.iter().enumerate() {
                    if index > 0 {
                        ui.add_space(8.0);
                    }
                    let mut on = self.apps.selected.contains(&app.package);
                    let id = Id::unique(("ignore", &app.package));
                    let (row, button) = ui::check_row_with_button(ui, &mut on, &app.name, &app.note, id, "Ignore");
                    if row.clicked() {
                        if on {
                            self.apps.selected.insert(app.package.clone());
                        } else {
                            self.apps.selected.remove(&app.package);
                        }
                    }
                    if button.on_hover_text(IGNORE_HINT).clicked() {
                        ignore = Some(app.package.clone());
                    }
                }
            });
        });
        ignore
    }

    /// The Apps tab's footer, which removes what is ticked and stays in view however far the list scrolls.
    pub(super) fn apps_footer(&mut self, ui: &mut Ui) {
        let chosen = self.chosen_apps();
        let count = chosen.len();
        let removing = self.apps.removal.is_some();
        let (title, text) = if removing {
            ("Removing apps\u{2026}".to_owned(), "Keep the window open until it is done.")
        } else if count == 0 {
            ("Nothing selected".to_owned(), "Tick what you don't use.")
        } else {
            let title = if count == 1 { "1 app selected".to_owned() } else { format!("{count} apps selected") };
            (title, what_it_takes(&chosen, self.no_store == Some(true)))
        };
        let label = if count == 0 { "Remove selected".to_owned() } else { format!("Remove selected ({count})") };
        let row = super::button_row(
            ui,
            Id::unique("remove-apps"),
            &title,
            text,
            &label,
            Look::Danger,
            count > 0 && !removing,
        );
        if row.clicked() {
            self.actions.push(Action::AskRemoveApps(chosen));
        }
    }
}

/// What the tab says while the first scan has been running for this long.
fn looking_text(running: Duration) -> &'static str {
    if running < SLOW {
        "Looking for apps\u{2026}"
    } else {
        "Windows is taking longer than usual to list the apps\u{2026}"
    }
}

/// What the checklist says about what the scan found. Nothing where Windows couldn't list the apps and the rest is
/// gone, as the tab says what went wrong.
fn found_text(offered: &Scan) -> Option<(String, Tone)> {
    match offered.count() {
        0 if offered.unlisted.is_some() => None,
        0 => Some((offered.summary(), Tone::Good)),
        _ => Some((offered.summary(), Tone::ToDo)),
    }
}

/// What removing these apps, at least one, asks of the user. A PC without a Microsoft Store may have no way back.
fn what_it_takes(chosen: &[apps::App], no_store: bool) -> &'static str {
    let pc = chosen.iter().filter(|app| app.is_for_whole_pc()).count();
    let for_new = chosen.iter().any(|app| !app.for_new().is_empty());
    match chosen.len() {
        _ if chosen.iter().any(apps::App::is_onedrive) => match pc > 0 || for_new {
            true => "Windows asks for administrator rights, and OneDrive's own uninstaller asks once more.",
            false => "OneDrive's own uninstaller asks for administrator rights.",
        },
        count if pc == count => "For the whole PC, so Windows asks once for administrator rights.",
        _ if pc > 0 => "Some are for the whole PC, so Windows asks once for administrator rights.",
        1 if for_new => "Windows asks once for administrator rights, to keep it out of new accounts too.",
        _ if for_new => "Windows asks once for administrator rights, to keep them out of new accounts too.",
        _ if no_store => "Only your account is affected. You are asked first.",
        _ => "Only your account is affected. You are asked first, and told how to get it back.",
    }
}

/// The head of a list that is folded until it is asked for.
fn fold(ui: &mut Ui, id: &str, title: &str, text: &str, shown: &mut bool) {
    let button = if *shown { "Fold up" } else { "Show" };
    if super::button_row(ui, Id::unique(("fold", id)), title, text, button, Look::Quiet, true).clicked() {
        *shown = !*shown;
    }
}

/// An app set aside with Ignore, and the button that offers it again. Returns whether the button was clicked.
fn ignored_row(ui: &mut Ui, id: Id, name: &str) -> bool {
    let p = ui::palette(ui.ctx());
    let size = ui::button_size(ui, "Show again", Look::Quiet);
    let width = ui.available_width();
    let galley = ui.painter().layout(name.to_owned(), ui::regular(13.0), p.text, (width - size.x - 16.0).max(80.0));
    let (rect, response) = ui.allocate_exact_size(vec2(width, galley.size().y.max(size.y)), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, name));
    let text_top = rect.center().y - galley.size().y / 2.0;
    ui.painter().galley(pos2(rect.left(), text_top), galley, p.text);
    let place = Rect::from_min_size(pos2(rect.right() - size.x, rect.center().y - size.y / 2.0), size);
    let button = ui::named_button(ui, place, id, "Show again", || ui::spoken("Show again", name), Look::Quiet, true);
    ui::keep_row_in_view(ui, rect, &button);
    button.on_hover_text(format!("Offers {name} again, and counts it")).clicked()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apps::App as Offer;
    use crate::services::Part;

    #[test]
    fn the_checklist_calls_the_apps_done_only_if_windows_listed_them() {
        let unlisted = Some("Windows couldn't list the apps: Access is denied.".to_owned());
        let left = vec![Offer::onedrive()];
        let tone = |scan: Scan| found_text(&scan).map(|(_, tone)| tone);
        assert!(tone(Scan::default()) == Some(Tone::Good));
        assert!(tone(Scan { unlisted: unlisted.clone(), ..Scan::default() }).is_none());
        assert!(tone(Scan { apps: left.clone(), ..Scan::default() }) == Some(Tone::ToDo));
        assert!(tone(Scan { apps: left, unlisted, ..Scan::default() }) == Some(Tone::ToDo));
    }

    #[test]
    fn a_scan_that_takes_long_says_so() {
        for (seconds, long) in [(0, false), (10, false), (59, false), (60, true), (90, true)] {
            let text = looking_text(Duration::from_secs(seconds));
            assert_eq!(text.contains("longer than usual"), long, "after {seconds} seconds");
        }
    }

    #[test]
    fn the_footer_says_who_asks_for_administrator_rights() {
        let own = || Offer::listed("Microsoft.BingWeather", false);
        let spare = || Offer::listed("Microsoft.BingWeather", true);
        let part = || Offer::of_part(Part::all().next().unwrap());
        for (chosen, text) in [
            (vec![own()], "Only your account is affected."),
            (vec![spare()], "to keep it out of new accounts too."),
            (vec![own(), spare()], "to keep them out of new accounts too."),
            (vec![part()], "For the whole PC, so Windows asks once"),
            (vec![own(), part()], "Some are for the whole PC, so Windows asks once"),
            (vec![Offer::copilot()], "For the whole PC, so Windows asks once"),
            (vec![spare(), Offer::copilot()], "Some are for the whole PC, so Windows asks once"),
            (vec![Offer::onedrive()], "OneDrive's own uninstaller asks for administrator rights."),
            (vec![own(), Offer::onedrive()], "OneDrive's own uninstaller asks for administrator rights."),
            (vec![spare(), Offer::onedrive()], "OneDrive's own uninstaller asks once more."),
            (vec![part(), Offer::onedrive()], "OneDrive's own uninstaller asks once more."),
        ] {
            for no_store in [false, true] {
                let shown = what_it_takes(&chosen, no_store);
                assert!(shown.contains(text), "{shown}");
                assert!(!no_store || !shown.contains("get it back"), "{shown}");
            }
        }
    }
}
