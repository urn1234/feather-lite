//! Thin GDI helpers: font cache, text measurement and primitive drawing.

use std::collections::HashMap;

use windows_sys::Win32::Foundation::{COLORREF, RECT, SIZE};
use windows_sys::Win32::Graphics::Gdi::{
    CreateFontW, CreatePen, CreateSolidBrush, DeleteObject, DrawTextW, Ellipse, FillRect, GetDC, GetStockObject,
    GetTextExtentPoint32W, GetTextMetricsW, ReleaseDC, RoundRect, SelectObject, SetBkMode, SetTextColor, TextOutW,
    HBITMAP, HDC, HFONT, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, DT_CENTER,
    DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, FF_MODERN, FF_SWISS, FW_BOLD,
    FW_NORMAL, HOLLOW_BRUSH, OUT_DEFAULT_PRECIS, PS_SOLID, TEXTMETRICW, TRANSPARENT,
};

use crate::layout::{FontMetrics, Measurer, StyleKey};
use crate::ui::app::Area;

/// Convert a 0xRRGGBB color to a Windows COLORREF (0x00BBGGRR).
pub fn rgb(hex: u32) -> COLORREF {
    let r = (hex >> 16) & 0xFF;
    let g = (hex >> 8) & 0xFF;
    let b = hex & 0xFF;
    r | (g << 8) | (b << 16)
}

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

pub fn wide_nul(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[derive(Debug, Clone, Copy)]
pub struct FontEntry {
    pub hfont: HFONT,
    pub ascent: i32,
    pub descent: i32,
}

pub struct Fonts {
    dc: HDC,
    map: HashMap<StyleKey, FontEntry>,
}

impl Fonts {
    pub fn new() -> Self {
        let dc = unsafe { GetDC(0) };
        Self {
            dc,
            map: HashMap::new(),
        }
    }

    /// Look up or create the GDI font for a style. Link/underline are paint
    /// decorations, so they don't produce separate fonts.
    pub fn entry(&mut self, style: StyleKey) -> FontEntry {
        let key = StyleKey {
            px: style.px.max(1),
            bold: style.bold,
            italic: style.italic,
            mono: style.mono,
            underline: false,
            link: false,
        };
        if let Some(entry) = self.map.get(&key) {
            return *entry;
        }

        let face = if key.mono {
            wide_nul("Consolas")
        } else {
            wide_nul("Segoe UI")
        };
        let weight: i32 = if key.bold { FW_BOLD as i32 } else { FW_NORMAL as i32 };
        let italic = u32::from(key.italic);
        let family: u32 = if key.mono {
            u32::from(FF_MODERN)
        } else {
            u32::from(FF_SWISS)
        };
        let pitch = family | u32::from(DEFAULT_PITCH);
        let hfont = unsafe {
            CreateFontW(
                -key.px,
                0,
                0,
                0,
                weight,
                italic,
                0,
                0,
                u32::from(DEFAULT_CHARSET),
                u32::from(OUT_DEFAULT_PRECIS),
                u32::from(CLIP_DEFAULT_PRECIS),
                u32::from(CLEARTYPE_QUALITY),
                pitch,
                face.as_ptr(),
            )
        };

        let mut ascent = key.px;
        let mut descent = key.px / 4;
        unsafe {
            if hfont != 0 && self.dc != 0 {
                let old = SelectObject(self.dc, hfont);
                let mut tm: TEXTMETRICW = std::mem::zeroed();
                if GetTextMetricsW(self.dc, &mut tm) != 0 {
                    ascent = tm.tmAscent;
                    descent = tm.tmDescent;
                }
                SelectObject(self.dc, old);
            }
        }
        let entry = FontEntry {
            hfont,
            ascent,
            descent,
        };
        self.map.insert(key, entry);
        entry
    }
}

impl Drop for Fonts {
    fn drop(&mut self) {
        unsafe {
            for (_, entry) in self.map.drain() {
                if entry.hfont != 0 {
                    DeleteObject(entry.hfont);
                }
            }
            if self.dc != 0 {
                ReleaseDC(0, self.dc);
            }
        }
    }
}

pub struct GdiMeasurer<'a> {
    pub fonts: &'a mut Fonts,
}

impl Measurer for GdiMeasurer<'_> {
    fn measure(&mut self, text: &str, style: StyleKey) -> FontMetrics {
        let entry = self.fonts.entry(style);
        let wt = wide(text);
        let mut size = SIZE { cx: 0, cy: 0 };
        unsafe {
            let old = SelectObject(self.fonts.dc, entry.hfont);
            GetTextExtentPoint32W(
                self.fonts.dc,
                if wt.is_empty() { std::ptr::null() } else { wt.as_ptr() },
                wt.len() as i32,
                &mut size,
            );
            SelectObject(self.fonts.dc, old);
        }
        FontMetrics {
            width: size.cx,
            ascent: entry.ascent,
            descent: entry.descent,
        }
    }
}

pub unsafe fn fill_rect(hdc: HDC, area: Area, color: u32) {
    if area.w() <= 0 || area.h() <= 0 {
        return;
    }
    let brush = CreateSolidBrush(rgb(color));
    if brush == 0 {
        return;
    }
    let rect = RECT {
        left: area.l,
        top: area.t,
        right: area.r,
        bottom: area.b,
    };
    FillRect(hdc, &rect, brush);
    DeleteObject(brush);
}

pub unsafe fn fill_round_rect(hdc: HDC, area: Area, radius: i32, color: u32) {
    if area.w() <= 0 || area.h() <= 0 {
        return;
    }
    let brush = CreateSolidBrush(rgb(color));
    let pen = CreatePen(PS_SOLID, 1, rgb(color));
    if brush == 0 || pen == 0 {
        if brush != 0 {
            DeleteObject(brush);
        }
        if pen != 0 {
            DeleteObject(pen);
        }
        return;
    }
    let old_brush = SelectObject(hdc, brush);
    let old_pen = SelectObject(hdc, pen);
    let radius = radius.max(0) * 2;
    RoundRect(hdc, area.l, area.t, area.r, area.b, radius, radius);
    SelectObject(hdc, old_pen);
    SelectObject(hdc, old_brush);
    DeleteObject(pen);
    DeleteObject(brush);
}

pub unsafe fn stroke_round_rect(hdc: HDC, area: Area, radius: i32, color: u32, thickness: i32) {
    if area.w() <= 0 || area.h() <= 0 {
        return;
    }
    let pen = CreatePen(PS_SOLID, thickness.max(1), rgb(color));
    if pen == 0 {
        return;
    }
    // Inflate slightly so the stroke sits inside the rounded box instead of
    // straddling its edge.
    let inset = thickness.max(1) / 2;
    let area = Area::new(area.l + inset, area.t + inset, area.r - inset, area.b - inset);
    if area.w() <= 0 || area.h() <= 0 {
        DeleteObject(pen);
        return;
    }
    let old_pen = SelectObject(hdc, pen);
    let old_brush = SelectObject(hdc, GetStockObject(HOLLOW_BRUSH));
    let radius = radius.max(0) * 2;
    RoundRect(hdc, area.l, area.t, area.r, area.b, radius, radius);
    SelectObject(hdc, old_brush);
    SelectObject(hdc, old_pen);
    DeleteObject(pen);
}

#[allow(dead_code)]
pub unsafe fn fill_ellipse(hdc: HDC, area: Area, color: u32) {
    if area.w() <= 0 || area.h() <= 0 {
        return;
    }
    let brush = CreateSolidBrush(rgb(color));
    let pen = CreatePen(PS_SOLID, 1, rgb(color));
    if brush == 0 || pen == 0 {
        if brush != 0 {
            DeleteObject(brush);
        }
        if pen != 0 {
            DeleteObject(pen);
        }
        return;
    }
    let old_brush = SelectObject(hdc, brush);
    let old_pen = SelectObject(hdc, pen);
    Ellipse(hdc, area.l, area.t, area.r, area.b);
    SelectObject(hdc, old_pen);
    SelectObject(hdc, old_brush);
    DeleteObject(pen);
    DeleteObject(brush);
}

/// Draw UTF-16 text with the specified font. `x` is the left edge, `top` the top of the ascent box.
pub unsafe fn text_out(hdc: HDC, fonts: &mut Fonts, text: &str, x: i32, top: i32, style: StyleKey, color: u32) {
    if text.is_empty() {
        return;
    }
    let entry = fonts.entry(style);
    if entry.hfont == 0 {
        return;
    }
    let wt = wide(text);
    let old = SelectObject(hdc, entry.hfont);
    SetTextColor(hdc, rgb(color));
    SetBkMode(hdc, TRANSPARENT as i32);
    TextOutW(hdc, x, top, wt.as_ptr(), wt.len() as i32);
    SelectObject(hdc, old);
}

pub const ALIGN_LEFT: u32 = 0;
pub const ALIGN_CENTER: u32 = 1;
pub const ALIGN_RIGHT: u32 = 2;

/// Draw a single line of UI text clipped inside `area` with ellipsis on overflow.
pub unsafe fn text_box(
    hdc: HDC,
    fonts: &mut Fonts,
    text: &str,
    area: Area,
    style: StyleKey,
    color: u32,
    align: u32,
) {
    if text.is_empty() || area.w() <= 0 || area.h() <= 0 {
        return;
    }
    let entry = fonts.entry(style);
    if entry.hfont == 0 {
        return;
    }
    let wt = wide(text);
    let mut rect = RECT {
        left: area.l,
        top: area.t,
        right: area.r,
        bottom: area.b,
    };
    let old = SelectObject(hdc, entry.hfont);
    SetTextColor(hdc, rgb(color));
    SetBkMode(hdc, TRANSPARENT as i32);
    let alignment = match align {
        ALIGN_CENTER => DT_CENTER,
        ALIGN_RIGHT => DT_RIGHT,
        _ => DT_LEFT,
    };
    let format = DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS | alignment;
    DrawTextW(hdc, wt.as_ptr(), wt.len() as i32, &mut rect, format);
    SelectObject(hdc, old);
}

/// Ensure a type-checked HBITMAP is used (kept for callers that store bitmaps).
#[allow(dead_code)]
pub type StoredBitmap = HBITMAP;
