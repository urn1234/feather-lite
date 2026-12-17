//! Application state, navigation history, scrolling and hit testing.

use std::time::Instant;

use windows_sys::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{CreateSolidBrush, InvalidateRect};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetFocus, SetFocus};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetWindowTextLengthW, GetWindowTextW, KillTimer, LoadCursorW, PostMessageW, SetCursor, SetTimer, SetWindowTextW,
    IDC_ARROW, IDC_HAND, SW_SHOWNORMAL,
};

use crate::layout::{logical_px, Layout, StyleKey};
use crate::loader::{self, LoadedPage};
use crate::model::Page;
use crate::ui::gdi::{self, Fonts, GdiMeasurer};
use crate::urls;

pub const APP_NAME: &str = "Feather Lite";
pub const TIMER_LOADING: usize = 1;
pub const WM_APP_LOADED: u32 = 0x8000 + 1;
pub const WM_APP_NAVIGATE: u32 = 0x8000 + 2;
pub const WM_APP_BACK: u32 = 0x8000 + 3;
pub const WM_APP_FORWARD: u32 = 0x8000 + 4;
pub const WM_APP_RELOAD: u32 = 0x8000 + 5;

const MAX_HISTORY: usize = 32;

pub mod theme {
    pub const PAPER: u32 = 0xF7F4EC;
    pub const TOOLBAR: u32 = 0xEAE5DA;
    pub const STATUS_BG: u32 = 0xE2DCCF;
    pub const BORDER: u32 = 0xD2CABC;
    pub const BORDER_STRONG: u32 = 0xBFB5A4;
    pub const INK: u32 = 0x24211C;
    pub const MUTED: u32 = 0x6F675B;
    pub const ACCENT: u32 = 0x0F766E;
    pub const ACCENT_DARK: u32 = 0x0A534E;
    pub const WHITE: u32 = 0xFFFFFF;
    pub const CODE_BG: u32 = 0xECE7DA;
    pub const RULE: u32 = 0xD6CFC1;
    pub const BUTTON_HOVER: u32 = 0xDCD5C7;
    pub const BUTTON_DISABLED: u32 = 0xB4AC9D;
    pub const SCROLLBAR: u32 = 0xC3BBAC;
    pub const SCROLLBAR_HOVER: u32 = 0xA79D8B;
    pub const SELECTION: u32 = 0xB7DDD6;
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Area {
    pub l: i32,
    pub t: i32,
    pub r: i32,
    pub b: i32,
}

impl Area {
    pub fn new(l: i32, t: i32, r: i32, b: i32) -> Self {
        Self { l, t, r, b }
    }

    pub fn w(&self) -> i32 {
        (self.r - self.l).max(0)
    }

    pub fn h(&self) -> i32 {
        (self.b - self.t).max(0)
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.l && x < self.r && y >= self.t && y < self.b
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Chrome {
    pub toolbar_h: i32,
    pub status_h: i32,
    pub back: Area,
    pub forward: Area,
    pub reload: Area,
    pub home: Area,
    pub open: Area,
    pub address: Area,
    pub edit: Area,
    pub content_top: i32,
    pub content_bottom: i32,
    pub content_h: i32,
    pub status: Area,
}

pub fn chrome(width: i32, height: i32, scale: f64) -> Chrome {
    let s = |v: f64| -> i32 { (v * scale).round() as i32 };
    let pad = s(10.0);
    let toolbar_h = s(52.0);
    let button = s(34.0);
    let gap = s(2.0);
    let button_top = (toolbar_h - button) / 2;

    let back = Area::new(pad, button_top, pad + button, button_top + button);
    let forward = Area::new(back.r + gap, button_top, back.r + gap + button, button_top + button);
    let reload = Area::new(forward.r + gap, button_top, forward.r + gap + button, button_top + button);
    let home = Area::new(reload.r + gap, button_top, reload.r + gap + button, button_top + button);

    let open_w = s(82.0);
    let open_h = s(32.0);
    let open_top = (toolbar_h - open_h) / 2;
    let open = Area::new(width - pad - open_w, open_top, width - pad, open_top + open_h);

    let addr_l = home.r + s(10.0);
    let addr_r = (open.l - s(8.0)).max(addr_l + s(80.0));
    let address = Area::new(addr_l, open_top, addr_r, open_top + open_h);
    let edit = Area::new(address.l + s(11.0), address.t + s(5.0), address.r - s(11.0), address.b - s(5.0));

    let status_h = s(24.0);
    let content_top = toolbar_h;
    let content_bottom = (height - status_h).max(content_top);
    let status = Area::new(0, content_bottom, width, height);

    Chrome {
        toolbar_h,
        status_h,
        back,
        forward,
        reload,
        home,
        open,
        address,
        edit,
        content_top,
        content_bottom,
        content_h: (content_bottom - content_top).max(0),
        status,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonId {
    Back,
    Forward,
    Reload,
    Home,
    Open,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollbarHit {
    Thumb { offset: i32 },
    PageUp,
    PageDown,
}

#[derive(Debug, Clone, Copy)]
pub struct ScrollGeometry {
    pub track: Area,
    pub thumb: Area,
    pub max_scroll: i32,
}

#[derive(Debug, Clone)]
pub struct HistoryEntry {
    pub url: String,
    pub page: Page,
    pub scroll_y: i32,
    pub note: Option<String>,
}

#[derive(Debug, Clone)]
struct LoadingState {
    url: String,
    host: String,
    push: bool,
}

impl LoadingState {
    fn replace(&self) -> bool {
        !self.push
    }
}

pub struct App {
    pub hwnd: HWND,
    pub edit_hwnd: HWND,
    pub width: i32,
    pub height: i32,
    pub scale: f64,

    pub history: Vec<HistoryEntry>,
    pub cursor: usize,
    pub layout: Option<Layout>,
    pub scroll_y: i32,
    pub wheel_remainder: f64,

    loading: Option<LoadingState>,
    generation: u64,
    pub load_anim: u64,
    pub last_load_started: Option<Instant>,

    pub fonts: Fonts,
    pub edit_brush: isize,
    pub back_dc: isize,
    pub back_bmp: isize,
    pub back_old: isize,
    pub back_w: i32,
    pub back_h: i32,

    pub hover_button: Option<ButtonId>,
    pub hover_link: Option<usize>,
    pub hover_scrollbar: bool,
    pub cursor_hand: bool,
    pub mouse_x: i32,
    pub mouse_y: i32,
    pub mouse_inside: bool,
    pub tracking_mouse: bool,
    pub scrollbar_drag: Option<i32>,
}

pub fn get_edit_text(hwnd: HWND) -> String {
    unsafe {
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; len as usize + 1];
        let copied = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        if copied <= 0 {
            return String::new();
        }
        String::from_utf16_lossy(&buf[..copied as usize])
    }
}

pub fn format_bytes(bytes: usize) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.2} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

fn spawn_load(hwnd: HWND, generation: u64, url: String) {
    std::thread::spawn(move || {
        let result = loader::load(&url);
        let raw = Box::into_raw(Box::new(result)) as LPARAM;
        let posted = unsafe { PostMessageW(hwnd, WM_APP_LOADED, generation as WPARAM, raw) };
        if posted == 0 {
            unsafe {
                drop(Box::from_raw(raw as *mut Result<LoadedPage, String>));
            }
        }
    });
}

impl App {
    pub fn new(hwnd: HWND, edit_hwnd: HWND, width: i32, height: i32, scale: f64) -> Self {
        let fonts = Fonts::new();
        let edit_brush = unsafe { CreateSolidBrush(gdi::rgb(theme::WHITE)) };
        let page = loader::home_page();
        let url = page.url.clone();
        let entry = HistoryEntry {
            url: url.clone(),
            page,
            scroll_y: 0,
            note: None,
        };
        let mut app = Self {
            hwnd,
            edit_hwnd,
            width,
            height,
            scale,
            history: vec![entry],
            cursor: 0,
            layout: None,
            scroll_y: 0,
            wheel_remainder: 0.0,
            loading: None,
            generation: 0,
            load_anim: 0,
            last_load_started: None,
            fonts,
            edit_brush,
            back_dc: 0,
            back_bmp: 0,
            back_old: 0,
            back_w: 0,
            back_h: 0,
            hover_button: None,
            hover_link: None,
            hover_scrollbar: false,
            cursor_hand: false,
            mouse_x: 0,
            mouse_y: 0,
            mouse_inside: false,
            tracking_mouse: false,
            scrollbar_drag: None,
        };
        app.rebuild_layout();
        app.update_title();
        app.set_address_text(&url);
        app
    }

    pub fn chrome(&self) -> Chrome {
        chrome(self.width, self.height, self.scale)
    }

    pub fn invalidate(&self) {
        unsafe {
            InvalidateRect(self.hwnd, std::ptr::null(), 0);
        }
    }

    pub fn is_loading(&self) -> bool {
        self.loading.is_some()
    }

    pub fn current_entry(&self) -> &HistoryEntry {
        &self.history[self.cursor]
    }

    pub fn current_url(&self) -> String {
        self.current_entry().url.clone()
    }

    pub fn on_resize(&mut self) {
        if self.width <= 100 || self.height <= 100 {
            return;
        }
        let c = self.chrome();
        unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::MoveWindow(
                self.edit_hwnd,
                c.edit.l,
                c.edit.t,
                c.edit.w(),
                c.edit.h(),
                1,
            );
        }
        self.rebuild_layout();
        self.refresh_hover();
        self.invalidate();
    }

    pub fn rebuild_layout(&mut self) {
        if self.width <= 100 {
            return;
        }
        let viewport_width = self.width;
        let scale = self.scale;
        let layout = {
            let page = &self.history[self.cursor].page;
            let mut measurer = GdiMeasurer {
                fonts: &mut self.fonts,
            };
            Layout::new(&page.blocks, viewport_width, scale, &mut measurer)
        };
        self.layout = Some(layout);
        self.clamp_scroll();
    }

    fn clamp_scroll(&mut self) {
        let view_h = self.chrome().content_h;
        let max_scroll = self.layout.as_ref().map(|l| l.max_scroll(view_h)).unwrap_or(0);
        self.scroll_y = self.scroll_y.clamp(0, max_scroll.max(0));
    }

    fn update_title(&self) {
        let title = if let Some(load) = &self.loading {
            format!("Loading {}… — {APP_NAME}", load.host)
        } else {
            let page_title = self.current_entry().page.title.trim();
            let short: String = page_title.chars().take(90).collect();
            if short.eq_ignore_ascii_case(APP_NAME) {
                APP_NAME.to_string()
            } else {
                format!("{short} — {APP_NAME}")
            }
        };
        let wt = gdi::wide_nul(&title);
        unsafe {
            SetWindowTextW(self.hwnd, wt.as_ptr());
        }
    }

    fn set_address_text(&self, text: &str) {
        let wt = gdi::wide_nul(text);
        unsafe {
            SetWindowTextW(self.edit_hwnd, wt.as_ptr());
        }
    }

    // ----- Navigation -------------------------------------------------------

    pub fn submit_address_from_edit(&mut self) {
        let raw = get_edit_text(self.edit_hwnd);
        self.submit_address(&raw);
    }

    pub fn submit_address(&mut self, raw: &str) {
        let Some(url) = urls::normalize_input(raw) else {
            // Empty input: put the current address back.
            let current = self.current_url();
            self.set_address_text(&current);
            return;
        };
        self.start_navigation(url, false);
    }

    fn start_navigation(&mut self, url: String, replace: bool) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let host = urls::display_host(&url);
        let host = if host.is_empty() { url.clone() } else { host };
        self.loading = Some(LoadingState {
            url: url.clone(),
            host,
            push: !replace,
        });
        self.last_load_started = Some(Instant::now());
        self.load_anim = 0;
        self.wheel_remainder = 0.0;
        self.hover_link = None;
        if !replace {
            self.scroll_y = 0;
        }
        self.set_address_text(&url);
        let loading_title = format!("Loading… — {APP_NAME}");
        let wt = gdi::wide_nul(&loading_title);
        unsafe {
            SetWindowTextW(self.hwnd, wt.as_ptr());
            SetTimer(self.hwnd, TIMER_LOADING, 50, None);
        }
        self.refresh_hover();
        self.invalidate();
        spawn_load(self.hwnd, generation, url);
    }

    pub fn reload(&mut self) {
        if self.is_loading() {
            if let Some(load) = &self.loading {
                let target = load.url.clone();
                let replace = load.replace();
                self.start_navigation(target, replace);
            }
            return;
        }
        let target = self.current_url();
        self.start_navigation(target, true);
    }

    pub fn go_home(&mut self) {
        if self.is_loading() || self.current_url() != urls::HOME_URL {
            self.start_navigation(urls::HOME_URL.to_string(), false);
        }
    }

    fn cancel_loading(&mut self) {
        if self.loading.take().is_some() {
            self.generation = self.generation.wrapping_add(1);
            self.load_anim = 0;
            unsafe {
                KillTimer(self.hwnd, TIMER_LOADING);
            }
        }
    }

    pub fn go_back(&mut self) {
        if self.is_loading() {
            self.cancel_loading();
            self.set_address_text(&self.current_url());
            self.update_title();
        }
        if self.cursor > 0 {
            self.history[self.cursor].scroll_y = self.scroll_y;
            self.cursor -= 1;
            self.restore_current_entry();
        } else {
            self.refresh_hover();
            self.invalidate();
        }
    }

    pub fn go_forward(&mut self) {
        if self.is_loading() {
            self.cancel_loading();
            self.set_address_text(&self.current_url());
            self.update_title();
        }
        if self.cursor + 1 < self.history.len() {
            self.history[self.cursor].scroll_y = self.scroll_y;
            self.cursor += 1;
            self.restore_current_entry();
        } else {
            self.refresh_hover();
            self.invalidate();
        }
    }

    fn restore_current_entry(&mut self) {
        self.scroll_y = self.history[self.cursor].scroll_y;
        self.wheel_remainder = 0.0;
        self.hover_link = None;
        self.scrollbar_drag = None;
        let url = self.history[self.cursor].url.clone();
        self.set_address_text(&url);
        self.rebuild_layout();
        self.update_title();
        self.refresh_hover();
        self.invalidate();
    }

    pub fn finish_load(&mut self, generation: u64, result: Result<LoadedPage, String>) {
        if generation != self.generation {
            return;
        }
        let Some(state) = self.loading.take() else {
            return;
        };
        self.load_anim = 0;
        unsafe {
            KillTimer(self.hwnd, TIMER_LOADING);
        }

        let loaded = match result {
            Ok(loaded) => loaded,
            Err(message) => LoadedPage {
                page: Page::notice(&state.url, "This page couldn't be loaded", &message),
                note: None,
            },
        };
        let entry = HistoryEntry {
            url: loaded.page.url.clone(),
            page: loaded.page,
            scroll_y: 0,
            note: loaded.note,
        };

        if state.replace() && !self.history.is_empty() {
            self.history[self.cursor] = entry;
        } else {
            self.history.truncate(self.cursor + 1);
            self.history.push(entry);
            self.cursor = self.history.len() - 1;
            if self.history.len() > MAX_HISTORY {
                let remove = self.history.len() - MAX_HISTORY;
                self.history.drain(0..remove);
                self.cursor = self.cursor.saturating_sub(remove);
            }
        }

        self.scroll_y = 0;
        self.wheel_remainder = 0.0;
        self.hover_link = None;
        let final_url = self.history[self.cursor].url.clone();
        let edit_focused = unsafe { GetFocus() == self.edit_hwnd };
        if !edit_focused {
            self.set_address_text(&final_url);
        }
        self.rebuild_layout();
        self.update_title();
        self.refresh_hover();
        self.invalidate();
    }

    pub fn on_timer(&mut self) {
        if self.loading.is_some() {
            self.load_anim = self.load_anim.wrapping_add(1);
            self.invalidate();
        } else {
            unsafe {
                KillTimer(self.hwnd, TIMER_LOADING);
            }
        }
    }

    pub fn activate_link(&mut self, index: usize) {
        let page = &self.current_entry().page;
        let Some(target) = page.links.get(index).cloned() else {
            return;
        };
        let current = page.url.clone();

        // A web page must never be able to make a reader open local files.
        if urls::is_file_url(&target) && urls::is_web_url(&current) {
            return;
        }
        // Fragment-only jumps within the current document aren't supported yet.
        if urls::without_fragment(&target) == urls::without_fragment(&current) {
            return;
        }
        self.start_navigation(target, false);
    }

    pub fn open_external(&mut self) {
        if self.is_loading() {
            return;
        }
        let url = self.current_url();
        if url.is_empty() || urls::scheme_of(&url) == "feather" {
            return;
        }
        let op = gdi::wide_nul("open");
        let file = gdi::wide_nul(&url);
        unsafe {
            ShellExecuteW(self.hwnd, op.as_ptr(), file.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL);
        }
    }

    // ----- Scrolling --------------------------------------------------------

    pub fn scroll_geometry(&self) -> Option<ScrollGeometry> {
        let layout = self.layout.as_ref()?;
        let c = self.chrome();
        let view_h = c.content_h;
        let max_scroll = layout.max_scroll(view_h);
        if max_scroll <= 0 {
            return None;
        }
        let s = |v: f64| -> i32 { (v * self.scale).round() as i32 };
        let track = Area::new(
            self.width - s(11.0),
            c.content_top + s(6.0),
            self.width - s(3.0),
            c.content_bottom - s(6.0),
        );
        let track_h = track.h().max(1);
        let thumb_h = ((view_h as f64 / layout.content_height as f64) * track_h as f64).round() as i32;
        let thumb_h = thumb_h.clamp(s(36.0), track_h);
        let free = (track_h - thumb_h) as f64;
        let top = track.t + (free * self.scroll_y as f64 / max_scroll as f64).round() as i32;
        let thumb = Area::new(track.l, top, track.r, top + thumb_h);
        Some(ScrollGeometry {
            track,
            thumb,
            max_scroll,
        })
    }

    pub fn set_scroll(&mut self, value: i32) {
        let view_h = self.chrome().content_h;
        let max_scroll = self.layout.as_ref().map(|l| l.max_scroll(view_h)).unwrap_or(0);
        let new_value = value.clamp(0, max_scroll.max(0));
        if new_value != self.scroll_y {
            self.scroll_y = new_value;
            self.refresh_hover();
            self.invalidate();
        }
    }

    pub fn scroll_by(&mut self, delta: i32) {
        let target = self.scroll_y.saturating_add(delta);
        self.set_scroll(target);
    }

    pub fn scroll_wheel(&mut self, wheel_delta: i32) {
        // One standard wheel notch (120) moves about 78 logical pixels.
        self.wheel_remainder += -(wheel_delta as f64) * 0.65 * self.scale;
        let pixels = self.wheel_remainder.trunc() as i32;
        self.wheel_remainder -= pixels as f64;
        if pixels != 0 {
            self.scroll_by(pixels);
        }
    }

    pub fn line_step(&self) -> i32 {
        (44.0 * self.scale).round() as i32
    }

    pub fn page_up(&mut self) {
        let step = (self.chrome().content_h as f64 * 0.9) as i32;
        self.scroll_by(-step.max(40));
    }

    pub fn page_down(&mut self) {
        let step = (self.chrome().content_h as f64 * 0.9) as i32;
        self.scroll_by(step.max(40));
    }

    pub fn scroll_to_top(&mut self) {
        self.set_scroll(0);
    }

    pub fn scroll_to_bottom(&mut self) {
        let view_h = self.chrome().content_h;
        let max_scroll = self.layout.as_ref().map(|l| l.max_scroll(view_h)).unwrap_or(0);
        self.set_scroll(max_scroll.max(0));
    }

    pub fn update_scrollbar_drag(&mut self, y: i32) {
        let Some(offset) = self.scrollbar_drag else {
            return;
        };
        let Some(geo) = self.scroll_geometry() else {
            return;
        };
        let travel = geo.track.h() - geo.thumb.h();
        if travel <= 0 {
            return;
        }
        let pos = (y - offset - geo.track.t).clamp(0, travel);
        let value = (pos as f64 / travel as f64 * geo.max_scroll as f64).round() as i32;
        self.set_scroll(value);
    }

    // ----- Hover & buttons --------------------------------------------------

    pub fn button_at(&self, x: i32, y: i32) -> Option<ButtonId> {
        if self.width <= 100 {
            return None;
        }
        let c = self.chrome();
        if y >= c.toolbar_h {
            return None;
        }
        for (id, area) in [
            (ButtonId::Back, c.back),
            (ButtonId::Forward, c.forward),
            (ButtonId::Reload, c.reload),
            (ButtonId::Home, c.home),
            (ButtonId::Open, c.open),
        ] {
            if area.contains(x, y) {
                return Some(id);
            }
        }
        None
    }

    pub fn button_enabled(&self, id: ButtonId) -> bool {
        match id {
            ButtonId::Back => self.cursor > 0,
            ButtonId::Forward => self.cursor + 1 < self.history.len(),
            ButtonId::Reload => true,
            ButtonId::Home => self.is_loading() || self.current_url() != urls::HOME_URL,
            ButtonId::Open => {
                let url = self.current_url();
                !self.is_loading() && !url.is_empty() && urls::scheme_of(&url) != "feather"
            }
        }
    }

    pub fn click_button(&mut self, id: ButtonId) {
        if !self.button_enabled(id) {
            return;
        }
        match id {
            ButtonId::Back => self.go_back(),
            ButtonId::Forward => self.go_forward(),
            ButtonId::Reload => self.reload(),
            ButtonId::Home => self.go_home(),
            ButtonId::Open => self.open_external(),
        }
    }

    pub fn scrollbar_hit(&self, x: i32, y: i32) -> Option<ScrollbarHit> {
        let geo = self.scroll_geometry()?;
        if x < geo.track.l - (8.0 * self.scale).round() as i32 {
            return None;
        }
        if y < geo.track.t || y > geo.track.b {
            return None;
        }
        if geo.thumb.contains(x, y) {
            Some(ScrollbarHit::Thumb { offset: y - geo.thumb.t })
        } else if y < geo.thumb.t {
            Some(ScrollbarHit::PageUp)
        } else {
            Some(ScrollbarHit::PageDown)
        }
    }

    fn refresh_hover(&mut self) {
        if self.mouse_inside {
            self.update_hover(self.mouse_x, self.mouse_y);
        } else {
            let changed = self.hover_button.is_some() || self.hover_link.is_some() || self.hover_scrollbar || self.cursor_hand;
            self.hover_button = None;
            self.hover_link = None;
            self.hover_scrollbar = false;
            self.cursor_hand = false;
            if changed {
                self.invalidate();
            }
        }
    }

    pub fn update_hover(&mut self, x: i32, y: i32) {
        self.mouse_x = x;
        self.mouse_y = y;
        self.mouse_inside = true;
        let old_button = self.hover_button;
        let old_link = self.hover_link;
        let old_scroll = self.hover_scrollbar;
        let old_hand = self.cursor_hand;

        let c = self.chrome();
        self.hover_button = None;
        self.hover_link = None;
        self.hover_scrollbar = false;
        let mut hand = false;

        if y < c.toolbar_h {
            self.hover_button = self.button_at(x, y);
            hand = self.hover_button.map(|id| self.button_enabled(id)).unwrap_or(false);
        } else if y < c.content_bottom {
            let bar_hit = self.scrollbar_hit(x, y);
            self.hover_scrollbar = matches!(bar_hit, Some(ScrollbarHit::Thumb { .. }));
            if bar_hit.is_some() {
                hand = true;
            } else if let Some(layout) = &self.layout {
                let layout_y = y - c.content_top + self.scroll_y;
                self.hover_link = layout.link_at(x, layout_y);
                hand = self.hover_link.is_some();
            }
        }

        self.cursor_hand = hand;
        if old_hand != hand {
            unsafe {
                let cursor = LoadCursorW(0, if hand { IDC_HAND } else { IDC_ARROW });
                SetCursor(cursor);
            }
        }
        if old_button != self.hover_button || old_link != self.hover_link || old_scroll != self.hover_scrollbar || old_hand != hand {
            self.invalidate();
        }
    }

    pub fn clear_hover(&mut self) {
        self.mouse_inside = false;
        let changed = self.hover_button.is_some() || self.hover_link.is_some() || self.hover_scrollbar || self.cursor_hand;
        self.hover_button = None;
        self.hover_link = None;
        self.hover_scrollbar = false;
        self.cursor_hand = false;
        if changed {
            unsafe {
                SetCursor(LoadCursorW(0, IDC_ARROW));
            }
            self.invalidate();
        }
    }

    pub fn focus_main(&self) {
        unsafe {
            SetFocus(self.hwnd);
        }
    }

    // ----- Status bar -------------------------------------------------------

    pub fn status_left(&self) -> String {
        if let Some(load) = &self.loading {
            let dots = ["", ".", "..", "..."][(self.load_anim / 6 % 4) as usize];
            return format!("Loading {}{}", load.host, dots);
        }
        if self.hover_button == Some(ButtonId::Open) {
            return "Open this page in your default browser".to_string();
        }
        if let Some(index) = self.hover_link {
            if let Some(url) = self.current_entry().page.links.get(index) {
                return format!("Link: {url}");
            }
        }
        let entry = self.current_entry();
        if entry.url == urls::HOME_URL {
            return "Ready · Type an address or search above".to_string();
        }
        let stats = &entry.page.stats;
        let host = urls::display_host(&entry.url);
        format!(
            "{} · {} ms · {} HTML → {} text",
            host,
            stats.load_ms,
            format_bytes(stats.source_bytes),
            format_bytes(stats.text_bytes)
        )
    }

    pub fn status_right(&self) -> String {
        if self.is_loading() {
            return "Fetching page…".to_string();
        }
        let note = &self.current_entry().note;
        match note {
            Some(note) => format!("{note} · Reader view · JavaScript off"),
            None => "Reader view · JavaScript off".to_string(),
        }
    }

    pub fn label_style(&self, size: f64, bold: bool) -> StyleKey {
        StyleKey::new(logical_px(size, self.scale), bold, false, false)
    }
}

impl Drop for App {
    fn drop(&mut self) {
        unsafe {
            KillTimer(self.hwnd, TIMER_LOADING);
            if self.back_dc != 0 {
                if self.back_old != 0 {
                    windows_sys::Win32::Graphics::Gdi::SelectObject(self.back_dc, self.back_old);
                    self.back_old = 0;
                }
                if self.back_bmp != 0 {
                    windows_sys::Win32::Graphics::Gdi::DeleteObject(self.back_bmp);
                    self.back_bmp = 0;
                }
                windows_sys::Win32::Graphics::Gdi::DeleteDC(self.back_dc);
                self.back_dc = 0;
            }
            if self.edit_brush != 0 {
                windows_sys::Win32::Graphics::Gdi::DeleteObject(self.edit_brush);
                self.edit_brush = 0;
            }
        }
    }
}
