//! The checklist tab: a card for each step, ticked off with a click anywhere on it, that says what the step
//! has waiting wherever the app can find that out.

use std::sync::Arc;

use chrono::NaiveDate;
use eframe::egui;
use egui::text::LayoutJob;
use egui::{
    Color32, CornerRadius, CursorIcon, Galley, Rect, Response, Role, Sense, Stroke, StrokeKind, TextFormat, Ui, Vec2,
    WidgetInfo, pos2, vec2,
};

use super::{Action, App, Page, tidy_page};
use crate::app_installer::Progress;
use crate::graphics::{Card, DriverStatus, Vendor};
use crate::pending::{self, Status};
use crate::protection::Health;
use crate::services::Start;
use crate::state::{self, State, Step};
use crate::tidy::{Area, Control, Item};
use crate::ui::{self, Look, Palette};
use crate::{cleanup, store, system, update_services};

/// Where a card's text begins, right of its check box.
const LEFT: f32 = 46.0;
/// The room above and below a card's text.
const PAD: f32 = 12.0;
/// The room between two cards, beside the one any two items have.
const GAP: f32 = 2.0;
/// Less free space than this on the system drive is worth freeing some up.
const LOW_SPACE: u64 = 20 * 1024 * 1024 * 1024;
/// How many of the upgrades waiting a card names before it only counts the rest.
const ITEMS_SHOWN: usize = 5;
/// The least width a card's text gets beside several buttons. With less, they go below it.
const BESIDE_BUTTONS: f32 = 200.0;
/// The steps that tick themselves off once their lookup finds nothing waiting. For Windows Update that includes
/// no restart still to make, for graphics every card's driver known to be up to date, for Microsoft Defender
/// protection updated within a day or another virus scanner in its place, and for Free up space at least
/// `LOW_SPACE` free and nothing left to clean up. Defender and Firewall also wait for Windows to find nothing wrong
/// with them. The Microsoft Store and backups have nothing the app can look up.
const TICKED_WHEN_NOTHING_WAITS: &[&str] = &[
    state::WINDOWS_UPDATE_STEP,
    state::DRIVERS_STEP,
    state::GRAPHICS_STEP,
    state::WINGET_STEP,
    state::DEFENDER_STEP,
    state::STORAGE_STEP,
    state::APPS_STEP,
    state::FIREWALL_STEP,
];
/// Protection updates this old or newer leave nothing for the Defender step to do.
const DEFENDER_FRESH: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);
/// The page about the firewall in Windows Security.
const FIREWALL_PAGE: &str = "windowsdefender://network";

/// What a button on a step's card does.
enum Press {
    Open,
    /// Stops getting App Installer, which the step's winget comes with.
    CancelWinget,
    CleanUp(Area, Vec<Item>),
    Folders,
    /// Turns on what Windows Update needs.
    TurnOn,
    /// Opens Windows' page about the firewall.
    Firewall,
}

/// How a part of a card's line under its title reads: as a plain fact, as something to do, or as good news.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tone {
    Plain,
    ToDo,
    Good,
}

impl Tone {
    fn color(self, p: &Palette) -> Color32 {
        match self {
            Tone::Plain => p.muted,
            Tone::ToDo => p.accent_label,
            Tone::Good => p.success_text,
        }
    }
}

/// What a graphics card's row says, and what its button does.
struct DriverRow {
    name: String,
    status: String,
    tone: Tone,
    /// Whether the driver needs installing, which makes the row's button the one to press.
    urgent: bool,
    button: String,
    vendor: Vendor,
    url: String,
}

/// A graphics card's row, laid out.
struct DriverLines {
    button: Vec2,
    name: Arc<Galley>,
    status: Arc<Galley>,
    height: f32,
}

/// The steps to tick off by themselves now: those of `TICKED_WHEN_NOTHING_WAITS` the checklist has, whose lookup
/// found nothing waiting, and that aren't ticked yet or were unticked by hand this week.
fn steps_to_tick(state: &State, status: impl Fn(&str) -> Status) -> Vec<&'static str> {
    TICKED_WHEN_NOTHING_WAITS
        .iter()
        .copied()
        .filter(|id| state.steps.iter().any(|step| step.id == *id))
        .filter(|id| !state.done.contains(*id) && !state.unticked.contains(*id))
        .filter(|id| status(id) == Status::NothingPending)
        .collect()
}

/// Whether the step asks for a restart. Windows Update's says so even if its search found nothing or failed: the restart
/// may be for a part of Windows that was removed or turned on, or be what gets Windows Update going again.
fn asks_for_restart(id: &str, status: Status, restart: bool) -> bool {
    match status {
        Status::RestartPending => true,
        Status::NothingPending | Status::CheckFailed => restart && id == state::WINDOWS_UPDATE_STEP,
        _ => false,
    }
}

/// Whether virus protection has something to do, and what its card says about it. `defender` is how Defender's service
/// starts, and `updated` when its protection last was. It steps back by itself for another scanner, and gets no
/// updates then.
fn virus_protection(
    health: Option<Health>,
    defender: Option<Start>,
    updated: Option<std::time::SystemTime>,
) -> (Status, Option<(&'static str, Tone)>) {
    let runs = matches!(defender, Some(Start::Auto | Start::DelayedAuto));
    match health {
        None => (Status::Checking, None),
        Some(Health::Attention) => {
            (Status::Pending(1), Some(("Windows says virus protection needs attention", Tone::ToDo)))
        }
        Some(Health::Good) if !runs => {
            (Status::NothingPending, Some(("another virus scanner protects this PC", Tone::Plain)))
        }
        Some(Health::Unknown) if defender == Some(Start::Disabled) => {
            (Status::Pending(1), Some(("Microsoft Defender is turned off on this PC", Tone::ToDo)))
        }
        Some(Health::Unknown) if !runs => (Status::CheckFailed, None),
        _ => match updated {
            // A time still to come counts as just now.
            Some(updated) if updated.elapsed().unwrap_or_default() <= DEFENDER_FRESH => (Status::NothingPending, None),
            Some(_) => (Status::Pending(1), None),
            None => (Status::CheckFailed, None),
        },
    }
}

impl App {
    /// Ticks off a step whose lookup found nothing waiting, such as Desktop apps when winget has no upgrades.
    pub(super) fn tick_steps_with_nothing_waiting(&mut self) {
        let ids = steps_to_tick(&self.state, |id| self.step_status(id));
        if ids.is_empty() {
            return;
        }
        let now = state::local_now();
        for id in ids {
            self.state.set_done(id, true, &now);
        }
        self.state.remember_waiting(|id| self.pending.found(id));
        self.save();
    }

    /// What a step's lookup found, for the steps that tick themselves off.
    fn step_status(&self, id: &str) -> Status {
        let found = |nothing: bool| if nothing { Status::NothingPending } else { Status::Pending(1) };
        match id {
            state::GRAPHICS_STEP => {
                let statuses: Vec<DriverStatus> =
                    self.drivers.cards.iter().map(|card| self.drivers.status(card)).collect();
                if statuses.is_empty() {
                    match self.drivers.detected() {
                        Some(true) => Status::NothingPending,
                        Some(false) => Status::CheckFailed,
                        None => Status::Checking,
                    }
                } else if statuses.iter().any(|status| matches!(status, DriverStatus::Checking)) {
                    Status::Checking
                } else {
                    found(statuses.iter().all(|status| matches!(status, DriverStatus::UpToDate(_))))
                }
            }
            state::STORAGE_STEP => match &self.storage {
                Some((_, free, _)) if *free < LOW_SPACE => Status::Pending(1),
                Some(_) if !self.tidying_in(Area::Space) => match self.found_in(Area::Space) {
                    Some(Ok(_)) => found(self.to_clean_up(Area::Space).is_empty()),
                    Some(Err(_)) => Status::CheckFailed,
                    None => Status::Checking,
                },
                _ => Status::Checking,
            },
            state::APPS_STEP => match self.apps_meta() {
                Some((_, tone)) => found(tone == Tone::Good),
                None => Status::Checking,
            },
            state::FIREWALL_STEP => match (self.protection.map(|now| now.firewall), self.found_in(Area::Firewall)) {
                (Some(Health::Attention), _) => Status::Pending(1),
                (None, _) | (_, None) => Status::Checking,
                (_, Some(Ok(items))) => found(items.is_empty()),
                (_, Some(Err(_))) => Status::CheckFailed,
            },
            state::DEFENDER_STEP => self.virus_protection().0,
            state::WINDOWS_UPDATE_STEP if self.updates_off(id) => Status::Pending(1),
            _ => match self.pending.status(id) {
                status if asks_for_restart(id, status, self.registry.restart) => Status::RestartPending,
                status => status,
            },
        }
    }

    fn virus_protection(&self) -> (Status, Option<(&'static str, Tone)>) {
        let health = self.protection.map(|now| now.antivirus);
        virus_protection(health, self.registry.defender_starts, self.registry.defender_updated)
    }

    fn firewall_needs_attention(&self) -> bool {
        self.protection.is_some_and(|now| now.firewall == Health::Attention)
    }

    /// Whether the step is Windows Update's and services it needs are turned off.
    fn updates_off(&self, id: &str) -> bool {
        id == state::WINDOWS_UPDATE_STEP && !self.registry.updates_off.is_empty()
    }

    pub(super) fn checklist(&mut self, ui: &mut Ui) {
        let p = ui::palette(ui.ctx());
        if self.state.steps.is_empty() {
            ui.add_space(40.0);
            ui.vertical_centered(|ui| {
                ui::text(ui, "No steps yet. Add some in Settings.", ui::regular(13.0), p.muted);
            });
            return;
        }
        let today = state::local_now().date_naive();
        // A copy, since drawing a card fills the app's caches, such as which graphics apps are installed.
        let steps = self.state.steps.clone();
        for (index, step) in steps.iter().enumerate() {
            if index > 0 {
                ui.add_space(GAP);
            }
            if step.id == state::GRAPHICS_STEP {
                self.graphics_card(ui, step, today);
            } else {
                self.step_card(ui, step, today);
            }
        }
    }

    fn step_card(&mut self, ui: &mut Ui, step: &Step, today: NaiveDate) {
        let p = ui::palette(ui.ctx());
        let done = self.state.done.contains(&step.id);
        let width = ui.available_width();
        let areas: &[Area] = match step.id.as_str() {
            state::STORAGE_STEP => &[Area::Space, Area::Windows],
            state::FIREWALL_STEP => &[Area::Firewall],
            state::WINDOWS_UPDATE_STEP if !self.updates_off(&step.id) => &[Area::Updates],
            _ => &[],
        };
        // From right to left.
        let mut presses = Vec::new();
        let opens = !step.action.trim().is_empty() || step.id == state::APPS_STEP;
        let winget = self.winget_for(step);
        let cancels = winget == Winget::SettingUp && self.winget_progress().is_some_and(Progress::stoppable);
        if cancels {
            presses.push(("Cancel", Press::CancelWinget));
        } else if opens && !self.lacks_store(step) {
            presses.push(("Open", Press::Open));
        } else if step.id == state::FIREWALL_STEP && self.firewall_needs_attention() {
            presses.push(("Open", Press::Firewall));
        }
        if cleanup::DEVELOPER && step.id == state::STORAGE_STEP {
            presses.push(("Big folders", Press::Folders));
        }
        for (area, label) in areas.iter().zip(["Clean up", "Clean up Windows"]) {
            let items = self.to_clean_up(*area);
            if !items.is_empty() && !self.tidy_waits(*area) {
                presses.push((label, Press::CleanUp(*area, items)));
            }
        }
        if self.updates_off(&step.id) && !self.tidy_waits(Area::Updates) {
            presses.push(("Turn on", Press::TurnOn));
        }
        // The button that deals with what waits stands out: Clean up or Turn on, or else Open.
        let meta = self.meta(step, today);
        let waits = meta.iter().any(|(_, tone)| *tone == Tone::ToDo);
        let deals = |press: &Press| matches!(press, Press::CleanUp(..) | Press::TurnOn);
        let first = presses.iter().position(|(_, press)| deals(press)).unwrap_or(0);
        let looks: Vec<Look> = (0..presses.len()).map(|index| look(waits && index == first)).collect();
        let sizes: Vec<Vec2> =
            presses.iter().zip(&looks).map(|((text, _), look)| ui::button_size(ui, text, *look)).collect();
        let buttons = if sizes.is_empty() { 0.0 } else { 8.0 + sizes.iter().map(|size| size.x + 8.0).sum::<f32>() };
        let full = width - LEFT - 16.0;
        let below = sizes.len() > 1 && full - buttons < BESIDE_BUTTONS;
        let text_width = if below { full } else { full - buttons }.max(80.0);
        let painter = ui.painter().clone();

        let title = painter.layout(step.title.clone(), ui::bold(15.0), if done { p.muted } else { p.text }, text_width);
        let mut lines = Vec::new();
        if !step.detail.trim().is_empty() {
            lines.push(painter.layout(step.detail.trim().to_owned(), ui::regular(12.0), p.muted, text_width));
        }
        if !meta.is_empty() {
            lines.push(painter.layout_job(meta_job(meta, p, text_width)));
        }
        for &area in areas {
            if let Some(text) = self.tidied(area) {
                lines.push(painter.layout(text.to_owned(), ui::regular(12.0), p.success_text, text_width));
            }
            // What could go too, once its program is closed.
            if let Some(Ok(items)) = self.found_in(area) {
                let waiting = items.iter().filter(|item| item.control == Control::Fixed && !item.fact.is_empty());
                lines.extend(
                    waiting.map(|item| painter.layout(item.fact.clone(), ui::regular(12.0), p.muted, text_width)),
                );
            }
        }
        let list = |lines: &mut Vec<Arc<egui::Galley>>, items: &[&str], color| {
            for item in items.iter().take(ITEMS_SHOWN) {
                lines.push(painter.layout(format!("\u{2022} {item}"), ui::regular(12.0), color, text_width));
            }
            if items.len() > ITEMS_SHOWN {
                let more = format!("+{} more", items.len() - ITEMS_SHOWN);
                lines.push(painter.layout(more, ui::regular(12.0), p.muted, text_width));
            }
        };
        if let Status::Pending(_) = self.pending.status(&step.id) {
            list(&mut lines, &self.pending.items(&step.id), p.text);
        }
        let mut skipped = self.pending.skipped(&step.id);
        if pending::has_terminal(&skipped) || pending::has_terminal(&self.pending.items(&step.id)) {
            let note = "Windows Terminal stays listed after its update until all its windows are closed.";
            lines.push(painter.layout(note.to_owned(), ui::regular(12.0), p.muted, text_width));
            skipped.retain(|item| !pending::has_terminal(&[*item]));
        }
        if !skipped.is_empty() {
            let note = if skipped.len() == 1 {
                "winget leaves this one alone, so it isn't counted. Update it from within the app, or reinstall it:"
            } else {
                "winget leaves these alone, so they aren't counted. Update them from within the apps, or reinstall them:"
            };
            lines.push(painter.layout(note.to_owned(), ui::regular(12.0), p.muted, text_width));
            list(&mut lines, &skipped, p.muted);
        }
        let content = title.size().y + lines.iter().map(|line| 2.0 + line.size().y).sum::<f32>();
        let tallest = sizes.iter().map(|size| size.y).fold(0.0, f32::max);
        let inside = if below { content + 8.0 + tallest } else { content.max(tallest) };
        let height = inside + 2.0 * PAD;

        let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
        let response = self.tick_on_click(ui, response, step, done, || in_one(lines.iter()));
        paint_card(ui, rect, &response, done);
        paint_tick(ui, rect, first_row(&title), done, response.hovered());
        let x = rect.left() + LEFT;
        let mut y = rect.top() + PAD;
        let title_height = title.size().y;
        painter.galley(pos2(x, y), title, p.text);
        y += title_height;
        for line in lines {
            y += 2.0;
            let line_height = line.size().y;
            painter.galley(pos2(x, y), line, p.text);
            y += line_height;
        }
        let middle = if below { rect.bottom() - PAD - tallest / 2.0 } else { rect.center().y };
        // The app goes on by itself once winget is ready, so winget isn't to be started twice.
        let enabled = winget != Winget::SettingUp || cancels;
        // The first is at the right. They are drawn from the left: the Tab key goes by that order.
        let mut left = rect.right() - buttons;
        for (((text, press), size), look) in presses.into_iter().zip(sizes).zip(looks).rev() {
            let place = Rect::from_min_size(pos2(left, middle - size.y / 2.0), size);
            left = place.right() + 8.0;
            // "Cancel" takes the place of "Open", and the keyboard stays on it.
            let name = if matches!(press, Press::CancelWinget) { "Open" } else { text };
            let id = ui.scope_id().with((name, &step.id));
            let button = ui::named_button(ui, place, id, text, || ui::spoken(text, &step.title), look, enabled);
            ui::keep_row_in_view(ui, rect, &button);
            if button.clicked() {
                self.actions.push(match press {
                    Press::Open => Action::OpenStep(step.id.clone()),
                    Press::CancelWinget => Action::CancelWinget,
                    Press::CleanUp(area, items) => Action::AskTidy(area, items, false),
                    Press::Folders => Action::Page(Page::Tidy(Area::Folders)),
                    Press::TurnOn => Action::AskTidy(Area::Updates, update_services::items(), true),
                    Press::Firewall => {
                        Action::OpenForStep { target: FIREWALL_PAGE.to_owned(), step: state::FIREWALL_STEP }
                    }
                });
            }
        }
    }

    /// Whether the step opens the Microsoft Store, which this PC doesn't have.
    fn lacks_store(&self, step: &Step) -> bool {
        self.no_store == Some(true) && store::opened_by(&step.action)
    }

    fn winget_for(&self, step: &Step) -> Winget {
        winget_for(&step.action, self.registry.winget_missing, self.winget_setup.is_some())
    }

    /// The parts of the line under a step's title: what it has waiting, and when it was last done.
    fn meta(&self, step: &Step, today: NaiveDate) -> Vec<(String, Tone)> {
        let mut parts = Vec::new();
        let id = step.id.as_str();
        let winget = self.winget_for(step);
        if winget == Winget::SettingUp {
            parts.push((winget_text(self.winget_progress()), Tone::Plain));
        } else if winget == Winget::Missing {
            parts.push(("winget isn't set up yet; Open does that first".to_owned(), Tone::ToDo));
        } else if self.pending.handles(id) {
            match self.pending.status(id) {
                _ if id == state::WINDOWS_UPDATE_STEP && self.tidying_in(Area::Updates) => {
                    parts.push(("turning it on\u{2026}".to_owned(), Tone::Plain));
                }
                _ if self.updates_off(id) => {
                    parts.push((update_services::said(&self.registry.updates_off).to_owned(), Tone::ToDo));
                }
                Status::Checking => parts.push(("checking\u{2026}".to_owned(), Tone::Plain)),
                Status::Pending(count) => {
                    let at_tick = self.state.waiting_at_tick.get(id).filter(|_| self.state.done.contains(id));
                    let new = at_tick.map_or(0, |known| self.pending.new_since(id, known));
                    parts.push((pending::describe(id, count, new), Tone::ToDo));
                }
                status if asks_for_restart(id, status, self.registry.restart) => {
                    parts.push(("restart to finish changes to Windows".to_owned(), Tone::ToDo));
                }
                Status::NothingPending => parts.push(("nothing waiting".to_owned(), Tone::Good)),
                // Nothing to say that would help; the step is there to be looked into by hand anyway.
                Status::RestartPending | Status::CheckFailed => {}
            }
            if let Some(date) = self.pending.last_installed(id) {
                parts.push((format!("last installed {}", ui::on(date, today)), Tone::Plain));
            }
        } else if self.lacks_store(step) {
            parts.push(("this PC has no Microsoft Store".to_owned(), Tone::Plain));
        } else if id == state::STORAGE_STEP {
            if let Some((drive, free, _)) = &self.storage {
                let low = *free < LOW_SPACE;
                let text = format!("{}{} free on {drive}", if low { "only " } else { "" }, system::size(*free));
                parts.push((text, if low { Tone::ToDo } else { Tone::Plain }));
            }
            let size = tidy_page::total(&self.to_clean_up(Area::Space));
            if self.tidying_in(Area::Windows) {
                parts.push(("cleaning up Windows, which can take minutes\u{2026}".to_owned(), Tone::Plain));
            } else if self.tidying_in(Area::Space) {
                parts.push(("cleaning up\u{2026}".to_owned(), Tone::Plain));
            } else if size > 0 {
                parts.push((format!("{} to clean up", system::size(size)), Tone::ToDo));
            }
        } else if id == state::APPS_STEP
            && let Some(part) = self.apps_meta()
        {
            parts.push(part);
        } else if id == state::DEFENDER_STEP
            && let (_, Some((text, tone))) = self.virus_protection()
        {
            parts.push((text.to_owned(), tone));
        }
        if id == state::FIREWALL_STEP {
            let attention = self.firewall_needs_attention();
            if attention {
                parts.push(("Windows says the firewall needs attention".to_owned(), Tone::ToDo));
            }
            match self.found_in(Area::Firewall).map(|found| found.as_ref().map(Vec::len)) {
                _ if self.tidying_in(Area::Firewall) => parts.push(("cleaning up\u{2026}".to_owned(), Tone::Plain)),
                Some(Ok(0)) if attention => {}
                Some(Ok(0)) => parts.push(("nothing left behind".to_owned(), Tone::Good)),
                Some(Ok(1)) => parts.push(("1 removed program is still allowed".to_owned(), Tone::ToDo)),
                Some(Ok(count)) => parts.push((format!("{count} removed programs are still allowed"), Tone::ToDo)),
                Some(Err(_)) => {}
                None => parts.push(("checking\u{2026}".to_owned(), Tone::Plain)),
            }
        }
        if let Some(date) = self.state.done_on(id, today) {
            parts.push((format!("last done {}", ui::ago(date, today)), Tone::Plain));
        }
        parts
    }

    /// The card's click ticks the step off, or back on, and a screen reader hears it as a check box with the card's
    /// `texts`.
    fn tick_on_click(
        &mut self,
        ui: &Ui,
        response: Response,
        step: &Step,
        done: bool,
        texts: impl Fn() -> String,
    ) -> Response {
        response.widget_info(|| {
            WidgetInfo::selected(Role::CheckBox, ui.is_enabled(), done, ui::spoken(&step.title, &texts()))
        });
        ui::keep_in_view(&response);
        if response.clicked() {
            self.actions.push(Action::Toggle(step.id.clone()));
        }
        response.on_hover_cursor(CursorIcon::PointingHand)
    }

    /// The graphics step's card, with a row for each graphics card and its driver.
    fn graphics_card(&mut self, ui: &mut Ui, step: &Step, today: NaiveDate) {
        let p = ui::palette(ui.ctx());
        let done = self.state.done.contains(&step.id);
        let width = ui.available_width();
        let full = (width - LEFT - 16.0).max(80.0);
        let painter = ui.painter().clone();
        let cards = self.drivers.cards.clone();
        let rows: Vec<DriverRow> = cards.iter().map(|card| self.driver_row(card)).collect();

        let title = painter.layout(step.title.clone(), ui::bold(15.0), if done { p.muted } else { p.text }, full);
        let mut lines = Vec::new();
        if !step.detail.trim().is_empty() {
            lines.push(painter.layout(step.detail.trim().to_owned(), ui::regular(12.0), p.muted, full));
        }
        if let Some(date) = self.state.done_on(&step.id, today) {
            let text = format!("Last done {}", ui::ago(date, today));
            lines.push(painter.layout(text, ui::regular(12.0), p.muted, full));
        }
        if cards.is_empty() {
            let text = match self.drivers.detected() {
                Some(false) => "Couldn't find out which graphics this PC has.",
                _ => "No NVIDIA, AMD or Intel graphics found.",
            };
            lines.push(painter.layout(text.to_owned(), ui::regular(12.0), p.muted, full));
        }
        let laid: Vec<DriverLines> = rows
            .iter()
            .map(|row| {
                let button = ui::button_size(ui, &row.button, look(row.urgent));
                let text_width = (full - button.x - 16.0).max(80.0);
                let name = painter.layout(row.name.clone(), ui::bold(13.0), p.text, text_width);
                let font = if row.urgent { ui::bold(12.0) } else { ui::regular(12.0) };
                let status = painter.layout(row.status.clone(), font, row.tone.color(p), text_width);
                let height = (name.size().y + 2.0 + status.size().y).max(button.y);
                DriverLines { button, name, status, height }
            })
            .collect();
        let head = title.size().y + lines.iter().map(|line| 2.0 + line.size().y).sum::<f32>();
        let content = head + laid.iter().map(|row| 10.0 + row.height).sum::<f32>();

        let (rect, response) = ui.allocate_exact_size(vec2(width, content + 2.0 * PAD), Sense::click());
        let texts = || in_one(lines.iter().chain(laid.iter().flat_map(|row| [&row.name, &row.status])));
        let response = self.tick_on_click(ui, response, step, done, texts);
        paint_card(ui, rect, &response, done);
        paint_tick(ui, rect, first_row(&title), done, response.hovered());
        let x = rect.left() + LEFT;
        let mut y = rect.top() + PAD;
        let title_height = title.size().y;
        painter.galley(pos2(x, y), title, p.text);
        y += title_height;
        for line in lines {
            y += 2.0;
            let line_height = line.size().y;
            painter.galley(pos2(x, y), line, p.text);
            y += line_height;
        }
        for (index, (row, lines)) in rows.iter().zip(laid).enumerate() {
            y += 10.0;
            let text_height = lines.name.size().y + 2.0 + lines.status.size().y;
            let mut text_y = y + (lines.height - text_height) / 2.0;
            let name_height = lines.name.size().y;
            painter.galley(pos2(x, text_y), lines.name, p.text);
            text_y += name_height + 2.0;
            painter.galley(pos2(x, text_y), lines.status, p.text);
            let size = lines.button;
            let place =
                Rect::from_min_size(pos2(rect.right() - 16.0 - size.x, y + (lines.height - size.y) / 2.0), size);
            let id = ui.scope_id().with(("driver", index));
            let name = || ui::spoken(&row.button, &row.name);
            let button = ui::named_button(ui, place, id, &row.button, name, look(row.urgent), true);
            ui::keep_row_in_view(ui, rect, &button);
            if button.clicked() {
                self.actions.push(Action::OpenDriver { vendor: row.vendor, url: row.url.clone() });
            }
            y += lines.height;
        }
    }

    fn driver_row(&mut self, card: &Card) -> DriverRow {
        let version = card.version();
        let app = self.vendor_app(card.vendor);
        let status = self.drivers.status(card);
        let (text, tone, urgent) = match &status {
            DriverStatus::Checking => {
                (format!("Driver {version} \u{b7} Checking for updates\u{2026}"), Tone::Plain, false)
            }
            DriverStatus::UpToDate(_) => (format!("Driver {version} \u{b7} Up to date"), Tone::Good, false),
            DriverStatus::UpdateAvailable(release) => {
                (format!("Driver {version} \u{b7} Update available: {}", release.version), Tone::ToDo, true)
            }
            DriverStatus::CheckFailed => {
                (format!("Driver {version} \u{b7} Couldn't check for updates"), Tone::Plain, false)
            }
            DriverStatus::NoDriver => ("No driver installed".to_owned(), Tone::ToDo, true),
            DriverStatus::NotChecked => {
                let place = if app.is_some() { "in the app" } else { "on the website" };
                (format!("Driver {version} \u{b7} Check for updates {place}"), Tone::Plain, false)
            }
        };
        let url = match &status {
            DriverStatus::UpToDate(release) | DriverStatus::UpdateAvailable(release) => release.url.clone(),
            _ => card.vendor.download_page().to_owned(),
        };
        let button = app.map_or_else(|| "Download driver".to_owned(), |app| format!("Open {}", app.name));
        DriverRow { name: card.name.clone(), status: text, tone, urgent, button, vendor: card.vendor, url }
    }
}

/// How a card's button looks, `waits` being whether it deals with something waiting.
fn look(waits: bool) -> Look {
    if waits { Look::Next } else { Look::Quiet }
}

/// A card's texts in one, for a screen reader.
fn in_one<'a>(texts: impl Iterator<Item = &'a Arc<Galley>>) -> String {
    texts.map(|text| text.text()).collect::<Vec<_>>().join(", ")
}

/// The height of a title's first line, which the check box is centered on.
fn first_row(title: &Galley) -> f32 {
    title.rows.first().map_or(ui::CHECK_SIZE, |row| row.height())
}

fn paint_card(ui: &Ui, rect: Rect, response: &Response, done: bool) {
    let p = ui::palette(ui.ctx());
    let fill = if done { p.card_done } else { p.card };
    let edge = if response.hovered() { p.muted } else { p.border };
    ui.painter().rect(rect, CornerRadius::same(12), fill, Stroke::new(1.0, edge), StrokeKind::Inside);
    ui::focus_ring(ui, rect, response, 12);
}

fn paint_tick(ui: &Ui, rect: Rect, first_row: f32, done: bool, hovered: bool) {
    let top = rect.top() + PAD + (first_row - ui::CHECK_SIZE) / 2.0;
    let check = Rect::from_min_size(pos2(rect.left() + 16.0, top), Vec2::splat(ui::CHECK_SIZE));
    ui::paint_check(ui, check, done, hovered, ui::palette(ui.ctx()).success);
}

/// The parts in one line, joined by dots, the first one capitalized.
fn meta_job(parts: Vec<(String, Tone)>, p: &Palette, width: f32) -> LayoutJob {
    let mut job = LayoutJob::default();
    let format = |color: Color32| TextFormat { font_id: ui::regular(12.0), color, ..Default::default() };
    for (index, (text, tone)) in parts.into_iter().enumerate() {
        if index == 0 {
            job.append(&capitalized(&text), 0.0, format(tone.color(p)));
        } else {
            job.append(" \u{b7} ", 0.0, format(p.muted));
            job.append(&text, 0.0, format(tone.color(p)));
        }
    }
    job.wrap.max_width = width;
    job
}

/// What is said while the app has Windows get winget ready, and how far that is if it has to get App Installer first.
pub(super) fn winget_text(progress: Option<Progress>) -> String {
    progress.map_or_else(|| "getting winget ready\u{2026}".to_owned(), Progress::text)
}

pub(super) fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// How far winget is for a step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Winget {
    /// It is there, or the step doesn't run it.
    Ready,
    Missing,
    /// The app is having Windows set it up. Windows may have done so by itself meanwhile, but the app isn't through.
    SettingUp,
}

fn winget_for(action: &str, missing: bool, setting_up: bool) -> Winget {
    match (missing, setting_up) {
        (false, false) => Winget::Ready,
        _ if !system::runs_winget(action) => Winget::Ready,
        (_, true) => Winget::SettingUp,
        (true, false) => Winget::Missing,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_waits_for_winget_until_the_app_is_through_setting_it_up() {
        let (upgrade, settings) = ("winget upgrade --all", "ms-settings:windowsupdate");
        for (missing, setting_up, expected) in [
            (false, false, Winget::Ready),
            (true, false, Winget::Missing),
            (true, true, Winget::SettingUp),
            // Set up by Windows itself meanwhile. The app still goes on once it is through.
            (false, true, Winget::SettingUp),
        ] {
            assert_eq!(winget_for(upgrade, missing, setting_up), expected, "{missing} {setting_up}");
            assert_eq!(winget_for(settings, missing, setting_up), Winget::Ready, "{missing} {setting_up}");
        }
    }

    #[test]
    fn a_restart_is_asked_for_even_if_the_search_found_nothing() {
        use Status::{CheckFailed, Checking, NothingPending, Pending, RestartPending};
        for (id, status, restart, expected) in [
            (state::WINDOWS_UPDATE_STEP, CheckFailed, true, true),
            (state::WINDOWS_UPDATE_STEP, CheckFailed, false, false),
            // Such as after a part of Windows was removed or turned on.
            (state::WINDOWS_UPDATE_STEP, NothingPending, true, true),
            (state::WINDOWS_UPDATE_STEP, NothingPending, false, false),
            // The same search is the drivers' too, but the restart needn't be for them.
            (state::DRIVERS_STEP, CheckFailed, true, false),
            (state::DRIVERS_STEP, NothingPending, true, false),
            (state::WINGET_STEP, CheckFailed, true, false),
            (state::WINDOWS_UPDATE_STEP, RestartPending, true, true),
            // What the search found says more, and until it is through the step says that it is checking.
            (state::WINDOWS_UPDATE_STEP, Pending(2), true, false),
            (state::WINDOWS_UPDATE_STEP, Checking, true, false),
        ] {
            assert_eq!(asks_for_restart(id, status, restart), expected, "{id} {status:?} {restart}");
        }
    }

    #[test]
    fn the_first_part_starts_with_a_capital() {
        assert_eq!(capitalized("checking\u{2026}"), "Checking\u{2026}");
        assert_eq!(capitalized("3 updates waiting"), "3 updates waiting");
        assert_eq!(capitalized(""), "");
    }

    #[test]
    fn virus_protection_needs_both_windows_and_fresh_updates() {
        use Health::{Attention, Good, Unknown};
        let now = std::time::SystemTime::now();
        let old = now - 3 * DEFENDER_FRESH;
        let ahead = now + DEFENDER_FRESH;
        let said = |health, defender, updated| {
            let (status, text) = virus_protection(health, defender, updated);
            (status, text.map_or("", |(text, _)| text))
        };
        let off = "Microsoft Defender is turned off on this PC";
        let other = "another virus scanner protects this PC";
        let attention = "Windows says virus protection needs attention";
        for (health, defender, updated, expected) in [
            (None, Some(Start::Auto), Some(now), (Status::Checking, "")),
            (Some(Good), Some(Start::Auto), Some(now), (Status::NothingPending, "")),
            (Some(Good), Some(Start::Auto), Some(ahead), (Status::NothingPending, "")),
            (Some(Good), Some(Start::Auto), Some(old), (Status::Pending(1), "")),
            (Some(Good), Some(Start::Auto), None, (Status::CheckFailed, "")),
            // Another scanner is in charge, so Defender's old updates don't matter.
            (Some(Good), Some(Start::Manual), Some(old), (Status::NothingPending, other)),
            (Some(Good), Some(Start::Disabled), Some(old), (Status::NothingPending, other)),
            (Some(Attention), Some(Start::Auto), Some(now), (Status::Pending(1), attention)),
            (Some(Attention), Some(Start::Disabled), None, (Status::Pending(1), attention)),
            // Windows doesn't say, as where its Security Center is turned off.
            (Some(Unknown), Some(Start::Auto), Some(now), (Status::NothingPending, "")),
            (Some(Unknown), Some(Start::Auto), Some(old), (Status::Pending(1), "")),
            (Some(Unknown), Some(Start::Manual), Some(now), (Status::CheckFailed, "")),
            (Some(Unknown), Some(Start::Disabled), Some(now), (Status::Pending(1), off)),
            (Some(Unknown), None, None, (Status::CheckFailed, "")),
        ] {
            assert_eq!(said(health, defender, updated), expected, "{health:?} {defender:?}");
        }
    }

    #[test]
    fn steps_tick_themselves_off_when_their_lookup_finds_nothing() {
        let mut state = State::default();
        let now = state::local_now();
        assert_eq!(steps_to_tick(&state, |_| Status::NothingPending), TICKED_WHEN_NOTHING_WAITS);
        // Only a lookup that found nothing ticks a step, not one that found something waiting or a restart still
        // to make, or that failed or is still running.
        for status in [Status::Pending(2), Status::RestartPending, Status::CheckFailed, Status::Checking] {
            assert!(steps_to_tick(&state, |_| status).is_empty());
        }
        // From here on, only winget finds nothing.
        let nothing = |id: &str| if id == state::WINGET_STEP { Status::NothingPending } else { Status::Pending(1) };
        assert_eq!(steps_to_tick(&state, nothing), [state::WINGET_STEP]);
        state.set_done(state::WINGET_STEP, true, &now);
        assert!(steps_to_tick(&state, nothing).is_empty());
        // Unticked by hand, it stays unticked that week, and ticks itself off again the next.
        state.set_done(state::WINGET_STEP, false, &now);
        assert!(steps_to_tick(&state, nothing).is_empty());
        assert!(state.roll_over(&now));
        assert_eq!(steps_to_tick(&state, nothing), [state::WINGET_STEP]);
        state.steps.retain(|step| step.id != state::WINGET_STEP);
        assert!(steps_to_tick(&state, nothing).is_empty());
    }
}
