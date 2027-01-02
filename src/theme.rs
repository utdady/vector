//! Vector UI: theme tokens, fonts and custom widgets (matches the Plot look).
//! Targets egui/eframe 0.32 and egui_plot 0.33. Not compiled here: if you pin a
//! different egui version, expect small API tweaks (plot item names, TextEdit layouter).
//!
//! Window setup in main.rs:
//!   let options = eframe::NativeOptions {
//!       viewport: egui::ViewportBuilder::default()
//!           .with_inner_size([1180.0, 700.0])
//!           .with_min_inner_size(app::FULL_MIN)
//!           .with_decorations(false), // custom 36px titlebar (see drag_region)
//!       ..Default::default()
//!   };
//! Call theme::apply_theme(&cc.egui_ctx) once in the eframe creator closure.

use std::sync::Arc;

use egui::{
    vec2, Align, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Layout, Margin, Rect, RichText,
    Sense, Shadow, Shape, Stroke, StrokeKind, TextStyle, Ui, UiBuilder, Visuals,
};

// ---------- Tokens (Plot: graphite surfaces, lime accent) ----------
pub const SIDEBAR: Color32 = Color32::from_rgb(0x0E, 0x11, 0x10);
pub const LIST_BG: Color32 = Color32::from_rgb(0x12, 0x15, 0x14);
pub const CANVAS: Color32 = Color32::from_rgb(0x14, 0x18, 0x16);
pub const ELEVATED: Color32 = Color32::from_rgb(0x1D, 0x20, 0x1E);
pub const KEY_BG: Color32 = Color32::from_rgb(0x1D, 0x20, 0x1E);
pub const HAIRLINE: Color32 = Color32::from_rgb(0x2A, 0x2F, 0x2C);
pub const KEY_BORDER: Color32 = Color32::from_rgb(0x3D, 0x45, 0x3F);
pub const BORDER_STRONG: Color32 = Color32::from_rgb(0x3D, 0x45, 0x3F);
pub const TEXT: Color32 = Color32::from_rgb(0xF3, 0xF4, 0xF6);
pub const TEXT_2: Color32 = Color32::from_rgb(0xA7, 0xAD, 0xA8);
pub const MUTED: Color32 = Color32::from_rgb(0x8B, 0x92, 0x8C); // passes 4.5:1 on CANVAS
pub const ACCENT: Color32 = Color32::from_rgb(0xC8, 0xF0, 0x4B); // fills, rings, checks
pub const ACCENT_TEXT: Color32 = Color32::from_rgb(0xC8, 0xF0, 0x4B); // accent as small text
pub const ON_ACCENT: Color32 = Color32::from_rgb(0x0E, 0x11, 0x10); // text/check on lime fills
pub const DANGER: Color32 = Color32::from_rgb(0xFF, 0x7A, 0x66); // errors, overdue, destructive hover
pub const AMBER: Color32 = Color32::from_rgb(0xE8, 0xB0, 0x4A); // priority
pub const TEAL: Color32 = Color32::from_rgb(0x4F, 0xC3, 0xB5); // quick-add dates

// ---------- Fonts ----------
// Put Inter-*.ttf, SpaceGrotesk-wght.ttf and JetBrainsMono-Regular.ttf in assets/fonts/.
/// Proportional Medium weight (buttons). Falls back to Regular if glyphs are missing.
pub fn medium() -> FontFamily {
    FontFamily::Name("medium".into())
}

/// Space Grotesk for headings, matching the product site.
pub fn display() -> FontFamily {
    FontFamily::Name("display".into())
}

pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    fonts
        .font_data
        .insert("inter".into(), Arc::new(FontData::from_static(include_bytes!("../assets/fonts/Inter-Regular.ttf"))));
    fonts.font_data.insert(
        "inter_medium".into(),
        Arc::new(FontData::from_static(include_bytes!("../assets/fonts/Inter-Medium.ttf"))),
    );
    fonts.font_data.insert(
        "space_grotesk".into(),
        Arc::new(FontData::from_static(include_bytes!("../assets/fonts/SpaceGrotesk-wght.ttf"))),
    );
    fonts.font_data.insert(
        "jbmono".into(),
        Arc::new(FontData::from_static(include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf"))),
    );
    fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "inter".into());
    fonts.families.insert(medium(), vec!["inter_medium".into(), "inter".into()]);
    fonts.families.insert(display(), vec!["space_grotesk".into(), "inter_medium".into(), "inter".into()]);
    fonts.families.entry(FontFamily::Monospace).or_default().insert(0, "jbmono".into());
    ctx.set_fonts(fonts);
}

// ---------- Theme ----------
pub fn apply_theme(ctx: &egui::Context) {
    install_fonts(ctx);
    let mut s = (*ctx.style()).clone();

    s.spacing.item_spacing = vec2(10.0, 8.0);
    s.spacing.button_padding = vec2(12.0, 6.0);
    s.spacing.window_margin = Margin::same(16);
    s.spacing.interact_size.y = 28.0;

    s.text_styles = [
        (TextStyle::Heading, FontId::new(26.0, display())),
        (TextStyle::Body, FontId::new(14.0, FontFamily::Proportional)),
        (TextStyle::Button, FontId::new(13.0, medium())),
        (TextStyle::Small, FontId::new(12.0, FontFamily::Proportional)),
        (TextStyle::Monospace, FontId::new(12.0, FontFamily::Monospace)),
    ]
    .into();

    let mut v = Visuals::dark();
    v.panel_fill = CANVAS;
    v.window_fill = ELEVATED;
    v.extreme_bg_color = SIDEBAR; // text inputs
    v.faint_bg_color = ELEVATED;
    v.hyperlink_color = ACCENT_TEXT;
    v.window_corner_radius = CornerRadius::same(12);
    v.window_stroke = Stroke::new(1.0_f32, KEY_BORDER);
    v.window_shadow = Shadow { offset: [0, 12], blur: 32, spread: 0, color: Color32::from_black_alpha(140) };
    v.popup_shadow = Shadow { offset: [0, 8], blur: 24, spread: 0, color: Color32::from_black_alpha(110) };

    let hair = Stroke::new(1.0_f32, HAIRLINE);
    v.widgets.noninteractive.bg_stroke = hair;
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT); // default label color
    v.widgets.inactive.bg_fill = KEY_BG;
    v.widgets.inactive.weak_bg_fill = KEY_BG;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, KEY_BORDER);
    v.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT_2);
    v.widgets.hovered.bg_fill = Color32::from_rgb(0x25, 0x2A, 0x27);
    v.widgets.hovered.weak_bg_fill = Color32::from_rgb(0x25, 0x2A, 0x27);
    v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, BORDER_STRONG);
    v.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, TEXT);
    v.widgets.active.bg_fill = Color32::from_rgb(0x2C, 0x32, 0x2E);
    v.widgets.active.weak_bg_fill = Color32::from_rgb(0x2C, 0x32, 0x2E);
    v.widgets.active.bg_stroke = Stroke::new(1.5_f32, ACCENT);
    v.widgets.active.fg_stroke = Stroke::new(1.0_f32, TEXT);
    let r = CornerRadius::same(6);
    for w in [&mut v.widgets.noninteractive, &mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active] {
        w.corner_radius = r;
    }
    // egui 0.32 blends transparent fills more darkly; 115 keeps the old selected-chip look.
    v.selection.bg_fill = Color32::from_rgba_unmultiplied(0xC8, 0xF0, 0x4B, 115);
    v.selection.stroke = Stroke::new(1.5_f32, ACCENT);

    s.visuals = v;
    ctx.set_style(s);
}

// ---------- Widgets ----------

/// 16x16, 4px radius, animated border/fill, painted checkmark. Returns changed on toggle.
pub fn check_box(ui: &mut Ui, checked: &mut bool) -> egui::Response {
    let (rect, mut resp) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::click());
    if resp.clicked() {
        *checked = !*checked;
        resp.mark_changed();
    }
    let ctx = ui.ctx().clone();
    let on = ctx.animate_bool_with_time(resp.id, *checked, 0.12);
    let hov = ctx.animate_bool_with_time(resp.id.with("hover"), resp.hovered(), 0.10);
    let r = CornerRadius::same(4);
    let border = BORDER_STRONG.lerp_to_gamma(ACCENT, on.max(hov * 0.7));
    let p = ui.painter();
    p.rect_filled(rect, r, ACCENT.gamma_multiply(on));
    p.rect_stroke(rect.shrink(0.75), r, Stroke::new(1.5_f32, border), StrokeKind::Inside);
    if on > 0.01 {
        let o = rect.min;
        p.add(Shape::line(
            vec![o + vec2(4.0, 8.5), o + vec2(7.0, 11.5), o + vec2(12.0, 5.0)],
            Stroke::new(2.0_f32, ON_ACCENT.gamma_multiply(on)),
        ));
    }
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, ui.is_enabled(), *checked, ""));
    resp
}

/// Plot checkbox paired with a clickable label (replaces raw `ui.checkbox`).
pub fn check_box_label(ui: &mut Ui, checked: &mut bool, label: impl Into<egui::WidgetText>) -> egui::Response {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let mut resp = check_box(ui, checked);
        let text = ui.add(egui::Label::new(label).sense(Sense::click()));
        if text.clicked() {
            *checked = !*checked;
            resp.mark_changed();
        }
        resp.union(text)
    })
    .inner
}

/// Lime primary CTA button (`ACCENT` fill, `ON_ACCENT` medium text) with crisp hover.
pub fn primary_button(ui: &mut Ui, text: &str) -> egui::Response {
    primary_button_enabled(ui, true, text)
}

/// Like [`primary_button`], with an explicit enabled flag.
pub fn primary_button_enabled(ui: &mut Ui, enabled: bool, text: &str) -> egui::Response {
    ui.scope(|ui| {
        let w = &mut ui.style_mut().visuals.widgets;
        if enabled {
            let hover = Color32::from_rgb(0xD4, 0xF5, 0x66);
            let active = Color32::from_rgb(0xB8, 0xE0, 0x3A);
            w.inactive.weak_bg_fill = ACCENT;
            w.inactive.bg_fill = ACCENT;
            w.inactive.bg_stroke = Stroke::new(1.0_f32, ACCENT);
            w.hovered.weak_bg_fill = hover;
            w.hovered.bg_fill = hover;
            w.hovered.bg_stroke = Stroke::new(1.0_f32, hover);
            w.active.weak_bg_fill = active;
            w.active.bg_fill = active;
            w.active.bg_stroke = Stroke::new(1.0_f32, active);
        }
        let col = if enabled { ON_ACCENT } else { MUTED };
        ui.add_enabled(enabled, egui::Button::new(RichText::new(text).font(FontId::new(13.0, medium())).color(col)))
    })
    .inner
}

// Shortcut labels as written on keycaps. egui's "command" modifier is Cmd on macOS, Ctrl elsewhere.
pub const CTRL_K: &str = if cfg!(target_os = "macos") { "Cmd K" } else { "Ctrl K" };
pub const CTRL_L: &str = if cfg!(target_os = "macos") { "Cmd L" } else { "Ctrl L" };
pub const CTRL_G: &str = if cfg!(target_os = "macos") { "Cmd G" } else { "Ctrl G" };
pub const CTRL_Z: &str = if cfg!(target_os = "macos") { "Cmd Z" } else { "Ctrl Z" };
pub const CTRL_COMMA: &str = if cfg!(target_os = "macos") { "Cmd ," } else { "Ctrl ," };

/// Keycap hint pill, e.g. keycap(ui, "Ctrl K").
/// Keyboard hint chip. Single-letter keys are at least square; longer labels (`Enter`, `J K`) grow wider.
pub fn keycap(ui: &mut Ui, text: &str) {
    let galley = ui.painter().layout_no_wrap(text.to_string(), FontId::monospace(11.0), TEXT_2);
    const PAD_X: f32 = 6.0;
    const PAD_Y: f32 = 3.0;
    let h = (galley.size().y + PAD_Y * 2.0).max(18.0);
    let w = (galley.size().x + PAD_X * 2.0).max(h);
    let (rect, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(5), KEY_BG);
    p.rect_stroke(rect.shrink(0.5), CornerRadius::same(5), Stroke::new(1.0_f32, KEY_BORDER), StrokeKind::Inside);
    let text_pos = rect.center() - galley.size() / 2.0;
    p.galley(text_pos, galley, TEXT_2);
}

/// 44px interactive row: hover/selected background, checkbox, truncated title, right-aligned slot.
/// Meta is laid out first (RTL) so the title truncates into whatever width is left.
pub fn task_row(
    ui: &mut Ui,
    id: egui::Id,
    title: &str,
    done: &mut bool,
    selected: bool,
    right: impl FnOnce(&mut Ui),
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::click());
    let ctx = ui.ctx().clone();
    let h = ctx.animate_bool_with_time(id.with("bg"), resp.contains_pointer() || selected, 0.10);
    let r = CornerRadius::same(8);
    let p = ui.painter();
    p.rect_filled(rect, r, ELEVATED.gamma_multiply(h));
    if selected {
        p.rect_stroke(rect.shrink(0.75), r, Stroke::new(1.5_f32, ACCENT), StrokeKind::Inside);
    }
    let mut row = ui.new_child(
        UiBuilder::new()
            .id_salt(id) // without a salt every row's child Ui shares one id and widgets clash
            .max_rect(rect.shrink2(vec2(12.0, 0.0)))
            .layout(Layout::left_to_right(Align::Center)),
    );
    check_box(&mut row, done);
    // RTL places the meta cluster at the edge first; nested LTR keeps the title left-aligned
    // in the leftover space (plain RTL would right-align the title text).
    let mut t = RichText::new(title).color(if *done { MUTED } else { TEXT });
    if *done {
        t = t.strikethrough();
    }
    row.with_layout(Layout::right_to_left(Align::Center), |ui| {
        right(ui);
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            ui.add(egui::Label::new(t).truncate()).on_hover_text(title);
        });
    });
    resp
}

/// Weekly habit pips: `filled` of `total`, fixed 90px wide, 4px tall.
pub fn pips(ui: &mut Ui, filled: usize, total: usize) {
    let (rect, _) = ui.allocate_exact_size(vec2(90.0, 4.0), Sense::hover());
    let gap = 3.0;
    let w = (rect.width() - gap * (total as f32 - 1.0)) / total as f32;
    for i in 0..total {
        let x = rect.min.x + i as f32 * (w + gap);
        let seg = Rect::from_min_size(egui::pos2(x, rect.min.y), vec2(w, 4.0));
        let c = if i < filled { ACCENT } else { HAIRLINE };
        ui.painter().rect_filled(seg, CornerRadius::same(2), c);
    }
}

/// Small rounded tag, e.g. "high" or an area name.
pub fn pill(ui: &mut Ui, text: &str, color: Color32) -> egui::Response {
    // Painted by hand: a Frame inside a centred row layout stretches to the full row height.
    let galley = ui.painter().layout_no_wrap(text.to_string(), FontId::proportional(11.5), color);
    let (rect, resp) = ui.allocate_exact_size(galley.size() + vec2(14.0, 4.0), Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::same(5), color.gamma_multiply(0.22));
    ui.painter().galley(rect.min + vec2(7.0, 2.0), galley, color);
    resp
}

/// `#RRGGBB` to a pill colour. Invalid values fall back to the muted text colour.
pub fn color_from_hex(raw: &str) -> Color32 {
    let Some(hex) = raw.strip_prefix('#') else { return TEXT_2 };
    if hex.len() != 6 {
        return TEXT_2;
    }
    let Ok(n) = u32::from_str_radix(hex, 16) else { return TEXT_2 };
    Color32::from_rgb(((n >> 16) & 0xff) as u8, ((n >> 8) & 0xff) as u8, (n & 0xff) as u8)
}

/// Dot colours for the sidebar's user-defined areas, assigned by position.
pub fn area_color(index: usize) -> Color32 {
    const PALETTE: [Color32; 6] = [
        Color32::from_rgb(0xC8, 0xF0, 0x4B),
        Color32::from_rgb(0x4F, 0xC3, 0xB5),
        Color32::from_rgb(0xE8, 0xB0, 0x4A),
        Color32::from_rgb(0xE0, 0x8B, 0xC0),
        Color32::from_rgb(0x6F, 0xB6, 0xF2),
        Color32::from_rgb(0x9C, 0xD0, 0x6A),
    ];
    PALETTE[index % PALETTE.len()]
}

/// The "Rising V" mark: a V whose right arm turns into an arrow, on a dark rounded tile.
/// Geometry mirrors assets/make_icon.py (64-unit grid).
pub fn logo(ui: &mut Ui, size: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    let k = size / 64.0;
    let at = |x: f32, y: f32| rect.min + vec2(x, y) * k;
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same((14.0 * k).round() as u8), ELEVATED);
    p.rect_stroke(
        rect.shrink(0.5),
        CornerRadius::same((14.0 * k).round() as u8),
        Stroke::new(1.0_f32, KEY_BORDER),
        StrokeKind::Inside,
    );
    let (a, b, tip) = ((12.0_f32, 20.0_f32), (27.0_f32, 50.0_f32), (51.0_f32, 11.0_f32));
    let (dx, dy) = (tip.0 - b.0, tip.1 - b.1);
    let n = dx.hypot(dy);
    let back = (-dx / n, -dy / n);
    let barb = |sign: f32| {
        let (s, c) = (40.0_f32.to_radians() * sign).sin_cos();
        (tip.0 + (back.0 * c - back.1 * s) * 15.0, tip.1 + (back.0 * s + back.1 * c) * 15.0)
    };
    let w = (7.0 * k).max(1.5);
    let stroke = Stroke::new(w, ACCENT);
    for path in [vec![a, b, tip], vec![barb(1.0), tip], vec![barb(-1.0), tip]] {
        let pts: Vec<_> = path.iter().map(|&(x, y)| at(x, y)).collect();
        for &pt in &pts {
            p.circle_filled(pt, w / 2.0, ACCENT); // round caps and joins
        }
        p.add(Shape::line(pts, stroke));
    }
}

/// Make a rect (the titlebar) drag the borderless window; double-click toggles maximize.
pub fn drag_region(ui: &mut Ui, rect: Rect) {
    let r = ui.interact(rect, ui.id().with("titlebar_drag"), Sense::click_and_drag());
    if r.drag_started() {
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
    }
    if r.double_clicked() {
        let maxed = ui.ctx().input(|i| i.viewport().maximized.unwrap_or(false));
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Maximized(!maxed));
    }
}

/// Midnight rollover: one timed repaint so Today refreshes, zero idle cost otherwise.
pub fn repaint_at_midnight(ctx: &egui::Context) {
    let now = chrono::Local::now();
    let next = (now.date_naive() + chrono::Duration::days(1)).and_hms_opt(0, 0, 1).unwrap();
    let secs = (next - now.naive_local()).num_seconds().max(1) as u64;
    ctx.request_repaint_after(std::time::Duration::from_secs(secs));
}
