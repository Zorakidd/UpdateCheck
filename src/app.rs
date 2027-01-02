//! The window: the weekly checklist with its Apps, Set up and PC info tabs, Settings, and the pages opened from
//! them. Everything slow, such as asking Windows Update, runs on a thread of its own, so the window never waits and
//! draws only when something changed.

mod apps_tab;
mod changes_page;
mod checklist;
mod devices_page;
mod info_tab;
mod place;
mod settings;
mod setup_tab;
mod tidy_page;
mod usb_page;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::PathBuf;
use std::process::Child;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use eframe::egui;
use eframe::egui_wgpu::wgpu::rwh::{HasWindowHandle, RawWindowHandle};
use eframe::egui_wgpu::{self, wgpu};
use egui::{
    Align2, Color32, CornerRadius, Frame, Id, Key, Margin, Modifiers, Rect, Role, ScrollArea, Sense, Shadow, Stroke,
    SystemTheme, ThemePreference, Ui, UiBuilder, ViewportCommand, WidgetInfo, WindowLevel, pos2, vec2,
};

use crate::app_installer::Progress;
use crate::display::Display;
use crate::graphics::{DriverChecks, Vendor, VendorApp};
use crate::pending::{self, PendingChecks, SharedSearch, Status};
use crate::protection::{self, Protection};
use crate::services::{self, Kind, Start};
use crate::setup::Tweak;
use crate::state::{self, Now, State, Step};
use crate::tidy::{self, Area};
use crate::ui::{self, Look};
use crate::{
    applog, apps, autostart, changes, copilot, folders, pcinfo, sound, store, support, system, update_services, winget,
};

use apps_tab::AppsPage;
use changes_page::ChangesPage;
use devices_page::DevicesPage;
use info_tab::InfoPage;
use place::{Opening, Place};
use settings::SettingsPage;
use setup_tab::SetupPage;
use tidy_page::TidyPage;
use usb_page::UsbPage;

const ICON: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/window-icon.png"));

/// How often the window looks whether a new week has begun and whether a failed lookup is due again.
const TICK: Duration = Duration::from_secs(60);
/// Focus also comes back from the window's own dialogs and pop-ups, so it starts the checks again at most this
/// often.
const FOCUS_RECHECK: Duration = Duration::from_secs(3);
/// How long after an Open button the step is looked into again whenever the window gets the focus back, and
/// how long the window must have been away before it is.
const STALE_FOR: Duration = Duration::from_secs(30 * 60);
const STALE_AWAY: Duration = Duration::from_secs(5);
/// How often the window looks whether a console it opened, such as winget's, has been closed.
const CONSOLE_POLL: Duration = Duration::from_secs(1);
const UNDO_FOR: Duration = Duration::from_secs(8);
/// How long a reminder keeps the window above the others, so it isn't opened behind the window in use.
const FRONT_FOR: Duration = Duration::from_millis(1500);
/// The first start asks about the reminder shortly after the window shows, so the question comes with the
/// checklist it is about.
const ASK_AFTER: Duration = Duration::from_millis(400);
/// How many textures and buffers the window may use at once. It needs fewer than twenty.
const GPU_BINDINGS: u32 = 4096;
/// The keys that scroll the page, as in a browser.
const SCROLL_KEYS: [Key; 4] = [Key::PageDown, Key::PageUp, Key::Home, Key::End];

/// A window whose graphics device was lost this soon after it opened isn't opened again: one that is lost each time
/// would go on opening forever.
const STEADY: Duration = Duration::from_secs(10);
/// How long a graphics driver just installed gets to start before the window opens again.
const DRIVER_STARTS: Duration = Duration::from_secs(3);

static RESTART: AtomicBool = AtomicBool::new(false);
/// Whether Windows took the graphics device away that the window is drawn with, as it does when the graphics driver
/// is updated or stops.
static DEVICE_LOST: AtomicBool = AtomicBool::new(false);

/// Whether the window closed so that the app can start again in its place, as the version just installed or because
/// the graphics driver was replaced under it.
pub fn restart_requested() -> bool {
    RESTART.load(Ordering::SeqCst)
}

/// Show the window until it is closed.
pub fn open_window(state: State, path: PathBuf, reminder: bool, update: bool) -> Result<(), String> {
    let test = std::env::var("UPDATE_CHECK_WINDOW_POS").ok();
    let position = test.as_deref().and_then(test_position);
    // Where a test puts the window is neither where it was last nor to be remembered.
    let place_file = position.is_none().then(|| path.with_file_name("window.json"));
    let last = place_file.as_deref().and_then(Place::load);
    let place = last.filter(Place::within_reach);
    let opening = Opening::of(system::text_scale(), system::work_size());
    let size = place.map_or(opening.first, |place| opening.size(place));
    let zoom = opening.zoom_with(last.map_or(1.0, Place::enlarged), size);
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(system::TITLE)
        .with_app_id(system::APP_NAME)
        .with_inner_size(size)
        .with_min_inner_size(opening.smallest);
    match eframe::icon_data::from_png_bytes(ICON) {
        Ok(icon) => viewport = viewport.with_icon(icon),
        Err(error) => applog::warning("window", format!("Couldn't read the window's icon: {error}")),
    }
    if let Some(position) = position {
        viewport = viewport.with_position(position);
    }
    if test.is_some() {
        viewport = viewport.with_active(false);
    }
    // The integrated GPU where there are two: the window is a list of cards, and waking a gaming GPU for it
    // would cost a laptop's battery for nothing.
    let mut setup = egui_wgpu::WgpuSetupCreateNew::without_display_handle();
    setup.power_preference = wgpu::PowerPreference::from_env().unwrap_or(wgpu::PowerPreference::LowPower);
    // wgpu's default sets aside memory in blocks of 64 MB in RAM and 128 MB on the GPU, sized for games. A
    // list of cards needs a few MB, so blocks of 4 and 8 MB save some 60 MB of RAM. It also keeps a table with
    // room for a million textures and buffers, which takes 30 MB before the first one is in it.
    let device = Arc::clone(&setup.device_descriptor);
    setup.device_descriptor = Arc::new(move |adapter| {
        let mut device = device(adapter);
        device.memory_hints = wgpu::MemoryHints::MemoryUsage;
        device.required_limits.max_non_sampler_bindings = GPU_BINDINGS;
        device
    });
    // Windows reports every step of dragging the window, and egui draws the window again for each. Waiting for
    // the screen's next refresh before each step held the window back from the mouse; Mailbox shows a frame at
    // the next refresh without waiting for it, and doesn't tear. Direct3D 12 always offers it.
    let surface =
        egui_wgpu::SurfaceConfig { present_mode: wgpu::PresentMode::Mailbox, desired_maximum_frame_latency: Some(1) };
    let wgpu_options = egui_wgpu::WgpuConfiguration {
        surface,
        wgpu_setup: egui_wgpu::WgpuSetup::CreateNew(setup),
        ..Default::default()
    };
    let options = eframe::NativeOptions {
        viewport,
        centered: position.is_none() && place.is_none(),
        wgpu_options,
        // Segoe UI and egui's own fonts cover the window's text, and `system_fonts` has a font for each script they
        // lack. Looking through every installed font for more would only slow the start.
        system_font_fallback: false,
        ..Default::default()
    };
    // Kept here as well, since what the app is changing goes on even if the window is lost.
    let kept = Rc::new(RefCell::new(None));
    let shown = Shown(Rc::clone(&kept));
    let opened = Instant::now();
    let run = || {
        eframe::run_native(
            system::APP_NAME,
            options,
            Box::new(move |creation| {
                // Moved in pixels while it is still hidden. The options above count in points of whichever screen
                // Windows creates the window on, and take the middle of the whole screen, partly behind the taskbar.
                if position.is_none()
                    && let Some(window) = creation.winit_window()
                    && let Ok(mut corner) = window.outer_position()
                {
                    let outer = window.outer_size().cast::<i32>();
                    let middle = || system::middle_of_the_screen(outer.width, outer.height);
                    if let Some(to) = place.map(|place| (place.x, place.y)).or_else(middle) {
                        (corner.x, corner.y) = to;
                        window.set_outer_position(corner);
                    }
                    // Asked for its size again, as that follows the scaling of the screen it is on now.
                    let outer = window.outer_size().cast::<i32>();
                    let larger = place.filter(|place| place.outgrown_by(size));
                    if let Some(to) = larger.and_then(|place| place.corner_for(outer.width, outer.height)) {
                        (corner.x, corner.y) = to;
                        window.set_outer_position(corner);
                    }
                }
                if let Some(gpu) = &creation.wgpu_render_state {
                    gpu.device.set_device_lost_callback(|reason, message| {
                        // The window closing gives the device back, which is reported here too.
                        if reason == wgpu::DeviceLostReason::Unknown {
                            DEVICE_LOST.store(true, Ordering::SeqCst);
                            applog::warning(
                                "window",
                                format!("The graphics driver stopped or was replaced: {message}"),
                            );
                        }
                    });
                }
                ui::install(&creation.egui_ctx);
                ui::follow_contrast(&creation.egui_ctx, system::contrast_theme());
                // Not with `set_zoom_factor`, which is for a window already drawn once: it would lay the first picture
                // out for the size of the one before.
                creation.egui_ctx.options_mut(|options| options.zoom_factor = zoom);
                let mut app = App::new(creation.egui_ctx.clone(), state, path, reminder);
                if update {
                    app.look_for_update();
                } else {
                    app.look_for_update_later();
                }
                app.place_file = place_file;
                app.opened_zoom = opening.zoom;
                *shown.0.borrow_mut() = Some(app);
                Ok(Box::new(shown))
            }),
        )
    };
    // egui can't go on without the device it began with, and panics at the next frame it draws.
    match catch_unwind(AssertUnwindSafe(run)) {
        Ok(result) => result.map_err(|error| error.to_string()),
        Err(panic) if !DEVICE_LOST.load(Ordering::SeqCst) => resume_unwind(panic),
        Err(_) => {
            let steady = opened.elapsed() >= STEADY;
            if let Some(mut app) = kept.take() {
                app.finish();
            }
            if !steady {
                return Err("the graphics driver stopped".to_owned());
            }
            std::thread::sleep(DRIVER_STARTS);
            RESTART.store(true, Ordering::SeqCst);
            Ok(())
        }
    }
}

/// The app as the window shows it, while `open_window` holds on to it too.
struct Shown(Rc<RefCell<Option<App>>>);

impl eframe::App for Shown {
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        if let Some(app) = self.0.borrow_mut().as_mut() {
            app.logic(ctx);
            app.hold_up_restart(frame);
        }
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        if let Some(app) = self.0.borrow_mut().as_mut() {
            app.ui(ui);
        }
    }

    fn on_exit(&mut self) {
        if let Some(app) = self.0.borrow_mut().as_mut() {
            app.on_exit();
        }
    }
}

/// Where a test puts the window, such as off the screen, from UPDATE_CHECK_WINDOW_POS="x,y". With anything else in
/// it, the window opens where it was last. It doesn't take the focus either way.
fn test_position(text: &str) -> Option<egui::Pos2> {
    let (x, y) = text.split_once(',')?;
    Some(pos2(x.trim().parse().ok()?, y.trim().parse().ok()?))
}

// --- Work in the background -----------------------------------------------------------------------------

/// Work on a thread of its own, whose result the window takes in once it is done.
struct Task<T> {
    receiver: Receiver<T>,
}

/// Wakes the window once the work of the thread that holds it is over, whether it finished or failed.
struct Wake(egui::Context);

impl Drop for Wake {
    fn drop(&mut self) {
        self.0.request_repaint();
    }
}

impl<T: Send + 'static> Task<T> {
    fn spawn(ctx: &egui::Context, name: &str, work: impl FnOnce() -> T + Send + 'static) -> Task<T> {
        let (sender, receiver) = channel();
        let wake = Wake(ctx.clone());
        let started = std::thread::Builder::new().name(name.to_owned()).spawn(move || {
            let _ = sender.send(work());
            drop(wake);
            system::give_memory_back();
        });
        if let Err(error) = started {
            applog::error("window", format!("Couldn't start {name}: {error}"));
        }
        Task { receiver }
    }
}

/// Something cheap to read, such as which drive letters there are, read again every so often on a thread of its
/// own, which wakes the window only when it changed. The window doesn't have to draw itself every second to look.
struct Watch<T> {
    /// What was read last, if it changed since the window took it.
    changed: Arc<Mutex<Option<T>>>,
    /// Dropped with the watch, which ends its thread.
    _stop: Sender<()>,
}

impl<T: PartialEq + Clone + Send + 'static> Watch<T> {
    /// Starts watching what `read` reads. It is read once right here, so a change any time after this call is
    /// noticed.
    fn start(
        ctx: &egui::Context,
        name: &str,
        every: Duration,
        mut read: impl FnMut() -> T + Send + 'static,
    ) -> Watch<T> {
        let (stop, stopped) = channel::<()>();
        let changed = Arc::new(Mutex::new(None));
        let shared = Arc::clone(&changed);
        let ctx = ctx.clone();
        let mut last = read();
        let started = std::thread::Builder::new().name(name.to_owned()).spawn(move || {
            while stopped.recv_timeout(every) == Err(RecvTimeoutError::Timeout) {
                let now = read();
                if now != last {
                    last = now.clone();
                    *shared.lock().unwrap_or_else(PoisonError::into_inner) = Some(now);
                    ctx.request_repaint();
                }
            }
        });
        if let Err(error) = started {
            applog::error("window", format!("Couldn't start {name}: {error}"));
        }
        Watch { changed, _stop: stop }
    }

    /// What it reads now, if that changed since this was last asked.
    fn changed(&self) -> Option<T> {
        self.changed.lock().unwrap_or_else(PoisonError::into_inner).take()
    }
}

/// The result of the task in `slot` once it has ended, which empties the slot: `Some(None)` if it ended
/// without one, as when it panicked.
fn finished<T>(slot: &mut Option<Task<T>>) -> Option<Option<T>> {
    let task = slot.as_ref()?;
    let result = match task.receiver.try_recv() {
        Ok(value) => Some(value),
        Err(TryRecvError::Empty) => return None,
        Err(TryRecvError::Disconnected) => None,
    };
    *slot = None;
    Some(result)
}

// --- The window -----------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Tab {
    Checklist,
    Apps,
    Setup,
    Info,
}

impl Tab {
    const ALL: [Tab; 4] = [Tab::Checklist, Tab::Apps, Tab::Setup, Tab::Info];
    const NAMES: [&str; 4] = ["Checklist", "Apps", "Set up (beta)", "PC info"];

    fn name(self) -> &'static str {
        Tab::NAMES[Tab::ALL.iter().position(|tab| *tab == self).unwrap_or(0)]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Page {
    Main,
    Settings,
    Usb,
    Devices,
    Changes,
    /// What can be tidied up in an area that has a page of its own.
    Tidy(Area),
}

impl Page {
    /// The page of a name such as "Settings" or "Privacy".
    fn named(name: &str) -> Option<Page> {
        let areas = [Area::Folders, Area::Privacy].map(|area| (format!("{area:?}"), Page::Tidy(area)));
        let pages = [Page::Settings, Page::Usb, Page::Devices, Page::Changes].map(|page| (format!("{page:?}"), page));
        pages.into_iter().chain(areas).find(|(known, _)| known == name).map(|(_, page)| page)
    }
}

/// How far the page is scrolled and how far it can be, in points, as the last frame left it.
#[derive(Clone, Copy, Debug, Default)]
struct Scrolled {
    offset: f32,
    max: f32,
    page: f32,
}

impl Scrolled {
    fn of<R>(output: &egui::scroll_area::ScrollAreaOutput<R>) -> Scrolled {
        let page = output.inner_rect.height();
        let max = (output.content_size.y - page).max(0.0);
        Scrolled { offset: output.state.clamped_offset().y, max, page }
    }

    /// How far down a key scrolls the page, or up where negative.
    fn delta(self, key: Key) -> f32 {
        // A page down keeps the last lines of the page before in sight.
        let page = (self.page - 48.0).max(48.0);
        let target = match key {
            Key::PageDown => self.offset + page,
            Key::PageUp => self.offset - page,
            Key::Home => 0.0,
            Key::End => self.max,
            _ => self.offset,
        };
        target.clamp(0.0, self.max) - self.offset
    }
}

/// Page Up or Page Down, Home or End, if one of them was just pressed.
fn scroll_key(ctx: &egui::Context) -> Option<Key> {
    ctx.input_mut(|input| SCROLL_KEYS.into_iter().find(|key| input.consume_key(Modifiers::NONE, *key)))
}

/// Where the keyboard goes on. egui forgets that once a dialog takes the keyboard, and if the control that has it goes
/// away, as a button may once it is pressed. Tab would then start over at the top.
#[derive(Default)]
struct Keyboard {
    /// What had it before a dialog.
    before: Option<Id>,
    /// The controls before and after the one that went away.
    beside: [Option<Id>; 2],
    /// The page drawn last.
    page: Option<(Page, Tab)>,
}

impl Keyboard {
    /// To be called before a dialog takes the keyboard. One right after another leaves it as it is.
    fn note(&mut self, ctx: &egui::Context) {
        ctx.memory(|memory| {
            if memory.top_modal_layer().is_none() {
                self.before = memory.focused();
            }
        });
    }

    /// To be called in a frame without a dialog, once the page is drawn: until then egui keeps the keyboard from all that
    /// was behind the last one.
    fn give_back(&mut self, ctx: &egui::Context) {
        if let Some(id) = self.before.take() {
            ctx.memory_mut(|memory| memory.request_focus(id));
            ctx.request_repaint();
        }
    }

    /// To be called once everything is drawn. Remembers where the control with the keyboard was if it went away. While a
    /// `dialog` is open, that is the one behind it: a dialog's own buttons go away as well, but it is the page that is
    /// gone on with. Another page starts at its top.
    fn look(&mut self, ctx: &egui::Context, page: (Page, Tab), dialog: bool) {
        if self.page.replace(page) != Some(page) {
            self.beside = [None; 2];
            return;
        }
        let had = if dialog { self.before } else { ctx.memory(|memory| memory.focused()) };
        let Some(id) = had else { return };
        let beside = ctx.viewport(|viewport| {
            let (now, last) = (&viewport.this_pass.widgets, &viewport.prev_pass.widgets);
            if now.contains(id) {
                return Some([None; 2]);
            }
            let (layer, index) = last.order(id)?;
            let mut beside = [None; 2];
            for (at, widget) in last.get_layer(layer).enumerate() {
                if widget.enabled && widget.sense.is_focusable() && now.contains(widget.id) {
                    beside[usize::from(at > index)] = Some(widget.id);
                    if at > index {
                        break;
                    }
                }
            }
            (beside != [None; 2]).then_some(beside)
        });
        if let Some(beside) = beside {
            self.beside = beside;
        }
    }

    /// To be called before anything is drawn. If Tab is pressed, puts the keyboard on the control before the one that
    /// went away, and egui passes it on to the next. With Shift, the other way round.
    fn go_on(&mut self, ctx: &egui::Context) {
        let (clicked, from) = ctx.input(|input| {
            let from = input.events.iter().find_map(|event| match event {
                egui::Event::Key { key: Key::Tab, pressed: true, modifiers, .. } if modifiers.is_none() => Some(0),
                egui::Event::Key { key: Key::Tab, pressed: true, modifiers, .. } if modifiers.shift_only() => Some(1),
                _ => None,
            });
            (input.pointer.any_pressed(), from)
        });
        if clicked {
            // The mouse goes on elsewhere.
            self.beside = [None; 2];
        }
        let (dialog, focused) = ctx.memory(|memory| (memory.top_modal_layer().is_some(), memory.focused()));
        let drawn = |id: &Id| ctx.viewport(|viewport| viewport.prev_pass.widgets.contains(*id));
        let from = from.and_then(|from: usize| self.beside[from]).filter(drawn);
        if let Some(from) = from
            && !dialog
            && !focused.as_ref().is_some_and(drawn)
        {
            ctx.memory_mut(|memory| memory.request_focus(from));
        }
    }
}

enum Dialog {
    Message {
        title: String,
        body: String,
    },
    AskReminder,
    /// That this version of Windows no longer gets updates, told once.
    SupportEnded(support::Ended),
    /// That winget is needed and may be switched off.
    WingetSwitchedOff,
    /// Whether to get App Installer, which brings the winget that is needed, or why that failed.
    GetWinget {
        missing: winget::Missing,
        trouble: Option<winget::Trouble>,
        then: AfterWinget,
    },
    RestoreDefaults,
    /// Whether to remove these apps, and whether there is no Microsoft Store to get them back from.
    RemoveApps(Vec<apps::App>, bool),
    UndoChange(Box<changes::Change>),
    /// Whether to turn these on or off.
    Tidy {
        area: Area,
        items: Vec<tidy::Item>,
        on: bool,
    },
    /// Which of the devices is the user's. `key` is ticked off on the Set up tab once they said.
    ChooseDevice {
        kind: sound::Kind,
        devices: Vec<sound::Device>,
        key: &'static str,
        picked: usize,
    },
    /// Which drive the user's files are to be on.
    ChooseDrive {
        offer: folders::Offer,
        picked: usize,
    },
    /// Whether to make all these settings at once, or with the second choice only the recommended ones.
    ApplyAll {
        tweaks: Vec<Tweak>,
        picked: usize,
    },
    /// Whether the monitors' new refresh rate looks right. They go back by themselves after `until`.
    KeepRate {
        displays: Vec<Display>,
        until: Instant,
    },
}

/// What a dialog says and the buttons it has, from left to right.
#[derive(Default)]
struct DialogText {
    title: String,
    body: String,
    buttons: Vec<(String, Look)>,
    /// The button the keyboard starts on: the one that changes nothing, where a dialog erases something.
    focus: usize,
    /// Under headings, what is said before something is done.
    points: Vec<tidy::Point>,
    /// What there is to pick from: each with its name, a note, and whether it is picked.
    choices: Vec<(String, String, bool)>,
}

/// A change the page asked for while it was drawn, made once it is drawn.
enum Action {
    Toggle(String),
    OpenStep(String),
    /// The vendor's app for a graphics card, or else its driver download page.
    OpenDriver {
        vendor: Vendor,
        url: String,
    },
    Tab(Tab),
    Page(Page),
    Back,
    SetAutostart(bool),
    Schedule {
        weekday: u32,
        hour: u32,
    },
    Appearance(String),
    ShowSetupTab(bool),
    MoveStep {
        from: usize,
        to: usize,
    },
    RemoveStep(usize),
    AddStep(Step),
    AskRestoreDefaults,
    Undo,
    Restart,
    OpenUrl(String),
    /// Open a page, such as one in Settings, where a step may get done, and look into the step again once
    /// the window is back in use.
    OpenForStep {
        target: String,
        step: &'static str,
    },
    AskRemoveApps(Vec<apps::App>),
    AskUndoChange(Box<changes::Change>),
    AskTidy(Area, Vec<tidy::Item>, bool),
    /// Stop getting App Installer.
    CancelWinget,
}

/// What a console is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Seen {
    open: bool,
    /// Whether it runs a program.
    running: bool,
    /// Whether a program it ran ended with an error, as winget does when an upgrade failed or was cancelled. Those it
    /// skips are none.
    failed: bool,
}

/// A console a step's Open button started, such as the one running `winget upgrade --all`.
struct Console {
    step: String,
    /// Looked at every second on a thread of its own. None until that thread has looked.
    watch: Watch<Option<Seen>>,
    /// Whether the console has run a program, such as winget, since the step was last looked up again.
    busy: bool,
    rechecked: bool,
    /// Whether its command upgrades all the step had waiting, until that has been compared with what is left.
    compare: bool,
    /// What the step had waiting when its command started, if that was known.
    before: Option<BTreeSet<String>>,
}

impl Console {
    fn start(ctx: &egui::Context, step: &str, mut process: Child) -> Console {
        let mut programs = system::Programs::of(process.id());
        let mut looked = false;
        let watch = Watch::start(ctx, "console", CONSOLE_POLL, move || {
            // The first look, which the watch makes on the window's thread, is left to its own thread.
            if !std::mem::replace(&mut looked, true) {
                return None;
            }
            let open = matches!(process.try_wait(), Ok(None));
            let (running, failed) = programs.look();
            Some(Seen { open, running: open && running, failed })
        });
        Console { step: step.to_owned(), watch, busy: false, rechecked: false, compare: false, before: None }
    }
}

/// A step whose Open button handed over to another program, such as Settings for Windows Update. What it had
/// waiting may be installed by the time the window gets the focus back, so it is looked into again then.
struct Stale {
    id: String,
    opened: Instant,
    checked: Instant,
}

/// What the window shows from the registry, and whether winget is there. Read with each tick and when the window gets
/// the focus back, not with every frame.
struct Registry {
    defender_updated: Option<std::time::SystemTime>,
    /// How Defender's service starts.
    defender_starts: Option<Start>,
    /// The services Windows Update needs that are turned off.
    updates_off: Vec<&'static str>,
    /// Whether Windows waits for a restart, as after an update, or once a part of it was removed or turned on.
    restart: bool,
    self_update_allowed: bool,
    winget_missing: bool,
}

impl Registry {
    fn read() -> Registry {
        Registry {
            defender_updated: system::defender_updated(),
            defender_starts: services::start_of("WinDefend"),
            updates_off: update_services::off(),
            restart: pcinfo::restart_pending(),
            self_update_allowed: system::self_update_allowed(),
            winget_missing: winget::missing(),
        }
    }

    fn winget_came_since(&self, before: &Registry) -> bool {
        before.winget_missing && !self.winget_missing
    }
}

/// What goes on once winget is set up.
enum AfterWinget {
    /// Opening this step of the checklist.
    Step(String),
    /// Installing the apps ticked on the Set up tab by then.
    Install,
}

/// Having Windows get winget ready, one way or the other.
struct WingetSetup {
    then: AfterWinget,
    /// Empty once what came of it was taken in.
    task: Option<Task<WingetEnd>>,
    /// Set while Windows gets App Installer, rather than setting up the one there is.
    getting: Option<Getting>,
}

/// Windows getting App Installer from Microsoft Store.
struct Getting {
    progress: Arc<Mutex<Progress>>,
    cancel: Sender<()>,
}

/// What came of getting winget ready.
enum WingetEnd {
    SetUp(Result<(), winget::Failure>),
    /// Why there was none before, and what came of getting it.
    Got(winget::Missing, winget::Got),
}

/// What follows from that.
enum AfterSetup {
    GoOn(AfterWinget),
    Show(Dialog),
    Nothing,
}

/// The checklist as it was before a step was removed or the default steps restored.
struct Undo {
    text: String,
    steps: Vec<Step>,
    /// The ticks that went with the removed step.
    ticked: Vec<String>,
    /// This week, unless it was finished before the change. Without what that took away it can be before Undo.
    credit: Option<state::Credit>,
    until: Instant,
}

pub struct App {
    ctx: egui::Context,
    state: State,
    path: PathBuf,
    /// Where the window was when the last frame was drawn, and the file to keep that in, but for a test.
    place: Option<Place>,
    place_file: Option<PathBuf>,
    /// How much Windows' text size enlarges the window, without what Ctrl and Plus add.
    opened_zoom: f32,
    /// Keeps Windows from restarting in the middle of a move of the user's files.
    hold_up: Option<folders::HoldUp>,
    page: Page,
    tab: Tab,
    search: Arc<SharedSearch>,
    pending: PendingChecks,
    drivers: DriverChecks,
    /// When the steps were last looked into.
    checked_at: Option<Instant>,
    storage: Option<(String, u64, u64)>,
    registry: Registry,
    /// What Windows' Security Center said, once it was asked and has started.
    protection: Option<Protection>,
    protection_look: Option<Task<Option<Protection>>>,
    /// Whether there is no Microsoft Store, once that was looked up.
    no_store: Option<bool>,
    store_look: Option<Task<bool>>,
    /// Whether a Windows 10 with extended updates still gets them, looked up at the start.
    support_look: Option<Task<Option<support::Ended>>>,
    /// Whether the app starts with Windows, or is about to while a change is made.
    autostart: bool,
    /// Whether Task Manager keeps it from that, looked up when the settings open.
    autostart_held_back: bool,
    /// The change to starting with Windows being made, and whether it turns it on. Task Scheduler can take a
    /// while to answer.
    autostart_change: Option<Task<(bool, Result<(), String>)>>,
    /// The change asked for while another was being made, which is made next.
    autostart_next: Option<bool>,
    /// Whether each vendor's graphics app is installed, found out once until the window gets the focus back.
    vendor_apps: BTreeMap<Vendor, Option<VendorApp>>,
    stale: Vec<Stale>,
    /// The consoles Open buttons started, such as winget's.
    consoles: Vec<Console>,
    /// Getting winget ready where Windows hasn't yet, for what needs it.
    winget_setup: Option<WingetSetup>,
    dialogs: VecDeque<Dialog>,
    dialog_focus_pending: bool,
    keyboard: Keyboard,
    /// How many dialogs are done with.
    dialogs_answered: u32,
    dialog_scrolled: Scrolled,
    actions: Vec<Action>,
    undo: Option<Undo>,
    save_failed_shown: bool,
    focused: bool,
    /// Whether a text field had the keyboard, or a pop-up was open, when the last frame was drawn. egui lets
    /// go of both on Escape before the next frame begins, so Escape asks these whether it was meant for them.
    typing: bool,
    popup_open: bool,
    /// How far the page was scrolled when the last frame was drawn, for the keys that scroll it.
    scrolled: Scrolled,
    next_tick: Instant,
    front_until: Option<Instant>,
    ask_at: Option<Instant>,
    apps: AppsPage,
    setup: SetupPage,
    info: InfoPage,
    settings: SettingsPage,
    usb: UsbPage,
    devices: DevicesPage,
    changes: ChangesPage,
    tidy: TidyPage,
}

impl App {
    fn new(ctx: egui::Context, state: State, path: PathBuf, reminder: bool) -> App {
        let notify: Arc<dyn Fn() + Send + Sync> = {
            let ctx = ctx.clone();
            Arc::new(move || ctx.request_repaint())
        };
        let search = Arc::new(SharedSearch::new(Box::new(pending::search_windows_update)));
        let mut pending = PendingChecks::new(pending::standard_lookups(search.clone()), notify.clone());
        pending.remember_skips(pending::WINGET, state.winget_skipped.clone());
        let drivers = DriverChecks::standard(notify);
        apply_appearance(&ctx, &state.settings.appearance);
        let now = Instant::now();
        let mut front_until = None;
        if reminder {
            ctx.send_viewport_cmd(ViewportCommand::WindowLevel(WindowLevel::AlwaysOnTop));
            ctx.send_viewport_cmd(ViewportCommand::Focus);
            front_until = Some(now + FRONT_FOR);
        }
        // The installed app sets itself up to start with Windows only once asked, on its first start.
        let ask_at = (system::is_release() && state.settings.autostart.is_none()).then(|| now + ASK_AFTER);
        let mut app = App {
            settings: SettingsPage::new(),
            apps: AppsPage::default(),
            setup: SetupPage::default(),
            info: InfoPage::default(),
            usb: UsbPage::new(),
            devices: DevicesPage::new(),
            changes: ChangesPage::default(),
            tidy: TidyPage::default(),
            ctx,
            state,
            path,
            place: None,
            place_file: None,
            opened_zoom: 1.0,
            hold_up: None,
            page: Page::Main,
            tab: Tab::Checklist,
            search,
            pending,
            drivers,
            checked_at: None,
            storage: system::system_drive_space(),
            registry: Registry::read(),
            protection: None,
            protection_look: None,
            no_store: None,
            store_look: None,
            support_look: None,
            autostart: autostart::enabled(),
            autostart_held_back: false,
            autostart_change: None,
            autostart_next: None,
            vendor_apps: BTreeMap::new(),
            stale: Vec::new(),
            consoles: Vec::new(),
            winget_setup: None,
            dialogs: VecDeque::new(),
            dialog_focus_pending: false,
            keyboard: Keyboard::default(),
            dialogs_answered: 0,
            dialog_scrolled: Scrolled::default(),
            actions: Vec::new(),
            undo: None,
            save_failed_shown: false,
            focused: false,
            typing: false,
            popup_open: false,
            scrolled: Scrolled::default(),
            next_tick: now + TICK,
            front_until,
            ask_at,
        };
        app.refresh_checks(false);
        if app.apps_shown() {
            app.start_scan();
        }
        if let Some(kept) = app.state.damaged.take() {
            let folder = app.path.parent().unwrap_or(&app.path).display();
            let text = format!("The file with your steps and settings was damaged and is kept as {kept} in {folder}.");
            app.message("Your checklist starts new", text);
            app.save();
        }
        let today = state::local_now().date_naive();
        if support::enrolled() {
            app.support_look = Some(Task::spawn(&app.ctx, "support", move || support::ended(today)));
        } else {
            app.tell_of_support(support::ended(today));
        }
        // A test of a debug build opens a tab or page straight away, by its name, from UPDATE_CHECK_TAB="PC info"
        // or UPDATE_CHECK_TAB="Devices".
        if cfg!(debug_assertions)
            && let Ok(name) = std::env::var("UPDATE_CHECK_TAB")
        {
            if let Some(tab) = app.tabs().into_iter().find(|tab| tab.name() == name) {
                app.show_tab(tab);
            } else if let Some(page) = Page::named(&name) {
                app.show_page(page);
            }
        }
        app
    }

    /// Says once that Windows no longer gets updates.
    fn tell_of_support(&mut self, ended: Option<support::Ended>) {
        if support::forget_lapse(ended.as_ref(), &mut self.state.notices_seen) {
            self.save();
        }
        if let Some(ended) = ended
            && !self.state.notices_seen.contains(&ended.key())
        {
            self.push_dialog(Dialog::SupportEnded(ended));
        }
    }

    // --- Looking into the steps -------------------------------------------------------------------------

    /// The steps whose lookups are wanted: the checklist's, and Windows Update while the PC info tab, which
    /// says whether Windows is up to date, is open.
    fn wanted(&self) -> Vec<String> {
        let mut ids: Vec<String> = self.state.steps.iter().map(|step| step.id.clone()).collect();
        if self.page == Page::Main && self.tab == Tab::Info {
            ids.push(pending::WINDOWS_UPDATE.to_owned());
        }
        ids
    }

    /// Start the lookups that haven't run, or failed a while ago, or all of them with `recheck`.
    fn refresh_checks(&mut self, recheck: bool) {
        self.checked_at = Some(Instant::now());
        let ids = self.wanted();
        if ids.iter().any(|id| id == state::GRAPHICS_STEP) {
            self.drivers.refresh(recheck);
        }
        // Walking the temp folder takes a while, so only when the other lookups run again too.
        if ids.iter().any(|id| id == state::STORAGE_STEP) && (recheck || !self.looked_at(Area::Space)) {
            self.look_at(Area::Space);
            self.look_at(Area::Windows);
        }
        if ids.iter().any(|id| id == state::FIREWALL_STEP) && (recheck || !self.looked_at(Area::Firewall)) {
            self.look_at(Area::Firewall);
        }
        self.look_at_protection();
        // It hardly ever goes, but a PC without it may have got it since.
        let look = recheck || self.no_store != Some(false);
        if look && self.state.steps.iter().any(|step| store::opened_by(&step.action)) {
            self.look_for_store();
        }
        self.pending.refresh(ids.iter().map(String::as_str), recheck);
    }

    /// Looks whether there is a Microsoft Store.
    fn look_for_store(&mut self) {
        if self.store_look.is_none() {
            self.store_look = Some(Task::spawn(&self.ctx, "store", store::missing));
        }
    }

    /// Asks Windows' Security Center about virus protection and the firewall, if the checklist has a step for them.
    fn look_at_protection(&mut self) {
        let asks = |step: &Step| matches!(step.id.as_str(), state::DEFENDER_STEP | state::FIREWALL_STEP);
        if self.protection_look.is_none() && self.state.steps.iter().any(asks) {
            self.protection_look = Some(Task::spawn(&self.ctx, "protection", Protection::read));
        }
    }

    /// Look into a step again, as after the user may have installed what it had waiting.
    fn recheck_step(&mut self, id: &str) {
        match id {
            state::GRAPHICS_STEP => {
                self.drivers.refresh(true);
            }
            state::APPS_STEP => self.start_scan(),
            setup_tab::SETUP => self.look_at_pc(),
            state::STORAGE_STEP => {
                self.storage = system::system_drive_space();
                self.look_at(Area::Space);
                self.look_at(Area::Windows);
            }
            pending::WINDOWS_UPDATE | pending::DRIVERS => {
                // Both are counted from one search, which installing either may have changed.
                self.search.forget();
                let wanted = self.wanted();
                let ids = [pending::WINDOWS_UPDATE, pending::DRIVERS];
                self.pending.refresh(ids.into_iter().filter(|id| wanted.iter().any(|other| other == id)), true);
            }
            _ => {
                self.pending.refresh([id], true);
            }
        }
    }

    fn mark_stale(&mut self, id: &str) {
        let now = Instant::now();
        self.stale.retain(|stale| stale.id != id);
        self.stale.push(Stale { id: id.to_owned(), opened: now, checked: now });
    }

    fn focus_gained(&mut self) {
        // Coming back after freeing up space, installing a graphics app or updating Defender's protection: each
        // takes microseconds to see.
        self.storage = system::system_drive_space();
        let winget_came = self.read_registry();
        self.vendor_apps.clear();
        if self.checked_at.is_none_or(|at| at.elapsed() > FOCUS_RECHECK) {
            self.refresh_checks(false);
        }
        if winget_came {
            self.look_for_upgrades();
        }
        let now = Instant::now();
        self.stale.retain(|stale| now.duration_since(stale.opened) < STALE_FOR);
        let due: Vec<String> = self
            .stale
            .iter_mut()
            .filter(|stale| now.duration_since(stale.checked) >= STALE_AWAY)
            .map(|stale| {
                stale.checked = now;
                stale.id.clone()
            })
            .collect();
        for id in due {
            self.recheck_step(&id);
        }
        self.apps_focus_gained();
        self.setup_focus_gained();
        self.usb_focus_gained();
        self.devices_focus_gained();
        self.changes_focus_gained();
        self.tidy_focus_gained();
    }

    /// Whether the window is minimized, so nobody sees what a page shows.
    fn minimized(&self) -> bool {
        self.ctx.input(|input| input.viewport().minimized == Some(true))
    }

    /// Consoles are watched while the window is minimized too: whether a command failed can't be seen afterwards.
    fn poll_consoles(&mut self) {
        let mut done = Vec::new();
        self.consoles.retain_mut(|console| {
            let Some(Some(Seen { open, running, failed })) = console.watch.changed() else { return true };
            // cmd.exe keeps the window open once the command is through, so the step is looked up again as soon
            // as the command ends, such as `winget upgrade --all`, and once more on closing if it hadn't ended.
            if running {
                console.busy = true;
            } else if console.busy || (!open && !console.rechecked) {
                console.busy = false;
                console.rechecked = true;
                // Only a command that ran to its end without an error shows what it leaves alone. What failed, was
                // cancelled or had its window closed on it is still to be done.
                let compare = std::mem::take(&mut console.compare) && open && !failed;
                done.push((console.step.clone(), compare, console.before.take()));
            }
            open
        });
        for (id, compare, before) in done {
            if compare {
                self.pending.compare_next_lookup(&id, before);
            }
            self.recheck_step(&id);
        }
    }

    /// Reads what the window shows from the registry again. Returns whether winget has come since the last time.
    fn read_registry(&mut self) -> bool {
        let before = std::mem::replace(&mut self.registry, Registry::read());
        self.registry.winget_came_since(&before)
    }

    /// Looks up what winget can upgrade, without waiting until the lookups that failed while there was no winget are
    /// due again.
    fn look_for_upgrades(&mut self) {
        if self.wanted().iter().any(|id| id == pending::WINGET) {
            self.recheck_step(pending::WINGET);
        }
    }

    /// Saves what winget left alone with the checklist, so it isn't counted again after a restart.
    fn save_skips(&mut self) {
        let skipped = self.pending.remembered_skips(pending::WINGET);
        if skipped != self.state.winget_skipped {
            self.state.winget_skipped = skipped;
            self.save();
        }
    }

    fn tick(&mut self) {
        let now = Instant::now();
        if now < self.next_tick {
            return;
        }
        self.next_tick = now + TICK;
        // Space fills up while the window waits in the background, as when a game downloads, and Defender
        // updates its protection by itself.
        self.storage = system::system_drive_space();
        if self.read_registry() {
            self.look_for_upgrades();
        }
        // The Security Center only starts a while after signing in.
        if self.protection.is_none_or(|now| now == Protection::UNKNOWN) && protection::may_start() {
            self.look_at_protection();
        }
        if self.new_week_if_due() {
            self.save();
            self.settings.update_wanted = Some(Instant::now());
        }
        self.look_for_update_in_new_week();
        // A count that couldn't be looked up, as at sign-in before the PC is online, is tried again by itself,
        // also while the window keeps the focus.
        let ids = self.wanted();
        self.pending.refresh(ids.iter().map(String::as_str), false);
    }

    /// Starts a new week if one has begun, which the caller saves. Returns whether it did.
    fn new_week_if_due(&mut self) -> bool {
        if !self.state.roll_over(&state::local_now()) {
            return false;
        }
        if self.checked_at.is_some() {
            // A week on, there may be new drivers, packages and Windows updates, apps to remove, and things to
            // clean up. What was found last week ticks nothing off anymore.
            self.protection = None;
            self.forget_what_the_steps_found();
            self.forget_the_apps_found();
            self.refresh_checks(true);
        }
        true
    }

    // --- Changes ----------------------------------------------------------------------------------------

    fn save(&mut self) {
        if let Err(error) = state::save(&self.state, &self.path) {
            applog::error("state", format!("Couldn't save the checklist to {}: {error}", self.path.display()));
            if !self.save_failed_shown {
                self.save_failed_shown = true;
                self.message(
                    "Couldn't save your checklist",
                    format!("Your changes stay in this window but may be lost when it closes.\n\n{error}"),
                );
            }
        }
    }

    /// Goes on where the app's own files are now, which a move of the user's folders can take along. What was saved
    /// while they were copied is saved again.
    fn follow_own_files(&mut self) {
        let path = state::data_file();
        if path != self.path {
            self.place_file = self.place_file.take().map(|_| path.with_file_name("window.json"));
            self.path = path;
            self.save();
        }
    }

    fn push_dialog(&mut self, dialog: Dialog) {
        if self.dialogs.is_empty() {
            self.dialog_focus_pending = true;
        }
        self.dialogs.push_back(dialog);
    }

    fn message(&mut self, title: impl Into<String>, body: impl Into<String>) {
        self.push_dialog(Dialog::Message { title: title.into(), body: body.into() });
    }

    /// Turns starting with Windows on or off, or moves the daily check to the hour set, on a thread of its own.
    /// The switch moves at once.
    fn set_autostart(&mut self, enabled: bool) {
        self.autostart = enabled;
        if self.autostart_change.is_some() {
            self.autostart_next = Some(enabled);
            return;
        }
        let hour = self.state.settings.hour;
        self.autostart_change = Some(Task::spawn(&self.ctx, "autostart", move || {
            let result = if enabled { autostart::enable(hour) } else { autostart::disable() };
            (enabled, result)
        }));
    }

    fn collect_autostart(&mut self) {
        if let Some(result) = finished(&mut self.autostart_change) {
            self.autostart_changed(result);
        }
    }

    /// Takes in how a change to starting with Windows went, and makes the one asked for meanwhile.
    fn autostart_changed(&mut self, result: Option<(bool, Result<(), String>)>) {
        let error = match result {
            Some((_, Ok(()))) => None,
            Some((enabled, Err(error))) => {
                let what = if enabled { "on" } else { "off" };
                applog::error("autostart", format!("Couldn't turn the automatic reminder {what}: {error}"));
                Some(error)
            }
            None => {
                applog::error("autostart", "Changing the automatic reminder stopped unexpectedly");
                Some("It stopped unexpectedly. The log has the details.".to_owned())
            }
        };
        if let Some(error) = error {
            self.message("Couldn't change the automatic reminder", error);
        }
        self.autostart = autostart::enabled();
        self.autostart_held_back = autostart::held_back();
        // Remembered so the app doesn't ask again on its next start.
        self.state.settings.autostart = Some(self.autostart);
        self.save();
        if let Some(enabled) = self.autostart_next.take() {
            self.set_autostart(enabled);
        }
    }

    /// The tabs shown, which leave out Set up unless it is turned on in Settings.
    fn tabs(&self) -> Vec<Tab> {
        Tab::ALL.into_iter().filter(|tab| *tab != Tab::Setup || self.state.settings.setup_tab).collect()
    }

    fn show_tab(&mut self, tab: Tab) {
        self.page = Page::Main;
        self.tab = tab;
        match tab {
            Tab::Checklist => {}
            Tab::Apps => self.apps_visited(),
            Tab::Setup => self.setup_visited(),
            Tab::Info => {
                self.info_visited();
                self.pending.refresh([pending::WINDOWS_UPDATE], false);
            }
        }
    }

    fn show_page(&mut self, page: Page) {
        self.page = page;
        match page {
            Page::Usb => self.usb_visited(),
            Page::Devices => self.devices_visited(),
            Page::Changes => self.changes_visited(),
            Page::Tidy(area) => self.area_visited(area),
            Page::Settings => self.autostart_held_back = autostart::held_back(),
            Page::Main => {}
        }
    }

    fn go_back(&mut self) {
        match self.page {
            Page::Usb | Page::Changes => self.show_page(Page::Settings),
            // Set up may just have been turned off there. The tab changes only now, as the page's controls and with
            // them the keyboard go by it.
            Page::Settings if !self.tabs().contains(&self.tab) => self.show_tab(Tab::Checklist),
            Page::Settings | Page::Devices | Page::Tidy(_) => self.show_tab(self.tab),
            Page::Main => {}
        }
    }

    fn open_step(&mut self, id: &str) {
        if id == state::APPS_STEP {
            self.show_tab(Tab::Apps);
            return;
        }
        let Some(step) = self.state.steps.iter().find(|step| step.id == id) else { return };
        let action = step.action.trim().to_owned();
        if action.is_empty() {
            return;
        }
        if system::runs_winget(&action) && winget::missing() {
            self.set_up_winget(AfterWinget::Step(id.to_owned()));
            return;
        }
        match system::open_action(&action) {
            Ok(Some(console)) => {
                let mut console = Console::start(&self.ctx, id, console);
                console.compare = id == pending::WINGET && upgrades_everything(&action);
                console.before = self.pending.found(id);
                self.consoles.push(console);
            }
            Ok(None) => self.mark_stale(id),
            Err(error) => {
                applog::warning("window", format!("Couldn't open {action}: {error}"));
                self.message(format!("Couldn't open \u{201c}{action}\u{201d}"), error);
            }
        }
    }

    /// Has Windows set winget up, which hasn't happened yet on this PC, and goes on with what needs it after that.
    fn set_up_winget(&mut self, then: AfterWinget) {
        if self.winget_setup.is_none() {
            applog::info("winget", "There is no winget yet. Having Windows set it up.");
            let task = Task::spawn(&self.ctx, "winget", || WingetEnd::SetUp(winget::set_up()));
            self.winget_setup = Some(WingetSetup { then, task: Some(task), getting: None });
        }
    }

    /// Has Windows get App Installer from Microsoft Store, and goes on with what needs winget after that. It goes on
    /// without the app too, if the window is closed meanwhile.
    fn get_winget(&mut self, missing: winget::Missing, then: AfterWinget) {
        if self.winget_setup.is_some() {
            return;
        }
        let progress = Arc::new(Mutex::new(Progress::default()));
        let (cancel, cancelled) = channel();
        let (shared, ctx) = (Arc::clone(&progress), self.ctx.clone());
        let show = move |now| {
            *shared.lock().unwrap_or_else(PoisonError::into_inner) = now;
            ctx.request_repaint();
        };
        let task = Task::spawn(&self.ctx, "winget", move || WingetEnd::Got(missing, winget::get(&cancelled, show)));
        self.winget_setup = Some(WingetSetup { then, task: Some(task), getting: Some(Getting { progress, cancel }) });
    }

    /// How far Windows is with App Installer, while it gets that.
    fn winget_progress(&self) -> Option<Progress> {
        let getting = self.winget_setup.as_ref()?.getting.as_ref()?;
        Some(*getting.progress.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn collect_winget(&mut self) {
        let Some(end) = self.winget_setup.as_mut().and_then(|setup| finished(&mut setup.task)) else { return };
        let Some(WingetSetup { then, .. }) = self.winget_setup.take() else { return };
        let end = end.unwrap_or_else(|| {
            WingetEnd::SetUp(Err((winget::Missing::NotSetUp, "it ended without an answer".to_owned())))
        });
        match &end {
            WingetEnd::SetUp(Ok(())) => applog::info("winget", "winget is set up."),
            WingetEnd::SetUp(Err((_, error))) => {
                applog::warning("winget", format!("Windows couldn't set winget up: {error}"));
            }
            WingetEnd::Got(..) => {}
        }
        let next = after_setup(then, end);
        let came = self.read_registry();
        // Opening the step for upgrades looks them up once winget is through with them.
        let upgrades = matches!(&next, AfterSetup::GoOn(AfterWinget::Step(id)) if id == pending::WINGET);
        if came && !upgrades {
            self.look_for_upgrades();
        }
        match next {
            AfterSetup::GoOn(AfterWinget::Step(id)) => self.open_step(&id),
            AfterSetup::GoOn(AfterWinget::Install) => self.install_apps(),
            AfterSetup::Show(dialog) => self.push_dialog(dialog),
            AfterSetup::Nothing => {}
        }
    }

    fn open_driver(&mut self, vendor: Vendor, url: &str) {
        let app = self.vendor_app(vendor);
        let (result, what) = match &app {
            Some(app) => (app.open(), app.name.to_owned()),
            None => (system::open_url(url), "the download page".to_owned()),
        };
        match result {
            Ok(()) => self.mark_stale(state::GRAPHICS_STEP),
            Err(error) => {
                applog::warning("window", format!("Couldn't open {what}: {error}"));
                self.message(format!("Couldn't open {what}"), error);
            }
        }
    }

    fn vendor_app(&mut self, vendor: Vendor) -> Option<VendorApp> {
        self.vendor_apps.entry(vendor).or_insert_with(|| crate::graphics::vendor_app(vendor)).clone()
    }

    fn remember_for_undo(&mut self, text: String, ticked: Vec<String>) {
        let (steps, credit) = (self.state.steps.clone(), self.state.credit_to_come());
        self.undo = Some(Undo { text, steps, ticked, credit, until: Instant::now() + UNDO_FOR });
    }

    fn undo(&mut self) {
        let Some(undo) = self.undo.take() else { return };
        self.state.steps = undo.steps;
        self.state.done.extend(undo.ticked);
        if let Some(credit) = undo.credit
            && !self.state.is_complete()
        {
            self.state.take_back(credit);
        }
        self.save();
        self.refresh_checks(false);
    }

    fn apply(&mut self, action: Action) {
        match action {
            Action::Toggle(id) => {
                let done = !self.state.done.contains(&id);
                self.state.set_done(&id, done, &state::local_now());
                self.state.remember_waiting(|id| self.pending.found(id));
                self.save();
            }
            Action::OpenStep(id) => self.open_step(&id),
            Action::OpenDriver { vendor, url } => self.open_driver(vendor, &url),
            Action::Tab(tab) => self.show_tab(tab),
            Action::Page(page) => self.show_page(page),
            Action::Back => self.go_back(),
            Action::SetAutostart(enabled) => self.set_autostart(enabled),
            Action::Schedule { weekday, hour } => {
                let settings = &self.state.settings;
                if (settings.weekday, settings.hour) == (weekday, hour) {
                    return;
                }
                // A week that is due by the day and hour until now still begins.
                self.new_week_if_due();
                self.state.reschedule(weekday, hour, &state::local_now());
                self.save();
                if system::is_release() && self.autostart {
                    // The daily check moves to the new hour.
                    self.set_autostart(true);
                }
            }
            Action::Appearance(appearance) => {
                apply_appearance(&self.ctx, &appearance);
                self.state.settings.appearance = appearance;
                self.save();
            }
            Action::ShowSetupTab(on) => {
                self.state.settings.setup_tab = on;
                self.save();
            }
            Action::MoveStep { from, to } => {
                if from < self.state.steps.len() && to < self.state.steps.len() {
                    self.undo = None;
                    self.state.steps.swap(from, to);
                    self.save();
                }
            }
            Action::RemoveStep(index) => {
                if index < self.state.steps.len() {
                    let id = self.state.steps[index].id.clone();
                    let ticked = if self.state.done.contains(&id) { vec![id.clone()] } else { Vec::new() };
                    let text = format!("Removed \u{201c}{}\u{201d}", self.state.steps[index].title);
                    self.remember_for_undo(text, ticked);
                    self.state.steps.remove(index);
                    self.state.done.remove(&id);
                    self.state.count_week(&state::local_now());
                    self.save();
                }
            }
            Action::AddStep(step) => {
                self.undo = None;
                self.state.steps.push(step);
                self.save();
                self.refresh_checks(false);
            }
            Action::AskRestoreDefaults => self.push_dialog(Dialog::RestoreDefaults),
            Action::Undo => self.undo(),
            Action::Restart => {
                RESTART.store(true, Ordering::SeqCst);
                self.ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            Action::OpenUrl(url) => {
                if let Err(error) = system::open_url(&url) {
                    applog::warning("window", format!("Couldn't open {url}: {error}"));
                    self.message(format!("Couldn't open {url}"), error);
                }
            }
            Action::OpenForStep { target, step } => match system::open_url(&target) {
                Ok(()) => self.mark_stale(step),
                Err(error) => {
                    applog::warning("window", format!("Couldn't open {target}: {error}"));
                    self.message(format!("Couldn't open {target}"), error);
                }
            },
            Action::AskRemoveApps(apps) => {
                if !apps.is_empty() {
                    self.push_dialog(Dialog::RemoveApps(apps, self.no_store == Some(true)));
                }
            }
            Action::AskUndoChange(change) => self.push_dialog(Dialog::UndoChange(change)),
            Action::AskTidy(area, items, on) => self.ask_tidy(area, items, on),
            Action::CancelWinget => {
                if let Some(getting) = self.winget_setup.as_ref().and_then(|setup| setup.getting.as_ref()) {
                    let _ = getting.cancel.send(());
                }
            }
        }
    }

    fn answer(&mut self, dialog: Dialog, answer: Option<usize>) {
        match dialog {
            Dialog::Message { .. } => {}
            // Closing the question counts as "Not now", which is remembered like any answer.
            Dialog::AskReminder => self.set_autostart(answer == Some(0)),
            Dialog::SupportEnded(ended) => {
                self.state.notices_seen.insert(ended.key());
                self.save();
                if answer == Some(0) {
                    self.actions.push(Action::OpenUrl(support::WINDOWS_UPDATE.to_owned()));
                }
            }
            Dialog::WingetSwitchedOff => {
                let ways = winget::Missing::SwitchedOff.ways_on();
                if let Some(target) = answer.and_then(|index| ways.get(index)) {
                    self.open_for_winget(target);
                }
            }
            Dialog::GetWinget { missing, trouble, then } => {
                let ways = ways_to_winget(missing, trouble.as_ref());
                match answer.and_then(|index| ways.get(index)) {
                    Some((_, _, WayToWinget::Get)) => self.get_winget(missing, then),
                    Some((_, _, WayToWinget::Open(target))) => self.open_for_winget(target),
                    Some((_, _, WayToWinget::Close)) | None => {}
                }
            }
            Dialog::RestoreDefaults => {
                if answer == Some(0) {
                    self.remember_for_undo("Restored the default steps".to_owned(), Vec::new());
                    self.state.steps = state::default_steps();
                    self.state.count_week(&state::local_now());
                    self.save();
                    self.refresh_checks(false);
                }
            }
            Dialog::RemoveApps(apps, no_store) => {
                if answer == Some(0) {
                    self.start_removal(apps, no_store);
                }
            }
            Dialog::UndoChange(change) => {
                if answer == Some(0) {
                    self.undo_change(*change);
                }
            }
            Dialog::Tidy { area, items, on } => {
                if answer == Some(0) {
                    self.start_tidying(area, items, on);
                }
            }
            Dialog::ChooseDevice { kind, mut devices, key, picked } => {
                if answer == Some(0) && picked < devices.len() {
                    self.use_device(kind, devices.swap_remove(picked), key);
                }
            }
            Dialog::ChooseDrive { offer, picked } => {
                if answer == Some(0) {
                    self.move_files(offer, picked);
                }
            }
            Dialog::ApplyAll { tweaks, picked } => {
                if answer == Some(0) {
                    self.apply_all(&tweaks, picked);
                }
            }
            Dialog::KeepRate { .. } => self.keep_rate(answer == Some(0)),
        }
    }

    /// Opens a page where the user may get winget.
    fn open_for_winget(&mut self, target: &str) {
        self.actions.push(Action::OpenForStep { target: target.to_owned(), step: pending::WINGET });
    }

    // --- Drawing ----------------------------------------------------------------------------------------

    fn header(&mut self, ui: &mut Ui) {
        let p = ui::palette(ui.ctx());
        let frame = Frame::new().fill(p.bg).inner_margin(Margin { left: 28, right: 28, top: 24, bottom: 14 });
        egui::Panel::top("header").frame(frame).resizable(false).show_separator_line(false).show(ui, |ui| {
            match self.page {
                Page::Main => self.main_header(ui),
                Page::Settings => self.sub_header(ui, "Settings"),
                Page::Usb => self.sub_header(ui, "Reset a USB drive"),
                Page::Devices => self.sub_header(ui, "Connected devices"),
                Page::Changes => self.sub_header(ui, "Changes"),
                Page::Tidy(area) => self.area_header(ui, area),
            }
        });
    }

    fn main_header(&mut self, ui: &mut Ui) {
        let p = ui::palette(ui.ctx());
        let now = state::local_now();
        let width = ui.available_width();
        let size = ui::button_size(ui, "Settings", Look::Quiet);
        let top = ui.cursor().min;
        // Settings sits at the top right, beside the small heading and the headline, its text in line with the edge.
        let button = Rect::from_min_size(pos2(top.x + width - size.x + ui::BUTTON_PAD, top.y - 6.0), size);
        if ui::button_at(ui, button, Id::unique("open-settings"), "Settings", Look::Quiet, true).clicked() {
            self.actions.push(Action::Page(Page::Settings));
        }
        let complete = self.state.is_complete();
        let beside = UiBuilder::new().max_rect(Rect::from_min_size(top, vec2(width - size.x - 12.0, f32::INFINITY)));
        let used = ui
            .scope_builder(beside, |ui| {
                ui.label(
                    egui::RichText::new("WEEKLY UPDATE CHECK")
                        .font(ui::bold(11.0))
                        .color(p.accent_label)
                        .extra_letter_spacing(0.6),
                );
                ui::text(ui, if complete { "All caught up" } else { "Time for updates" }, ui::bold(26.0), p.text);
            })
            .response
            .rect;
        // The scope only takes the room its text needs, which may be less than the button's.
        ui.add_space((button.bottom() - used.bottom()).max(0.0));
        ui::text(ui, summary_text(&self.state, &now), ui::regular(13.0), p.muted);
        ui.add_space(14.0);
        let total = self.state.steps.len();
        let fraction = if total == 0 { 0.0 } else { self.state.done_count() as f32 / total as f32 };
        ui::progress(ui, Id::unique("progress"), fraction, if complete { p.success } else { p.accent });
        ui.add_space(16.0);
        let tabs = self.tabs();
        let names: Vec<&str> = tabs.iter().map(|tab| tab.name()).collect();
        let picked = tabs.iter().position(|tab| *tab == self.tab).unwrap_or(0);
        if let Some(index) = ui::segmented(ui, Id::unique("tabs"), &names, picked) {
            self.actions.push(Action::Tab(tabs[index]));
        }
    }

    fn sub_header(&mut self, ui: &mut Ui, title: &str) {
        let p = ui::palette(ui.ctx());
        const LABEL: &str = "\u{2190} Back";
        let size = ui::button_size(ui, LABEL, Look::Quiet);
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        // Its text in line with the title below.
        let place = rect.translate(vec2(-ui::BUTTON_PAD, 0.0));
        if ui::button_at(ui, place, Id::unique("back"), LABEL, Look::Quiet, true).clicked() {
            self.actions.push(Action::Back);
        }
        ui.add_space(6.0);
        ui::text(ui, title, ui::bold(26.0), p.text);
    }

    fn footer(&mut self, ui: &mut Ui) {
        let p = ui::palette(ui.ctx());
        let frame = Frame::new().fill(p.card).inner_margin(Margin::symmetric(28, 14));
        let panel =
            egui::Panel::bottom("footer").frame(frame).resizable(false).show_separator_line(false).show(ui, |ui| {
                match self.tab {
                    Tab::Apps => self.apps_footer(ui),
                    Tab::Setup => self.setup_footer(ui),
                    Tab::Checklist | Tab::Info => self.footer_content(ui),
                }
            });
        let rect = panel.response.rect;
        ui.painter().hline(rect.x_range(), rect.top(), Stroke::new(1.0, p.border));
    }

    fn footer_content(&mut self, ui: &mut Ui) {
        let p = ui::palette(ui.ctx());
        let painter = ui.painter().clone();
        let today = state::local_now().date_naive();
        let last = self.state.completed_on(today).map_or("Never".to_owned(), |day| ui::on(day, today));
        let last_label = painter.layout_no_wrap("Last full check".to_owned(), ui::regular(12.0), p.muted);
        let last_value = painter.layout_no_wrap(last, ui::bold(13.0), p.text);
        let width = ui.available_width();
        let right = last_label.size().x.max(last_value.size().x);
        // The switch, the gap after it, and the gap before the last check.
        let middle = (width - 52.0 - 16.0 - right).max(80.0);
        let title = painter.layout("Automatic reminder".to_owned(), ui::bold(13.0), p.text, middle);
        let schedule =
            painter.layout(schedule_text(&self.state.settings, self.autostart), ui::regular(12.0), p.muted, middle);
        let middle_height = title.size().y + 1.0 + schedule.size().y;
        let right_height = last_label.size().y + 1.0 + last_value.size().y;
        let height = middle_height.max(right_height).max(22.0);
        let (rect, texts) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        texts.widget_info(|| {
            let last = ui::spoken(last_label.text(), last_value.text());
            WidgetInfo::labeled(Role::Label, true, format!("{}. {last}", ui::spoken(title.text(), schedule.text())))
        });

        let switch = Rect::from_min_size(pos2(rect.left(), rect.center().y - 11.0), vec2(40.0, 22.0));
        let mut place = UiBuilder::new().max_rect(switch);
        if !system::is_release() {
            place = place.disabled();
        }
        let response = ui.scope_builder(place, |ui| ui::switch(ui, self.autostart, "Automatic reminder")).inner;
        let response = response.on_disabled_hover_text("Only the installed app can start with Windows.");
        if response.clicked() {
            self.actions.push(Action::SetAutostart(!self.autostart));
        }

        let mut y = rect.center().y - middle_height / 2.0;
        let title_height = title.size().y;
        painter.galley(pos2(rect.left() + 52.0, y), title, p.text);
        y += title_height + 1.0;
        painter.galley(pos2(rect.left() + 52.0, y), schedule, p.muted);

        let mut y = rect.center().y - right_height / 2.0;
        let label_height = last_label.size().y;
        painter.galley(pos2(rect.right() - last_label.size().x, y), last_label, p.muted);
        y += label_height + 1.0;
        painter.galley(pos2(rect.right() - last_value.size().x, y), last_value, p.text);
    }

    fn page_area(&mut self, ui: &mut Ui) {
        let p = ui::palette(ui.ctx());
        // The keys scroll the page, unless a text field, a dialog or a pop-up has them.
        let busy = !self.dialogs.is_empty() || self.typing || self.popup_open;
        let key = if busy { None } else { scroll_key(ui.ctx()) };
        let delta = key.map(|key| self.scrolled.delta(key));
        egui::CentralPanel::no_frame().frame(Frame::new().fill(p.bg)).show(ui, |ui| {
            let scroll = ScrollArea::vertical().id_salt(("scroll", self.page, self.tab)).auto_shrink(false);
            let output = scroll.show(ui, |ui| {
                if let Some(delta) = delta {
                    ui.scroll_with_delta(vec2(0.0, -delta));
                }
                // Room above for the focus ring of the first card, which the scrolled area would cut off.
                let frame = Frame::new().inner_margin(Margin { left: 28, right: 28, top: 4, bottom: 16 });
                // egui numbers controls by their place. With the page in it, the keyboard doesn't stay on the one that
                // has the same place on the next page.
                ui.push_id((self.page, self.tab), |ui| {
                    frame.show(ui, |ui| match (self.page, self.tab) {
                        (Page::Main, Tab::Checklist) => self.checklist(ui),
                        (Page::Main, Tab::Apps) => self.apps_tab(ui),
                        (Page::Main, Tab::Setup) => self.setup_tab(ui),
                        (Page::Main, Tab::Info) => self.info_tab(ui),
                        (Page::Settings, _) => self.settings_page(ui),
                        (Page::Usb, _) => self.usb_page(ui),
                        (Page::Devices, _) => self.devices_page(ui),
                        (Page::Changes, _) => self.changes_page(ui),
                        (Page::Tidy(area), _) => self.area_page(ui, area),
                    })
                });
            });
            self.scrolled = Scrolled::of(&output);
        });
    }

    fn dialog(&mut self, ctx: &egui::Context) {
        let Some(dialog) = self.dialogs.front() else { return self.keyboard.give_back(ctx) };
        let text = dialog_text(dialog, &self.state.settings);
        let id = dialog_id(dialog, self.dialogs_answered);
        let focus = std::mem::take(&mut self.dialog_focus_pending);
        if focus {
            self.keyboard.note(ctx);
        }
        let delta = scroll_key(ctx).map(|key| self.dialog_scrolled.delta(key));
        let ShownDialog { modal, picks, scrolled } = show_dialog(ctx, id, &text, focus, delta);
        self.dialog_scrolled = scrolled;
        if let Some(index) = picks
            && let Some(
                Dialog::ChooseDevice { picked, .. }
                | Dialog::ChooseDrive { picked, .. }
                | Dialog::ApplyAll { picked, .. },
            ) = self.dialogs.front_mut()
        {
            *picked = index;
        }
        let answer = match modal.inner {
            Some(index) => Some(index),
            None if modal.should_close() => None,
            None => return,
        };
        if let Some(dialog) = self.dialogs.pop_front() {
            self.dialogs_answered += 1;
            self.dialog_focus_pending = !self.dialogs.is_empty();
            self.answer(dialog, answer);
        }
    }

    fn undo_toast(&mut self, ctx: &egui::Context) {
        let Some(undo) = &self.undo else { return };
        let p = ui::palette(ctx);
        let text = format!("{}.", undo.text);
        // Dark in light mode and light in dark mode. In a contrast theme it has an edge instead, as the ring around the
        // button wouldn't be seen on the color of text.
        let (fill, color, edge) = match p.gray {
            Some(_) => (p.card, p.text, Stroke::new(1.0, p.border)),
            None => (p.text, p.bg, Stroke::NONE),
        };
        // Above the footer on the checklist, and near the bottom elsewhere.
        let offset = if self.page == Page::Main { -96.0 } else { -24.0 };
        // Placed by the size egui remembers under the id, so another text needs another id.
        egui::Area::new(Id::unique(("undo", &undo.text)))
            .anchor(Align2::CENTER_BOTTOM, vec2(0.0, offset))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                Frame::new()
                    .fill(fill)
                    .stroke(edge)
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::symmetric(16, 10))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            // A step's title can be longer than the window is wide.
                            let beside = ui::button_size(ui, "Undo", Look::Secondary).x + 12.0 + 32.0 + 2.0 * 16.0;
                            let room = ctx.content_rect().width() - beside - 2.0 * ui.spacing().item_spacing.x;
                            ui.label(ui.painter().layout(text, ui::regular(13.0), color, room.max(100.0)));
                            ui.add_space(12.0);
                            if ui::button(ui, "Undo", Look::Secondary).on_hover_text("Ctrl+Z").clicked() {
                                self.actions.push(Action::Undo);
                            }
                        });
                    });
            });
    }

    fn schedule_repaint(&self, ctx: &egui::Context) {
        let now = Instant::now();
        let mut next = self.next_tick;
        let mut consider = |at: Option<Instant>| {
            if let Some(at) = at {
                next = next.min(at);
            }
        };
        consider(self.front_until);
        consider(self.ask_at);
        consider(self.undo.as_ref().map(|undo| undo.until));
        consider(self.info.copied_until);
        consider(self.devices.copied.map(|(_, until)| until));
        if let Some(Dialog::KeepRate { until, .. }) = self.dialogs.front()
            && let Some(left) = until.checked_duration_since(now)
        {
            // The next second it counts down.
            consider(Some(now + Duration::from_nanos(left.subsec_nanos().into()) + Duration::from_millis(5)));
        }
        if self.page == Page::Devices {
            consider(self.devices_poll_at());
        }
        if self.setup_busy() || self.undoing_change() {
            // How far a move of the user's files is.
            consider(Some(now + Duration::from_millis(500)));
        }
        ctx.request_repaint_after(next.saturating_duration_since(now));
    }
}

impl App {
    /// Takes in what the work in the background has found or done since the last time.
    fn collect(&mut self) {
        if self.pending.collect() {
            self.save_skips();
            if self.state.remember_waiting(|id| self.pending.found(id)) {
                self.save();
            }
        }
        if let Some(found) = finished(&mut self.protection_look) {
            self.protection = found.unwrap_or(Some(Protection::UNKNOWN));
        }
        if let Some(missing) = finished(&mut self.store_look) {
            self.no_store = Some(missing.unwrap_or(false));
        }
        if let Some(Some(ended)) = finished(&mut self.support_look) {
            self.tell_of_support(ended);
        }
        self.tick_steps_with_nothing_waiting();
        self.collect_winget();
        self.drivers.collect();
        self.collect_apps();
        self.collect_setup();
        self.collect_info();
        self.collect_settings();
        self.collect_autostart();
        self.collect_usb();
        self.collect_devices();
        self.collect_changes();
        self.collect_tidy();
    }

    /// What is being changed right now and mustn't be cut off, as the title and the text of a message.
    fn still_changing(&self) -> Option<(&'static str, &'static str)> {
        if self.removing_apps() {
            Some(("Still removing apps", "Wait a moment until it is done, so the log can record what was removed."))
        } else if self.tidying_in(Area::Windows) {
            Some(("Still cleaning up Windows", "This can take several minutes. You can minimize the window meanwhile."))
        } else if self.tidying() {
            Some(("Still tidying up", "Wait a moment until it is done."))
        } else if folders::progress().is_some() {
            Some(("Still moving your files", "Wait until it is done. You can minimize the window meanwhile."))
        } else if self.undoing_change() {
            Some(("Still undoing a change", "Wait a moment until everything is back as it was."))
        } else if self.resetting_drive() {
            Some(("Still resetting the drive", "Wait until it is done, and don't unplug the drive until then."))
        } else if self.changing_setting() {
            Some(("Still changing a setting", "Wait a moment until it is done."))
        } else {
            None
        }
    }

    /// Has Windows ask before it restarts while the user's files are moved, and no longer than that.
    fn hold_up_restart(&mut self, frame: &eframe::Frame) {
        if folders::progress().is_none() {
            self.hold_up = None;
        } else if self.hold_up.is_none()
            && let Ok(window) = frame.window_handle()
            && let RawWindowHandle::Win32(window) = window.as_raw()
        {
            self.hold_up = Some(folders::HoldUp::new(window.hwnd.get() as _));
        }
    }

    /// Ends as if the window had been closed, after what is still being changed is done.
    fn finish(&mut self) {
        // Copying can take long, and nothing is lost by it.
        folders::stop();
        while self.still_changing().is_some() {
            std::thread::sleep(Duration::from_millis(100));
            self.collect();
        }
        self.on_exit();
    }

    fn logic(&mut self, ctx: &egui::Context) {
        // With every picture, not only when the window comes to the front: it can be in view beside Windows' Settings
        // while the theme is switched there. Takes a microsecond.
        if ui::follow_contrast(ctx, system::contrast_theme()) {
            apply_appearance(ctx, &self.state.settings.appearance);
        }
        self.collect();
        self.poll_consoles();
        self.tick();
        self.usb_poll();
        self.devices_poll();

        // Read first: egui's own lock is held while it hands out the input.
        let (pixels_per_point, zoom) = (ctx.pixels_per_point(), ctx.zoom_factor());
        let opened = self.opened_zoom;
        let place = ctx.input(|input| Place::of(input.viewport(), pixels_per_point, zoom, opened));
        self.place = place.or(self.place);

        let focused = ctx.input(|input| input.focused);
        if focused != self.focused {
            self.focused = focused;
            if focused {
                self.focus_gained();
            }
        }

        let busy = !self.dialogs.is_empty() || self.typing || self.popup_open;
        if !busy && self.page != Page::Main && ctx.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape)) {
            self.go_back();
        }
        if self.undo.is_some() && !busy && ctx.input_mut(|input| input.consume_key(Modifiers::COMMAND, Key::Z)) {
            self.undo();
        }

        if ctx.input(|input| input.viewport().close_requested())
            && let Some((title, body)) = self.still_changing()
        {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            // A restart asked for now waits for "Restart now" again, so closing the window later doesn't
            // start it again unasked.
            RESTART.store(false, Ordering::SeqCst);
            let shown = self
                .dialogs
                .iter()
                .any(|dialog| matches!(dialog, Dialog::Message { title: shown, .. } if shown == title));
            if !shown {
                self.message(title, body);
            }
        }

        let now = Instant::now();
        if self.front_until.is_some_and(|until| now >= until) {
            self.front_until = None;
            ctx.send_viewport_cmd(ViewportCommand::WindowLevel(WindowLevel::Normal));
        }
        if self.ask_at.is_some_and(|at| now >= at) {
            self.ask_at = None;
            self.push_dialog(Dialog::AskReminder);
        }
        if self.undo.as_ref().is_some_and(|undo| now >= undo.until) {
            self.undo = None;
        }
    }

    fn ui(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        self.keyboard.go_on(&ctx);
        self.header(ui);
        if self.page == Page::Main {
            self.footer(ui);
        }
        self.page_area(ui);
        let dialog = !self.dialogs.is_empty();
        self.dialog(&ctx);
        self.undo_toast(&ctx);
        self.keyboard.look(&ctx, (self.page, self.tab), dialog);
        for action in std::mem::take(&mut self.actions) {
            self.apply(action);
        }
        // Not `egui_wants_keyboard_input`, which any control with the keyboard answers with yes.
        self.typing = ctx.text_edit_focused();
        self.popup_open = ctx.any_popup_open();
        self.schedule_repaint(&ctx);
    }

    fn on_exit(&mut self) {
        // A change to starting with Windows isn't cut off halfway, with the daily task made but no sign-in entry
        // that would remove it again.
        while let Some(task) = self.autostart_change.take() {
            let result = task.receiver.recv().ok();
            self.autostart_changed(result);
        }
        self.end_trial();
        if let (Some(place), Some(file)) = (self.place, &self.place_file)
            && let Err(error) = place.save(file)
        {
            applog::warning("window", format!("Couldn't keep where the window was: {error}"));
        }
    }
}

// --- Words ----------------------------------------------------------------------------------------------

fn apply_appearance(ctx: &egui::Context, appearance: &str) {
    let (preference, title_bar) = match appearance {
        "Light" => (ThemePreference::Light, SystemTheme::Light),
        "Dark" => (ThemePreference::Dark, SystemTheme::Dark),
        _ => (ThemePreference::System, SystemTheme::SystemDefault),
    };
    ctx.set_theme(preference);
    // A contrast theme of Windows goes before the user's choice here.
    let title_bar = if ui::palette(ctx).gray.is_some() { SystemTheme::SystemDefault } else { title_bar };
    ctx.send_viewport_cmd(ViewportCommand::SetTheme(title_bar));
}

/// The line under the headline: how far the week has got, or when the next one begins.
fn summary_text(state: &State, now: &Now) -> String {
    let streak = state.streak(now);
    // One finished week isn't a run worth mentioning yet.
    let run = if streak >= 2 { format!("{streak} weeks running") } else { String::new() };
    if state.is_complete() {
        let nice = if run.is_empty() { "Nice work.".to_owned() } else { format!("Nice work \u{2014} {run}.") };
        let next = ui::when(state.next_reminder(now), state.settings.hour);
        return format!("{nice} Next check is {next}.");
    }
    let week = state.cycle_start.unwrap_or_else(|| state.current_cycle_start(now));
    let mut text =
        format!("{} of {} steps done \u{b7} week of {}", state.done_count(), state.steps.len(), ui::day(week));
    if !run.is_empty() {
        text.push_str(&format!(" \u{b7} {run}"));
    }
    text
}

/// When the reminder comes, under the switch in the footer.
fn schedule_text(settings: &state::Settings, on: bool) -> String {
    let weekday = state::WEEKDAYS[settings.weekday as usize % 7];
    let schedule = format!("{weekday}s at {:02}:00", settings.hour % 24);
    if on {
        format!("{schedule}, or at sign-in if missed")
    } else {
        format!("Off \u{b7} turn on to be reminded {schedule}")
    }
}

/// Whether a step's command upgrades every package winget can, as `winget upgrade --all` does, so that what
/// it leaves is what winget skips.
fn upgrades_everything(action: &str) -> bool {
    let words: Vec<String> = action.split_whitespace().map(str::to_lowercase).collect();
    let has = |names: &[&str]| words.iter().any(|word| names.contains(&word.as_str()));
    has(&["upgrade", "update"]) && has(&["--all", "--recurse", "-r"])
}

/// What the PC info tab says about Windows Update: whether anything is waiting, and whether a restart is.
pub fn windows_update_text(status: Status, restart: bool) -> String {
    let mut text = match status {
        Status::Checking => "Asking Windows Update\u{2026}".to_owned(),
        // The restart is said below, from `restart`.
        Status::NothingPending | Status::RestartPending => "Up to date".to_owned(),
        Status::Pending(count) => pending::describe(pending::WINDOWS_UPDATE, count, 0),
        Status::CheckFailed => "Couldn't ask Windows Update".to_owned(),
    };
    if restart {
        text.push_str("\nRestart to finish changes to Windows");
    }
    text
}

/// The id of a dialog: its own, whatever it says, as one that counts down says something else every second.
fn dialog_id(dialog: &Dialog, answered: u32) -> Id {
    Id::unique(("dialog", answered, std::mem::discriminant(dialog)))
}

struct ShownDialog {
    /// Holds the button pressed.
    modal: egui::ModalResponse<Option<usize>>,
    /// The choice clicked on.
    picks: Option<usize>,
    scrolled: Scrolled,
}

/// Draws a dialog, scrolled on by `delta`. egui remembers its size under `id` and places the next frame by it: under the
/// id of a bigger one, a dialog would first be drawn far too high.
fn show_dialog(ctx: &egui::Context, id: Id, text: &DialogText, focus: bool, delta: Option<f32>) -> ShownDialog {
    let p = ui::palette(ctx);
    let shadow = Shadow { offset: [0, 8], blur: 28, spread: 0, color: Color32::from_black_alpha(70) };
    let frame = ui::card(p).inner_margin(Margin::same(24)).shadow(shadow);
    let mut picks = None;
    let mut scrolled = Scrolled::default();
    // A screen reader says the name when the dialog opens. The height is what it may take while it is measured.
    let height = ctx.content_rect().height();
    let area = egui::Modal::default_area(id).accessible_name(&text.title).default_height(height);
    let modal = egui::Modal::new(id).area(area).frame(frame).show(ctx, |ui| {
        // The window is narrower than the dialog when it was enlarged with Ctrl and Plus.
        ui.set_width((ctx.content_rect().width() - 2.0 * (24.0 + 8.0)).clamp(100.0, 380.0));
        let (width, gap) = (ui.available_width(), ui.spacing().item_spacing);
        let widths: Vec<f32> = text.buttons.iter().map(|(label, look)| ui::button_size(ui, label, *look).x).collect();
        let lines = button_lines(&widths, gap.x, width);
        // As high as the window has room for, beside the title, the buttons and some of the page behind.
        let more_lines = lines.len().saturating_sub(1) as f32 * (ui::BUTTON_HEIGHT + gap.y);
        let room = (ctx.content_rect().height() - 240.0).max(200.0) - more_lines;
        ui::text(ui, &text.title, ui::bold(16.0), p.text);
        ui.add_space(8.0);
        let output = ScrollArea::vertical().max_height(room).auto_shrink([false, true]).show(ui, |ui| {
            if let Some(delta) = delta {
                ui.scroll_with_delta(vec2(0.0, -delta));
            }
            if !text.body.is_empty() {
                ui::text(ui, &text.body, ui::regular(13.0), p.text);
            }
            for (index, point) in text.points.iter().enumerate() {
                if index > 0 || !text.body.is_empty() {
                    ui.add_space(10.0);
                }
                let color = if point.warn { p.danger_text } else { p.muted };
                ui::text(ui, &point.label, ui::bold(12.0), color);
                ui.add_space(1.0);
                ui::text(ui, &point.text, ui::regular(13.0), p.text);
            }
            if !text.choices.is_empty() {
                ui.add_space(12.0);
            }
            for (index, (name, note, chosen)) in text.choices.iter().enumerate() {
                if ui::choice_row(ui, Id::unique(("choice", index)), *chosen, name, note).clicked() {
                    picks = Some(index);
                }
            }
        });
        scrolled = Scrolled::of(&output);
        ui.add_space(20.0);
        let mut answer = None;
        for line in lines {
            let taken = widths[line.clone()].iter().sum::<f32>() + gap.x * (line.len() - 1) as f32;
            // No higher than a button: a layout of its own would take all the room there is.
            let row = vec2(width, ui::BUTTON_HEIGHT);
            ui.allocate_ui_with_layout(row, egui::Layout::left_to_right(egui::Align::Center), |ui| {
                // At the right, as Windows places them, but drawn from the left: the Tab key goes by that order.
                ui.add_space((width - taken).max(0.0));
                for index in line {
                    let (label, look) = &text.buttons[index];
                    // With an id of its own, or it would lose the keyboard when it moves to another line.
                    let (_, place) = ui.allocate_space(vec2(widths[index], ui::BUTTON_HEIGHT));
                    let response = ui::button_at(ui, place, id.with(("button", index)), label, *look, true);
                    if focus && index == text.focus {
                        response.request_focus();
                    }
                    if response.clicked() {
                        answer = Some(index);
                    }
                }
            });
        }
        answer
    });
    ShownDialog { modal, picks, scrolled }
}

/// Which buttons go beside each other, so that none of the lines is longer than `room`.
fn button_lines(widths: &[f32], gap: f32, room: f32) -> Vec<std::ops::Range<usize>> {
    let mut lines: Vec<std::ops::Range<usize>> = Vec::new();
    let mut taken = 0.0;
    for (index, width) in widths.iter().enumerate() {
        match lines.last_mut() {
            Some(line) if taken + gap + width <= room => {
                line.end = index + 1;
                taken += gap + width;
            }
            _ => {
                lines.push(index..index + 1);
                taken = *width;
            }
        }
    }
    lines
}

/// Whether to go on once winget was set up or got, or what to tell the user instead.
fn after_setup(then: AfterWinget, end: WingetEnd) -> AfterSetup {
    use winget::{Got, Missing};
    let get = |missing, trouble, then| AfterSetup::Show(Dialog::GetWinget { missing, trouble, then });
    match end {
        WingetEnd::SetUp(Ok(())) | WingetEnd::Got(_, Got::Here) => AfterSetup::GoOn(then),
        WingetEnd::SetUp(Err((Missing::SwitchedOff, _))) | WingetEnd::Got(_, Got::SwitchedOff) => {
            AfterSetup::Show(Dialog::WingetSwitchedOff)
        }
        WingetEnd::SetUp(Err((missing, _))) => get(missing, None, then),
        WingetEnd::Got(missing, Got::Failed(trouble)) => get(missing, Some(trouble), then),
        WingetEnd::Got(_, Got::Cancelled) => AfterSetup::Nothing,
        WingetEnd::Got(_, Got::StillAtIt) => {
            let later = match then {
                AfterWinget::Step(_) => "open the step again later",
                AfterWinget::Install => "choose Install selected again later",
            };
            AfterSetup::Show(Dialog::Message {
                title: "Windows is still getting App Installer".to_owned(),
                body: format!(
                    "It hasn't got any further for 10 minutes, so Update Check no longer waits for it. Windows goes \
                     on by itself. Just {later}."
                ),
            })
        }
    }
}

/// What a button of the dialog about getting winget does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WayToWinget {
    Get,
    Open(&'static str),
    Close,
}

/// The buttons of the dialog about getting winget, from left to right. `trouble` is what went wrong, once that was tried.
fn ways_to_winget(
    missing: winget::Missing,
    trouble: Option<&winget::Trouble>,
) -> Vec<(&'static str, Look, WayToWinget)> {
    let mut ways = Vec::new();
    match trouble {
        None => ways.push(("Get App Installer", Look::Primary, WayToWinget::Get)),
        // It has to be turned on first.
        Some(winget::Trouble::UpdatesOff(_)) => return vec![("Close", Look::Primary, WayToWinget::Close)],
        Some(_) => ways.push(("Try again", Look::Primary, WayToWinget::Get)),
    }
    if let Some(winget::Trouble::Other(_)) = trouble {
        ways.extend(missing.ways_on().iter().map(|&target| {
            // Short, so all four fit beside each other.
            let label = if store::opened_by(target) { "Open Store" } else { "Microsoft's page" };
            (label, Look::Quiet, WayToWinget::Open(target))
        }));
    }
    ways.push(("Close", Look::Secondary, WayToWinget::Close));
    ways
}

/// What the dialog about getting winget says.
fn about_getting_winget(missing: winget::Missing, trouble: Option<&winget::Trouble>) -> String {
    match trouble {
        None => "This needs winget, Windows' own tool for installing and updating apps. It comes with App Installer \
                 from Microsoft.\n\nWindows can get that from Microsoft Store now, about 210 MB. The Store doesn't \
                 open, and you don't have to sign in. After that, Update Check goes on with what you were about to do."
            .to_owned(),
        Some(winget::Trouble::Offline) => {
            "Windows couldn't reach Microsoft Store, so check your internet connection and try again.".to_owned()
        }
        Some(winget::Trouble::UpdatesOff(off)) => format!(
            "winget comes with App Installer, which Windows gets through Windows Update. But {}.\n\nChoose Turn on at \
             Windows Update in the checklist, then try again.",
            update_services::said(off)
        ),
        Some(winget::Trouble::Other(reason)) => {
            let else_from = match missing {
                winget::Missing::NotSetUp => {
                    "You can also get App Installer in Microsoft Store yourself. If the Store is blocked, Microsoft's \
                     page about winget says how else to get it."
                }
                winget::Missing::OldStore => {
                    "You can also get App Installer in Microsoft Store yourself. The Store has to update itself first. \
                     Once it has, search it for App Installer and choose Get or Update. If it is blocked, Microsoft's \
                     page about winget says how else to get App Installer."
                }
                winget::Missing::NoStore | winget::Missing::SwitchedOff => {
                    "Microsoft's page about winget says how else to get it."
                }
            };
            format!("{reason}\n\n{else_from}")
        }
    }
}

fn dialog_text(dialog: &Dialog, settings: &state::Settings) -> DialogText {
    let ok = || vec![("OK".to_owned(), Look::Primary)];
    match dialog {
        Dialog::Message { title, body } => {
            DialogText { title: title.clone(), body: body.clone(), buttons: ok(), ..Default::default() }
        }
        Dialog::AskReminder => {
            let weekday = state::WEEKDAYS[settings.weekday as usize % 7];
            let when = format!("{weekday}s at {:02}:00", settings.hour % 24);
            DialogText {
                title: "Remind you to work through the checklist every week?".to_owned(),
                body: format!(
                    "Update Check will then start with Windows and open on {when}, or when you next sign in if \
                     the PC was off. Until the week's steps are done, it reminds you at most once a day. No \
                     administrator rights are needed.\n\nThe switch at the bottom of the window turns this on \
                     or off at any time."
                ),
                buttons: vec![("Turn on reminder".to_owned(), Look::Primary), ("Not now".to_owned(), Look::Secondary)],
                focus: 0,
                ..Default::default()
            }
        }
        Dialog::SupportEnded(ended) => DialogText {
            title: ended.title(),
            body: ended.text(),
            buttons: vec![("Open Windows Update".to_owned(), Look::Primary), ("Close".to_owned(), Look::Secondary)],
            ..Default::default()
        },
        Dialog::WingetSwitchedOff => DialogText {
            title: "winget may be switched off".to_owned(),
            body: "This needs winget, Windows' own tool for installing and updating apps. App Installer, which it \
                   comes with, is set up, but Windows still finds no winget.\n\nSearch Settings for App execution \
                   aliases, turn winget on there, then try again. If it isn't listed, Microsoft's page about winget \
                   says how to get it."
                .to_owned(),
            buttons: vec![
                ("Open Settings".to_owned(), Look::Primary),
                ("Open Microsoft's page".to_owned(), Look::Quiet),
                ("Close".to_owned(), Look::Secondary),
            ],
            ..Default::default()
        },
        Dialog::GetWinget { missing, trouble, .. } => {
            let ways = ways_to_winget(*missing, trouble.as_ref());
            DialogText {
                title: "winget isn't on this PC yet".to_owned(),
                body: about_getting_winget(*missing, trouble.as_ref()),
                buttons: ways.into_iter().map(|(label, look, _)| (label.to_owned(), look)).collect(),
                ..Default::default()
            }
        }
        Dialog::Tidy { area, items, on } => {
            let (title, button) = tidy_page::question(*area, items, *on);
            let lasting = !on && items.iter().any(|item| item.preview.lasting);
            DialogText {
                title,
                points: tidy::points(items, *on),
                buttons: vec![
                    (button, if lasting { Look::Danger } else { Look::Primary }),
                    ("Cancel".to_owned(), Look::Secondary),
                ],
                focus: usize::from(lasting),
                ..Default::default()
            }
        }
        Dialog::ChooseDevice { kind, devices, picked, .. } => {
            let (title, what) = match kind {
                sound::Kind::Speakers => {
                    ("Which headphones or speakers do you use?", "plays sound and calls through it")
                }
                sound::Kind::Microphones => ("Which microphone do you use?", "records with it, in calls too"),
            };
            let choice = |(index, device): (usize, &sound::Device)| {
                (device.name.clone(), setup_tab::use_text(device).to_owned(), index == *picked)
            };
            DialogText {
                title: title.to_owned(),
                body: format!("Windows {what}. Undo is under Settings\u{a0}>\u{a0}Changes."),
                buttons: vec![("Use this one".to_owned(), Look::Primary), ("Cancel".to_owned(), Look::Secondary)],
                choices: devices.iter().enumerate().map(choice).collect(),
                ..Default::default()
            }
        }
        Dialog::ChooseDrive { offer, picked } => {
            let choice = |(index, drive): (usize, &folders::Choice)| {
                let note = match drive {
                    drive if drive.used => "Used now".to_owned(),
                    drive if drive.used_before => "Used before".to_owned(),
                    drive => format!("{} free", system::size(drive.free)),
                };
                (drive.name(), note, index == *picked)
            };
            // Nothing on a new PC, or if the drive they are on isn't there.
            let size = if offer.size > 0 { format!(", {} in all", system::size(offer.size)) } else { String::new() };
            let body = format!(
                "All files in {} move there{size}. Windows then saves new files there too.\n\nThe desktop and \
                 Update Check's own folder stay where they are. A program that remembers the old folder, such as a \
                 browser or one that records videos, has to be shown the new one.\n\nUndo is under \
                 Settings\u{a0}>\u{a0}Changes and moves everything back.",
                folders::names(&offer.places)
            );
            let stays = offer.choices.get(*picked).is_some_and(|drive| drive.used);
            // Said whichever is picked, so that the choices below don't jump.
            let before: Vec<String> =
                offer.choices.iter().filter(|drive| drive.used_before).map(folders::Choice::name).collect();
            let before = (!before.is_empty()).then(|| {
                let (have, it) = if let [one] = before.as_slice() { ("has", one.as_str()) } else { ("have", "yours") };
                tidy::Point {
                    label: format!("{} {have} files in these folders already", apps::and_list(&before)),
                    text: format!(
                        "They are probably from before Windows was reinstalled. Pick {it} to have them in your folders \
                         again, together with the files you have now. None of them is replaced."
                    ),
                    warn: false,
                }
            });
            let warn = |label: String, text: String| tidy::Point { label, text, warn: true };
            let missing = offer.missing.as_ref().map(|drives| {
                warn(
                    format!("Windows can't reach {drives} right now"),
                    format!("What is there stays there. To move it too, cancel and connect {drives} first."),
                )
            });
            let shared = offer.shared.then(|| {
                warn(
                    "There are other accounts on this PC".to_owned(),
                    "They can open files on a drive other than the one with Windows.".to_owned(),
                )
            });
            DialogText {
                title: "Where should your files be saved?".to_owned(),
                body,
                points: before.into_iter().chain(missing).chain(shared).collect(),
                buttons: vec![
                    (if stays { "Keep them there" } else { "Move files" }.to_owned(), Look::Primary),
                    ("Cancel".to_owned(), Look::Secondary),
                ],
                focus: 1,
                choices: offer.choices.iter().enumerate().map(choice).collect(),
            }
        }
        Dialog::ApplyAll { tweaks, picked } => setup_tab::apply_question(tweaks, *picked),
        Dialog::KeepRate { displays, until } => {
            let rate = |display: &Display| {
                format!("{} now runs at {} Hz instead of {} Hz.", display.name, display.best, display.now)
            };
            let seconds = until.saturating_duration_since(Instant::now()).as_secs_f32().ceil();
            let time = if seconds == 1.0 { "1 second".to_owned() } else { format!("{seconds} seconds") };
            let displays: Vec<String> = displays.iter().map(rate).collect();
            DialogText {
                title: "Does the picture look right?".to_owned(),
                body: format!("{}\n\nWithout an answer it goes back in {time}.", displays.join("\n")),
                buttons: vec![("Keep it".to_owned(), Look::Primary), ("Go back".to_owned(), Look::Secondary)],
                focus: 1,
                ..Default::default()
            }
        }
        Dialog::RestoreDefaults => DialogText {
            title: "Replace your checklist with the default steps?".to_owned(),
            body: "Steps you added yourself are removed. Right afterwards, Undo brings them back.".to_owned(),
            buttons: vec![("Replace checklist".to_owned(), Look::Danger), ("Cancel".to_owned(), Look::Secondary)],
            focus: 1,
            ..Default::default()
        },
        Dialog::UndoChange(change) => DialogText {
            title: format!("Undo \u{201c}{}\u{201d}?", change.title),
            body: changes_page::undo_text(change),
            buttons: vec![("Undo".to_owned(), Look::Primary), ("Cancel".to_owned(), Look::Secondary)],
            focus: 0,
            ..Default::default()
        },
        Dialog::RemoveApps(apps, no_store) => {
            let count = apps.len();
            // Parts of Windows are turned off instead.
            let switches: Vec<apps::Switch> = apps.iter().filter_map(apps::App::switch).collect();
            let off: Vec<&str> = apps.iter().filter(|app| app.turns_off()).map(|app| app.name.as_str()).collect();
            let all_off = off.len() == count;
            let (title, button) = match apps.as_slice() {
                _ if all_off => (format!("Turn off {}?", apps::and_list(&off)), "Turn off".to_owned()),
                [app] => (format!("Remove {}?", app.name), "Remove".to_owned()),
                _ => (format!("Remove {count} apps?"), format!("Remove {count} apps")),
            };
            let names: Vec<String> = apps
                .iter()
                .map(|app| match app.turns_off() && !all_off {
                    true => format!("\u{2022} {} (turned off)", app.name),
                    false => format!("\u{2022} {}", app.name),
                })
                .collect();
            let (retired, others): (Vec<_>, Vec<_>) =
                apps.iter().filter(|app| app.is_package()).partition(|app| app.is_retired());
            let mut notes = Vec::new();
            let without_store = |what: &str| format!("This PC has no Microsoft Store, so you may not get {what} back.");
            let packages = retired.len() + others.len();
            if *no_store && packages > 0 {
                notes.push(without_store(match packages {
                    1 if count == 1 => "it",
                    1 => "the removed app",
                    all if all == count => "them",
                    _ => "the removed apps",
                }));
            } else if !others.is_empty() {
                let them = if others.len() == 1 { "it" } else { "them" };
                let which = if retired.is_empty() { "removed" } else { "other" };
                let again = match others.len() {
                    all if all == count => them.to_owned(),
                    1 => format!("the {which} app"),
                    _ => format!("the {which} apps"),
                };
                notes.push(format!(
                    "You can install {again} again from the Microsoft Store for as long as it offers {them}."
                ));
            }
            if !retired.is_empty() && !no_store {
                let names: Vec<&str> = retired.iter().map(|app| app.name.as_str()).collect();
                let (is, them) = if names.len() == 1 { ("is", "it") } else { ("are", "them") };
                notes.insert(
                    0,
                    format!(
                        "{} {is} retired, so you may not get {them} back: the Microsoft Store may no longer have {them}.",
                        apps::and_list(&names)
                    ),
                );
            }
            if apps.iter().any(apps::App::is_onedrive) {
                notes.push(
                    "OneDrive goes with its own uninstaller, which asks for administrator rights. The OneDrive Photos \
                     app that newer versions bring along goes too. Windows' own Photos app and the files in your \
                     OneDrive folder stay. You can install OneDrive again from Microsoft's website."
                        .to_owned(),
                );
            }
            if switches.contains(&apps::Switch::Ads) {
                notes.push("Windows ads are turned off for your account only.".to_owned());
            }
            if switches.contains(&apps::Switch::Startup) {
                notes.push(
                    "Startup apps stay installed and still open when you start them. The end of the Apps tab turns \
                     them on again."
                        .to_owned(),
                );
            }
            if switches.contains(&apps::Switch::Resume) {
                notes.push(
                    "Resume is turned off for your account, as its switch in Settings does. The end of the Apps tab \
                     turns it on again."
                        .to_owned(),
                );
            }
            // Services and features belong to the whole PC, and so does Copilot.
            let parts: Vec<_> = apps.iter().filter_map(apps::App::part).collect();
            let with_copilot = apps.iter().any(apps::App::is_copilot);
            let shared: Vec<&str> =
                parts.iter().map(|part| part.name()).chain(with_copilot.then_some(copilot::NAME)).collect();
            let mut pc_notes = Vec::new();
            if !shared.is_empty() {
                let is = if shared.len() == 1 { "is" } else { "are" };
                pc_notes.push(format!(
                    "{} {is} for every account on this PC, so Windows asks once for administrator rights.",
                    apps::and_list(&shared)
                ));
                let of_kind = |kind: Option<Kind>| -> Vec<&str> {
                    parts.iter().filter(|part| part.kind() == kind).map(|part| part.name()).collect()
                };
                let services = of_kind(None);
                if !services.is_empty() {
                    // Every account keeps a list of its own, and another one no longer sees the service at all.
                    pc_notes.push(format!(
                        "Undo under Settings > Changes in this account turns {} on again.",
                        apps::and_list(&services)
                    ));
                }
                for kind in [Kind::Feature, Kind::Capability] {
                    let features = of_kind(Some(kind));
                    if !features.is_empty() {
                        let them = if features.len() == 1 { "it" } else { "them" };
                        pc_notes.push(kind.way_back(&apps::and_list(&features), them));
                    }
                }
            }
            if with_copilot {
                pc_notes.push("Copilot goes with its own uninstaller, which closes it if it is open.".to_owned());
                pc_notes.push(match no_store {
                    true => without_store(copilot::NAME),
                    false => "You can install it again from the Microsoft Store.".to_owned(),
                });
            }
            // The rest of what needs an administrator: Windows installs these in new accounts too.
            let mut new_notes = Vec::new();
            let for_new: Vec<&str> = apps.iter().flat_map(|app| app.for_new()).map(String::as_str).collect();
            if !for_new.is_empty() {
                let which = match for_new.len() {
                    1..=5 => apps::and_list(&for_new),
                    count => format!("{count} apps"),
                };
                new_notes.push(format!(
                    "Windows no longer installs {which} in new accounts on this PC, and other accounts keep what they have."
                ));
                if shared.is_empty() {
                    new_notes.push("Windows asks once for administrator rights for that.".to_owned());
                }
                // The note on the Store above is only on this account's apps.
                if !apps.iter().any(apps::App::is_package) {
                    let them = if for_new.len() == 1 { "it" } else { "them" };
                    new_notes.push(match no_store {
                        true => without_store(them),
                        false => format!(
                            "Any account can still install {them} from the Microsoft Store for as long as it offers \
                             {them}."
                        ),
                    });
                }
            }
            DialogText {
                title,
                // What is only this account's, what is the whole PC's and what new accounts get, each on its own.
                body: [names.join("\n"), notes.join(" "), pc_notes.join(" "), new_notes.join(" ")]
                    .into_iter()
                    .filter(|paragraph| !paragraph.is_empty())
                    .collect::<Vec<_>>()
                    .join("\n\n"),
                buttons: vec![(button, Look::Danger), ("Cancel".to_owned(), Look::Secondary)],
                focus: 1,
                ..Default::default()
            }
        }
    }
}

/// A title and a line under it on the left, and a button on the right, centered on each other. On a narrow page the
/// button goes below them. Returns the button's response.
fn button_row(ui: &mut Ui, id: Id, title: &str, text: &str, button: &str, look: Look, enabled: bool) -> egui::Response {
    let mut responses = buttons_row(ui, id, title, text, &[(button, look)], enabled);
    responses.remove(0)
}

/// Like `button_row`, with several buttons side by side on the right, in the order given. Returns their
/// responses in that order.
fn buttons_row(
    ui: &mut Ui,
    id: Id,
    title: &str,
    text: &str,
    buttons: &[(&str, Look)],
    enabled: bool,
) -> Vec<egui::Response> {
    const GAP: f32 = 8.0;
    // The least a text needs beside the buttons to be read easily.
    const TEXT_WIDTH: f32 = 110.0;
    let p = ui::palette(ui.ctx());
    let width = ui.available_width();
    let sizes: Vec<_> = buttons.iter().map(|&(label, look)| ui::button_size(ui, label, look)).collect();
    let buttons_width = sizes.iter().map(|size| size.x).sum::<f32>() + GAP * sizes.len().saturating_sub(1) as f32;
    let line = sizes.iter().map(|size| size.y).fold(0.0, f32::max);
    let beside = width - buttons_width - 16.0 >= TEXT_WIDTH;
    // Where each button goes within the space for all of them. Below the text they may need several lines.
    let mut corners = Vec::with_capacity(sizes.len());
    let mut next = egui::Vec2::ZERO;
    for size in &sizes {
        if !beside && next.x > 0.0 && next.x + size.x > width {
            next = vec2(0.0, next.y + line + GAP);
        }
        corners.push(next);
        next.x += size.x + GAP;
    }
    let buttons_height = next.y + line;
    let text_width = if beside { width - buttons_width - 16.0 } else { width };
    let painter = ui.painter().clone();
    let title_text = painter.layout(title.to_owned(), ui::bold(14.0), p.text, text_width);
    let below = (!text.is_empty()).then(|| painter.layout(text.to_owned(), ui::regular(12.0), p.muted, text_width));
    let text_height = title_text.size().y + below.as_ref().map_or(0.0, |below| 2.0 + below.size().y);
    let height = if beside { text_height.max(buttons_height) } else { text_height + 10.0 + buttons_height };
    let (rect, texts) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    texts.widget_info(|| WidgetInfo::labeled(Role::Label, true, ui::spoken(title, text)));
    let mut y = if beside { rect.center().y - text_height / 2.0 } else { rect.top() };
    let title_height = title_text.size().y;
    painter.galley(pos2(rect.left(), y), title_text, p.text);
    y += title_height + 2.0;
    if let Some(below) = below {
        painter.galley(pos2(rect.left(), y), below, p.muted);
    }
    let first = if beside {
        pos2(rect.right() - buttons_width, rect.center().y - buttons_height / 2.0)
    } else {
        pos2(rect.left(), rect.bottom() - buttons_height)
    };
    let mut responses = Vec::with_capacity(buttons.len());
    for (index, ((&(label, look), size), corner)) in buttons.iter().zip(sizes).zip(corners).enumerate() {
        let place = Rect::from_min_size(first + corner + vec2(0.0, (line - size.y) / 2.0), size);
        // The first button keeps the row's own id, so a row with one button behaves as it always has.
        let button_id = if index == 0 { id } else { id.with(index) };
        // Several buttons, as for a list, say themselves what they do.
        let name = || if buttons.len() == 1 { ui::spoken(label, title) } else { label.to_owned() };
        let response = ui::named_button(ui, place, button_id, label, name, look, enabled);
        ui::keep_row_in_view(ui, rect, &response);
        responses.push(response);
    }
    responses
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{FixedOffset, NaiveDate, TimeZone};

    fn at(year: i32, month: u32, day: u32, hour: u32) -> Now {
        FixedOffset::east_opt(3600).unwrap().with_ymd_and_hms(year, month, day, hour, 0, 0).unwrap()
    }

    /// What a screen reader finds in what `draw` puts in the window, sorted.
    fn names(mut draw: impl FnMut(&mut Ui)) -> Vec<String> {
        let ctx = egui::Context::default();
        ui::install(&ctx);
        ctx.enable_accesskit();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| draw(ui));
        // Nothing is shown, and egui insists on hearing so.
        output.textures_delta.clear();
        let tree = output.platform_output.accesskit_update.take().unwrap();
        // A text is the value of its node, a button's the label.
        let name = |node: &egui::accesskit::Node| node.label().or(node.value()).map(str::to_owned);
        let mut names: Vec<String> = tree.nodes.iter().filter_map(|(_, node)| name(node)).collect();
        names.sort();
        names
    }

    #[test]
    fn a_screen_reader_hears_what_a_row_and_its_button_are_about() {
        let row = |ui: &mut Ui, title: &str, text: &str, buttons: &[(&str, Look)]| {
            buttons_row(ui, Id::unique("row"), title, text, buttons, true);
        };
        let one = names(|ui| row(ui, "Changes", "What was changed.", &[("Open", Look::Quiet)]));
        assert_eq!(one, ["Changes: What was changed.", "Open: Changes"]);
        let several = [("Remove selected", Look::Danger), ("Select all", Look::Quiet)];
        let list = names(|ui| row(ui, "2 apps", "", &several));
        assert_eq!(list, ["2 apps", "Remove selected", "Select all"]);
    }

    #[test]
    fn the_buttons_of_a_row_never_cover_its_text() {
        let ctx = egui::Context::default();
        ui::install(&ctx);
        let (title, text) = ("3 apps can still be removed", "1 recommended, 2 more here");
        let looks = [("Select all", Look::Secondary), ("Select recommended", Look::Secondary)];
        // The space the texts take, and where the buttons are.
        let row = |width: f32| {
            let window = Rect::from_min_size(pos2(0.0, 0.0), vec2(width, 400.0));
            let input = egui::RawInput { screen_rect: Some(window), ..Default::default() };
            let mut buttons = Vec::new();
            let mut output = ctx.run_ui(input, |ui| {
                let responses = buttons_row(ui, Id::unique("row"), title, text, &looks, true);
                buttons = responses.iter().map(|response| response.rect).collect();
            });
            output.textures_delta.clear();
            let mut texts = Rect::NOTHING;
            for shape in &output.shapes {
                if let egui::Shape::Text(shape) = &shape.shape
                    && [title, text].contains(&shape.galley.text())
                {
                    texts |= shape.visual_bounding_rect();
                }
            }
            (texts, buttons)
        };
        let (texts, wide) = row(500.0);
        assert!(texts.right() < wide[0].left() && texts.y_range().contains(wide[0].center().y), "{texts} {wide:?}");
        for width in [300.0, 170.0] {
            let (texts, narrow) = row(width);
            assert!(narrow.iter().all(|button| texts.bottom() < button.top() && button.right() <= width), "{narrow:?}");
            assert!(texts.right() <= width && !narrow[0].intersects(narrow[1]), "{texts} {narrow:?}");
        }
    }

    /// One frame of a dialog in a window of 760 by 700, and what it tells a screen reader.
    fn dialog_frame(
        ctx: &egui::Context,
        id: &str,
        text: &DialogText,
        at: f64,
        delta: Option<f32>,
    ) -> (ShownDialog, egui::accesskit::TreeUpdate) {
        let window = Rect::from_min_size(pos2(0.0, 0.0), vec2(760.0, 700.0));
        let input = egui::RawInput { screen_rect: Some(window), time: Some(at), ..Default::default() };
        let mut shown = None;
        let mut output = ctx.run_ui(input, |ui| {
            shown = Some(show_dialog(ui.ctx(), Id::unique(id), text, at == 0.0, delta));
        });
        output.textures_delta.clear();
        (shown.unwrap(), output.platform_output.accesskit_update.take().unwrap())
    }

    fn dialog_context() -> egui::Context {
        let ctx = egui::Context::default();
        ui::install(&ctx);
        ctx.enable_accesskit();
        ctx
    }

    fn message(title: &str, lines: usize) -> DialogText {
        let body = vec!["One line."; lines].join("\n");
        dialog_text(&Dialog::Message { title: title.to_owned(), body }, &checklist().settings)
    }

    #[test]
    fn a_dialog_is_no_wider_than_the_window() {
        let text = dialog_text(&Dialog::AskReminder, &checklist().settings);
        for (window, dialog) in [(760.0, 430.0), (460.0, 430.0), (400.0, 386.0), (320.0, 306.0)] {
            let ctx = dialog_context();
            let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(window, 700.0));
            let mut width = 0.0;
            for at in [0.0, 0.1] {
                let input = egui::RawInput { screen_rect: Some(screen), time: Some(at), ..Default::default() };
                let mut output = ctx.run_ui(input, |ui| {
                    let shown = show_dialog(ui.ctx(), Id::unique("narrow"), &text, false, None);
                    width = shown.modal.response.rect.width();
                });
                output.textures_delta.clear();
            }
            assert_eq!(width, dialog, "in a window of {window}");
        }
    }

    #[test]
    fn buttons_go_beside_each_other_as_long_as_there_is_room() {
        let lines = |widths: &[f32], room| -> Vec<Vec<usize>> {
            button_lines(widths, 8.0, room).into_iter().map(Iterator::collect).collect()
        };
        assert!(lines(&[], 100.0).is_empty());
        assert_eq!(lines(&[50.0, 50.0, 50.0], 166.0), [vec![0, 1, 2]]);
        assert_eq!(lines(&[50.0, 50.0, 50.0], 165.0), [vec![0, 1], vec![2]]);
        // One that is too wide has a line to itself.
        assert_eq!(lines(&[200.0, 40.0, 40.0], 100.0), [vec![0], vec![1, 2]]);
    }

    #[test]
    fn tab_goes_through_the_buttons_of_a_dialog_as_they_are_read_and_all_are_in_the_window() {
        let labels = ["Try again", "Open Store", "Microsoft's page", "Close"];
        let buttons = labels.map(|label| (label.to_owned(), Look::Quiet)).to_vec();
        let text = DialogText { buttons, ..message("winget isn't on this PC yet", 3) };
        for window in [760.0, 460.0, 400.0, 320.0, 240.0] {
            let ctx = dialog_context();
            let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(window, 700.0));
            // One frame: where the button with the keyboard is, and the dialog.
            let frame = |at: f64, key: Option<Key>| {
                let modifiers = Modifiers::NONE;
                let press = |key| egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers };
                let events = key.map(press).into_iter().collect();
                let input = egui::RawInput { screen_rect: Some(screen), time: Some(at), events, ..Default::default() };
                let mut dialog = Rect::NOTHING;
                let mut output = ctx.run_ui(input, |ui| {
                    dialog = show_dialog(ui.ctx(), Id::unique("tab"), &text, at == 0.0, None).modal.response.rect;
                });
                output.textures_delta.clear();
                let focused = ctx.memory(|memory| memory.focused()).and_then(|id| ctx.read_response(id));
                (focused.map_or(Rect::NOTHING, |button| button.rect), dialog)
            };
            // The first frame only measures, and where a button is comes from the frame before.
            frame(0.0, None);
            frame(0.1, None);
            let (first, dialog) = frame(0.2, None);
            let mut places = vec![first];
            places.extend([0.3, 0.4, 0.5].map(|at| frame(at, Some(Key::Tab)).0));
            assert!(dialog.left() >= 0.0 && dialog.right() <= window, "{window}: {dialog}");
            assert!(places.iter().all(|place| dialog.shrink(24.0).contains_rect(*place)), "{window}: {places:?}");
            for pair in places.windows(2) {
                let beside = pair[0].top() == pair[1].top() && pair[0].right() < pair[1].left();
                assert!(beside || pair[0].bottom() < pair[1].top(), "{window}: {pair:?}");
            }
            // They end at the right, and in the smallest window the app has they are all beside each other.
            assert!((dialog.right() - 25.0 - places[3].right()).abs() < 0.5, "{window}: {dialog} {places:?}");
            assert_eq!(places[0].top() == places[3].top(), window >= 460.0, "{window}: {places:?}");
        }
    }

    #[test]
    fn the_keyboard_is_back_where_it_was_once_the_dialogs_are_closed() {
        let ctx = dialog_context();
        let text = message("That didn't work", 1);
        let mut before = Keyboard::default();
        // One frame of a window with two buttons, and the dialog over it. Returns which button the keyboard is on.
        let mut frame = |dialog: Option<(&str, bool)>, key: Option<Key>| {
            let modifiers = Modifiers::NONE;
            let press = |key| egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers };
            let window = Rect::from_min_size(pos2(0.0, 0.0), vec2(760.0, 700.0));
            let events = key.map(press).into_iter().collect();
            let input = egui::RawInput { screen_rect: Some(window), events, ..Default::default() };
            let mut buttons = Vec::new();
            let mut output = ctx.run_ui(input, |ui| {
                buttons = ["Open", "Clean up"].map(|label| ui::button(ui, label, Look::Quiet).id).to_vec();
                let Some((name, opens)) = dialog else { return before.give_back(ui.ctx()) };
                if opens {
                    before.note(ui.ctx());
                }
                show_dialog(ui.ctx(), Id::unique(name), &text, opens, None);
            });
            output.textures_delta.clear();
            let focused = ctx.memory(|memory| memory.focused());
            buttons.iter().position(|button| Some(*button) == focused)
        };
        // Opened with the mouse, so there is nothing to give back.
        assert_eq!(frame(None, None), None);
        assert_eq!(frame(Some(("one", true)), None), None);
        assert_eq!(frame(Some(("one", false)), Some(Key::Enter)), None);
        assert_eq!([frame(None, None), frame(None, None)], [None, None]);
        // With the keyboard, and a second dialog follows on the first.
        assert_eq!(frame(None, Some(Key::Tab)), Some(0));
        assert_eq!(frame(None, Some(Key::Tab)), Some(1));
        assert_eq!(frame(Some(("two", true)), Some(Key::Enter)), None);
        assert_eq!(frame(Some(("two", false)), Some(Key::Enter)), None);
        assert_eq!(frame(Some(("three", true)), None), None);
        assert_eq!(frame(Some(("three", false)), Some(Key::Escape)), None);
        assert_eq!([frame(None, None), frame(None, None), frame(None, None)], [Some(1); 3]);
    }

    #[test]
    fn tab_goes_on_where_a_button_went_away() {
        let ctx = dialog_context();
        let text = message("Clean up?", 1);
        let ids = ["Open", "Clean up", "Settings"].map(Id::unique);
        let mut keyboard = Keyboard::default();
        const PAGE: (Page, Tab) = (Page::Changes, Tab::Checklist);
        // One frame of a window with three buttons, the second only until it is `gone`, and maybe a dialog over them.
        // Returns which button the keyboard is on.
        let mut frame = |gone: bool, dialog: Option<bool>, event: Option<egui::Event>| {
            let window = Rect::from_min_size(pos2(0.0, 0.0), vec2(760.0, 700.0));
            let events = event.into_iter().collect();
            let input = egui::RawInput { screen_rect: Some(window), events, ..Default::default() };
            let mut output = ctx.run_ui(input, |ui| {
                keyboard.go_on(ui.ctx());
                for (index, id) in ids.into_iter().enumerate().filter(|(index, _)| *index != 1 || !gone) {
                    let corner = pos2(20.0, 20.0 + 40.0 * index as f32);
                    let place = Rect::from_min_size(corner, vec2(100.0, ui::BUTTON_HEIGHT));
                    ui::button_at(ui, place, id, "Button", Look::Quiet, true);
                }
                if let Some(opens) = dialog {
                    if opens {
                        keyboard.note(ui.ctx());
                    }
                    show_dialog(ui.ctx(), Id::unique("dialog"), &text, opens, None);
                } else {
                    keyboard.give_back(ui.ctx());
                }
                keyboard.look(ui.ctx(), PAGE, dialog.is_some());
            });
            output.textures_delta.clear();
            let focused = ctx.memory(|memory| memory.focused());
            ids.iter().position(|id| Some(*id) == focused)
        };
        let press =
            |key, modifiers| egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers };
        let (tab, back) = (press(Key::Tab, Modifiers::NONE), press(Key::Tab, Modifiers::SHIFT));
        // Without a dialog, with one that asks before, and with one that says it didn't work while the list behind it is
        // read again.
        for (asks, meanwhile) in [(false, false), (true, false), (true, true)] {
            for (key, next) in [(&tab, 2), (&back, 0)] {
                ctx.memory_mut(|memory| memory.request_focus(ids[1]));
                assert_eq!([frame(false, None, None), frame(false, None, None)], [Some(1); 2]);
                if asks {
                    frame(false, Some(true), None);
                    frame(meanwhile, Some(false), None);
                    frame(meanwhile, Some(false), Some(press(Key::Enter, Modifiers::NONE)));
                }
                for _ in 0..3 {
                    frame(true, None, None);
                }
                frame(true, None, Some(key.clone()));
                // With Shift it takes a frame longer.
                assert_eq!(frame(true, None, None), Some(next), "{asks} {meanwhile} {key:?}");
            }
        }
        // After a click elsewhere it starts over.
        ctx.memory_mut(|memory| memory.request_focus(ids[1]));
        frame(false, None, None);
        frame(false, None, None);
        frame(true, None, None);
        let (pos, button) = (pos2(400.0, 400.0), egui::PointerButton::Primary);
        let click = egui::Event::PointerButton { pos, button, pressed: true, modifiers: Modifiers::NONE };
        frame(true, None, Some(click));
        frame(true, None, Some(tab.clone()));
        assert_eq!(frame(true, None, None), Some(0));
    }

    #[test]
    fn tab_starts_at_the_top_of_another_page() {
        let ctx = dialog_context();
        let open = Id::unique("open");
        let mut keyboard = Keyboard::default();
        // One frame of a page with three buttons that egui numbers, on the first with one more that has a name. Returns
        // which of the three the keyboard is on.
        let mut frame = |page: (Page, Tab), key: Option<Key>| {
            let window = Rect::from_min_size(pos2(0.0, 0.0), vec2(760.0, 700.0));
            let press = |key| egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            };
            let events = key.map(press).into_iter().collect();
            let input = egui::RawInput { screen_rect: Some(window), events, ..Default::default() };
            let mut focused = None;
            let mut output = ctx.run_ui(input, |ui| {
                keyboard.go_on(ui.ctx());
                focused = (0..3).find(|_| ui::button(ui, "Button", Look::Quiet).has_focus());
                if page.1 == Tab::Checklist {
                    let place = Rect::from_min_size(pos2(20.0, 400.0), vec2(100.0, ui::BUTTON_HEIGHT));
                    ui::button_at(ui, place, open, "Open", Look::Quiet, true);
                }
                keyboard.look(ui.ctx(), page, false);
            });
            output.textures_delta.clear();
            focused
        };
        let (checklist, apps) = ((Page::Main, Tab::Checklist), (Page::Main, Tab::Apps));
        frame(checklist, None);
        ctx.memory_mut(|memory| memory.request_focus(open));
        assert_eq!([frame(checklist, None), frame(checklist, None)], [None; 2]);
        assert_eq!([frame(apps, None), frame(apps, None)], [None; 2]);
        frame(apps, Some(Key::Tab));
        assert_eq!(frame(apps, None), Some(0));
    }

    #[test]
    fn a_dialog_is_as_big_as_what_it_says_whatever_came_before() {
        // The first frame only measures and isn't shown.
        let shown = |ctx: &egui::Context, id: &str, text: &DialogText| {
            dialog_frame(ctx, id, text, 0.0, None);
            [0.1, 0.2].map(|at| dialog_frame(ctx, id, text, at, None).0.modal.response.rect)
        };
        let small = message("That didn't work", 1);
        let alone = shown(&dialog_context(), "one", &small);
        assert!(alone[0].height() < 160.0, "{alone:?}");
        assert_eq!(alone[0], alone[1]);
        assert_eq!(alone[0].center(), pos2(380.0, 350.0));

        let ctx = dialog_context();
        let long = shown(&ctx, "one", &message("Remove 30 apps?", 60));
        assert!(long[0].height() > 500.0, "{long:?}");
        assert_eq!(long[0], long[1]);
        assert_eq!(shown(&ctx, "two", &small), alone);

        let dialog = |until| Dialog::KeepRate { displays: Vec::new(), until };
        let (now, later) = (dialog(Instant::now()), dialog(Instant::now() + Duration::from_secs(9)));
        assert_eq!(dialog_id(&now, 3), dialog_id(&later, 3));
        assert_ne!(dialog_id(&now, 3), dialog_id(&now, 4));
    }

    #[test]
    fn keys_scroll_a_long_dialog_and_a_screen_reader_hears_its_title() {
        let ctx = dialog_context();
        let text = message("Remove 30 apps?", 60);
        dialog_frame(&ctx, "one", &text, 0.0, None);
        let (shown, tree) = dialog_frame(&ctx, "one", &text, 0.1, None);
        let node = |wanted: &dyn Fn(&egui::accesskit::Node) -> bool| tree.nodes.iter().find(|(_, node)| wanted(node));
        let window = node(&|node| node.role() == egui::accesskit::Role::Dialog).unwrap();
        assert_eq!(window.1.label(), Some("Remove 30 apps?"));
        assert_eq!(node(&|node| node.label() == Some("OK")).unwrap().0, tree.focus);

        assert_eq!(shown.scrolled.offset, 0.0);
        assert!(shown.scrolled.max > 300.0, "{:?}", shown.scrolled);
        dialog_frame(&ctx, "one", &text, 0.2, Some(shown.scrolled.delta(Key::End)));
        let last = [0.3, 0.6, 0.9, 1.2, 1.5].map(|at| dialog_frame(&ctx, "one", &text, at, None).0.scrolled);
        assert_eq!(last[4].offset, shown.scrolled.max);
    }

    fn checklist() -> State {
        let mut state = State::with_steps(
            vec![Step::new("One", "", ""), Step::new("Two", "", "")],
            state::Settings { weekday: 0, hour: 9, appearance: "System".into(), autostart: None, setup_tab: false },
        );
        state.roll_over(&at(2026, 11, 4, 12));
        state
    }

    #[test]
    fn a_console_is_watched_until_its_command_ends() {
        use std::os::windows::process::CommandExt;
        let ping = system::system32("ping.exe");
        let process = std::process::Command::new(system::system32("cmd.exe"))
            .raw_arg(format!(r#"/c "{}" -n 6 127.0.0.1 >nul"#, ping.display()))
            .creation_flags(system::CREATE_NO_WINDOW)
            .spawn()
            .unwrap();
        let console = Console::start(&egui::Context::default(), "step", process);
        let mut seen = Vec::new();
        let started = Instant::now();
        let closed = Seen { open: false, running: false, failed: false };
        // Far longer than ping.exe runs, as starting a program can take many seconds on a busy machine.
        while seen.last() != Some(&closed) && started.elapsed() < Duration::from_secs(60) {
            if let Some(Some(state)) = console.watch.changed() {
                seen.push(state);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        // Open and running ping.exe, then closed. On a busy machine the first look can come before cmd.exe
        // has started ping.exe, so ping.exe runs for about 5 seconds and is seen at a later look.
        assert!(seen.contains(&Seen { open: true, running: true, failed: false }), "{seen:?}");
        assert_eq!(seen.last(), Some(&closed), "{seen:?}");
    }

    #[test]
    fn winget_has_come_only_when_it_was_missing_before() {
        let read = |winget_missing| Registry {
            defender_updated: None,
            defender_starts: None,
            updates_off: Vec::new(),
            restart: false,
            self_update_allowed: true,
            winget_missing,
        };
        // Whether winget was missing, whether it is now, and whether that makes a new look worth it.
        for (before, now, came) in
            [(true, false, true), (true, true, false), (false, false, false), (false, true, false)]
        {
            assert_eq!(read(now).winget_came_since(&read(before)), came, "{before} {now}");
        }
    }

    #[test]
    fn only_a_command_that_upgrades_everything_tells_what_winget_skips() {
        assert!(upgrades_everything("winget upgrade --all"));
        assert!(upgrades_everything("winget update -r --silent"));
        assert!(upgrades_everything("WINGET UPGRADE --ALL --include-unknown"));
        assert!(!upgrades_everything("winget upgrade"));
        assert!(!upgrades_everything("winget upgrade --id Mozilla.Firefox"));
        assert!(!upgrades_everything("winget list --all"));
    }

    #[test]
    fn the_summary_counts_the_week_s_steps() {
        let mut state = checklist();
        let now = at(2026, 11, 4, 12);
        assert_eq!(summary_text(&state, &now), "0 of 2 steps done \u{b7} week of Nov 2");
        let id = state.steps[0].id.clone();
        state.set_done(&id, true, &now);
        assert_eq!(summary_text(&state, &now), "1 of 2 steps done \u{b7} week of Nov 2");
    }

    #[test]
    fn a_finished_week_says_when_the_next_begins() {
        let mut state = checklist();
        let now = at(2026, 11, 4, 12);
        for id in state.steps.iter().map(|step| step.id.clone()).collect::<Vec<_>>() {
            state.set_done(&id, true, &now);
        }
        assert_eq!(summary_text(&state, &now), "Nice work. Next check is Mon, Nov 9 at 09:00.");
        state.completed_weeks.insert(0, NaiveDate::from_ymd_opt(2026, 10, 26).unwrap());
        assert_eq!(
            summary_text(&state, &now),
            "Nice work \u{2014} 2 weeks running. Next check is Mon, Nov 9 at 09:00."
        );
    }

    #[test]
    fn the_footer_says_when_the_reminder_comes() {
        let settings = state::Settings {
            weekday: 2,
            hour: 7,
            appearance: "System".into(),
            autostart: Some(true),
            setup_tab: false,
        };
        assert_eq!(schedule_text(&settings, true), "Wednesdays at 07:00, or at sign-in if missed");
        assert_eq!(schedule_text(&settings, false), "Off \u{b7} turn on to be reminded Wednesdays at 07:00");
    }

    #[test]
    fn windows_update_says_what_is_waiting_and_whether_to_restart() {
        assert_eq!(windows_update_text(Status::NothingPending, false), "Up to date");
        assert_eq!(
            windows_update_text(Status::RestartPending, true),
            "Up to date\nRestart to finish changes to Windows"
        );
        assert_eq!(windows_update_text(Status::Pending(1), false), "1 update waiting");
        assert_eq!(
            windows_update_text(Status::Pending(3), true),
            "3 updates waiting\nRestart to finish changes to Windows"
        );
        assert_eq!(windows_update_text(Status::CheckFailed, false), "Couldn't ask Windows Update");
    }

    #[test]
    fn the_keys_scroll_by_pages_and_stop_at_the_ends() {
        let scrolled = Scrolled { offset: 100.0, max: 1000.0, page: 548.0 };
        assert_eq!(scrolled.delta(Key::PageDown), 500.0);
        assert_eq!(scrolled.delta(Key::PageUp), -100.0);
        assert_eq!(scrolled.delta(Key::Home), -100.0);
        assert_eq!(scrolled.delta(Key::End), 900.0);
        assert_eq!(Scrolled { offset: 900.0, ..scrolled }.delta(Key::PageDown), 100.0);
        assert_eq!(Scrolled::default().delta(Key::PageDown), 0.0);
    }

    #[test]
    fn a_watch_tells_each_change_once_and_stops_with_the_page() {
        use std::sync::atomic::AtomicU32;
        let value = Arc::new(AtomicU32::new(1));
        let reads = Arc::new(AtomicU32::new(0));
        let (shared, counted) = (Arc::clone(&value), Arc::clone(&reads));
        let every = Duration::from_millis(5);
        let watch = Watch::start(&egui::Context::default(), "test-watch", every, move || {
            counted.fetch_add(1, Ordering::SeqCst);
            shared.load(Ordering::SeqCst)
        });
        std::thread::sleep(every * 10);
        assert_eq!(watch.changed(), None, "nothing changed yet");

        value.store(2, Ordering::SeqCst);
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut seen = None;
        while seen.is_none() && Instant::now() < deadline {
            std::thread::sleep(every);
            seen = watch.changed();
        }
        assert_eq!(seen, Some(2));
        assert_eq!(watch.changed(), None, "told only once");

        drop(watch);
        std::thread::sleep(every * 20);
        let after = reads.load(Ordering::SeqCst);
        std::thread::sleep(every * 20);
        assert_eq!(reads.load(Ordering::SeqCst), after, "the thread ended with the watch");
    }

    #[test]
    fn removing_apps_starts_on_cancel() {
        let settings = state::Settings::default();
        let text = dialog_text(&Dialog::RestoreDefaults, &settings);
        assert_eq!(text.buttons[text.focus].0, "Cancel");
        let text = dialog_text(&Dialog::RemoveApps(Vec::new(), false), &settings);
        assert_eq!(text.buttons[text.focus].0, "Cancel");
    }

    #[test]
    fn a_missing_winget_has_a_way_on_whatever_is_in_the_way() {
        use winget::Missing::{NoStore, NotSetUp, OldStore, SwitchedOff};
        use winget::Trouble::{Offline, Other, UpdatesOff};
        let get = |missing, trouble| Dialog::GetWinget { missing, trouble, then: AfterWinget::Install };
        let other = || Some(Other("Windows couldn't get App Installer. Access is denied. (error 0x80070005)".into()));
        let page = "Microsoft's page";
        for (dialog, expected, says) in [
            (get(NoStore, None), vec!["Get App Installer", "Close"], "about 210 MB"),
            (get(NotSetUp, None), vec!["Get App Installer", "Close"], "about 210 MB"),
            (get(NotSetUp, Some(Offline)), vec!["Try again", "Close"], "internet connection"),
            (get(NoStore, Some(Offline)), vec!["Try again", "Close"], "internet connection"),
            (get(NotSetUp, Some(UpdatesOff(vec!["wuauserv"]))), vec!["Close"], "Windows Update is turned off"),
            (get(NotSetUp, Some(UpdatesOff(vec!["BITS"]))), vec!["Close"], "part of Windows Update is turned off"),
            (get(NoStore, other()), vec!["Try again", page, "Close"], "0x80070005"),
            (get(NotSetUp, other()), vec!["Try again", "Open Store", page, "Close"], "0x80070005"),
            (get(OldStore, other()), vec!["Try again", "Open Store", page, "Close"], "update itself first"),
            (Dialog::WingetSwitchedOff, vec!["Open Settings", "Open Microsoft's page", "Close"], "aliases"),
        ] {
            let text = dialog_text(&dialog, &state::Settings::default());
            let labels: Vec<&str> = text.buttons.iter().map(|(label, _)| label.as_str()).collect();
            assert_eq!(labels, expected);
            assert!(text.body.contains(says), "{}", text.body);
            // Only the first stands out.
            let bold = text.buttons.iter().filter(|(_, look)| *look == Look::Primary).count();
            assert!(bold == 1 && text.buttons[0].1 == Look::Primary, "{labels:?}");

            // They fit beside each other.
            let ctx = dialog_context();
            let mut widths = 0.0;
            ctx.run_ui(egui::RawInput::default(), |ui| {
                let sizes = text.buttons.iter().map(|(label, look)| ui::button_size(ui, label, *look).x);
                widths = sizes.sum::<f32>() + ui.spacing().item_spacing.x * (labels.len() - 1) as f32;
            })
            .textures_delta
            .clear();
            assert!(widths > 50.0 && widths <= 380.0, "{labels:?} {widths}");
        }
        // The buttons of the last one open what they say. Those of the others do as `ways_to_winget` has it.
        assert_eq!(SwitchedOff.ways_on().len(), 2);
        let opened = |missing| -> Vec<WayToWinget> {
            ways_to_winget(missing, other().as_ref()).into_iter().map(|(.., way)| way).collect()
        };
        let ways = |missing: winget::Missing| missing.ways_on().iter().map(|&target| WayToWinget::Open(target));
        for missing in [NoStore, OldStore, NotSetUp] {
            let all: Vec<WayToWinget> =
                [WayToWinget::Get].into_iter().chain(ways(missing)).chain([WayToWinget::Close]).collect();
            assert_eq!(opened(missing), all);
        }
    }

    #[test]
    fn what_needs_winget_goes_on_once_it_is_there() {
        use winget::{Got, Missing, Trouble};
        let failed = |missing| WingetEnd::SetUp(Err((missing, "not found".to_owned())));
        let got = |got| WingetEnd::Got(Missing::NotSetUp, got);
        let step = || AfterWinget::Step(pending::WINGET.to_owned());
        for end in [|| WingetEnd::SetUp(Ok(())), || WingetEnd::Got(Missing::NoStore, Got::Here)] {
            assert!(
                matches!(after_setup(step(), end()), AfterSetup::GoOn(AfterWinget::Step(id)) if id == pending::WINGET)
            );
            assert!(matches!(after_setup(AfterWinget::Install, end()), AfterSetup::GoOn(AfterWinget::Install)));
        }

        // The dialog keeps what to go on with, whether it offers to get winget or to try again.
        for (end, expected, tried) in [
            (failed(Missing::NotSetUp), Missing::NotSetUp, false),
            (failed(Missing::NoStore), Missing::NoStore, false),
            (got(Got::Failed(Trouble::Offline)), Missing::NotSetUp, true),
        ] {
            let AfterSetup::Show(Dialog::GetWinget { missing, trouble, then }) = after_setup(step(), end) else {
                panic!("no offer");
            };
            assert_eq!((missing, trouble.is_some()), (expected, tried));
            assert!(matches!(then, AfterWinget::Step(id) if id == pending::WINGET));
        }
        for end in [failed(Missing::SwitchedOff), got(Got::SwitchedOff)] {
            assert!(matches!(after_setup(step(), end), AfterSetup::Show(Dialog::WingetSwitchedOff)));
        }
        assert!(matches!(after_setup(step(), got(Got::Cancelled)), AfterSetup::Nothing));

        // Where to go on later is where it was started.
        for (then, says) in [(step(), "open the step again"), (AfterWinget::Install, "Install selected")] {
            let AfterSetup::Show(Dialog::Message { body, .. }) = after_setup(then, got(Got::StillAtIt)) else {
                panic!("no message");
            };
            assert!(body.contains(says), "{body}");
        }
    }

    #[test]
    fn a_device_is_only_used_once_confirmed() {
        let device = |name: &str, used| sound::Device {
            id: format!("{{{name}}}"),
            name: name.to_owned(),
            for_sound: used,
            for_calls: false,
        };
        let devices = vec![device("Monitor", false), device("Headset", true)];
        let asked = |picked| Dialog::ChooseDevice {
            kind: sound::Kind::Speakers,
            devices: devices.clone(),
            key: "main-speakers",
            picked,
        };
        let text = dialog_text(&asked(0), &state::Settings::default());
        assert_eq!(text.buttons[0].0, "Use this one");
        // What is used now stays marked as that, whichever is picked.
        let choice = |name: &str, note: &str, picked| (name.to_owned(), note.to_owned(), picked);
        assert_eq!(text.choices, [choice("Monitor", "", true), choice("Headset", "Used for sound", false)]);
    }

    #[test]
    fn files_only_move_to_another_drive() {
        let place = |folder| folders::Place { folder, path: r"C:\Users\Test\Music".into() };
        let drive = |letter, label: &str, free, used| folders::Choice {
            letter,
            label: label.to_owned(),
            free,
            used,
            home: format!(r"{letter}:\Zoe").into(),
            used_before: false,
        };
        let asked = |picked, shared| Dialog::ChooseDrive {
            offer: folders::Offer {
                places: vec![place(folders::Folder::Music), place(folders::Folder::Videos)],
                choices: vec![drive('D', "Data", 3 << 30, false), drive('C', "", 1 << 30, true)],
                size: 2 << 30,
                shared,
                missing: None,
            },
            picked,
        };
        let settings = state::Settings::default();
        let text = dialog_text(&asked(0, false), &settings);
        assert_eq!(text.buttons[0].0, "Move files");
        assert!(text.body.starts_with("All files in Music and Videos move there, 2 GB in all."), "{}", text.body);
        let choice = |name: &str, note: &str, picked| (name.to_owned(), note.to_owned(), picked);
        assert_eq!(text.choices, [choice("Data (D:)", "3 GB free", true), choice("Drive C:", "Used now", false)]);
        assert!(text.points.is_empty());
        // The drive they are on moves nothing.
        assert_eq!(dialog_text(&asked(1, false), &settings).buttons[0].0, "Keep them there");
        // Others with an account here can open what isn't in the account's own folder.
        assert!(dialog_text(&asked(0, true), &settings).points[0].warn);
        // What is on a drive that isn't connected can't come along.
        let mut dialog = asked(0, true);
        if let Dialog::ChooseDrive { offer, .. } = &mut dialog {
            offer.missing = Some("E:".to_owned());
            offer.size = 0;
        }
        let DialogText { body, points, .. } = dialog_text(&dialog, &settings);
        assert!(body.starts_with("All files in Music and Videos move there. Windows"), "{body}");
        assert_eq!((points.len(), points[0].label.as_str()), (2, "Windows can't reach E: right now"));
        // Ones from before Windows was reinstalled go by their folder, and it says what is there.
        let mut dialog = asked(0, false);
        let Dialog::ChooseDrive { offer, .. } = &mut dialog else { unreachable!() };
        offer.choices.insert(0, folders::Choice { used_before: true, ..drive('D', "Data", 3 << 30, false) });
        let text = dialog_text(&dialog, &settings);
        assert_eq!(text.choices[0], choice(r"D:\Zoe", "Used before", true));
        assert_eq!(text.choices[1], choice("Data (D:)", "3 GB free", false));
        assert_eq!(text.points[0].label, r"D:\Zoe has files in these folders already");
        assert!(text.points[0].text.contains(r"Pick D:\Zoe to have them") && !text.points[0].warn);
        let Dialog::ChooseDrive { offer, .. } = &mut dialog else { unreachable!() };
        let other = folders::Choice { home: r"E:\Max".into(), letter: 'E', ..offer.choices[0].clone() };
        offer.choices.insert(1, other);
        let text = dialog_text(&dialog, &settings);
        assert_eq!(text.points[0].label, r"D:\Zoe and E:\Max have files in these folders already");
        assert!(text.points[0].text.contains("Pick yours to have them"));
    }

    #[test]
    fn removing_apps_says_which_may_not_come_back() {
        let settings = state::Settings::default();
        let notes = |packages: &[&str]| {
            let apps = packages.iter().map(|package| apps::App::listed(package, false)).collect();
            let body = dialog_text(&Dialog::RemoveApps(apps, false), &settings).body;
            body.split_once("\n\n").unwrap().1.to_owned()
        };
        let (weather, paint, cortana) = ("Microsoft.BingWeather", "Microsoft.MSPaint", "Microsoft.549981C3F5F10");
        let store = |what: &str, them: &str| {
            format!("You can install {what} again from the Microsoft Store for as long as it offers {them}.")
        };
        assert_eq!(notes(&[weather]), store("it", "it"));
        assert_eq!(notes(&[weather, "Clipchamp.Clipchamp"]), store("them", "them"));
        let gone = "Paint 3D is retired, so you may not get it back: the Microsoft Store may no longer have it.";
        assert_eq!(notes(&[paint]), gone);
        assert_eq!(notes(&[weather, paint]), format!("{gone} {}", store("the other app", "it")));
        assert!(notes(&[paint, cortana]).starts_with("Paint 3D and Cortana are retired, so you may not get them back"));
    }

    #[test]
    fn without_the_store_no_app_is_said_to_come_back_from_it() {
        use crate::services::Part;
        let body = |apps| dialog_text(&Dialog::RemoveApps(apps, true), &state::Settings::default()).body;
        let app = |package| apps::App::listed(package, false);
        let (weather, paint) = ("Microsoft.BingWeather", "Microsoft.MSPaint");
        let telemetry = || apps::App::of_part(Part::all().next().unwrap());
        for (apps, what) in [
            (vec![app(weather)], "it"),
            (vec![app(paint)], "it"),
            (vec![app(weather), app(paint)], "them"),
            (vec![app(weather), telemetry()], "the removed app"),
            (vec![app(weather), app(paint), telemetry()], "the removed apps"),
            // It goes from this account and from new ones.
            (vec![apps::App::listed(weather, true)], "it"),
        ] {
            let body = body(apps);
            let note = format!("This PC has no Microsoft Store, so you may not get {what} back.");
            assert!(body.contains(&note) && body.matches("Store").count() == 1, "{body}");
        }
        // What doesn't come from the Store has nothing to do with it.
        assert!(!body(vec![telemetry()]).contains("Store"));
    }

    #[test]
    fn removing_onedrive_says_that_files_stay() {
        let text = dialog_text(&Dialog::RemoveApps(vec![apps::App::onedrive()], false), &state::Settings::default());
        assert_eq!(text.title, "Remove Microsoft OneDrive?");
        assert_eq!(text.buttons[0].0, "Remove");
        // The Microsoft Store has nothing to do with it.
        let notes = "OneDrive goes with its own uninstaller, which asks for administrator rights. The OneDrive Photos \
                     app that newer versions bring along goes too. Windows' own Photos app and the files in your \
                     OneDrive folder stay. You can install OneDrive again from Microsoft's website.";
        assert_eq!(text.body, format!("\u{2022} Microsoft OneDrive\n\n{notes}"));
    }

    #[test]
    fn removing_copilot_says_that_it_goes_for_every_account() {
        use crate::services::Part;
        let settings = state::Settings::default();
        let text = |apps, no_store| dialog_text(&Dialog::RemoveApps(apps, no_store), &settings);
        let alone = text(vec![apps::App::copilot()], false);
        assert_eq!(alone.title, "Remove Copilot?");
        assert_eq!(alone.buttons[0].0, "Remove");
        let notes = "Copilot is for every account on this PC, so Windows asks once for administrator rights. Copilot \
                     goes with its own uninstaller, which closes it if it is open. You can install it again from the \
                     Microsoft Store.";
        assert_eq!(alone.body, format!("\u{2022} Copilot\n\n{notes}"));
        let store = "This PC has no Microsoft Store, so you may not get Copilot back.";
        assert!(text(vec![apps::App::copilot()], true).body.ends_with(store));
        // Whatever goes with it, Windows asks only once, and the text says so once.
        let telemetry = apps::App::of_part(Part::all().find(|part| part.key() == "DiagTrack").unwrap());
        for other in [telemetry, apps::App::listed("Microsoft.BingWeather", true)] {
            let body = text(vec![other, apps::App::copilot()], false).body;
            assert_eq!(body.matches("administrator rights").count(), 1, "{body}");
        }
    }

    #[test]
    fn removing_parts_of_the_pc_says_who_asks_and_how_they_come_back() {
        use crate::services::Part;
        let settings = state::Settings::default();
        let part = |key: &str| apps::App::of_part(Part::all().find(|part| part.key() == key).unwrap());
        let text = dialog_text(&Dialog::RemoveApps(vec![part("DiagTrack")], false), &settings);
        assert_eq!(text.title, "Turn off Telemetry?");
        assert_eq!(text.buttons[0].0, "Turn off");
        let notes = "Telemetry is for every account on this PC, so Windows asks once for administrator rights. Undo \
                     under Settings > Changes in this account turns Telemetry on again.";
        assert_eq!(text.body, format!("\u{2022} Telemetry\n\n{notes}"));
        let text =
            dialog_text(&Dialog::RemoveApps(vec![part("DiagTrack"), part("WorkFolders-Client")], false), &settings);
        assert_eq!(text.title, "Remove 2 apps?");
        let notes = "Telemetry and Work Folders are for every account on this PC, so Windows asks once for \
                     administrator rights. Undo under Settings > Changes in this account turns Telemetry on again. \
                     Windows Features in Control Panel installs Work Folders again.";
        assert_eq!(text.body, format!("\u{2022} Telemetry (turned off)\n\u{2022} Work Folders\n\n{notes}"));
        let body =
            dialog_text(&Dialog::RemoveApps(vec![part("WordPad"), part("StepsRecorder")], false), &settings).body;
        assert!(body.ends_with(
            "Optional features in Windows Settings installs WordPad and Steps Recorder again for as long as Microsoft \
             offers them."
        ));
    }

    #[test]
    fn removing_an_app_new_accounts_get_too_says_what_the_administrator_rights_are_for() {
        use crate::services::Part;
        let settings = state::Settings::default();
        let notes = |apps: Vec<apps::App>| {
            let body = dialog_text(&Dialog::RemoveApps(apps, false), &settings).body;
            body.split_once("\n\n").unwrap().1.to_owned()
        };
        let weather = || apps::App::listed("Microsoft.BingWeather", true);
        let store = "You can install it again from the Microsoft Store for as long as it offers it.";
        let new =
            "Windows no longer installs Weather in new accounts on this PC, and other accounts keep what they have.";
        let asks = "Windows asks once for administrator rights for that.";
        assert_eq!(notes(vec![weather()]), format!("{store}\n\n{new} {asks}"));
        // With a part of the whole PC, that already says so.
        let telemetry = apps::App::of_part(Part::all().next().unwrap());
        let both = notes(vec![weather(), telemetry]);
        assert!(both.ends_with(new) && both.matches("administrator rights").count() == 1, "{both}");
    }
}
