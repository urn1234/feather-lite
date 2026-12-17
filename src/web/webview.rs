//! WebView2 embedding: creates the Chromium-backed web view and forwards its
//! events into `BrowserApp`.

use std::path::Path;
use std::sync::mpsc;

use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::*;
use windows::core::{BOOL, PCWSTR, PWSTR};
use windows::Win32::Foundation::{E_POINTER, HWND};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_MENU, VK_SHIFT};

use crate::app::{app_ptr, BrowserApp};

pub struct Browser {
    pub controller: ICoreWebView2Controller,
    pub webview: ICoreWebView2,
    _tokens: Vec<i64>,
}

fn take_string(ptr: PWSTR) -> String {
    if ptr.is_null() {
        String::new()
    } else {
        take_pwstr(ptr)
    }
}

unsafe fn with_app(key: usize, f: impl FnOnce(&mut BrowserApp)) {
    if key != 0 {
        let app = &mut *(key as *mut BrowserApp);
        f(app);
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Create the WebView2 environment and controller for `hwnd`.
///
/// `app_key` is the address of the live `BrowserApp` (stored in the window's
/// GWLP_USERDATA). It is only used from WebView2 callbacks on the UI thread.
pub fn create(hwnd: HWND, user_data: &Path, app_key: usize) -> std::result::Result<Browser, String> {
    unsafe {
        let user_data_w = wide(&user_data.to_string_lossy());

        let environment = {
            let (tx, rx) = mpsc::channel();
            CreateCoreWebView2EnvironmentCompletedHandler::wait_for_async_operation(
                Box::new(move |handler| {
                    CreateCoreWebView2EnvironmentWithOptions(
                        PCWSTR::null(),
                        PCWSTR(user_data_w.as_ptr()),
                        None,
                        &handler,
                    )
                    .map_err(webview2_com::Error::WindowsError)
                }),
                Box::new(move |error_code, environment| {
                    error_code?;
                    match environment {
                        Some(env) => {
                            let _ = tx.send(env);
                            Ok(())
                        }
                        None => Err(windows::core::Error::from(E_POINTER)),
                    }
                }),
            )
            .map_err(|e| format!("WebView2 runtime could not be started: {e}"))?;
            rx.recv()
                .map_err(|e| format!("WebView2 environment callback dropped: {e}"))?
        };

        let controller = {
            let (tx, rx) = mpsc::channel();
            CreateCoreWebView2ControllerCompletedHandler::wait_for_async_operation(
                Box::new(move |handler| {
                    environment
                        .CreateCoreWebView2Controller(hwnd, &handler)
                        .map_err(webview2_com::Error::WindowsError)
                }),
                Box::new(move |error_code, controller| {
                    error_code?;
                    match controller {
                        Some(c) => {
                            let _ = tx.send(c);
                            Ok(())
                        }
                        None => Err(windows::core::Error::from(E_POINTER)),
                    }
                }),
            )
            .map_err(|e| format!("WebView2 controller could not be created: {e}"))?;
            rx.recv()
                .map_err(|e| format!("WebView2 controller callback dropped: {e}"))?
        };

        let webview = controller
            .CoreWebView2()
            .map_err(|e| format!("WebView2 core unavailable: {e}"))?;

        if let Ok(settings) = webview.Settings() {
            let _ = settings.SetAreDevToolsEnabled(true);
            let _ = settings.SetIsStatusBarEnabled(false);
            // Zoom is handled by the shell (Ctrl+Plus / Ctrl+- / Ctrl+0).
            let _ = settings.SetIsZoomControlEnabled(false);
            let _ = settings.SetIsBuiltInErrorPageEnabled(true);
        }

        let mut tokens: Vec<i64> = Vec::new();
        let mut token: i64 = 0;

        // --- Accelerator keys (the web view has keyboard focus most of the time)
        let key_handler = AcceleratorKeyPressedEventHandler::create(Box::new(move |_sender, args| {
            if let Some(args) = args {
                let mut kind = COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN;
                let mut vk: u32 = 0;
                let _ = args.KeyEventKind(&mut kind);
                let _ = args.VirtualKey(&mut vk);
                let is_down = kind == COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN
                    || kind == COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN;
                if is_down && vk != 0 {
                    let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
                    let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
                    let alt = GetKeyState(VK_MENU.0 as i32) < 0;
                    with_app(app_key, |app| {
                        if app.handle_key(vk as u16, ctrl, shift, alt) {
                            let _ = args.SetHandled(true);
                        }
                    });
                }
            }
            Ok(())
        }));
        if controller
            .add_AcceleratorKeyPressed(&key_handler, &mut token)
            .is_ok()
        {
            tokens.push(token);
        }

        // --- Navigation starting
        let nav_start = NavigationStartingEventHandler::create(Box::new(move |_sender, args| {
            if let Some(args) = args {
                let mut uri = PWSTR::null();
                if args.Uri(&mut uri).is_ok() {
                    let url = take_string(uri);
                    with_app(app_key, |app| app.on_navigation_starting(url));
                }
            }
            Ok(())
        }));
        token = 0;
        if webview.add_NavigationStarting(&nav_start, &mut token).is_ok() {
            tokens.push(token);
        }

        // --- Source changed (also fires for in-page / history navigations)
        let source_changed = SourceChangedEventHandler::create(Box::new(move |sender, _args| {
            if let Some(sender) = sender {
                let mut uri = PWSTR::null();
                if sender.Source(&mut uri).is_ok() {
                    let url = take_string(uri);
                    with_app(app_key, |app| app.on_source_changed(url));
                }
            }
            Ok(())
        }));
        token = 0;
        if webview.add_SourceChanged(&source_changed, &mut token).is_ok() {
            tokens.push(token);
        }

        // --- History changed
        let history_changed = HistoryChangedEventHandler::create(Box::new(move |sender, _| {
            if let Some(sender) = sender {
                let mut back = BOOL(0);
                let mut forward = BOOL(0);
                let _ = sender.CanGoBack(&mut back);
                let _ = sender.CanGoForward(&mut forward);
                with_app(app_key, |app| app.on_can_navigate(back.as_bool(), forward.as_bool()));
            }
            Ok(())
        }));
        token = 0;
        if webview.add_HistoryChanged(&history_changed, &mut token).is_ok() {
            tokens.push(token);
        }

        // --- Navigation completed
        let nav_done = NavigationCompletedEventHandler::create(Box::new(move |_sender, args| {
            if let Some(args) = args {
                let mut ok = BOOL(0);
                if args.IsSuccess(&mut ok).is_ok() {
                    let ok = ok.as_bool();
                    with_app(app_key, |app| app.on_navigation_completed(ok));
                }
            }
            Ok(())
        }));
        token = 0;
        if webview.add_NavigationCompleted(&nav_done, &mut token).is_ok() {
            tokens.push(token);
        }

        // --- Document title
        let title_changed = DocumentTitleChangedEventHandler::create(Box::new(move |sender, _| {
            if let Some(sender) = sender {
                let mut title = PWSTR::null();
                if sender.DocumentTitle(&mut title).is_ok() {
                    let title = take_string(title);
                    with_app(app_key, |app| app.on_title_changed(title));
                }
            }
            Ok(())
        }));
        token = 0;
        if webview.add_DocumentTitleChanged(&title_changed, &mut token).is_ok() {
            tokens.push(token);
        }

        // --- window.open / target=_blank: open in a new tab of this shell
        let new_window = NewWindowRequestedEventHandler::create(Box::new(move |_sender, args| {
            if let Some(args) = args {
                let mut uri = PWSTR::null();
                if args.Uri(&mut uri).is_ok() {
                    let url = take_string(uri);
                    let lower = url.to_ascii_lowercase();
                    if lower.starts_with("http://") || lower.starts_with("https://") {
                        let _ = args.SetHandled(true);
                        with_app(app_key, |app| app.on_new_window(url));
                    }
                }
            }
            Ok(())
        }));
        token = 0;
        if webview.add_NewWindowRequested(&new_window, &mut token).is_ok() {
            tokens.push(token);
        }

        // --- Fullscreen video / elements
        let fullscreen = ContainsFullScreenElementChangedEventHandler::create(Box::new(move |sender, _| {
            if let Some(sender) = sender {
                let mut full = BOOL(0);
                if sender.ContainsFullScreenElement(&mut full).is_ok() {
                    let full = full.as_bool();
                    with_app(app_key, |app| app.on_fullscreen_changed(full));
                }
            }
            Ok(())
        }));
        token = 0;
        if webview.add_ContainsFullScreenElementChanged(&fullscreen, &mut token).is_ok() {
            tokens.push(token);
        }

        Ok(Browser {
            controller,
            webview,
            _tokens: tokens,
        })
    }
}

/// Address of the app state for callback capture. Kept here so `main` does not
/// need to know about raw pointer plumbing.
pub fn app_key(app: &BrowserApp) -> usize {
    app as *const BrowserApp as usize
}

#[allow(dead_code)]
pub fn current_app_key(hwnd: HWND) -> usize {
    unsafe {
        match app_ptr(hwnd) {
            Some(app) => app as *const BrowserApp as usize,
            None => 0,
        }
    }
}
