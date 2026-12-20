//! Window arrangement: snapping to halves and corners, centring, maximising,
//! moving to the next monitor, and toggling always-on-top.
//!
//! Geometry and target checks are pure functions; the Win32 layer stays thin
//! and runs on demand with no background polling. The process manifest selects
//! PerMonitorV2 DPI awareness, and Win32 calls enforce the same thread context
//! so multi-monitor moves stay in physical pixels.

use std::collections::HashSet;
use std::sync::atomic::{AtomicIsize, Ordering};

use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, MDT_EFFECTIVE_DPI,
    SetThreadDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GW_OWNER, GWL_EXSTYLE, GWL_STYLE, GetClassNameW, GetForegroundWindow, GetWindow, GetWindowLongW,
    GetWindowRect, GetWindowThreadProcessId, HWND_NOTOPMOST, HWND_TOPMOST, IsIconic, IsWindow, IsWindowVisible,
    IsZoomed, SW_MAXIMIZE, SW_RESTORE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetForegroundWindow,
    SetWindowPos, ShowWindow, WS_CAPTION, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
};
use windows::core::BOOL;

use crate::layout::RectI;

/// Window classes that belong to the desktop shell and must never be moved.
const EXCLUDED_CLASSES: [&str; 9] = [
    "Progman",
    "WorkerW",
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "Windows.UI.Core.CoreWindow",
    "XamlExplorerHostIslandWindow",
    "MultitaskingViewFrame",
    "ForegroundStaging",
    "TaskListThumbnailWnd",
];

/// Foreground window captured before the island opened, for Search commands.
static SAVED_TARGET: AtomicIsize = AtomicIsize::new(0);

/// Records the target window handle captured before the island opens.
pub fn set_target(hwnd: isize) {
    SAVED_TARGET.store(hwnd, Ordering::Relaxed);
}

/// Returns the target window handle captured before the island opened.
pub fn target() -> isize {
    SAVED_TARGET.load(Ordering::Relaxed)
}

/// An arrangement action applied to a top-level window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    LeftHalf,
    RightHalf,
    TopHalf,
    BottomHalf,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    /// Toggle between maximised and restored.
    Maximize,
    /// 2/3 width by 3/4 height, centred in the monitor's work area.
    Center,
    NextMonitor,
    ToggleTopmost,
}

impl Action {
    pub const ALL: [Action; 12] = [
        Action::LeftHalf,
        Action::RightHalf,
        Action::TopHalf,
        Action::BottomHalf,
        Action::TopLeft,
        Action::TopRight,
        Action::BottomLeft,
        Action::BottomRight,
        Action::Maximize,
        Action::Center,
        Action::NextMonitor,
        Action::ToggleTopmost,
    ];

    /// Stable identifier stored in `profiles.json` and used in tests.
    pub fn id(self) -> &'static str {
        match self {
            Action::LeftHalf => "left-half",
            Action::RightHalf => "right-half",
            Action::TopHalf => "top-half",
            Action::BottomHalf => "bottom-half",
            Action::TopLeft => "top-left",
            Action::TopRight => "top-right",
            Action::BottomLeft => "bottom-left",
            Action::BottomRight => "bottom-right",
            Action::Maximize => "maximize",
            Action::Center => "center",
            Action::NextMonitor => "next-monitor",
            Action::ToggleTopmost => "toggle-topmost",
        }
    }

    pub fn from_id(id: &str) -> Option<Action> {
        Action::ALL.into_iter().find(|a| a.id() == id)
    }
}

/// Pure decision for `Action::Maximize`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MaximizeStep {
    Maximize,
    Restore,
}

/// Invisible resize borders around a window: difference between its window rect
/// and its visible DWM extended frame. All sides are non-negative.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Borders {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

/// Computes invisible borders from `window` (`GetWindowRect`) and `frame`
/// (`DWMWA_EXTENDED_FRAME_BOUNDS`). Nonsensical values fall back to zero.
pub fn borders(window: RectI, frame: RectI) -> Borders {
    let clamp = |v: i32| if (0..=64).contains(&v) { v } else { 0 };
    Borders {
        left: clamp(frame.left - window.left),
        top: clamp(frame.top - window.top),
        right: clamp(window.right - frame.right),
        bottom: clamp(window.bottom - frame.bottom),
    }
}

/// Expands a visible `target` rectangle by `b` so `SetWindowPos` aligns the
/// visible frame exactly to `target`.
pub fn expand(target: RectI, b: Borders) -> RectI {
    RectI {
        left: target.left - b.left,
        top: target.top - b.top,
        right: target.right + b.right,
        bottom: target.bottom + b.bottom,
    }
}

/// Target visible rectangle within `work` for snap and centre actions.
/// Returns `None` for actions that do not map to a single fixed rectangle.
pub fn target_rect(action: Action, work: RectI) -> Option<RectI> {
    let (l, t, r, b) = (work.left, work.top, work.right, work.bottom);
    // Compute the split line once so odd dimensions leave no 1 px gap.
    let mx = l + work.width() / 2;
    let my = t + work.height() / 2;
    Some(match action {
        Action::LeftHalf => RectI { left: l, top: t, right: mx, bottom: b },
        Action::RightHalf => RectI { left: mx, top: t, right: r, bottom: b },
        Action::TopHalf => RectI { left: l, top: t, right: r, bottom: my },
        Action::BottomHalf => RectI { left: l, top: my, right: r, bottom: b },
        Action::TopLeft => RectI { left: l, top: t, right: mx, bottom: my },
        Action::TopRight => RectI { left: mx, top: t, right: r, bottom: my },
        Action::BottomLeft => RectI { left: l, top: my, right: mx, bottom: b },
        Action::BottomRight => RectI { left: mx, top: my, right: r, bottom: b },
        Action::Center => {
            let w = work.width() * 2 / 3;
            let h = work.height() * 3 / 4;
            let x = l + (work.width() - w) / 2;
            let y = t + (work.height() - h) / 2;
            RectI { left: x, top: y, right: x + w, bottom: y + h }
        }
        Action::Maximize | Action::NextMonitor | Action::ToggleTopmost => return None,
    })
}

/// Whether `Action::Maximize` should maximise or restore the window.
pub fn maximize_step(is_zoomed: bool) -> MaximizeStep {
    if is_zoomed { MaximizeStep::Restore } else { MaximizeStep::Maximize }
}

/// Pure idempotent decision for `Action::Maximize` during profile launches:
/// maximises when not already maximised, and leaves an already-maximised window alone.
pub fn place_maximize_step(is_zoomed: bool) -> Option<MaximizeStep> {
    (!is_zoomed).then_some(MaximizeStep::Maximize)
}

/// Maps `r` proportionally from work area `from` into work area `to`, clamping
/// the result inside `to`.
pub fn map_between(r: RectI, from: RectI, to: RectI) -> RectI {
    let fw = i64::from(from.width().max(1));
    let fh = i64::from(from.height().max(1));
    let tw = i64::from(to.width());
    let th = i64::from(to.height());
    let scale = |v: i64, num: i64, den: i64| (v * num + den / 2).div_euclid(den);

    let w = scale(i64::from(r.width()), tw, fw).clamp(1, tw.max(1));
    let h = scale(i64::from(r.height()), th, fh).clamp(1, th.max(1));
    let mut x = i64::from(to.left) + scale(i64::from(r.left - from.left), tw, fw);
    let mut y = i64::from(to.top) + scale(i64::from(r.top - from.top), th, fh);
    x = x.clamp(i64::from(to.left), (i64::from(to.right) - w).max(i64::from(to.left)));
    y = y.clamp(i64::from(to.top), (i64::from(to.bottom) - h).max(i64::from(to.top)));
    RectI { left: x as i32, top: y as i32, right: (x + w) as i32, bottom: (y + h) as i32 }
}

/// Cyclic next monitor index when `monitors` are ordered by `(left, top)`.
pub fn next_monitor_index(monitors: &[RectI], current: usize) -> Option<usize> {
    if monitors.len() < 2 || current >= monitors.len() {
        return None;
    }
    let mut order: Vec<usize> = (0..monitors.len()).collect();
    order.sort_by_key(|&i| (monitors[i].left, monitors[i].top));
    let pos = order.iter().position(|&i| i == current)?;
    Some(order[(pos + 1) % order.len()])
}

/// Whether `class` is a desktop or taskbar window that must not be arranged.
pub fn is_excluded_class(class: &str) -> bool {
    EXCLUDED_CLASSES.contains(&class)
}

/// Pure window properties inspected to decide whether Turanium may arrange a window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TargetFacts<'a> {
    pub is_window: bool,
    pub visible: bool,
    pub cloaked: bool,
    pub has_owner: bool,
    pub tool_window: bool,
    pub own_process: bool,
    pub has_caption: bool,
    pub rect: RectI,
    pub monitor: Option<RectI>,
    pub class: &'a str,
}

/// Pure eligibility rule for an arrangement target window.
pub fn valid_target_facts(f: &TargetFacts<'_>) -> bool {
    if !f.is_window
        || !f.visible
        || f.cloaked
        || f.has_owner
        || f.tool_window
        || f.own_process
        || is_excluded_class(f.class)
    {
        return false;
    }
    if f.rect.width() <= 0 || f.rect.height() <= 0 {
        return false;
    }
    // Reject borderless fullscreen windows (games, video players) covering the whole monitor.
    if !f.has_caption
        && f.monitor.is_some_and(|m| {
            f.rect.left <= m.left && f.rect.top <= m.top && f.rect.right >= m.right && f.rect.bottom >= m.bottom
        })
    {
        return false;
    }
    true
}

// ---------------------------------------------------------------------------
// Win32
// ---------------------------------------------------------------------------

/// Enforces Per-Monitor V2 DPI awareness for the duration of a Win32 call so
/// coordinates stay in physical pixels across monitors with different scales.
struct PerMonitorDpi(DPI_AWARENESS_CONTEXT);

impl PerMonitorDpi {
    fn enter() -> Self {
        Self(unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) })
    }
}

impl Drop for PerMonitorDpi {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = SetThreadDpiAwarenessContext(self.0);
            }
        }
    }
}

fn rect_from_win(r: RECT) -> RectI {
    RectI { left: r.left, top: r.top, right: r.right, bottom: r.bottom }
}

fn class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    let n = unsafe { GetClassNameW(hwnd, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

/// Current foreground window handle (0 if none).
pub fn foreground_window() -> isize {
    unsafe { GetForegroundWindow().0 as isize }
}

/// True when `hwnd` belongs to this Turanium process.
pub fn is_own_window(hwnd: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(HWND(hwnd as *mut _), Some(&mut pid));
    }
    pid == std::process::id()
}

/// Brings `hwnd` back to the foreground.
pub fn focus_window(hwnd: isize) {
    if hwnd != 0 {
        unsafe {
            let _ = SetForegroundWindow(HWND(hwnd as *mut _));
        }
    }
}

fn check(hwnd: isize) -> Result<HWND, String> {
    if hwnd == 0 {
        return Err("no window".into());
    }
    let _dpi = PerMonitorDpi::enter();
    let h = HWND(hwnd as *mut _);
    let (is_window, visible, cloaked, has_owner, tool_window, own_process, has_caption, rect, monitor) = unsafe {
        let is_window = IsWindow(Some(h)).as_bool();
        if !is_window {
            return Err("window no longer exists".into());
        }
        let visible = IsWindowVisible(h).as_bool();
        let mut cloaked_val = 0u32;
        let cloaked_ok = DwmGetWindowAttribute(
            h,
            DWMWA_CLOAKED,
            (&mut cloaked_val as *mut u32).cast(),
            size_of::<u32>() as u32,
        );
        let cloaked = cloaked_ok.is_ok() && cloaked_val != 0;
        let has_owner = GetWindow(h, GW_OWNER).is_ok_and(|o| !o.0.is_null());
        let ex = GetWindowLongW(h, GWL_EXSTYLE) as u32;
        let tool_window = ex & WS_EX_TOOLWINDOW.0 != 0;
        let style = GetWindowLongW(h, GWL_STYLE) as u32;
        let has_caption = style & WS_CAPTION.0 != 0;
        let mut pid = 0u32;
        GetWindowThreadProcessId(h, Some(&mut pid));
        let own_process = pid == std::process::id();
        let mut r = RECT::default();
        let rect = if GetWindowRect(h, &mut r).is_ok() {
            rect_from_win(r)
        } else {
            RectI { left: 0, top: 0, right: 0, bottom: 0 }
        };
        let mon = MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST);
        let monitor = work_area(mon).map(|(full, _)| full);
        (is_window, visible, cloaked, has_owner, tool_window, own_process, has_caption, rect, monitor)
    };
    let class = class_name(h);
    let facts = TargetFacts {
        is_window,
        visible,
        cloaked,
        has_owner,
        tool_window,
        own_process,
        has_caption,
        rect,
        monitor,
        class: &class,
    };
    if valid_target_facts(&facts) {
        Ok(h)
    } else {
        Err(format!("ineligible window (class {class})"))
    }
}

/// Cheap check used before offering window commands in Search.
pub fn is_valid_target(hwnd: isize) -> bool {
    check(hwnd).is_ok()
}

/// Whether `hwnd` currently has `WS_EX_TOPMOST`.
pub fn is_topmost(hwnd: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    let ex = unsafe { GetWindowLongW(HWND(hwnd as *mut _), GWL_EXSTYLE) } as u32;
    ex & WS_EX_TOPMOST.0 != 0
}

fn work_area(mon: HMONITOR) -> Option<(RectI, RectI)> {
    let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    if unsafe { GetMonitorInfoW(mon, &mut mi) }.as_bool() {
        Some((rect_from_win(mi.rcMonitor), rect_from_win(mi.rcWork)))
    } else {
        None
    }
}

fn monitor_dpi(mon: HMONITOR) -> u32 {
    let (mut dx, mut dy) = (96u32, 96u32);
    let _ = unsafe { GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) };
    dx
}

fn window_rect(h: HWND) -> Result<RectI, String> {
    let mut r = RECT::default();
    unsafe { GetWindowRect(h, &mut r) }.map_err(|e| format!("GetWindowRect: {e}"))?;
    Ok(rect_from_win(r))
}

/// Visible frame via DWM, falling back to `GetWindowRect`.
fn frame_rect(h: HWND) -> Result<RectI, String> {
    let mut r = RECT::default();
    let ok = unsafe {
        DwmGetWindowAttribute(
            h,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut r as *mut RECT).cast(),
            size_of::<RECT>() as u32,
        )
    };
    match ok {
        Ok(()) => Ok(rect_from_win(r)),
        Err(_) => window_rect(h),
    }
}

fn restore_if_needed(h: HWND) {
    unsafe {
        if IsZoomed(h).as_bool() || IsIconic(h).as_bool() {
            let _ = ShowWindow(h, SW_RESTORE);
        }
    }
}

/// Moves and resizes `h` so its visible frame lands on `target`.
fn place_frame(h: HWND, target: RectI) -> Result<(), String> {
    let b = borders(window_rect(h)?, frame_rect(h)?);
    let r = expand(target, b);
    unsafe { SetWindowPos(h, None, r.left, r.top, r.width(), r.height(), SWP_NOZORDER | SWP_NOACTIVATE) }
        // Elevated windows reject cross-process SetWindowPos (UIPI).
        .map_err(|e| format!("SetWindowPos refused: {e}"))
}

fn monitors() -> Vec<HMONITOR> {
    unsafe extern "system" fn collect(m: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
        let list = unsafe { &mut *(data.0 as *mut Vec<HMONITOR>) };
        list.push(m);
        BOOL(1)
    }
    let mut list: Vec<HMONITOR> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(collect), LPARAM(&mut list as *mut _ as isize));
    }
    list
}

/// Number of connected monitors.
pub fn monitor_count() -> usize {
    monitors().len()
}

fn move_to_next_monitor(h: HWND) -> Result<(), String> {
    let current = unsafe { MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST) };
    let mons: Vec<(HMONITOR, RectI, RectI)> = monitors()
        .into_iter()
        .filter_map(|m| work_area(m).map(|(full, work)| (m, full, work)))
        .collect();
    let cur = mons.iter().position(|(m, _, _)| *m == current).ok_or("current monitor not found")?;
    let fulls: Vec<RectI> = mons.iter().map(|(_, full, _)| *full).collect();
    let next = next_monitor_index(&fulls, cur).ok_or("only one monitor")?;
    let (from_mon, to_mon) = (mons[cur].0, mons[next].0);
    let (from, to) = (mons[cur].2, mons[next].2);

    let was_max = unsafe { IsZoomed(h).as_bool() };
    restore_if_needed(h);
    let target = map_between(frame_rect(h)?, from, to);
    place_frame(h, target)?;
    // Re-apply once when crossing DPI scales so borders resized by WM_DPICHANGED align.
    if monitor_dpi(from_mon) != monitor_dpi(to_mon) {
        let _ = place_frame(h, target);
    }
    if was_max {
        unsafe {
            let _ = ShowWindow(h, SW_MAXIMIZE);
        }
    }
    Ok(())
}

fn run_action(hwnd: isize, action: Action, toggle_maximize: bool) -> Result<(), String> {
    let _dpi = PerMonitorDpi::enter();
    let h = check(hwnd)?;
    match action {
        Action::ToggleTopmost => {
            let after = if is_topmost(hwnd) { HWND_NOTOPMOST } else { HWND_TOPMOST };
            unsafe { SetWindowPos(h, Some(after), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) }
                .map_err(|e| format!("SetWindowPos refused: {e}"))
        }
        Action::Maximize => {
            if unsafe { IsIconic(h).as_bool() } {
                unsafe {
                    let _ = ShowWindow(h, SW_RESTORE);
                }
            }
            let zoomed = unsafe { IsZoomed(h).as_bool() };
            let step = if toggle_maximize { Some(maximize_step(zoomed)) } else { place_maximize_step(zoomed) };
            if let Some(step) = step {
                let cmd = match step {
                    MaximizeStep::Restore => SW_RESTORE,
                    MaximizeStep::Maximize => SW_MAXIMIZE,
                };
                unsafe {
                    let _ = ShowWindow(h, cmd);
                }
            }
            Ok(())
        }
        Action::NextMonitor => move_to_next_monitor(h),
        _ => {
            // Pick the monitor BEFORE restoring so a maximised window on Monitor 2
            // doesn't jump back to Monitor 1 when SW_RESTORE runs.
            let mon = unsafe { MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST) };
            // rcWork leaves room for the dock and Windows' taskbar.
            let (_, work) = work_area(mon).ok_or("monitor work area unavailable")?;
            let target = target_rect(action, work).ok_or("invalid action")?;
            restore_if_needed(h);
            place_frame(h, target)
        }
    }
}

/// Applies `action` to `hwnd` (toggling maximise). Call from a worker thread so
/// a hung target process cannot stall Turanium's UI thread.
pub fn apply(hwnd: isize, action: Action) -> Result<(), String> {
    run_action(hwnd, action, true)
}

/// Places `hwnd` into `action` idempotently (for profile launches: an
/// already-maximised window stays maximised instead of being restored).
pub fn place(hwnd: isize, action: Action) -> Result<(), String> {
    run_action(hwnd, action, false)
}

/// First visible, unowned, non-empty top-level window belonging to `pid`.
pub fn find_window_by_pid(pid: u32) -> Option<isize> {
    if pid == 0 {
        return None;
    }
    struct Search {
        pid: u32,
        found: isize,
    }
    unsafe extern "system" fn visit(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let state = unsafe { &mut *(lparam.0 as *mut Search) };
        let mut win_pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut win_pid));
        }
        if win_pid != state.pid {
            return BOOL(1);
        }
        let mut rect = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut rect) }.is_err() || rect.right <= rect.left || rect.bottom <= rect.top {
            return BOOL(1);
        }
        let raw = hwnd.0 as isize;
        if is_valid_target(raw) {
            state.found = raw;
            return BOOL(0);
        }
        BOOL(1)
    }
    let mut state = Search { pid, found: 0 };
    let _ = unsafe { EnumWindows(Some(visit), LPARAM(&mut state as *mut _ as isize)) };
    (state.found != 0).then_some(state.found)
}

fn process_image_stem(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    let path = crate::taskmgr::sys::exe_path(pid)?;
    std::path::Path::new(&path)
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase())
}

fn enum_windows_by_exe_stem(stem: &str, excluded: Option<&HashSet<isize>>, stop_on_first: bool) -> Vec<isize> {
    let stem = stem.trim().to_ascii_lowercase();
    if stem.is_empty() {
        return Vec::new();
    }
    struct Search<'a> {
        stem: String,
        excluded: Option<&'a HashSet<isize>>,
        stop_on_first: bool,
        found: Vec<isize>,
    }
    unsafe extern "system" fn visit(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let state = unsafe { &mut *(lparam.0 as *mut Search<'_>) };
        let raw = hwnd.0 as isize;
        if state.excluded.is_some_and(|ex| ex.contains(&raw)) {
            return BOOL(1);
        }
        let mut rect = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut rect) }.is_err() || rect.right <= rect.left || rect.bottom <= rect.top {
            return BOOL(1);
        }
        if !is_valid_target(raw) {
            return BOOL(1);
        }
        let mut win_pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut win_pid));
        }
        if process_image_stem(win_pid).as_deref() == Some(state.stem.as_str()) {
            state.found.push(raw);
            if state.stop_on_first {
                return BOOL(0);
            }
        }
        BOOL(1)
    }
    let mut state = Search { stem, excluded, stop_on_first, found: Vec::new() };
    let _ = unsafe { EnumWindows(Some(visit), LPARAM(&mut state as *mut _ as isize)) };
    state.found
}

/// Snapshot of existing eligible windows whose process exe stem matches `stem`.
pub fn existing_windows_by_exe_stem(stem: &str) -> HashSet<isize> {
    enum_windows_by_exe_stem(stem, None, false).into_iter().collect()
}

/// First eligible window matching `stem` that was not present in `excluded`.
pub fn find_window_by_exe_stem(stem: &str, excluded: &HashSet<isize>) -> Option<isize> {
    enum_windows_by_exe_stem(stem, Some(excluded), true).into_iter().next()
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: RectI = RectI { left: 0, top: 0, right: 1920, bottom: 1032 };
    // Work area offset by a left dock (64 px) and top bar (40 px).
    const OFFSET_WORK: RectI = RectI { left: 64, top: 40, right: 1920, bottom: 1080 };

    #[test]
    fn halves_and_corners_respect_offset_work_area_and_leave_no_gap() {
        let l = target_rect(Action::LeftHalf, OFFSET_WORK).unwrap();
        let r = target_rect(Action::RightHalf, OFFSET_WORK).unwrap();
        assert_eq!(l, RectI { left: 64, top: 40, right: 992, bottom: 1080 });
        assert_eq!(r, RectI { left: 992, top: 40, right: 1920, bottom: 1080 });

        let t = target_rect(Action::TopHalf, OFFSET_WORK).unwrap();
        let b = target_rect(Action::BottomHalf, OFFSET_WORK).unwrap();
        assert_eq!(t, RectI { left: 64, top: 40, right: 1920, bottom: 560 });
        assert_eq!(b, RectI { left: 64, top: 560, right: 1920, bottom: 1080 });

        assert_eq!(target_rect(Action::TopLeft, OFFSET_WORK).unwrap(), RectI { left: 64, top: 40, right: 992, bottom: 560 });
        assert_eq!(target_rect(Action::TopRight, OFFSET_WORK).unwrap(), RectI { left: 992, top: 40, right: 1920, bottom: 560 });
        assert_eq!(target_rect(Action::BottomLeft, OFFSET_WORK).unwrap(), RectI { left: 64, top: 560, right: 992, bottom: 1080 });
        assert_eq!(target_rect(Action::BottomRight, OFFSET_WORK).unwrap(), RectI { left: 992, top: 560, right: 1920, bottom: 1080 });

        // Odd width and height on a negative-coordinate secondary monitor leave no 1 px gap.
        let odd = RectI { left: -1281, top: 7, right: 0, bottom: 1000 };
        let ol = target_rect(Action::LeftHalf, odd).unwrap();
        let or = target_rect(Action::RightHalf, odd).unwrap();
        assert_eq!((ol.left, ol.right, or.right), (odd.left, or.left, odd.right));
        let otl = target_rect(Action::TopLeft, odd).unwrap();
        let obr = target_rect(Action::BottomRight, odd).unwrap();
        assert_eq!((otl.right, otl.bottom, obr.bottom), (obr.left, obr.top, odd.bottom));
    }

    #[test]
    fn center_is_two_thirds_by_three_quarters_inside_offset_work_area() {
        let c = target_rect(Action::Center, WORK).unwrap();
        assert_eq!((c.width(), c.height(), c.left, c.top), (1280, 774, 320, 129));

        let c = target_rect(Action::Center, OFFSET_WORK).unwrap();
        assert_eq!(c.width(), OFFSET_WORK.width() * 2 / 3);
        assert_eq!(c.height(), OFFSET_WORK.height() * 3 / 4);
        assert!((c.left - OFFSET_WORK.left).abs_diff(OFFSET_WORK.right - c.right) <= 1);
        assert_eq!(c.top - OFFSET_WORK.top, OFFSET_WORK.bottom - c.bottom);
    }

    #[test]
    fn non_geometry_actions_have_no_fixed_rect_and_maximize_toggles() {
        assert!(target_rect(Action::Maximize, WORK).is_none());
        assert!(target_rect(Action::NextMonitor, WORK).is_none());
        assert!(target_rect(Action::ToggleTopmost, WORK).is_none());
        assert_eq!(maximize_step(false), MaximizeStep::Maximize);
        assert_eq!(maximize_step(true), MaximizeStep::Restore);
    }

    #[test]
    fn border_compensation_expands_target_and_drops_nonsense_values() {
        let window = RectI { left: 93, top: 100, right: 1007, bottom: 607 };
        let frame = RectI { left: 100, top: 100, right: 1000, bottom: 600 };
        let b = borders(window, frame);
        assert_eq!(b, Borders { left: 7, top: 0, right: 7, bottom: 7 });
        assert_eq!(expand(RectI { left: 0, top: 0, right: 960, bottom: 1032 }, b), RectI { left: -7, top: 0, right: 967, bottom: 1039 });
        assert_eq!(borders(frame, window), Borders::default());
        assert_eq!(borders(RectI { left: 0, top: 0, right: 1000, bottom: 600 }, RectI { left: 100, top: 0, right: 900, bottom: 600 }), Borders::default());
    }

    #[test]
    fn mapping_between_monitors_preserves_proportions_and_clamps() {
        let from = RectI { left: 0, top: 0, right: 1920, bottom: 1040 };
        let to = RectI { left: 1920, top: 0, right: 1920 + 2560, bottom: 1400 };
        assert_eq!(map_between(RectI { left: 0, top: 0, right: 960, bottom: 1040 }, from, to), RectI { left: 1920, top: 0, right: 1920 + 1280, bottom: 1400 });
        assert_eq!(map_between(RectI { left: 480, top: 260, right: 1440, bottom: 780 }, from, to), RectI { left: 1920 + 640, top: 350, right: 1920 + 1920, bottom: 1050 });
        let clamped = map_between(RectI { left: 1800, top: 900, right: 2400, bottom: 1300 }, from, RectI { left: -1280, top: 0, right: 0, bottom: 1024 });
        assert!(clamped.left >= -1280 && clamped.right <= 0 && clamped.top >= 0 && clamped.bottom <= 1024);
    }

    #[test]
    fn next_monitor_cycles_in_left_then_top_order() {
        let mons = [
            RectI { left: 0, top: 0, right: 1920, bottom: 1080 },
            RectI { left: -1280, top: 0, right: 0, bottom: 1024 },
            RectI { left: 1920, top: 0, right: 4480, bottom: 1440 },
        ];
        assert_eq!(next_monitor_index(&mons, 1), Some(0));
        assert_eq!(next_monitor_index(&mons, 0), Some(2));
        assert_eq!(next_monitor_index(&mons, 2), Some(1));
        assert_eq!(next_monitor_index(&mons[..1], 0), None);
        assert_eq!(next_monitor_index(&mons, 9), None);

        let stacked = [
            RectI { left: 0, top: 1080, right: 1920, bottom: 2160 },
            RectI { left: 0, top: 0, right: 1920, bottom: 1080 },
        ];
        assert_eq!(next_monitor_index(&stacked, 1), Some(0));
        assert_eq!(next_monitor_index(&stacked, 0), Some(1));
    }

    #[test]
    fn target_eligibility_rejects_shell_cloaked_tool_zero_sized_and_borderless_fullscreen() {
        let mon = RectI { left: 0, top: 0, right: 1920, bottom: 1080 };
        let base = TargetFacts {
            is_window: true,
            visible: true,
            cloaked: false,
            has_owner: false,
            tool_window: false,
            own_process: false,
            has_caption: true,
            rect: RectI { left: 100, top: 100, right: 900, bottom: 700 },
            monitor: Some(mon),
            class: "Notepad",
        };
        assert!(valid_target_facts(&base));
        assert!(!valid_target_facts(&TargetFacts { is_window: false, ..base }));
        assert!(!valid_target_facts(&TargetFacts { visible: false, ..base }));
        assert!(!valid_target_facts(&TargetFacts { cloaked: true, ..base }));
        assert!(!valid_target_facts(&TargetFacts { has_owner: true, ..base }));
        assert!(!valid_target_facts(&TargetFacts { tool_window: true, ..base }));
        assert!(!valid_target_facts(&TargetFacts { own_process: true, ..base }));

        // Zero-sized or inverted windows are rejected.
        assert!(!valid_target_facts(&TargetFacts { rect: RectI { left: 100, top: 100, right: 100, bottom: 500 }, ..base }));
        assert!(!valid_target_facts(&TargetFacts { rect: RectI { left: 100, top: 100, right: 500, bottom: 100 }, ..base }));
        assert!(!valid_target_facts(&TargetFacts { rect: RectI { left: 500, top: 100, right: 100, bottom: 500 }, ..base }));

        // All desktop and shell overlay classes are rejected.
        for cls in [
            "Progman",
            "WorkerW",
            "Shell_TrayWnd",
            "Shell_SecondaryTrayWnd",
            "Windows.UI.Core.CoreWindow",
            "XamlExplorerHostIslandWindow",
            "MultitaskingViewFrame",
            "ForegroundStaging",
            "TaskListThumbnailWnd",
        ] {
            assert!(!valid_target_facts(&TargetFacts { class: cls, ..base }), "{cls}");
        }

        // Borderless fullscreen (no WS_CAPTION covering the whole monitor) is rejected,
        // while a framed window of the same size or a smaller frameless window is allowed.
        assert!(!valid_target_facts(&TargetFacts { has_caption: false, rect: mon, ..base }));
        assert!(!valid_target_facts(&TargetFacts {
            has_caption: false,
            rect: RectI { left: -8, top: -8, right: 1928, bottom: 1088 },
            ..base
        }));
        assert!(valid_target_facts(&TargetFacts { has_caption: true, rect: mon, ..base }));
        assert!(valid_target_facts(&TargetFacts { has_caption: false, ..base }));
    }

    #[test]
    fn profile_maximize_step_is_idempotent() {
        assert_eq!(place_maximize_step(false), Some(MaximizeStep::Maximize));
        assert_eq!(place_maximize_step(true), None);
    }

    #[test]
    fn mapping_between_work_areas_with_dock_offsets_keeps_relative_position() {
        // A dock on the left of the first screen and a bar on top of the second.
        let from = RectI { left: 64, top: 0, right: 1984, bottom: 1080 };
        let to = RectI { left: 1984, top: 48, right: 1984 + 1280, bottom: 48 + 1024 };
        // The left half of `from` becomes the left half of `to`.
        let half = target_rect(Action::LeftHalf, from).unwrap();
        assert_eq!(map_between(half, from, to), target_rect(Action::LeftHalf, to).unwrap());
        // A window bigger than the target work area shrinks to fit and stays inside.
        let big = RectI { left: 64, top: 0, right: 1984, bottom: 1080 };
        let m = map_between(big, from, to);
        assert_eq!(m, to);
        // Mapping onto the same work area changes nothing.
        let r = RectI { left: 300, top: 200, right: 1100, bottom: 800 };
        assert_eq!(map_between(r, from, from), r);
    }

    #[test]
    fn centre_stays_inside_a_work_area_with_negative_coordinates() {
        let work = RectI { left: -1920, top: -300, right: 0, bottom: 740 };
        let c = target_rect(Action::Center, work).unwrap();
        assert!(c.left >= work.left && c.right <= work.right && c.top >= work.top && c.bottom <= work.bottom);
        assert_eq!((c.width(), c.height()), (1280, 780));
        assert_eq!(c.left - work.left, 320);
        assert_eq!(c.top - work.top, 130);
    }

    #[test]
    fn expanded_target_lands_the_visible_frame_exactly_on_the_target() {
        // A window whose invisible borders are 7 px on three sides.
        let window = RectI { left: 93, top: 100, right: 1007, bottom: 607 };
        let frame = RectI { left: 100, top: 100, right: 1000, bottom: 600 };
        let b = borders(window, frame);
        let target = target_rect(Action::RightHalf, OFFSET_WORK).unwrap();
        let placed = expand(target, b);
        // After SetWindowPos the window rect is `placed`; its frame is the rect minus the borders.
        let visible = RectI {
            left: placed.left + b.left,
            top: placed.top + b.top,
            right: placed.right - b.right,
            bottom: placed.bottom - b.bottom,
        };
        assert_eq!(visible, target);
    }

    #[test]
    fn zero_sized_work_areas_do_not_panic_when_mapping() {
        let from = RectI { left: 0, top: 0, right: 0, bottom: 0 };
        let to = RectI { left: 10, top: 10, right: 10, bottom: 10 };
        let r = map_between(RectI { left: 0, top: 0, right: 100, bottom: 100 }, from, to);
        assert!(r.left >= 10 && r.top >= 10);
        assert_eq!(next_monitor_index(&[], 0), None);
    }

    #[test]
    fn action_ids_round_trip_and_zero_handle_is_rejected() {
        for a in Action::ALL {
            assert_eq!(Action::from_id(a.id()), Some(a));
        }
        assert_eq!(Action::from_id("unknown"), None);
        assert!(apply(0, Action::LeftHalf).is_err());
        assert!(place(0, Action::Maximize).is_err());
        assert!(!is_valid_target(0));
        assert!(!is_topmost(0));
    }
}
