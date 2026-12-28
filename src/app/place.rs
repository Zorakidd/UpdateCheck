//! Where the window was last, how big and how much enlarged, so that it opens like that again. Kept in window.json
//! beside the checklist.

use std::io;
use std::path::Path;

use eframe::egui::ViewportInfo;
use serde_json::{Value, json};

use crate::{state, system};

/// No screen is larger, so a size beyond it isn't one the window had.
const LARGEST: i32 = 32_000;

/// How the window opens, its sizes the ones inside its frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Opening {
    /// How much everything in it is enlarged.
    pub(super) zoom: f32,
    pub(super) first: [f32; 2],
    pub(super) smallest: [f32; 2],
    /// The room the screen has for it.
    room: [f32; 2],
}

/// The least a page needs, in the points it is drawn with.
const WIDTH: f32 = 460.0;
const HEIGHT: f32 = 400.0;

/// How narrow a page may get by Ctrl and Plus. It still works then, only with more lines.
const ENLARGED_WIDTH: f32 = 320.0;

impl Opening {
    /// With text this much larger than usual, on a screen with this much room. On a small one the window is lower, as
    /// the footer with its buttons would be behind the taskbar, and it is enlarged no further than it fits.
    pub(super) fn of(text_scale: f32, room: Option<[f32; 2]>) -> Opening {
        // Beside the title bar and the edges.
        let [width, height] = room.map_or([f32::INFINITY; 2], |[width, height]| [width - 16.0, height - 40.0]);
        let (width, height) = (width.max(WIDTH), height.max(HEIGHT));
        let zoom = text_scale.min(width / WIDTH).min(height / HEIGHT).max(1.0);
        let size = |w: f32, h: f32| [(w * zoom).min(width.max(w)), (h * zoom).min(height)];
        Opening { zoom, first: size(560.0, 700.0), smallest: size(WIDTH, 520.0), room: [width, height] }
    }

    /// How big a window opens that was in this place last: as it was, but for a text size changed since.
    pub(super) fn size(&self, last: Place) -> [f32; 2] {
        let changed =
            if last.text_size == percent(self.zoom) { 1.0 } else { self.zoom / last.text_size as f32 * 100.0 };
        let [width, height] = last.size();
        let size = |last: f32, room: f32, smallest: f32| (last * changed).min(room.max(last)).max(smallest);
        [size(width, self.room[0], self.smallest[0]), size(height, self.room[1], self.smallest[1])]
    }

    /// The zoom with what Ctrl and Plus added, as far as a window of this size still has room for the pages.
    pub(super) fn zoom_with(&self, enlarged: f32, [width, height]: [f32; 2]) -> f32 {
        (self.zoom * enlarged).min((width / ENLARGED_WIDTH).min(height / HEIGHT).max(self.zoom))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Place {
    /// The window's top left corner in pixels, which mean the same place whatever the scaling of each screen.
    pub(super) x: i32,
    pub(super) y: i32,
    /// The size inside the frame at a scaling of 100 %.
    width: i32,
    height: i32,
    /// How much everything was enlarged with Ctrl and Plus, in percent of what Windows' text size asks for.
    enlarged: i32,
    /// How much Windows' text size enlarged everything, in percent.
    text_size: i32,
}

fn percent(zoom: f32) -> i32 {
    (zoom * 100.0).round() as i32
}

impl Place {
    /// The window's place now, or none while it is maximized or minimized, as it opens at its normal size again.
    /// `opened` is the zoom Windows' text size asks for.
    pub(super) fn of(window: &ViewportInfo, pixels_per_point: f32, zoom: f32, opened: f32) -> Option<Place> {
        let resting = [window.maximized, window.minimized, window.fullscreen].contains(&Some(true));
        let (outer, inner) = (window.outer_rect?, window.inner_rect?);
        (!resting).then(|| Place {
            x: (outer.min.x * pixels_per_point).round() as i32,
            y: (outer.min.y * pixels_per_point).round() as i32,
            width: (inner.width() * zoom).round() as i32,
            height: (inner.height() * zoom).round() as i32,
            enlarged: percent(zoom / opened),
            text_size: percent(opened),
        })
    }

    pub(super) fn enlarged(self) -> f32 {
        self.enlarged as f32 / 100.0
    }

    fn size(self) -> [f32; 2] {
        [self.width as f32, self.height as f32]
    }

    /// Whether a window of this size is larger than it was, by more than what rounding does.
    pub(super) fn outgrown_by(self, [width, height]: [f32; 2]) -> bool {
        width > self.width as f32 + 1.0 || height > self.height as f32 + 1.0
    }

    /// Whether the middle of the title bar is on a screen, to move the window by. Its screen may have been unplugged.
    pub(super) fn within_reach(&self) -> bool {
        system::on_a_screen(self.title_bar())
    }

    /// Where a window that is larger now, in pixels, fits on the same screen, as near to its old corner as it can be.
    pub(super) fn corner_for(self, width: i32, height: i32) -> Option<(i32, i32)> {
        system::nearest_corner(self.title_bar(), (self.x, self.y), width, height)
    }

    /// The left, top, right and bottom of the middle of the title bar.
    fn title_bar(self) -> [i32; 4] {
        let quarter = self.width / 4;
        let left = self.x.saturating_add(quarter);
        [left, self.y.saturating_add(8), left.saturating_add(2 * quarter), self.y.saturating_add(24)]
    }

    /// The place last saved. Without one, or with one that makes no sense, the window opens in the middle.
    pub(super) fn load(file: &Path) -> Option<Place> {
        let saved: Value = serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
        let number = |key: &str| i32::try_from(saved.get(key)?.as_i64()?).ok();
        let size = |key: &str| number(key).filter(|size| (1..=LARGEST).contains(size));
        // What Ctrl and Plus go up to, and Ctrl and Minus down to.
        let enlarged = number("enlarged").filter(|percent| (20..=500).contains(percent)).unwrap_or(100);
        let text_size = number("text_size").filter(|percent| (100..=225).contains(percent)).unwrap_or(100);
        let (width, height) = (size("width")?, size("height")?);
        Some(Place { x: number("x")?, y: number("y")?, width, height, enlarged, text_size })
    }

    pub(super) fn save(self, file: &Path) -> io::Result<()> {
        let Place { x, y, width, height, enlarged, text_size } = self;
        let place = json!({
            "x": x, "y": y, "width": width, "height": height, "enlarged": enlarged, "text_size": text_size,
        });
        state::save_json(&place, file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Rect, pos2, vec2};

    #[test]
    fn the_window_fits_above_the_taskbar() {
        let heights = |room: f32| {
            let Opening { zoom, first, smallest, .. } = Opening::of(1.0, Some([1920.0, room]));
            assert_eq!([zoom, first[0], smallest[0]], [1.0, 560.0, 460.0]);
            [first[1], smallest[1]]
        };
        assert_eq!(heights(1040.0), [700.0, 520.0]);
        assert_eq!(heights(672.0), [632.0, 520.0]);
        // 1080 lines at 200 %, and 768 at 150 %.
        assert_eq!(heights(492.0), [452.0, 452.0]);
        assert_eq!(heights(464.0), [424.0, 424.0]);
        // Lower than this, there would be nothing left to scroll in.
        assert_eq!(heights(400.0), [400.0, 400.0]);
        let room = [f32::INFINITY; 2];
        let usual = Opening { zoom: 1.0, first: [560.0, 700.0], smallest: [460.0, 520.0], room };
        assert_eq!(Opening::of(1.0, None), usual);
        assert_eq!(Opening::of(1.0, Some([400.0, 2000.0])), Opening { room: [460.0, 1960.0], ..usual });
    }

    #[test]
    fn the_window_grows_with_the_text_as_far_as_the_screen_goes() {
        let sizes = |text: f32, room: [f32; 2]| {
            let Opening { zoom, first, smallest, .. } = Opening::of(text, Some(room));
            // Everything still has the room it is made for.
            assert!(smallest[0] / zoom >= 459.9 && smallest[1] / zoom >= 399.9, "{smallest:?} at {zoom}");
            assert!(first[0] >= smallest[0] && first[1] >= smallest[1], "{first:?} and {smallest:?}");
            (zoom, first, smallest)
        };
        assert_eq!(sizes(1.5, [2560.0, 1392.0]), (1.5, [840.0, 1050.0], [690.0, 780.0]));
        assert_eq!(sizes(2.25, [2560.0, 1392.0]), (2.25, [1260.0, 1352.0], [1035.0, 1170.0]));
        assert_eq!(sizes(2.25, [1920.0, 1032.0]), (2.25, [1260.0, 992.0], [1035.0, 992.0]));
        // 1080 lines at 200 %, a screen on its side, and one with no room at all.
        assert_eq!(sizes(2.25, [960.0, 492.0]), (1.13, [632.8, 452.0], [519.8, 452.0]));
        assert_eq!(sizes(2.0, [706.0, 2000.0]), (1.5, [690.0, 1050.0], [690.0, 780.0]));
        assert_eq!(sizes(2.0, [400.0, 300.0]), (1.0, [560.0, 400.0], [460.0, 400.0]));
    }

    #[test]
    fn a_window_opens_as_big_as_it_was_but_for_the_text_size() {
        let size = |was: i32, now: f32, [width, height]: [i32; 2]| {
            let last = Place { x: 0, y: 0, width, height, enlarged: 100, text_size: was };
            let size = Opening::of(now, Some([1920.0, 1040.0])).size(last);
            (size, last.outgrown_by(size))
        };
        assert_eq!(size(100, 1.0, [560, 700]), ([560.0, 700.0], false));
        assert_eq!(size(150, 1.5, [840, 900]), ([840.0, 900.0], false));
        // From a screen with more room than the main one has.
        assert_eq!(size(100, 1.0, [2000, 1300]), ([2000.0, 1300.0], false));
        assert_eq!(size(150, 1.5, [2000, 1300]), ([2000.0, 1300.0], false));
        // The text size was changed since, or the smallest size is a point larger than what was rounded.
        assert_eq!(size(100, 1.5, [560, 600]), ([840.0, 900.0], true));
        assert_eq!(size(100, 2.25, [560, 700]), ([1260.0, 1000.0], true));
        assert_eq!(size(150, 1.0, [840, 900]), ([560.0, 600.0], false));
        assert_eq!(size(100, 1.0, [459, 520]), ([460.0, 520.0], false));
    }

    #[test]
    fn what_ctrl_and_plus_enlarged_still_fits_the_window() {
        let zoom = |text: f32, enlarged: f32, size: [f32; 2]| {
            Opening::of(text, Some([1920.0, 1040.0])).zoom_with(enlarged, size)
        };
        assert_eq!(zoom(1.0, 1.0, [560.0, 700.0]), 1.0);
        assert_eq!(zoom(1.0, 1.7, [560.0, 700.0]), 1.7);
        assert_eq!(zoom(1.0, 0.8, [460.0, 520.0]), 0.8);
        // Too far for the width, and for the height.
        assert_eq!(zoom(1.0, 5.0, [480.0, 1000.0]), 1.5);
        assert_eq!(zoom(1.0, 5.0, [1840.0, 800.0]), 2.0);
        assert_eq!(zoom(1.5, 5.0, [640.0, 1000.0]), 2.0);
        // Never less than Windows' text size asks for.
        assert_eq!(zoom(1.5, 1.2, [460.0, 520.0]), 1.5);
    }

    #[test]
    fn the_window_opens_where_it_was() {
        let folder = std::env::temp_dir().join(format!("update-check-test-place-{}", state::new_id()));
        let file = folder.join("window.json");
        assert_eq!(Place::load(&file), None);
        let place = Place { x: -1900, y: 40, width: 560, height: 700, enlarged: 120, text_size: 150 };
        place.save(&file).unwrap();
        assert_eq!(Place::load(&file), Some(place));
        assert_eq!((place.size(), place.enlarged()), ([560.0, 700.0], 1.2));
        let place = Place { enlarged: 100, text_size: 100, ..place };
        for unknown in
            ["", ", \"enlarged\": 0", ", \"enlarged\": 9000", ", \"enlarged\": \"big\"", ", \"text_size\": 0"]
        {
            std::fs::write(&file, format!("{{\"x\": -1900, \"y\": 40, \"width\": 560, \"height\": 700{unknown}}}"))
                .unwrap();
            assert_eq!(Place::load(&file), Some(place), "{unknown}");
        }
        for nonsense in ["", "[]", "{\"x\": 1}", "{\"x\": 1, \"y\": 1, \"width\": 0, \"height\": 9e9}"] {
            std::fs::write(&file, nonsense).unwrap();
            assert_eq!(Place::load(&file), None, "{nonsense}");
        }
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_place_is_kept_in_pixels_and_only_of_the_normal_window() {
        let mut window = ViewportInfo {
            outer_rect: Some(Rect::from_min_size(pos2(100.0, 20.0), vec2(576.0, 739.0))),
            inner_rect: Some(Rect::from_min_size(pos2(108.0, 51.0), vec2(560.0, 700.0))),
            ..Default::default()
        };
        let place = Place { x: 150, y: 30, width: 560, height: 700, enlarged: 100, text_size: 100 };
        assert_eq!(Place::of(&window, 1.5, 1.0, 1.0), Some(place));
        // Enlarged by half because of Windows' text size, and then once more by hand. It is as big the next time.
        let place = Place { width: 840, height: 1050, text_size: 150, ..place };
        assert_eq!(Place::of(&window, 1.5, 1.5, 1.5), Some(place));
        let place = Place { width: 1008, height: 1260, enlarged: 120, ..place };
        assert_eq!(Place::of(&window, 1.5, 1.8, 1.5), Some(place));
        window.maximized = Some(true);
        assert_eq!(Place::of(&window, 1.5, 1.0, 1.0), None);
        // Windows gives no place for a minimized window.
        assert_eq!(Place::of(&ViewportInfo::default(), 1.5, 1.0, 1.0), None);
    }

    #[test]
    fn a_place_on_a_screen_that_is_gone_is_out_of_reach() {
        for (x, y) in [(-30_000, 40), (40, -30_000), (i32::MAX, i32::MAX), (i32::MIN, i32::MIN)] {
            let place = Place { x, y, width: 560, height: 700, enlarged: 100, text_size: 100 };
            assert!(!place.within_reach(), "{x}, {y}");
        }
    }
}
