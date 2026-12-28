//! The window's look: its colors in light and dark mode, its fonts, and the few widgets it draws itself so they
//! look like Windows 11 rather than like egui's defaults.

use std::sync::Arc;

use chrono::{Datelike, NaiveDate};
use eframe::egui;
use egui::epaint::PathStroke;
use egui::{
    Align2, Color32, Context, CornerRadius, CursorIcon, FontData, FontDefinitions, FontFamily, FontId, Frame, Id,
    Margin, Rect, Response, RichText, Role, Sense, Shadow, Stroke, StrokeKind, Style, TextStyle, Theme, Ui, Vec2,
    WidgetInfo, pos2, vec2,
};

use crate::{system, system_fonts};

#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub bg: Color32,
    pub card: Color32,
    pub card_done: Color32,
    pub border: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub accent: Color32,
    pub accent_hover: Color32,
    pub accent_soft: Color32,
    /// Behind a button that stands out in a list, and its text.
    pub accent_tint: Color32,
    pub accent_text: Color32,
    pub success: Color32,
    /// Darker than `success` in light mode, so small text keeps enough contrast on white.
    pub success_text: Color32,
    pub subtle: Color32,
    pub subtle_hover: Color32,
    pub selected: Color32,
    pub danger: Color32,
    pub danger_text: Color32,
    pub danger_hover: Color32,
    pub danger_soft: Color32,
}

const fn hex(rgb: u32) -> Color32 {
    Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

pub const LIGHT: Palette = Palette {
    bg: hex(0xF3F4F6),
    card: hex(0xFFFFFF),
    card_done: hex(0xF9FAFB),
    border: hex(0xE5E7EB),
    text: hex(0x111827),
    muted: hex(0x646B78),
    accent: hex(0x2563EB),
    accent_hover: hex(0x1D4ED8),
    accent_soft: hex(0xBFDBFE),
    accent_tint: hex(0xDBEAFE),
    accent_text: hex(0x1D4ED8),
    success: hex(0x16A34A),
    success_text: hex(0x15803D),
    subtle: hex(0xE5E7EB),
    subtle_hover: hex(0xD1D5DB),
    selected: hex(0xFFFFFF),
    danger: hex(0xDC2626),
    danger_text: hex(0xC81E1E),
    danger_hover: hex(0xB91C1C),
    danger_soft: hex(0xFEF2F2),
};

pub const DARK: Palette = Palette {
    bg: hex(0x111318),
    card: hex(0x1B1E24),
    card_done: hex(0x16181D),
    border: hex(0x2A2E36),
    text: hex(0xF3F4F6),
    muted: hex(0x9CA3AF),
    accent: hex(0x3B82F6),
    accent_hover: hex(0x2563EB),
    accent_soft: hex(0x1E3A8A),
    accent_tint: hex(0x1D3461),
    accent_text: hex(0xBFDBFE),
    success: hex(0x22C55E),
    success_text: hex(0x22C55E),
    subtle: hex(0x262A31),
    subtle_hover: hex(0x323741),
    selected: hex(0x3A3F48),
    danger: hex(0xEF4444),
    danger_text: hex(0xF87171),
    danger_hover: hex(0xDC2626),
    danger_soft: hex(0x2A1416),
};

pub fn palette(ctx: &Context) -> &'static Palette {
    match ctx.theme() {
        Theme::Dark => &DARK,
        Theme::Light => &LIGHT,
    }
}

const BOLD: &str = "bold";

pub fn regular(size: f32) -> FontId {
    FontId::proportional(size)
}

pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(BOLD.into()))
}

/// Segoe UI, the font of Windows itself, with egui's own fonts behind it for anything it lacks. Read from the
/// Windows folder rather than built in: it is on every PC this app runs on, and that keeps the .exe small.
fn fonts() -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    let folder = system::windows_dir().join("Fonts");
    let mut load = |key: &str, files: &[&str]| {
        let data = files.iter().find_map(|file| std::fs::read(folder.join(file)).ok())?;
        fonts.font_data.insert(key.to_owned(), Arc::new(FontData::from_owned(data)));
        Some(key.to_owned())
    };
    let regular = load("segoe-ui", &["segoeui.ttf"]);
    // Semibold, as Windows 11 sets its titles, or bold where a PC has only that.
    let strong = load("segoe-ui-semibold", &["seguisb.ttf", "segoeuib.ttf"]);
    let mut proportional = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    if let Some(regular) = &regular {
        proportional.insert(0, regular.clone());
    }
    let mut heavy = proportional.clone();
    if let Some(strong) = strong {
        heavy.insert(0, strong);
    }
    fonts.families.insert(FontFamily::Proportional, proportional);
    fonts.families.insert(FontFamily::Name(BOLD.into()), heavy);
    fonts
}

/// Fonts and both themes' styles. The window then follows whichever theme is chosen.
pub fn install(ctx: &Context) {
    ctx.set_fonts(fonts());
    ctx.set_font_providers(system_fonts::providers());
    ctx.style_mut_of(Theme::Light, |style| apply(style, &LIGHT, false));
    ctx.style_mut_of(Theme::Dark, |style| apply(style, &DARK, true));
}

fn apply(style: &mut Style, p: &Palette, dark: bool) {
    style.visuals = if dark { egui::Visuals::dark() } else { egui::Visuals::light() };
    style.interaction.selectable_labels = false;
    style.interaction.tooltip_delay = 0.4;
    style.text_styles = [
        (TextStyle::Small, regular(11.0)),
        (TextStyle::Body, regular(13.0)),
        (TextStyle::Button, regular(13.0)),
        (TextStyle::Heading, bold(20.0)),
        (TextStyle::Monospace, FontId::monospace(12.0)),
    ]
    .into();
    let spacing = &mut style.spacing;
    spacing.item_spacing = vec2(8.0, 6.0);
    spacing.button_padding = vec2(12.0, 7.0);
    spacing.interact_size = vec2(40.0, 34.0);
    spacing.combo_height = 320.0;
    spacing.scroll = egui::style::ScrollStyle::thin();
    spacing.scroll.floating = true;

    let visuals = &mut style.visuals;
    visuals.override_text_color = Some(p.text);
    visuals.panel_fill = p.bg;
    visuals.window_fill = p.card;
    visuals.window_stroke = Stroke::new(1.0, p.border);
    visuals.window_corner_radius = CornerRadius::same(12);
    visuals.window_shadow =
        Shadow { offset: [0, 8], blur: 28, spread: 0, color: Color32::from_black_alpha(if dark { 110 } else { 40 }) };
    visuals.popup_shadow =
        Shadow { offset: [0, 4], blur: 14, spread: 0, color: Color32::from_black_alpha(if dark { 90 } else { 30 }) };
    visuals.menu_corner_radius = CornerRadius::same(8);
    visuals.extreme_bg_color = p.bg;
    visuals.text_edit_bg_color = Some(p.bg);
    visuals.faint_bg_color = p.card_done;
    visuals.hyperlink_color = p.accent;
    visuals.selection.bg_fill = p.accent_soft;
    visuals.selection.stroke = Stroke::new(1.0, p.accent);
    let radius = CornerRadius::same(8);
    let widgets = &mut visuals.widgets;
    widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
    widgets.noninteractive.fg_stroke = Stroke::new(1.0, p.text);
    widgets.noninteractive.corner_radius = radius;
    for (state, fill) in [
        (&mut widgets.inactive, p.subtle),
        (&mut widgets.hovered, p.subtle_hover),
        (&mut widgets.active, p.subtle_hover),
        (&mut widgets.open, p.subtle_hover),
    ] {
        state.bg_fill = fill;
        state.weak_bg_fill = fill;
        state.bg_stroke = Stroke::new(1.0, p.border);
        state.fg_stroke = Stroke::new(1.5, p.text);
        state.corner_radius = radius;
        state.expansion = 0.0;
    }
    widgets.hovered.bg_stroke = Stroke::new(1.0, p.muted);
    widgets.active.bg_stroke = Stroke::new(1.0, p.accent);
}

// --- Containers ---------------------------------------------------------------------------------------------

pub fn card(p: &Palette) -> Frame {
    Frame::new()
        .fill(p.card)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::same(16))
}

/// A section's title above its cards: small capitals in the muted color.
pub fn section(ui: &mut Ui, text: &str, top: f32) {
    let p = palette(ui.ctx());
    ui.add_space(top);
    ui.label(RichText::new(text.to_uppercase()).font(bold(11.0)).color(p.muted).extra_letter_spacing(0.6));
    ui.add_space(2.0);
}

pub fn text(ui: &mut Ui, text: impl Into<String>, font: FontId, color: Color32) -> Response {
    ui.add(egui::Label::new(RichText::new(text.into()).font(font).color(color)).wrap())
}

// --- Buttons ------------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    /// What the page is for, in the accent color.
    Primary,
    /// The one in a list that has something waiting.
    Next,
    /// Does something itself.
    Secondary,
    /// Only opens, copies or sets something aside: no more than its text until the pointer is on it.
    Quiet,
    /// Something that can't be undone, in red.
    Danger,
}

/// The room left and right of a button's text.
pub const BUTTON_PAD: f32 = 12.0;
pub const BUTTON_HEIGHT: f32 = 28.0;

fn button_font(look: Look) -> FontId {
    match look {
        Look::Secondary | Look::Quiet => regular(13.0),
        Look::Primary | Look::Next | Look::Danger => bold(13.0),
    }
}

/// How big a button with this text is.
pub fn button_size(ui: &Ui, text: &str, look: Look) -> Vec2 {
    let width = ui.painter().layout_no_wrap(text.to_owned(), button_font(look), Color32::WHITE).size().x;
    vec2(width + 2.0 * BUTTON_PAD, BUTTON_HEIGHT)
}

pub fn button(ui: &mut Ui, text: &str, look: Look) -> Response {
    button_with(ui, text, look, true)
}

pub fn button_with(ui: &mut Ui, text: &str, look: Look, enabled: bool) -> Response {
    let size = button_size(ui, text, look);
    let enabled = enabled && ui.is_enabled();
    let (rect, response) = ui.allocate_exact_size(size, if enabled { Sense::click() } else { Sense::hover() });
    response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, text));
    paint_button(ui, rect, &response, text, look, enabled);
    finish(response, enabled)
}

/// A button at a place of the caller's choosing, such as centered on a card's height.
pub fn button_at(ui: &mut Ui, rect: Rect, id: Id, text: &str, look: Look, enabled: bool) -> Response {
    named_button(ui, rect, id, text, || text.to_owned(), look, enabled)
}

/// A button in a row about something. The window shows only its text, but a screen reader comes to it without the row
/// around it, so there its name also says what it is for.
pub fn named_button(
    ui: &mut Ui,
    rect: Rect,
    id: Id,
    text: &str,
    name: impl Fn() -> String,
    look: Look,
    enabled: bool,
) -> Response {
    let enabled = enabled && ui.is_enabled();
    let response = ui.interact(rect, id, if enabled { Sense::click() } else { Sense::hover() });
    response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, name()));
    paint_button(ui, rect, &response, text, look, enabled);
    finish(response, enabled)
}

/// What a screen reader says of a row: its title, then the text that stands below or beside it, if there is one.
pub fn spoken(title: &str, text: &str) -> String {
    if text.is_empty() { title.to_owned() } else { format!("{title}: {text}") }
}

fn finish(response: Response, enabled: bool) -> Response {
    if enabled { response.on_hover_cursor(CursorIcon::PointingHand) } else { response }
}

fn paint_button(ui: &Ui, rect: Rect, response: &Response, text: &str, look: Look, enabled: bool) {
    keep_in_view(response);
    if !ui.is_rect_visible(rect) {
        return;
    }
    let p = palette(ui.ctx());
    let hot = enabled && (response.hovered() || response.is_pointer_button_down_on());
    let (fill, color) = match look {
        Look::Primary => (if hot { p.accent_hover } else { p.accent }, Color32::WHITE),
        Look::Next => (if hot { p.accent_soft } else { p.accent_tint }, p.accent_text),
        Look::Secondary => (if hot { p.subtle_hover } else { p.subtle }, p.text),
        Look::Quiet if hot => (p.subtle, p.text),
        Look::Quiet => (Color32::TRANSPARENT, p.muted),
        Look::Danger => (if hot { p.danger_hover } else { p.danger }, Color32::WHITE),
    };
    let (fill, color) = match look {
        _ if enabled => (fill, color),
        // A paler blue or red would still look like the thing to press.
        Look::Primary | Look::Danger => (p.subtle, p.muted),
        _ => (fill.gamma_multiply(0.5), color.gamma_multiply(0.5)),
    };
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(6), fill);
    focus_ring(ui, rect, response, 6);
    let galley = painter.layout_no_wrap(text.to_owned(), button_font(look), color);
    painter.galley(rect.center() - galley.size() / 2.0, galley, color);
}

/// The ring around whatever the keyboard is on, as Windows draws it.
pub fn focus_ring(ui: &Ui, rect: Rect, response: &Response, radius: u8) {
    if response.has_focus() {
        let p = palette(ui.ctx());
        ui.painter().rect_stroke(
            rect.expand(2.0),
            CornerRadius::same(radius + 2),
            Stroke::new(2.0, p.text),
            StrokeKind::Outside,
        );
    }
}

/// Scrolls to a control the keyboard has just moved to, as egui itself doesn't. A control under the pointer stays where
/// it is.
pub fn keep_in_view(response: &Response) {
    if response.gained_focus() && !response.clicked() && !response.is_pointer_button_down_on() {
        response.scroll_to_me(None);
    }
}

// --- Check boxes, switches and choices ----------------------------------------------------------------------

pub const CHECK_SIZE: f32 = 18.0;

/// The box itself, in `fill` when ticked.
pub fn paint_check(ui: &Ui, rect: Rect, checked: bool, hovered: bool, fill: Color32) {
    let p = palette(ui.ctx());
    let painter = ui.painter();
    let radius = CornerRadius::same(5);
    if checked {
        painter.rect_filled(rect, radius, fill);
        let at = |x: f32, y: f32| pos2(rect.left() + rect.width() * x, rect.top() + rect.height() * y);
        painter.line(vec![at(0.27, 0.52), at(0.43, 0.68), at(0.74, 0.34)], PathStroke::new(1.8, Color32::WHITE));
    } else {
        painter.rect_stroke(
            rect.shrink(0.5),
            radius,
            Stroke::new(1.25, if hovered { p.text } else { p.muted }),
            StrokeKind::Inside,
        );
    }
}

/// A check box with its text beside it, the whole row clickable. Returns whether it was clicked.
pub fn check_row(ui: &mut Ui, checked: &mut bool, text: &str, note: &str) -> Response {
    let width = ui.available_width();
    let (title, note) = check_texts(ui, text, note, width);
    let height = check_texts_height(&title, note.as_ref()).max(CHECK_SIZE);
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    paint_check_row(ui, rect, rect.top(), response, checked, text, title, note)
}

/// A check row with a button at its right end that does something else with the item, such as setting it
/// aside. The row is clickable up to the button. Returns the row's response, then the button's.
pub fn check_row_with_button(
    ui: &mut Ui,
    checked: &mut bool,
    text: &str,
    note: &str,
    id: Id,
    button: &str,
) -> (Response, Response) {
    let size = button_size(ui, button, Look::Quiet);
    let width = ui.available_width();
    let (title, note) = check_texts(ui, text, note, width - size.x - 16.0);
    let texts_height = check_texts_height(&title, note.as_ref());
    let (rect, _) = ui.allocate_exact_size(vec2(width, texts_height.max(CHECK_SIZE).max(size.y)), Sense::hover());
    let row = Rect::from_min_max(rect.min, pos2(rect.right() - size.x - 16.0, rect.bottom()));
    let response = ui.interact(row, id.with("row"), Sense::click());
    let top = rect.center().y - texts_height / 2.0;
    let response = paint_check_row(ui, row, top, response, checked, text, title, note);
    let place = Rect::from_min_size(pos2(rect.right() - size.x, rect.center().y - size.y / 2.0), size);
    (response, named_button(ui, place, id, button, || spoken(button, text), Look::Quiet, true))
}

/// A check row's text and note, laid out beside the box in a row `width` wide.
fn check_texts(ui: &Ui, text: &str, note: &str, width: f32) -> (Arc<egui::Galley>, Option<Arc<egui::Galley>>) {
    let p = palette(ui.ctx());
    let width = (width - CHECK_SIZE - 12.0).max(80.0);
    let title = ui.painter().layout(text.to_owned(), regular(13.0), p.text, width);
    let note = (!note.is_empty()).then(|| ui.painter().layout(note.to_owned(), regular(12.0), p.muted, width));
    (title, note)
}

fn check_texts_height(title: &egui::Galley, note: Option<&Arc<egui::Galley>>) -> f32 {
    title.size().y + note.map_or(0.0, |note| note.size().y + 1.0)
}

/// Toggles a check row when it was clicked and paints it, its text starting at `top`.
#[allow(clippy::too_many_arguments)]
fn paint_check_row(
    ui: &Ui,
    rect: Rect,
    top: f32,
    response: Response,
    checked: &mut bool,
    text: &str,
    title: Arc<egui::Galley>,
    note: Option<Arc<egui::Galley>>,
) -> Response {
    let p = palette(ui.ctx());
    keep_in_view(&response);
    if response.clicked() {
        *checked = !*checked;
    }
    response.widget_info(|| {
        let name = spoken(text, note.as_ref().map_or("", |note| note.text()));
        WidgetInfo::selected(Role::CheckBox, ui.is_enabled(), *checked, name)
    });
    if ui.is_rect_visible(rect) {
        let first_line = title.rows.first().map_or(CHECK_SIZE, |row| row.height());
        let check =
            Rect::from_min_size(pos2(rect.left(), top + (first_line - CHECK_SIZE) / 2.0), Vec2::splat(CHECK_SIZE));
        paint_check(ui, check, *checked, response.hovered(), p.accent);
        focus_ring(ui, check, &response, 6);
        let left = rect.left() + CHECK_SIZE + 12.0;
        let title_height = title.size().y;
        ui.painter().galley(pos2(left, top), title, p.text);
        if let Some(note) = note {
            ui.painter().galley(pos2(left, top + title_height + 1.0), note, p.muted);
        }
    }
    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// One of several to pick, its circle filled if it is the one picked. A note stands at its right end.
pub fn choice_row(ui: &mut Ui, id: Id, chosen: bool, text: &str, note: &str) -> Response {
    const HEIGHT: f32 = 34.0;
    const PADDING: f32 = 8.0;
    const CIRCLE: f32 = 7.0;
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), HEIGHT), Sense::hover());
    let response = ui.interact(rect, id, Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::RadioButton, ui.is_enabled(), chosen, spoken(text, note)));
    keep_in_view(&response);
    if ui.is_rect_visible(rect) {
        let p = palette(ui.ctx());
        let hot = response.hovered() || response.is_pointer_button_down_on();
        let painter = ui.painter();
        if chosen {
            painter.rect_filled(rect, CornerRadius::same(8), p.accent_tint);
        } else if hot {
            painter.rect_filled(rect, CornerRadius::same(8), p.subtle);
        }
        let circle = pos2(rect.left() + PADDING + CIRCLE, rect.center().y);
        let color = if chosen {
            p.accent
        } else if hot {
            p.text
        } else {
            p.muted
        };
        painter.circle_stroke(circle, CIRCLE - 0.75, Stroke::new(1.5, color));
        if chosen {
            painter.circle_filled(circle, 3.5, color);
        }
        let left = circle.x + CIRCLE + 10.0;
        focus_ring(ui, rect, &response, 8);
        // The muted color is too faint on the tint.
        let note_color = if chosen { p.text } else { p.muted };
        let note = painter.layout_no_wrap(note.to_owned(), regular(12.0), note_color);
        let room = rect.right() - PADDING - left - if note.is_empty() { 0.0 } else { note.size().x + 16.0 };
        let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), regular(13.0), p.text);
        job.wrap = egui::text::TextWrapping::truncate_at_width(room);
        let name = painter.layout_job(job);
        let at = |galley: &egui::Galley, x: f32| pos2(x, rect.center().y - galley.size().y / 2.0);
        painter.galley(at(&name, left), name, p.text);
        painter.galley(at(&note, rect.right() - PADDING - note.size().x), note, note_color);
    }
    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// An on/off switch. `label` is what a screen reader says.
pub fn switch(ui: &mut Ui, on: bool, label: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(40.0, 22.0), Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::Switch, ui.is_enabled(), on, label));
    keep_in_view(&response);
    if ui.is_rect_visible(rect) {
        let p = palette(ui.ctx());
        let t = ui.ctx().animate_bool_responsive(response.id, on);
        let painter = ui.painter();
        let radius = CornerRadius::same(11);
        painter.rect_filled(rect, radius, p.subtle.lerp_to_gamma(p.accent, t));
        if t < 1.0 {
            let edge = if response.hovered() { p.text } else { p.muted };
            painter.rect_stroke(rect, radius, Stroke::new(1.0, edge.gamma_multiply(1.0 - t)), StrokeKind::Inside);
        }
        let x = egui::lerp((rect.left() + 11.0)..=(rect.right() - 11.0), t);
        let knob = p.muted.lerp_to_gamma(Color32::WHITE, t);
        painter.circle_filled(pos2(x, rect.center().y), 6.0 + t, knob);
        focus_ring(ui, rect, &response, 11);
    }
    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// A row of choices of which one is picked, such as the tabs. Returns the one clicked, if it isn't picked yet.
pub fn segmented(ui: &mut Ui, id: Id, options: &[&str], picked: usize) -> Option<usize> {
    let p = palette(ui.ctx());
    let height = 28.0;
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let painter = ui.painter().clone();
    painter.rect_filled(rect, CornerRadius::same(8), p.subtle);
    // Measured in bold, so nothing moves when another one is picked.
    let texts: Vec<f32> = options
        .iter()
        .map(|option| painter.layout_no_wrap((*option).to_owned(), bold(13.0), p.text).size().x)
        .collect();
    let mut clicked = None;
    let mut left = rect.left() + 2.0;
    for (index, (option, width)) in options.iter().zip(segment_widths(&texts, rect.width() - 4.0)).enumerate() {
        let segment = Rect::from_min_size(pos2(left, rect.top() + 2.0), vec2(width, height - 4.0));
        left += width;
        let response = ui.interact(segment, id.with(index), Sense::click());
        response.widget_info(|| WidgetInfo::selected(Role::Tab, ui.is_enabled(), index == picked, option));
        keep_in_view(&response);
        let chosen = index == picked;
        if chosen {
            painter.rect_filled(segment, CornerRadius::same(6), p.selected);
            painter.rect_stroke(segment, CornerRadius::same(6), Stroke::new(1.0, p.border), StrokeKind::Inside);
        } else if response.hovered() {
            painter.rect_filled(segment, CornerRadius::same(6), p.subtle_hover);
        }
        let font = if chosen { bold(13.0) } else { regular(13.0) };
        painter.text(segment.center(), Align2::CENTER_CENTER, option, font, if chosen { p.text } else { p.muted });
        focus_ring(ui, segment, &response, 6);
        if response.clicked() && !chosen {
            clicked = Some(index);
        }
        if !chosen {
            response.on_hover_cursor(CursorIcon::PointingHand);
        }
    }
    clicked
}

/// How wide the segments for texts this wide are: all the same, or, where that leaves too little room around the
/// longest, each as wide as its text with the same room around all of them.
fn segment_widths(texts: &[f32], width: f32) -> Vec<f32> {
    const ROOM: f32 = 16.0;
    let count = texts.len().max(1) as f32;
    let same = width / count;
    if texts.iter().all(|text| text + ROOM <= same) {
        return vec![same; texts.len()];
    }
    let spare = (width - texts.iter().sum::<f32>()) / count;
    texts.iter().map(|text| text + spare).collect()
}

/// A thin bar that fills up, as far as `fraction`.
pub fn progress(ui: &mut Ui, id: Id, fraction: f32, color: Color32) {
    let p = palette(ui.ctx());
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 4.0), Sense::hover());
    let shown = ui.ctx().animate_value_with_time(id, fraction.clamp(0.0, 1.0), 0.25);
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(2), p.subtle);
    if shown > 0.0 {
        let filled = Rect::from_min_size(rect.min, vec2((rect.width() * shown).max(8.0), rect.height()));
        painter.rect_filled(filled, CornerRadius::same(2), color);
    }
}

/// A one-line text field with a hint while it is empty.
pub fn text_field(ui: &mut Ui, text: &mut String, hint: &str) -> Response {
    let p = palette(ui.ctx());
    let response = ui.add(
        egui::TextEdit::singleline(text)
            .hint_text(RichText::new(hint).color(p.muted))
            .font(regular(13.0))
            .margin(vec2(10.0, 8.0))
            .desired_width(f32::INFINITY),
    );
    keep_in_view(&response);
    response
}

// --- Words for dates ----------------------------------------------------------------------------------------

/// 'Nov 3'.
pub fn day(date: NaiveDate) -> String {
    date.format("%b %-d").to_string()
}

/// 'Nov 3', or 'Nov 3, 2025' if that isn't this year.
pub fn on(date: NaiveDate, today: NaiveDate) -> String {
    if date.year() == today.year() { day(date) } else { format!("{}, {}", day(date), date.year()) }
}

/// 'today', 'yesterday', '5 days ago', '3 weeks ago' or '4 months ago'.
pub fn ago(date: NaiveDate, today: NaiveDate) -> String {
    match (today - date).num_days() {
        ..=0 => "today".to_owned(),
        1 => "yesterday".to_owned(),
        days @ 2..14 => format!("{days} days ago"),
        days @ 14..60 => format!("{} weeks ago", days / 7),
        days => format!("{} months ago", days / 30),
    }
}

/// 'Mon, Nov 3 at 09:00'.
pub fn when(date: NaiveDate, hour: u32) -> String {
    format!("{}, {} at {:02}:00", date.format("%a"), day(date), hour % 24)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(year: i32, month: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(year, month, day).unwrap()
    }

    /// One frame of a window 200 high in which `draw` fills a scrolled page: where the page is, and where on it the
    /// control with the focus.
    fn page_frame(
        ctx: &Context,
        at: f64,
        events: Vec<egui::Event>,
        draw: &mut dyn FnMut(&mut Ui) -> Vec<Response>,
    ) -> (Rect, Option<Rect>) {
        let window = Rect::from_min_size(pos2(0.0, 0.0), vec2(460.0, 200.0));
        let input = egui::RawInput { screen_rect: Some(window), time: Some(at), events, ..Default::default() };
        let mut seen = (window, None);
        let mut output = ctx.run_ui(input, |ui| {
            let scrolled = egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| draw(ui));
            let focused = scrolled.inner.iter().find(|response| response.has_focus());
            seen = (scrolled.inner_rect, focused.map(|response| response.rect));
        });
        output.textures_delta.clear();
        seen
    }

    #[test]
    fn the_page_follows_the_keyboard_to_every_control() {
        let ctx = Context::default();
        install(&ctx);
        let (mut checked, mut typed) = (false, String::new());
        // Every kind of control, each too far from the next for both to be in the window.
        let mut draw = |ui: &mut Ui| {
            let mut all = Vec::new();
            all.push(button(ui, "Open", Look::Primary));
            ui.add_space(300.0);
            all.push(check_row(ui, &mut checked, "Check", "A note"));
            ui.add_space(300.0);
            let (row, beside) = check_row_with_button(ui, &mut checked, "App", "", Id::unique("app"), "Skip");
            all.extend([row, beside]);
            ui.add_space(300.0);
            all.push(choice_row(ui, Id::unique("choice"), false, "Choice", ""));
            ui.add_space(300.0);
            all.push(switch(ui, true, "Switch"));
            ui.add_space(300.0);
            all.push(text_field(ui, &mut typed, "Name"));
            ui.add_space(300.0);
            let segments = Id::unique("segments");
            segmented(ui, segments, &["One", "Two"], 0);
            all.extend([0, 1].map(|index| ui.ctx().read_response(segments.with(index)).unwrap()));
            ui.add_space(300.0);
            all
        };
        let mut time = 0.0;
        page_frame(&ctx, time, Vec::new(), &mut draw);
        for modifiers in [vec![egui::Modifiers::NONE; 9], vec![egui::Modifiers::SHIFT; 8]].concat() {
            let key = egui::Key::Tab;
            let tab = egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers };
            time += 0.1;
            page_frame(&ctx, time, vec![tab], &mut draw);
            // As long as the page takes to scroll there.
            for _ in 0..10 {
                time += 0.1;
                page_frame(&ctx, time, Vec::new(), &mut draw);
            }
            let (page, focused) = page_frame(&ctx, time, Vec::new(), &mut draw);
            let focused = focused.expect("something has the focus");
            assert!(page.contains_rect(focused), "{focused:?} in {page:?}");
        }
    }

    #[test]
    fn the_page_stays_under_a_click() {
        let ctx = Context::default();
        install(&ctx);
        let mut typed = String::new();
        // The field is cut off by the window's lower edge.
        let mut draw = |ui: &mut Ui| {
            ui.add_space(185.0);
            let field = text_field(ui, &mut typed, "Name");
            ui.add_space(300.0);
            vec![field]
        };
        let pos = pos2(100.0, 195.0);
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        page_frame(&ctx, 0.0, vec![egui::Event::PointerMoved(pos)], &mut draw);
        page_frame(&ctx, 0.1, vec![button(true)], &mut draw);
        let clicked = page_frame(&ctx, 0.2, vec![button(false)], &mut draw).1.expect("the field has the focus");
        assert!(clicked.bottom() > 200.0, "{clicked:?}");
        for at in [0.3, 0.6, 0.9] {
            assert_eq!(page_frame(&ctx, at, Vec::new(), &mut draw).1, Some(clicked));
        }
    }

    #[test]
    fn a_long_segment_gets_the_room_it_needs() {
        assert_eq!(segment_widths(&[40.0, 60.0], 200.0), [100.0, 100.0]);
        assert_eq!(segment_widths(&[40.0, 100.0], 200.0), [70.0, 130.0]);
    }

    #[test]
    fn dates_read_naturally() {
        let today = date(2026, 11, 8);
        assert_eq!(day(date(2026, 11, 3)), "Nov 3");
        assert_eq!(on(date(2026, 11, 3), today), "Nov 3");
        assert_eq!(on(date(2025, 12, 30), today), "Dec 30, 2025");
        assert_eq!(when(date(2026, 11, 9), 9), "Mon, Nov 9 at 09:00");
    }

    #[test]
    fn ago_rounds_down_to_the_larger_unit() {
        let today = date(2026, 11, 8);
        let back = |days: i64| ago(today - chrono::Duration::days(days), today);
        assert_eq!(ago(today + chrono::Duration::days(1), today), "today");
        assert_eq!(back(0), "today");
        assert_eq!(back(1), "yesterday");
        assert_eq!(back(13), "13 days ago");
        assert_eq!(back(14), "2 weeks ago");
        assert_eq!(back(59), "8 weeks ago");
        assert_eq!(back(60), "2 months ago");
        assert_eq!(back(400), "13 months ago");
    }

    #[test]
    fn both_themes_keep_text_readable() {
        // WCAG's 4.5:1 for body text, on the cards and on the window's background.
        for p in [&LIGHT, &DARK] {
            for background in [p.card, p.bg, p.card_done] {
                assert!(contrast(p.text, background) >= 7.0);
                assert!(contrast(p.muted, background) >= 4.5, "{:?} on {:?}", p.muted, background);
            }
            assert!(contrast(p.success_text, p.card) >= 4.5);
            for behind in [p.card, p.bg, p.danger_soft] {
                assert!(contrast(p.danger_text, behind) >= 4.5);
            }
            for behind in [p.accent_tint, p.accent_soft] {
                assert!(contrast(p.accent_text, behind) >= 4.5);
            }
            assert!(contrast(Color32::WHITE, p.accent) >= 3.0);
            assert!(contrast(Color32::WHITE, p.danger) >= 3.0);
        }
    }

    fn contrast(a: Color32, b: Color32) -> f32 {
        fn luminance(color: Color32) -> f32 {
            let channel = |c: u8| {
                let c = f32::from(c) / 255.0;
                if c <= 0.039_28 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
            };
            0.2126 * channel(color.r()) + 0.7152 * channel(color.g()) + 0.0722 * channel(color.b())
        }
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }
}
