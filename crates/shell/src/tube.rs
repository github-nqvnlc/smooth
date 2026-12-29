//! A small window with YouTube that stays above the others. It is a process of its own: the browser in it, WebView2,
//! costs nothing until somebody wants it, and cannot take the bar down with it. Minimised, it goes on playing.
use smooth_core::{store, tube};
use smooth_platform::util;
use std::cell::{Cell, RefCell};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    take_pwstr, CallDevToolsProtocolMethodCompletedHandler, CoreWebView2EnvironmentOptions, CreateCoreWebView2ControllerCompletedHandler, CreateCoreWebView2EnvironmentCompletedHandler,
    DocumentTitleChangedEventHandler, NavigationStartingEventHandler, NewWindowRequestedEventHandler, SourceChangedEventHandler,
};
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{CREATE_NEW_PROCESS_GROUP, DETACHED_PROCESS};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;
use windows::Win32::UI::WindowsAndMessaging::*;

const CLASS: PCWSTR = w!("SmoothYouTube");
/// Marks the message with which a second copy hands over what was asked for.
const WORDS: usize = 0x536D_5954;
/// Longer than anything somebody would look for.
const LONGEST: usize = 2000;
/// The pages are made for wider windows than this one.
const ZOOM: f64 = 0.7;
/// The button for the full screen of YouTube itself: here that is this window. A page may only do so after a click,
/// and choosing the video was one. That counts for one try only, so each is said anew.
const FILL: &str = r#"{"userGesture":true,"expression":"(()=>{const v=document.querySelector('#movie_player video'),b=document.querySelector('#movie_player .ytp-fullscreen-button');if(v&&v.readyState>1&&b&&document.hasFocus()&&!document.fullscreenElement)b.click()})()"}"#;
/// The timer that tries it, how often, and how many times.
const FILLING: usize = 1;
const EVERY: u32 = 1000;
const TRIES: u32 = 10;

struct Page {
    controller: ICoreWebView2Controller,
    view: ICoreWebView2,
}
thread_local! {
    static PAGE: RefCell<Option<Page>> = const { RefCell::new(None) };
    /// A video still wants the whole window, and how many times it may ask until somebody comes back to it.
    static WANTED: Cell<bool> = const { Cell::new(false) };
    static LEFT: Cell<u32> = const { Cell::new(0) };
}
/// Never held while Windows or the browser is called: both may come back here.
fn page() -> Option<(ICoreWebView2Controller, ICoreWebView2)> {
    PAGE.with_borrow(|p| p.as_ref().map(|p| (p.controller.clone(), p.view.clone())))
}

/// From the bar: start the window, or let the one that is there do it.
pub fn ask(what: &str) {
    if let Ok(exe) = std::env::current_exe() {
        let _ = Command::new(exe).args(["--youtube", what]).creation_flags(CREATE_NEW_PROCESS_GROUP.0 | DETACHED_PROCESS.0).spawn();
    }
}

pub fn run(what: &str) -> Result<()> {
    unsafe {
        if let Ok(h) = FindWindowW(CLASS, None) {
            return hand_over(h, what);
        }
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        // On the bar it is an app of its own and not a part of Smooth.
        let _ = SetCurrentProcessExplicitAppUserModelID(w!("Smooth.YouTube"));
        let h = window()?;
        let _ = ShowWindow(h, SW_SHOWNORMAL);
        util::foreground(h);
        open(h, &tube::address(what))?;
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
        Ok(())
    }
}

unsafe fn hand_over(h: HWND, what: &str) -> Result<()> {
    unsafe {
        if what.trim().is_empty() {
            if !IsIconic(h).as_bool() {
                return ShowWindowAsync(h, SW_MINIMIZE).ok();
            }
        } else {
            let text: Vec<u16> = what.encode_utf16().take(LONGEST).collect();
            let data = COPYDATASTRUCT { dwData: WORDS, cbData: size_of_val(&text[..]) as u32, lpData: text.as_ptr() as _ };
            SendMessageTimeoutW(h, WM_COPYDATA, WPARAM(0), LPARAM(&data as *const _ as isize), SMTO_ABORTIFHUNG, 3000, None);
        }
        if IsIconic(h).as_bool() {
            let _ = ShowWindowAsync(h, SW_RESTORE);
        }
        util::foreground(h);
        Ok(())
    }
}

/// Where the window was: left, top, width, height.
fn place_file() -> PathBuf {
    util::data_dir().join("youtube.json")
}
/// The last place if a screen is still there, or else the lower right corner, above the bar.
unsafe fn place() -> [i32; 4] {
    unsafe {
        if let [x, y, w, h] = store::load::<Vec<i32>>(&place_file())[..] {
            let r = RECT { left: x, top: y, right: x.saturating_add(w), bottom: y.saturating_add(h) };
            if w >= 200 && h >= 150 && !MonitorFromRect(&r, MONITOR_DEFAULTTONULL).is_invalid() {
                return [x, y, w, h];
            }
        }
        let mut i = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY), &mut i);
        let r = i.rcWork;
        let w = ((r.right - r.left) * 28 / 100).max(400);
        let h = w * 9 / 16 + 32;
        [r.right - w - 16, r.bottom - h - 72, w, h]
    }
}
unsafe fn keep_place(h: HWND) {
    unsafe {
        let mut r = RECT::default();
        if !IsIconic(h).as_bool() && !IsZoomed(h).as_bool() && GetWindowRect(h, &mut r).is_ok() {
            let _ = store::save(&place_file(), &[r.left, r.top, r.right - r.left, r.bottom - r.top]);
        }
    }
}

unsafe fn window() -> Result<HWND> {
    unsafe {
        let hi = GetModuleHandleW(None)?;
        let wc = WNDCLASSW {
            lpfnWndProc: Some(proc),
            hInstance: hi.into(),
            lpszClassName: CLASS,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
            ..Default::default()
        };
        if RegisterClassW(&wc) == 0 {
            return Err(Error::from_thread());
        }
        let [x, y, w, h] = place();
        let win = CreateWindowExW(WS_EX_TOPMOST, CLASS, w!("YouTube"), WS_OVERLAPPEDWINDOW, x, y, w, h, None, None, Some(hi.into()), None)?;
        let dark = BOOL(1);
        let _ = DwmSetWindowAttribute(win, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const _ as _, 4);
        Ok(win)
    }
}

unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match m {
            WM_SIZE if w.0 as u32 != SIZE_MINIMIZED => fit(h),
            WM_MOVE => {
                if let Some((c, _)) = page() {
                    let _ = c.NotifyParentWindowPositionChanged();
                }
            }
            WM_EXITSIZEMOVE => keep_place(h),
            WM_ACTIVATE => {
                // The browser allows the whole window only to a page somebody is at, so this may have waited for them.
                if w.0 & 0xFFFF != 0 && WANTED.get() {
                    fill(h);
                }
                // This hands on the keyboard.
                return DefWindowProcW(h, m, w, l);
            }
            WM_TIMER if w.0 == FILLING => try_fill(h),
            WM_SETFOCUS => {
                if let Some((c, _)) = page() {
                    let _ = c.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
                }
            }
            WM_GETMINMAXINFO => {
                let k = GetDpiForWindow(h).max(96) as i32;
                (*(l.0 as *mut MINMAXINFO)).ptMinTrackSize = POINT { x: 320 * k / 96, y: 220 * k / 96 };
            }
            WM_DPICHANGED => {
                let r = *(l.0 as *const RECT);
                let _ = SetWindowPos(h, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
            }
            WM_COPYDATA => {
                let d = &*(l.0 as *const COPYDATASTRUCT);
                if d.dwData != WORDS || d.lpData.is_null() || d.cbData as usize > LONGEST * 2 {
                    return LRESULT(0);
                }
                let what = util::utf16(std::slice::from_raw_parts(d.lpData as *const u8, d.cbData as usize));
                if let Some((_, v)) = page() {
                    let _ = v.Navigate(&HSTRING::from(tube::address(&what)));
                }
                return LRESULT(1);
            }
            WM_DESTROY => {
                if let Some(p) = PAGE.take() {
                    let _ = p.controller.Close();
                }
                PostQuitMessage(0);
            }
            _ => return DefWindowProcW(h, m, w, l),
        }
        LRESULT(0)
    }
}
/// The page fills the window.
unsafe fn fit(h: HWND) {
    unsafe {
        let mut r = RECT::default();
        if let (Some((c, _)), Ok(())) = (page(), GetClientRect(h, &mut r)) {
            let _ = c.SetBounds(r);
        }
    }
}

/// What a getter of the browser gives out as text.
fn text(get: impl FnOnce(*mut PWSTR) -> Result<()>) -> String {
    let mut p = PWSTR::null();
    if get(&mut p).is_ok() {
        take_pwstr(p)
    } else {
        String::new()
    }
}
fn browse(url: &str) {
    if ["https://", "http://"].iter().any(|s| url.starts_with(s)) {
        util::open(url);
    }
}

unsafe fn open(h: HWND, address: &str) -> Result<()> {
    unsafe {
        let folder = util::data_dir().join("youtube");
        // Who opens a link to a video wants to see it play.
        let options: ICoreWebView2EnvironmentOptions = CoreWebView2EnvironmentOptions::default().into();
        options.SetAdditionalBrowserArguments(w!("--autoplay-policy=no-user-gesture-required"))?;
        let (tx, rx) = std::sync::mpsc::channel();
        CreateCoreWebView2EnvironmentCompletedHandler::wait_for_async_operation(
            Box::new(move |done| CreateCoreWebView2EnvironmentWithOptions(PCWSTR::null(), &HSTRING::from(folder.as_os_str()), &options, &done).map_err(webview2_com::Error::WindowsError)),
            Box::new(move |code, made| {
                code?;
                let _ = tx.send(made);
                Ok(())
            }),
        )
        .map_err(wrong)?;
        let env = rx.try_recv().ok().flatten().ok_or(E_POINTER)?;
        let (tx, rx) = std::sync::mpsc::channel();
        CreateCoreWebView2ControllerCompletedHandler::wait_for_async_operation(
            Box::new(move |done| env.CreateCoreWebView2Controller(h, &done).map_err(webview2_com::Error::WindowsError)),
            Box::new(move |code, made| {
                code?;
                let _ = tx.send(made);
                Ok(())
            }),
        )
        .map_err(wrong)?;
        let controller = rx.try_recv().ok().flatten().ok_or(E_POINTER)?;
        // It takes a moment, and somebody may have closed the window by now.
        if !IsWindow(Some(h)).as_bool() {
            let _ = controller.Close();
            return Ok(());
        }
        let view = controller.CoreWebView2()?;
        let s = view.Settings()?;
        s.SetAreDevToolsEnabled(false)?;
        s.SetIsStatusBarEnabled(false)?;
        controller.SetZoomFactor(ZOOM)?;
        events(h, &view)?;
        view.Navigate(&HSTRING::from(address))?;
        PAGE.set(Some(Page { controller, view }));
        fit(h);
        // The window had the keyboard before there was a page to hand it to.
        if GetForegroundWindow() == h {
            SendMessageW(h, WM_SETFOCUS, None, None);
        }
        Ok(())
    }
}
fn wrong(e: webview2_com::Error) -> Error {
    match e {
        webview2_com::Error::WindowsError(e) => e,
        e => Error::new(E_FAIL, format!("WebView2: {e:?}")),
    }
}

/// Let the video have the whole window, as soon as its player listens.
unsafe fn fill(h: HWND) {
    WANTED.set(true);
    LEFT.set(TRIES);
    unsafe { SetTimer(Some(h), FILLING, EVERY, None) };
}
unsafe fn try_fill(h: HWND) {
    unsafe {
        let left = LEFT.get();
        LEFT.set(left.saturating_sub(1));
        let Some((_, v)) = page() else { return };
        let mut full = BOOL(0);
        let _ = v.ContainsFullScreenElement(&mut full);
        let done = full.as_bool() || !tube::video(&text(|p| v.Source(p)));
        if done {
            WANTED.set(false);
        }
        if done || left == 0 {
            let _ = KillTimer(Some(h), FILLING);
            return;
        }
        let done = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_, _| Ok(())));
        let _ = v.CallDevToolsProtocolMethod(w!("Runtime.evaluate"), &HSTRING::from(FILL), &done);
    }
}

unsafe fn events(h: HWND, view: &ICoreWebView2) -> Result<()> {
    unsafe {
        let mut token = 0;
        view.add_DocumentTitleChanged(
            &DocumentTitleChangedEventHandler::create(Box::new(move |v, _| {
                if let Some(v) = v {
                    let t = text(|p| v.DocumentTitle(p));
                    let _ = SetWindowTextW(h, &HSTRING::from(if t.is_empty() { "YouTube" } else { &t }));
                }
                Ok(())
            })),
            &mut token,
        )?;
        // YouTube goes from page to page without loading one, so this hears of every video. Whoever leaves the
        // large picture to read something keeps it that way until the next one is chosen from a list.
        let mut before = false;
        view.add_SourceChanged(
            &SourceChangedEventHandler::create(Box::new(move |v, _| {
                if let Some(v) = v {
                    let now = tube::video(&text(|p| v.Source(p)));
                    if now && !before {
                        fill(h);
                    }
                    before = now;
                }
                Ok(())
            })),
            &mut token,
        )?;
        view.add_NavigationStarting(
            &NavigationStartingEventHandler::create(Box::new(|_, a| {
                if let Some(a) = a {
                    let url = text(|p| a.Uri(p));
                    if !tube::stays(&url) {
                        a.SetCancel(true)?;
                        browse(&url);
                    }
                }
                Ok(())
            })),
            &mut token,
        )?;
        view.add_NewWindowRequested(
            &NewWindowRequestedEventHandler::create(Box::new(|v, a| {
                if let (Some(v), Some(a)) = (v, a) {
                    a.SetHandled(true)?;
                    let url = text(|p| a.Uri(p));
                    if tube::stays(&url) {
                        v.Navigate(&HSTRING::from(url))?;
                    } else {
                        // A page may ask for windows nobody wanted.
                        let mut clicked = BOOL(0);
                        a.IsUserInitiated(&mut clicked)?;
                        if clicked.as_bool() {
                            browse(&url);
                        }
                    }
                }
                Ok(())
            })),
            &mut token,
        )?;
        Ok(())
    }
}
