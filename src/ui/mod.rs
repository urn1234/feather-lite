//! Native Win32 window, message loop and input handling.

pub mod app;
pub mod gdi;
pub mod render;

use std::mem::size_of;
use std::ptr::null;
use std::sync::atomic::{AtomicIsize, Ordering};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    GetDC, GetDeviceCaps, InvalidateRect, ReleaseDC, SetBkColor, SetTextColor, UpdateWindow, LOGPIXELSX,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::GetDpiForSystem;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, SetFocus, TrackMouseEvent, VK_A, VK_CONTROL, VK_DOWN, VK_END,
    VK_ESCAPE, VK_F5, VK_F6, VK_HOME, VK_L, VK_LEFT, VK_MENU, VK_NEXT, VK_PRIOR, VK_R, VK_RETURN, VK_RIGHT, VK_SHIFT,
    VK_SPACE, VK_UP, TRACKMOUSEEVENT, TME_LEAVE,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, CallWindowProcW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GetClientRect, GetMessageW, GetParent, GetWindowLongPtrW, KillTimer, LoadCursorW, LoadIconW, PostMessageW,
    PostQuitMessage, RegisterClassW, SendMessageW, SetCursor, SetWindowLongPtrW, ShowWindow,
    SystemParametersInfoW, TranslateMessage, CS_HREDRAW, CS_VREDRAW, ES_AUTOHSCROLL, ES_LEFT, ES_NOHIDESEL,
    GWLP_USERDATA, GWLP_WNDPROC, HTCLIENT, IDC_ARROW, IDC_HAND, IDI_APPLICATION, MSG, SW_SHOW, WM_CHAR, WM_CLOSE,
    WM_CTLCOLOREDIT, WM_DESTROY, WM_ERASEBKGND, WM_GETMINMAXINFO, WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCCREATE, WM_PAINT, WM_SETFOCUS, WM_SETFONT, WM_SETCURSOR, WM_SIZE,
    WM_SYSKEYDOWN, WM_TIMER, WNDCLASSW, WNDPROC, WS_CHILD, WS_CLIPCHILDREN, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
    MINMAXINFO, SPI_GETWORKAREA,
};

use crate::layout::{logical_px, StyleKey};
use crate::loader::LoadedPage;
use crate::ui::app::{theme, App, ScrollbarHit, APP_NAME, TIMER_LOADING, WM_APP_LOADED, WM_APP_NAVIGATE};
use crate::ui::gdi::wide_nul;
use crate::urls;

// A few control/message constants that live in windows-sys features we don't
// otherwise need.
const WM_MOUSELEAVE: u32 = 0x02A3;
const EM_SETSEL: u32 = 0x00B1;
const EM_SETMARGINS: u32 = 0x00D3;
const EM_SETCUEBANNER: u32 = 0x1501;
const EC_RIGHTMARGIN: usize = 0x0002;

static EDIT_OLD_PROC: AtomicIsize = AtomicIsize::new(0);

fn sx(lparam: LPARAM) -> i32 {
    (lparam & 0xFFFF) as i16 as i32
}

fn sy(lparam: LPARAM) -> i32 {
    ((lparam >> 16) & 0xFFFF) as i16 as i32
}

fn key_down(vk: u16) -> bool {
    unsafe { (GetKeyState(vk as i32) as u16 & 0x8000) != 0 }
}

unsafe fn app_ptr(hwnd: HWND) -> Option<&'static mut App> {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut App;
    ptr.as_mut()
}

/// Current DPI scale factor (1.0 at 96 DPI).
fn system_scale() -> f64 {
    unsafe {
        let dpi = GetDpiForSystem();
        if dpi >= 48 {
            return dpi as f64 / 96.0;
        }
        let dc = GetDC(0);
        if dc == 0 {
            return 1.0;
        }
        let dpi = GetDeviceCaps(dc, LOGPIXELSX as i32);
        ReleaseDC(0, dc);
        if dpi >= 48 {
            dpi as f64 / 96.0
        } else {
            1.0
        }
    }
}

/// Open the Feather Lite window and run until it is closed.
/// `initial` is optional raw address-bar input (URL, domain or search terms).
pub fn run(initial: Option<String>) -> Result<(), String> {
    unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::SetProcessDPIAware();
    }
    let scale = system_scale().clamp(1.0, 3.0);

    let class_name = wide_nul("FeatherLiteWindow");
    let window_title = wide_nul(APP_NAME);
    let edit_class = wide_nul("EDIT");
    let edit_text = wide_nul("");

    let hinstance = unsafe { GetModuleHandleW(null()) };
    if hinstance == 0 {
        return Err("Could not get the application module handle.".to_string());
    }

    let wc = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(wndproc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: unsafe { LoadIconW(0, IDI_APPLICATION) },
        hCursor: unsafe { LoadCursorW(0, IDC_ARROW) },
        hbrBackground: 0,
        lpszMenuName: null(),
        lpszClassName: class_name.as_ptr(),
    };
    let atom = unsafe { RegisterClassW(&wc) };
    if atom == 0 {
        return Err("Could not register the Feather Lite window class.".to_string());
    }

    let style = WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN;

    // Size and center the window on the primary work area.
    let mut work = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    unsafe {
        SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut work as *mut _ as *mut _, 0);
    }
    let work_w = (work.right - work.left).max(640);
    let work_h = (work.bottom - work.top).max(480);

    let want_w = (1120.0 * scale).round() as i32;
    let want_h = (820.0 * scale).round() as i32;
    let mut outer = RECT {
        left: 0,
        top: 0,
        right: want_w,
        bottom: want_h,
    };
    unsafe {
        AdjustWindowRectEx(&mut outer, style, 0, 0);
    }
    let outer_w = (outer.right - outer.left).min(work_w);
    let outer_h = (outer.bottom - outer.top).min(work_h);
    let x = work.left + (work_w - outer_w) / 2;
    let y = work.top + (work_h - outer_h) / 2;

    let hwnd = unsafe {
        CreateWindowExW(
            0,
            class_name.as_ptr(),
            window_title.as_ptr(),
            style,
            x,
            y,
            outer_w,
            outer_h,
            0,
            0,
            hinstance,
            null(),
        )
    };
    if hwnd == 0 {
        return Err("Could not create the Feather Lite window.".to_string());
    }

    let edit_hwnd = unsafe {
        CreateWindowExW(
            0,
            edit_class.as_ptr(),
            edit_text.as_ptr(),
            WS_CHILD | WS_VISIBLE | (ES_LEFT | ES_AUTOHSCROLL | ES_NOHIDESEL) as u32,
            0,
            0,
            10,
            10,
            hwnd,
            0,
            hinstance,
            null(),
        )
    };
    if edit_hwnd == 0 {
        unsafe {
            DestroyWindow(hwnd);
        }
        return Err("Could not create the address bar.".to_string());
    }

    // Subclass the EDIT so Enter navigates, Escape returns focus to the page,
    // Ctrl+A selects the address, and wheel events scroll the page.
    unsafe {
        let old = SetWindowLongPtrW(edit_hwnd, GWLP_WNDPROC, edit_proc as *const () as usize as isize);
        EDIT_OLD_PROC.store(old, Ordering::Relaxed);
    }

    let mut client = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    unsafe {
        GetClientRect(hwnd, &mut client);
    }
    let width = (client.right - client.left).max(1);
    let height = (client.bottom - client.top).max(1);

    let mut app = Box::new(App::new(hwnd, edit_hwnd, width, height, scale));

    unsafe {
        // Address bar font comes from the shared font cache, which lives as
        // long as the App (and therefore longer than the EDIT child window).
        let edit_font = app.fonts.entry(StyleKey::new(logical_px(15.0, scale), false, false, false)).hfont;
        SendMessageW(edit_hwnd, WM_SETFONT, edit_font as WPARAM, 1);
        let margins: LPARAM = (6usize | (6usize << 16)) as LPARAM;
        SendMessageW(edit_hwnd, EM_SETMARGINS, EC_RIGHTMARGIN | 0x0001, margins);
        let cue = wide_nul("Search or enter address");
        SendMessageW(edit_hwnd, EM_SETCUEBANNER, 1, cue.as_ptr() as LPARAM);

        let app_raw: *mut App = &mut *app;
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, app_raw as isize);
        app.on_resize();
    }

    unsafe {
        ShowWindow(hwnd, SW_SHOW);
        UpdateWindow(hwnd);
        SetFocus(hwnd);
    }

    if let Some(input) = initial {
        let trimmed = input.trim();
        if !trimmed.is_empty() {
            if let Some(url) = urls::normalize_input(trimmed) {
                app.submit_address(&url);
            }
        }
    }

    // ---- Message loop ------------------------------------------------------
    let mut msg: MSG = unsafe { std::mem::zeroed() };
    loop {
        let result = unsafe { GetMessageW(&mut msg, 0, 0, 0) };
        if result <= 0 {
            break;
        }
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    // The window (and its child EDIT) is gone now; release fonts, brushes and
    // cached pages once, after no window can reference them any more.
    drop(app);
    Ok(())
}

unsafe extern "system" fn edit_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let parent = GetParent(hwnd);
    match msg {
        WM_KEYDOWN => {
            let vk = wparam as u16;
            if vk == VK_RETURN {
                PostMessageW(parent, WM_APP_NAVIGATE, 0, 0);
                return 0;
            }
            if vk == VK_ESCAPE {
                if let Some(app) = app_ptr(parent) {
                    app.hover_button = None;
                }
                SetFocus(parent);
                InvalidateRect(parent, null(), 0);
                return 0;
            }
            if vk == VK_A && key_down(VK_CONTROL) {
                SendMessageW(hwnd, EM_SETSEL, 0, -1);
                return 0;
            }
            if vk == VK_F6 {
                // Already focused: just select everything so typing replaces it.
                SendMessageW(hwnd, EM_SETSEL, 0, -1);
                return 0;
            }
        }
        WM_CHAR => {
            let ch = wparam as u32;
            if ch == 13 || ch == 27 {
                return 0;
            }
        }
        WM_MOUSEWHEEL => {
            PostMessageW(parent, msg, wparam, lparam);
            return 0;
        }
        WM_SETFOCUS | WM_KILLFOCUS => {
            InvalidateRect(parent, null(), 0);
        }
        _ => {}
    }
    let old = EDIT_OLD_PROC.load(Ordering::Relaxed);
    if old == 0 {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let proc: WNDPROC = std::mem::transmute::<isize, WNDPROC>(old);
    CallWindowProcW(proc, hwnd, msg, wparam, lparam)
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            if let Some(app) = app_ptr(hwnd) {
                render::paint(app);
                return 0;
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_SIZE => {
            if let Some(app) = app_ptr(hwnd) {
                let w = (lparam & 0xFFFF) as i32;
                let h = ((lparam >> 16) & 0xFFFF) as i32;
                app.width = w;
                app.height = h;
                app.on_resize();
                return 0;
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_GETMINMAXINFO => {
            let Some(app) = app_ptr(hwnd) else {
                return DefWindowProcW(hwnd, msg, wparam, lparam);
            };
            let info = lparam as *mut MINMAXINFO;
            if info.is_null() {
                return 0;
            }
            let style = WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN;
            let mut rect = RECT {
                left: 0,
                top: 0,
                right: (680.0 * app.scale).round() as i32,
                bottom: (460.0 * app.scale).round() as i32,
            };
            AdjustWindowRectEx(&mut rect, style, 0, 0);
            (*info).ptMinTrackSize = POINT {
                x: rect.right - rect.left,
                y: rect.bottom - rect.top,
            };
            0
        }
        WM_MOUSEMOVE => {
            let Some(app) = app_ptr(hwnd) else {
                return 0;
            };
            let x = sx(lparam);
            let y = sy(lparam);
            if !app.tracking_mouse {
                let mut track = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                TrackMouseEvent(&mut track);
                app.tracking_mouse = true;
            }
            if app.scrollbar_drag.is_some() {
                app.update_scrollbar_drag(y);
            }
            app.update_hover(x, y);
            0
        }
        WM_MOUSELEAVE => {
            if let Some(app) = app_ptr(hwnd) {
                app.tracking_mouse = false;
                if app.scrollbar_drag.is_none() {
                    app.clear_hover();
                }
            }
            0
        }
        WM_LBUTTONDOWN => {
            let Some(app) = app_ptr(hwnd) else {
                return 0;
            };
            SetFocus(hwnd);
            let x = sx(lparam);
            let y = sy(lparam);
            handle_click(app, x, y);
            0
        }
        WM_LBUTTONUP => {
            if let Some(app) = app_ptr(hwnd) {
                if app.scrollbar_drag.take().is_some() {
                    ReleaseCapture();
                    app.invalidate();
                }
            }
            0
        }
        WM_MOUSEWHEEL => {
            if let Some(app) = app_ptr(hwnd) {
                let delta = ((wparam >> 16) & 0xFFFF) as i16 as i32;
                app.scroll_wheel(delta);
            }
            0
        }
        WM_SETCURSOR => {
            if (lparam & 0xFFFF) as u32 == HTCLIENT {
                if let Some(app) = app_ptr(hwnd) {
                    let cursor = if app.cursor_hand {
                        LoadCursorW(0, IDC_HAND)
                    } else {
                        LoadCursorW(0, IDC_ARROW)
                    };
                    SetCursor(cursor);
                    return 1;
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_KEYDOWN => {
            if let Some(app) = app_ptr(hwnd) {
                if handle_key(app, wparam as u16) {
                    return 0;
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_SYSKEYDOWN => {
            let Some(app) = app_ptr(hwnd) else {
                return DefWindowProcW(hwnd, msg, wparam, lparam);
            };
            let vk = wparam as u16;
            if key_down(VK_MENU) {
                if vk == VK_LEFT {
                    app.go_back();
                    return 0;
                }
                if vk == VK_RIGHT {
                    app.go_forward();
                    return 0;
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_CHAR => {
            // Printable characters belong in the address bar, not the page.
            0
        }
        WM_CTLCOLOREDIT => {
            if let Some(app) = app_ptr(hwnd) {
                let hdc = wparam as windows_sys::Win32::Graphics::Gdi::HDC;
                SetTextColor(hdc, gdi::rgb(theme::INK));
                SetBkColor(hdc, gdi::rgb(theme::WHITE));
                return app.edit_brush as LRESULT;
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_TIMER => {
            if wparam == TIMER_LOADING {
                if let Some(app) = app_ptr(hwnd) {
                    app.on_timer();
                }
                return 0;
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_APP_NAVIGATE => {
            if let Some(app) = app_ptr(hwnd) {
                // Read before focus leaves the EDIT.
                let text = app::get_edit_text(app.edit_hwnd);
                SetFocus(hwnd);
                app.submit_address(&text);
            }
            0
        }
        WM_APP_LOADED => {
            let generation = wparam as u64;
            let raw = lparam as *mut Result<LoadedPage, String>;
            let result = if raw.is_null() {
                None
            } else {
                Some(*Box::from_raw(raw))
            };
            if let Some(result) = result {
                if let Some(app) = app_ptr(hwnd) {
                    app.finish_load(generation, result);
                }
            }
            0
        }
        WM_SETFOCUS | WM_KILLFOCUS => {
            if let Some(app) = app_ptr(hwnd) {
                app.invalidate();
            }
            0
        }
        WM_CLOSE => {
            DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => {
            // Detach the App first so no later message can reach it. The Box
            // itself is dropped after the message loop in `run`.
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            KillTimer(hwnd, TIMER_LOADING);
            PostQuitMessage(0);
            0
        }
        WM_NCCREATE => DefWindowProcW(hwnd, msg, wparam, lparam),
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe fn focus_address(app: &App) {
    SetFocus(app.edit_hwnd);
    SendMessageW(app.edit_hwnd, EM_SETSEL, 0, -1);
    InvalidateRect(app.hwnd, null(), 0);
}

unsafe fn handle_click(app: &mut App, x: i32, y: i32) {
    if let Some(id) = app.button_at(x, y) {
        app.click_button(id);
        app.update_hover(x, y);
        return;
    }
    let c = app.chrome();
    if c.address.contains(x, y) {
        focus_address(app);
        return;
    }
    if y >= c.content_top && y < c.content_bottom {
        if let Some(hit) = app.scrollbar_hit(x, y) {
            match hit {
                ScrollbarHit::Thumb { offset } => {
                    app.scrollbar_drag = Some(offset);
                    SetCapture(app.hwnd);
                    app.invalidate();
                }
                ScrollbarHit::PageUp => app.page_up(),
                ScrollbarHit::PageDown => app.page_down(),
            }
            return;
        }
        let link = app.layout.as_ref().and_then(|layout| {
            layout.link_at(x, y - c.content_top + app.scroll_y)
        });
        if let Some(index) = link {
            app.activate_link(index);
        }
    }
    app.update_hover(x, y);
}

unsafe fn handle_key(app: &mut App, vk: u16) -> bool {
    let ctrl = key_down(VK_CONTROL);
    let shift = key_down(VK_SHIFT);

    if (vk == VK_L && ctrl) || vk == VK_F6 {
        focus_address(app);
        return true;
    }
    if vk == VK_R && ctrl {
        app.reload();
        return true;
    }
    if vk == VK_F5 {
        app.reload();
        return true;
    }
    match vk {
        VK_UP => {
            let step = app.line_step();
            app.scroll_by(-step);
            true
        }
        VK_DOWN => {
            let step = app.line_step();
            app.scroll_by(step);
            true
        }
        VK_PRIOR => {
            app.page_up();
            true
        }
        VK_NEXT => {
            app.page_down();
            true
        }
        VK_SPACE => {
            if shift {
                app.page_up();
            } else {
                app.page_down();
            }
            true
        }
        VK_HOME => {
            app.scroll_to_top();
            true
        }
        VK_END => {
            app.scroll_to_bottom();
            true
        }
        VK_LEFT if key_down(VK_MENU) => {
            app.go_back();
            true
        }
        VK_RIGHT if key_down(VK_MENU) => {
            app.go_forward();
            true
        }
        _ => false,
    }
}
