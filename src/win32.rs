// Native Win32 Windowing, Single-Instance Mutex/Wake Event, DwmFlush Taskbar Dock,
// and Low-Level Outside-Click Mouse Hook.

use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT,
    POINT, RECT, WPARAM,
};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, GetCurrentThreadId, OpenEventW, SetEvent, EVENT_MODIFY_STATE,
};
use windows::Win32::UI::HiDpi::{
    GetDpiForWindow, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, FindWindowExW, FindWindowW, GetAncestor, GetCursorPos,
    GetMessageW, GetWindowRect, GetWindowThreadProcessId, IsWindowVisible, LoadCursorW, MSG,
    PostThreadMessageW, RegisterClassW, SetWindowPos, SetWindowsHookExW, ShowWindow,
    UnhookWindowsHookEx, WindowFromPoint, WNDCLASSW, GA_ROOT, HWND_NOTOPMOST, HWND_TOPMOST,
    IDC_ARROW, MSLLHOOKSTRUCT, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_SHOWWINDOW, SW_HIDE, SW_SHOWNORMAL, WH_MOUSE_LL, WM_LBUTTONDOWN, WM_MBUTTONDOWN, WM_QUIT,
    WM_RBUTTONDOWN, WNDPROC, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_POPUP,
};

pub fn init_dpi_awareness() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

pub fn window_dpi_scale(hwnd: HWND) -> f32 {
    unsafe {
        let dpi = if !hwnd.is_invalid() {
            GetDpiForWindow(hwnd)
        } else {
            96
        };
        if dpi == 0 {
            1.0
        } else {
            dpi as f32 / 96.0
        }
    }
}

pub fn wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

// ---- Single-Instance Mutex & Wake Event (compatible with PowerShell widget.ps1) ----

/// How long a second launch waits for a closing instance to let go of the lock.
const INSTANCE_WAIT_MS: u32 = 5000;

pub struct SingleInstanceGuard {
    mutex_handle: HANDLE,
    pub wake_event: HANDLE,
}

impl SingleInstanceGuard {
    pub fn acquire(smoke: bool) -> Option<Self> {
        let pid = std::process::id();
        let mutex_name = if smoke {
            format!("Local\\ai-usage-taskbar-winwidget-smoke-{}", pid)
        } else {
            "Local\\ai-usage-taskbar-winwidget".to_string()
        };
        let wake_name = if smoke {
            format!("Local\\ai-usage-taskbar-winwidget-smoke-{}-wake", pid)
        } else {
            "Local\\ai-usage-taskbar-winwidget-wake".to_string()
        };

        let m_wide = wide_null(&mutex_name);
        let w_wide = wide_null(&wake_name);

        unsafe {
            let Ok(m) = CreateMutexW(None, true, PCWSTR(m_wide.as_ptr())) else {
                return None;
            };
            if GetLastError() == ERROR_ALREADY_EXISTS {
                // Ask the running instance to show itself. If it is in fact closing (an update
                // restart, or the other edition just stopped), its lock frees within moments:
                // wait for it instead of quitting.
                if let Ok(ev) = OpenEventW(EVENT_MODIFY_STATE, false, PCWSTR(w_wide.as_ptr())) {
                    let _ = SetEvent(ev);
                    let _ = CloseHandle(ev);
                }
                let r = windows::Win32::System::Threading::WaitForSingleObject(m, INSTANCE_WAIT_MS);
                if r != windows::Win32::Foundation::WAIT_OBJECT_0 && r != windows::Win32::Foundation::WAIT_ABANDONED {
                    let _ = CloseHandle(m);
                    return None;
                }
                // The wake we just sent must not pop our own card open
                if let Ok(ev) = OpenEventW(EVENT_MODIFY_STATE, false, PCWSTR(w_wide.as_ptr())) {
                    let _ = windows::Win32::System::Threading::ResetEvent(ev);
                    let _ = CloseHandle(ev);
                }
            }
            let wake_ev = CreateEventW(None, false, false, PCWSTR(w_wide.as_ptr())).unwrap_or_default();
            Some(Self {
                mutex_handle: m,
                wake_event: wake_ev,
            })
        }
    }

    pub fn check_signaled(&self) -> bool {
        if self.wake_event.is_invalid() {
            return false;
        }
        unsafe {
            windows::Win32::System::Threading::WaitForSingleObject(self.wake_event, 0)
                == windows::Win32::Foundation::WAIT_OBJECT_0
        }
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        unsafe {
            if !self.wake_event.is_invalid() {
                let _ = CloseHandle(self.wake_event);
            }
            if !self.mutex_handle.is_invalid() {
                let _ = CloseHandle(self.mutex_handle);
            }
        }
    }
}

// ---- Low-level Outside-Click Hook on dedicated background thread ----

static HOOK_COUNT: AtomicU32 = AtomicU32::new(0);
static HOOK_X: AtomicI32 = AtomicI32::new(0);
static HOOK_Y: AtomicI32 = AtomicI32::new(0);
static HOOK_THREAD_ID: AtomicU32 = AtomicU32::new(0);

unsafe extern "system" fn ll_mouse_proc(n_code: i32, w_param: WPARAM, l_param: LPARAM) -> LRESULT {
    if n_code >= 0 {
        let msg = w_param.0 as u32;
        if msg == WM_LBUTTONDOWN || msg == WM_RBUTTONDOWN || msg == WM_MBUTTONDOWN {
            let info = &*(l_param.0 as *const MSLLHOOKSTRUCT);
            HOOK_X.store(info.pt.x, Ordering::Relaxed);
            HOOK_Y.store(info.pt.y, Ordering::Relaxed);
            HOOK_COUNT.fetch_add(1, Ordering::Release);
        }
    }
    CallNextHookEx(None, n_code, w_param, l_param)
}

pub struct OutsideClickHook {
    last_seen: u32,
    join: Option<JoinHandle<()>>,
}

impl OutsideClickHook {
    pub fn start() -> Self {
        let join = thread::spawn(|| unsafe {
            HOOK_THREAD_ID.store(GetCurrentThreadId(), Ordering::Release);
            let hmod = GetModuleHandleW(None).unwrap_or_default();
            let hook = SetWindowsHookExW(WH_MOUSE_LL, Some(ll_mouse_proc), hmod, 0).ok();
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {}
            if let Some(h) = hook {
                let _ = UnhookWindowsHookEx(h);
            }
        });
        Self {
            last_seen: HOOK_COUNT.load(Ordering::Acquire),
            join: Some(join),
        }
    }

    pub fn poll_outside_click(&mut self, our_pid: u32) -> bool {
        let cur = HOOK_COUNT.load(Ordering::Acquire);
        if cur == self.last_seen {
            return false;
        }
        self.last_seen = cur;
        let pt = POINT {
            x: HOOK_X.load(Ordering::Relaxed),
            y: HOOK_Y.load(Ordering::Relaxed),
        };
        unsafe {
            let h = WindowFromPoint(pt);
            if h.is_invalid() {
                return true;
            }
            let root = GetAncestor(h, GA_ROOT);
            let target = if !root.is_invalid() { root } else { h };
            let mut pid = 0u32;
            GetWindowThreadProcessId(target, Some(&mut pid));
            pid != our_pid
        }
    }
}

impl Drop for OutsideClickHook {
    fn drop(&mut self) {
        let tid = HOOK_THREAD_ID.load(Ordering::Acquire);
        if tid != 0 {
            unsafe {
                let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

// ---- DwmFlush-synced Taskbar Pill Dock Thread ----

pub struct PillDockController {
    pub enabled: Arc<AtomicBool>,
    pub float_mode: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl PillDockController {
    pub fn start(pill_hwnd: HWND, enabled: bool, float_mode: bool) -> Self {
        let en = Arc::new(AtomicBool::new(enabled));
        let fl = Arc::new(AtomicBool::new(float_mode));
        let st = Arc::new(AtomicBool::new(false));

        let en_c = Arc::clone(&en);
        let fl_c = Arc::clone(&fl);
        let st_c = Arc::clone(&st);
        let raw_hwnd = pill_hwnd.0 as isize;

        let join = thread::spawn(move || {
            let hwnd = HWND(raw_hwnd as *mut _);
            while !st_c.load(Ordering::Relaxed) {
                unsafe {
                    if DwmFlush().is_err() {
                        thread::sleep(Duration::from_millis(8));
                    }
                    if !en_c.load(Ordering::Relaxed) || !IsWindowVisible(hwnd).as_bool() {
                        continue;
                    }
                    if let Some((tx, ty)) = compute_taskbar_pill_target(hwnd, fl_c.load(Ordering::Relaxed)) {
                        let mut p = RECT::default();
                        if GetWindowRect(hwnd, &mut p).is_ok() && (p.left != tx || p.top != ty) {
                            let _ = SetWindowPos(
                                hwnd,
                                HWND_TOPMOST,
                                tx,
                                ty,
                                0,
                                0,
                                SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
                            );
                        }
                    }
                }
            }
        });

        Self {
            enabled: en,
            float_mode: fl,
            stop: st,
            join: Some(join),
        }
    }
}

impl Drop for PillDockController {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

pub fn compute_taskbar_pill_target(pill_hwnd: HWND, float_mode: bool) -> Option<(i32, i32)> {
    unsafe {
        let tray = FindWindowW(w!("Shell_TrayWnd"), None).ok()?;
        if tray.is_invalid() {
            return None;
        }
        let mut r = RECT::default();
        let mut p = RECT::default();
        GetWindowRect(tray, &mut r).ok()?;
        GetWindowRect(pill_hwnd, &mut p).ok()?;

        let tw = r.right - r.left;
        let th = r.bottom - r.top;
        if th < 28 || tw < 200 || tw <= th {
            return None;
        }
        let s = window_dpi_scale(pill_hwnd).max(0.5);
        let pw = (p.right - p.left).max(40);
        let ph = (p.bottom - p.top).max(20);

        let mut anchor = r.right - (130.0 * s) as i32;
        if let Ok(notify) = FindWindowExW(tray, None, w!("TrayNotifyWnd"), None) {
            if !notify.is_invalid() {
                let mut n = RECT::default();
                if GetWindowRect(notify, &mut n).is_ok() && n.left > r.left {
                    anchor = n.left - (6.0 * s) as i32;
                }
            }
        }
        let x = (r.left + (8.0 * s) as i32).max(anchor - pw);

        let mut top = r.top;
        if float_mode {
            let mon = MonitorFromWindow(tray, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(mon, &mut mi).as_bool() {
                let m = mi.rcMonitor;
                let at_bottom = (r.top + r.bottom) / 2 > (m.top + m.bottom) / 2;
                let hidden = if at_bottom {
                    r.bottom > m.bottom + 2
                } else {
                    r.top < m.top - 2
                };
                if hidden {
                    top = if at_bottom { m.bottom - th } else { m.top };
                }
            }
        }
        let y = top + (th - ph) / 2;
        Some((x, y))
    }
}

pub fn compute_flyout_position(
    pill_hwnd: HWND,
    card_px_w: i32,
    card_px_h: i32,
    saved_pos: Option<(f64, f64)>,
) -> (i32, i32) {
    unsafe {
        if let Some((sx, sy)) = saved_pos {
            return (sx.round() as i32, sy.round() as i32);
        }
        let mut pr = RECT::default();
        let has_pill = !pill_hwnd.is_invalid()
            && IsWindowVisible(pill_hwnd).as_bool()
            && GetWindowRect(pill_hwnd, &mut pr).is_ok()
            && (pr.right > pr.left);

        let ref_pt = if has_pill {
            POINT {
                x: (pr.left + pr.right) / 2,
                y: pr.top,
            }
        } else {
            let mut cursor = POINT::default();
            let _ = GetCursorPos(&mut cursor);
            cursor
        };

        let mon = MonitorFromPoint(ref_pt, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let work = if GetMonitorInfoW(mon, &mut mi).as_bool() {
            mi.rcWork
        } else {
            RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1032,
            }
        };

        let x = if has_pill {
            let cx = (pr.left + pr.right) / 2 - card_px_w / 2;
            cx.clamp(work.left + 8, (work.right - card_px_w - 8).max(work.left + 8))
        } else {
            (work.right - card_px_w - 14).max(work.left + 8)
        };
        let y = (work.bottom - card_px_h - 10).max(work.top + 8);
        (x, y)
    }
}

// ---- Layered Window Factory ----

pub fn register_window_class(class_name: &str, wnd_proc: WNDPROC) -> Result<(), String> {
    unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None)
            .map_err(|e| format!("GetModuleHandleW: {}", e))?
            .into();
        let cname = wide_null(class_name);
        let wc = WNDCLASSW {
            lpfnWndProc: wnd_proc,
            hInstance: hinst,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: PCWSTR(cname.as_ptr()),
            ..Default::default()
        };
        let atom = RegisterClassW(&wc);
        if atom == 0 {
            return Err("RegisterClassW returned 0".to_string());
        }
        Ok(())
    }
}

pub fn create_layered_window(
    class_name: &str,
    title: &str,
    no_activate: bool,
    topmost: bool,
) -> Result<HWND, String> {
    unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None)
            .map_err(|e| format!("GetModuleHandleW: {}", e))?
            .into();
        let cname = wide_null(class_name);
        let tname = wide_null(title);
        let mut ex = WS_EX_LAYERED | WS_EX_TOOLWINDOW;
        if no_activate {
            ex |= WS_EX_NOACTIVATE;
        }
        if topmost {
            ex |= WS_EX_TOPMOST;
        }
        CreateWindowExW(
            ex,
            PCWSTR(cname.as_ptr()),
            PCWSTR(tname.as_ptr()),
            WS_POPUP,
            100,
            100,
            10,
            10,
            None,
            None,
            hinst,
            None,
        )
        .map_err(|e| format!("CreateWindowExW({}): {}", title, e))
    }
}

pub fn set_window_visible(hwnd: HWND, visible: bool, topmost: bool, no_activate: bool) {
    unsafe {
        if visible {
            let z = if topmost { HWND_TOPMOST } else { HWND_NOTOPMOST };
            let mut flags = SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW;
            if no_activate {
                flags |= SWP_NOACTIVATE;
            }
            let _ = SetWindowPos(hwnd, z, 0, 0, 0, 0, flags);
            if !no_activate {
                let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
            }
        } else {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    }
}

pub fn open_url_or_path(target: &str) {
    if target.trim().is_empty() {
        return;
    }
    let op = wide_null("open");
    let tgt = wide_null(target);
    unsafe {
        let _ = ShellExecuteW(
            None,
            PCWSTR(op.as_ptr()),
            PCWSTR(tgt.as_ptr()),
            None,
            None,
            SW_SHOWNORMAL,
        );
    }
}
