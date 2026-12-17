//! Double-buffered GDI painting of the browser chrome and reader page.

use windows_sys::Win32::Foundation::POINT;
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreatePen, CreateSolidBrush, DeleteDC, DeleteObject,
    EndPaint, IntersectClipRect, Polygon, Polyline, RestoreDC, SaveDC, SelectObject, SetBkMode, HDC, PAINTSTRUCT, PS_SOLID,
    SRCCOPY, TRANSPARENT,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetFocus;

use crate::layout::{Layout, LayoutKind, PlacedRun};
use crate::ui::app::{theme, App, Area, ButtonId, Chrome};
use crate::ui::gdi::{self, Fonts};

pub unsafe fn paint(app: &mut App) {
    let mut ps: PAINTSTRUCT = std::mem::zeroed();
    let hdc = BeginPaint(app.hwnd, &mut ps);
    if app.width > 0 && app.height > 0 && hdc != 0 {
        if ensure_backbuffer(app, hdc) {
            render(app, app.back_dc);
            BitBlt(hdc, 0, 0, app.width, app.height, app.back_dc, 0, 0, SRCCOPY);
        } else {
            // Backbuffer allocation failed: paint straight to the window so the
            // user still sees the page (just without flicker-free updates).
            render(app, hdc);
        }
    }
    EndPaint(app.hwnd, &ps);
}

unsafe fn ensure_backbuffer(app: &mut App, target: HDC) -> bool {
    let w = app.width.max(1);
    let h = app.height.max(1);
    if app.back_dc != 0 && app.back_bmp != 0 && app.back_w == w && app.back_h == h {
        return true;
    }
    release_backbuffer(app);
    let mem_dc = CreateCompatibleDC(target);
    if mem_dc == 0 {
        return false;
    }
    let bmp = CreateCompatibleBitmap(target, w, h);
    if bmp == 0 {
        DeleteDC(mem_dc);
        return false;
    }
    let old = SelectObject(mem_dc, bmp);
    app.back_dc = mem_dc;
    app.back_bmp = bmp;
    app.back_old = old;
    app.back_w = w;
    app.back_h = h;
    true
}

unsafe fn release_backbuffer(app: &mut App) {
    if app.back_dc != 0 {
        if app.back_old != 0 {
            SelectObject(app.back_dc, app.back_old);
            app.back_old = 0;
        }
        if app.back_bmp != 0 {
            DeleteObject(app.back_bmp);
            app.back_bmp = 0;
        }
        DeleteDC(app.back_dc);
        app.back_dc = 0;
    }
    app.back_w = 0;
    app.back_h = 0;
}

unsafe fn render(app: &mut App, dc: HDC) {
    let w = app.width;
    let h = app.height;
    let c = app.chrome();
    let scale = app.scale;
    let q = |v: f64| -> i32 { (v * scale).round() as i32 };

    SetBkMode(dc, TRANSPARENT as i32);
    gdi::fill_rect(dc, Area::new(0, 0, w, h), theme::PAPER);

    // ---- Toolbar ----------------------------------------------------------
    gdi::fill_rect(dc, Area::new(0, 0, w, c.toolbar_h), theme::TOOLBAR);
    gdi::fill_rect(dc, Area::new(0, c.toolbar_h - 1, w, c.toolbar_h), theme::BORDER);

    for (id, area) in [
        (ButtonId::Back, c.back),
        (ButtonId::Forward, c.forward),
        (ButtonId::Reload, c.reload),
        (ButtonId::Home, c.home),
    ] {
        draw_nav_button(app, dc, id, area);
    }

    let edit_focused = GetFocus() == app.edit_hwnd;
    let address_border = if edit_focused { theme::ACCENT } else { theme::BORDER_STRONG };
    gdi::fill_round_rect(dc, c.address, q(7.0), theme::WHITE);
    gdi::stroke_round_rect(
        dc,
        c.address,
        q(7.0),
        address_border,
        if edit_focused { q(2.0).max(2) } else { 1 },
    );

    let open_enabled = app.button_enabled(ButtonId::Open);
    let open_hovered = open_enabled && app.hover_button == Some(ButtonId::Open);
    let (open_bg, open_border, open_fg) = if !open_enabled {
        (0xF0ECE3, theme::BORDER, theme::BUTTON_DISABLED)
    } else if open_hovered {
        (theme::ACCENT, theme::ACCENT, theme::WHITE)
    } else {
        (0xF3EFE6, theme::ACCENT, theme::ACCENT_DARK)
    };
    gdi::fill_round_rect(dc, c.open, q(7.0), open_bg);
    gdi::stroke_round_rect(dc, c.open, q(7.0), open_border, 1);
    let open_style = app.label_style(13.0, true);
    gdi::text_box(dc, &mut app.fonts, "Open \u{2197}", c.open, open_style, open_fg, gdi::ALIGN_CENTER);

    // ---- Page content -----------------------------------------------------
    let saved = SaveDC(dc);
    IntersectClipRect(dc, 0, c.content_top, w, c.content_bottom);
    let layout = app.layout.take();
    if let Some(layout) = &layout {
        draw_content(dc, &mut app.fonts, layout, app.scroll_y, &c, app.hover_link, app.scale);
    }
    app.layout = layout;
    RestoreDC(dc, saved);

    // Animated loading strip along the top edge of the reading pane.
    if app.is_loading() {
        let bar_w = q(190.0).max(80);
        let bar_h = q(3.0).max(2);
        let travel = w + bar_w;
        let speed = q(26.0).max(8);
        let x = -bar_w + ((app.load_anim as i32).wrapping_mul(speed) % travel.max(1));
        let left = x.max(0);
        let right = (x + bar_w).min(w);
        if right > left {
            gdi::fill_rect(
                dc,
                Area::new(left, c.content_top, right, (c.content_top + bar_h).min(c.content_bottom)),
                theme::ACCENT,
            );
        }
    }

    // ---- Scrollbar --------------------------------------------------------
    if let Some(geo) = app.scroll_geometry() {
        let color = if app.hover_scrollbar || app.scrollbar_drag.is_some() {
            theme::SCROLLBAR_HOVER
        } else {
            theme::SCROLLBAR
        };
        gdi::fill_round_rect(dc, geo.thumb, q(3.0), color);
    }

    // ---- Status bar -------------------------------------------------------
    let status = c.status;
    gdi::fill_rect(dc, status, theme::STATUS_BG);
    gdi::fill_rect(dc, Area::new(0, status.t, w, status.t + 1), theme::BORDER);

    let right_w = ((w as f64 * 0.36) as i32).clamp(q(190.0), q(330.0));
    let sep = (status.r - right_w).max(status.l + q(160.0));
    let pad_y = q(1.0);
    let left_area = Area::new(status.l + q(12.0), status.t + pad_y, sep - q(8.0), status.b - pad_y);
    let right_area = Area::new(sep, status.t + pad_y, status.r - q(12.0), status.b - pad_y);
    let status_style = app.label_style(11.0, false);
    let left = app.status_left();
    let right = app.status_right();
    gdi::text_box(dc, &mut app.fonts, &left, left_area, status_style, theme::MUTED, gdi::ALIGN_LEFT);
    gdi::text_box(dc, &mut app.fonts, &right, right_area, status_style, theme::MUTED, gdi::ALIGN_RIGHT);
}

unsafe fn draw_nav_button(app: &mut App, dc: HDC, id: ButtonId, area: Area) {
    let enabled = app.button_enabled(id);
    let hovered = enabled && app.hover_button == Some(id);
    let q = |v: f64| -> i32 { (v * app.scale).round() as i32 };
    if hovered {
        gdi::fill_round_rect(dc, area, q(7.0), theme::BUTTON_HOVER);
    }
    let color = if !enabled {
        theme::BUTTON_DISABLED
    } else if hovered {
        theme::ACCENT_DARK
    } else {
        0x35302A
    };
    let cx = (area.l + area.r) / 2;
    let cy = (area.t + area.b) / 2;
    let sw = q(2.0).max(1);

    match id {
        ButtonId::Back => {
            stroke_polyline(dc, &[(cx + q(6.5), cy), (cx - q(6.5), cy)], color, sw);
            stroke_polyline(
                dc,
                &[(cx - q(0.5), cy - q(6.5)), (cx - q(7.0), cy), (cx - q(0.5), cy + q(6.5))],
                color,
                sw,
            );
        }
        ButtonId::Forward => {
            stroke_polyline(dc, &[(cx - q(6.5), cy), (cx + q(6.5), cy)], color, sw);
            stroke_polyline(
                dc,
                &[(cx + q(0.5), cy - q(6.5)), (cx + q(7.0), cy), (cx + q(0.5), cy + q(6.5))],
                color,
                sw,
            );
        }
        ButtonId::Reload => draw_reload_icon(dc, cx, cy, app.scale, color, sw),
        ButtonId::Home => {
            stroke_polyline(
                dc,
                &[(cx - q(8.0), cy - q(1.0)), (cx, cy - q(8.0)), (cx + q(8.0), cy - q(1.0))],
                color,
                sw,
            );
            stroke_polyline(
                dc,
                &[
                    (cx - q(5.5), cy - q(0.5)),
                    (cx - q(5.5), cy + q(7.0)),
                    (cx + q(5.5), cy + q(7.0)),
                    (cx + q(5.5), cy - q(0.5)),
                ],
                color,
                sw,
            );
        }
        ButtonId::Open => {}
    }
}

unsafe fn draw_reload_icon(dc: HDC, cx: i32, cy: i32, scale: f64, color: u32, width: i32) {
    let q = |v: f64| -> i32 { (v * scale).round() as i32 };
    let r = q(6.6) as f64;
    let start_deg = 300.0_f64;
    let sweep_deg = 300.0_f64;
    let steps = 18;
    let mut points: Vec<POINT> = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let angle = (start_deg + sweep_deg * i as f64 / steps as f64).to_radians();
        points.push(POINT {
            x: cx + (r * angle.cos()).round() as i32,
            y: cy + (r * angle.sin()).round() as i32,
        });
    }
    stroke_polyline_points(dc, &points, color, width);

    // Arrow head at the clockwise start of the arc (upper right).
    let a = start_deg.to_radians();
    let tangent_x = -a.sin();
    let tangent_y = a.cos();
    let normal_x = -tangent_y;
    let normal_y = tangent_x;
    let tip_x = cx as f64 + r * a.cos() + tangent_x * q(1.5) as f64;
    let tip_y = cy as f64 + r * a.sin() + tangent_y * q(1.5) as f64;
    let base_x = tip_x - tangent_x * q(5.0) as f64;
    let base_y = tip_y - tangent_y * q(5.0) as f64;
    let wing = q(3.2) as f64;
    let p1 = (tip_x.round() as i32, tip_y.round() as i32);
    let p2 = ((base_x + normal_x * wing).round() as i32, (base_y + normal_y * wing).round() as i32);
    let p3 = ((base_x - normal_x * wing).round() as i32, (base_y - normal_y * wing).round() as i32);
    fill_triangle(dc, p1, p2, p3, color);
}

unsafe fn stroke_polyline(dc: HDC, pts: &[(i32, i32)], color: u32, width: i32) {
    let points: Vec<POINT> = pts.iter().map(|&(x, y)| POINT { x, y }).collect();
    stroke_polyline_points(dc, &points, color, width);
}

unsafe fn stroke_polyline_points(dc: HDC, points: &[POINT], color: u32, width: i32) {
    if points.len() < 2 {
        return;
    }
    let pen = CreatePen(PS_SOLID, width.max(1), gdi::rgb(color));
    if pen == 0 {
        return;
    }
    let old = SelectObject(dc, pen);
    Polyline(dc, points.as_ptr(), points.len() as i32);
    SelectObject(dc, old);
    DeleteObject(pen);
}

unsafe fn fill_triangle(dc: HDC, a: (i32, i32), b: (i32, i32), c: (i32, i32), color: u32) {
    let pts = [POINT { x: a.0, y: a.1 }, POINT { x: b.0, y: b.1 }, POINT { x: c.0, y: c.1 }];
    let brush = CreateSolidBrush(gdi::rgb(color));
    let pen = CreatePen(PS_SOLID, 1, gdi::rgb(color));
    if brush == 0 || pen == 0 {
        if brush != 0 {
            DeleteObject(brush);
        }
        if pen != 0 {
            DeleteObject(pen);
        }
        return;
    }
    let old_brush = SelectObject(dc, brush);
    let old_pen = SelectObject(dc, pen);
    Polygon(dc, pts.as_ptr(), 3);
    SelectObject(dc, old_pen);
    SelectObject(dc, old_brush);
    DeleteObject(pen);
    DeleteObject(brush);
}

unsafe fn draw_content(
    dc: HDC,
    fonts: &mut Fonts,
    layout: &Layout,
    scroll_y: i32,
    c: &Chrome,
    hover_link: Option<usize>,
    scale: f64,
) {
    let q = |v: f64| -> i32 { (v * scale).round() as i32 };
    let y_offset = c.content_top - scroll_y;

    for block in &layout.blocks {
        let top = block.top + y_offset;
        let bottom = block.bottom + y_offset;
        if bottom < c.content_top - q(2.0) || top > c.content_bottom + q(2.0) {
            continue;
        }

        match block.kind {
            LayoutKind::Code => {
                gdi::fill_round_rect(
                    dc,
                    Area::new(block.content_x, top, block.content_x + block.content_w, bottom),
                    q(6.0),
                    theme::CODE_BG,
                );
            }
            LayoutKind::Quote => {
                if let Some(bar_x) = block.quote_bar_x {
                    let bar_w = q(3.0).max(2);
                    let bar_top = (top + q(2.0)).min(bottom);
                    let bar_bottom = (bottom - q(2.0)).max(bar_top);
                    gdi::fill_rect(dc, Area::new(bar_x, bar_top, bar_x + bar_w, bar_bottom), theme::ACCENT);
                }
            }
            LayoutKind::Rule => {
                let y = (block.top + y_offset).max(c.content_top);
                if y < c.content_bottom {
                    let bottom_y = (y + q(1.0).max(1)).min(c.content_bottom);
                    gdi::fill_rect(
                        dc,
                        Area::new(block.content_x, y, block.content_x + block.content_w, bottom_y),
                        theme::RULE,
                    );
                }
            }
            _ => {}
        }

        let is_code = block.kind == LayoutKind::Code;
        for run in &block.runs {
            let screen_line_top = run.line_top + y_offset;
            if screen_line_top + run.line_height < c.content_top || screen_line_top > c.content_bottom {
                continue;
            }
            draw_run(dc, fonts, run, y_offset, is_code, hover_link, scale);
        }
        if let Some(marker) = &block.marker {
            let screen_line_top = marker.line_top + y_offset;
            if screen_line_top + marker.line_height >= c.content_top && screen_line_top <= c.content_bottom {
                draw_run(dc, fonts, marker, y_offset, false, None, scale);
            }
        }
    }
}

unsafe fn draw_run(
    dc: HDC,
    fonts: &mut Fonts,
    run: &PlacedRun,
    y_offset: i32,
    in_code_block: bool,
    hover_link: Option<usize>,
    scale: f64,
) {
    if run.text.trim().is_empty() {
        return;
    }
    let is_link = run.link.is_some();
    let hovered = is_link && run.link == hover_link;
    let color = if in_code_block {
        theme::INK
    } else if is_link {
        if hovered {
            theme::ACCENT_DARK
        } else {
            theme::ACCENT
        }
    } else {
        theme::INK
    };

    gdi::text_out(dc, fonts, &run.text, run.x, run.text_top() + y_offset, run.style, color);

    if run.style.underline || (is_link && !in_code_block) {
        let underline_y = run.baseline_y + y_offset + ((1.6 * scale).round() as i32).max(1);
        let thickness = (scale.round() as i32).max(1);
        let x_end = (run.x + run.width).max(run.x);
        // Skip the leading space of wrapped runs so the underline doesn't
        // hang in the margin.
        let lead = run.text.chars().take_while(|c| c.is_whitespace()).count() as i32;
        let lead_px = if lead > 0 && !in_code_block {
            ((run.width as f64) * (lead as f64 / run.text.chars().count().max(1) as f64)).round() as i32
        } else {
            0
        };
        if x_end > run.x + lead_px {
            gdi::fill_rect(
                dc,
                Area::new(run.x + lead_px, underline_y, x_end, underline_y + thickness),
                if hovered { theme::ACCENT_DARK } else { color },
            );
        }
    }
}
