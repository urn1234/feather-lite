#![windows_subsystem = "windows"]
//! Feather Lite browser: a native Win32 tabbed shell around the installed
//! Microsoft Edge WebView2 runtime (Chromium).

mod app;
mod gdi;
mod render;
mod trial;
mod webview;

use std::ffi::c_void;
use std::mem::size_of;
use std::path::PathBuf;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{InvalidateRect, UpdateWindow, HDC};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_CONTROL, VK_ESCAPE, VK_MENU,
    VK_RETURN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetMessageW,
    GetSystemMetrics, LoadCursorW, MessageBoxW, PostQuitMessage, RegisterClassW, SendMessageW,
    SetCursor, SetForegroundWindow, SetProcessDPIAware, SetWindowLongPtrW, ShowWindow,
    TranslateMessage, CREATESTRUCTW, CS_HREDRAW, CS_VREDRAW, ES_AUTOHSCROLL, ES_LEFT, ES_NOHIDESEL,
    GWLP_USERDATA, HMENU, IDC_ARROW, IDC_HAND, MB_ICONERROR, MB_OK, MINMAXINFO, MSG, SM_CXSCREEN,
    SM_CYSCREEN, SW_SHOW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_CLOSE, WM_CREATE, WM_CTLCOLOREDIT,
    WM_DESTROY, WM_ERASEBKGND, WM_GETMINMAXINFO, WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONDOWN,
    WM_MBUTTONDOWN, WM_MOUSEMOVE, WM_MOVE, WM_PAINT, WM_SETFOCUS, WM_SETFONT, WM_SETCURSOR, WM_SIZE,
    WM_SYSKEYDOWN, WM_TIMER, WNDCLASSW, WS_CHILD, WS_CLIPCHILDREN, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
};

use app::{app_ptr, normalize_input, BrowserApp, DEFAULT_URL, WM_APP_COMMAND};
use gdi::FontKey;

const WM_MOUSELEAVE: u32 = 0x02A3;
const EM_SETCUEBANNER: u32 = 0x1501;
const HTCLIENT: u32 = 1;

struct CreateParams {
    initial_url: Option<String>,
}

unsafe fn loword(v: isize) -> i32 {
    (v & 0xFFFF) as u16 as i16 as i32
}

unsafe fn hiword(v: isize) -> i32 {
    ((v >> 16) & 0xFFFF) as u16 as i16 as i32
}

unsafe fn on_create(hwnd: HWND, lp: LPARAM) -> LRESULT {
    let cs = &*(lp.0 as *const CREATESTRUCTW);
    let params = &*(cs.lpCreateParams as *const CreateParams);
    let initial = params.initial_url.clone();

    let hinst = match GetModuleHandleW(None) {
        Ok(h) => h,
        Err(_) => return LRESULT(-1),
    };

    // Address bar edit control
    let edit_style = WINDOW_STYLE(
        WS_CHILD.0 | WS_VISIBLE.0 | (ES_LEFT | ES_AUTOHSCROLL | ES_NOHIDESEL) as u32,
    );
    let edit_hwnd = match CreateWindowExW(
        WINDOW_EX_STYLE(0),
        w!("EDIT"),
        PCWSTR::null(),
        edit_style,
        0,
        0,
        10,
        10,
        Some(hwnd),
        None,
        Some(HINSTANCE(hinst.0)),
        None,
    ) {
        Ok(h) => h,
        Err(_) => return LRESULT(-1),
    };

    let mut rc = RECT::default();
    let _ = GetClientRect(hwnd, &mut rc);
    let width = (rc.right - rc.left).max(1);
    let height = (rc.bottom - rc.top).max(1);
    let dpi = GetDpiForSystem();
    let scale = if dpi >= 96 { dpi as f64 / 96.0 } else { 1.0 };

    let app = Box::new(BrowserApp::new(hwnd, edit_hwnd, width, height, scale, initial));
    let app_ptr_raw = Box::into_raw(app);
    SetWindowLongPtrW(hwnd, GWLP_USERDATA, app_ptr_raw as isize);
    let app = &mut *app_ptr_raw;

    // Font for the address bar and placeholder text
    let font_entry = app.fonts.entry(FontKey::new((14.0 * scale).round() as i32, false));
    SendMessageW(
        edit_hwnd,
        WM_SETFONT,
        Some(WPARAM(font_entry.hfont.0 as usize)),
        Some(LPARAM(1)),
    );
    let cue = gdi::wide_nul("Search or enter address");
    SendMessageW(
        edit_hwnd,
        EM_SETCUEBANNER,
        Some(WPARAM(1)),
        Some(LPARAM(cue.as_ptr() as isize)),
    );

    app.update_bounds();
    app.sync_edit_brush();
    LRESULT(0)
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_CREATE => on_create(hwnd, lp),
        WM_SIZE => {
            if let Some(app) = app_ptr(hwnd) {
                app.on_resize(loword(lp.0), hiword(lp.0));
            }
            LRESULT(0)
        }
        WM_GETMINMAXINFO => {
            let mmi = &mut *(lp.0 as *mut MINMAXINFO);
            let scale = match app_ptr(hwnd) {
                Some(app) => app.scale,
                None => 1.0,
            };
            mmi.ptMinTrackSize.x = (760.0 * scale) as i32;
            mmi.ptMinTrackSize.y = (520.0 * scale) as i32;
            LRESULT(0)
        }
        WM_PAINT => {
            if let Some(app) = app_ptr(hwnd) {
                app.paint();
                LRESULT(0)
            } else {
                DefWindowProcW(hwnd, msg, wp, lp)
            }
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_MOUSEMOVE => {
            if let Some(app) = app_ptr(hwnd) {
                let x = loword(lp.0);
                let y = hiword(lp.0);
                app.on_mouse_move(x, y);
                if !app.tracking_mouse {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    if TrackMouseEvent(&mut tme).is_ok() {
                        app.tracking_mouse = true;
                    }
                }
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            if let Some(app) = app_ptr(hwnd) {
                app.on_mouse_leave();
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            if let Some(app) = app_ptr(hwnd) {
                app.on_click(loword(lp.0), hiword(lp.0));
            }
            LRESULT(0)
        }
        WM_MBUTTONDOWN => {
            if let Some(app) = app_ptr(hwnd) {
                app.on_middle_click(loword(lp.0), hiword(lp.0));
            }
            LRESULT(0)
        }
        WM_SETCURSOR => {
            if (lp.0 & 0xFFFF) as u32 == HTCLIENT {
                if let Some(app) = app_ptr(hwnd) {
                    let cursor = LoadCursorW(None, if app.cursor_hand { IDC_HAND } else { IDC_ARROW })
                        .unwrap_or_default();
                    SetCursor(Some(cursor));
                    return LRESULT(1);
                }
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            if let Some(app) = app_ptr(hwnd) {
                let vk = wp.0 as u16;
                let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
                let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
                let alt = GetKeyState(VK_MENU.0 as i32) < 0;
                if app.handle_key(vk, ctrl, shift, alt) {
                    return LRESULT(0);
                }
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_TIMER => {
            if let Some(app) = app_ptr(hwnd) {
                app.on_timer(wp.0);
            }
            LRESULT(0)
        }
        WM_CTLCOLOREDIT => {
            if let Some(app) = app_ptr(hwnd) {
                let hdc = HDC(wp.0 as *mut c_void);
                return LRESULT(app.on_ctl_color_edit(hdc));
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_SETFOCUS | WM_KILLFOCUS => {
            if let Some(app) = app_ptr(hwnd) {
                app.on_focus_changed();
            }
            LRESULT(0)
        }
        WM_MOVE => {
            if let Some(app) = app_ptr(hwnd) {
                app.notify_moved();
            }
            LRESULT(0)
        }
        WM_APP_COMMAND => {
            if let Some(app) = app_ptr(hwnd) {
                app.execute_command(wp.0);
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            // Close the web view first so its child windows / browser process shut down cleanly.
            if let Some(app) = app_ptr(hwnd) {
                if let Some(browser) = app.browser.take() {
                    let _ = browser.controller.Close();
                }
            }
            let ptr = SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) as *mut BrowserApp;
            if !ptr.is_null() {
                drop(Box::from_raw(ptr));
            }
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

fn user_data_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("FeatherLite").join("WebView2")
}

fn parse_args() -> (Option<String>, Option<u16>) {
    let mut initial: Option<String> = None;
    let mut debug_port: Option<u16> = None;
    for arg in std::env::args().skip(1) {
        if let Some(port) = arg.strip_prefix("--remote-debugging-port=") {
            debug_port = port.parse::<u16>().ok();
        } else if arg.starts_with('-') {
            // Unknown switches are ignored.
        } else if initial.is_none() {
            initial = normalize_input(&arg);
        }
    }
    (initial, debug_port)
}

fn show_fatal(title: &str, message: &str) {
    let text = gdi::wide_nul(message);
    let cap = gdi::wide_nul(title);
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(text.as_ptr()),
            PCWSTR(cap.as_ptr()),
            MB_OK | MB_ICONERROR,
        );
    }
}

fn main() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let _ = SetProcessDPIAware();

        // 15-day trial: checked and persisted before any window or WebView2
        // starts, for every launch (including URL arguments).
        if let trial::Verdict::Expired { started, used_secs } = trial::enforce() {
            show_fatal(
                "Feather Lite - Trial expired",
                &trial::expired_message(started, used_secs),
            );
            return;
        }

        let (initial, debug_port) = parse_args();
        if let Some(port) = debug_port {
            if std::env::var_os("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS").is_none() {
                std::env::set_var(
                    "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS",
                    format!("--remote-debugging-port={port}"),
                );
            }
        }
        let initial = Some(initial.unwrap_or_else(|| DEFAULT_URL.to_string()));

        let hinst = match GetModuleHandleW(None) {
            Ok(h) => h,
            Err(e) => {
                show_fatal("Feather Lite", &format!("Could not get module handle: {e}"));
                return;
            }
        };
        let class_name = w!("FeatherLiteBrowserWindow");
        let cursor = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wndproc),
            hInstance: HINSTANCE(hinst.0),
            hCursor: cursor,
            lpszClassName: class_name,
            ..Default::default()
        };
        if RegisterClassW(&wc) == 0 {
            show_fatal("Feather Lite", "Could not register the browser window class.");
            return;
        }

        let dpi = GetDpiForSystem();
        let scale = if dpi >= 96 { dpi as f64 / 96.0 } else { 1.0 };
        let screen_w = GetSystemMetrics(SM_CXSCREEN);
        let screen_h = GetSystemMetrics(SM_CYSCREEN);
        let win_w = ((1300.0 * scale) as i32).min(screen_w - 40).max(800);
        let win_h = ((900.0 * scale) as i32).min(screen_h - 60).max(560);
        let win_x = ((screen_w - win_w) / 2).max(0);
        let win_y = ((screen_h - win_h) / 2).max(0);

        let params = Box::new(CreateParams { initial_url: initial });
        let params_ptr = &*params as *const CreateParams as *const c_void;

        let hwnd = match CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class_name,
            w!("Feather Lite"),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            win_x,
            win_y,
            win_w,
            win_h,
            None,
            None::<HMENU>,
            Some(HINSTANCE(hinst.0)),
            Some(params_ptr),
        ) {
            Ok(h) => h,
            Err(e) => {
                show_fatal("Feather Lite", &format!("Could not create the browser window: {e}"));
                return;
            }
        };
        drop(params);

        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = UpdateWindow(hwnd);
        let _ = SetForegroundWindow(hwnd);

        // Start WebView2 against the persistent profile folder.
        let user_data = user_data_dir();
        let _ = std::fs::create_dir_all(&user_data);
        let key = match app_ptr(hwnd) {
            Some(app) => webview::app_key(app),
            None => 0,
        };
        match webview::create(hwnd, &user_data, key) {
            Ok(browser) => {
                if let Some(app) = app_ptr(hwnd) {
                    app.attach_browser(browser);
                }
            }
            Err(message) => {
                let detailed = format!(
                    "WebView2 could not be started.\n\n{message}\n\nFeather Lite needs the Microsoft Edge WebView2 Runtime (installed with Windows 11, Edge and most Windows 10 systems). If it is missing, install the Evergreen WebView2 Runtime from Microsoft.\n\nIn the meantime, FeatherReader.exe (the lightweight reader) still works."
                );
                if let Some(app) = app_ptr(hwnd) {
                    app.init_error = Some(detailed.clone());
                    app.invalidate();
                }
                show_fatal("Feather Lite", &detailed);
            }
        }

        // Message loop
        let mut msg = MSG::default();
        loop {
            let ret = GetMessageW(&mut msg, None, 0, 0);
            if ret.0 <= 0 {
                break;
            }
            let mut handled = false;
            let mut edit_focus_event = false;
            let mut edit_hwnd = HWND(std::ptr::null_mut());
            if let Some(app) = app_ptr(hwnd) {
                edit_hwnd = app.edit_hwnd;
                if msg.hwnd == edit_hwnd && msg.message == WM_KEYDOWN {
                    let vk = msg.wParam.0 as u16;
                    let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
                    let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
                    let alt = GetKeyState(VK_MENU.0 as i32) < 0;
                    if vk == VK_RETURN.0 {
                        app.submit_address_from_edit();
                        handled = true;
                    } else if vk == VK_ESCAPE.0 {
                        app.revert_address();
                        handled = true;
                    } else if ctrl || alt || vk == 0x74 || vk == 0x7B {
                        if app.handle_key(vk, ctrl, shift, alt) {
                            handled = true;
                        }
                    }
                } else if msg.hwnd == edit_hwnd
                    && (msg.message == WM_SETFOCUS || msg.message == WM_KILLFOCUS)
                {
                    edit_focus_event = true;
                }
            }
            if handled {
                continue;
            }
            if edit_focus_event {
                let _ = InvalidateRect(Some(edit_hwnd), None, true);
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
                if let Some(app) = app_ptr(hwnd) {
                    app.on_focus_changed();
                }
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
