//! Win32 implementation of `WindowSource`.
//!
//! State is read with `EnumWindows` snapshots; [`spawn_hooks`] wakes the poll loop through
//! `SetWinEventHook` so changes arrive in milliseconds, not at the next poll (ADR-0005).
//! Keep the filtering rules here in one place: they are heuristics and will be refined with
//! real apps (see docs/MILESTONES.md, M6).

use mosaic_hostcore::hlog;
use mosaic_hostcore::source::{Snapshot, WindowSource};
use mosaic_proto::{Rect, Size, Window, WindowKind};
use std::collections::HashSet;
use std::ffi::c_void;
use std::sync::mpsc::Sender;
use std::sync::OnceLock;
use std::time::Instant;

use windows::core::{BOOL, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
};
use windows::Win32::System::Threading::{
    AttachThreadInput, GetCurrentThreadId, OpenProcess, QueryFullProcessImageNameW,
    PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Accessibility::{SetWinEventHook, HWINEVENTHOOK};
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{SendInput, INPUT, INPUT_MOUSE};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, DispatchMessageW, EnumChildWindows, EnumWindows, GetAncestor, GetClassNameW,
    GetForegroundWindow, GetMessageW, GetSystemMetrics, GetWindow, GetWindowLongPtrW,
    GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible,
    IsZoomed, PostMessageW, SetForegroundWindow, SetWindowPos, ShowWindow, ShowWindowAsync,
    CHILDID_SELF, EVENT_OBJECT_CLOAKED, EVENT_OBJECT_CREATE, EVENT_OBJECT_HIDE,
    EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_UNCLOAKED,
    EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MINIMIZESTART, GA_ROOT,
    GWL_EXSTYLE, GWL_STYLE, GW_OWNER, MSG, OBJID_WINDOW, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
    SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOSIZE,
    SWP_NOZORDER, SW_RESTORE, SW_SHOWNOACTIVATE, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS,
    WM_CLOSE, WS_CAPTION, WS_EX_TOOLWINDOW, WS_POPUP,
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
    /// Ids in the last snapshot, to log why a window that still exists left the list.
    reported: HashSet<u64>,
}

impl Win32Source {
    pub fn new() -> Self {
        // Without this, Windows lies to us about coordinates on scaled (HiDPI) displays.
        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
        let mut source = Self {
            origin: (0, 0),
            canvas: Size {
                width: 0,
                height: 0,
            },
            reported: HashSet::new(),
        };
        source.read_virtual_screen();
        source
    }

    /// The canvas is the whole virtual screen. During an Apollo session that is the virtual
    /// display alone (Vibepollo turns the physical monitors off and moves every window onto it),
    /// so it is re-read on every snapshot.
    fn read_virtual_screen(&mut self) {
        let (x, y, w, h) = unsafe {
            (
                GetSystemMetrics(SM_XVIRTUALSCREEN),
                GetSystemMetrics(SM_YVIRTUALSCREEN),
                GetSystemMetrics(SM_CXVIRTUALSCREEN),
                GetSystemMetrics(SM_CYVIRTUALSCREEN),
            )
        };
        self.origin = (x, y);
        self.canvas = Size {
            width: w.max(0) as u32,
            height: h.max(0) as u32,
        };
    }

    fn describe(&self, hwnd: HWND) -> Option<Window> {
        unsafe {
            // shortcut: minimized windows are dropped (the protocol has no minimized state; they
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
        self.read_virtual_screen();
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
        let now: HashSet<u64> = windows.iter().map(|w| w.id).collect();
        for &id in self.reported.difference(&now) {
            log_why_dropped(id);
        }
        self.reported = now;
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
            // Moving a maximized window leaves it maximized in the wrong place. Refusing makes the
            // arranger give up on it after a few tries, like any app that won't move.
            if IsZoomed(hwnd).as_bool() {
                return Err(format!("window {id} is maximized"));
            }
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
                // Async: a hung app must not block the poll loop, which holds the source lock.
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
            )
            .map_err(|e| format!("SetWindowPos {id}: {e}"))
        }
    }

    fn canvas(&self) -> Option<Size> {
        Some(self.canvas)
    }

    fn restore(&mut self, id: u64) -> Result<bool, String> {
        let Ok(hwnd) = Self::valid(id) else {
            return Ok(false); // closed for real
        };
        unsafe {
            if !IsIconic(hwnd).as_bool() {
                return Ok(false);
            }
            // Back to its last size and place (Windows moves it onto a remaining display), no focus
            // change. Async: ShowWindow waits for the app, which is busy with the display change
            // (Firefox took 1.4 s) or may hang, and this runs on the poll thread holding the lock.
            let _ = ShowWindowAsync(hwnd, SW_SHOWNOACTIVATE);
        }
        Ok(true)
    }
}

/// A window left the list: say why if it still exists (a display switch can minimize or cloak live windows).
fn log_why_dropped(id: u64) {
    let hwnd = id_to_hwnd(id);
    unsafe {
        if !IsWindow(Some(hwnd)).as_bool() {
            return; // really gone
        }
        let mut cloaked: u32 = 0;
        let _ = DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut u32 as *mut c_void,
            std::mem::size_of::<u32>() as u32,
        );
        let r = visible_bounds(hwnd).unwrap_or_default();
        hlog!(
            "window {id} left the list but exists: iconic={} visible={} cloaked={cloaked:#x} rect={},{} {}x{}",
            IsIconic(hwnd).as_bool(),
            IsWindowVisible(hwnd).as_bool(),
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top
        );
    }
}

/// Event ranges that can change what a snapshot returns.
const HOOKED: &[(u32, u32)] = &[
    (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
    (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
    (EVENT_OBJECT_CREATE, EVENT_OBJECT_HIDE), // create, destroy, show, hide
    (EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_NAMECHANGE),
    (EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED),
];

/// WinEvent callbacks carry no user data, so the channel is global. Set once by `spawn_hooks`.
static CHANGES: OnceLock<Sender<Instant>> = OnceLock::new();

/// Start the thread that turns WinEvents into "changed now" signals on `tx`. If it fails or
/// dies, `tx` is dropped or goes quiet and the server falls back to its poll interval.
pub fn spawn_hooks(tx: Sender<Instant>) -> std::io::Result<()> {
    CHANGES
        .set(tx)
        .map_err(|_| std::io::Error::other("hooks already started"))?;
    std::thread::Builder::new()
        .name("winevent".into())
        .spawn(|| unsafe {
            for &(min, max) in HOOKED {
                let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
                if SetWinEventHook(min, max, None, Some(on_win_event), 0, 0, flags).is_invalid() {
                    hlog!("SetWinEventHook {min:#x}..{max:#x} failed; that range is polled only");
                }
            }
            // Out-of-context hooks are delivered through this thread's message queue.
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                DispatchMessageW(&msg);
            }
            hlog!("WinEvent thread stopped; falling back to polling");
        })?;
    Ok(())
}

unsafe extern "system" fn on_win_event(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _thread: u32,
    _time: u32,
) {
    let window_itself = id_object == OBJID_WINDOW.0 && id_child == CHILDID_SELF as i32;
    let relevant = match event {
        EVENT_SYSTEM_FOREGROUND => true,
        // Fired at frame rate by child controls during drags and layout; only top-level matters.
        EVENT_OBJECT_LOCATIONCHANGE | EVENT_OBJECT_NAMECHANGE => {
            window_itself && GetAncestor(hwnd, GA_ROOT) == hwnd
        }
        _ => window_itself,
    };
    if relevant {
        if let Some(tx) = CHANGES.get() {
            let _ = tx.send(Instant::now());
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

/// Ends every other running copy of this exe and waits for each to exit, so the port is free
/// when this returns. Returns how many were stopped. Used by `--stop` in Vibepollo's prep-cmd
/// (ADR-0007), which can't run `taskkill`: a console command shows a window.
pub fn stop_others() -> Result<usize, String> {
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::Threading::{
        GetCurrentProcessId, TerminateProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE,
        PROCESS_TERMINATE,
    };
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let me = exe
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("no exe name")?
        .to_lowercase();
    let own = unsafe { GetCurrentProcessId() };
    let snap =
        unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }.map_err(|e| e.to_string())?;
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut pids = Vec::new();
    let mut more = unsafe { Process32FirstW(snap, &mut entry) }.is_ok();
    while more {
        let len = entry
            .szExeFile
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(entry.szExeFile.len());
        if entry.th32ProcessID != own
            && String::from_utf16_lossy(&entry.szExeFile[..len]).to_lowercase() == me
        {
            pids.push(entry.th32ProcessID);
        }
        more = unsafe { Process32NextW(snap, &mut entry) }.is_ok();
    }
    let _ = unsafe { CloseHandle(snap) };
    for &pid in &pids {
        let h = unsafe { OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, false, pid) }
            .map_err(|e| format!("open {pid}: {e}"))?;
        let res =
            unsafe { TerminateProcess(h, 0) }.map(|_| unsafe { WaitForSingleObject(h, 5000) });
        let _ = unsafe { CloseHandle(h) };
        res.map_err(|e| format!("stop {pid}: {e}"))?;
    }
    Ok(pids.len())
}
