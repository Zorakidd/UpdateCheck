//! Fonts of Windows for the scripts neither Segoe UI nor egui's own fonts have, such as Japanese or Hindi. A folder, a
//! device or an app can have such a name on any PC, and Windows' own texts are written in it where Windows is.

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use eframe::egui;
use egui::FontData;
use egui::epaint::text::{FallbackRequest, FontInsert, FontProvider};

use crate::{setup, system};

const JAPANESE: &str = "YuGothR.ttc";
const KOREAN: &str = "malgun.ttf";
const SIMPLIFIED: &str = "msyh.ttc";
const TRADITIONAL: &str = "msjh.ttc";
/// The most files there are to try for one character.
const MOST: usize = 4;

/// What is in a font file, or None if it isn't there.
type Font = Option<&'static [u8]>;

/// The files opened so far.
static OPENED: Mutex<Vec<(&str, Font)>> = Mutex::new(Vec::new());

/// The files for each character, the best one first. egui asks these one after another, and each only for a character
/// that no font has so far, so nothing is read on a PC that never shows one.
pub fn providers() -> Vec<Arc<dyn FontProvider>> {
    (0..MOST).map(|rank| Arc::new(Ranked(rank)) as Arc<dyn FontProvider>).collect()
}

/// Offers the file in this place of those for a character.
struct Ranked(usize);

impl FontProvider for Ranked {
    fn font_for(&self, request: &FallbackRequest<'_>) -> Option<FontInsert> {
        let files = files_for(request.cluster.chars().next()?, setup::ui_language);
        let file = *files.get(self.0)?;
        Some(FontInsert::new(file, FontData::from_static(opened(file)?), Vec::new()))
    }
}

/// The font files that may have a character, the best one first. Chinese, Japanese and Korean write many of the same
/// characters, each a little differently, so for those it depends on the `language` of Windows.
fn files_for(character: char, language: impl Fn() -> String) -> Vec<&'static str> {
    let first = match character {
        // Devanagari to Sinhala.
        '\u{900}'..='\u{dff}' => return vec!["Nirmala.ttc", "Nirmala.ttf"],
        // Thai and Lao, then Khmer.
        '\u{e00}'..='\u{eff}' | '\u{1780}'..='\u{17ff}' | '\u{19e0}'..='\u{19ff}' => return vec!["LeelawUI.ttf"],
        '\u{1000}'..='\u{109f}' => return vec!["mmrtext.ttf"],
        // Ethiopic.
        '\u{1200}'..='\u{139f}' => return vec!["ebrima.ttf"],
        // Hangul.
        '\u{1100}'..='\u{11ff}' | '\u{3130}'..='\u{318f}' | '\u{a960}'..='\u{a97f}' | '\u{ac00}'..='\u{d7ff}' => KOREAN,
        // Kana, also the narrow ones.
        '\u{3040}'..='\u{30ff}' | '\u{31f0}'..='\u{31ff}' | '\u{ff66}'..='\u{ff9f}' => JAPANESE,
        // Chinese characters, and the punctuation and wide letters all three use.
        '\u{2e80}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' | '\u{fe30}'..='\u{fe4f}' | '\u{ff00}'..='\u{ffef}' => {
            chinese_characters(&language())
        }
        '\u{20000}'..='\u{3ffff}' => chinese_characters(&language()),
        _ => return Vec::new(),
    };
    let mut files = vec![first];
    files.extend([SIMPLIFIED, TRADITIONAL, JAPANESE, KOREAN].into_iter().filter(|file| *file != first));
    files
}

/// The font that writes Chinese characters as readers of the `language` Windows is in, such as zh-TW, know them.
fn chinese_characters(language: &str) -> &'static str {
    let language = language.to_ascii_lowercase();
    match language.split('-').next() {
        Some("ja") => JAPANESE,
        Some("ko") => KOREAN,
        Some("zh") if ["hant", "tw", "hk", "mo"].iter().any(|part| language.split('-').any(|p| p == *part)) => {
            TRADITIONAL
        }
        _ => SIMPLIFIED,
    }
}

/// A file of the Windows fonts, opened once and kept: egui draws from it as long as the app runs.
fn opened(file: &'static str) -> Font {
    let mut opened = OPENED.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((_, bytes)) = opened.iter().find(|(name, _)| *name == file) {
        return *bytes;
    }
    let bytes = map(&system::windows_dir().join("Fonts").join(file));
    opened.push((file, bytes));
    bytes
}

/// A file as memory that Windows fills from it as it is read, and drops again when it needs the room: these fonts have
/// 10 to 20 MB, of which a few names need very little. Stays open until the app ends.
fn map(path: &Path) -> Font {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_DELETE, FILE_SHARE_READ};
    use windows_sys::Win32::System::Memory::{CreateFileMappingW, FILE_MAP_READ, MapViewOfFile, PAGE_READONLY};
    // Nobody may write to it, while Windows may still replace it.
    let sharing = FILE_SHARE_READ | FILE_SHARE_DELETE;
    let file = std::fs::File::options().read(true).share_mode(sharing).open(path).ok()?;
    let length = usize::try_from(file.metadata().ok()?.len()).ok()?;
    // SAFETY: The file is open, and without a size of its own the mapping has the file's.
    let mapping =
        unsafe { CreateFileMappingW(file.as_raw_handle(), std::ptr::null(), PAGE_READONLY, 0, 0, std::ptr::null()) };
    if mapping.is_null() {
        return None;
    }
    // SAFETY: `mapping` was just made and is closed once. The view keeps what it needs of it.
    let start = unsafe {
        let view = MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, 0);
        CloseHandle(mapping);
        view.Value.cast::<u8>()
    };
    if start.is_null() {
        return None;
    }
    // Left open, so the file can't be written to for as long as the view is there.
    std::mem::forget(file);
    // SAFETY: The view begins at `start`, has all `length` bytes of the file and is never taken away, and the file
    // stays open in a way that lets nobody change them.
    Some(unsafe { std::slice::from_raw_parts(start, length) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui;

    #[test]
    fn each_script_has_its_font() {
        let first = |text: &str, language: &str| {
            let files = files_for(text.chars().next().unwrap(), || language.to_owned());
            files.first().copied().unwrap_or_default()
        };
        // The script decides, whatever language Windows is in.
        for (text, file) in [
            ("ひらがな", JAPANESE),
            ("カタカナ", JAPANESE),
            ("ｶﾅ", JAPANESE),
            ("한국어", KOREAN),
            ("ไทย", "LeelawUI.ttf"),
            ("ລາວ", "LeelawUI.ttf"),
            ("ខ្មែរ", "LeelawUI.ttf"),
            ("हिन्दी", "Nirmala.ttc"),
            ("தமிழ்", "Nirmala.ttc"),
            ("မြန်မာ", "mmrtext.ttf"),
            ("አማርኛ", "ebrima.ttf"),
            // Segoe UI has these, or egui's own fonts do.
            ("Grüße", ""),
            ("Ω", ""),
            ("Русский", ""),
            ("العربية", ""),
            ("עברית", ""),
            ("✔", ""),
            ("😀", ""),
        ] {
            assert_eq!(first(text, "en-US"), file, "{text}");
            assert_eq!(first(text, "ja-JP"), file, "{text}");
        }
        // Chinese characters are written as where Windows' language is spoken.
        for (language, file) in [
            ("ja-JP", JAPANESE),
            ("ko-KR", KOREAN),
            ("zh-CN", SIMPLIFIED),
            ("zh-SG", SIMPLIFIED),
            ("zh-TW", TRADITIONAL),
            ("zh-HK", TRADITIONAL),
            ("zh-Hant-MO", TRADITIONAL),
            ("en-US", SIMPLIFIED),
            ("", SIMPLIFIED),
        ] {
            assert_eq!(first("漢字", language), file, "{language}");
            assert_eq!(first("。", language), file, "{language}");
            assert_eq!(first("𠮷", language), file, "{language}");
        }
        // One that lacks a character has the others behind it.
        let files = files_for('漢', || "ja".to_owned());
        assert_eq!(files, [JAPANESE, SIMPLIFIED, TRADITIONAL, KOREAN]);
        assert_eq!(files.len(), MOST);
    }

    #[test]
    fn a_missing_font_is_no_trouble() {
        let dir = crate::state::tests::temp_dir("fonts");
        assert!(map(&dir.join("none.ttf")).is_none());
        std::fs::write(dir.join("empty.ttf"), b"").unwrap();
        assert!(map(&dir.join("empty.ttf")).is_none());
        assert_eq!(opened("no such font.ttf"), None);
    }

    #[test]
    fn text_in_other_scripts_is_drawn_and_latin_text_reads_no_font() {
        let ctx = egui::Context::default();
        ui::install(&ctx);
        // Neither font of the app has a character drawn as a box: egui panics instead.
        ctx.set_missing_glyph_policy(egui::epaint::text::MissingGlyphPolicy::Panic);
        let show = |text: &str| {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                for font in [ui::regular(13.0), ui::bold(13.0)] {
                    ui::text(ui, text, font, egui::Color32::BLACK);
                }
            });
            output.textures_delta.clear();
        };
        show("Grüße, Ελλάδα, Привет \u{2190} \u{2191} \u{2026} \u{b7}");
        assert!(ctx.fonts(|fonts| fonts.discovered_fonts().is_empty()));
        // Windows Server and trimmed-down installations can lack some.
        for (text, files) in [
            ("ユーザー 写真", &[JAPANESE][..]),
            ("사진", &[KOREAN]),
            ("รูปภาพ", &["LeelawUI.ttf"]),
            ("तस्वीरें", &["Nirmala.ttc", "Nirmala.ttf"]),
        ] {
            if files.iter().any(|file| opened(file).is_some()) {
                show(text);
            }
        }
    }
}
