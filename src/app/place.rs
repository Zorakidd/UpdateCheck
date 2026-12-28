//! Where the window was last and how big, so that it opens there again. Kept in window.json beside the checklist.

use std::io;
use std::path::Path;

use eframe::egui::ViewportInfo;
use serde_json::{Value, json};

use crate::{state, system};

/// No screen is larger, so a size beyond it isn't one the window had.
const LARGEST: i32 = 32_000;

/// How big the window is inside its frame when it first opens, and at least, on a screen with this much room. Both are
/// lower on a small screen, as the footer with its buttons would be behind the taskbar.
pub(super) fn first_and_smallest(room: Option<[f32; 2]>) -> ([f32; 2], [f32; 2]) {
    // Beside the title bar.
    let height = room.map_or(f32::INFINITY, |[_, height]| (height - 40.0).max(400.0));
    ([560.0, height.min(700.0)], [460.0, height.min(520.0)])
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Place {
    /// The window's top left corner in pixels, which mean the same place whatever the scaling of each screen.
    pub(super) x: i32,
    pub(super) y: i32,
    /// The size inside the frame at a scaling of 100 %.
    width: i32,
    height: i32,
}

impl Place {
    /// The window's place now, or none while it is maximized or minimized, as it opens at its normal size again.
    pub(super) fn of(window: &ViewportInfo, pixels_per_point: f32, zoom: f32) -> Option<Place> {
        let resting = [window.maximized, window.minimized, window.fullscreen].contains(&Some(true));
        let (outer, inner) = (window.outer_rect?, window.inner_rect?);
        (!resting).then(|| Place {
            x: (outer.min.x * pixels_per_point).round() as i32,
            y: (outer.min.y * pixels_per_point).round() as i32,
            width: (inner.width() * zoom).round() as i32,
            height: (inner.height() * zoom).round() as i32,
        })
    }

    pub(super) fn size(self) -> [f32; 2] {
        [self.width as f32, self.height as f32]
    }

    /// Whether the middle of the title bar is on a screen, to move the window by. Its screen may have been unplugged.
    pub(super) fn within_reach(&self) -> bool {
        let quarter = self.width / 4;
        let left = self.x.saturating_add(quarter);
        system::on_a_screen(left, self.y.saturating_add(8), left.saturating_add(2 * quarter), self.y.saturating_add(24))
    }

    /// The place last saved. Without one, or with one that makes no sense, the window opens in the middle.
    pub(super) fn load(file: &Path) -> Option<Place> {
        let saved: Value = serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
        let number = |key: &str| i32::try_from(saved.get(key)?.as_i64()?).ok();
        let size = |key: &str| number(key).filter(|size| (1..=LARGEST).contains(size));
        Some(Place { x: number("x")?, y: number("y")?, width: size("width")?, height: size("height")? })
    }

    pub(super) fn save(self, file: &Path) -> io::Result<()> {
        let Place { x, y, width, height } = self;
        state::save_json(&json!({ "x": x, "y": y, "width": width, "height": height }), file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Rect, pos2, vec2};

    #[test]
    fn the_window_fits_above_the_taskbar() {
        let heights = |room: f32| {
            let (first, smallest) = first_and_smallest(Some([1920.0, room]));
            assert_eq!([first[0], smallest[0]], [560.0, 460.0]);
            [first[1], smallest[1]]
        };
        assert_eq!(heights(1040.0), [700.0, 520.0]);
        assert_eq!(heights(672.0), [632.0, 520.0]);
        // 1080 lines at 200 %, and 768 at 150 %.
        assert_eq!(heights(492.0), [452.0, 452.0]);
        assert_eq!(heights(464.0), [424.0, 424.0]);
        // Lower than this, there would be nothing left to scroll in.
        assert_eq!(heights(400.0), [400.0, 400.0]);
        assert_eq!(first_and_smallest(None), ([560.0, 700.0], [460.0, 520.0]));
    }

    #[test]
    fn the_window_opens_where_it_was() {
        let folder = std::env::temp_dir().join(format!("update-check-test-place-{}", state::new_id()));
        let file = folder.join("window.json");
        assert_eq!(Place::load(&file), None);
        let place = Place { x: -1900, y: 40, width: 560, height: 700 };
        place.save(&file).unwrap();
        assert_eq!(Place::load(&file), Some(place));
        assert_eq!(place.size(), [560.0, 700.0]);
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
        assert_eq!(Place::of(&window, 1.5, 1.0), Some(Place { x: 150, y: 30, width: 560, height: 700 }));
        window.maximized = Some(true);
        assert_eq!(Place::of(&window, 1.5, 1.0), None);
        // Windows gives no place for a minimized window.
        assert_eq!(Place::of(&ViewportInfo::default(), 1.5, 1.0), None);
    }

    #[test]
    fn a_place_on_a_screen_that_is_gone_is_out_of_reach() {
        for (x, y) in [(-30_000, 40), (40, -30_000), (i32::MAX, i32::MAX), (i32::MIN, i32::MIN)] {
            assert!(!Place { x, y, width: 560, height: 700 }.within_reach(), "{x}, {y}");
        }
    }
}
