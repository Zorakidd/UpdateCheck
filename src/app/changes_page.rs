//! The page with everything the app changed on this PC, newest first, each with a button that undoes it. What can't
//! be brought back says so.

use eframe::egui;
use egui::{Id, Margin, Rect, Role, Sense, Ui, UiBuilder, WidgetInfo, pos2, vec2};

use super::{Action, App, Page, Registry, Task, finished};
use crate::changes::{self, Change, Step, Undo};
use crate::tidy::Area;
use crate::ui::{self, Look};
use crate::{applog, firewall, folders, state};

type Listed = Vec<(Change, Undo)>;

#[derive(Default)]
pub(super) struct ChangesPage {
    /// The changes as last read, each with whether it can be undone, or why the list can't be read.
    list: Option<Result<Listed, String>>,
    loading: Option<Task<Result<Listed, String>>>,
    undoing: Option<Task<Result<String, String>>>,
    /// The change being undone.
    undoing_id: u64,
    result: Option<String>,
}

fn read() -> Result<Listed, String> {
    let mut changes = changes::journal().list().map_err(|error| error.to_string())?;
    let states = changes::undo_states(&changes);
    for change in &mut changes {
        change.detail = firewall::readable(&change.detail);
    }
    Ok(changes.into_iter().zip(states).collect())
}

impl App {
    pub(super) fn changes_visited(&mut self) {
        self.changes.result = None;
        self.load_changes();
    }

    pub(super) fn changes_focus_gained(&mut self) {
        if self.page == Page::Changes {
            self.load_changes();
        }
    }

    /// Reads the list in the background, as Windows is asked what is there now for each change.
    fn load_changes(&mut self) {
        if self.changes.loading.is_none() {
            self.changes.loading = Some(Task::spawn(&self.ctx, "changes", read));
        }
    }

    pub(super) fn undoing_change(&self) -> bool {
        self.changes.undoing.is_some()
    }

    pub(super) fn undo_change(&mut self, change: changes::Change) {
        if self.changes.undoing.is_none() {
            self.changes.result = None;
            self.changes.undoing_id = change.id;
            self.changes.undoing = Some(Task::spawn(&self.ctx, "undo", move || changes::journal().undo(&change)));
        }
    }

    pub(super) fn collect_changes(&mut self) {
        if let Some(list) = finished(&mut self.changes.loading) {
            let list = list.unwrap_or_else(|| Err("Reading the list stopped unexpectedly.".to_owned()));
            if let Err(error) = &list {
                applog::warning("changes", format!("Couldn't read the list of changes: {error}"));
            }
            self.changes.list = Some(list);
        }
        if let Some(result) = finished(&mut self.changes.undoing) {
            self.follow_own_files();
            match result.unwrap_or_else(|| Err("Undoing it stopped unexpectedly.".to_owned())) {
                Ok(text) => self.changes.result = Some(text),
                Err(error) => {
                    applog::warning("changes", format!("Couldn't undo a change: {error}"));
                    self.message("Couldn't undo it", error);
                }
            }
            // A listing under way may have looked before the change was undone.
            self.changes.loading = None;
            self.load_changes();
            // It may have turned on a part of Windows, or off a service that Windows Update needs.
            self.registry = Registry::read();
            self.setup_changed();
            // The checklist counts the firewall rules, and the Apps tab the other two.
            self.look_again([Area::Firewall, Area::Privacy, Area::Tweaks]);
            // The Apps tab says what is turned off.
            if self.apps_shown() {
                self.start_scan();
            }
        }
    }

    pub(super) fn changes_page(&mut self, ui: &mut Ui) {
        let p = ui::palette(ui.ctx());
        let intro = "What you turned off, removed, cleaned up or changed in Windows from this account. Undo puts back \
                     exactly what was there before.";
        ui::text(ui, intro, ui::regular(13.0), p.muted);
        ui.add_space(14.0);
        if let Some(result) = &self.changes.result {
            ui::text(ui, result, ui::bold(13.0), p.success_text);
            ui.add_space(12.0);
        }
        let list = match &self.changes.list {
            None => {
                ui::text(ui, "Reading the list\u{2026}", ui::regular(13.0), p.muted);
                return;
            }
            Some(Err(error)) => {
                notice(ui, "Couldn't read the list of changes", error);
                return;
            }
            Some(Ok(list)) if list.is_empty() => {
                let text = "What you turn off, remove or clean up from this account is listed on this page.";
                notice(ui, "Nothing changed yet", text);
                return;
            }
            Some(Ok(list)) => list,
        };
        let today = state::local_now().date_naive();
        let busy = self.changes.undoing.is_some();
        let enabled = !busy && !self.setup_busy();
        let mut undo = None;
        for (index, day) in list.chunk_by(|(a, _), (b, _)| a.at.date_naive() == b.at.date_naive()).enumerate() {
            let date = day[0].0.at.date_naive();
            let title = match (today - date).num_days() {
                0 => "Today".to_owned(),
                1 => "Yesterday".to_owned(),
                _ => ui::on(date, today),
            };
            ui::section(ui, &title, if index == 0 { 0.0 } else { 18.0 });
            ui::card(p).inner_margin(Margin { left: 16, right: 12, top: 14, bottom: 14 }).show(ui, |ui| {
                ui.set_width(ui.available_width());
                for (row, (change, state)) in day.iter().enumerate() {
                    if row > 0 {
                        ui.add_space(14.0);
                    }
                    let undoing = busy && self.changes.undoing_id == change.id;
                    if change_row(ui, change, *state, undoing, enabled) {
                        undo = Some(change.clone());
                    }
                }
            });
        }
        if let Some(change) = undo {
            self.actions.push(Action::AskUndoChange(Box::new(change)));
        }
    }
}

fn notice(ui: &mut Ui, title: &str, text: &str) {
    let p = ui::palette(ui.ctx());
    ui::card(p).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui::text(ui, title, ui::bold(14.0), p.text);
        ui.add_space(2.0);
        ui::text(ui, text, ui::regular(12.0), p.muted);
    });
}

/// What was done and when, with a button that undoes it on the right, or what became of it. Returns whether the
/// button was clicked.
fn change_row(ui: &mut Ui, change: &Change, state: Undo, undoing: bool, enabled: bool) -> bool {
    let p = ui::palette(ui.ctx());
    let width = ui.available_width();
    // Every row keeps the same room on the right, so the texts line up whatever is said there.
    let button = ui::button_size(ui, "Undoing\u{2026}", Look::Secondary);
    let top = ui.cursor().min;
    let side = match state {
        Undo::Done => "Undone",
        Undo::Over => "Not in effect",
        Undo::Unread => "Not available",
        Undo::Never => "Can't be undone",
        Undo::Possible => "",
    };
    let place = UiBuilder::new().max_rect(Rect::from_min_size(top, vec2(width - button.x - 16.0, f32::INFINITY)));
    let used = ui
        .scope_builder(place, |ui| {
            let color = if matches!(state, Undo::Done | Undo::Over) { p.muted } else { p.text };
            ui::text(ui, &change.title, ui::bold(14.0), color);
            ui.add_space(2.0);
            let text = format!("{} {}", change.at.format("%H:%M."), change.detail);
            ui::text(ui, text, ui::regular(12.0), p.muted);
            if let Some(lasting) = &change.lasting {
                ui.add_space(2.0);
                ui::text(ui, lasting, ui::regular(12.0), p.muted);
            }
            if undoing && let Some(progress) = folders::progress() {
                ui.add_space(2.0);
                ui::text(ui, super::setup_tab::moving_text(progress), ui::regular(12.0), p.text);
            }
        })
        .response
        .rect;
    let height = used.height().max(button.y);
    ui.add_space(height - used.height());
    let right = Rect::from_min_size(pos2(top.x + width - button.x, top.y + (height - button.y) / 2.0), button);
    if side.is_empty() {
        let label = if undoing { "Undoing\u{2026}" } else { "Undo" };
        let id = Id::unique(("undo-change", change.id));
        let name = || ui::spoken(label, &change.title);
        let button = ui::named_button(ui, right, id, label, name, Look::Secondary, enabled);
        ui::keep_row_in_view(ui, Rect::from_min_size(top, vec2(width, height)), &button);
        return button.clicked();
    }
    let color = if state == Undo::Never { p.danger_text } else { p.muted };
    let galley = ui.painter().layout_no_wrap(side.to_owned(), ui::regular(12.0), color);
    let at = pos2(right.right() - galley.size().x, right.center().y - galley.size().y / 2.0);
    let response = ui.interact(right, Id::unique(("change-state", change.id)), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, side));
    ui.painter().galley(at, galley, color);
    match state {
        Undo::Over => {
            response.on_hover_text("Windows, or something else, has changed it again since.");
        }
        Undo::Unread => {
            response.on_hover_text("It can't be read right now, as when a monitor isn't connected.");
        }
        Undo::Possible | Undo::Done | Undo::Never => {}
    }
    false
}

/// What the question before undoing says.
pub(super) fn undo_text(change: &Change) -> String {
    if let [Step::Folders { before, after }] = change.steps.as_slice() {
        let (names, drives) = (folders::names(before), folders::drives(before));
        if let Some(missing) = folders::missing_drives(before) {
            return format!(
                "This moves all files now in {names} back to {drives}, but Windows can't reach {missing} right now. \
                 Cancel and connect {missing} first."
            );
        }
        return match folders::missing_drives(after) {
            None => format!("This moves all files now in {names} back to {drives}."),
            Some(missing) => format!(
                "This sets Windows back to the folders on {drives}. What is on {missing} stays there, as Windows can't \
                 reach it right now.\n\nTo move it back too, cancel and connect {missing} first."
            ),
        };
    }
    if let [Step::Driver { .. }] = change.steps.as_slice() {
        return "This removes the driver, and Windows goes back to the one it came with. The network is gone for a few \
                seconds meanwhile.\n\nWindows asks for administrator rights."
            .to_owned();
    }
    let (mut settings, mut services, mut tasks, mut rules, mut programs) = (0, Vec::new(), 0, 0, Vec::new());
    for step in &change.steps {
        match step {
            Step::Registry { .. }
            | Step::NightLight { .. }
            | Step::NightColor { .. }
            | Step::Downloads { .. }
            | Step::Sound { .. }
            | Step::RefreshRate { .. }
            | Step::Store { .. }
            | Step::Power { .. }
            | Step::Folders { .. }
            | Step::Driver { .. }
            | Step::Tweak { .. } => settings += 1,
            Step::Service { name, .. } => services.push(name.as_str()),
            Step::Task { .. } => tasks += 1,
            Step::Firewall { rule, .. } => {
                rules += 1;
                programs.extend(crate::firewall::program(rule));
            }
        }
    }
    let counted = |count: usize, what: &str| match count {
        1 => format!("1 {what}"),
        _ => format!("{count} {what}s"),
    };
    let mut parts = Vec::new();
    if settings > 0 {
        parts.push(counted(settings, "setting"));
    }
    if !services.is_empty() {
        parts.push(format!("{} ({})", counted(services.len(), "service"), services.join(", ")));
    }
    if tasks > 0 {
        parts.push(counted(tasks, "scheduled task"));
    }
    if rules > 0 {
        parts.push(counted(rules, "firewall rule"));
    }
    let mut text =
        format!("This puts back {} as before. What was changed since then stays.", crate::apps::and_list(&parts));
    // Said here from the rules themselves: whatever is in these places is let through again.
    programs.sort_by_key(|program| program.to_lowercase());
    programs.dedup_by_key(|program| program.to_lowercase());
    if !programs.is_empty() {
        text.push_str(&format!("\n\nThe firewall lets these through again:\n{}", programs.join("\n")));
    }
    if change.needs_admin() {
        text.push_str("\n\nWindows asks for administrator rights.");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::Start;

    #[test]
    fn the_question_names_what_is_put_back() {
        let setting = |value: &str| Step::Registry {
            key: "Software".to_owned(),
            value: value.to_owned(),
            before: None,
            after: None,
        };
        let service = Step::Service { name: "DiagTrack".to_owned(), before: Start::Auto, after: Start::Disabled };
        let mut change = Change {
            id: 1,
            at: state::local_now(),
            title: "Turned off ads".to_owned(),
            detail: String::new(),
            steps: vec![setting("a")],
            lasting: None,
            undone: None,
        };
        let text = undo_text(&change);
        assert!(text.starts_with("This puts back 1 setting as before.") && !text.contains("administrator"));
        change.steps = vec![setting("a"), setting("b"), service];
        let text = undo_text(&change);
        assert!(text.starts_with("This puts back 2 settings and 1 service (DiagTrack) as before."), "{text}");
        assert!(text.contains("administrator"));
        change.steps = vec![Step::Driver { before: "9.1.412.2015".to_owned(), after: "10.75.324.2025".to_owned() }];
        let text = undo_text(&change);
        assert!(text.starts_with("This removes the driver") && text.contains("administrator"), "{text}");
        let on = |drive: &str| folders::Place {
            folder: folders::Folder::Music,
            path: format!(r"{drive}\Users\Test\Music").into(),
        };
        let here = crate::system::system_drive();
        change.steps = vec![Step::Folders { before: vec![on(&here)], after: vec![on(&here)] }];
        assert_eq!(undo_text(&change), format!("This moves all files now in Music back to {here}."));
        let Some(gone) = folders::tests::on_a_missing_drive() else { return };
        let drive = folders::drives(std::slice::from_ref(&gone));
        change.steps = vec![Step::Folders { before: vec![on(&here)], after: vec![gone.clone()] }];
        let text = undo_text(&change);
        assert!(text.starts_with(&format!("This sets Windows back to the folders on {here}. What is on")), "{text}");
        assert!(text.ends_with(&format!("cancel and connect {drive} first.")), "{text}");
        change.steps = vec![Step::Folders { before: vec![gone], after: vec![on(&here)] }];
        let text = undo_text(&change);
        assert!(text.starts_with(&format!("This moves all files now in Music back to {drive}, but Windows")), "{text}");
        assert!(text.ends_with(&format!("Cancel and connect {drive} first.")), "{text}");
    }
}
