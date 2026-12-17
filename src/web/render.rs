//! Chrome-like painting for the browser shell: tab strip, toolbar, address pill,
//! status bar and a moving loading indicator. Everything is drawn with GDI into
//! the double buffer managed by `gdi::paint_window`.

use windows::Win32::Graphics::Gdi::HDC;
use windows::Win32::UI::Input::KeyboardAndMouse::GetFocus;

use crate::app::{theme, Area, BrowserApp, Button, Tab, TabSlot};
use crate::gdi::{self, FontKey, Fonts};

fn p(scale: f64, v: f64) -> i32 {
    (v * scale).round() as i32
}

fn font(scale: f64, px: f64) -> FontKey {
    FontKey::new(p(scale, px), false)
}

fn arc_points(cx: i32, cy: i32, r: i32, start_deg: f64, end_deg: f64, steps: usize) -> Vec<(i32, i32)> {
    (0..=steps)
        .map(|i| {
            let t = start_deg + (end_deg - start_deg) * (i as f64 / steps as f64);
            let rad = t.to_radians();
            (
                cx + (r as f64 * rad.cos()).round() as i32,
                cy + (r as f64 * rad.sin()).round() as i32,
            )
        })
        .collect()
}

struct IconCtx {
    scale: f64,
}

impl IconCtx {
    fn s(&self, v: f64) -> i32 {
        p(self.scale, v)
    }

    fn stroke(&self) -> i32 {
        self.s(1.7).max(1)
    }

    fn line(&self, hdc: HDC, pts: &[(f64, f64)], cx: i32, cy: i32, color: u32) {
        let pts: Vec<(i32, i32)> = pts
            .iter()
            .map(|&(x, y)| (cx + self.s(x), cy + self.s(y)))
            .collect();
        unsafe {
            gdi::polyline(
                hdc,
                &pts,
                gdi::StrokeStyle {
                    color,
                    width: self.stroke(),
                },
            );
        }
    }
}

unsafe fn draw_close_x(hdc: HDC, cx: i32, cy: i32, half: i32, color: u32, width: i32) {
    gdi::polyline(
        hdc,
        &[(cx - half, cy - half), (cx + half, cy + half)],
        gdi::StrokeStyle { color, width },
    );
    gdi::polyline(
        hdc,
        &[(cx - half, cy + half), (cx + half, cy - half)],
        gdi::StrokeStyle { color, width },
    );
}

unsafe fn draw_back_icon(hdc: HDC, cx: i32, cy: i32, color: u32, ctx: &IconCtx) {
    ctx.line(
        hdc,
        &[(3.5, -6.0), (-3.5, 0.0), (3.5, 6.0)],
        cx,
        cy,
        color,
    );
}

unsafe fn draw_forward_icon(hdc: HDC, cx: i32, cy: i32, color: u32, ctx: &IconCtx) {
    ctx.line(
        hdc,
        &[(-3.5, -6.0), (3.5, 0.0), (-3.5, 6.0)],
        cx,
        cy,
        color,
    );
}

unsafe fn draw_reload_icon(hdc: HDC, cx: i32, cy: i32, color: u32, ctx: &IconCtx) {
    let r = ctx.s(6.0);
    let stroke = ctx.stroke();
    // Clockwise arc with a gap at the upper-right, arrowhead at the upper-left end.
    let pts = arc_points(cx, cy, r, 300.0, 590.0, 28);
    gdi::polyline(
        hdc,
        &pts,
        gdi::StrokeStyle {
            color,
            width: stroke,
        },
    );
    let ang = 590.0_f64.to_radians();
    let tip_x = cx + (r as f64 * ang.cos()).round() as i32;
    let tip_y = cy + (r as f64 * ang.sin()).round() as i32;
    let dir = ang + std::f64::consts::FRAC_PI_2;
    let len = ctx.s(3.6) as f64;
    let spread = 0.62_f64;
    let wing = |sign: f64| -> (i32, i32) {
        let a = dir + std::f64::consts::PI + sign * spread;
        (
            tip_x + (len * a.cos()).round() as i32,
            tip_y + (len * a.sin()).round() as i32,
        )
    };
    let w1 = wing(1.0);
    let w2 = wing(-1.0);
    gdi::polyline(
        hdc,
        &[w1, (tip_x, tip_y), w2],
        gdi::StrokeStyle {
            color,
            width: stroke,
        },
    );
}

unsafe fn draw_stop_icon(hdc: HDC, cx: i32, cy: i32, color: u32, ctx: &IconCtx) {
    let half = ctx.s(4.6).max(3);
    draw_close_x(hdc, cx, cy, half, color, ctx.stroke());
}

unsafe fn draw_home_icon(hdc: HDC, cx: i32, cy: i32, color: u32, ctx: &IconCtx) {
    ctx.line(
        hdc,
        &[(-8.0, 0.5), (0.0, -7.5), (8.0, 0.5)],
        cx,
        cy,
        color,
    );
    ctx.line(
        hdc,
        &[(-5.5, -0.5), (-5.5, 7.0), (5.5, 7.0), (5.5, -0.5)],
        cx,
        cy,
        color,
    );
    // Door
    ctx.line(
        hdc,
        &[(-1.6, 7.0), (-1.6, 2.4), (1.6, 2.4), (1.6, 7.0)],
        cx,
        cy - ctx.s(0.8),
        color,
    );
}

unsafe fn draw_plus_icon(hdc: HDC, cx: i32, cy: i32, color: u32, ctx: &IconCtx) {
    ctx.line(hdc, &[(-6.5, 0.0), (6.5, 0.0)], cx, cy, color);
    ctx.line(hdc, &[(0.0, -6.5), (0.0, 6.5)], cx, cy, color);
}

unsafe fn draw_dots_icon(hdc: HDC, cx: i32, cy: i32, color: u32, ctx: &IconCtx) {
    let r = ctx.s(1.7).max(1);
    let gap = ctx.s(5.6);
    for offset in [-gap, 0, gap] {
        gdi::fill_ellipse(
            hdc,
            Area::new(cx - r, cy + offset - r, cx + r, cy + offset + r),
            color,
        );
    }
}

unsafe fn draw_book_icon(hdc: HDC, cx: i32, cy: i32, color: u32, ctx: &IconCtx) {
    ctx.line(
        hdc,
        &[
            (0.0, -5.2),
            (-4.0, -6.8),
            (-8.0, -5.8),
            (-8.0, 5.0),
            (-4.0, 4.0),
            (0.0, 5.6),
        ],
        cx,
        cy,
        color,
    );
    ctx.line(
        hdc,
        &[
            (0.0, -5.2),
            (4.0, -6.8),
            (8.0, -5.8),
            (8.0, 5.0),
            (4.0, 4.0),
            (0.0, 5.6),
        ],
        cx,
        cy,
        color,
    );
    ctx.line(hdc, &[(0.0, -5.2), (0.0, 5.6)], cx, cy, color);
}

unsafe fn draw_external_icon(hdc: HDC, cx: i32, cy: i32, color: u32, ctx: &IconCtx) {
    ctx.line(
        hdc,
        &[(-1.0, -7.0), (-7.0, -7.0), (-7.0, 7.0), (7.0, 7.0), (7.0, 1.0)],
        cx,
        cy,
        color,
    );
    ctx.line(hdc, &[(-1.5, 1.5), (6.5, -6.5)], cx, cy, color);
    ctx.line(
        hdc,
        &[(1.0, -6.5), (6.5, -6.5), (6.5, -1.0)],
        cx,
        cy,
        color,
    );
}

unsafe fn draw_lock_icon(hdc: HDC, cx: i32, cy: i32, color: u32, ctx: &IconCtx) {
    let half = ctx.s(4.2);
    let body = Area::new(cx - half, cy - ctx.s(0.8), cx + half, cy + ctx.s(5.4));
    gdi::fill_round_rect(hdc, body, ctx.s(1.4).max(1), color);
    let shackle = arc_points(cx, cy - ctx.s(1.0), ctx.s(3.0).max(2), 180.0, 360.0, 12);
    gdi::polyline(
        hdc,
        &shackle,
        gdi::StrokeStyle {
            color,
            width: ctx.s(1.5).max(1),
        },
    );
}

unsafe fn draw_search_icon(hdc: HDC, cx: i32, cy: i32, color: u32, ctx: &IconCtx) {
    let r = ctx.s(4.4).max(3);
    let ring = arc_points(cx - ctx.s(0.9), cy - ctx.s(0.9), r, 0.0, 360.0, 24);
    gdi::polyline(
        hdc,
        &ring,
        gdi::StrokeStyle {
            color,
            width: ctx.s(1.5).max(1),
        },
    );
    ctx.line(
        hdc,
        &[(2.6, 2.6), (5.8, 5.8)],
        cx,
        cy,
        color,
    );
}

unsafe fn draw_tab(
    hdc: HDC,
    fonts: &mut Fonts,
    scale: f64,
    hover: Option<Button>,
    load_anim: u64,
    c: &crate::app::ChromeLayout,
    slot: &TabSlot,
    index: usize,
    tab: &Tab,
    colors: &Palette,
) {
    let radius = p(scale, 8.0).max(2);
    let tab_hovered = matches!(hover, Some(Button::Tab(i)) if i == index)
        || matches!(hover, Some(Button::TabClose(i)) if i == index);

    if slot.active {
        gdi::fill_round_rect(
            hdc,
            Area::new(slot.tab.l, slot.tab.t, slot.tab.r, c.tab_strip.b + radius),
            radius,
            theme::TAB_ACTIVE,
        );
    } else if tab_hovered {
        gdi::fill_round_rect(
            hdc,
            Area::new(slot.tab.l, slot.tab.t, slot.tab.r, c.tab_strip.b + radius),
            radius,
            theme::TAB_HOVER,
        );
    }

    // Favicon placeholder / spinner
    if tab.loading {
        let r = slot.dot_r + p(scale, 2.5);
        let start = ((load_anim * 24) % 360) as f64;
        let pts = arc_points(slot.dot_cx, slot.dot_cy, r, start, start + 270.0, 16);
        let color = if slot.active { theme::ACCENT } else { theme::MUTED };
        gdi::polyline(
            hdc,
            &pts,
            gdi::StrokeStyle {
                color,
                width: p(scale, 1.6).max(1),
            },
        );
    } else {
        let color = if slot.active { theme::ACCENT } else { theme::DOT_IDLE };
        gdi::fill_ellipse(
            hdc,
            Area::new(
                slot.dot_cx - slot.dot_r,
                slot.dot_cy - slot.dot_r,
                slot.dot_cx + slot.dot_r,
                slot.dot_cy + slot.dot_r,
            ),
            color,
        );
    }

    let title_color = if slot.active {
        theme::INK
    } else if tab_hovered {
        theme::INK
    } else {
        colors.inactive_tab_text
    };
    let title = if tab.title.trim().is_empty() {
        "New Tab"
    } else {
        tab.title.as_str()
    };
    let key = font(scale, 12.8);

    // Show the close button on the active tab, or on any hovered tab.
    let show_close = slot.active || tab_hovered;
    let title_area = if show_close {
        slot.title
    } else {
        Area::new(slot.title.l, slot.title.t, slot.close.r, slot.title.b)
    };
    gdi::text_box(hdc, fonts, title, title_area, key, title_color, gdi::ALIGN_LEFT);

    if show_close {
        let (cx, cy) = slot.close.center();
        let close_hovered = matches!(hover, Some(Button::TabClose(i)) if i == index);
        if close_hovered {
            gdi::fill_ellipse(hdc, slot.close, if slot.active { theme::CLOSE_HOVER_ACTIVE } else { theme::CLOSE_HOVER_IDLE });
        }
        let xcolor = if close_hovered { theme::INK } else { theme::MUTED };
        draw_close_x(hdc, cx, cy, p(scale, 3.9).max(3), xcolor, p(scale, 1.4).max(1));
    }
}

struct Palette {
    inactive_tab_text: u32,
}

unsafe fn draw_nav_button(
    hdc: HDC,
    area: Area,
    hovered: bool,
    enabled: bool,
    scale: f64,
    loading: bool,
    kind: Button,
) {
    if hovered && enabled {
        gdi::fill_ellipse(hdc, area, theme::HOVER);
    }
    let color = if !enabled {
        theme::DISABLED
    } else if hovered {
        theme::INK
    } else {
        theme::ICON
    };
    let (cx, cy) = area.center();
    let ctx = IconCtx { scale };
    match kind {
        Button::Back => draw_back_icon(hdc, cx, cy, color, &ctx),
        Button::Forward => draw_forward_icon(hdc, cx, cy, color, &ctx),
        Button::Reload => {
            if loading {
                draw_stop_icon(hdc, cx, cy, color, &ctx);
            } else {
                draw_reload_icon(hdc, cx, cy, color, &ctx);
            }
        }
        Button::Home => draw_home_icon(hdc, cx, cy, color, &ctx),
        _ => {}
    }
}

unsafe fn draw_reader_button(
    hdc: HDC,
    fonts: &mut Fonts,
    scale: f64,
    enabled: bool,
    hovered: bool,
    area: Area,
) {
    let hovered = hovered && enabled;
    let radius = area.h() / 2;
    if enabled {
        gdi::fill_round_rect(hdc, area, radius, if hovered { theme::HOVER } else { theme::WHITE });
        gdi::stroke_round_rect(hdc, area, radius, theme::READER_BORDER, 1.max(p(scale, 1.0)));
    } else {
        gdi::stroke_round_rect(hdc, area, radius, theme::STATUS_BORDER, 1.max(p(scale, 1.0)));
    }
    let color = if !enabled {
        theme::DISABLED
    } else if hovered {
        theme::INK
    } else {
        theme::READER_TEXT
    };
    let (_, cy) = area.center();
    let icon_cx = area.l + p(scale, 15.0);
    draw_book_icon(hdc, icon_cx, cy, color, &IconCtx { scale });
    let text_area = Area::new(icon_cx + p(scale, 11.0), area.t, area.r - p(scale, 8.0), area.b);
    gdi::text_box(
        hdc,
        fonts,
        "Reader",
        text_area,
        font(scale, 12.8),
        color,
        gdi::ALIGN_LEFT,
    );
}

unsafe fn draw_circle_button(hdc: HDC, app: &BrowserApp, area: Area, button: Button, draw: impl FnOnce(HDC, i32, i32, u32, &IconCtx)) {
    let enabled = app.button_enabled(button);
    let hovered = app.hover == Some(button) && enabled;
    if hovered {
        gdi::fill_ellipse(hdc, area, theme::HOVER);
    }
    let color = if !enabled {
        theme::DISABLED
    } else if hovered {
        theme::INK
    } else {
        theme::ICON
    };
    let (cx, cy) = area.center();
    draw(hdc, cx, cy, color, &IconCtx { scale: app.scale });
}

pub unsafe fn render(app: &mut BrowserApp, hdc: HDC) {
    if hdc.0.is_null() {
        return;
    }
    let scale = app.scale;
    let c = app.layout();
    let w = app.width.max(1);
    let h = app.height.max(1);

    if c.fullscreen {
        gdi::fill_rect(hdc, Area::new(0, 0, w, h), 0x0F0F0F);
        return;
    }

    // Content fallback background (visible only while WebView2 is starting or failed).
    gdi::fill_rect(hdc, c.content, theme::WHITE);

    // ----- Tab strip --------------------------------------------------------
    gdi::fill_rect(hdc, Area::new(0, 0, w, c.tab_strip.b), theme::TAB_STRIP);

    let palette = Palette {
        inactive_tab_text: 0x3C4043,
    };
    let hover = app.hover;
    let load_anim = app.load_anim;
    for (i, slot) in c.tabs.iter().enumerate() {
        if let Some(tab) = app.tabs.get(i) {
            draw_tab(hdc, &mut app.fonts, scale, hover, load_anim, &c, slot, i, tab, &palette);
        }
    }

    // New tab button
    {
        let enabled = app.button_enabled(Button::NewTab);
        let hovered = app.hover == Some(Button::NewTab) && enabled;
        if hovered {
            gdi::fill_ellipse(hdc, c.new_tab, theme::NEW_TAB_HOVER);
        }
        let color = if enabled { theme::ICON } else { theme::DISABLED };
        let (cx, cy) = c.new_tab.center();
        draw_plus_icon(hdc, cx, cy, color, &IconCtx { scale });
    }

    // ----- Toolbar ----------------------------------------------------------
    gdi::fill_rect(hdc, c.toolbar, theme::TOOLBAR);
    let border_h = p(scale, 1.0).max(1);
    gdi::fill_rect(
        hdc,
        Area::new(0, c.toolbar.b - border_h, w, c.toolbar.b),
        theme::BORDER,
    );

    let loading = app.active_tab().loading;

    // Nav buttons
    draw_nav_button(hdc, c.back, hover == Some(Button::Back), app.active_tab().can_back, scale, false, Button::Back);
    draw_nav_button(hdc, c.forward, hover == Some(Button::Forward), app.active_tab().can_forward, scale, false, Button::Forward);
    draw_nav_button(hdc, c.reload, hover == Some(Button::Reload), true, scale, loading, Button::Reload);
    draw_nav_button(hdc, c.home, hover == Some(Button::Home), true, scale, false, Button::Home);

    // Address pill
    let edit_focused = GetFocus() == app.edit_hwnd;
    let radius = c.address.h() / 2;
    if edit_focused {
        gdi::fill_round_rect(hdc, c.address, radius, theme::WHITE);
        gdi::stroke_round_rect(hdc, c.address, radius, theme::ACCENT, p(scale, 2.0).max(2));
    } else {
        gdi::fill_round_rect(hdc, c.address, radius, theme::ADDRESS_BG);
    }
    {
        let (_, cy) = c.address.center();
        let icon_cx = c.address.l + p(scale, 18.0);
        let url = app.active_tab().url.to_ascii_lowercase();
        let ctx = IconCtx { scale };
        if url.starts_with("https://") {
            draw_lock_icon(hdc, icon_cx, cy, theme::MUTED, &ctx);
        } else {
            draw_search_icon(hdc, icon_cx, cy, theme::MUTED, &ctx);
        }
    }

    // Right side controls
    let reader_enabled = app.button_enabled(Button::Reader);
    draw_reader_button(
        hdc,
        &mut app.fonts,
        scale,
        reader_enabled,
        hover == Some(Button::Reader),
        c.reader,
    );
    draw_circle_button(hdc, app, c.external, Button::External, |hdc, cx, cy, color, ctx| {
        draw_external_icon(hdc, cx, cy, color, ctx)
    });
    draw_circle_button(hdc, app, c.menu, Button::Menu, |hdc, cx, cy, color, ctx| {
        draw_dots_icon(hdc, cx, cy, color, ctx)
    });

    // Loading indicator along the bottom of the toolbar
    if loading {
        let bar_h = p(scale, 3.0).max(2);
        let top = c.toolbar.b - bar_h;
        gdi::fill_rect(hdc, Area::new(0, top, w, c.toolbar.b), 0xD2E3FC);
        let seg = (w as f64 * 0.24).round() as i32;
        let seg = seg.max(p(scale, 90.0)).min(w.max(1));
        let span = (w + seg).max(1) as u64;
        let speed = (p(scale, 26.0).max(8)) as u64;
        let pos = (app.load_anim * speed) % span;
        let x0 = pos as i32 - seg;
        let l = x0.max(0);
        let r = (x0 + seg).min(w);
        if r > l {
            gdi::fill_rect(hdc, Area::new(l, top, r, c.toolbar.b), theme::ACCENT);
        }
    }

    // ----- Content fallback message (only when there is no WebView) ----------
    if app.browser.is_none() {
        if let Some(err) = &app.init_error {
            let msg_area = Area::new(c.content.l + p(scale, 24.0), c.content.t + p(scale, 24.0), c.content.r - p(scale, 24.0), c.content.b - p(scale, 24.0));
            let lines: Vec<&str> = err.lines().collect();
            let line_h = p(scale, 22.0).max(12);
            let total = line_h * lines.len() as i32;
            let mut y = (msg_area.t + msg_area.b) / 2 - total / 2;
            for line in lines {
                let area = Area::new(msg_area.l, y, msg_area.r, y + line_h);
                gdi::text_box(hdc, &mut app.fonts, line, area, font(scale, 14.0), theme::INK, gdi::ALIGN_CENTER);
                y += line_h;
            }
        }
    }

    // ----- Status bar -------------------------------------------------------
    if c.status.h() > 0 {
        gdi::fill_rect(hdc, c.status, theme::STATUS_BG);
        let sh = p(scale, 1.0).max(1);
        gdi::fill_rect(hdc, Area::new(0, c.status.t, w, c.status.t + sh), theme::STATUS_BORDER);
        let left = app.status_left();
        let right = app.status_right();
        let pad = p(scale, 12.0);
        let text_area = Area::new(c.status.l + pad, c.status.t + sh, c.status.r - pad, c.status.b);
        let key = font(scale, 11.8);
        gdi::text_box(hdc, &mut app.fonts, &left, text_area, key, theme::MUTED, gdi::ALIGN_LEFT);
        gdi::text_box(hdc, &mut app.fonts, &right, text_area, key, theme::MUTED, gdi::ALIGN_RIGHT);
    }
}
