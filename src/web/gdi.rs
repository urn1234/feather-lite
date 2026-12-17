//! Thin GDI layer for the browser shell: font cache, text and shape helpers.
//!
//! GDI drawing calls report errors through BOOL returns that are not interesting
//! for best-effort chrome painting, so this module ignores them wholesale.
#![allow(unused_must_use)]

use std::collections::HashMap;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreatePen, CreateSolidBrush, DeleteDC,
    DeleteObject, DrawTextW, Ellipse, EndPaint, FillRect, GetStockObject, Polyline, RoundRect, SelectObject,
    SetBkMode, SetTextColor, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, DT_CENTER,
    DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, FF_SWISS, FW_BOLD, FW_NORMAL,
    HBITMAP, HDC, HFONT, HGDIOBJ, HOLLOW_BRUSH, HPEN, OUT_DEFAULT_PRECIS, PAINTSTRUCT, PS_SOLID, SRCCOPY, TRANSPARENT,
};

use crate::app::{Area, BrowserApp};

/// Convert 0xRRGGBB to a Windows COLORREF (0x00BBGGRR).
pub fn rgb(hex: u32) -> COLORREF {
    COLORREF(((hex & 0xFF) << 16) | (hex & 0xFF00) | ((hex >> 16) & 0xFF))
}

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

pub fn wide_nul(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FontKey {
    pub px: i32,
    pub bold: bool,
}

impl FontKey {
    pub fn new(px: i32, bold: bool) -> Self {
        Self { px: px.max(9), bold }
    }
}

#[derive(Clone, Copy)]
pub struct FontEntry {
    pub hfont: HFONT,
}

pub struct Fonts {
    map: HashMap<FontKey, FontEntry>,
}

impl Fonts {
    pub fn new() -> Self {
        Self { map: HashMap::new() }
    }

    pub fn entry(&mut self, key: FontKey) -> FontEntry {
        if let Some(entry) = self.map.get(&key) {
            return *entry;
        }
        let face = wide_nul("Segoe UI");
        let weight = if key.bold { FW_BOLD.0 as i32 } else { FW_NORMAL.0 as i32 };
        let pitch = u32::from(FF_SWISS.0) | u32::from(DEFAULT_PITCH.0);
        let hfont = unsafe {
            CreateFontW(
                -key.px,
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                pitch,
                PCWSTR(face.as_ptr()),
            )
        };
        let entry = FontEntry { hfont };
        self.map.insert(key, entry);
        entry
    }
}

impl Drop for Fonts {
    fn drop(&mut self) {
        unsafe {
            for (_, entry) in self.map.drain() {
                if !entry.hfont.0.is_null() {
                    DeleteObject(HGDIOBJ(entry.hfont.0));
                }
            }
        }
    }
}

pub unsafe fn fill_rect(hdc: HDC, area: Area, color: u32) {
    if area.w() <= 0 || area.h() <= 0 {
        return;
    }
    let brush = CreateSolidBrush(rgb(color));
    if brush.0.is_null() {
        return;
    }
    let rect = RECT { left: area.l, top: area.t, right: area.r, bottom: area.b };
    FillRect(hdc, &rect, brush);
    DeleteObject(HGDIOBJ(brush.0));
}

pub unsafe fn fill_round_rect(hdc: HDC, area: Area, radius: i32, color: u32) {
    if area.w() <= 0 || area.h() <= 0 {
        return;
    }
    let brush = CreateSolidBrush(rgb(color));
    let pen = CreatePen(PS_SOLID, 1, rgb(color));
    if brush.0.is_null() || pen.0.is_null() {
        if !brush.0.is_null() {
            DeleteObject(HGDIOBJ(brush.0));
        }
        if !pen.0.is_null() {
            DeleteObject(HGDIOBJ(pen.0));
        }
        return;
    }
    let old_brush = SelectObject(hdc, HGDIOBJ(brush.0));
    let old_pen = SelectObject(hdc, HGDIOBJ(pen.0));
    let d = radius.max(0) * 2;
    RoundRect(hdc, area.l, area.t, area.r, area.b, d, d);
    SelectObject(hdc, old_pen);
    SelectObject(hdc, old_brush);
    DeleteObject(HGDIOBJ(pen.0));
    DeleteObject(HGDIOBJ(brush.0));
}

pub unsafe fn stroke_round_rect(hdc: HDC, area: Area, radius: i32, color: u32, thickness: i32) {
    if area.w() <= 0 || area.h() <= 0 {
        return;
    }
    let thickness = thickness.max(1);
    let pen = CreatePen(PS_SOLID, thickness, rgb(color));
    if pen.0.is_null() {
        return;
    }
    let inset = thickness / 2;
    let area = Area::new(area.l + inset, area.t + inset, area.r - inset, area.b - inset);
    if area.w() <= 0 || area.h() <= 0 {
        DeleteObject(HGDIOBJ(pen.0));
        return;
    }
    let old_pen = SelectObject(hdc, HGDIOBJ(pen.0));
    let old_brush = SelectObject(hdc, GetStockObject(HOLLOW_BRUSH));
    let d = radius.max(0) * 2;
    RoundRect(hdc, area.l, area.t, area.r, area.b, d, d);
    SelectObject(hdc, old_brush);
    SelectObject(hdc, old_pen);
    DeleteObject(HGDIOBJ(pen.0));
}

pub unsafe fn fill_ellipse(hdc: HDC, area: Area, color: u32) {
    if area.w() <= 0 || area.h() <= 0 {
        return;
    }
    let brush = CreateSolidBrush(rgb(color));
    let pen = CreatePen(PS_SOLID, 1, rgb(color));
    if brush.0.is_null() || pen.0.is_null() {
        if !brush.0.is_null() {
            DeleteObject(HGDIOBJ(brush.0));
        }
        if !pen.0.is_null() {
            DeleteObject(HGDIOBJ(pen.0));
        }
        return;
    }
    let old_brush = SelectObject(hdc, HGDIOBJ(brush.0));
    let old_pen = SelectObject(hdc, HGDIOBJ(pen.0));
    Ellipse(hdc, area.l, area.t, area.r, area.b);
    SelectObject(hdc, old_pen);
    SelectObject(hdc, old_brush);
    DeleteObject(HGDIOBJ(pen.0));
    DeleteObject(HGDIOBJ(brush.0));
}

pub struct StrokeStyle {
    pub color: u32,
    pub width: i32,
}

unsafe fn with_pen<T>(hdc: HDC, color: u32, width: i32, f: impl FnOnce() -> T) -> T {
    let pen: HPEN = CreatePen(PS_SOLID, width.max(1), rgb(color));
    if pen.0.is_null() {
        return f();
    }
    let old = SelectObject(hdc, HGDIOBJ(pen.0));
    let out = f();
    SelectObject(hdc, old);
    DeleteObject(HGDIOBJ(pen.0));
    out
}

pub unsafe fn polyline(hdc: HDC, pts: &[(i32, i32)], style: StrokeStyle) {
    let points: Vec<POINT> = pts.iter().map(|&(x, y)| POINT { x, y }).collect();
    with_pen(hdc, style.color, style.width, || {
        Polyline(hdc, &points);
    });
}

pub const ALIGN_LEFT: u32 = 0;
pub const ALIGN_CENTER: u32 = 1;
pub const ALIGN_RIGHT: u32 = 2;

pub unsafe fn text_box(
    hdc: HDC,
    fonts: &mut Fonts,
    text: &str,
    area: Area,
    key: FontKey,
    color: u32,
    align: u32,
) {
    if text.is_empty() || area.w() <= 0 || area.h() <= 0 {
        return;
    }
    let entry = fonts.entry(key);
    if entry.hfont.0.is_null() {
        return;
    }
    let mut wt = wide(text);
    let mut rect = RECT { left: area.l, top: area.t, right: area.r, bottom: area.b };
    let old = SelectObject(hdc, HGDIOBJ(entry.hfont.0));
    SetTextColor(hdc, rgb(color));
    SetBkMode(hdc, TRANSPARENT);
    let alignment = match align {
        ALIGN_CENTER => DT_CENTER,
        ALIGN_RIGHT => DT_RIGHT,
        _ => DT_LEFT,
    };
    let format = DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS | alignment;
    DrawTextW(hdc, &mut wt, &mut rect, format);
    SelectObject(hdc, old);
}

// ---------------------------------------------------------------------------
// Double-buffered painting entry point for the main window.
// ---------------------------------------------------------------------------

pub unsafe fn paint_window(app: &mut BrowserApp) {
    let mut ps: PAINTSTRUCT = std::mem::zeroed();
    let hdc = BeginPaint(app.hwnd, &mut ps);
    if app.width > 0 && app.height > 0 && !hdc.0.is_null() {
        if ensure_backbuffer(app, hdc) {
            crate::render::render(app, app.back_dc);
            let _ = BitBlt(hdc, 0, 0, app.width, app.height, Some(app.back_dc), 0, 0, SRCCOPY);
        } else {
            crate::render::render(app, hdc);
        }
    }
    EndPaint(app.hwnd, &ps);
}

unsafe fn ensure_backbuffer(app: &mut BrowserApp, target: HDC) -> bool {
    let w = app.width.max(1);
    let h = app.height.max(1);
    if !app.back_dc.0.is_null() && !app.back_bmp.0.is_null() && app.back_w == w && app.back_h == h {
        return true;
    }
    release_backbuffer(app);
    let mem_dc = CreateCompatibleDC(Some(target));
    if mem_dc.0.is_null() {
        return false;
    }
    let bmp: HBITMAP = CreateCompatibleBitmap(target, w, h);
    if bmp.0.is_null() {
        DeleteDC(mem_dc);
        return false;
    }
    let old = SelectObject(mem_dc, HGDIOBJ(bmp.0));
    app.back_dc = mem_dc;
    app.back_bmp = bmp;
    app.back_old = old;
    app.back_w = w;
    app.back_h = h;
    true
}

pub unsafe fn release_backbuffer(app: &mut BrowserApp) {
    if !app.back_dc.0.is_null() {
        if !app.back_old.0.is_null() {
            SelectObject(app.back_dc, app.back_old);
            app.back_old = HGDIOBJ(std::ptr::null_mut());
        }
        if !app.back_bmp.0.is_null() {
            DeleteObject(HGDIOBJ(app.back_bmp.0));
            app.back_bmp = HBITMAP(std::ptr::null_mut());
        }
        DeleteDC(app.back_dc);
        app.back_dc = HDC(std::ptr::null_mut());
    }
    app.back_w = 0;
    app.back_h = 0;
}
