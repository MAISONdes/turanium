//! Pencere yönetimi: yarım/köşe yaslama, ortalama, büyütme, diğer monitöre
//! taşıma ve her zaman üstte. Yalnızca istek anında çalışır; arka planda
//! hiçbir şey izlemez.

use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromWindow,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GetClassNameW, GetWindowLongW, GetWindowRect, GetWindowThreadProcessId,
    HWND_NOTOPMOST, HWND_TOPMOST, IsIconic, IsWindow, IsWindowVisible, IsZoomed, SW_MAXIMIZE,
    SW_RESTORE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos, ShowWindow,
    WS_EX_TOPMOST,
};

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
    /// Büyüt / eski boyuta dön.
    Maximize,
    /// Eski boyuta dön; çalışma alanının 2/3 genişliği, 3/4 yüksekliği, ortada.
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

    /// Komut çubuğundaki öğenin `id` alanı için kısa ad.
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

// ---------------------------------------------------------------------------
// Saf geometri (birim testli)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Rect {
        Rect { left, top, right, bottom }
    }
    pub fn width(&self) -> i32 {
        self.right - self.left
    }
    pub fn height(&self) -> i32 {
        self.bottom - self.top
    }
    fn from_win(r: RECT) -> Rect {
        Rect::new(r.left, r.top, r.right, r.bottom)
    }
}

/// Görünmez yeniden boyutlandırma kenarlıkları: pencere dikdörtgeni ile
/// görünen çerçeve (DWM) arasındaki fark. Hepsi >= 0 olmalı.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Borders {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

/// `window` = GetWindowRect, `frame` = DWMWA_EXTENDED_FRAME_BOUNDS.
/// Tuhaf değerler (negatif ya da çok büyük) sıfıra çekilir.
pub fn borders(window: Rect, frame: Rect) -> Borders {
    let clamp = |v: i32| if (0..=64).contains(&v) { v } else { 0 };
    Borders {
        left: clamp(frame.left - window.left),
        top: clamp(frame.top - window.top),
        right: clamp(window.right - frame.right),
        bottom: clamp(window.bottom - frame.bottom),
    }
}

/// Görünen çerçevenin `target`e oturması için SetWindowPos'a verilecek dikdörtgen.
pub fn expand(target: Rect, b: Borders) -> Rect {
    Rect::new(target.left - b.left, target.top - b.top, target.right + b.right, target.bottom + b.bottom)
}

/// Yaslama ve ortalama için çalışma alanındaki hedef (görünen çerçeve).
/// Maximize, NextMonitor, ToggleTopmost için `None`.
pub fn target_rect(action: Action, work: Rect) -> Option<Rect> {
    let (l, t, r, b) = (work.left, work.top, work.right, work.bottom);
    // Tek sayılı boyutlarda boşluk kalmasın diye orta çizgi bir kez hesaplanır.
    let mx = l + work.width() / 2;
    let my = t + work.height() / 2;
    Some(match action {
        Action::LeftHalf => Rect::new(l, t, mx, b),
        Action::RightHalf => Rect::new(mx, t, r, b),
        Action::TopHalf => Rect::new(l, t, r, my),
        Action::BottomHalf => Rect::new(l, my, r, b),
        Action::TopLeft => Rect::new(l, t, mx, my),
        Action::TopRight => Rect::new(mx, t, r, my),
        Action::BottomLeft => Rect::new(l, my, mx, b),
        Action::BottomRight => Rect::new(mx, my, r, b),
        Action::Center => {
            let w = work.width() * 2 / 3;
            let h = work.height() * 3 / 4;
            let x = l + (work.width() - w) / 2;
            let y = t + (work.height() - h) / 2;
            Rect::new(x, y, x + w, y + h)
        }
        Action::Maximize | Action::NextMonitor | Action::ToggleTopmost => return None,
    })
}

/// `r`yi `from` çalışma alanındaki göreli konumu ve boyutu korunarak `to`ya taşır.
/// Sonuç `to`nun içine sığdırılır.
pub fn map_between(r: Rect, from: Rect, to: Rect) -> Rect {
    let fw = from.width().max(1) as i64;
    let fh = from.height().max(1) as i64;
    let tw = to.width() as i64;
    let th = to.height() as i64;
    let scale = |v: i64, num: i64, den: i64| (v * num + den / 2).div_euclid(den);

    let w = scale(r.width() as i64, tw, fw).clamp(1, tw.max(1));
    let h = scale(r.height() as i64, th, fh).clamp(1, th.max(1));
    let mut x = to.left as i64 + scale((r.left - from.left) as i64, tw, fw);
    let mut y = to.top as i64 + scale((r.top - from.top) as i64, th, fh);
    // Çalışma alanından taşmasın.
    x = x.clamp(to.left as i64, (to.right as i64 - w).max(to.left as i64));
    y = y.clamp(to.top as i64, (to.bottom as i64 - h).max(to.top as i64));
    Rect::new(x as i32, y as i32, (x + w) as i32, (y + h) as i32)
}

/// Monitörler (sol, üst) sırasına dizildiğinde `current`tan sonraki (döngüsel).
/// `monitors` sırasız olabilir; dönen değer `monitors` içindeki indekstir.
pub fn next_monitor_index(monitors: &[Rect], current: usize) -> Option<usize> {
    if monitors.len() < 2 || current >= monitors.len() {
        return None;
    }
    let mut order: Vec<usize> = (0..monitors.len()).collect();
    order.sort_by_key(|&i| (monitors[i].left, monitors[i].top));
    let pos = order.iter().position(|&i| i == current)?;
    Some(order[(pos + 1) % order.len()])
}

// ---------------------------------------------------------------------------
// Win32
// ---------------------------------------------------------------------------

fn class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 64];
    let n = unsafe { GetClassNameW(hwnd, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

/// Hedef olarak kullanılabilir mi? Değilse kısa bir neden döner.
fn check(hwnd: isize) -> Result<HWND, String> {
    if hwnd == 0 {
        return Err("pencere yok".into());
    }
    let h = HWND(hwnd as *mut _);
    unsafe {
        if !IsWindow(Some(h)).as_bool() {
            return Err("pencere artık yok".into());
        }
        if !IsWindowVisible(h).as_bool() {
            return Err("pencere görünür değil".into());
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(h, Some(&mut pid));
        if pid == std::process::id() {
            return Err("Flux'ın kendi penceresi".into());
        }
    }
    match class_name(h).as_str() {
        "Progman" | "WorkerW" => Err("masaüstü".into()),
        "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" => Err("görev çubuğu".into()),
        _ => Ok(h),
    }
}

/// Komut çubuğunun pencere komutlarını göstermeden önce yaptığı ucuz kontrol.
pub fn is_valid_target(hwnd: isize) -> bool {
    check(hwnd).is_ok()
}

/// Pencere "her zaman üstte" mi?
pub fn is_topmost(hwnd: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    let ex = unsafe { GetWindowLongW(HWND(hwnd as *mut _), GWL_EXSTYLE) } as u32;
    ex & WS_EX_TOPMOST.0 != 0
}

fn work_area(mon: HMONITOR) -> Option<(Rect, Rect)> {
    let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    if unsafe { GetMonitorInfoW(mon, &mut mi) }.as_bool() {
        Some((Rect::from_win(mi.rcMonitor), Rect::from_win(mi.rcWork)))
    } else {
        None
    }
}

fn window_rect(h: HWND) -> Result<Rect, String> {
    let mut r = RECT::default();
    unsafe { GetWindowRect(h, &mut r) }.map_err(|e| format!("GetWindowRect: {e}"))?;
    Ok(Rect::from_win(r))
}

/// Görünen çerçeve; DWM yanıt vermezse pencere dikdörtgeni.
fn frame_rect(h: HWND) -> Result<Rect, String> {
    let mut r = RECT::default();
    let ok = unsafe {
        DwmGetWindowAttribute(
            h,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut r as *mut _ as *mut _,
            std::mem::size_of::<RECT>() as u32,
        )
    };
    match ok {
        Ok(()) => Ok(Rect::from_win(r)),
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

/// Görünen çerçeveyi `target`e oturtur.
fn place_frame(h: HWND, target: Rect) -> Result<(), String> {
    let b = borders(window_rect(h)?, frame_rect(h)?);
    let r = expand(target, b);
    unsafe { SetWindowPos(h, None, r.left, r.top, r.width(), r.height(), SWP_NOZORDER | SWP_NOACTIVATE) }
        // Yönetici olarak çalışan pencereler (UIPI) burada reddeder.
        .map_err(|e| format!("SetWindowPos reddedildi (yönetici penceresi olabilir): {e}"))
}

fn monitors() -> Vec<HMONITOR> {
    unsafe extern "system" fn collect(m: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> windows::core::BOOL {
        let list = unsafe { &mut *(data.0 as *mut Vec<HMONITOR>) };
        list.push(m);
        true.into()
    }
    let mut list: Vec<HMONITOR> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(collect), LPARAM(&mut list as *mut _ as isize));
    }
    list
}

fn move_to_next_monitor(h: HWND) -> Result<(), String> {
    let current = unsafe { MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST) };
    let mons: Vec<(HMONITOR, Rect, Rect)> = monitors()
        .into_iter()
        .filter_map(|m| work_area(m).map(|(full, work)| (m, full, work)))
        .collect();
    let cur = mons.iter().position(|(m, _, _)| *m == current).ok_or("monitör bulunamadı")?;
    let fulls: Vec<Rect> = mons.iter().map(|(_, full, _)| *full).collect();
    let next = next_monitor_index(&fulls, cur).ok_or("tek monitör var")?;
    let (from, to) = (mons[cur].2, mons[next].2);

    let was_max = unsafe { IsZoomed(h).as_bool() };
    restore_if_needed(h);
    let target = map_between(frame_rect(h)?, from, to);
    place_frame(h, target)?;
    if was_max {
        // Yeni monitörde tekrar büyüt.
        unsafe {
            let _ = ShowWindow(h, SW_MAXIMIZE);
        }
    }
    Ok(())
}

/// Eylemi `hwnd` penceresine uygular. Hiçbir Win32 hatasında panik yapmaz.
pub fn apply(hwnd: isize, action: Action) -> Result<(), String> {
    let h = check(hwnd)?;
    match action {
        Action::ToggleTopmost => {
            let after = if is_topmost(hwnd) { HWND_NOTOPMOST } else { HWND_TOPMOST };
            unsafe { SetWindowPos(h, Some(after), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) }
                .map_err(|e| format!("SetWindowPos reddedildi (yönetici penceresi olabilir): {e}"))
        }
        Action::Maximize => {
            let cmd = if unsafe { IsZoomed(h).as_bool() } { SW_RESTORE } else { SW_MAXIMIZE };
            unsafe {
                let _ = ShowWindow(h, cmd);
            }
            Ok(())
        }
        Action::NextMonitor => move_to_next_monitor(h),
        _ => {
            restore_if_needed(h);
            let mon = unsafe { MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST) };
            let (_, work) = work_area(mon).ok_or("monitör bilgisi alınamadı")?;
            let target = target_rect(action, work).ok_or("geçersiz eylem")?;
            place_frame(h, target)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: Rect = Rect::new(0, 0, 1920, 1032);

    #[test]
    fn halves_cover_work_area() {
        let l = target_rect(Action::LeftHalf, WORK).unwrap();
        let r = target_rect(Action::RightHalf, WORK).unwrap();
        assert_eq!(l, Rect::new(0, 0, 960, 1032));
        assert_eq!(r, Rect::new(960, 0, 1920, 1032));
        let t = target_rect(Action::TopHalf, WORK).unwrap();
        let b = target_rect(Action::BottomHalf, WORK).unwrap();
        assert_eq!(t, Rect::new(0, 0, 1920, 516));
        assert_eq!(b, Rect::new(0, 516, 1920, 1032));
    }

    #[test]
    fn odd_sizes_leave_no_gap() {
        let work = Rect::new(-1281, 7, 0, 1000); // 1281 x 993, negatif koordinatlı monitör
        let l = target_rect(Action::LeftHalf, work).unwrap();
        let r = target_rect(Action::RightHalf, work).unwrap();
        assert_eq!(l.left, work.left);
        assert_eq!(l.right, r.left);
        assert_eq!(r.right, work.right);
        let tl = target_rect(Action::TopLeft, work).unwrap();
        let br = target_rect(Action::BottomRight, work).unwrap();
        assert_eq!(tl.right, br.left);
        assert_eq!(tl.bottom, br.top);
        assert_eq!(br.bottom, work.bottom);
    }

    #[test]
    fn corners() {
        assert_eq!(target_rect(Action::TopLeft, WORK).unwrap(), Rect::new(0, 0, 960, 516));
        assert_eq!(target_rect(Action::TopRight, WORK).unwrap(), Rect::new(960, 0, 1920, 516));
        assert_eq!(target_rect(Action::BottomLeft, WORK).unwrap(), Rect::new(0, 516, 960, 1032));
        assert_eq!(target_rect(Action::BottomRight, WORK).unwrap(), Rect::new(960, 516, 1920, 1032));
    }

    #[test]
    fn center_is_two_thirds_by_three_quarters() {
        let c = target_rect(Action::Center, WORK).unwrap();
        assert_eq!(c.width(), 1280);
        assert_eq!(c.height(), 774);
        assert_eq!(c.left, 320);
        assert_eq!(c.top, 129);
        // Ofsetli çalışma alanı (görev çubuğu üstte ya da ikinci monitör).
        let w = Rect::new(1920, 40, 3840, 1080);
        let c = target_rect(Action::Center, w).unwrap();
        assert_eq!(c.left - w.left, w.right - c.right);
        assert_eq!(c.top - w.top, w.bottom - c.bottom);
    }

    #[test]
    fn non_geometry_actions_have_no_rect() {
        assert!(target_rect(Action::Maximize, WORK).is_none());
        assert!(target_rect(Action::NextMonitor, WORK).is_none());
        assert!(target_rect(Action::ToggleTopmost, WORK).is_none());
    }

    #[test]
    fn border_compensation() {
        // Windows 11'de tipik: solda/sağda/altta 7 px görünmez kenar, üstte yok.
        let window = Rect::new(93, 100, 1007, 607);
        let frame = Rect::new(100, 100, 1000, 600);
        let b = borders(window, frame);
        assert_eq!(b, Borders { left: 7, top: 0, right: 7, bottom: 7 });
        let target = Rect::new(0, 0, 960, 1032);
        assert_eq!(expand(target, b), Rect::new(-7, 0, 967, 1039));
        // DWM saçma değer verirse telafi yapılmaz.
        assert_eq!(borders(frame, window), Borders::default());
    }

    #[test]
    fn proportional_mapping() {
        let from = Rect::new(0, 0, 1920, 1040);
        let to = Rect::new(1920, 0, 1920 + 2560, 1400);
        // Sol yarı, sol yarıya gider.
        let r = map_between(Rect::new(0, 0, 960, 1040), from, to);
        assert_eq!(r, Rect::new(1920, 0, 1920 + 1280, 1400));
        // Ortadaki pencere ortada kalır.
        let r = map_between(Rect::new(480, 260, 1440, 780), from, to);
        assert_eq!(r, Rect::new(1920 + 640, 350, 1920 + 1920, 1050));
        // Taşan pencere çalışma alanına sığdırılır.
        let r = map_between(Rect::new(1800, 900, 2400, 1300), from, Rect::new(-1280, 0, 0, 1024));
        assert!(r.left >= -1280 && r.right <= 0 && r.top >= 0 && r.bottom <= 1024);
    }

    #[test]
    fn next_monitor_is_cyclic_by_left_then_top() {
        // Sıra dışı verilmiş: [orta, sol, sağ]
        let mons = [
            Rect::new(0, 0, 1920, 1080),
            Rect::new(-1280, 0, 0, 1024),
            Rect::new(1920, 0, 4480, 1440),
        ];
        assert_eq!(next_monitor_index(&mons, 1), Some(0));
        assert_eq!(next_monitor_index(&mons, 0), Some(2));
        assert_eq!(next_monitor_index(&mons, 2), Some(1));
        assert_eq!(next_monitor_index(&mons[..1], 0), None);
        // Aynı solda üst üste iki monitör: üstteki önce.
        let stacked = [Rect::new(0, 1080, 1920, 2160), Rect::new(0, 0, 1920, 1080)];
        assert_eq!(next_monitor_index(&stacked, 1), Some(0));
        assert_eq!(next_monitor_index(&stacked, 0), Some(1));
    }

    #[test]
    fn action_ids_round_trip() {
        for a in Action::ALL {
            assert_eq!(Action::from_id(a.id()), Some(a));
        }
        assert_eq!(Action::from_id("yok"), None);
    }

    #[test]
    fn invalid_targets_rejected() {
        assert!(apply(0, Action::LeftHalf).is_err());
        assert!(!is_valid_target(0));
        assert!(!is_topmost(0));
    }
}
