//! Browser window state: tabs, layout, navigation, address bar and commands.

use std::path::PathBuf;
use std::process::Command;

use webview2_com::Microsoft::Web::WebView2::Win32::COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{CreateSolidBrush, DeleteObject, InvalidateRect, SetBkColor, SetTextColor, HBRUSH};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetFocus, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, GetWindowLongPtrW, GetWindowTextLengthW, GetWindowTextW,
    KillTimer, LoadCursorW, MessageBoxW, MoveWindow, PostMessageW, SendMessageW, SetCursor, SetForegroundWindow,
    SetTimer, SetWindowTextW, TrackPopupMenu, GWLP_USERDATA, IDC_ARROW, IDC_HAND, MB_ICONINFORMATION, MB_OK,
    MF_SEPARATOR, MF_STRING, SW_SHOWNORMAL, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON, TPM_TOPALIGN, WM_CLOSE,
};

use crate::gdi::{self, Fonts};
use crate::webview::Browser;

pub const APP_NAME: &str = "Feather Lite";
pub const DEFAULT_URL: &str = "https://www.google.com/";
pub const SEARCH_PREFIX: &str = "https://www.google.com/search?q=";
pub const MAX_TABS: usize = 20;
pub const ZOOM_STEP: f64 = 0.1;
pub const ZOOM_MIN: f64 = 0.3;
pub const ZOOM_MAX: f64 = 3.0;

pub const TIMER_ANIM: usize = 1;
pub const WM_APP_COMMAND: u32 = 0x8000 + 2;
pub const EM_SETSEL: u32 = 0x00B1;

pub mod cmd {
    pub const NEW_TAB: usize = 1;
    pub const CLOSE_TAB: usize = 2;
    pub const NEXT_TAB: usize = 3;
    pub const PREV_TAB: usize = 4;
    pub const FOCUS_ADDRESS: usize = 5;
    pub const RELOAD: usize = 6;
    pub const BACK: usize = 7;
    pub const FORWARD: usize = 8;
    pub const ZOOM_IN: usize = 9;
    pub const ZOOM_OUT: usize = 10;
    pub const ZOOM_RESET: usize = 11;
    pub const READER: usize = 12;
    pub const EXTERNAL: usize = 13;
    pub const HOME: usize = 14;
    pub const DEVTOOLS: usize = 15;
    pub const ABOUT: usize = 16;
    pub const MENU: usize = 17;
}

pub mod theme {
    pub const TAB_STRIP: u32 = 0xDEE1E6;
    pub const TAB_HOVER: u32 = 0xCED2D8;
    pub const TAB_ACTIVE: u32 = 0xFFFFFF;
    pub const TOOLBAR: u32 = 0xFFFFFF;
    pub const BORDER: u32 = 0xDADCE0;
    pub const INK: u32 = 0x202124;
    pub const MUTED: u32 = 0x5F6368;
    pub const ICON: u32 = 0x5F6368;
    pub const DISABLED: u32 = 0xBDC1C6;
    pub const ACCENT: u32 = 0x1A73E8;
    pub const HOVER: u32 = 0xF1F3F4;
    pub const ADDRESS_BG: u32 = 0xF1F3F4;
    pub const WHITE: u32 = 0xFFFFFF;
    pub const STATUS_BG: u32 = 0xF8F9FA;
    pub const STATUS_BORDER: u32 = 0xE8EAED;
    pub const CLOSE_HOVER_ACTIVE: u32 = 0xE8EAED;
    pub const CLOSE_HOVER_IDLE: u32 = 0xBFC4CB;
    pub const NEW_TAB_HOVER: u32 = 0xC8CCD3;
    pub const READER_TEXT: u32 = 0x3C4043;
    pub const READER_BORDER: u32 = 0xDADCE0;
    pub const DOT_IDLE: u32 = 0x80868B;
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

    pub fn center(&self) -> (i32, i32) {
        ((self.l + self.r) / 2, (self.t + self.b) / 2)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Back,
    Forward,
    Reload,
    Home,
    Reader,
    External,
    Menu,
    NewTab,
    Tab(usize),
    TabClose(usize),
}

#[derive(Clone)]
pub struct Tab {
    pub title: String,
    pub url: String,
    pub loading: bool,
    pub can_back: bool,
    pub can_forward: bool,
    pub zoom: f64,
}

#[derive(Clone, Copy)]
pub struct TabSlot {
    pub tab: Area,
    pub close: Area,
    pub title: Area,
    pub dot_cx: i32,
    pub dot_cy: i32,
    pub dot_r: i32,
    pub active: bool,
}

#[derive(Clone)]
pub struct ChromeLayout {
    pub tab_strip: Area,
    pub tabs: Vec<TabSlot>,
    pub new_tab: Area,
    pub toolbar: Area,
    pub back: Area,
    pub forward: Area,
    pub reload: Area,
    pub home: Area,
    pub address: Area,
    pub edit: Area,
    pub reader: Area,
    pub external: Area,
    pub menu: Area,
    pub content: Area,
    pub status: Area,
    pub fullscreen: bool,
}

pub struct BrowserApp {
    pub hwnd: HWND,
    pub edit_hwnd: HWND,
    pub width: i32,
    pub height: i32,
    pub scale: f64,

    pub tabs: Vec<Tab>,
    pub active: usize,
    pub browser: Option<Browser>,

    pub fonts: Fonts,
    pub edit_brush: HBRUSH,
    pub edit_bg: u32,

    pub back_dc: windows::Win32::Graphics::Gdi::HDC,
    pub back_bmp: windows::Win32::Graphics::Gdi::HBITMAP,
    pub back_old: windows::Win32::Graphics::Gdi::HGDIOBJ,
    pub back_w: i32,
    pub back_h: i32,

    pub hover: Option<Button>,
    pub cursor_hand: bool,
    pub mouse_x: i32,
    pub mouse_y: i32,
    pub mouse_inside: bool,
    pub tracking_mouse: bool,

    pub fullscreen_content: bool,
    pub load_anim: u64,
    pub init_error: Option<String>,
}

pub unsafe fn app_ptr(hwnd: HWND) -> Option<&'static mut BrowserApp> {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut BrowserApp;
    ptr.as_mut()
}

pub fn get_edit_text(hwnd: HWND) -> String {
    unsafe {
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; len as usize + 1];
        let copied = GetWindowTextW(hwnd, &mut buf);
        if copied <= 0 {
            return String::new();
        }
        String::from_utf16_lossy(&buf[..copied as usize])
    }
}

// ---------------------------------------------------------------------------
// Address normalization
// ---------------------------------------------------------------------------

fn looks_like_host(input: &str) -> bool {
    let authority = input.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return false;
    }
    let host = if authority.starts_with('[') {
        authority.split(']').next().unwrap_or("").trim_start_matches('[')
    } else {
        authority.split(':').next().unwrap_or("")
    };
    let host = host.trim();
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    if let Ok(ip) = host.parse::<std::net::Ipv4Addr>() {
        let _ = ip;
        return true;
    }
    if host.contains(':') && host.parse::<std::net::Ipv6Addr>().is_ok() {
        return true;
    }
    host.contains('.')
        && !host.starts_with('.')
        && !host.ends_with('.')
        && host.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_'))
        && host.rsplit('.').next().map(|tld| tld.len() >= 2 && tld.chars().all(|c| c.is_ascii_alphabetic())).unwrap_or(false)
}

fn prefers_http(input: &str) -> bool {
    let authority = input.split(['/', '?', '#']).next().unwrap_or("");
    let host = authority.split(':').next().unwrap_or("").to_ascii_lowercase();
    host == "localhost" || host == "127.0.0.1" || host == "0.0.0.0" || host == "[::1]" || host.starts_with("192.168.")
}

pub fn search_url(query: &str) -> String {
    let encoded: String = url::form_urlencoded::byte_serialize(query.as_bytes()).collect();
    format!("{SEARCH_PREFIX}{encoded}")
}

/// Turn whatever the user typed into a URL to hand to the web engine.
/// Domains become https (http for localhost/LAN), everything else is a Google search.
pub fn normalize_input(raw: &str) -> Option<String> {
    let input = raw.trim();
    if input.is_empty() {
        return None;
    }
    let lower = input.to_ascii_lowercase();
    for scheme in ["https://", "http://", "file://", "about:"] {
        if lower.starts_with(scheme) {
            return Some(input.to_string());
        }
    }
    if input.chars().any(|c| c.is_whitespace()) {
        return Some(search_url(input));
    }
    // A scheme-like prefix (ftp:, mailto:, javascript:) is not something the
    // address bar should execute; search for it instead.
    let first_sep = input.find(['/', '?', '#', ':']);
    if let Some(pos) = input.find(':') {
        let prefix = &input[..pos];
        let scheme_like = !prefix.is_empty()
            && prefix.chars().next().map(|c| c.is_ascii_alphabetic()).unwrap_or(false)
            && prefix.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
        let host_port = first_sep.map(|sep| sep == pos).unwrap_or(false);
        if scheme_like && !host_port {
            return Some(search_url(input));
        }
    }
    if looks_like_host(input) {
        let scheme = if prefers_http(input) { "http://" } else { "https://" };
        return Some(format!("{scheme}{input}"));
    }
    Some(search_url(input))
}

fn host_of(url: &str) -> String {
    match url::Url::parse(url) {
        Ok(parsed) => parsed
            .host_str()
            .map(|h| h.trim_start_matches("www.").to_string())
            .unwrap_or_default(),
        Err(_) => String::new(),
    }
}

// ---------------------------------------------------------------------------
// Layout
// ---------------------------------------------------------------------------

impl BrowserApp {
    pub fn new(hwnd: HWND, edit_hwnd: HWND, width: i32, height: i32, scale: f64, initial: Option<String>) -> Self {
        let url = initial.unwrap_or_else(|| DEFAULT_URL.to_string());
        let edit_brush = unsafe { CreateSolidBrush(gdi::rgb(theme::ADDRESS_BG)) };
        let tab = Tab {
            title: "New Tab".to_string(),
            url: url.clone(),
            loading: false,
            can_back: false,
            can_forward: false,
            zoom: 1.0,
        };
        let app = Self {
            hwnd,
            edit_hwnd,
            width,
            height,
            scale,
            tabs: vec![tab],
            active: 0,
            browser: None,
            fonts: Fonts::new(),
            edit_brush,
            edit_bg: theme::ADDRESS_BG,
            back_dc: windows::Win32::Graphics::Gdi::HDC(std::ptr::null_mut()),
            back_bmp: windows::Win32::Graphics::Gdi::HBITMAP(std::ptr::null_mut()),
            back_old: windows::Win32::Graphics::Gdi::HGDIOBJ(std::ptr::null_mut()),
            back_w: 0,
            back_h: 0,
            hover: None,
            cursor_hand: false,
            mouse_x: 0,
            mouse_y: 0,
            mouse_inside: false,
            tracking_mouse: false,
            fullscreen_content: false,
            load_anim: 0,
            init_error: None,
        };
        app.set_address_text(&url);
        app
    }

    pub fn active_tab(&self) -> &Tab {
        &self.tabs[self.active]
    }

    pub fn active_tab_mut(&mut self) -> &mut Tab {
        &mut self.tabs[self.active]
    }

    pub fn layout(&self) -> ChromeLayout {
        let w = self.width.max(1);
        let h = self.height.max(1);
        let scale = self.scale;
        let s = |v: f64| -> i32 { (v * scale).round() as i32 };
        if self.fullscreen_content {
            return ChromeLayout {
                tab_strip: Area::default(),
                tabs: Vec::new(),
                new_tab: Area::default(),
                toolbar: Area::default(),
                back: Area::default(),
                forward: Area::default(),
                reload: Area::default(),
                home: Area::default(),
                address: Area::default(),
                edit: Area::default(),
                reader: Area::default(),
                external: Area::default(),
                menu: Area::default(),
                content: Area::new(0, 0, w, h),
                status: Area::default(),
                fullscreen: true,
            };
        }
        let tabs_h = s(40.0);
        let toolbar_h = s(44.0);
        let status_h = s(22.0);
        let tab_strip = Area::new(0, 0, w, tabs_h);
        let toolbar = Area::new(0, tabs_h, w, tabs_h + toolbar_h);
        let status_top = (h - status_h).max(toolbar.b);
        let content = Area::new(0, toolbar.b, w, status_top);
        let status = Area::new(0, status_top, w, h);

        // Tabs
        let pad = s(8.0);
        let plus_w = s(30.0);
        let gap = s(2.0);
        let n = self.tabs.len();
        let avail = (w - 2 * pad - plus_w - s(4.0)).max(s(80.0));
        let tab_w = if n > 0 { (avail / n as i32).clamp(s(68.0), s(232.0)) } else { 0 };
        let tabs_top = s(4.0);
        let close_size = s(20.0);
        let mut slots = Vec::with_capacity(n);
        for i in 0..n {
            let l = pad + i as i32 * (tab_w + gap);
            let r = l + tab_w;
            let tab = Area::new(l, tabs_top, r, tabs_h);
            let close_r = r - s(7.0);
            let close_l = close_r - close_size;
            let cy = (tabs_top + tabs_h) / 2;
            let close = Area::new(close_l, cy - close_size / 2, close_r, cy + close_size / 2);
            let dot_r = s(4.0).max(3);
            let dot_cx = l + s(12.0) + dot_r;
            let title_l = dot_cx + dot_r + s(7.0);
            let title = Area::new(title_l, tabs_top, (close_l - s(2.0)).max(title_l), tabs_h);
            slots.push(TabSlot {
                tab,
                close,
                title,
                dot_cx,
                dot_cy: cy,
                dot_r,
                active: i == self.active,
            });
        }
        let new_l = pad + n as i32 * (tab_w + gap) + s(2.0);
        let new_tab = Area::new(new_l, s(5.0), new_l + plus_w, s(5.0) + plus_w);

        // Toolbar buttons
        let button = s(34.0);
        let btn_top = toolbar.t + (toolbar_h - button) / 2;
        let btn_gap = s(2.0);
        let nav_l = s(6.0);
        let back = Area::new(nav_l, btn_top, nav_l + button, btn_top + button);
        let forward = Area::new(back.r + btn_gap, btn_top, back.r + btn_gap + button, btn_top + button);
        let reload = Area::new(forward.r + btn_gap, btn_top, forward.r + btn_gap + button, btn_top + button);
        let home = Area::new(reload.r + btn_gap, btn_top, reload.r + btn_gap + button, btn_top + button);

        let menu = Area::new(w - s(6.0) - button, btn_top, w - s(6.0), btn_top + button);
        let external = Area::new(menu.l - btn_gap - button, btn_top, menu.l - btn_gap, btn_top + button);
        let reader_w = s(86.0);
        let reader_h = s(32.0);
        let reader_top = toolbar.t + (toolbar_h - reader_h) / 2;
        let reader = Area::new(
            external.l - s(8.0) - reader_w,
            reader_top,
            external.l - s(8.0),
            reader_top + reader_h,
        );

        let address_h = s(34.0);
        let addr_top = toolbar.t + (toolbar_h - address_h) / 2;
        let addr_l = home.r + s(10.0);
        let addr_r = (reader.l - s(8.0)).max(addr_l + s(120.0));
        let address = Area::new(addr_l, addr_top, addr_r, addr_top + address_h);
        let edit = Area::new(address.l + s(36.0), address.t + s(6.0), address.r - s(12.0), address.b - s(6.0));

        ChromeLayout {
            tab_strip,
            tabs: slots,
            new_tab,
            toolbar,
            back,
            forward,
            reload,
            home,
            address,
            edit,
            reader,
            external,
            menu,
            content,
            status,
            fullscreen: false,
        }
    }

    pub fn invalidate(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    pub fn paint(&mut self) {
        unsafe {
            gdi::paint_window(self);
        }
    }

    // ----- Window / attachment ---------------------------------------------

    pub fn attach_browser(&mut self, browser: Browser) {
        self.browser = Some(browser);
        self.update_bounds();
        let zoom = self.active_tab().zoom;
        self.apply_zoom(zoom);
        let url = self.active_tab().url.clone();
        self.focus_webview();
        self.navigate_to(url);
    }

    pub fn update_bounds(&mut self) {
        let c = self.layout();
        unsafe {
            if let Some(browser) = &self.browser {
                let rect = windows::Win32::Foundation::RECT {
                    left: c.content.l,
                    top: c.content.t,
                    right: c.content.r,
                    bottom: c.content.b,
                };
                let _ = browser.controller.SetBounds(rect);
            }
            let _ = MoveWindow(
                self.edit_hwnd,
                c.edit.l,
                c.edit.t,
                c.edit.w(),
                c.edit.h(),
                true,
            );
        }
    }

    pub fn on_resize(&mut self, width: i32, height: i32) {
        self.width = width.max(1);
        self.height = height.max(1);
        self.update_bounds();
        self.sync_edit_brush();
        if self.mouse_inside {
            self.update_hover(self.mouse_x, self.mouse_y);
        }
        self.invalidate();
    }

    pub fn notify_moved(&self) {
        unsafe {
            if let Some(browser) = &self.browser {
                let _ = browser.controller.NotifyParentWindowPositionChanged();
            }
        }
    }

    fn apply_zoom(&self, zoom: f64) {
        unsafe {
            if let Some(browser) = &self.browser {
                let _ = browser.controller.SetZoomFactor(zoom);
            }
        }
    }

    pub fn focus_webview(&self) {
        unsafe {
            if let Some(browser) = &self.browser {
                let _ = browser.controller.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
            } else {
                let _ = SetFocus(Some(self.hwnd));
            }
        }
    }

    pub fn focus_address(&self) {
        unsafe {
            let _ = SetFocus(Some(self.edit_hwnd));
            let _ = SendMessageW(self.edit_hwnd, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
        }
        self.invalidate();
    }

    pub fn revert_address(&mut self) {
        let url = self.active_tab().url.clone();
        self.set_address_text(&url);
        self.focus_webview();
        self.invalidate();
    }

    pub fn set_address_text(&self, text: &str) {
        let wide = gdi::wide_nul(text);
        unsafe {
            let _ = SetWindowTextW(self.edit_hwnd, PCWSTR(wide.as_ptr()));
        }
    }

    pub fn sync_edit_brush(&mut self) {
        let focused = unsafe { GetFocus() == self.edit_hwnd };
        let desired = if focused { theme::WHITE } else { theme::ADDRESS_BG };
        if desired == self.edit_bg && !self.edit_brush.0.is_null() {
            return;
        }
        unsafe {
            if !self.edit_brush.0.is_null() {
                let _ = DeleteObject(windows::Win32::Graphics::Gdi::HGDIOBJ(self.edit_brush.0));
            }
        }
        self.edit_brush = unsafe { CreateSolidBrush(gdi::rgb(desired)) };
        self.edit_bg = desired;
    }

    pub fn on_focus_changed(&mut self) {
        self.sync_edit_brush();
        self.invalidate();
    }

    pub unsafe fn on_ctl_color_edit(&mut self, hdc: windows::Win32::Graphics::Gdi::HDC) -> isize {
        self.sync_edit_brush();
        SetTextColor(hdc, gdi::rgb(theme::INK));
        SetBkColor(hdc, gdi::rgb(self.edit_bg));
        self.edit_brush.0 as isize
    }

    // ----- Title ------------------------------------------------------------

    pub fn update_window_title(&self) {
        let tab = self.active_tab();
        let mut title = tab.title.trim().to_string();
        if title.is_empty() || title == "New Tab" {
            let host = host_of(&tab.url);
            if !host.is_empty() {
                title = host;
            } else if title.is_empty() {
                title = "New Tab".to_string();
            }
        }
        let short: String = title.chars().take(90).collect();
        let full = if short.eq_ignore_ascii_case(APP_NAME) {
            APP_NAME.to_string()
        } else {
            format!("{short} - {APP_NAME}")
        };
        let wide = gdi::wide_nul(&full);
        unsafe {
            let _ = SetWindowTextW(self.hwnd, PCWSTR(wide.as_ptr()));
        }
    }

    // ----- Navigation -------------------------------------------------------

    fn navigate_in_webview(&self, url: &str) {
        unsafe {
            if let Some(browser) = &self.browser {
                let wide = gdi::wide_nul(url);
                let _ = browser.webview.Navigate(PCWSTR(wide.as_ptr()));
            }
        }
    }

    fn ensure_anim_timer(&self) {
        unsafe {
            SetTimer(Some(self.hwnd), TIMER_ANIM, 50, None);
        }
    }

    fn stop_anim_timer(&self) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_ANIM);
        }
    }

    pub fn navigate_to(&mut self, url: String) {
        let url = url.trim().to_string();
        if url.is_empty() {
            return;
        }
        {
            let tab = self.active_tab_mut();
            tab.url = url.clone();
            tab.loading = true;
            tab.can_back = false;
            tab.can_forward = false;
        }
        let edit_focused = unsafe { GetFocus() == self.edit_hwnd };
        if !edit_focused {
            self.set_address_text(&url);
        }
        self.navigate_in_webview(&url);
        self.ensure_anim_timer();
        self.update_window_title();
        self.invalidate();
    }

    pub fn submit_address_from_edit(&mut self) {
        let raw = get_edit_text(self.edit_hwnd);
        self.submit_address(&raw);
    }

    pub fn submit_address(&mut self, raw: &str) {
        match normalize_input(raw) {
            Some(url) => {
                self.set_address_text(&url);
                self.focus_webview();
                self.navigate_to(url);
            }
            None => self.revert_address(),
        }
    }

    pub fn go_back(&mut self) {
        if !self.active_tab().can_back {
            return;
        }
        if let Some(browser) = &self.browser {
            unsafe {
                let _ = browser.webview.GoBack();
            }
            self.focus_webview();
        }
    }

    pub fn go_forward(&mut self) {
        if !self.active_tab().can_forward {
            return;
        }
        if let Some(browser) = &self.browser {
            unsafe {
                let _ = browser.webview.GoForward();
            }
            self.focus_webview();
        }
    }

    pub fn reload_or_stop(&mut self) {
        let loading = self.active_tab().loading;
        if loading {
            if let Some(browser) = &self.browser {
                unsafe {
                    let _ = browser.webview.Stop();
                }
            }
            self.active_tab_mut().loading = false;
            self.stop_anim_timer();
            self.invalidate();
        } else {
            self.active_tab_mut().loading = true;
            self.ensure_anim_timer();
            if let Some(browser) = &self.browser {
                unsafe {
                    let _ = browser.webview.Reload();
                }
            }
            self.invalidate();
        }
    }

    pub fn home(&mut self) {
        self.navigate_to(DEFAULT_URL.to_string());
        self.focus_webview();
    }

    pub fn zoom_step(&mut self, direction: i32) {
        let current = self.active_tab().zoom;
        let next = ((current + direction as f64 * ZOOM_STEP) * 10.0).round() / 10.0;
        let next = next.clamp(ZOOM_MIN, ZOOM_MAX);
        self.active_tab_mut().zoom = next;
        self.apply_zoom(next);
        self.invalidate();
    }

    pub fn zoom_reset(&mut self) {
        self.active_tab_mut().zoom = 1.0;
        self.apply_zoom(1.0);
        self.invalidate();
    }

    // ----- WebView2 event callbacks ----------------------------------------

    pub fn on_navigation_starting(&mut self, url: String) {
        if !url.is_empty() {
            self.active_tab_mut().url = url.clone();
            let edit_focused = unsafe { GetFocus() == self.edit_hwnd };
            if !edit_focused {
                self.set_address_text(&url);
            }
        }
        self.active_tab_mut().loading = true;
        self.ensure_anim_timer();
        self.invalidate();
    }

    pub fn on_source_changed(&mut self, url: String) {
        if url.is_empty() {
            return;
        }
        self.active_tab_mut().url = url.clone();
        let edit_focused = unsafe { GetFocus() == self.edit_hwnd };
        if !edit_focused {
            self.set_address_text(&url);
        }
        self.invalidate();
    }

    pub fn on_title_changed(&mut self, title: String) {
        if title.trim().is_empty() {
            return;
        }
        let title: String = title.chars().take(200).collect();
        self.active_tab_mut().title = title;
        self.update_window_title();
        self.invalidate();
    }

    pub fn on_navigation_completed(&mut self, success: bool) {
        let mut back = false;
        let mut forward = false;
        let mut final_url: Option<String> = None;
        unsafe {
            if let Some(browser) = &self.browser {
                let mut b = windows::core::BOOL(0);
                let mut f = windows::core::BOOL(0);
                let _ = browser.webview.CanGoBack(&mut b);
                let _ = browser.webview.CanGoForward(&mut f);
                back = b.as_bool();
                forward = f.as_bool();
                if success {
                    let mut source = windows::core::PWSTR::null();
                    if browser.webview.Source(&mut source).is_ok() && !source.is_null() {
                        let url = webview2_com::take_pwstr(source);
                        if !url.is_empty() {
                            final_url = Some(url);
                        }
                    }
                }
            }
        }
        {
            let tab = self.active_tab_mut();
            tab.loading = false;
            tab.can_back = back;
            tab.can_forward = forward;
            if let Some(url) = final_url {
                tab.url = url;
            }
        }
        let url = self.active_tab().url.clone();
        let edit_focused = unsafe { GetFocus() == self.edit_hwnd };
        if !edit_focused {
            self.set_address_text(&url);
        }
        self.stop_anim_timer();
        self.update_window_title();
        self.invalidate();
    }

    pub fn on_can_navigate(&mut self, back: bool, forward: bool) {
        let tab = self.active_tab_mut();
        tab.can_back = back;
        tab.can_forward = forward;
        self.invalidate();
    }

    pub fn on_fullscreen_changed(&mut self, fullscreen: bool) {
        if self.fullscreen_content == fullscreen {
            return;
        }
        self.fullscreen_content = fullscreen;
        self.update_bounds();
        self.focus_webview();
        self.invalidate();
    }

    pub fn on_new_window(&mut self, url: String) {
        if url.is_empty() {
            return;
        }
        let lower = url.to_ascii_lowercase();
        if lower.starts_with("http://") || lower.starts_with("https://") {
            self.open_new_tab(Some(url), false);
        }
    }

    // ----- Tabs -------------------------------------------------------------

    pub fn open_new_tab(&mut self, url: Option<String>, focus_address: bool) -> bool {
        if self.tabs.len() >= MAX_TABS {
            return false;
        }
        let url = url.unwrap_or_else(|| DEFAULT_URL.to_string());
        let tab = Tab {
            title: "New Tab".to_string(),
            url: url.clone(),
            loading: false,
            can_back: false,
            can_forward: false,
            zoom: 1.0,
        };
        self.tabs.push(tab);
        self.active = self.tabs.len() - 1;
        self.set_address_text(&url);
        self.apply_zoom(1.0);
        self.navigate_to(url);
        if focus_address {
            self.focus_address();
        } else {
            self.focus_webview();
        }
        self.refresh_hover();
        self.invalidate();
        true
    }

    fn load_active_tab(&mut self) {
        let url = self.active_tab().url.clone();
        let zoom = self.active_tab().zoom;
        self.set_address_text(&url);
        self.apply_zoom(zoom);
        if !url.is_empty() {
            self.active_tab_mut().loading = true;
            self.navigate_in_webview(&url);
            self.ensure_anim_timer();
        }
        self.focus_webview();
        self.update_window_title();
        self.refresh_hover();
        self.invalidate();
    }

    pub fn select_tab(&mut self, index: usize) {
        if index >= self.tabs.len() || index == self.active {
            return;
        }
        self.active = index;
        self.load_active_tab();
    }

    pub fn cycle_tab(&mut self, delta: isize) {
        let n = self.tabs.len();
        if n < 2 {
            return;
        }
        let next = (self.active as isize + delta).rem_euclid(n as isize) as usize;
        self.select_tab(next);
    }

    pub fn close_tab(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        let was_active = index == self.active;
        self.tabs.remove(index);
        if self.tabs.is_empty() {
            unsafe {
                let _ = PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
            return;
        }
        if index < self.active {
            self.active -= 1;
        }
        if self.active >= self.tabs.len() {
            self.active = self.tabs.len() - 1;
        }
        if was_active {
            self.load_active_tab();
        } else {
            self.refresh_hover();
            self.update_window_title();
            self.invalidate();
        }
    }

    // ----- External apps ----------------------------------------------------

    fn find_reader() -> Option<PathBuf> {
        let exe = std::env::current_exe().ok()?;
        let dir = exe.parent()?.to_path_buf();
        let direct = dir.join("FeatherReader.exe");
        if direct.is_file() {
            return Some(direct);
        }
        let mut d = dir;
        for _ in 0..5 {
            for candidate in [
                d.join("dist").join("FeatherReader.exe"),
                d.join("target").join("release").join("FeatherReader.exe"),
                d.join("target").join("debug").join("FeatherReader.exe"),
            ] {
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
            if !d.pop() {
                break;
            }
        }
        None
    }

    pub fn open_reader(&mut self) {
        let url = self.active_tab().url.clone();
        let lower = url.to_ascii_lowercase();
        if !(lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("file://")) {
            return;
        }
        let Some(path) = Self::find_reader() else {
            self.message(
                "Reader view",
                "FeatherReader.exe was not found next to Feather Lite. Build it with:\n\ncargo build --release --bin FeatherReader",
            );
            return;
        };
        let mut command = Command::new(&path);
        command.arg(&url);
        if let Some(dir) = path.parent() {
            command.current_dir(dir);
        }
        if let Err(error) = command.spawn() {
            self.message("Reader view", &format!("Could not start Feather Reader:\n\n{error}"));
        }
    }

    pub fn open_external(&mut self) {
        let url = self.active_tab().url.clone();
        let lower = url.to_ascii_lowercase();
        if !(lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("file://")) {
            return;
        }
        let op = w!("open");
        let file = gdi::wide_nul(&url);
        unsafe {
            windows::Win32::UI::Shell::ShellExecuteW(
                Some(self.hwnd),
                op,
                PCWSTR(file.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            );
        }
    }

    pub fn open_devtools(&self) {
        unsafe {
            if let Some(browser) = &self.browser {
                let _ = browser.webview.OpenDevToolsWindow();
            }
        }
    }

    fn message(&self, title: &str, text: &str) {
        let text_w = gdi::wide_nul(text);
        let title_w = gdi::wide_nul(title);
        unsafe {
            MessageBoxW(
                Some(self.hwnd),
                PCWSTR(text_w.as_ptr()),
                PCWSTR(title_w.as_ptr()),
                MB_OK | MB_ICONINFORMATION,
            );
        }
    }

    pub fn show_about(&self) {
        let text = format!(
            "Feather Lite {}\n\nA native Win32 browser shell with tabs, powered by the Microsoft Edge WebView2 runtime (Chromium). Pages, video and sign-in work like a normal browser.\n\nThe featherweight reader-only mode is still available in FeatherReader.exe; use the Reader button to open the current page there.\n\nMemory use is that of the WebView2 engine, not the old reader's ~12 MB.",
            env!("CARGO_PKG_VERSION")
        );
        self.message("About Feather Lite", &text);
    }

    pub fn show_menu(&mut self) {
        let hwnd = self.hwnd;
        unsafe {
            let Ok(menu) = CreatePopupMenu() else { return };
            let _ = AppendMenuW(menu, MF_STRING, cmd::NEW_TAB, w!("New tab\tCtrl+T"));
            let _ = AppendMenuW(menu, MF_STRING, cmd::READER, w!("Open this page in Feather Reader"));
            let _ = AppendMenuW(menu, MF_STRING, cmd::EXTERNAL, w!("Open this page in default browser"));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, cmd::ZOOM_IN, w!("Zoom in\tCtrl++"));
            let _ = AppendMenuW(menu, MF_STRING, cmd::ZOOM_OUT, w!("Zoom out\tCtrl+-"));
            let _ = AppendMenuW(menu, MF_STRING, cmd::ZOOM_RESET, w!("Reset zoom\tCtrl+0"));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, cmd::DEVTOOLS, w!("Developer tools\tF12"));
            let _ = AppendMenuW(menu, MF_STRING, cmd::ABOUT, w!("About Feather Lite"));
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(hwnd);
            let chosen = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_TOPALIGN | TPM_LEFTALIGN,
                pt.x,
                pt.y,
                Some(0),
                hwnd,
                None,
            );
            let _ = DestroyMenu(menu);
            let code = (chosen.0 as usize) & 0xFFFF;
            if code != 0 {
                let _ = PostMessageW(Some(hwnd), WM_APP_COMMAND, WPARAM(code), LPARAM(0));
            }
        }
    }

    // ----- Commands / keys --------------------------------------------------

    pub fn execute_command(&mut self, code: usize) {
        match code {
            cmd::NEW_TAB => {
                self.open_new_tab(None, true);
            }
            cmd::CLOSE_TAB => self.close_tab(self.active),
            cmd::NEXT_TAB => self.cycle_tab(1),
            cmd::PREV_TAB => self.cycle_tab(-1),
            cmd::FOCUS_ADDRESS => self.focus_address(),
            cmd::RELOAD => self.reload_or_stop(),
            cmd::BACK => self.go_back(),
            cmd::FORWARD => self.go_forward(),
            cmd::ZOOM_IN => self.zoom_step(1),
            cmd::ZOOM_OUT => self.zoom_step(-1),
            cmd::ZOOM_RESET => self.zoom_reset(),
            cmd::READER => self.open_reader(),
            cmd::EXTERNAL => self.open_external(),
            cmd::HOME => self.home(),
            cmd::DEVTOOLS => self.open_devtools(),
            cmd::ABOUT => self.show_about(),
            cmd::MENU => self.show_menu(),
            _ => {}
        }
    }

    pub fn handle_key(&mut self, vk: u16, ctrl: bool, shift: bool, alt: bool) -> bool {
        let code = if alt && vk == 0x25 {
            Some(cmd::BACK)
        } else if alt && vk == 0x27 {
            Some(cmd::FORWARD)
        } else if vk == 0x74 {
            Some(cmd::RELOAD)
        } else if vk == 0x7B {
            Some(cmd::DEVTOOLS)
        } else if vk == 0x75 {
            Some(cmd::FOCUS_ADDRESS)
        } else if ctrl && vk == 0x54 {
            Some(cmd::NEW_TAB)
        } else if ctrl && vk == 0x57 {
            Some(cmd::CLOSE_TAB)
        } else if ctrl && vk == 0x4C {
            Some(cmd::FOCUS_ADDRESS)
        } else if ctrl && vk == 0x52 {
            if shift {
                Some(cmd::READER)
            } else {
                Some(cmd::RELOAD)
            }
        } else if ctrl && vk == 0x09 {
            Some(if shift { cmd::PREV_TAB } else { cmd::NEXT_TAB })
        } else if ctrl && (vk == 0xBB || vk == 0x6B) {
            Some(cmd::ZOOM_IN)
        } else if ctrl && (vk == 0xBD || vk == 0x6D) {
            Some(cmd::ZOOM_OUT)
        } else if ctrl && vk == 0x30 {
            Some(cmd::ZOOM_RESET)
        } else {
            None
        };
        if let Some(code) = code {
            self.execute_command(code);
            true
        } else {
            false
        }
    }

    // ----- Hover / mouse / status ------------------------------------------

    pub fn hit_test(&self, x: i32, y: i32) -> Option<Button> {
        let c = self.layout();
        if c.fullscreen {
            return None;
        }
        for (i, slot) in c.tabs.iter().enumerate().rev() {
            if slot.close.contains(x, y) {
                return Some(Button::TabClose(i));
            }
            if slot.tab.contains(x, y) {
                return Some(Button::Tab(i));
            }
        }
        if c.new_tab.contains(x, y) {
            return Some(Button::NewTab);
        }
        for (button, area) in [
            (Button::Back, c.back),
            (Button::Forward, c.forward),
            (Button::Reload, c.reload),
            (Button::Home, c.home),
            (Button::Reader, c.reader),
            (Button::External, c.external),
            (Button::Menu, c.menu),
        ] {
            if area.contains(x, y) {
                return Some(button);
            }
        }
        None
    }

    pub fn button_enabled(&self, button: Button) -> bool {
        match button {
            Button::Back => self.active_tab().can_back,
            Button::Forward => self.active_tab().can_forward,
            Button::Reload => true,
            Button::Home => true,
            Button::Reader => {
                let lower = self.active_tab().url.to_ascii_lowercase();
                lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("file://")
            }
            Button::External => {
                let lower = self.active_tab().url.to_ascii_lowercase();
                lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("file://")
            }
            Button::Menu => true,
            Button::NewTab => self.tabs.len() < MAX_TABS,
            Button::Tab(i) => i < self.tabs.len(),
            Button::TabClose(i) => i < self.tabs.len(),
        }
    }

    pub fn on_mouse_move(&mut self, x: i32, y: i32) {
        self.update_hover(x, y);
    }

    pub fn update_hover(&mut self, x: i32, y: i32) {
        self.mouse_x = x;
        self.mouse_y = y;
        self.mouse_inside = true;
        let old_hover = self.hover;
        let old_hand = self.cursor_hand;
        let hit = self.hit_test(x, y);
        self.hover = hit;
        let hand = hit.map(|b| self.button_enabled(b)).unwrap_or(false);
        self.cursor_hand = hand;
        if old_hand != hand {
            unsafe {
                let cursor = LoadCursorW(None, if hand { IDC_HAND } else { IDC_ARROW }).unwrap_or_default();
                SetCursor(Some(cursor));
            }
        }
        if old_hover != self.hover || old_hand != hand {
            self.invalidate();
        }
    }

    pub fn refresh_hover(&mut self) {
        if self.mouse_inside {
            self.update_hover(self.mouse_x, self.mouse_y);
        } else {
            let changed = self.hover.is_some() || self.cursor_hand;
            self.hover = None;
            self.cursor_hand = false;
            if changed {
                self.invalidate();
            }
        }
    }

    pub fn on_mouse_leave(&mut self) {
        self.tracking_mouse = false;
        self.mouse_inside = false;
        let changed = self.hover.is_some() || self.cursor_hand;
        self.hover = None;
        self.cursor_hand = false;
        if changed {
            unsafe {
                let cursor = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
                SetCursor(Some(cursor));
            }
            self.invalidate();
        }
    }

    pub fn on_click(&mut self, x: i32, y: i32) {
        let Some(hit) = self.hit_test(x, y) else {
            return;
        };
        if !self.button_enabled(hit) {
            return;
        }
        match hit {
            Button::Tab(i) => self.select_tab(i),
            Button::TabClose(i) => self.close_tab(i),
            Button::NewTab => {
                self.open_new_tab(None, true);
            }
            Button::Back => self.go_back(),
            Button::Forward => self.go_forward(),
            Button::Reload => self.reload_or_stop(),
            Button::Home => self.home(),
            Button::Reader => self.open_reader(),
            Button::External => self.open_external(),
            Button::Menu => {
                self.execute_command(cmd::MENU);
            }
        }
        if self.mouse_inside {
            self.update_hover(x, y);
        }
    }

    pub fn on_middle_click(&mut self, x: i32, y: i32) {
        if let Some(Button::Tab(i)) | Some(Button::TabClose(i)) = self.hit_test(x, y) {
            self.close_tab(i);
        }
    }

    pub fn on_timer(&mut self, id: usize) {
        if id == TIMER_ANIM {
            if self.active_tab().loading {
                self.load_anim = self.load_anim.wrapping_add(1);
                self.invalidate();
            } else {
                self.stop_anim_timer();
            }
        }
    }

    pub fn status_left(&self) -> String {
        if let Some(button) = self.hover {
            if self.button_enabled(button) {
                return match button {
                    Button::Back => "Back (Alt+Left)".to_string(),
                    Button::Forward => "Forward (Alt+Right)".to_string(),
                    Button::Reload => {
                        if self.active_tab().loading {
                            "Stop loading".to_string()
                        } else {
                            "Reload (F5)".to_string()
                        }
                    }
                    Button::Home => "Open Google".to_string(),
                    Button::Reader => "Open this page in Feather Reader (lightweight text view)".to_string(),
                    Button::External => "Open this page in your default browser".to_string(),
                    Button::Menu => "Menu".to_string(),
                    Button::NewTab => "New tab (Ctrl+T)".to_string(),
                    Button::Tab(_) => "Switch tab".to_string(),
                    Button::TabClose(_) => "Close tab".to_string(),
                };
            }
        }
        let tab = self.active_tab();
        if tab.loading {
            let host = host_of(&tab.url);
            if host.is_empty() {
                "Loading…".to_string()
            } else {
                format!("Loading {host}…")
            }
        } else {
            "Ready".to_string()
        }
    }

    pub fn status_right(&self) -> String {
        let tab = self.active_tab();
        let mut parts: Vec<String> = Vec::new();
        if (tab.zoom - 1.0).abs() > 0.001 {
            parts.push(format!(
                "{}% · Ctrl+0 resets zoom",
                (tab.zoom * 100.0).round() as i32
            ));
        } else if self.tabs.len() > 1 {
            parts.push(format!(
                "{} tabs · Ctrl+T new tab · Ctrl+L address",
                self.tabs.len()
            ));
        } else {
            parts.push("Ctrl+T new tab · Ctrl+L address".to_string());
        }
        if let Some(remaining_secs) = crate::trial::remaining_secs() {
            parts.push(crate::trial::trial_label(remaining_secs));
        }
        parts.join(" · ")
    }
}

impl Drop for BrowserApp {
    fn drop(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_ANIM);
            gdi::release_backbuffer(self);
            if !self.edit_brush.0.is_null() {
                let _ = DeleteObject(windows::Win32::Graphics::Gdi::HGDIOBJ(self.edit_brush.0));
                self.edit_brush = HBRUSH(std::ptr::null_mut());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn domains_become_https_urls() {
        assert_eq!(normalize_input("example.com").as_deref(), Some("https://example.com"));
        assert_eq!(
            normalize_input("youtube.com/watch?v=abc").as_deref(),
            Some("https://youtube.com/watch?v=abc")
        );
        assert_eq!(normalize_input("  en.wikipedia.org/wiki/Rust ").as_deref(), Some("https://en.wikipedia.org/wiki/Rust"));
    }

    #[test]
    fn localhost_uses_http() {
        assert_eq!(normalize_input("localhost:3000").as_deref(), Some("http://localhost:3000"));
        assert_eq!(normalize_input("127.0.0.1:8080/x").as_deref(), Some("http://127.0.0.1:8080/x"));
    }

    #[test]
    fn schemes_are_preserved_or_searched_safely() {
        assert_eq!(normalize_input("http://example.com").as_deref(), Some("http://example.com"));
        assert_eq!(normalize_input("https://example.com/a?b=1").as_deref(), Some("https://example.com/a?b=1"));
        assert_eq!(normalize_input("about:blank").as_deref(), Some("about:blank"));
        let js = normalize_input("javascript:alert(1)").unwrap();
        assert!(js.starts_with(SEARCH_PREFIX), "got {js}");
    }

    #[test]
    fn words_become_a_google_search() {
        let url = normalize_input("rust programming language").unwrap();
        assert_eq!(
            url,
            "https://www.google.com/search?q=rust+programming+language"
        );
        let one = normalize_input("feather").unwrap();
        assert!(one.starts_with(SEARCH_PREFIX));
        assert_eq!(normalize_input("   "), None);
    }
}
