//! Has Windows get App Installer, which winget comes with, from Microsoft Store. Windows does it in the background, as
//! with the apps it updates by itself: the Store doesn't open, nobody has to be signed in there, and it goes on without
//! this app.
//!
//! The class for that is AppInstallManager. Microsoft keeps it for its own apps, says its page at
//! https://learn.microsoft.com/uwp/api/windows.applicationmodel.store.preview.installcontrol.appinstallmanager, so
//! Windows may refuse one day. `windows` leaves it out, so what is used of it is written down at the end of this file.

use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use windows::core::{HRESULT, HSTRING, IUnknown, IUnknown_Vtbl, Ref, Result as WindowsResult, RuntimeName};
use windows_core::RuntimeType;
use windows_core::imp::{ConstBuffer, IGenericFactory};
use windows_future::IAsyncOperation;

use crate::{applog, system, winget};

/// App Installer's number in Microsoft Store.
const PRODUCT: &str = "9NBLGGH4NNS1";

/// How long Windows gets to answer. It takes two seconds.
const TIMEOUT: Duration = Duration::from_mins(2);

/// How often to look how far it is.
const LOOK_EVERY: Duration = Duration::from_millis(500);

/// How long to wait while nothing moves. On a slow line it can take a while until Windows counts the first bytes.
const PATIENCE: Duration = Duration::from_mins(10);

const MB: u64 = 1024 * 1024;

/// How far Windows is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Progress {
    /// It was asked, but hasn't answered yet.
    #[default]
    Asked,
    /// In bytes. Both are 0 until Windows counts.
    Downloading {
        done: u64,
        total: u64,
    },
    Paused(Pause),
    Installing,
}

/// Why Windows waits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pause {
    LowBattery,
    NoWifi,
    /// It doesn't say.
    Unknown,
}

impl Progress {
    /// Whether it can still be cancelled.
    pub fn stoppable(self) -> bool {
        matches!(self, Progress::Downloading { .. } | Progress::Paused(_))
    }

    /// What the window says meanwhile.
    pub fn text(self) -> String {
        match self {
            Progress::Downloading { done, total } if done.min(total) >= MB => {
                let (done, total) = (system::size(done.min(total)), system::size(total));
                // Windows adds one package after the other to the total. Until it knows of the next, it has all of it.
                if done == total {
                    format!("getting App Installer: {done}")
                } else {
                    format!("getting App Installer: {done} of {total}")
                }
            }
            Progress::Asked | Progress::Downloading { .. } => {
                "getting App Installer from Microsoft Store\u{2026}".to_owned()
            }
            Progress::Paused(Pause::LowBattery) => {
                "Windows paused getting App Installer because the battery is low".to_owned()
            }
            Progress::Paused(Pause::NoWifi) => "Windows is waiting for Wi-Fi to get App Installer".to_owned(),
            Progress::Paused(Pause::Unknown) => "Windows paused getting App Installer".to_owned(),
            Progress::Installing => "installing App Installer\u{2026}".to_owned(),
        }
    }
}

/// How it ended, unless with an error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    Completed,
    Cancelled,
    /// Nothing moved for so long that it is no longer waited for. Windows may still finish.
    StillAtIt,
}

/// What Windows says about it at one moment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Look {
    pub state: i32,
    pub done: u64,
    pub total: u64,
    /// What went wrong, if the state says so.
    pub error: HRESULT,
}

// The states, as AppInstallState numbers them. Those left out come before the download, or are part of it.
pub const ACQUIRING_LICENSE: i32 = 2;
pub const DOWNLOADING: i32 = 3;
const RESTORING_DATA: i32 = 4;
pub const INSTALLING: i32 = 5;
pub const COMPLETED: i32 = 6;
const CANCELED: i32 = 7;
const PAUSED: i32 = 8;
pub const ERROR: i32 = 9;
const PAUSED_LOW_BATTERY: i32 = 10;
const PAUSED_WIFI_RECOMMENDED: i32 = 11;
const PAUSED_WIFI_REQUIRED: i32 = 12;

/// Something Windows gets.
pub trait Item {
    fn look(&self) -> WindowsResult<Look>;
    fn cancel(&self) -> WindowsResult<()>;
}

/// Has Windows get App Installer, or its newest version, and waits for it. `cancel` stops it, and `show` is told how far
/// it is each time that changes.
pub fn get(cancel: &Receiver<()>, show: impl FnMut(Progress)) -> WindowsResult<End> {
    // No test may change what is on this PC.
    if cfg!(test) {
        return Err(windows::Win32::Foundation::E_ABORT.into());
    }
    let manager = manager()?;
    let item = update_or_install(|| manager.update(), || manager.install())?;
    follow(&item, cancel, LOOK_EVERY, show)
}

/// Asks for the update, which an App Installer from before winget needs. Where there is none to update, Windows refuses
/// or has nothing to get, and is asked to install it.
fn update_or_install<T>(
    update: impl FnOnce() -> WindowsResult<T>,
    install: impl FnOnce() -> WindowsResult<T>,
) -> WindowsResult<T> {
    update().or_else(|error| {
        applog::info("winget", format!("No update of App Installer to get: {}", winget::said(&error)));
        install()
    })
}

/// Waits until Windows is through with the item, looking at it every so often.
pub fn follow(
    item: &impl Item,
    cancel: &Receiver<()>,
    every: Duration,
    mut show: impl FnMut(Progress),
) -> WindowsResult<End> {
    let started = Instant::now();
    let mut watched = Watched::default();
    let mut shown = Progress::default();
    loop {
        let progress = match watched.next(item.look()?, started.elapsed()) {
            Next::Wait(progress) => progress,
            Next::End(end) => return Ok(end),
            Next::Failed(error) => return Err(error.into()),
        };
        if progress != shown {
            shown = progress;
            show(progress);
        }
        match cancel.recv_timeout(every) {
            Ok(()) if progress.stoppable() => match item.cancel() {
                Ok(()) => return Ok(End::Cancelled),
                // It was a moment too late for that.
                Err(error) => applog::info("winget", format!("Windows didn't cancel it: {}", winget::said(&error))),
            },
            Ok(()) | Err(RecvTimeoutError::Timeout) => {}
            // The window is gone, and with it whoever waited.
            Err(RecvTimeoutError::Disconnected) => return Ok(End::StillAtIt),
        }
    }
}

/// What was seen of an item so far.
#[derive(Default)]
struct Watched {
    last: Option<Look>,
    /// When it moved last.
    moved: Duration,
}

#[derive(Debug, PartialEq, Eq)]
enum Next {
    Wait(Progress),
    End(End),
    Failed(HRESULT),
}

impl Watched {
    /// What follows from a look at it, `now` after the first.
    fn next(&mut self, look: Look, now: Duration) -> Next {
        if self.last != Some(look) {
            self.last = Some(look);
            self.moved = now;
        }
        let progress = match look.state {
            COMPLETED => return Next::End(End::Completed),
            CANCELED => return Next::End(End::Cancelled),
            ERROR => return Next::Failed(look.error),
            RESTORING_DATA | INSTALLING => Progress::Installing,
            PAUSED => Progress::Paused(Pause::Unknown),
            PAUSED_LOW_BATTERY => Progress::Paused(Pause::LowBattery),
            PAUSED_WIFI_RECOMMENDED | PAUSED_WIFI_REQUIRED => Progress::Paused(Pause::NoWifi),
            _ => Progress::Downloading { done: look.done, total: look.total },
        };
        if now.saturating_sub(self.moved) >= PATIENCE { Next::End(End::StillAtIt) } else { Next::Wait(progress) }
    }
}

// --- Windows' side --------------------------------------------------------------------------------------

struct AppInstallManager;

impl RuntimeName for AppInstallManager {
    const NAME: &'static str = "Windows.ApplicationModel.Store.Preview.InstallControl.AppInstallManager";
}

fn manager() -> WindowsResult<IAppInstallManager> {
    windows::core::factory::<AppInstallManager, IGenericFactory>()?.ActivateInstance()
}

impl IAppInstallManager {
    fn update(&self) -> WindowsResult<IAppInstallItem> {
        let mut operation = None;
        // SAFETY: the text and the place for the operation outlive the call.
        unsafe { self.update_app_by_package_family_name_async(&HSTRING::from(winget::APP_INSTALLER), &mut operation) }
            .ok()?;
        finished(operation)
    }

    fn install(&self) -> WindowsResult<IAppInstallItem> {
        let mut operation = None;
        // SAFETY: as in `update`. An empty text stands for the usual edition of the app.
        unsafe { self.start_app_install_async(&HSTRING::from(PRODUCT), &HSTRING::new(), false, false, &mut operation) }
            .ok()?;
        finished(operation)
    }
}

/// What Windows answers within the time. No item is an error too, though an empty one.
fn finished<T: RuntimeType + 'static>(operation: Option<IAsyncOperation<T>>) -> WindowsResult<T> {
    let operation = operation.ok_or_else(windows::core::Error::empty)?;
    let (sender, done) = channel();
    operation.when(move |result| {
        let _ = sender.send(result.map(drop));
    })?;
    winget::wait(&done, TIMEOUT)?;
    operation.GetResults()
}

impl Item for IAppInstallItem {
    fn look(&self) -> WindowsResult<Look> {
        let mut status = None;
        // SAFETY: the place for the status outlives the call.
        unsafe { self.get_current_status(&mut status) }.ok()?;
        let status = status.ok_or_else(windows::core::Error::empty)?;
        let mut look = Look { state: 0, done: 0, total: 0, error: HRESULT(0) };
        // SAFETY: each place is of the type the call fills in, and outlives it.
        unsafe {
            status.get_install_state(&mut look.state).ok()?;
            status.get_download_size_in_bytes(&mut look.total).ok()?;
            status.get_bytes_downloaded(&mut look.done).ok()?;
            status.get_error_code(&mut look.error).ok()?;
        }
        Ok(look)
    }

    fn cancel(&self) -> WindowsResult<()> {
        // SAFETY: it takes nothing.
        unsafe { self.cancel_item() }.ok()
    }
}

// A method is found by its place, so each stands where windows.applicationmodel.store.preview.installcontrol.h of the
// Windows SDK has it. Those that are never called hold theirs.

/// What the interfaces of all such classes start with. `windows_core` has it as `IInspectable`, but its `interface`
/// can't build on that one.
#[windows_core::interface("af86e2e0-b12d-4c6a-9c5a-d7aa65101e90")]
unsafe trait IInspectableBase: IUnknown {
    fn get_iids(&self, count: *mut u32, ids: *mut *mut u8) -> HRESULT;
    fn get_runtime_class_name(&self, name: *mut *mut u8) -> HRESULT;
    fn get_trust_level(&self, level: *mut i32) -> HRESULT;
}

#[windows_core::interface("9353e170-8441-4b45-bd72-7c2fa925beee")]
unsafe trait IAppInstallManager: IInspectableBase {
    fn get_app_install_items(&self, items: *mut *mut u8) -> HRESULT;
    fn cancel(&self, product: Ref<HSTRING>) -> HRESULT;
    fn pause(&self, product: Ref<HSTRING>) -> HRESULT;
    fn restart(&self, product: Ref<HSTRING>) -> HRESULT;
    fn add_item_completed(&self, handler: *mut u8, token: *mut i64) -> HRESULT;
    fn remove_item_completed(&self, token: i64) -> HRESULT;
    fn add_item_status_changed(&self, handler: *mut u8, token: *mut i64) -> HRESULT;
    fn remove_item_status_changed(&self, token: i64) -> HRESULT;
    fn get_auto_update_setting(&self, setting: *mut i32) -> HRESULT;
    fn put_auto_update_setting(&self, setting: i32) -> HRESULT;
    fn get_acquisition_identity(&self, identity: *mut *mut u8) -> HRESULT;
    fn put_acquisition_identity(&self, identity: Ref<HSTRING>) -> HRESULT;
    fn get_is_applicable_async(
        &self,
        product: Ref<HSTRING>,
        sku: Ref<HSTRING>,
        operation: *mut Option<IAsyncOperation<bool>>,
    ) -> HRESULT;
    fn start_app_install_async(
        &self,
        product: Ref<HSTRING>,
        sku: Ref<HSTRING>,
        repair: bool,
        on_fixed_drive: bool,
        operation: *mut Option<IAsyncOperation<IAppInstallItem>>,
    ) -> HRESULT;
    fn update_app_by_package_family_name_async(
        &self,
        family: Ref<HSTRING>,
        operation: *mut Option<IAsyncOperation<IAppInstallItem>>,
    ) -> HRESULT;
    fn search_for_updates_async(
        &self,
        product: Ref<HSTRING>,
        sku: Ref<HSTRING>,
        operation: *mut Option<IAsyncOperation<IAppInstallItem>>,
    ) -> HRESULT;
    fn search_for_all_updates_async(&self, operation: *mut *mut u8) -> HRESULT;
    fn is_store_blocked_by_policy_async(
        &self,
        client: Ref<HSTRING>,
        publisher: Ref<HSTRING>,
        operation: *mut Option<IAsyncOperation<bool>>,
    ) -> HRESULT;
}

#[windows_core::interface("49d3dfab-168a-4cbf-a93a-9e448c82737d")]
unsafe trait IAppInstallItem: IInspectableBase {
    fn get_product_id(&self, product: *mut *mut u8) -> HRESULT;
    fn get_package_family_name(&self, family: *mut *mut u8) -> HRESULT;
    fn get_install_type(&self, kind: *mut i32) -> HRESULT;
    fn get_is_user_initiated(&self, by_user: *mut bool) -> HRESULT;
    fn get_current_status(&self, status: *mut Option<IAppInstallStatus>) -> HRESULT;
    fn cancel_item(&self) -> HRESULT;
}

/// Windows names the answers to a question after what is in them, by its class and that one's interface.
impl RuntimeType for IAppInstallItem {
    const SIGNATURE: ConstBuffer = ConstBuffer::from_slice(
        b"rc(Windows.ApplicationModel.Store.Preview.InstallControl.AppInstallItem;{49d3dfab-168a-4cbf-a93a-9e448c82737d})",
    );
}

#[windows_core::interface("936dccfa-2450-4126-88b1-6127a644dd5c")]
unsafe trait IAppInstallStatus: IInspectableBase {
    fn get_install_state(&self, state: *mut i32) -> HRESULT;
    fn get_download_size_in_bytes(&self, total: *mut u64) -> HRESULT;
    fn get_bytes_downloaded(&self, done: *mut u64) -> HRESULT;
    fn get_percent_complete(&self, percent: *mut f64) -> HRESULT;
    fn get_error_code(&self, error: *mut HRESULT) -> HRESULT;
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use windows::core::{GUID, Interface};
    use windows_future::AsyncOperationCompletedHandler;

    use super::*;

    fn at(state: i32, done: u64) -> Look {
        Look { state, done, total: if done > 0 { 208 * MB } else { 0 }, error: HRESULT(0) }
    }

    /// Goes from one look to the next, and stays with the last.
    struct Fake {
        looks: RefCell<Vec<Look>>,
        cancelled: Cell<u32>,
        cancels: bool,
    }

    impl Fake {
        fn new(looks: &[Look], cancels: bool) -> Fake {
            let looks = RefCell::new(looks.iter().rev().copied().collect());
            Fake { looks, cancelled: Cell::new(0), cancels }
        }
    }

    impl Item for Fake {
        fn look(&self) -> WindowsResult<Look> {
            let mut looks = self.looks.borrow_mut();
            Ok(if looks.len() > 1 { looks.pop().unwrap() } else { looks[0] })
        }

        fn cancel(&self) -> WindowsResult<()> {
            self.cancelled.set(self.cancelled.get() + 1);
            if self.cancels { Ok(()) } else { Err(HRESULT(0x8000_000E_u32 as i32).into()) }
        }
    }

    /// The ids Windows' own headers give them. They are worked out from the class, so a slip there shows.
    #[test]
    fn what_windows_answers_with_has_the_id_it_goes_by() {
        assert_eq!(IAsyncOperation::<IAppInstallItem>::IID, GUID::from_u128(0x83b51cbf_35e0_59ad_ab3e_ffb3f03704f9));
        assert_eq!(
            AsyncOperationCompletedHandler::<IAppInstallItem>::IID,
            GUID::from_u128(0xa85c1ceb_0e8c_5422_b2ef_ad48ed338706)
        );
    }

    /// Creates the manager and asks it whether the Store is blocked, with the last call that is written down, which
    /// shows that they all are where this app takes them to be. It changes nothing and gets nothing:
    /// cargo nextest run --run-ignored only ask_this_pcs_store --no-capture
    #[test]
    #[ignore]
    fn ask_this_pcs_store() {
        let manager = manager().unwrap();
        let publisher = "CN=Microsoft Corporation, O=Microsoft Corporation, L=Redmond, S=Washington, C=US";
        let mut operation = None;
        // SAFETY: the texts and the place for the operation outlive the call.
        unsafe {
            manager.is_store_blocked_by_policy_async(
                &HSTRING::from("Microsoft.WindowsStore"),
                &HSTRING::from(publisher),
                &mut operation,
            )
        }
        .ok()
        .unwrap();
        println!("blocked: {}", finished(operation).unwrap());
    }

    #[test]
    fn an_update_comes_first_and_the_install_only_without_one() {
        let refused = || Err(HRESULT(0x8007_0057_u32 as i32).into());
        let nothing = || Err(windows::core::Error::empty());
        let asked = Cell::new(0);
        let install = || {
            asked.set(asked.get() + 1);
            Ok("installed")
        };
        assert_eq!(update_or_install(|| Ok("updated"), install).unwrap(), "updated");
        assert_eq!(asked.get(), 0);
        assert_eq!(update_or_install(refused, install).unwrap(), "installed");
        assert_eq!(update_or_install(nothing, install).unwrap(), "installed");
        assert_eq!(asked.get(), 2);

        let offline = HRESULT(0x8007_2EE7_u32 as i32);
        let failed = update_or_install(refused, || Err::<&str, _>(offline.into())).unwrap_err();
        assert_eq!(failed.code(), offline);
        // Windows saying it has nothing at all is a failure as well.
        assert!(finished::<IAppInstallItem>(None).is_err());
    }

    #[test]
    fn the_window_says_how_far_it_is() {
        let generic = "getting App Installer from Microsoft Store\u{2026}";
        assert_eq!(Progress::Asked.text(), generic);
        for (look, text, stoppable) in [
            (at(0, 0), generic, true),
            (at(ACQUIRING_LICENSE, 0), generic, true),
            (at(DOWNLOADING, 0), generic, true),
            (Look { total: 208 * MB, ..at(DOWNLOADING, 0) }, generic, true),
            (at(DOWNLOADING, 149 * MB), "getting App Installer: 149 MB of 208 MB", true),
            // Windows counts a little more than it said now and then.
            (at(DOWNLOADING, 209 * MB), "getting App Installer: 208 MB", true),
            // It begins with small packages, and hears of the big ones later.
            (Look { total: 9_000, ..at(DOWNLOADING, 9_000) }, generic, true),
            (Look { total: 12 * MB, ..at(DOWNLOADING, 12 * MB) }, "getting App Installer: 12 MB", true),
            (Look { total: 99 * MB, ..at(DOWNLOADING, 41 * MB) }, "getting App Installer: 41 MB of 99 MB", true),
            (at(RESTORING_DATA, 208 * MB), "installing App Installer\u{2026}", false),
            (at(INSTALLING, 208 * MB), "installing App Installer\u{2026}", false),
            (at(PAUSED, 9 * MB), "Windows paused getting App Installer", true),
            (at(PAUSED_LOW_BATTERY, 9 * MB), "Windows paused getting App Installer because the battery is low", true),
            (at(PAUSED_WIFI_RECOMMENDED, 0), "Windows is waiting for Wi-Fi to get App Installer", true),
            (at(PAUSED_WIFI_REQUIRED, 0), "Windows is waiting for Wi-Fi to get App Installer", true),
            (at(13, 0), generic, true),
        ] {
            let Next::Wait(progress) = Watched::default().next(look, Duration::ZERO) else { panic!("{look:?}") };
            assert_eq!((progress.text().as_str(), progress.stoppable()), (text, stoppable), "{look:?}");
        }
        // Before Windows answered there is nothing to cancel.
        assert!(!Progress::Asked.stoppable());
    }

    #[test]
    fn it_is_waited_for_until_nothing_moves_for_ten_minutes() {
        let minutes = Duration::from_mins;
        let mut watched = Watched::default();
        let mut waits = |look, now| matches!(watched.next(look, now), Next::Wait(_));
        assert!(waits(at(ACQUIRING_LICENSE, 0), Duration::ZERO));
        assert!(waits(at(ACQUIRING_LICENSE, 0), minutes(9)));
        // Another state, and then more bytes, start the ten minutes again.
        assert!(waits(at(DOWNLOADING, 0), minutes(9)));
        assert!(waits(at(DOWNLOADING, 0), minutes(18)));
        assert!(waits(at(DOWNLOADING, MB), minutes(18)));
        assert!(waits(at(DOWNLOADING, 2 * MB), minutes(27)));
        let almost = minutes(37) - Duration::from_millis(1);
        assert!(waits(at(DOWNLOADING, 2 * MB), almost));
        assert_eq!(watched.next(at(DOWNLOADING, 2 * MB), minutes(37)), Next::End(End::StillAtIt));
        // It counts if it is through just then.
        assert_eq!(watched.next(at(COMPLETED, 2 * MB), minutes(60)), Next::End(End::Completed));
    }

    #[test]
    fn it_is_followed_to_its_end() {
        let every = Duration::from_millis(1);
        let (_cancel, asked) = channel();
        let refused = HRESULT(0x8007_0005_u32 as i32);
        let way = [at(ACQUIRING_LICENSE, 0), at(DOWNLOADING, 0), at(DOWNLOADING, 149 * MB), at(INSTALLING, 208 * MB)];
        for (last, expected) in [
            (at(COMPLETED, 208 * MB), Ok(End::Completed)),
            // Someone cancelled it in the Store.
            (at(CANCELED, 208 * MB), Ok(End::Cancelled)),
            (Look { error: refused, ..at(ERROR, 0) }, Err(refused)),
        ] {
            let item = Fake::new(&[&way[..], &[last]].concat(), true);
            let mut told = Vec::new();
            let end = follow(&item, &asked, every, |progress| told.push(progress)).map_err(|error| error.code());
            assert_eq!(end, expected);
            // Each only once: the first two look the same.
            let expected = [
                Progress::Downloading { done: 0, total: 0 },
                Progress::Downloading { done: 149 * MB, total: 208 * MB },
                Progress::Installing,
            ];
            assert_eq!(told, expected);
            assert_eq!(item.cancelled.get(), 0);
        }
    }

    #[test]
    fn it_is_cancelled_only_while_that_is_possible() {
        let every = Duration::from_millis(1);
        for (looks, cancels, expected, times) in [
            (vec![at(DOWNLOADING, MB), at(COMPLETED, MB)], true, End::Cancelled, 1),
            (vec![at(PAUSED, MB), at(COMPLETED, MB)], true, End::Cancelled, 1),
            // Pressed a moment too late.
            (vec![at(INSTALLING, MB), at(COMPLETED, MB)], true, End::Completed, 0),
            (vec![at(DOWNLOADING, MB), at(COMPLETED, MB)], false, End::Completed, 1),
        ] {
            let (cancel, asked) = channel();
            cancel.send(()).unwrap();
            let item = Fake::new(&looks, cancels);
            assert_eq!(follow(&item, &asked, every, |_| {}).unwrap(), expected, "{looks:?}");
            assert_eq!(item.cancelled.get(), times, "{looks:?}");
        }
        // Closing the app cancels nothing.
        let (cancel, asked) = channel();
        drop(cancel);
        let item = Fake::new(&[at(DOWNLOADING, MB)], true);
        assert_eq!(follow(&item, &asked, every, |_| {}).unwrap(), End::StillAtIt);
        assert_eq!(item.cancelled.get(), 0);
    }
}
