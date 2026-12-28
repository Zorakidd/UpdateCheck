//! The page of connected devices: everything plugged into the PC or paired with it, by kind, with how each one
//! is connected and whether Windows has a problem with it. The list follows along when something is plugged in
//! or out, and each device, or the whole list, can be copied. The PC info tab opens it.

use std::time::{Duration, Instant};

use eframe::egui;
use egui::{Id, Rect, Role, Sense, Ui, UiBuilder, WidgetInfo, pos2, vec2};

use super::{Action, App, Page, Task, Watch, finished};
use crate::applog;
use crate::devices::{self, Device, Kind};
use crate::system;
use crate::ui::{self, Look};

/// How often the page looks whether a device was plugged in or out.
const POLL: Duration = Duration::from_secs(1);
/// How often it reads the list again anyway while the window has the focus, as a Bluetooth device connecting
/// changes no device Windows has. Coming back to the window reads it again too.
const READ_AGAIN: Duration = Duration::from_secs(5);
/// How long a copy button says it copied.
const COPIED_FOR: Duration = Duration::from_millis(1500);

/// What was copied last.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Copied {
    All,
    /// The device whose button has this id.
    Device(Id),
}

pub(super) struct DevicesPage {
    /// The devices as last listed, or why Windows couldn't list them.
    list: Option<Result<Vec<Device>, String>>,
    loading: Option<Task<Result<Vec<Device>, String>>>,
    /// Whether a device was plugged in or out, while the page is open: see `devices::signal`.
    watch: Option<Watch<u32>>,
    read: Instant,
    /// What was copied, and until when its button says so.
    pub(super) copied: Option<(Copied, Instant)>,
}

impl DevicesPage {
    pub(super) fn new() -> DevicesPage {
        DevicesPage { list: None, loading: None, watch: None, read: Instant::now(), copied: None }
    }

    fn copied(&self, what: Copied) -> bool {
        self.copied.is_some_and(|(copied, _)| copied == what)
    }
}

impl App {
    pub(super) fn devices_visited(&mut self) {
        // Started before the devices are listed, so nothing plugged in meanwhile is missed.
        self.devices.watch = Some(Watch::start(&self.ctx, "devices-watch", POLL, devices::signal));
        self.load_devices();
    }

    pub(super) fn devices_focus_gained(&mut self) {
        if self.page == Page::Devices {
            self.load_devices();
        }
    }

    /// Lists the devices again, in the background. It takes milliseconds and touches no drive.
    fn load_devices(&mut self) {
        if self.devices.loading.is_some() {
            return;
        }
        // The listing about to start sees whatever changed until now.
        if let Some(watch) = &self.devices.watch {
            watch.changed();
        }
        self.devices.read = Instant::now();
        self.devices.loading = Some(Task::spawn(&self.ctx, "devices", devices::connected));
    }

    /// Lists the devices again once one was plugged in or out, and every few seconds while the window has the
    /// focus. A change during a listing is left for when it is done. Nothing is watched while the window is
    /// minimized; once it is back, they are listed again.
    pub(super) fn devices_poll(&mut self) {
        if self.page != Page::Devices || self.minimized() {
            self.devices.watch = None;
            return;
        }
        let page = &self.devices;
        if page.loading.is_some() {
            return;
        }
        if page.watch.is_none() {
            self.devices_visited();
            return;
        }
        let plugged = page.watch.as_ref().is_some_and(|watch| watch.changed().is_some());
        if plugged || (self.focused && page.read.elapsed() >= READ_AGAIN) {
            self.load_devices();
        }
    }

    /// When the list is due to be read again: only while the window has the focus, as nobody looks at it
    /// otherwise.
    pub(super) fn devices_poll_at(&self) -> Option<Instant> {
        (self.focused && self.devices.loading.is_none()).then(|| self.devices.read + READ_AGAIN)
    }

    pub(super) fn collect_devices(&mut self) {
        if self.devices.copied.is_some_and(|(_, until)| Instant::now() >= until) {
            self.devices.copied = None;
        }
        let Some(result) = finished(&mut self.devices.loading) else { return };
        let result = result.unwrap_or_else(|| Err("Listing the devices stopped unexpectedly.".to_owned()));
        // Said once, not every few seconds while the page is open.
        if let Err(error) = &result
            && !matches!(&self.devices.list, Some(Err(before)) if before == error)
        {
            applog::error("devices", error);
        }
        self.devices.list = Some(result);
    }

    pub(super) fn devices_page(&mut self, ui: &mut Ui) {
        let p = ui::palette(ui.ctx());
        let intro = "What is plugged into this PC, or paired with it and connected, as Windows sees it. The list \
                     follows along when something is plugged in or out.";
        let shown = self.devices.list.as_ref().and_then(|list| list.as_ref().ok()).filter(|list| !list.is_empty());
        let mut copy = None;

        // The intro on the left, and the button that copies everything on the right, centered on it, as on the
        // PC info tab.
        let size = ui::button_size(ui, "Copy all", Look::Secondary);
        let width = ui.available_width();
        let top = ui.cursor().min;
        let left = UiBuilder::new().max_rect(Rect::from_min_size(top, vec2(width - size.x - 16.0, f32::INFINITY)));
        let used = ui.scope_builder(left, |ui| ui::text(ui, intro, ui::regular(13.0), p.muted)).response.rect;
        let place = Rect::from_min_size(pos2(top.x + width - size.x, used.center().y - size.y / 2.0), size);
        let label = if self.devices.copied(Copied::All) { "Copied" } else { "Copy all" };
        let id = ui.scope_id().with("copy-devices");
        let button = ui::button_at(ui, place, id, label, Look::Secondary, shown.is_some());
        if button.on_hover_text("Copies the whole list, to paste into a message or a support request").clicked()
            && let Some(list) = shown
        {
            copy = Some((Copied::All, devices::as_text(list)));
        }
        // The button may stand out below the intro.
        ui.add_space((place.bottom() - used.bottom()).max(0.0) + 14.0);

        match &self.devices.list {
            None => {
                ui::text(ui, "Looking for devices\u{2026}", ui::regular(13.0), p.muted);
            }
            Some(Err(error)) => {
                ui::card(p).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui::text(ui, "Couldn't list the devices", ui::bold(14.0), p.danger_text);
                    ui.add_space(2.0);
                    ui::text(ui, error, ui::regular(12.0), p.muted);
                });
            }
            Some(Ok(list)) if list.is_empty() => {
                ui::card(p).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui::text(ui, "Nothing is plugged in or paired", ui::bold(14.0), p.text);
                    ui.add_space(2.0);
                    let text = "A device shows up here as soon as it is plugged in, or paired and connected.";
                    ui::text(ui, text, ui::regular(12.0), p.muted);
                });
            }
            Some(Ok(list)) => {
                let kinds = Kind::ALL.iter().filter(|kind| list.iter().any(|device| device.kind == **kind));
                for (index, kind) in kinds.enumerate() {
                    ui::section(ui, kind.title(), if index == 0 { 0.0 } else { 18.0 });
                    ui::card(p).inner_margin(egui::Margin { left: 16, right: 12, top: 12, bottom: 12 }).show(
                        ui,
                        |ui| {
                            ui.set_width(ui.available_width());
                            let devices: Vec<&Device> = list.iter().filter(|device| device.kind == *kind).collect();
                            for (row, device) in devices.iter().enumerate() {
                                if row > 0 {
                                    ui.add_space(8.0);
                                }
                                let id = copy_id(&devices, row);
                                if device_row(ui, device, id, self.devices.copied(Copied::Device(id))) {
                                    copy = Some((Copied::Device(id), devices::line(device)));
                                }
                            }
                        },
                    );
                }
            }
        }
        if let Some((what, text)) = copy {
            ui.ctx().copy_text(text);
            self.devices.copied = Some((what, Instant::now() + COPIED_FOR));
        }

        ui.add_space(18.0);
        if let Some(target) = settings_buttons(ui) {
            self.actions.push(Action::OpenUrl(target.to_owned()));
        }
    }
}

/// The buttons below the list, for changing something about a device. Returns what a clicked one opens.
fn settings_buttons(ui: &mut Ui) -> Option<&'static str> {
    let mut open = None;
    // With ids of their own, so that the keyboard stays on a button when the list above changes.
    ui.scope_builder(UiBuilder::new().scope_id(Id::unique("device-settings")), |ui| {
        ui.horizontal(|ui| {
            let windows_10 = system::is_windows_10();
            let page = if windows_10 { "Bluetooth & other devices" } else { "Bluetooth & devices" };
            let settings = ui::button(ui, page, Look::Secondary);
            if settings.on_hover_text("Pair a device, or change how a mouse, a pen or a printer works").clicked() {
                open = Some("ms-settings:bluetooth");
            }
            ui.add_space(4.0);
            let manager = ui::button(ui, "Device Manager", Look::Secondary);
            if manager.on_hover_text("Every device in and around the PC, with its driver").clicked() {
                open = Some("devmgmt.msc");
            }
        });
    });
    open
}

/// The id of the button that copies the device in this row, out of `devices` of one kind. It goes by the device, not by
/// its place, which changes as others are plugged in and out: the keyboard and "Copied" would then be on another one.
fn copy_id(devices: &[&Device], row: usize) -> Id {
    let device = devices[row];
    let alike = devices[..row].iter().filter(|other| other.name == device.name).count();
    Id::unique(("copy-device", device.kind, &device.name, alike))
}

/// A device's name on the left with what is wrong with it below, if anything, how it is connected to the right of
/// it, and a button that copies it at the end, with this id. Returns whether the button was clicked.
fn device_row(ui: &mut Ui, device: &Device, id: Id, copied: bool) -> bool {
    let p = ui::palette(ui.ctx());
    let width = ui.available_width();
    let painter = ui.painter().clone();
    // As wide as its longer label, so it doesn't change size when it says it copied.
    let button = ui::button_size(ui, "Copied", Look::Quiet);
    let connection = device
        .connection
        .map(|connection| painter.layout_no_wrap(connection.name().to_owned(), ui::regular(12.0), p.muted));
    let beside = button.x + connection.as_ref().map_or(0.0, |text| text.size().x + 16.0) + 16.0;
    let text_width = (width - beside).max(80.0);
    let name = painter.layout(device.name.clone(), ui::regular(13.0), p.text, text_width);
    let problem = device
        .problem
        .as_ref()
        .map(|problem| painter.layout(problem.clone(), ui::regular(12.0), p.danger_text, text_width));
    let text_height = name.size().y + problem.as_ref().map_or(0.0, |text| 2.0 + text.size().y);
    let (rect, response) = ui.allocate_exact_size(vec2(width, text_height.max(button.y)), Sense::hover());
    response.widget_info(|| {
        let parts = [
            Some(device.name.as_str()),
            device.connection.map(|connection| connection.name()),
            device.problem.as_deref(),
        ];
        WidgetInfo::labeled(Role::Label, true, parts.into_iter().flatten().collect::<Vec<_>>().join(", "))
    });
    let text_top = rect.top() + (rect.height() - text_height) / 2.0;
    let name_height = name.size().y;
    painter.galley(pos2(rect.left(), text_top), name, p.text);
    if let Some(problem) = problem {
        painter.galley(pos2(rect.left(), text_top + name_height + 2.0), problem, p.danger_text);
    }
    let button_rect = Rect::from_min_size(pos2(rect.right() - button.x, rect.center().y - button.y / 2.0), button);
    if let Some(connection) = connection {
        // Centered on the name's line, a pixel lower so it shares the name's baseline.
        let y = text_top + (name_height - connection.size().y) / 2.0 + 1.0;
        painter.galley(pos2(button_rect.left() - 16.0 - connection.size().x, y), connection, p.muted);
    }
    let label = if copied { "Copied" } else { "Copy" };
    let copy = ui::named_button(ui, button_rect, id, label, || ui::spoken(label, &device.name), Look::Quiet, true);
    ui::keep_row_in_view(ui, rect, &copy);
    copy.on_hover_text(format!("Copies \u{201c}{}\u{201d}", devices::line(device))).clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_button_stays_with_its_device() {
        let device =
            |name: &str| Device { name: name.to_owned(), kind: Kind::Display, connection: None, problem: None };
        let (mouse, screen, other) = (device("B"), device("C"), device("A"));
        let before = [&mouse, &screen, &screen];
        let after = [&other, &mouse, &screen, &screen];
        let ids = |devices: &[&Device]| -> Vec<Id> { (0..devices.len()).map(|row| copy_id(devices, row)).collect() };
        assert_eq!(ids(&before), ids(&after)[1..]);
        assert_ne!(copy_id(&before, 1), copy_id(&before, 2));
    }

    #[test]
    fn the_buttons_below_the_list_keep_the_keyboard_when_it_changes() {
        let ctx = egui::Context::default();
        ui::install(&ctx);
        // One frame with so many devices, and what the buttons open.
        let frame = |devices: usize, key: Option<egui::Key>| {
            let modifiers = egui::Modifiers::NONE;
            let press = |key| egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers };
            let input = egui::RawInput { events: key.map(press).into_iter().collect(), ..Default::default() };
            let mut open = None;
            let mut output = ctx.run_ui(input, |ui| {
                for _ in 0..devices {
                    ui.label("A device");
                }
                open = settings_buttons(ui);
            });
            output.textures_delta.clear();
            open
        };
        for _ in 0..2 {
            assert_eq!(frame(1, Some(egui::Key::Tab)), None);
        }
        for devices in [1, 2, 0] {
            assert_eq!(frame(devices, None), None);
            assert_eq!(frame(devices, Some(egui::Key::Enter)), Some("devmgmt.msc"), "{devices}");
        }
    }
}
