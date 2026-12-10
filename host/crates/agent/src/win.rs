//! Win32 implementation of `WindowSource`.
//!
//! For now (milestone M2) this polls with `EnumWindows`. Milestone M3 replaces polling with
//! `SetWinEventHook` (EVENT_OBJECT_CREATE/DESTROY/LOCATIONCHANGE/NAMECHANGE, EVENT_SYSTEM_FOREGROUND)
//! and adds canvas layout. Keep the filtering rules here in one place: they are heuristics and
//! will be refined with real apps (see docs/MILESTONES.md, M6).

use mosaic_hostcore::source::{Snapshot, WindowSource};
use mosaic_proto::{Rect, Size, Window, WindowKind};
use std::ffi::c_void;

use windows::core::{BOOL, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
};
use windows::Win32::System::Threading::{
    AttachThreadInput, GetCurrentThreadId, OpenProcess, QueryFullProcessImageNameW,
    PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{SendInput, INPUT, INPUT_MOUSE};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, EnumChildWindows, EnumWindows, GetClassNameW, GetForegroundWindow,
    GetSystemMetrics, GetWindow, GetWindowLongPtrW, GetWindowRect, GetWindowTextW,
    GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, PostMessageW,
    SetForegroundWindow, SetWindowPos, ShowWindow, GWL_EXSTYLE, GWL_STYLE, GW_OWNER,
    SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SWP_NOACTIVATE,
    SWP_NOSIZE, SWP_NOZORDER, SW_RESTORE, WM_CLOSE, WS_CAPTION, WS_EX_TOOLWINDOW, WS_POPUP,
};

/// Window classes that are part of the shell, never apps.
const IGNORED_CLASSES: &[&str] = &[
    "Progman",                    // desktop
    "WorkerW",                    // desktop wallpaper host
    "Shell_TrayWnd",              // taskbar
    "Shell_SecondaryTrayWnd",     // taskbar on other monitors
    "Windows.UI.Core.CoreWindow", // Start menu, search, notification center (cloaked when hidden)
];

/// Store/UWP apps (Settings, Calculator…) live in a frame owned by ApplicationFrameHost.exe;
/// the app's own process owns a child window of it.
const UWP_FRAME_CLASS: &str = "ApplicationFrameWindow";

/// Standard Win32 menu class: context menus and dropdown menus. WinUI apps (Windows 11 Notepad)
/// use an owned "PopupHost" window instead, which the WS_POPUP rule below classifies as Popup.
const MENU_CLASS: &str = "#32768";

pub struct Win32Source {
    /// Top-left of the virtual screen; window rects are reported relative to it.
    origin: (i32, i32),
    canvas: Size,
}

impl Win32Source {
    pub fn new() -> Self {
        // Without this, Windows lies to us about coordinates on scaled (HiDPI) displays.
        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
        let (x, y, w, h) = unsafe {
            (
                GetSystemMetrics(SM_XVIRTUALSCREEN),
                GetSystemMetrics(SM_YVIRTUALSCREEN),
                GetSystemMetrics(SM_CXVIRTUALSCREEN),
                GetSystemMetrics(SM_CYVIRTUALSCREEN),
            )
        };
        Self {
            origin: (x, y),
            canvas: Size {
                width: w.max(0) as u32,
                height: h.max(0) as u32,
            },
        }
    }

    pub fn canvas(&self) -> Size {
        self.canvas
    }

    fn describe(&self, hwnd: HWND) -> Option<Window> {
        unsafe {
            // shortcut: minimized windows are dropped (protocol v1 has no minimized state; they
            // sit at -32000,-32000). Upgrade with a protocol change when the Mac mirrors minimize (M7).
            if !IsWindowVisible(hwnd).as_bool() || is_cloaked(hwnd) || IsIconic(hwnd).as_bool() {
                return None;
            }
            let class = class_name(hwnd);
            if IGNORED_CLASSES.contains(&class.as_str()) {
                return None;
            }
            let r = visible_bounds(hwnd)?;
            let (width, height) = (r.right - r.left, r.bottom - r.top);
            if width <= 0 || height <= 0 {
                return None;
            }

            let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
            let exstyle = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
            let owner = GetWindow(hwnd, GW_OWNER)
                .ok()
                .filter(|o| !o.is_invalid())
                .map(hwnd_to_id);
            let title = window_text(hwnd);

            let kind = if class == MENU_CLASS {
                WindowKind::Popup
            } else if exstyle & WS_EX_TOOLWINDOW.0 != 0 {
                WindowKind::Tool
            } else if style & WS_POPUP.0 != 0 && style & WS_CAPTION.0 != WS_CAPTION.0 {
                WindowKind::Popup
            } else if owner.is_some() {
                WindowKind::Dialog
            } else {
                WindowKind::Normal
            };
            // Untitled, unowned tool windows are almost always invisible helpers.
            if kind == WindowKind::Tool && owner.is_none() && title.is_empty() {
                return None;
            }

            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if class == UWP_FRAME_CLASS {
                pid = uwp_app_pid(hwnd, pid);
            }

            Some(Window {
                id: hwnd_to_id(hwnd),
                pid,
                process: process_name(pid).unwrap_or_default(),
                title,
                rect: Rect {
                    x: r.left - self.origin.0,
                    y: r.top - self.origin.1,
                    width: width as u32,
                    height: height as u32,
                },
                kind,
                owner,
            })
        }
    }

    fn valid(id: u64) -> Result<HWND, String> {
        let hwnd = id_to_hwnd(id);
        if unsafe { IsWindow(Some(hwnd)).as_bool() } {
            Ok(hwnd)
        } else {
            Err(format!("no window {id}"))
        }
    }
}

impl WindowSource for Win32Source {
    fn snapshot(&mut self) -> Snapshot {
        let mut handles: Vec<HWND> = Vec::with_capacity(256);
        unsafe {
            // EnumWindows walks top-level windows in z-order, topmost first.
            let _ = EnumWindows(
                Some(collect),
                LPARAM(&mut handles as *mut Vec<HWND> as isize),
            );
        }
        let windows: Vec<Window> = handles
            .into_iter()
            .filter_map(|h| self.describe(h))
            .collect();
        let fg = unsafe { GetForegroundWindow() };
        let focus = (!fg.is_invalid()).then(|| hwnd_to_id(fg));
        Snapshot { windows, focus }
    }

    fn focus(&mut self, id: u64) -> Result<(), String> {
        let hwnd = Self::valid(id)?;
        unsafe {
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            }
            // Windows only lets the foreground thread change the foreground window. Attaching
            // our input queue to the current foreground thread is the standard way around that.
            // This is the first thing to revisit if focus misbehaves (milestone M5).
            let fg_thread = GetWindowThreadProcessId(GetForegroundWindow(), None);
            let me = GetCurrentThreadId();
            let attached = fg_thread != 0
                && fg_thread != me
                && AttachThreadInput(me, fg_thread, true).as_bool();
            // The foreground lock also yields to the process that sent the last input event, and a
            // scheduled-task agent never has one: an empty mouse move makes it ours.
            let nudge = INPUT {
                r#type: INPUT_MOUSE,
                ..Default::default()
            };
            SendInput(&[nudge], std::mem::size_of::<INPUT>() as i32);
            let _ = BringWindowToTop(hwnd);
            let ok = SetForegroundWindow(hwnd).as_bool();
            if attached {
                let _ = AttachThreadInput(me, fg_thread, false);
            }
            // It can return TRUE and only flash the taskbar button, so check what actually won.
            let now = GetForegroundWindow();
            if ok && now == hwnd {
                Ok(())
            } else {
                Err(format!(
                    "focus {id} refused (SetForegroundWindow={ok}, foreground is {})",
                    hwnd_to_id(now)
                ))
            }
        }
    }

    fn close(&mut self, id: u64) -> Result<(), String> {
        let hwnd = Self::valid(id)?;
        unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) }
            .map_err(|e| format!("WM_CLOSE to {id} failed: {e}"))
    }

    fn move_window(&mut self, id: u64, rect: Rect) -> Result<(), String> {
        let hwnd = Self::valid(id)?;
        unsafe {
            // Our rects are the visible frame; SetWindowPos wants the full window rect, which
            // includes the invisible resize border. Shift that by how far the visible frame moves.
            let vis = visible_bounds(hwnd).ok_or(format!("no bounds for {id}"))?;
            let mut full = RECT::default();
            GetWindowRect(hwnd, &mut full).map_err(|e| format!("GetWindowRect {id}: {e}"))?;
            let dx = rect.x + self.origin.0 - vis.left;
            let dy = rect.y + self.origin.1 - vis.top;
            SetWindowPos(
                hwnd,
                None,
                full.left + dx,
                full.top + dy,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            )
            .map_err(|e| format!("SetWindowPos {id}: {e}"))
        }
    }
}

unsafe extern "system" fn collect(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let handles = &mut *(lparam.0 as *mut Vec<HWND>);
    handles.push(hwnd);
    BOOL(1) // keep enumerating
}

/// Pid of the first child window not owned by the frame host; the frame's pid if none
/// (e.g. while the app is still starting or suspended).
unsafe fn uwp_app_pid(frame: HWND, frame_pid: u32) -> u32 {
    let mut found = (frame_pid, frame_pid); // (frame pid, answer)
    let _ = EnumChildWindows(
        Some(frame),
        Some(child_pid),
        LPARAM(&mut found as *mut (u32, u32) as isize),
    );
    found.1
}

unsafe extern "system" fn child_pid(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let found = &mut *(lparam.0 as *mut (u32, u32));
    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    if pid != 0 && pid != found.0 {
        found.1 = pid;
        return BOOL(0); // stop
    }
    BOOL(1)
}

fn hwnd_to_id(h: HWND) -> u64 {
    h.0 as usize as u64
}

fn id_to_hwnd(id: u64) -> HWND {
    HWND(id as usize as *mut c_void)
}

unsafe fn is_cloaked(hwnd: HWND) -> bool {
    let mut cloaked: u32 = 0;
    DwmGetWindowAttribute(
        hwnd,
        DWMWA_CLOAKED,
        &mut cloaked as *mut u32 as *mut c_void,
        std::mem::size_of::<u32>() as u32,
    )
    .is_ok()
        && cloaked != 0
}

/// Bounds without the invisible resize border / drop shadow; falls back to GetWindowRect.
unsafe fn visible_bounds(hwnd: HWND) -> Option<RECT> {
    let mut r = RECT::default();
    let dwm = DwmGetWindowAttribute(
        hwnd,
        DWMWA_EXTENDED_FRAME_BOUNDS,
        &mut r as *mut RECT as *mut c_void,
        std::mem::size_of::<RECT>() as u32,
    );
    if dwm.is_ok() {
        return Some(r);
    }
    GetWindowRect(hwnd, &mut r).ok().map(|_| r)
}

unsafe fn window_text(hwnd: HWND) -> String {
    let mut buf = [0u16; 512];
    let n = GetWindowTextW(hwnd, &mut buf);
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

unsafe fn class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    let n = GetClassNameW(hwnd, &mut buf);
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

fn process_name(pid: u32) -> Option<String> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let res = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        );
        let _ = CloseHandle(handle);
        res.ok()?;
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        Some(path.rsplit('\\').next().unwrap_or(&path).to_owned())
    }
}
