//! Aspecto visual: paleta, estilos y el icono de la aplicación (dibujado por código).

use std::sync::atomic::{AtomicBool, Ordering};

use eframe::egui::{self, Color32, CornerRadius, FontId, Margin, Stroke, TextStyle, Theme};

use crate::settings::ThemePref;

pub const ACCENT: Color32 = Color32::from_rgb(240, 110, 64);
pub const ACCENT_DARK: Color32 = Color32::from_rgb(214, 86, 42);
pub const YELLOW: Color32 = Color32::from_rgb(0xea, 0xb3, 0x46);
pub const RED_BTN: Color32 = Color32::from_rgb(0xd3, 0x43, 0x3b);
pub const OK: Color32 = Color32::from_rgb(34, 197, 94);
pub const WARN: Color32 = Color32::from_rgb(245, 158, 11);
pub const DANGER: Color32 = Color32::from_rgb(239, 68, 68);

/// Acento del tema "Compacto" (`#eb6b3b`).
const COMPACT_ACCENT: Color32 = Color32::from_rgb(235, 107, 59);

/// `true` mientras el tema "Compacto" está activo. Usa la variante oscura de egui, pero con la
/// paleta y las medidas de la interfaz compacta.
static COMPACT: AtomicBool = AtomicBool::new(false);

fn compact_active() -> bool {
    COMPACT.load(Ordering::Relaxed)
}

pub struct Palette {
    pub bg: Color32,
    pub card: Color32,
    /// Botones y píldoras secundarias.
    pub elevated: Color32,
    /// Fondo del cajón de detalles.
    pub drawer: Color32,
    /// Fondo de la barra de estado.
    pub footer: Color32,
    pub card_stroke: Color32,
    pub text: Color32,
    pub weak: Color32,
    pub track: Color32,
}

pub fn palette(dark: bool) -> Palette {
    if dark && compact_active() {
        // paleta del diseño HTML: --bg-window, --bg-card, --bg-elevated, --border-subtle...
        Palette {
            bg: Color32::from_rgb(0x18, 0x1a, 0x1f),
            card: Color32::from_rgb(0x1f, 0x22, 0x28),
            elevated: Color32::from_rgb(0x25, 0x28, 0x30),
            drawer: Color32::from_rgb(0x16, 0x18, 0x1d),
            footer: Color32::from_rgb(0x15, 0x17, 0x1b),
            card_stroke: Color32::from_rgb(0x2b, 0x2f, 0x38),
            text: Color32::from_rgb(0xf3, 0xf4, 0xf6),
            weak: Color32::from_rgb(0x8b, 0x92, 0x9e),
            track: Color32::from_rgb(0x2b, 0x2f, 0x38),
        }
    } else if dark {
        Palette {
            elevated: Color32::from_rgb(40, 44, 52),
            drawer: Color32::from_rgb(19, 21, 25),
            footer: Color32::from_rgb(18, 20, 24),
            bg: Color32::from_rgb(22, 24, 28),
            card: Color32::from_rgb(32, 35, 41),
            card_stroke: Color32::from_rgb(52, 56, 66),
            text: Color32::from_rgb(232, 234, 238),
            weak: Color32::from_rgb(150, 155, 166),
            track: Color32::from_rgb(52, 55, 63),
        }
    } else {
        Palette {
            elevated: Color32::from_rgb(238, 235, 232),
            drawer: Color32::from_rgb(236, 233, 230),
            footer: Color32::from_rgb(236, 233, 230),
            bg: Color32::from_rgb(243, 241, 239),
            card: Color32::from_rgb(255, 255, 255),
            card_stroke: Color32::from_rgb(228, 224, 220),
            text: Color32::from_rgb(34, 33, 36),
            weak: Color32::from_rgb(112, 108, 108),
            track: Color32::from_rgb(232, 228, 224),
        }
    }
}

fn visuals(dark: bool) -> egui::Visuals {
    let p = palette(dark);
    let compact = dark && compact_active();
    let accent = if compact { COMPACT_ACCENT } else { ACCENT };
    let mut v = if dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    v.panel_fill = p.bg;
    v.window_fill = p.card;
    v.extreme_bg_color = if compact {
        Color32::from_rgb(15, 17, 21)
    } else if dark {
        Color32::from_rgb(12, 14, 20)
    } else {
        Color32::WHITE
    };
    v.faint_bg_color = p.card;
    v.window_stroke = Stroke::new(1.0, p.card_stroke);
    v.window_corner_radius = CornerRadius::same(12);
    v.menu_corner_radius = CornerRadius::same(8);
    v.hyperlink_color = accent;
    v.selection.bg_fill = accent.linear_multiply(if dark { 0.45 } else { 0.35 });
    v.selection.stroke = Stroke::new(1.0, accent);
    v.override_text_color = Some(p.text);

    let r = CornerRadius::same(if compact { 7 } else { 8 });
    for w in [
        &mut v.widgets.noninteractive,
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        w.corner_radius = r;
    }
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.card_stroke);
    v.widgets.inactive.bg_stroke = Stroke::new(1.0, p.weak.linear_multiply(0.55));
    v.widgets.inactive.bg_fill = if compact {
        Color32::from_rgb(38, 42, 50)
    } else if dark {
        Color32::from_rgb(40, 46, 60)
    } else {
        Color32::from_rgb(232, 236, 244)
    };
    v.widgets.inactive.weak_bg_fill = v.widgets.inactive.bg_fill;
    v.widgets.hovered.bg_fill = if compact {
        Color32::from_rgb(49, 54, 64)
    } else if dark {
        Color32::from_rgb(52, 60, 78)
    } else {
        Color32::from_rgb(220, 227, 240)
    };
    v.widgets.hovered.weak_bg_fill = v.widgets.hovered.bg_fill;
    let active = if compact { accent } else { ACCENT_DARK };
    v.widgets.active.bg_fill = active;
    v.widgets.active.weak_bg_fill = active;
    v
}

/// Aplica el tema elegido y el estilo general.
pub fn apply(ctx: &egui::Context, pref: ThemePref) {
    let compact = pref == ThemePref::Compact;
    COMPACT.store(compact, Ordering::Relaxed);
    ctx.set_visuals_of(Theme::Dark, visuals(true));
    ctx.set_visuals_of(Theme::Light, visuals(false));
    ctx.set_theme(match pref {
        ThemePref::Dark | ThemePref::Compact => egui::ThemePreference::Dark,
        ThemePref::Light => egui::ThemePreference::Light,
        ThemePref::System => egui::ThemePreference::System,
    });
    ctx.all_styles_mut(|s| {
        // Medidas: la variante compacta reduce márgenes, relleno y tamaños de letra.
        let (gap, pad, margin, height, heading, body, small) = if compact {
            (6.0, egui::vec2(10.0, 4.0), 10, 26.0, 19.0, 13.0, 11.0)
        } else {
            (8.0, egui::vec2(12.0, 6.0), 14, 28.0, 22.0, 14.5, 12.0)
        };
        s.spacing.item_spacing = egui::vec2(gap, gap);
        s.spacing.button_padding = pad;
        s.spacing.window_margin = Margin::same(margin);
        s.spacing.interact_size.y = height;
        s.text_styles
            .insert(TextStyle::Heading, FontId::proportional(heading));
        s.text_styles
            .insert(TextStyle::Body, FontId::proportional(body));
        s.text_styles
            .insert(TextStyle::Button, FontId::proportional(body));
        s.text_styles
            .insert(TextStyle::Small, FontId::proportional(small));
    });
}

/// Icono de la aplicación (RGBA, `size`×`size`): cuadrado redondeado con degradado y dos
/// hojas superpuestas que sugieren "copiar".
pub fn app_icon_rgba(size: u32) -> Vec<u8> {
    let s = size as f32;
    let mut px = vec![0u8; (size * size * 4) as usize];

    // distancia con signo a un rectángulo redondeado
    fn sdf(x: f32, y: f32, cx: f32, cy: f32, hw: f32, hh: f32, r: f32) -> f32 {
        let dx = (x - cx).abs() - (hw - r);
        let dy = (y - cy).abs() - (hh - r);
        dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - r
    }
    let cover = |d: f32| (0.5 - d).clamp(0.0, 1.0); // antialias de 1 px

    for yi in 0..size {
        for xi in 0..size {
            let (x, y) = (xi as f32 + 0.5, yi as f32 + 0.5);
            let t = ((x + y) / (2.0 * s)).clamp(0.0, 1.0);
            // degradado del diseño: #38bdf8 -> #2563eb (55 %) -> #1d4ed8
            let (c0, c1, c2) = (
                [56.0, 189.0, 248.0],
                [37.0, 99.0, 235.0],
                [29.0, 78.0, 216.0],
            );
            let base: Vec<f32> = (0..3)
                .map(|k| {
                    if t < 0.55 {
                        c0[k] + (c1[k] - c0[k]) * (t / 0.55)
                    } else {
                        c1[k] + (c2[k] - c1[k]) * ((t - 0.55) / 0.45)
                    }
                })
                .collect();
            let bg = cover(sdf(x, y, s / 2.0, s / 2.0, s / 2.0, s / 2.0, s * 0.22));

            // hoja de atrás (translúcida) y de delante (blanca)
            let back = cover(sdf(x, y, s * 0.42, s * 0.40, s * 0.19, s * 0.22, s * 0.05)) * 0.55;
            let front = cover(sdf(x, y, s * 0.58, s * 0.60, s * 0.19, s * 0.22, s * 0.05));
            let white =
                (back + front * (1.0 - back)).clamp(0.0, 1.0) * if front > 0.0 { 1.0 } else { 0.9 };

            let i = ((yi * size + xi) * 4) as usize;
            for c in 0..3 {
                px[i + c] = (base[c] * (1.0 - white) + 255.0 * white).clamp(0.0, 255.0) as u8;
            }
            px[i + 3] = (bg * 255.0) as u8;
        }
    }
    px
}

// ------------------------------------------------------------------ dibujo

use eframe::egui::{Painter, Pos2, Rect, Sense, Shape, Ui};

pub fn sparkline(painter: &Painter, rect: Rect, samples: &[f32], color: Color32) {
    if samples.len() < 2 || rect.width() < 4.0 {
        painter.line_segment(
            [rect.left_bottom(), rect.right_bottom()],
            Stroke::new(1.0, color.gamma_multiply(0.35)),
        );
        return;
    }
    let max = samples.iter().cloned().fold(1.0_f32, f32::max) * 1.25;
    let n = samples.len();
    let pts: Vec<Pos2> = samples
        .iter()
        .enumerate()
        .map(|(i, &v)| {
            let x = rect.min.x + rect.width() * i as f32 / (n - 1) as f32;
            let y = rect.max.y - rect.height() * (v / max).clamp(0.0, 1.0);
            Pos2::new(x, y)
        })
        .collect();
    // relleno degradado: opaco arriba (34 %) y casi transparente abajo (2 %), como el SVG del diseño
    let top = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 87);
    let bot = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 5);
    let mut mesh = egui::Mesh::default();
    for w in pts.windows(2) {
        let base = mesh.vertices.len() as u32;
        let (a, b) = (w[0], w[1]);
        mesh.colored_vertex(a, top);
        mesh.colored_vertex(b, top);
        mesh.colored_vertex(Pos2::new(b.x, rect.max.y), bot);
        mesh.colored_vertex(Pos2::new(a.x, rect.max.y), bot);
        mesh.add_triangle(base, base + 1, base + 2);
        mesh.add_triangle(base, base + 2, base + 3);
    }
    painter.add(Shape::mesh(mesh));
    painter.add(Shape::line(pts, Stroke::new(1.4, color)));
}

/// Barra del archivo en curso: 6 px, coral, con el tirador circular luminoso del diseño.
/// `pulse` anima suavemente el brillo (transferencia activa).
pub fn knob_bar(ui: &mut Ui, frac: f32, color: Color32, track: Color32, pulse: bool) {
    let h = 6.0;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 14.0), Sense::hover());
    let bar = Rect::from_center_size(rect.center(), egui::vec2(rect.width() - 10.0, h));
    let p = ui.painter();
    p.rect_filled(bar, 3, track);
    let frac = frac.clamp(0.0, 1.0);
    let w = bar.width() * frac;
    let fill = Rect::from_min_size(bar.min, egui::vec2(w.max(h), h));
    p.rect_filled(fill, 3, color);
    let t = ui.input(|i| i.time) as f32;
    let a = if pulse {
        0.9 + 0.1 * (t * std::f32::consts::TAU / 1.8).sin()
    } else {
        0.7
    };
    let c = Pos2::new(bar.min.x + w.max(h * 0.5), bar.center().y);
    // brillo exterior (box-shadow del CSS: 0 0 10px coral y anillo de 2.5 px)
    p.circle_filled(c, 9.0, color.gamma_multiply(0.10 * a));
    p.circle_filled(c, 7.0, color.gamma_multiply(0.22 * a));
    let inner = Color32::from_rgb(
        color.r().saturating_add(20),
        color.g().saturating_add(32),
        color.b().saturating_add(32),
    );
    p.circle_filled(c, 5.0, inner);
    p.circle_stroke(c, 5.0, Stroke::new(1.0, Color32::from_white_alpha(205)));
}

/// Barra del progreso total: 4,5 px con degradado coral → ámbar.
pub fn total_bar(ui: &mut Ui, frac: f32, track: Color32) {
    let h = 4.5;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), h), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 2, track);
    let frac = frac.clamp(0.0, 1.0);
    let w = (rect.width() * frac).max(if frac > 0.0 { h } else { 0.0 });
    if w <= 0.0 {
        return;
    }
    let c0 = Color32::from_rgb(0xd9, 0x5b, 0x2b);
    let c1 = Color32::from_rgb(0xeb, 0x6b, 0x3b);
    let c2 = Color32::from_rgb(0xea, 0xb3, 0x46);
    let x0 = rect.min.x;
    let (y0, y1) = (rect.min.y, rect.max.y);
    // tres paradas: 0 %, 65 %, 100 % del relleno
    let stops = [(0.0, c0), (0.65, c1), (1.0, c2)];
    let mut mesh = egui::Mesh::default();
    for s in stops {
        let x = x0 + w * s.0;
        mesh.colored_vertex(Pos2::new(x, y0), s.1);
        mesh.colored_vertex(Pos2::new(x, y1), s.1);
    }
    for k in 0..2u32 {
        let b = k * 2;
        mesh.add_triangle(b, b + 1, b + 2);
        mesh.add_triangle(b + 1, b + 3, b + 2);
    }
    p.add(Shape::mesh(mesh));
    // extremos redondeados
    p.circle_filled(Pos2::new(x0 + h * 0.5, rect.center().y), h * 0.5, c0);
    p.circle_filled(Pos2::new(x0 + w - h * 0.5, rect.center().y), h * 0.5, c2);
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Up,
    Down,
    Top,
    Bottom,
    Plus,
    Minus,
    Save,
    Load,
    Pause,
    Play,
    Skip,
    Cross,
    Drive,
    Folder,
    Arrow,
    Chevron(bool),
}

/// Dibuja un icono sencillo centrado en `c` (sin depender de glifos de la fuente).
pub fn paint_icon(p: &Painter, c: Pos2, icon: Icon, col: Color32) {
    let s = 5.5_f32;
    let st = Stroke::new(1.6, col);
    let tri =
        |a: Pos2, b: Pos2, d: Pos2| p.add(Shape::convex_polygon(vec![a, b, d], col, Stroke::NONE));
    let v = egui::vec2;
    match icon {
        Icon::Up => {
            tri(c + v(0.0, -s), c + v(s, s * 0.7), c + v(-s, s * 0.7));
        }
        Icon::Down => {
            tri(c + v(0.0, s), c + v(s, -s * 0.7), c + v(-s, -s * 0.7));
        }
        Icon::Top => {
            p.line_segment([c + v(-s, -s), c + v(s, -s)], st);
            tri(c + v(0.0, -s * 0.5), c + v(s, s), c + v(-s, s));
        }
        Icon::Bottom => {
            p.line_segment([c + v(-s, s), c + v(s, s)], st);
            tri(c + v(0.0, s * 0.5), c + v(s, -s), c + v(-s, -s));
        }
        Icon::Plus => {
            p.line_segment([c + v(-s, 0.0), c + v(s, 0.0)], st);
            p.line_segment([c + v(0.0, -s), c + v(0.0, s)], st);
        }
        Icon::Minus => {
            p.line_segment([c + v(-s, 0.0), c + v(s, 0.0)], st);
        }
        Icon::Save => {
            p.rect_stroke(
                Rect::from_center_size(c, v(s * 2.0, s * 2.0)),
                2,
                st,
                egui::StrokeKind::Middle,
            );
            p.rect_filled(
                Rect::from_center_size(c + v(0.0, s * 0.55), v(s * 1.1, s * 0.9)),
                1,
                col,
            );
        }
        Icon::Load => {
            p.rect_stroke(
                Rect::from_center_size(c + v(0.0, 1.0), v(s * 2.2, s * 1.6)),
                2,
                st,
                egui::StrokeKind::Middle,
            );
            p.line_segment([c + v(-s, -s * 0.8), c + v(-s * 0.2, -s * 0.8)], st);
        }
        Icon::Pause => {
            p.rect_filled(
                Rect::from_center_size(c + v(-s * 0.55, 0.0), v(s * 0.7, s * 2.0)),
                1,
                col,
            );
            p.rect_filled(
                Rect::from_center_size(c + v(s * 0.55, 0.0), v(s * 0.7, s * 2.0)),
                1,
                col,
            );
        }
        Icon::Play => {
            tri(c + v(-s * 0.7, -s), c + v(-s * 0.7, s), c + v(s, 0.0));
        }
        Icon::Skip => {
            tri(c + v(-s * 0.9, -s), c + v(-s * 0.9, s), c + v(s * 0.5, 0.0));
            p.line_segment([c + v(s * 0.9, -s), c + v(s * 0.9, s)], st);
        }
        Icon::Cross => {
            p.line_segment([c + v(-s * 0.8, -s * 0.8), c + v(s * 0.8, s * 0.8)], st);
            p.line_segment([c + v(-s * 0.8, s * 0.8), c + v(s * 0.8, -s * 0.8)], st);
        }
        Icon::Arrow => {
            p.line_segment([c + v(-s, 0.0), c + v(s, 0.0)], st);
            p.line_segment([c + v(s * 0.3, -s * 0.7), c + v(s, 0.0)], st);
            p.line_segment([c + v(s * 0.3, s * 0.7), c + v(s, 0.0)], st);
        }
        Icon::Drive => {
            p.rect_filled(Rect::from_center_size(c, v(s * 2.6, s * 1.5)), 3, col);
            p.circle_filled(c + v(s * 0.8, 0.0), 1.4, Color32::from_black_alpha(160));
        }
        Icon::Folder => {
            p.rect_filled(
                Rect::from_center_size(c + v(0.0, 1.5), v(s * 2.6, s * 1.7)),
                2,
                col,
            );
            p.rect_filled(
                Rect::from_min_size(c + v(-s * 1.3, -s * 1.1), v(s * 1.2, s * 0.9)),
                1,
                col,
            );
        }
        Icon::Chevron(open) => {
            let d = if open { -1.0 } else { 1.0 };
            p.line_segment(
                [c + v(-s * 0.8, -s * 0.35 * d), c + v(0.0, s * 0.35 * d)],
                st,
            );
            p.line_segment(
                [c + v(0.0, s * 0.35 * d), c + v(s * 0.8, -s * 0.35 * d)],
                st,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_has_expected_size_and_transparent_corners() {
        let px = app_icon_rgba(64);
        assert_eq!(px.len(), 64 * 64 * 4);
        assert_eq!(px[3], 0, "la esquina es transparente");
        let mid = ((32 * 64 + 32) * 4 + 3) as usize;
        assert_eq!(px[mid], 255, "el centro es opaco");
    }
}
