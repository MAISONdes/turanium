//! The Settings window: a normal app window with Windows 11 acrylic glass,
//! a sidebar of pages with coloured icons, and rows of switches, choices
//! and sliders grouped into glass cards. Every change is
//! written straight into config.toml, which the island already watches, so
//! it applies live.

use std::cell::Cell;
use std::ops::Range;
use std::time::{Duration, Instant};

use windows::Foundation::Numerics::Vector2;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{CompositionDrawingSurface, CompositionStretch, SpriteVisual};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMSBT_MAINWINDOW, DWMWA_CAPTION_COLOR, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DwmExtendFrameIntoClientArea,
    DwmSetWindowAttribute,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, VIRTUAL_KEY, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, KillTimer, SetTimer, WM_TIMER, HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOMOVE, SWP_NOSIZE, CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA, GetClientRect,
    GetSystemMetrics, GetWindowLongPtrW, HICON, IDC_ARROW, IMAGE_ICON, IsIconic, LR_DEFAULTCOLOR, LoadCursorW, LoadIconW, LoadImageW, MINMAXINFO,
    SM_CXSMICON, SM_CYSMICON, RegisterClassExW, SW_RESTORE, SW_SHOWNORMAL,
    SWP_NOACTIVATE, SWP_NOZORDER, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow, WM_ACTIVATE, WM_CAPTURECHANGED,
    WM_CLOSE, WM_KEYDOWN, WM_DPICHANGED, WM_GETMINMAXINFO, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCDESTROY,
    WM_SIZE, WNDCLASSEXW, WS_EX_NOREDIRECTIONBITMAP, WS_OVERLAPPEDWINDOW,
};
use windows::core::{BOOL, HSTRING, Interface, PCWSTR, Result, w};

use super::apps::{self, AppsHit};
use super::calendars::{self, CalHit, PROVIDERS};
use super::edit::{toml_array, toml_string};
use super::profiles::{self, ProfilesHit};
use super::snippets::{self, SnippetsHit};
use crate::calendar::feeds::{self, Check};
use crate::search::profiles::{AddResult, Profile};
use crate::search::snippets::Snippet;
use super::model::{Control, Page, Row, cards, chosen_language, languages, pages, slider_toml, slider_value, toggle_panel};
use super::widgets::{self, INSET, Look, Pointer, R_CARD, R_CONTROL, WHITE, faint, lit};
use crate::config::{self, Config, Rgba, Theme};
use crate::i18n::{tr, trf};
use crate::layout::RectF;
use crate::log;
use crate::render::device::RenderDevice;
use crate::update::Status;
use crate::ui::painter::{Align, Painter, TextCache, TextStyle, draw_on};
use crate::ui::touch;

const CLASS: PCWSTR = w!("TuraniumSettings");
const START_W: f32 = 940.0;
const START_H: f32 = 660.0;
const MIN_W: f32 = 780.0;
/// Tall enough for every page in the sidebar, which doesn't scroll.
const MIN_H: f32 = 600.0;
const SIDEBAR_W: f32 = 236.0;
const PAD: f32 = 32.0;
/// Where the page's title and the line under it sit.
const TITLE_Y: f32 = 26.0;
const SUBTITLE_Y: f32 = 64.0;
/// Where the page's cards start to show (they scroll under the title).
const TOP: f32 = 104.0;
/// Pages get no wider than this, however wide the window.
const CONTENT_MAX_W: f32 = 1400.0;
/// Between two cards.
const CARD_GAP: f32 = 18.0;
/// Room left under the last card when scrolled to the end.
const BOTTOM_ROOM: f32 = 28.0;
const WHEEL_STEP: f32 = 60.0;
/// The sidebar's pages: where the first is, how far apart, how tall.
const NAV_TOP: f32 = 72.0;
const NAV_STEP: f32 = 35.0;
const NAV_H: f32 = 32.0;
/// From the window's side to a sidebar line.
const NAV_X: f32 = 8.0;
/// A sidebar line's icon, and the accent bar of the chosen one.
const NAV_ICON: f32 = 16.0;
const NAV_BAR_W: f32 = 3.0;
const NAV_BAR_H: f32 = 16.0;
/// The island preview at the top of Appearance.
const PREVIEW_H: f32 = 122.0;
/// Windows' message when the pointer leaves the window.
const WM_MOUSELEAVE: u32 = 0x02A3;
/// Set in a mouse message's wparam while the left button is down.
const MK_LBUTTON: usize = 0x0001;

thread_local! {
    /// The open window, so the tray brings it forward instead of opening a second.
    static OPEN: Cell<isize> = const { Cell::new(0) };
}

#[derive(Clone, Debug)]
enum Hit {
    EmptyList,
    Nav(usize),
    Toggle(&'static str, &'static str, bool),
    Choice(&'static str, &'static str, &'static str, bool),
    Language(&'static str),
    Slider(usize, RectF),
    Panel(&'static str, bool),
    Theme(String),
    Unmute(String),
    /// Keep the clipboard copies of this app again.
    Unskip(String),
    OpenData,
    OpenConfig,
    CheckUpdate,
    InstallUpdate,
    Cal(CalHit),
    Apps(AppsHit),
    Snippets(SnippetsHit),
    Profiles(ProfilesHit),
}

/// Looks again while a calendar link is being checked.
const TIMER_CHECK: usize = 1;
/// Looks again while the apps on this PC are being read.
const TIMER_APPS: usize = 2;
const CHECK_MS: u32 = 250;
/// Redraws a switch while it slides.
const TIMER_SLIDE: usize = 3;
const SLIDE_FRAME_MS: u32 = 15;

struct Win {
    hwnd: HWND,
    dev: RenderDevice,
    _target: DesktopWindowTarget,
    content: SpriteVisual,
    surface: CompositionDrawingSurface,
    text: TextCache,
    view: View,
    hits: Vec<(RectF, Hit)>,
    layout: Option<PageLayout>,
    focus: Option<Focus>,
    keyboard: bool,
    /// A finger down: where, its last height, and whether it has dragged.
    finger: Option<((f32, f32), f32, bool)>,
    /// Windows will say when the mouse leaves.
    tracking: bool,
    scale: f32,
}

/// What the window shows, and everything needed to draw it.
struct View {
    pages: Vec<Page>,
    page: usize,
    cfg: Config,
    scroll: f32,
    /// Slider being dragged: (row index, track, value shown).
    drag: Option<(usize, RectF, f32)>,
    /// Whose steps "Your calendars" shows.
    provider: usize,
    /// What the last Paste link found wrong.
    apps_said: Option<&'static str>,
    /// Saved snippets and workspace profiles shown on their pages.
    snippets: Vec<Snippet>,
    profiles: Vec<Profile>,
    selected_profile: usize,
    /// What the last Paste link on Profiles found wrong.
    profile_said: Option<&'static str>,
    /// The mouse, for what lights up under it.
    ptr: Pointer,
    /// The client area in DIPs.
    size: (f32, f32),
    /// The switch flipped last: its table, key, the side it went to, and when.
    flip: Option<(&'static str, &'static str, bool, Instant)>,
}

/// Opens the Settings window, or brings it forward if it is already open.
pub fn open(dev: &RenderDevice) {
    let open = OPEN.with(|o| o.get());
    if open != 0 {
        let h = HWND(open as *mut _);
        unsafe {
            if IsIconic(h).as_bool() {
                let _ = ShowWindow(h, SW_RESTORE);
            }
            raise(h);
        }
        return;
    }
    if let Err(e) = create(dev) {
        log::debug(&format!("settings window failed: {e}"));
    }
}

/// Something it shows has changed elsewhere.
pub fn refresh() {
    if let Some(w) = state(HWND(OPEN.get() as *mut _)) {
        w.layout = None;
        w.redraw();
    }
}

/// The settings themselves mean something else now.
pub fn reread() {
    if let Some(w) = state(HWND(OPEN.get() as *mut _)) {
        w.view.cfg = read_config();
        w.layout = None;
        w.retitle();
        w.redraw();
    }
}

fn create(dev: &RenderDevice) -> Result<()> {
    unsafe {
        let instance = GetModuleHandleW(None)?;
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            // The app icon (resource 1) on the title bar and taskbar button.
            hIcon: LoadIconW(Some(instance.into()), PCWSTR(1 as _)).unwrap_or_default(),
            hIconSm: LoadImageW(Some(instance.into()), PCWSTR(1 as _), IMAGE_ICON, GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON), LR_DEFAULTCOLOR)
                .map(|h| HICON(h.0))
                .unwrap_or_default(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let hwnd = CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP,
            CLASS,
            &HSTRING::from(tr("Turanium Settings")),
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            START_W as i32,
            START_H as i32,
            None,
            None,
            Some(instance.into()),
            None,
        )?;
        let scale = GetDpiForWindow(hwnd) as f32 / 96.0;
        let _ = SetWindowPos(hwnd, None, 0, 0, (START_W * scale) as i32, (START_H * scale) as i32, SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOMOVE);
        glass(hwnd);
        let win = Win::new(hwnd, dev.clone(), scale)?;
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(Box::new(win)) as isize);
        OPEN.with(|o| o.set(hwnd.0 as isize));
        let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
        raise(hwnd);
        if let Some(w) = state(hwnd) {
            w.layout();
        }
    }
    Ok(())
}

/// Brings the window to the front. Windows may refuse focus to a process
/// the user isn't using, so it is also lifted in the z-order directly.
pub fn raise(h: HWND) {
    unsafe {
        let _ = SetWindowPos(h, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
        let _ = SetWindowPos(h, Some(HWND_NOTOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
        let _ = SetForegroundWindow(h);
    }
}

/// The title bar and its title: Windows' own, so the Mica behind the window
/// runs up through it as in Windows' Settings.
const CAPTION: u32 = 0xFFFF_FFFF;
const CAPTION_TEXT: u32 = 0xFFFF_FFFF;

/// The window's colour where Windows shows no Mica (transparency off).
const SOLID: Rgba = Rgba(0x20, 0x20, 0x20, 0xFF);

/// Dark title bar and Windows 11's Mica behind the whole window.
pub fn glass(hwnd: HWND) {
    unsafe {
        let dark = BOOL(1);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, (&dark as *const BOOL).cast(), size_of::<BOOL>() as u32);
        // Older Windows 11 builds ignore these and keep the dark title bar.
        for (attr, color) in [(DWMWA_CAPTION_COLOR, CAPTION), (DWMWA_TEXT_COLOR, CAPTION_TEXT)] {
            let _ = DwmSetWindowAttribute(hwnd, attr, (&color as *const u32).cast(), size_of::<u32>() as u32);
        }
        let kind = DWMSBT_MAINWINDOW;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, &kind as *const _ as *const std::ffi::c_void, size_of_val(&kind) as u32);
        let m = MARGINS { cxLeftWidth: -1, cxRightWidth: -1, cyTopHeight: -1, cyBottomHeight: -1 };
        let _ = DwmExtendFrameIntoClientArea(hwnd, &m);
    }
}

fn state(hwnd: HWND) -> Option<&'static mut Win> {
    let p = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut Win;
    // SAFETY: set from Box::into_raw in `create`, cleared in WM_NCDESTROY; only
    // this window's procedure (one UI thread) touches it.
    unsafe { p.as_mut() }
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_NCDESTROY {
        let p = unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) } as *mut Win;
        if !p.is_null() {
            drop(unsafe { Box::from_raw(p) });
        }
        OPEN.with(|o| o.set(0));
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    if msg == WM_GETMINMAXINFO {
        let scale = unsafe { GetDpiForWindow(hwnd) } as f32 / 96.0;
        let info = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
        info.ptMinTrackSize.x = (MIN_W * scale) as i32;
        info.ptMinTrackSize.y = (MIN_H * scale) as i32;
        return LRESULT(0);
    }
    match state(hwnd) {
        Some(w) => w.handle(msg, wparam, lparam).unwrap_or_else(|| unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }),
        None => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

impl Win {
    fn new(hwnd: HWND, dev: RenderDevice, scale: f32) -> Result<Win> {
        let c = &dev.compositor;
        let interop: ICompositorDesktopInterop = c.cast()?;
        let target = unsafe { interop.CreateDesktopWindowTarget(hwnd, false)? };
        let root = c.CreateContainerVisual()?;
        root.SetRelativeSizeAdjustment(Vector2 { x: 1.0, y: 1.0 })?;
        target.SetRoot(&root)?;
        let content = c.CreateSpriteVisual()?;
        root.Children()?.InsertAtTop(&content)?;
        let surface = dev.create_surface(1.0, 1.0)?;
        Ok(Win {
            hwnd,
            dev,
            _target: target,
            content,
            surface,
            text: TextCache::default(),
            view: View {
                pages: pages(),
                page: 0,
                cfg: read_config(),
                scroll: 0.0,
                drag: None,
                provider: 0,
                apps_said: None,
                snippets: read_snippets(),
                profiles: read_profiles(),
                selected_profile: 0,
                profile_said: None,
                ptr: Pointer::default(),
                size: (0.0, 0.0),
                flip: None,
            },
            hits: Vec::new(),
            layout: None,
            focus: None,
            keyboard: false,
            finger: None,
            tracking: false,
            scale,
        })
    }

    fn handle(&mut self, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_SIZE => self.layout(),
            WM_DPICHANGED => {
                self.layout = None;
                self.scale = (wparam.0 & 0xFFFF) as f32 / 96.0;
                let r = unsafe { &*(lparam.0 as *const RECT) };
                unsafe {
                    let _ = SetWindowPos(self.hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                }
                self.layout();
            }
            WM_ACTIVATE => {
                // Pick up edits made in the file or the island meanwhile.
                self.view.cfg = read_config();
                self.layout = None;
                self.view.snippets = read_snippets();
                self.view.profiles = read_profiles();
                self.view.clamp_selected_profile();
                self.redraw();
                return None;
            }
            WM_KEYDOWN if self.view.drag.is_none() && self.finger.is_none() => {
                let key = VIRTUAL_KEY(wparam.0 as u16);
                let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) < 0 };
                let ctrl = unsafe { GetKeyState(VK_CONTROL.0 as i32) < 0 };
                match key_action(key, ctrl, lparam.0, self.keyboard) {
                    KeyAction::Pass => return None,
                    KeyAction::Ignore => {}
                    KeyAction::Hide => {
                        self.keyboard = false;
                        self.redraw();
                    }
                    KeyAction::Navigate => {
                        if !self.on_key(key, shift) {
                            return None;
                        }
                    }
                }
            }
            WM_LBUTTONDOWN => {
                self.keyboard = false;
                let at = self.dip(lparam);
                // A finger lost on the way never lifted: start afresh.
                self.finger = None;
                self.view.ptr = Pointer { at: Some(at), down: true };
                // A finger may be scrolling: its tap counts when it lifts.
                if touch::from_finger() && !matches!(self.hit_at(at), Some(Hit::Slider(..))) {
                    self.finger = Some((at, at.1, false));
                    unsafe {
                        SetCapture(self.hwnd);
                    }
                    self.redraw();
                } else {
                    self.on_down(at);
                }
            }
            WM_MOUSEMOVE if self.finger.is_some() => {
                let (x, y) = self.dip(lparam);
                if let Some(((sx, sy), last, moved)) = self.finger.as_mut() {
                    *moved = *moved || touch::is_drag(x - *sx, y - *sy);
                    if *moved {
                        // The page follows the finger, and nothing stays pressed.
                        self.view.scroll -= y - *last;
                        *last = y;
                        self.view.ptr = Pointer::default();
                        self.redraw();
                    }
                }
            }
            WM_LBUTTONUP if self.finger.is_some() => {
                // Taken first: letting go of the mouse sends WM_CAPTURECHANGED
                // straight away, and that clears it.
                let finger = self.finger.take();
                unsafe {
                    let _ = ReleaseCapture();
                }
                self.view.ptr = Pointer::default();
                match finger {
                    Some((at, _, false)) => self.on_down(at),
                    _ => self.redraw(),
                }
            }
            // Taken away (Alt+Tab, a dialog): no button-up follows.
            WM_CAPTURECHANGED => {
                self.finger = None;
                if self.view.drag.is_some() {
                    self.on_drag_end();
                }
            }
            WM_MOUSEMOVE if self.view.drag.is_some() => self.on_drag(self.dip(lparam).0),
            WM_LBUTTONUP if self.view.drag.is_some() => self.on_drag_end(),
            WM_MOUSEMOVE => self.on_hover(self.dip(lparam), wparam.0 & MK_LBUTTON != 0),
            WM_LBUTTONUP => {
                if self.view.ptr.down {
                    self.view.ptr.down = false;
                    self.redraw();
                }
            }
            WM_MOUSELEAVE => self.on_leave(),
            WM_MOUSEWHEEL => {
                let delta = ((wparam.0 >> 16) & 0xFFFF) as i16 as f32;
                self.view.scroll -= delta / 120.0 * WHEEL_STEP;
                self.redraw();
            }
            WM_TIMER if wparam.0 == TIMER_APPS => {
                if !apps::looking() {
                    unsafe {
                        let _ = KillTimer(Some(self.hwnd), TIMER_APPS);
                    }
                }
                self.redraw();
            }
            WM_TIMER if wparam.0 == TIMER_SLIDE => {
                let done = self.view.flip.is_none_or(|(.., at)| at.elapsed() >= Duration::from_millis(widgets::SWITCH_MS));
                if done {
                    self.view.flip = None;
                    unsafe {
                        let _ = KillTimer(Some(self.hwnd), TIMER_SLIDE);
                    }
                }
                self.redraw();
            }
            WM_TIMER if wparam.0 == TIMER_CHECK => {
                if feeds::check() != Check::Checking {
                    self.layout = None;
                    unsafe {
                        let _ = KillTimer(Some(self.hwnd), TIMER_CHECK);
                    }
                }
                self.redraw();
            }
            WM_CLOSE => unsafe {
                let _ = DestroyWindow(self.hwnd);
            },
            _ => return None,
        }
        Some(LRESULT(0))
    }

    fn dip(&self, lparam: LPARAM) -> (f32, f32) {
        let x = (lparam.0 & 0xFFFF) as i16 as f32;
        let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
        (x / self.scale, y / self.scale)
    }

    /// The mouse moved: redraws only when it is over something else now.
    fn on_hover(&mut self, at: (f32, f32), down: bool) {
        if touch::from_finger() {
            return;
        }
        self.track_leave();
        let was = (under(&self.hits, self.view.ptr.at), self.view.ptr.down);
        self.view.ptr = Pointer { at: Some(at), down };
        if (under(&self.hits, self.view.ptr.at), down) != was {
            self.redraw();
        }
    }

    fn on_leave(&mut self) {
        self.tracking = false;
        let was = under(&self.hits, self.view.ptr.at);
        self.view.ptr = Pointer::default();
        if was.is_some() {
            self.redraw();
        }
    }

    /// Asks Windows for WM_MOUSELEAVE, once each time the mouse comes in.
    fn track_leave(&mut self) {
        if self.tracking {
            return;
        }
        let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: self.hwnd, dwHoverTime: 0 };
        self.tracking = unsafe { TrackMouseEvent(&mut t).is_ok() };
    }

    /// Matches the drawing surface to the client area and redraws.
    fn layout(&mut self) {
        let mut r = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut r);
        }
        let (pw, ph) = ((r.right - r.left).max(1) as f32, (r.bottom - r.top).max(1) as f32);
        if (pw, ph) != (self.view.size.0 * self.scale, self.view.size.1 * self.scale) || self.view.size.0 == 0.0 {
            if let Err(e) = self.resize(pw, ph) {
                log::debug(&format!("settings resize failed: {e}"));
                return;
            }
            self.view.size = (pw / self.scale, ph / self.scale);
            self.layout = None;
        }
        self.redraw();
    }

    fn resize(&mut self, pw: f32, ph: f32) -> Result<()> {
        self.surface = self.dev.create_surface(pw, ph)?;
        let brush = self.dev.compositor.CreateSurfaceBrushWithSurface(&self.surface)?;
        brush.SetStretch(CompositionStretch::None)?;
        brush.SetHorizontalAlignmentRatio(0.0)?;
        brush.SetVerticalAlignmentRatio(0.0)?;
        self.content.SetBrush(&brush)?;
        self.content.SetSize(Vector2 { x: pw, y: ph })
    }

    /// Slides the switch for `table`.`key` over to `on`.
    fn start_slide(&mut self, table: &'static str, key: &'static str, on: bool) {
        self.view.flip = Some((table, key, on, Instant::now()));
        unsafe {
            SetTimer(Some(self.hwnd), TIMER_SLIDE, SLIDE_FRAME_MS, None);
        }
    }

    fn redraw(&mut self) {
        let accent = self.view.cfg.active_theme().accent;
        let theme = Theme { text: WHITE, subtext: faint(0x9E), accent: Rgba(accent.0, accent.1, accent.2, 0xFF), ..Theme::default() };
        let mut hits = Vec::new();
        let surface = self.surface.clone();
        let dwrite = self.dev.dwrite.clone();
        let blur = crate::render::transparency_enabled();
        let view = &mut self.view;
        let res = draw_on(&surface, &dwrite, &self.text, &theme, self.scale, |p| {
            let layout = view.page_layout(p, &mut self.layout);
            view.scroll = view.draw_visible(p, !blur, &mut hits, layout, view.size.1);
            if self.keyboard && let Some((r, hit)) = self.focus.and_then(|f| layout.index(f)).and_then(|i| hits.get(i)) {
                let nav = matches!(hit, Hit::Nav(_));
                if !nav {
                    p.push_clip(RectF { x: SIDEBAR_W, y: TOP, w: view.size.0 - SIDEBAR_W, h: view.size.1 - TOP });
                }
                let ring = RectF { x: r.x + 1.0, y: r.y + 1.0, w: r.w - 2.0, h: r.h - 2.0 };
                p.round_rect_stroke(ring, R_CONTROL, 2.0, theme.accent);
                if !nav {
                    p.pop_clip();
                }
            }
        });
        if let Err(e) = res {
            log::debug(&format!("settings draw failed: {e}"));
        }
        self.hits = hits;
    }

    // A hidden row has no targets until it enters the viewport.
    fn show_row(&mut self, row: usize, backwards: bool) -> Option<Range<usize>> {
        let layout = self.layout.as_ref()?;
        if let Some(range) = layout.ranges.get(row)? {
            return Some(range.clone());
        }
        self.view.scroll += layout.reveal_row(row, self.view.scroll, self.view.size.1, backwards);
        self.redraw();
        self.layout.as_ref()?.ranges.get(row)?.clone()
    }

    fn tab(&mut self, backwards: bool) -> Option<Move> {
        let nav = self.view.page;
        let count = self.layout.as_ref()?.ranges.len();
        let start = match self.focus {
            None if !backwards => return Some(Move::Focus(nav)),
            Some(Focus::Row(i, _)) if i < count => {
                let range = self.show_row(i, backwards)?;
                let current = self.layout.as_ref()?.index(self.focus?);
                let next = navigate(&self.hits, nav, current, VK_TAB, backwards)?;
                if current.is_none() || matches!(next, Move::Focus(j) if range.contains(&j)) {
                    return Some(next);
                }
                i.checked_add_signed(if backwards { -1 } else { 1 })
            }
            _ if backwards => count.checked_sub(1),
            _ => Some(0),
        };
        let mut row = start;
        while let Some(i) = row.filter(|&i| i < count) {
            let range = self.show_row(i, backwards)?;
            if let Some(index) = row_stop(&self.hits, range, backwards) {
                return Some(Move::Focus(index));
            }
            row = i.checked_add_signed(if backwards { -1 } else { 1 });
        }
        Some(Move::Focus(nav))
    }

    fn on_key(&mut self, key: VIRTUAL_KEY, shift: bool) -> bool {
        let action = if key == VK_TAB {
            self.tab(shift)
        } else {
            // Reveal the neighbouring panel even if it has no cached hits yet.
            let neighbour = self.focus.and_then(|f| panel_neighbour(&self.view.pages[self.view.page].rows, f, key));
            if let Some(row) = neighbour {
                self.show_row(row, matches!(key, VK_LEFT | VK_UP)).map(|r| Move::Focus(r.start))
            } else {
                if let Some(Focus::Row(row, _)) = self.focus {
                    self.show_row(row, false);
                }
                let current = self.focus.and_then(|f| self.layout.as_ref()?.index(f));
                navigate(&self.hits, self.view.page, current, key, shift)
            }
        };
        let Some(action) = action else { return false };
        self.keyboard = true;
        let i = match action {
            Move::Focus(i) | Move::Activate(i) | Move::Adjust(i, _) => i,
        };
        self.focus = self.layout.as_ref().map(|l| l.focus(i));
        let (r, hit) = self.hits[i].clone();
        if !matches!(hit, Hit::Nav(_)) {
            self.view.scroll += reveal(r, self.view.size.1);
        }
        match (action, hit) {
            (Move::Activate(_), hit) => {
                self.activate(hit, 0.0);
                return true;
            }
            (Move::Adjust(_, direction), Hit::Slider(row, _)) => {
                if let Control::Slider { table, key, min, max, step, get, .. } = self.view.pages[self.view.page].rows[row].control {
                    let value = (get(&self.view.cfg) + direction as f32 * step).clamp(min, max);
                    self.write(table, key, &slider_toml(value, step));
                }
            }
            _ => {}
        }
        self.redraw();
        true
    }

    fn hit_at(&self, at: (f32, f32)) -> Option<Hit> {
        hit_index(&self.hits, at).map(|i| self.hits[i].1.clone())
    }

    fn on_down(&mut self, at: (f32, f32)) {
        let index = hit_index(&self.hits, at);
        self.focus = index.zip(self.layout.as_ref()).map(|(i, l)| l.focus(i));
        if let Some(i) = index {
            self.activate(self.hits[i].1.clone(), at.0);
        } else {
            self.redraw();
        }
    }

    fn activate(&mut self, hit: Hit, x: f32) {
        let removed = removal(&hit).zip(self.focus);
        match hit {
            Hit::EmptyList => {}
            Hit::Nav(i) => {
                self.layout = None;
                self.view.page = i;
                self.view.scroll = 0.0;
                self.view.apps_said = None;
                self.view.profile_said = None;
                if self.view.pages[i].rows.iter().any(|r| matches!(r.control, Control::Snippets)) {
                    self.view.snippets = read_snippets();
                }
                if self.view.pages[i].rows.iter().any(|r| matches!(r.control, Control::Profiles)) {
                    self.view.profiles = read_profiles();
                    self.view.clamp_selected_profile();
                }
                if self.view.pages[i].rows.iter().any(|r| matches!(r.control, Control::AiAdd)) {
                    // What was installed since is found too.
                    apps::look_again();
                    unsafe {
                        SetTimer(Some(self.hwnd), TIMER_APPS, CHECK_MS, None);
                    }
                }
            }
            Hit::Toggle(t, k, on) => {
                self.start_slide(t, k, on);
                self.write(t, k, &on.to_string());
            }
            Hit::Choice(t, k, v, _) => self.write(t, k, &toml_string(v)),
            Hit::Panel(name, on) => {
                let list = toggle_panel(&self.view.cfg.panels, name, on);
                if list.is_empty() {
                    // At least one tab stays.
                    self.redraw();
                    return;
                }
                self.start_slide("panels", name, on);
                self.write_all("", &[("panels", &toml_array(&list)), ("panels_version", &config::PANELS_VERSION.to_string())]);
            }
            Hit::Theme(name) => self.write("", "theme", &toml_string(&name)),
            Hit::Language(code) => self.write("general", "language", &toml_string(code)),
            Hit::Unmute(app) => {
                let list: Vec<String> = self.view.cfg.notifications.muted_apps.iter().filter(|a| **a != app).cloned().collect();
                self.write("notifications", "muted_apps", &toml_array(&list));
            }
            Hit::Unskip(app) => {
                let list: Vec<String> = self.view.cfg.clipboard.skip_apps.iter().filter(|a| **a != app).cloned().collect();
                self.write("clipboard", "skip_apps", &toml_array(&list));
            }
            Hit::OpenData => shell_open(&config::data_dir().to_string_lossy()),
            Hit::OpenConfig => shell_open(&config::config_path().to_string_lossy()),
            Hit::CheckUpdate => crate::update::check_now(),
            Hit::InstallUpdate => crate::update::ask_install(),
            Hit::Slider(i, track) => {
                unsafe {
                    SetCapture(self.hwnd);
                }
                self.view.drag = Some((i, track, 0.0));
                self.on_drag(x);
                return;
            }
            Hit::Cal(h) => self.on_calendar(h),
            Hit::Apps(h) => self.on_apps(h),
            Hit::Snippets(h) => self.on_snippets(h),
            Hit::Profiles(h) => self.on_profiles(h),
        }
        if let Some((kind, Focus::Row(row, offset))) = removed {
            // Resolve against the rebuilt list, never the old flat hit index.
            self.focus = None;
            self.redraw();
            let mut target = self.show_row(row, false)
                .and_then(|range| after_removal(&self.hits, range, kind, offset));
            if target.is_none() && kind == List::Apps
                && let Some(add) = self.view.pages[self.view.page].rows.iter().position(|r| matches!(r.control, Control::AiAdd))
                && let Some(mut range) = self.show_row(add, false)
            {
                target = range.clone().find(|&i| matches!(self.hits[i].1, Hit::Apps(AppsHit::Paste)))
                    .or_else(|| range.next());
            }
            if let Some(i) = target {
                self.focus = self.layout.as_ref().map(|l| l.focus(i));
                self.view.scroll += reveal(self.hits[i].0, self.view.size.1);
            }
        }
        self.redraw();
    }

    fn on_apps(&mut self, h: AppsHit) {
        let cfg = &self.view.cfg;
        let add = |w: &mut Self, new: config::AiApp| match apps::apps_after_adding(&w.view.cfg, new) {
            Some(list) => {
                w.write("ai", "apps", &crate::ai::apps_toml(&list));
                w.view.apps_said = None;
            }
            None => w.view.apps_said = Some(k!("It is in the AI tab already.")),
        };
        match h {
            AppsHit::Show(id, show) => {
                if let Some(list) = apps::hidden_after(cfg, id, show) {
                    self.write("ai", "hidden", &toml_array(&list));
                }
            }
            AppsHit::Remove(i) => {
                let list: Vec<config::AiApp> = cfg.ai.apps.iter().enumerate().filter(|(j, _)| *j != i).map(|(_, a)| a.clone()).collect();
                self.write("ai", "apps", &crate::ai::apps_toml(&list));
            }
            AppsHit::Add(new) => add(self, new),
            AppsHit::Paste => {
                // Only on a press: the clipboard is read once and not kept.
                let text = crate::clipboard::watch::read_text(self.hwnd).unwrap_or_default();
                match crate::ai::from_paste(&text) {
                    Some(new) => add(self, new),
                    None => self.view.apps_said = Some(k!("The clipboard has no link or program path.")),
                }
            }
            AppsHit::Player(id) => self.write("music", "player", &toml_string(&id)),
        }
    }

    fn on_calendar(&mut self, h: CalHit) {
        self.layout = None;
        match h {
            CalHit::Provider(i) => self.view.provider = i,
            CalHit::Open(i) => shell_open(PROVIDERS[i.min(PROVIDERS.len() - 1)].page),
            CalHit::Paste => {
                // Only on a press: the clipboard is read once and not kept.
                let text = crate::clipboard::watch::read_text(self.hwnd).unwrap_or_default();
                feeds::add(&text);
                unsafe {
                    SetTimer(Some(self.hwnd), TIMER_CHECK, CHECK_MS, None);
                }
            }
            CalHit::Remove(i) => feeds::remove(i),
        }
    }

    fn on_snippets(&mut self, h: SnippetsHit) {
        self.layout = None;
        match h {
            SnippetsHit::Remove(i) => {
                if i < self.view.snippets.len() {
                    self.view.snippets.remove(i);
                    let path = config::data_dir().join("snippets.json");
                    if let Err(e) = crate::search::snippets::save(&path, &self.view.snippets) {
                        log::debug(&format!("saving snippets failed: {e}"));
                    }
                }
            }
        }
    }

    fn on_profiles(&mut self, h: ProfilesHit) {
        self.layout = None;
        let save_profiles = |list: &[Profile]| {
            let path = config::data_dir().join("profiles.json");
            if let Err(e) = crate::search::profiles::save(&path, list) {
                log::debug(&format!("saving profiles failed: {e}"));
            }
        };
        match h {
            ProfilesHit::Select(i) => {
                self.view.selected_profile = i;
                self.view.clamp_selected_profile();
                self.view.profile_said = None;
            }
            ProfilesHit::RemoveProfile(i) => {
                if i < self.view.profiles.len() {
                    self.view.profiles.remove(i);
                    // Removing one before the selected profile keeps the same one selected.
                    if i < self.view.selected_profile {
                        self.view.selected_profile -= 1;
                    }
                    self.view.clamp_selected_profile();
                    self.view.profile_said = None;
                    save_profiles(&self.view.profiles);
                }
            }
            ProfilesHit::RemoveItem(pi, ii) => {
                if let Some(p) = self.view.profiles.get_mut(pi)
                    && ii < p.items.len()
                {
                    p.items.remove(ii);
                    self.view.profile_said = None;
                    save_profiles(&self.view.profiles);
                }
            }
            ProfilesHit::Paste => {
                let Some(name) = self.view.profiles.get(self.view.selected_profile).map(|p| p.name.clone()) else {
                    return;
                };
                // Only on a press: the clipboard is read once and not kept.
                let text = crate::clipboard::watch::read_text(self.hwnd).unwrap_or_default();
                let Some(item) = crate::search::profiles::item_from_paste(&text) else {
                    self.view.profile_said = Some(k!("The clipboard has no path or link."));
                    return;
                };
                match crate::search::profiles::add_item_in(&mut self.view.profiles, &name, item) {
                    AddResult::Added => {
                        self.view.profile_said = None;
                        save_profiles(&self.view.profiles);
                    }
                    AddResult::AlreadyPresent => self.view.profile_said = Some(k!("Already in this profile.")),
                    AddResult::Full => self.view.profile_said = Some(k!("This profile is full.")),
                    AddResult::NotFound | AddResult::Invalid => self.view.profile_said = Some(k!("The clipboard has no path or link.")),
                }
            }
        }
    }

    fn on_drag(&mut self, x: f32) {
        let Some((i, track, _)) = self.view.drag else { return };
        let Some((_, _, min, max, step)) = self.view.slider_of(i) else { return };
        let v = slider_value((x - track.x) / track.w, min, max, step);
        self.view.drag = Some((i, track, v));
        self.redraw();
    }

    fn on_drag_end(&mut self) {
        // Taken before letting go, which runs WM_CAPTURECHANGED at once.
        let drag = self.view.drag.take();
        unsafe {
            let _ = ReleaseCapture();
        }
        // A finger leaves nothing under it to light up.
        self.view.ptr = if touch::from_finger() { Pointer::default() } else { Pointer { down: false, ..self.view.ptr } };
        let Some((i, _, v)) = drag else { return };
        if let Some((t, k, _, _, step)) = self.view.slider_of(i) {
            self.write(t, k, &slider_toml(v, step));
        }
        self.redraw();
    }

    /// Sets one key in config.toml (the island reloads it by itself).
    fn write(&mut self, table: &str, key: &str, value: &str) {
        self.write_all(table, &[(key, value)]);
    }

    /// The title bar, in the current language.
    fn retitle(&self) {
        unsafe {
            let _ = SetWindowTextW(self.hwnd, &HSTRING::from(tr("Turanium Settings")));
        }
    }

    fn write_all(&mut self, table: &str, keys: &[(&str, &str)]) {
        match super::edit::save_keys(table, keys) {
            Ok(c) => {
                // The words change at once; the island follows when it reads the file.
                if crate::i18n::apply(&c.general.language) {
                    self.retitle();
                }
                self.view.cfg = c;
                self.layout = None;
            }
            Err(e) => log::debug(&format!("settings: {e}")),
        }
    }
}

impl View {
    /// The whole window; `backdrop` when Windows paints no glass behind it.
    fn draw_visible(&self, p: &mut Painter, backdrop: bool, hits: &mut Vec<(RectF, Hit)>, layout: &mut PageLayout, bottom: f32) -> f32 {
        let (w, h) = self.size;
        if backdrop {
            p.round_rect(RectF { x: 0.0, y: 0.0, w, h }, 0.0, SOLID);
        }
        self.draw_sidebar(p, hits);
        self.draw_page(p, RectF { x: SIDEBAR_W, y: 0.0, w: w - SIDEBAR_W, h }, hits, layout, bottom)
    }

    fn draw_sidebar(&self, p: &mut Painter, hits: &mut Vec<(RectF, Hit)>) {
        draw_brand(p);
        for (i, page) in self.pages.iter().enumerate() {
            let r = RectF { x: NAV_X, y: NAV_TOP + i as f32 * NAV_STEP, w: SIDEBAR_W - 2.0 * NAV_X, h: NAV_H };
            self.draw_nav(p, r, page, i == self.page);
            hits.push((r, Hit::Nav(i)));
        }
    }

    /// One page in the sidebar: its icon in its colour and its name, on a
    /// lighter layer with the accent's bar beside it when chosen.
    fn draw_nav(&self, p: &mut Painter, r: RectF, page: &Page, on: bool) {
        let look = self.ptr.look(r);
        let fill = match (on, look) {
            (true, Look::Pressed) | (false, Look::Hover) => 0x0A,
            (true, _) => 0x0F,
            (false, Look::Pressed) => 0x06,
            (false, Look::Idle) => 0x00,
        };
        if fill > 0 {
            p.round_rect(r, R_CONTROL, faint(fill));
        }
        if on {
            let bar = RectF { x: r.x, y: r.y + (r.h - NAV_BAR_H) / 2.0, w: NAV_BAR_W, h: NAV_BAR_H };
            p.round_rect(bar, NAV_BAR_W / 2.0, p.theme.accent);
        }
        p.icon(page.glyph, RectF { x: r.x + 14.0, w: NAV_ICON, ..r }, NAV_ICON, page.colour);
        let st = TextStyle { size: 14.0, color: WHITE, ..TextStyle::default() };
        p.text(tr(page.title), RectF { x: r.x + 44.0, w: r.w - 50.0, ..r }, &st);
    }

    fn clamp_selected_profile(&mut self) {
        self.selected_profile = self.selected_profile.min(self.profiles.len().saturating_sub(1));
    }

    fn row_height(&self, r: &Row) -> f32 {
        match r.control {
            Control::Snippets => snippets::height(self.snippets.len()),
            Control::Profiles => profiles::height(&self.profiles, self.selected_profile, self.content_w()),
            _ => row_height(r, self.content_w(), &self.cfg),
        }
    }

    /// How wide the page's cards are.
    fn content_w(&self) -> f32 {
        (self.size.0 - SIDEBAR_W - 2.0 * PAD).min(CONTENT_MAX_W)
    }

    /// The preview's height and the gap under it, on the page that has one
    /// (the one with the themes).
    fn preview_room(page: &Page) -> f32 {
        if page.rows.iter().any(|r| matches!(r.control, Control::Themes)) { PREVIEW_H + CARD_GAP } else { 0.0 }
    }

    fn row_layout(&self, p: &Painter, row: &Row) -> RowLayout {
        let full = self.content_w() - 2.0 * INSET;
        let control = self.control_w(p, row);
        let beside = full - if control > 0.0 { control + 16.0 } else { 0.0 };
        let measure = |w| description_fit(p, tr(row.desc), w);
        let can_stack = matches!(row.control, Control::Choice { .. } | Control::Slider { .. });
        let beside_fit = measure(beside);
        let below = can_stack && (beside < 180.0 || beside_fit.1 > 2);
        let (width, lines) = if below { measure(full) } else { beside_fit };
        let mut layout = RowLayout::new(self.row_height(row), width, lines, below);
        layout.label_width = if below { full } else { beside };
        if row.heading.is_some() { layout.heading = HEADING_H; }
        layout
    }

    fn page_layout<'a>(&self, p: &Painter, cache: &'a mut Option<PageLayout>) -> &'a mut PageLayout {
        let page = &self.pages[self.page];
        let picker = picker_key(&page.rows, || apps::players(&self.cfg).len(), apps::results_ready);
        let key = (self.page, self.content_w(), crate::i18n::current(), description_style().size, picker, page.rows.len());
        if cache.as_ref().is_some_and(|l| l.key != key) {
            *cache = None;
        }
        cache.get_or_insert_with(|| {
            let layouts: Vec<_> = page.rows.iter().map(|row| self.row_layout(p, row)).collect();
            let heights: Vec<_> = layouts.iter().map(|l| l.heading + l.height).collect();
            let groups = cards(&page.rows);
            let (mut ys, rows) = stack(&heights, &groups);
            for (y, layout) in ys.iter_mut().zip(&layouts) {
                *y += layout.heading;
            }
            let preview = Self::preview_room(page);
            let total = preview + rows + BOTTOM_ROOM;
            let ranges = vec![None; layouts.len()];
            PageLayout { key, layouts, groups, ys, preview, total, ranges }
        })
    }

    fn draw_page(&self, p: &mut Painter, area: RectF, hits: &mut Vec<(RectF, Hit)>, layout: &mut PageLayout, bottom: f32) -> f32 {
        let page = &self.pages[self.page];
        let (x, w) = (area.x + PAD, self.content_w());
        let scroll = self.scroll.clamp(0.0, (layout.total - (area.h - TOP)).max(0.0));
        draw_head(p, page, x, w);
        let view = RectF { x: area.x, y: TOP, w: area.w, h: area.h - TOP };
        if scroll > 0.0 {
            // A fine line where the cards slide under the title.
            widgets::hairline(p, area.x, TOP - 1.0, area.w);
        }
        p.push_clip(view);
        let mut y = TOP - scroll;
        if layout.preview > 0.0 {
            if y + PREVIEW_H > TOP {
                self.draw_preview(p, RectF { x, y, w, h: PREVIEW_H });
            }
            y += layout.preview;
        }
        layout.ranges.fill(None);
        for g in &layout.groups {
            let last = g.end - 1;
            for i in g.clone() {
                let r = RectF { x, y: y + layout.ys[i], w, h: layout.layouts[i].height };
                if let Some(title) = page.rows[i].heading {
                    if r.y - HEADING_H < bottom && r.y > TOP {
                        p.text(tr(title), RectF { y: r.y - HEADING_H, h: HEADING_H, ..r }, &TextStyle { size: 15.0, weight: 600, color: WHITE, ..TextStyle::default() });
                    }
                }
                if r.y + r.h <= TOP || r.y >= bottom {
                    continue;
                }
                // Each setting on a card of its own, a little apart.
                let c = row_card(r, i == g.start, i == last);
                widgets::card(p, c);
                if page.rows[i].control.flips() {
                    widgets::card_lit(p, c, self.ptr.look(r));
                }
                let start = hits.len();
                self.draw_row(p, r, i, layout.layouts[i], hits);
                if hits.len() == start && matches!(page.rows[i].control, Control::Muted | Control::Skipped | Control::Snippets | Control::Profiles) {
                    hits.push((r, Hit::EmptyList));
                }
                layout.ranges[i] = Some(start..hits.len());
            }
        }
        p.pop_clip();
        scroll
    }

    /// The island as it will look: closed and open, in the current theme.
    fn draw_preview(&self, p: &mut Painter, r: RectF) {
        widgets::card(p, r);
        let theme = self.cfg.active_theme();
        let isl = &self.cfg.island;
        let fill = Rgba(theme.tint.0, theme.tint.1, theme.tint.2, theme.tint.3.max(0xC0));
        let cw = isl.collapsed_w.min(r.w / 2.0 - 40.0);
        let closed = RectF { x: r.x + r.w * 0.25 - cw / 2.0, y: r.y + r.h / 2.0 - isl.collapsed_h / 2.0, w: cw, h: isl.collapsed_h };
        p.round_rect(closed, isl.radius_collapsed.min(closed.h / 2.0), fill);
        p.circle(closed.x + closed.w - 18.0, closed.y + closed.h / 2.0, 3.5, theme.accent);
        let k = (r.h - 24.0) / isl.expanded_h;
        let open = RectF { w: isl.expanded_w * k, h: isl.expanded_h * k, x: r.x + r.w * 0.72 - isl.expanded_w * k / 2.0, y: r.y + 12.0 };
        p.round_rect(open, isl.radius_expanded * k, fill);
        let st = TextStyle { size: 11.0, align: Align::Center, ..TextStyle::default() };
        p.text(&format!("{} · {} · {}", tr("Music"), tr("Tasks"), tr("Clipboard")), RectF { y: open.y + 8.0, h: 16.0, ..open }, &TextStyle { color: theme.text, ..st });
        p.progress(RectF { x: open.x + 16.0, y: open.y + open.h - 22.0, w: open.w - 32.0, h: 4.0 }, 0.4, theme.accent);
    }

    /// How wide a row's control is, so its words stop short of it.
    fn control_w(&self, p: &Painter, row: &Row) -> f32 {
        match &row.control {
            Control::Toggle { .. } | Control::Panel(_) => {
                let st = TextStyle { size: 14.0, ..TextStyle::default() };
                let words = p.text_width(tr("On"), &st).max(p.text_width(tr("Off"), &st)).ceil();
                widgets::SWITCH_W + widgets::SWITCH_WORDS_GAP + words
            }
            Control::Choice { options, .. } => widgets::segments_width(p, &labels(options)),
            Control::Slider { .. } => SLIDER_W + VALUE_W,
            _ => 0.0,
        }
    }

    /// How far on the switch for `table`.`key` is drawn, from 0 to 1: `on`,
    /// unless it was just flipped there and is still sliding.
    fn slid(&self, table: &str, key: &str, on: bool) -> f32 {
        let settled = if on { 1.0 } else { 0.0 };
        match self.flip {
            Some((t, k, to, at)) if t == table && k == key && to == on => {
                let s = widgets::slide(at.elapsed().as_millis() as u64);
                if on { s } else { 1.0 - s }
            }
            _ => settled,
        }
    }

    fn draw_row(&self, p: &mut Painter, r: RectF, i: usize, layout: RowLayout, hits: &mut Vec<(RectF, Hit)>) {
        let row = &self.pages[self.page].rows[i];
        // A switch's whole card is pressed to flip it, so the whole card lights up.
        let look = if row.control.flips() { self.ptr.look(r) } else { Look::Idle };
        self.draw_label(p, r, row, layout);
        let cy = r.y + layout.control_y;
        // Block contents have fixed offsets below their heading.
        let r = if row.control.is_block() {
            RectF { y: r.y + layout.extra, h: r.h - layout.extra, ..r }
        } else { r };
        let right = r.x + r.w - INSET;
        match &row.control {
            Control::Toggle { table, key, get } => {
                let on = get(&self.cfg);
                widgets::switch_at(p, right, cy, self.slid(table, key, on), look);
                widgets::switch_words(p, right, cy, tr(if on { "On" } else { "Off" }));
                hits.push((r, Hit::Toggle(table, key, !on)));
            }
            Control::Panel(name) => {
                let on = self.cfg.panels.iter().any(|p| p == name);
                widgets::switch_at(p, right, cy, self.slid("panels", name, on), look);
                widgets::switch_words(p, right, cy, tr(if on { "On" } else { "Off" }));
                hits.push((r, Hit::Panel(name, !on)));
            }
            Control::Choice { table, key, options, get } => {
                let names = labels(options);
                let cur = get(&self.cfg);
                let chosen = options.iter().position(|(v, _)| *v == cur);
                let x = right - widgets::segments_width(p, &names);
                let segs = widgets::segments(p, &self.ptr, x, cy, &names, chosen);
                hits.extend(segs.into_iter().zip(options.iter()).map(|(s, (v, _))| (s, Hit::Choice(table, key, v, *v == cur))));
            }
            Control::Slider { .. } => self.draw_slider(p, right, cy, i, row, hits),
            Control::Themes => self.draw_themes(p, r, hits),
            Control::Muted => {
                let hint = tr("None. Use the bell-off button on a notification to mute its app.");
                self.draw_chips(p, r, &self.cfg.notifications.muted_apps, hint, Hit::Unmute, hits);
            }
            Control::Skipped => {
                let hint = tr("None. Use the button on a clipboard item to skip its app.");
                self.draw_chips(p, r, &self.cfg.clipboard.skip_apps, hint, Hit::Unskip, hits);
            }
            Control::DataFolder => draw_data(p, &self.ptr, r, hits),
            Control::Updates => draw_updates(p, &self.ptr, r, &crate::update::status(), hits),
            Control::Language => self.draw_languages(p, r, hits),
            Control::Calendars => {
                let mut cal = Vec::new();
                calendars::draw(p, &self.ptr, r, self.provider, &mut cal);
                hits.extend(cal.into_iter().map(|(r, h)| (r, Hit::Cal(h))));
            }
            Control::AiAssistants | Control::AiAdd | Control::Player => {
                let mut got = Vec::new();
                match row.control {
                    Control::AiAssistants => apps::draw_assistants(p, &self.ptr, r, &self.cfg, &mut got),
                    Control::AiAdd => apps::draw_add(p, &self.ptr, r, &self.cfg, self.apps_said.map(tr), &mut got),
                    _ => apps::draw_player(p, &self.ptr, r, &self.cfg, &mut got),
                }
                hits.extend(got.into_iter().map(|(r, h)| (r, Hit::Apps(h))));
            }
            Control::Snippets => {
                let mut got = Vec::new();
                snippets::draw(p, &self.ptr, r, &self.snippets, &mut got);
                hits.extend(got.into_iter().map(|(r, h)| (r, Hit::Snippets(h))));
            }
            Control::Profiles => {
                let mut got = Vec::new();
                profiles::draw(p, &self.ptr, r, &self.profiles, self.selected_profile, self.profile_said.map(tr), &mut got);
                hits.extend(got.into_iter().map(|(r, h)| (r, Hit::Profiles(h))));
            }
        }
    }

    /// The row's name, and what it does under it; a block's sit at its top.
    fn draw_label(&self, p: &mut Painter, r: RectF, row: &Row, layout: RowLayout) {
        let w = layout.label_width;
        let has_desc = !row.desc.is_empty();
        let top = if row.control.is_block() || has_desc || layout.below { r.y + 12.0 } else { r.y + (r.h - 20.0) / 2.0 };
        let label = TextStyle { size: 14.0, color: WHITE, ..TextStyle::default() };
        p.text(tr(row.label), RectF { x: r.x + INSET, y: top, w, h: 20.0 }, &label);
        if has_desc {
            let desc = RectF { x: r.x + INSET, y: top + 21.0, w: layout.width, h: 18.0 + layout.extra };
            p.text(tr(row.desc), desc, &description_style());
        }
    }

    fn draw_slider(&self, p: &mut Painter, right: f32, cy: f32, i: usize, row: &Row, hits: &mut Vec<(RectF, Hit)>) {
        let Control::Slider { min, max, step, unit, get, .. } = &row.control else { return };
        let dragged = matches!(self.drag, Some((di, _, _)) if di == i);
        let v = match self.drag {
            Some((di, _, dv)) if di == i => dv,
            _ => get(&self.cfg),
        };
        let track = RectF { x: right - SLIDER_W, y: cy - 10.0, w: SLIDER_W, h: 20.0 };
        let hit = RectF { x: track.x - 10.0, y: cy - 14.0, w: track.w + 20.0, h: 28.0 };
        let look = if dragged { Look::Pressed } else { self.ptr.look(hit) };
        widgets::slider(p, track, (v - min) / (max - min), look);
        let st = TextStyle { size: 12.0, color: faint(0xC8), align: Align::Right, mono: true, ..TextStyle::default() };
        p.text(&format!("{}{unit}", slider_toml(v, *step)), RectF { x: track.x - VALUE_W, y: cy - 9.0, w: VALUE_W - 16.0, h: 18.0 }, &st);
        hits.push((hit, Hit::Slider(i, track)));
    }

    fn draw_themes(&self, p: &mut Painter, r: RectF, hits: &mut Vec<(RectF, Hit)>) {
        let in_row = themes_in_row(r.w);
        for (i, name) in self.cfg.theme_names().into_iter().enumerate() {
            let Some(t) = self.cfg.themes.get(name) else { continue };
            let x = r.x + INSET + (i % in_row) as f32 * (SWATCH_W + SWATCH_GAP);
            let card = RectF { x, y: r.y + 60.0 + (i / in_row) as f32 * SWATCH_STEP, w: SWATCH_W, h: 62.0 };
            let look = self.ptr.look(card);
            let ring = RectF { x: card.x - 3.5, y: card.y - 3.5, w: card.w + 7.0, h: card.h + 7.0 };
            if *name == self.cfg.theme {
                p.round_rect_stroke(ring, R_CARD + 2.0, 2.0, p.theme.accent);
            } else if look != Look::Idle {
                p.round_rect_stroke(ring, R_CARD + 2.0, 1.5, lit(0x40, look));
            }
            let fill = Rgba(t.tint.0, t.tint.1, t.tint.2, t.tint.3.max(0xD0));
            p.round_rect(card, R_CARD - 1.0, fill);
            p.sheen(card, R_CARD - 1.0, WHITE, 0x14);
            p.round_rect_stroke(card, R_CARD - 1.0, 1.0, faint(0x18));
            p.round_rect(RectF { x: card.x + 14.0, y: card.y + 14.0, w: 44.0, h: 10.0 }, 5.0, Rgba(t.text.0, t.text.1, t.text.2, 0xE0));
            p.circle(card.x + card.w - 18.0, card.y + 19.0, 5.0, t.accent);
            let st = TextStyle { size: 12.0, weight: 600, color: t.text, ..TextStyle::default() };
            p.text(&theme_name(name), RectF { x: card.x + 14.0, y: card.y + 34.0, w: card.w - 20.0, h: 18.0 }, &st);
            if look == Look::Pressed {
                p.round_rect(card, R_CARD - 1.0, Rgba(0, 0, 0, 0x30));
            }
            hits.push((card, Hit::Theme(name.to_string())));
        }
    }

    /// Every language as a chip; "Same as Windows" says which one that is.
    fn draw_languages(&self, p: &mut Painter, r: RectF, hits: &mut Vec<(RectF, Hit)>) {
        let in_row = languages_in_row(r.w);
        // The chips share the card's width.
        let w = (r.w - 2.0 * INSET - (in_row - 1) as f32 * LANG_GAP) / in_row as f32;
        let chosen = chosen_language(&self.cfg.general.language);
        for (i, (code, name)) in languages().into_iter().enumerate() {
            let x = r.x + INSET + (i % in_row) as f32 * (w + LANG_GAP);
            let chip = RectF { x, y: r.y + LANG_TOP + (i / in_row) as f32 * LANG_STEP, w, h: LANG_H };
            let system = code == crate::i18n::SYSTEM;
            let sub = system.then(|| crate::i18n::windows_lang().native_name());
            widgets::chip(p, &self.ptr, chip, if system { tr(name) } else { name }, sub, code == chosen);
            hits.push((chip, Hit::Language(code)));
        }
    }

    /// A list of apps as chips, each with × to take it off; `hint` when empty.
    fn draw_chips(&self, p: &mut Painter, r: RectF, list: &[String], hint: &str, off: fn(String) -> Hit, hits: &mut Vec<(RectF, Hit)>) {
        let mut y = r.y + 58.0;
        if list.is_empty() {
            let st = TextStyle { size: 12.0, color: faint(0x80), ..TextStyle::default() };
            p.text(hint, RectF { x: r.x + INSET, y, w: r.w - 2.0 * INSET, h: 20.0 }, &st);
            return;
        }
        let st = TextStyle { size: 12.0, color: WHITE, ..TextStyle::default() };
        let max_x = r.x + r.w - INSET;
        let max_w = (r.w - 2.0 * INSET).max(60.0);
        let mut x = r.x + INSET;
        for app in list {
            let w = (p.text_width(app, &st).ceil() + 40.0).min(max_w);
            if x > r.x + INSET && x + w > max_x {
                x = r.x + INSET;
                y += 36.0;
            }
            if y + 28.0 > r.y + r.h {
                break;
            }
            let chip = RectF { x, y, w, h: 28.0 };
            p.round_rect(chip, R_CONTROL, faint(0x14));
            p.round_rect_stroke(chip, R_CONTROL, 1.0, faint(0x14));
            p.text(app, RectF { x: chip.x + 12.0, w: (chip.w - 34.0).max(0.0), ..chip }, &st);
            let x_btn = RectF { x: chip.x + chip.w - 26.0, w: 24.0, ..chip };
            widgets::cross(p, &self.ptr, x_btn, 9.0);
            hits.push((x_btn, off(app.clone())));
            x += w + 8.0;
        }
    }

    fn slider_of(&self, i: usize) -> Option<(&'static str, &'static str, f32, f32, f32)> {
        match self.pages[self.page].rows.get(i)?.control {
            Control::Slider { table, key, min, max, step, .. } => Some((table, key, min, max, step)),
            _ => None,
        }
    }
}

/// The app's name over "Settings", beside its mark.
fn draw_brand(p: &mut Painter) {
    // The icon's mark, centred on the two lines of text beside it.
    super::brand::draw(p, 20.0, 27.0, 26.0);
    let title = TextStyle { size: 14.0, weight: 600, color: WHITE, ..TextStyle::default() };
    p.text("Turanium", RectF { x: 56.0, y: 22.0, w: 160.0, h: 20.0 }, &title);
    let sub = TextStyle { size: 12.0, color: faint(0xA8), ..TextStyle::default() };
    p.text(tr("Settings"), RectF { x: 56.0, y: 41.0, w: 160.0, h: 16.0 }, &sub);
}

/// The page's title, large as Windows' Settings has it, with its one line under it.
fn draw_head(p: &mut Painter, page: &Page, x: f32, w: f32) {
    let title = TextStyle { size: 28.0, weight: 600, color: WHITE, ..TextStyle::default() };
    p.text(tr(page.title), RectF { x, y: TITLE_Y, w, h: 38.0 }, &title);
    let sub = TextStyle { size: 13.0, color: faint(0xA8), ..TextStyle::default() };
    p.text(tr(page.subtitle), RectF { x, y: SUBTITLE_Y, w, h: 20.0 }, &sub);
}

const HEADING_H: f32 = 32.0;
/// Between two settings' cards in a group.
const ROW_GAP: f32 = 4.0;

/// A row's card: its rect, a little in from the next row on each side it has one.
fn row_card(r: RectF, first: bool, last: bool) -> RectF {
    let top = if first { 0.0 } else { ROW_GAP / 2.0 };
    let bottom = if last { 0.0 } else { ROW_GAP / 2.0 };
    RectF { y: r.y + top, h: r.h - top - bottom, ..r }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Focus {
    Nav(usize),
    Row(usize, usize),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum PickerKey {
    Players(usize),
    AssistantsReady(bool),
}

// Only read the list on its own page. A new scan or config change already clears the cache.
fn picker_key(rows: &[Row], players: impl FnOnce() -> usize, ready: impl FnOnce() -> bool) -> Option<PickerKey> {
    for row in rows {
        match row.control {
            Control::Player => return Some(PickerKey::Players(players())),
            Control::AiAdd => return Some(PickerKey::AssistantsReady(ready())),
            _ => {}
        }
    }
    None
}

struct PageLayout {
    key: (usize, f32, crate::i18n::Lang, f32, Option<PickerKey>, usize),
    layouts: Vec<RowLayout>,
    groups: Vec<Range<usize>>,
    ys: Vec<f32>,
    preview: f32,
    total: f32,
    // None means offscreen. A visible row can have zero controls.
    ranges: Vec<Option<Range<usize>>>,
}

impl PageLayout {
    fn reveal_row(&self, row: usize, scroll: f32, bottom: f32, backwards: bool) -> f32 {
        let heading = self.layouts[row].heading;
        let height = self.layouts[row].height + heading;
        let room = bottom - TOP;
        let y = TOP + self.preview + self.ys[row] - heading - scroll;
        // Enter a tall block at the end we came from.
        let edge = if backwards { (height - room).max(0.0) } else { 0.0 };
        reveal(RectF { y: y + edge, h: height.min(room), ..RectF::default() }, bottom)
    }

    fn focus(&self, index: usize) -> Focus {
        for (row, range) in self.ranges.iter().enumerate() {
            if let Some(r) = range && r.contains(&index) {
                return Focus::Row(row, index - r.start);
            }
        }
        Focus::Nav(index)
    }

    fn index(&self, focus: Focus) -> Option<usize> {
        match focus {
            Focus::Nav(i) => Some(i),
            Focus::Row(row, offset) => self.ranges.get(row)?.clone()?.nth(offset),
        }
    }
}

#[derive(Clone, Copy)]
struct RowLayout {
    label_width: f32,
    heading: f32,
    width: f32,
    height: f32,
    extra: f32,
    below: bool,
    control_y: f32,
}

impl RowLayout {
    fn new(base: f32, width: f32, lines: u32, below: bool) -> Self {
        let extra = lines.saturating_sub(1) as f32 * 18.0;
        let height = base + extra + if below { 42.0 } else { 0.0 };
        let control_y = if below { height - 29.0 } else { height / 2.0 };
        Self { label_width: width, heading: 0.0, width, height, extra, below, control_y }
    }
}

// Retry once during layout only. Never add a line to fix a short ending.
fn description_fit(p: &Painter, text: &str, w: f32) -> (f32, u32) {
    use windows::Win32::Graphics::DirectWrite::{DWRITE_LINE_METRICS, DWRITE_TEXT_METRICS};
    if text.is_empty() || w <= 0.0 { return (w, 0) }
    let style = description_style();
    let measure = |width| {
        let layout = p.lines(text, width, &style)?;
        let mut metrics = DWRITE_TEXT_METRICS::default();
        unsafe { layout.GetMetrics(&mut metrics).ok()? };
        let mut lines = [DWRITE_LINE_METRICS::default(); 8];
        let mut n = 0;
        let short = metrics.lineCount > 1 && metrics.lineCount <= lines.len() as u32
            && unsafe { layout.GetLineMetrics(Some(&mut lines), &mut n) }.is_ok()
            && n > 0 && lines[n as usize - 1].length <= 2;
        Some((metrics.lineCount.max(1), short))
    };
    let (count, short) = measure(w).unwrap_or((1, false));
    let narrower = w - 2.0 * style.size;
    if short && narrower > 0.0 && measure(narrower) == Some((count, false)) {
        return (narrower, count);
    }
    (w, count)
}

fn description_style() -> TextStyle {
    TextStyle { size: 12.0, color: faint(0xA8), ellipsis: false, ..TextStyle::default() }
}

/// A row: without a description, and with one.
const ROW_H: f32 = 50.0;
const ROW_DESC_H: f32 = 64.0;

/// A slider's track, and the room for its value to its left.
const SLIDER_W: f32 = 220.0;
const VALUE_W: f32 = 80.0;

/// Theme cards.
const SWATCH_W: f32 = 104.0;
const SWATCH_GAP: f32 = 14.0;
const SWATCH_STEP: f32 = 76.0;

/// Language chips: from the row's top to the first, their least width and
/// their height, and the step from one line of them to the next.
const LANG_TOP: f32 = 60.0;
const LANG_W: f32 = 130.0;
const LANG_H: f32 = 42.0;
const LANG_GAP: f32 = 10.0;
const LANG_STEP: f32 = LANG_H + LANG_GAP;

fn languages_in_row(w: f32) -> usize {
    ((w - 2.0 * INSET + LANG_GAP) / (LANG_W + LANG_GAP)).max(1.0) as usize
}

/// The language row's height in a card this wide.
fn language_height(w: f32) -> f32 {
    LANG_TOP + languages().len().div_ceil(languages_in_row(w)) as f32 * LANG_STEP - LANG_GAP + 20.0
}

/// Height of a muted/skipped apps chip card, growing as chips wrap across lines.
fn chips_height(list: &[String], w: f32) -> f32 {
    if list.is_empty() {
        return 100.0;
    }
    let avail = (w - 2.0 * INSET).max(120.0);
    let mut rows = 1usize;
    let mut x = 0.0f32;
    for app in list {
        // Conservative width estimate (~7.5 DIP/char + 40 DIP padding) so wrapped chips never clip.
        let cw = (app.chars().count() as f32 * 7.5 + 40.0).min(avail);
        if x > 0.0 && x + cw > avail {
            rows += 1;
            x = 0.0;
        }
        x += cw + 8.0;
    }
    58.0 + rows as f32 * 36.0 + 6.0
}

/// How many fit side by side in a row this wide.
fn themes_in_row(w: f32) -> usize {
    ((w - 2.0 * INSET + SWATCH_GAP) / (SWATCH_W + SWATCH_GAP)).max(1.0) as usize
}

fn row_height(r: &Row, w: f32, cfg: &Config) -> f32 {
    match r.control {
        Control::Themes => 66.0 + cfg.themes.len().div_ceil(themes_in_row(w)) as f32 * SWATCH_STEP,
        Control::AiAssistants => apps::assistants_height(cfg, w),
        Control::AiAdd => apps::add_height(cfg, w),
        Control::Player => apps::player_height(cfg, w),
        Control::Muted => chips_height(&cfg.notifications.muted_apps, w),
        Control::Skipped => chips_height(&cfg.clipboard.skip_apps, w),
        Control::DataFolder => 150.0,
        Control::Updates => if crate::update::ENABLED { 112.0 } else { 76.0 },
        Control::Calendars => calendars::height(feeds::feeds().len()),
        Control::Language => language_height(w),
        _ if r.desc.is_empty() => ROW_H,
        _ => ROW_DESC_H,
    }
}

/// The words of a choice's options, in the current language.
fn labels(options: &[(&'static str, &'static str)]) -> Vec<&'static str> {
    options.iter().map(|(_, l)| tr(l)).collect()
}

/// With Windows' transparency off there is no acrylic: paint a deep
/// background with soft colour glows so the frosted cards still read as glass.
pub fn aurora(p: &mut Painter, w: f32, h: f32) {
    p.round_rect(RectF { x: 0.0, y: 0.0, w, h }, 0.0, Rgba(0x0E, 0x0E, 0x14, 0xFF));
    let a = p.theme.accent;
    for (cx, cy, r, c) in [
        (w * 0.85, h * 0.10, h * 0.70, Rgba(a.0, a.1, a.2, 0x40)),
        (w * 0.30, h * 1.00, h * 0.80, Rgba(0x8A, 0x3F, 0xFC, 0x55)),
        (w * 0.02, h * 0.15, h * 0.45, Rgba(0xFF, 0x3D, 0x9A, 0x38)),
    ] {
        p.glow(cx, cy, r, c);
    }
}

fn draw_data(p: &mut Painter, ptr: &Pointer, r: RectF, hits: &mut Vec<(RectF, Hit)>) {
    let mono = TextStyle { size: 12.0, color: faint(0xD8), mono: true, ..TextStyle::default() };
    let dir = config::data_dir();
    p.text(&dir.to_string_lossy(), RectF { x: r.x + INSET, y: r.y + 58.0, w: r.w - 2.0 * INSET, h: 18.0 }, &mono);
    draw_buttons(p, ptr, r.x + INSET, r.y + 86.0, [(tr("Open data folder"), Hit::OpenData), (tr("Open config file"), Hit::OpenConfig)], hits);
    let ident = if crate::notifications::listener::has_package_identity() {
        tr("Notifications: set up")
    } else if crate::setup::identity::ENABLED {
        tr("Notifications: not set up yet: see the Notifications tab")
    } else {
        tr("Notifications need a package identity, which this build doesn't have.")
    };
    let st = TextStyle { size: 11.5, color: faint(0x88), ..TextStyle::default() };
    p.text(ident, RectF { x: r.x + INSET, y: r.y + 124.0, w: r.w - 2.0 * INSET, h: 18.0 }, &st);
}

fn draw_buttons<const N: usize>(p: &mut Painter, ptr: &Pointer, mut x: f32, y: f32, all: [(&str, Hit); N], hits: &mut Vec<(RectF, Hit)>) {
    for (label, hit) in all {
        let b = widgets::button(p, ptr, x, y, label);
        hits.push((b, hit));
        x += b.w + 10.0;
    }
}

/// Where things stand (if there is anything to say), and what the button is for.
fn update_words(s: &Status) -> (Option<String>, &'static str, Hit) {
    let check = |words: &str| ((!words.is_empty()).then(|| words.to_string()), tr("Check for updates"), Hit::CheckUpdate);
    match s {
        Status::Unknown if crate::store::STORE => check(tr("Updates come from the Microsoft Store")),
        Status::Unknown => check(""),
        Status::Looking => check(tr("Looking…")),
        Status::Latest => check(tr("This is the newest")),
        Status::Trouble => check(tr("GitHub couldn't be asked")),
        Status::Ready(o) => (Some(trf("{} is ready", &[&o.version])), tr("Install and restart"), Hit::InstallUpdate),
    }
}

fn draw_updates(p: &mut Painter, ptr: &Pointer, r: RectF, status: &Status, hits: &mut Vec<(RectF, Hit)>) {
    let (words, label, hit) = update_words(status);
    let st = TextStyle { size: 12.0, color: faint(0xD8), ..TextStyle::default() };
    let version = trf("Version {}", &[&env!("CARGO_PKG_VERSION")]);
    let line = match words {
        Some(w) => format!("{version} · {w}"),
        None => version,
    };
    p.text(&line, RectF { x: r.x + INSET, y: r.y + 40.0, w: r.w - 2.0 * INSET, h: 18.0 }, &st);
    if crate::update::ENABLED {
        draw_buttons(p, ptr, r.x + INSET, r.y + 68.0, [(label, hit)], hits);
    }
}

/// What a theme card says: the built-in ones in the current language,
/// one of the user's own as it is named.
fn theme_name(name: &str) -> String {
    let builtin = match name {
        config::WALLPAPER_THEME => k!("Wallpaper"),
        "glass" => k!("Glass"),
        "mono" => k!("Mono"),
        "black" => k!("Black"),
        "graphite" => k!("Graphite"),
        "light" => k!("Light"),
        "ocean" => k!("Ocean"),
        "forest" => k!("Forest"),
        "sunset" => k!("Sunset"),
        "rose" => k!("Rose"),
        "violet" => k!("Violet"),
        _ => return capitalise(name),
    };
    tr(builtin).to_string()
}

fn capitalise(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

fn read_config() -> Config {
    let text = std::fs::read_to_string(config::config_path()).unwrap_or_default();
    config::parse(&text).unwrap_or_default()
}

fn read_snippets() -> Vec<Snippet> {
    crate::search::snippets::load(&config::data_dir().join("snippets.json"))
}

fn read_profiles() -> Vec<Profile> {
    crate::search::profiles::load(&config::data_dir().join("profiles.json"))
}

fn shell_open(path: &str) {
    unsafe {
        ShellExecuteW(None, w!("open"), &HSTRING::from(path), None, None, SW_SHOWNORMAL);
    }
}

/// Where each row starts below the top of the page's content, and how tall
/// it all is: the rows of a card touch, and cards stand `CARD_GAP` apart.
fn stack(heights: &[f32], cards: &[Range<usize>]) -> (Vec<f32>, f32) {
    let mut ys = vec![0.0; heights.len()];
    let mut y = 0.0;
    for (k, card) in cards.iter().enumerate() {
        if k > 0 {
            y += CARD_GAP;
        }
        for i in card.clone() {
            ys[i] = y;
            y += heights[i];
        }
    }
    (ys, y)
}

/// The place of the topmost thing under the pointer, if any.
fn under(hits: &[(RectF, Hit)], at: Option<(f32, f32)>) -> Option<RectF> {
    hit_index(hits, at?).map(|i| hits[i].0)
}

fn hit_index(hits: &[(RectF, Hit)], (x, y): (f32, f32)) -> Option<usize> {
    hits.iter().rposition(|(r, hit)| !matches!(hit, Hit::EmptyList) && (matches!(hit, Hit::Nav(_)) || y >= TOP) && r.contains(x, y))
}

fn reveal(r: RectF, bottom: f32) -> f32 {
    if r.y < TOP { r.y - TOP } else { (r.y + r.h - bottom).max(0.0) }
}

#[derive(Debug, PartialEq)]
enum KeyAction {
    Pass,
    Ignore,
    Hide,
    Navigate,
}

fn key_action(key: VIRTUAL_KEY, ctrl: bool, lparam: isize, keyboard: bool) -> KeyAction {
    match key {
        _ if ctrl => KeyAction::Pass,
        VK_ESCAPE if keyboard => KeyAction::Hide,
        VK_SPACE | VK_RETURN if lparam & (1 << 30) != 0 => KeyAction::Ignore,
        VK_SPACE | VK_RETURN | VK_TAB | VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN => KeyAction::Navigate,
        _ => KeyAction::Pass,
    }
}

#[derive(Debug, PartialEq)]
enum Move {
    Focus(usize),
    Activate(usize),
    Adjust(usize, i8),
}

#[derive(Clone, Copy, PartialEq)]
enum List { Apps, Calendars, Profiles, Items, Snippets, Muted, Skipped }

fn removal(hit: &Hit) -> Option<List> {
    Some(match hit {
        Hit::Apps(AppsHit::Remove(_)) => List::Apps,
        Hit::Cal(CalHit::Remove(_)) => List::Calendars,
        Hit::Profiles(ProfilesHit::RemoveProfile(_)) => List::Profiles,
        Hit::Profiles(ProfilesHit::RemoveItem(..)) => List::Items,
        Hit::Snippets(_) => List::Snippets,
        Hit::Unmute(_) => List::Muted,
        Hit::Unskip(_) => List::Skipped,
        _ => return None,
    })
}

fn after_removal(hits: &[(RectF, Hit)], range: Range<usize>, kind: List, offset: usize) -> Option<usize> {
    let old = range.start + offset;
    let mut last = None;
    let mut fallback = None;
    for i in range {
        let h = &hits[i].1;
        if matches!(h, Hit::EmptyList | Hit::Cal(CalHit::Paste) | Hit::Profiles(ProfilesHit::Paste)) {
            fallback = Some(i);
        }
        if removal(h) == Some(kind) {
            // Focus the profile itself, not its adjacent delete button.
            last = Some(if kind == List::Profiles { i.saturating_sub(1) } else { i });
            if i >= old { break }
        }
    }
    last.or(fallback)
}

fn panel_neighbour(rows: &[Row], focus: Focus, key: VIRTUAL_KEY) -> Option<usize> {
    let Focus::Row(row, _) = focus else { return None };
    let next = match key {
        VK_LEFT | VK_UP => row.checked_sub(1)?,
        VK_RIGHT | VK_DOWN => row.checked_add(1)?,
        _ => return None,
    };
    (matches!(rows.get(row)?.control, Control::Panel(_)) && matches!(rows.get(next)?.control, Control::Panel(_))).then_some(next)
}

fn same_picker(a: &Hit, b: &Hit) -> bool {
    matches!((a, b),
        (Hit::Theme(_), Hit::Theme(_)) | (Hit::Language(_), Hit::Language(_))
        | (Hit::Panel(..), Hit::Panel(..)) | (Hit::Unmute(_), Hit::Unmute(_)) | (Hit::Unskip(_), Hit::Unskip(_))
        | (Hit::Apps(AppsHit::Show(..)), Hit::Apps(AppsHit::Show(..)))
        | (Hit::Apps(AppsHit::Player(_)), Hit::Apps(AppsHit::Player(_)))
        | (Hit::Apps(AppsHit::Add(_)), Hit::Apps(AppsHit::Add(_)))
        | (Hit::Apps(AppsHit::Remove(_)), Hit::Apps(AppsHit::Remove(_)))
        | (Hit::Cal(CalHit::Provider(_)), Hit::Cal(CalHit::Provider(_)))
        | (Hit::Profiles(ProfilesHit::Select(_)), Hit::Profiles(ProfilesHit::Select(_))))
}

fn same_choice(a: &Hit, b: &Hit) -> bool {
    matches!((a, b), (Hit::Choice(t, k, ..), Hit::Choice(u, l, ..)) if t == u && k == l)
}

fn row_stop(hits: &[(RectF, Hit)], mut range: Range<usize>, backwards: bool) -> Option<usize> {
    if range.is_empty() {
        return None;
    }
    let first = range.start;
    if matches!(hits[first].1, Hit::Choice(..)) {
        return Some(range.find(|&i| matches!(hits[i].1, Hit::Choice(_, _, _, true))).unwrap_or(first));
    }
    if backwards { range.next_back() } else { range.next() }
}

// The sidebar and each segmented choice contribute one Tab stop.
fn navigate(hits: &[(RectF, Hit)], page: usize, focus: Option<usize>, key: VIRTUAL_KEY, shift: bool) -> Option<Move> {
    let nav = hits.iter().position(|(_, h)| matches!(h, Hit::Nav(i) if *i == page))?;
    let current = focus.filter(|&i| i < hits.len());
    if key == VK_TAB {
        let mut stops = vec![nav];
        let mut i = 0;
        while i < hits.len() {
            let first = &hits[i].1;
            if !matches!(first, Hit::Nav(_)) {
                let start = i;
                while i + 1 < hits.len() && same_choice(first, &hits[i + 1].1) {
                    i += 1;
                }
                stops.push(row_stop(hits, start..i + 1, false)?);
            }
            i += 1;
        }
        let pos = current.and_then(|i| stops.iter().position(|&j| i == j || same_choice(&hits[i].1, &hits[j].1)));
        let n = stops.len();
        let next = match (pos, shift) {
            (None, false) => 0,
            (None, true) => n - 1,
            (Some(k), true) => (k + n - 1) % n,
            (Some(k), false) => (k + 1) % n,
        };
        return Some(Move::Focus(stops[next]));
    }
    let i = current?;
    let hit = &hits[i].1;
    let dir = match key {
        VK_SPACE | VK_RETURN if !matches!(hit, Hit::Slider(..)) => return Some(Move::Activate(i)),
        VK_LEFT | VK_UP => -1,
        VK_RIGHT | VK_DOWN => 1,
        _ => return None,
    };
    // Profile chips alternate with their remove buttons.
    let step = if matches!(hit, Hit::Profiles(ProfilesHit::Select(_))) { 2 } else { 1 };
    let j = i.saturating_add_signed(dir * step);
    let next = hits.get(j).map(|(_, h)| h);
    match hit {
        Hit::Nav(_) if matches!(key, VK_UP | VK_DOWN) && j != i && matches!(next, Some(Hit::Nav(_))) => Some(Move::Activate(j)),
        Hit::Choice(..) if j != i && next.is_some_and(|h| same_choice(hit, h)) => Some(Move::Activate(j)),
        _ if next.is_some_and(|h| same_picker(hit, h)) => Some(Move::Focus(j)),
        Hit::Slider(..) => Some(Move::Adjust(i, if key == VK_UP { 1 } else if key == VK_DOWN { -1 } else { dir as i8 })),
        _ => Some(Move::Focus(i)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The window at its first size, less the title bar.
    const W: f32 = START_W;
    const H: f32 = START_H - 32.0;

    impl View {
        // The geometry checks inspect the whole document, including rows below the shot.
        fn draw(&self, p: &mut Painter, backdrop: bool, hits: &mut Vec<(RectF, Hit)>) -> f32 {
            let mut cache = None;
            let layout = self.page_layout(p, &mut cache);
            self.draw_visible(p, backdrop, hits, layout, f32::INFINITY)
        }
    }

    #[test]
    fn music_measures_again_only_when_the_player_count_changes() {
        let pages = pages();
        let rows = &pages.iter().find(|p| p.title == "Music").unwrap().rows;
        let key = |n| picker_key(rows, || n, || panic!("read the AI list"));
        assert_eq!(key(2), key(2));
        assert_ne!(key(0), key(1));
        assert_ne!(key(2), key(3));
    }

    #[test]
    fn the_ai_page_measures_again_as_soon_as_the_scan_publishes_its_list() {
        let pages = pages();
        let rows = &pages.iter().find(|p| p.title == "AI").unwrap().rows;
        let key = |ready| picker_key(rows, || panic!("read the players"), || ready);
        assert_eq!(key(false), key(false));
        assert_ne!(key(false), key(true));
        assert_eq!(key(true), key(true));
    }

    #[test]
    fn arrows_move_between_chips_without_performing_the_action() {
        let r = RectF::default();
        let page = pages().into_iter().find(|p| p.title == "Tabs").unwrap();
        assert_eq!(panel_neighbour(&page.rows, Focus::Row(0, 0), VK_DOWN), Some(1));
        assert_eq!(panel_neighbour(&page.rows, Focus::Row(0, 0), VK_UP), None);
        for (a, b) in [
            (Hit::Theme("a".into()), Hit::Theme("b".into())),
            (Hit::Language("tr"), Hit::Language("de")),
            (Hit::Panel("ai", false), Hit::Panel("music", true)),
            (Hit::Unmute("a".into()), Hit::Unmute("b".into())),
            (Hit::Apps(AppsHit::Player("a".into())), Hit::Apps(AppsHit::Player("b".into()))),
        ] {
            let hits = [(r, Hit::Nav(0)), (r, a), (r, b), (r, Hit::OpenData)];
            assert_eq!(navigate(&hits, 0, Some(1), VK_DOWN, false), Some(Move::Focus(2)));
            assert_eq!(navigate(&hits, 0, Some(2), VK_LEFT, false), Some(Move::Focus(1)));
            assert_eq!(navigate(&hits, 0, Some(2), VK_RIGHT, false), Some(Move::Focus(2)));
        }
    }

    #[test]
    fn removal_prefers_the_next_item_then_the_last_then_the_add_button() {
        let r = RectF::default();
        let hits = [(r, Hit::Cal(CalHit::Paste)), (r, Hit::Cal(CalHit::Remove(0))), (r, Hit::Cal(CalHit::Remove(1)))];
        assert_eq!(after_removal(&hits, 0..3, List::Calendars, 1), Some(1));
        assert_eq!(after_removal(&hits, 0..3, List::Calendars, 3), Some(2));
        assert_eq!(after_removal(&hits, 0..1, List::Calendars, 1), Some(0));
        assert_eq!(after_removal(&[(r, Hit::EmptyList)], 0..1, List::Snippets, 0), Some(0));
        let profiles = [(r, Hit::Profiles(ProfilesHit::Select(0))), (r, Hit::Profiles(ProfilesHit::RemoveProfile(0)))];
        assert_eq!(after_removal(&profiles, 0..2, List::Profiles, 1), Some(0));
        assert_eq!(after_removal(&profiles, 0..2, List::Apps, 1), None);
    }

    #[test]
    fn a_two_character_tail_borrows_space_without_adding_a_line() {
        crate::ui::painter::shot::take("settings-tail", 340, 80, |p| {
            let prefix = "設定画面設定画面設定画面設定画面";
            let w = p.text_width(prefix, &description_style()).ceil() + 1.0;
            let (adjusted, count) = description_fit(p, &format!("{prefix}す。"), w);
            assert_eq!(count, 2);
            assert!(adjusted < w);
            assert_eq!(description_fit(p, prefix, w), (w, 1));
        });
    }

    #[test]
    fn holding_a_key_repeats_steps_but_never_activates_twice() {
        for key in [VK_RETURN, VK_SPACE] {
            assert_eq!(key_action(key, false, 1, true), KeyAction::Navigate);
            assert_eq!(key_action(key, false, (1 << 30) | 1, true), KeyAction::Ignore);
        }
        for key in [VK_LEFT, VK_RIGHT, VK_UP, VK_DOWN] {
            assert_eq!(key_action(key, false, 1 << 30, true), KeyAction::Navigate);
        }
    }

    #[test]
    fn control_shortcuts_pass_through_and_escape_only_hides_a_visible_ring() {
        for key in [VK_TAB, VK_SPACE, VK_RETURN, VK_LEFT, VK_RIGHT, VK_UP, VK_DOWN, VK_ESCAPE] {
            assert_eq!(key_action(key, true, 1, true), KeyAction::Pass);
        }
        assert_eq!(key_action(VK_ESCAPE, false, 1, true), KeyAction::Hide);
        assert_eq!(key_action(VK_ESCAPE, false, 1, false), KeyAction::Pass);
    }

    #[test]
    fn scrolling_reuses_measurements_and_only_visible_rows_supply_targets() {
        let mut v = view("Tabs", Pointer::default());
        let mut cache = None;
        crate::ui::painter::shot::take("settings-scroll", W as u32, H as u32, |p| {
            let mut hits = Vec::new();
            let layout = v.page_layout(p, &mut cache);
            v.draw_visible(p, true, &mut hits, layout, H);
            let last = layout.layouts.len() - 1;
            assert!(layout.ranges[0].is_some() && layout.ranges[last].is_none());
            let top = layout.focus(v.pages.len());
            assert_eq!(top, Focus::Row(0, 0));
            v.scroll += layout.reveal_row(last, v.scroll, H, true);
            let layout = v.page_layout(p, &mut cache);
            // A fresh cache would have no ranges from the first frame.
            assert!(layout.ranges[0].is_some());
            hits.clear();
            v.draw_visible(p, true, &mut hits, layout, H);
            assert_eq!(layout.index(top), None);
            let end = row_stop(&hits, layout.ranges[last].clone().unwrap(), true).unwrap();
            assert_eq!(layout.index(layout.focus(end)), Some(end));
            let mut next = v.pages.len();
            for (i, range) in layout.ranges.iter().enumerate() {
                let y = TOP - v.scroll + layout.preview + layout.ys[i];
                assert_eq!(range.is_some(), y < H && y + layout.layouts[i].height > TOP);
                if let Some(r) = range {
                    assert_eq!(r.start, next);
                    next = r.end;
                }
            }
            assert_eq!(hits.len(), next);
            v.scroll += layout.reveal_row(0, v.scroll, H, false);
            hits.clear();
            v.draw_visible(p, true, &mut hits, layout, H);
            assert_eq!(layout.index(top), Some(v.pages.len()));
            v.size.0 = MIN_W;
            assert!(v.page_layout(p, &mut cache).ranges.iter().all(Option::is_none));
            v.page = 0;
            assert_eq!(v.page_layout(p, &mut cache).layouts.len(), v.pages[0].rows.len());
        });
    }

    #[test]
    fn revealing_any_row_gets_it_drawn_with_targets_on_every_page() {
        for title in pages().iter().map(|p| p.title) {
            let mut v = view(title, Pointer::default());
            let mut cache = None;
            crate::ui::painter::shot::take("settings-reveal", W as u32, H as u32, |p| {
                for backwards in [false, true] {
                    let count = v.page_layout(p, &mut cache).layouts.len();
                    for row in 0..count {
                        let layout = v.page_layout(p, &mut cache);
                        let max = (layout.total - (H - TOP)).max(0.0);
                        v.scroll = (v.scroll + layout.reveal_row(row, v.scroll, H, backwards)).clamp(0.0, max);
                        let mut hits = Vec::new();
                        let layout = v.page_layout(p, &mut cache);
                        v.draw_visible(p, true, &mut hits, layout, H);
                        assert!(layout.ranges[row].is_some(), "{title}: row {row} (backwards {backwards}) still hidden");
                    }
                }
            });
        }
    }

    #[test]
    fn drawing_only_the_visible_rows_gives_the_same_targets_as_the_whole_page() {
        for title in ["Tabs", "General", "Taskbar", "AI"] {
            let v = view(title, Pointer::default());
            let mut cache = None;
            crate::ui::painter::shot::take("settings-visible", W as u32, H as u32, |p| {
                let mut all = Vec::new();
                let layout = v.page_layout(p, &mut cache);
                v.draw_visible(p, true, &mut all, layout, f32::INFINITY);
                let full = layout.ranges.clone();
                let mut some = Vec::new();
                let layout = v.page_layout(p, &mut cache);
                v.draw_visible(p, true, &mut some, layout, H);
                assert!(some.len() <= all.len(), "{title}: more targets than the page has");
                for (row, range) in layout.ranges.iter().enumerate() {
                    let Some(range) = range else { continue };
                    let whole = full[row].clone().unwrap();
                    assert_eq!(range.len(), whole.len(), "{title}: row {row}");
                    for (a, b) in some[range.clone()].iter().zip(&all[whole]) {
                        assert_eq!((a.0.x, a.0.y, a.0.w, a.0.h), (b.0.x, b.0.y, b.0.w, b.0.h), "{title}: row {row}");
                        assert_eq!(format!("{:?}", a.1), format!("{:?}", b.1));
                    }
                }
            });
        }
    }

    #[test]
    fn a_narrower_window_measures_the_page_again_and_a_later_page_has_its_own_rows() {
        let mut v = view("Tabs", Pointer::default());
        let mut cache = None;
        crate::ui::painter::shot::take("settings-remeasure", W as u32, H as u32, |p| {
            let wide: f32 = v.page_layout(p, &mut cache).total;
            v.size.0 = MIN_W;
            let narrow = v.page_layout(p, &mut cache).total;
            assert!(narrow > wide, "wrapped descriptions must make the page taller: {narrow} vs {wide}");
            v.size.0 = W;
            assert_eq!(v.page_layout(p, &mut cache).total, wide);
            v.page = 0;
            assert_eq!(v.page_layout(p, &mut cache).layouts.len(), v.pages[0].rows.len());
        });
    }

    #[test]
    fn tab_and_escape_keep_working_while_held() {
        assert_eq!(key_action(VK_TAB, false, 1 << 30, true), KeyAction::Navigate);
        assert_eq!(key_action(VK_TAB, false, 1 << 30, false), KeyAction::Navigate);
        assert_eq!(key_action(VK_ESCAPE, false, 1 << 30, true), KeyAction::Hide);
        // Space and Enter do nothing at all while held, ring or no ring.
        assert_eq!(key_action(VK_SPACE, false, 1 << 30, false), KeyAction::Ignore);
        assert_eq!(key_action(VK_RETURN, false, 1 << 30, false), KeyAction::Ignore);
        // Other keys are Windows' own.
        assert_eq!(key_action(VIRTUAL_KEY(0x41), false, 1, true), KeyAction::Pass);
    }

    fn view(title: &str, ptr: Pointer) -> View {
        let pages = pages();
        let page = pages.iter().position(|p| p.title == title).expect("page");
        View {
            pages,
            page,
            cfg: Config::default(),
            scroll: 0.0,
            drag: None,
            provider: 0,
            apps_said: None,
            // One snippet and one profile, so their pages have something to click like every other.
            snippets: vec![crate::search::snippets::Snippet { key: ";sig".into(), text: "Regards".into() }],
            profiles: vec![crate::search::profiles::Profile { name: "Work".into(), items: Vec::new() }],
            selected_profile: 0,
            profile_said: None,
            ptr,
            size: (W, H),
            flip: None,
        }
    }

    fn drawn(name: &str, v: &View) -> Vec<(RectF, Hit)> {
        let mut hits = Vec::new();
        crate::ui::painter::shot::take(name, W as u32, H as u32, |p| { v.draw(p, true, &mut hits); });
        hits
    }

    #[test]
    fn every_page_draws_inside_the_window() {
        for page in pages() {
            let hits = drawn("settings-any", &view(page.title, Pointer::default()));
            assert!(hits.iter().any(|(_, h)| !matches!(h, Hit::Nav(_))), "{}", page.title);
            for (r, h) in &hits {
                assert!(r.x >= 0.0 && r.x + r.w <= W && r.y + r.h > 0.0, "{}: {h:?} at {r:?}", page.title);
            }
        }
    }

    #[test]
    fn a_flipped_switch_slides_from_its_old_side() {
        let mut v = view("General", Pointer::default());
        v.flip = Some(("general", "start_with_windows", true, Instant::now()));
        assert!(v.slid("general", "start_with_windows", true) < 0.2, "just flipped: still near off");
        assert_eq!(v.slid("general", "other", true), 1.0, "other switches stay put");
        assert_eq!(v.slid("general", "start_with_windows", false), 0.0, "the change did not take: no slide");
        v.flip = Some(("general", "start_with_windows", false, Instant::now() - Duration::from_secs(1)));
        assert_eq!(v.slid("general", "start_with_windows", false), 0.0, "settled off");
    }

    #[test]
    fn a_switch_flips_from_anywhere_on_its_row() {
        let hits = drawn("settings-general", &view("General", Pointer::default()));
        let (r, _) = hits.iter().find(|(_, h)| matches!(h, Hit::Toggle("general", "start_with_windows", _))).expect("switch row");
        assert!(r.w > W - SIDEBAR_W - 2.0 * PAD - 1.0 && r.h >= ROW_H, "{r:?}");
    }

    /// Run with NP_SHOTS set to look at them.
    /// Long and non-Latin text in the Settings window. Run alone with NP_SHOTS
    /// set: it changes the app's language while it draws.
    #[test]
    #[ignore]
    fn picture_settings_languages() {
        use crate::i18n::{Lang, set};
        for (lang, name) in [(Lang::Ja, "ja"), (Lang::Hi, "hi"), (Lang::De, "de"), (Lang::Ru, "ru"), (Lang::ZhCn, "zh"), (Lang::Ko, "ko")] {
            set(lang);
            drawn(&format!("settings-taskbar-{name}"), &view("Taskbar", Pointer::default()));
        }
        set(Lang::En);
    }

    #[test]
    #[ignore = "pictures to look at"]
    fn picture_settings_about() {
        drawn("settings-about", &view("Data & about", Pointer::default()));
    }

    #[test]
    #[ignore = "pictures to look at"]
    fn picture_settings_snippets() {
        let mut v = view("Snippets", Pointer::default());
        v.snippets = vec![
            Snippet { key: ";imza".into(), text: "Saygılarımla,\nÖrnek Kullanıcı".into() },
            Snippet { key: ";mail".into(), text: "ornek@example.com".into() },
            Snippet { key: ";uzun".into(), text: "Bu çok uzun bir örnek kısaltma metnidir ve önizleme satırında düzgünce kesilmelidir.".into() },
        ];
        drawn("settings-snippets", &v);
    }

    #[test]
    #[ignore = "pictures to look at"]
    fn picture_settings_profiles() {
        use crate::search::profiles::ProfileItem;
        let mut v = view("Profiles", Pointer::default());
        v.profiles = vec![
            Profile {
                name: "Kodlama".into(),
                items: vec![
                    ProfileItem { target: r"shell:AppsFolder\Microsoft.WindowsTerminal_8wekyb3d8bbwe!App".into(), label: "Terminal".into(), layout: Some("left-half".into()) },
                    ProfileItem { target: "https://github.com".into(), label: String::new(), layout: None },
                    ProfileItem { target: r"D:\Demo\Projects".into(), label: String::new(), layout: Some("right-half".into()) },
                ],
            },
            Profile {
                name: "Toplantı".into(),
                items: vec![ProfileItem { target: "https://meet.example.com".into(), label: String::new(), layout: None }],
            },
        ];
        v.profile_said = Some("The clipboard has no path or link.");
        drawn("settings-profiles", &v);
    }

    #[test]
    #[ignore = "a picture"]
    fn picture_settings_tabs_end() {
        let mut v = view("Tabs", Pointer::default());
        // The key rows (Search, Screenshots, Window keys) sit below the tab switches.
        v.scroll = 560.0;
        drawn("settings-tabs-keys", &v);
    }

    #[test]
    #[ignore = "pictures to look at"]
    fn picture_settings_ai() {
        let mut v = view("AI", Pointer::default());
        v.cfg.ai.hidden = vec!["poe".into(), "kimi".into()];
        v.cfg.ai.apps = vec![
            config::AiApp { name: "Claude".into(), target: r"shell:AppsFolder\Claude_pzs8sxrjxfjjc!Claude".into() },
            config::AiApp { name: "Phind".into(), target: "https://www.phind.com/".into() },
        ];
        v.apps_said = Some("The clipboard has no link or program path.");
        drawn("settings-ai", &v);
        v.scroll = f32::MAX;
        drawn("settings-ai-end", &v);
        let mut m = view("Music", Pointer::default());
        m.cfg.music.player = "Spotify.exe".into();
        drawn("settings-music", &m);
    }

    #[test]
    #[ignore = "pictures to look at"]
    fn picture_settings() {
        let at = |x: f32, y: f32| Pointer { at: Some((x, y)), down: false };
        drawn("settings-general", &view("General", at(600.0, 140.0)));
        let mut language = view("General", at(560.0, 560.0));
        language.scroll = f32::MAX;
        drawn("settings-language", &language);
        drawn("settings-appearance", &view("Appearance", at(120.0, 98.0)));
        drawn("settings-taskbar", &view("Taskbar", Pointer { at: Some((697.0, 282.0)), down: true }));
        drawn("settings-tabs", &view("Tabs", at(780.0, 190.0)));
        drawn("settings-data", &view("Data & about", at(330.0, 205.0)));
        drawn("settings-calendar", &view("Calendar", Pointer::default()));
        let mut narrow = view("Taskbar", at(330.0, 210.0));
        narrow.size = (MIN_W, MIN_H - 32.0);
        let mut hits = Vec::new();
        crate::ui::painter::shot::take("settings-narrow", MIN_W as u32, (MIN_H - 32.0) as u32, |p| { narrow.draw(p, true, &mut hits); });
    }

    #[test]
    fn tab_stops_on_the_selected_option_and_arrows_stay_in_the_group() {
        let r = RectF::default();
        let hits = [
            (r, Hit::Nav(0)), (r, Hit::Nav(1)), (r, Hit::OpenData),
            (r, Hit::Choice("a", "b", "x", false)), (r, Hit::Choice("a", "b", "y", true)),
            (r, Hit::Choice("a", "c", "z", true)), (r, Hit::Slider(3, r)),
        ];
        let key = |i, k| navigate(&hits, 1, Some(i), k, false).unwrap();
        assert_eq!(navigate(&hits, 1, None, VK_TAB, false), Some(Move::Focus(1)));
        assert_eq!(navigate(&hits, 1, None, VK_DOWN, false), None);
        assert_eq!(key(1, VK_UP), Move::Activate(0));
        assert_eq!(key(1, VK_DOWN), Move::Focus(1));
        assert_eq!(key(1, VK_TAB), Move::Focus(2));
        assert_eq!(key(2, VK_TAB), Move::Focus(4));
        assert_eq!(key(4, VK_LEFT), Move::Activate(3));
        assert_eq!(key(4, VK_RIGHT), Move::Focus(4));
        assert_eq!(key(3, VK_TAB), Move::Focus(5));
        assert_eq!(navigate(&hits, 1, Some(5), VK_TAB, true), Some(Move::Focus(4)));
        assert_eq!(navigate(&hits, 1, Some(1), VK_TAB, true), Some(Move::Focus(6)));
        assert_eq!(key(6, VK_TAB), Move::Focus(1));
        for k in [VK_SPACE, VK_RETURN] {
            assert_eq!(key(2, k), Move::Activate(2));
        }
        for (k, step) in [(VK_LEFT, -1), (VK_DOWN, -1), (VK_UP, 1), (VK_RIGHT, 1)] {
            assert_eq!(key(6, k), Move::Adjust(6, step));
        }
    }

    #[test]
    fn keyboard_reveals_hidden_controls_but_the_title_cannot_click_them() {
        let r = RectF { x: 300.0, y: TOP - 20.0, w: 50.0, h: 40.0 };
        assert_eq!(hit_index(&[(r, Hit::OpenData)], (320.0, TOP - 1.0)), None);
        assert_eq!(reveal(r, H), -20.0);
        assert_eq!(reveal(RectF { y: H - 10.0, ..r }, H), 30.0);
        assert_eq!(reveal(RectF { y: TOP, ..r }, H), 0.0);
    }

    #[test]
    fn tab_wraps_round_both_ways_and_a_stale_focus_starts_afresh() {
        let r = RectF::default();
        let hits = [(r, Hit::Nav(0)), (r, Hit::Nav(1)), (r, Hit::OpenData), (r, Hit::OpenConfig)];
        // Stops: the sidebar (1), then 2 and 3.
        assert_eq!(navigate(&hits, 1, Some(3), VK_TAB, false), Some(Move::Focus(1)));
        assert_eq!(navigate(&hits, 1, Some(1), VK_TAB, true), Some(Move::Focus(3)));
        // After the list shrank, an index past its end is no focus at all.
        assert_eq!(navigate(&hits, 1, Some(40), VK_TAB, false), Some(Move::Focus(1)));
        assert_eq!(navigate(&hits, 1, Some(40), VK_TAB, true), Some(Move::Focus(3)));
        assert_eq!(navigate(&hits, 1, Some(40), VK_RIGHT, false), None);
        // A page whose entry is not in the list has nowhere to start.
        assert_eq!(navigate(&hits, 7, None, VK_TAB, false), None);
    }

    #[test]
    fn the_sidebar_arrows_stop_at_the_first_and_last_page() {
        let r = RectF::default();
        let hits = [(r, Hit::Nav(0)), (r, Hit::Nav(1)), (r, Hit::Nav(2)), (r, Hit::OpenData)];
        assert_eq!(navigate(&hits, 0, Some(0), VK_UP, false), Some(Move::Focus(0)));
        assert_eq!(navigate(&hits, 2, Some(2), VK_DOWN, false), Some(Move::Focus(2)));
        assert_eq!(navigate(&hits, 1, Some(1), VK_DOWN, false), Some(Move::Activate(2)));
        // Left and right never change the page.
        assert_eq!(navigate(&hits, 1, Some(1), VK_RIGHT, false), Some(Move::Focus(1)));
        assert_eq!(navigate(&hits, 1, Some(1), VK_LEFT, false), Some(Move::Focus(1)));
    }

    #[test]
    fn a_choice_with_nothing_chosen_is_entered_at_its_first_segment() {
        let r = RectF::default();
        let hits = [
            (r, Hit::Nav(0)),
            (r, Hit::Choice("a", "b", "x", false)), (r, Hit::Choice("a", "b", "y", false)),
            (r, Hit::OpenData),
        ];
        assert_eq!(navigate(&hits, 0, Some(0), VK_TAB, false), Some(Move::Focus(1)));
        assert_eq!(navigate(&hits, 0, Some(1), VK_TAB, false), Some(Move::Focus(3)));
        assert_eq!(navigate(&hits, 0, Some(3), VK_TAB, true), Some(Move::Focus(1)));
        // Space on a segment picks that segment.
        assert_eq!(navigate(&hits, 0, Some(2), VK_SPACE, false), Some(Move::Activate(2)));
        // Arrows stay inside the group at both ends.
        assert_eq!(navigate(&hits, 0, Some(1), VK_LEFT, false), Some(Move::Focus(1)));
        assert_eq!(navigate(&hits, 0, Some(2), VK_RIGHT, false), Some(Move::Focus(2)));
    }

    #[test]
    fn a_row_layout_beside_its_control_grows_only_by_extra_lines() {
        let one = RowLayout::new(ROW_DESC_H, 300.0, 1, false);
        assert_eq!((one.extra, one.height, one.control_y), (0.0, ROW_DESC_H, ROW_DESC_H / 2.0));
        let none = RowLayout::new(ROW_H, 300.0, 0, false);
        assert_eq!((none.extra, none.height), (0.0, ROW_H));
        let three = RowLayout::new(ROW_DESC_H, 300.0, 3, false);
        assert_eq!((three.extra, three.height), (36.0, ROW_DESC_H + 36.0));
        assert_eq!(three.control_y, three.height / 2.0);
    }

    #[test]
    fn a_stacked_row_without_a_description_still_has_room_for_its_control() {
        let l = RowLayout::new(ROW_H, 440.0, 0, true);
        assert_eq!(l.height, ROW_H + 42.0);
        // The control (28 tall) sits wholly inside the row, under the 20 tall name at 12.
        assert!(l.control_y - 14.0 >= 12.0 + 20.0);
        assert!(l.control_y + 14.0 <= l.height);
    }

    #[test]
    fn every_page_at_the_narrowest_width_gives_each_description_all_its_lines() {
        for page in pages() {
            let mut v = view(page.title, Pointer::default());
            v.size = (MIN_W, MIN_H - 32.0);
            crate::ui::painter::shot::take("settings-any-narrow", MIN_W as u32, (MIN_H - 32.0) as u32, |p| {
                let mut toggles = Vec::new();
                for row in &v.pages[v.page].rows {
                    let layout = v.row_layout(p, row);
                    // The name and the words under it must fit a card of this height.
                    assert!(layout.height >= row_height(row, v.content_w(), &v.cfg) + layout.extra, "{}", row.label);
                    if !row.desc.is_empty() {
                        let lines = p.lines(tr(row.desc), layout.width, &description_style()).map(|l| {
                            let mut m = windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_METRICS::default();
                            unsafe { l.GetMetrics(&mut m).unwrap() };
                            m.lineCount
                        });
                        assert_eq!(lines.map(|n| (n - 1) as f32 * 18.0), Some(layout.extra), "{}", row.label);
                    }
                    if matches!(row.control, Control::Toggle { .. }) {
                        toggles.push(layout.height);
                    }
                }
                let mut hits = Vec::new();
                v.draw(p, true, &mut hits);
                let seen: Vec<f32> = hits.iter().filter(|(_, h)| matches!(h, Hit::Toggle(..))).map(|(r, _)| r.h).collect();
                assert_eq!(seen, toggles, "{}", v.pages[v.page].title);
                for (r, h) in &hits {
                    if !matches!(h, Hit::Nav(_)) {
                        assert!(r.x >= SIDEBAR_W && r.x + r.w <= MIN_W, "{} {h:?} {r:?}", v.pages[v.page].title);
                    }
                }
            });
        }
    }

    #[test]
    fn the_sidebar_stays_clickable_beside_a_title_that_hides_the_content() {
        let nav = RectF { x: 12.0, y: 10.0, w: 200.0, h: 40.0 };
        let page = RectF { x: 300.0, y: 10.0, w: 100.0, h: 40.0 };
        let hits = [(nav, Hit::Nav(0)), (page, Hit::OpenData)];
        assert_eq!(hit_index(&hits, (20.0, 20.0)), Some(0));
        assert_eq!(hit_index(&hits, (320.0, 20.0)), None);
    }

    #[test]
    fn a_narrow_taskbar_row_grows_with_its_description_and_hit_area() {
        let mut v = view("Taskbar", Pointer::default());
        v.size = (MIN_W, MIN_H - 32.0);
        crate::ui::painter::shot::take("settings-wrap", MIN_W as u32, v.size.1 as u32, |p| {
            let row = &v.pages[v.page].rows[0];
            let layout = v.row_layout(p, row);
            let mut hits = Vec::new();
            v.draw(p, true, &mut hits);
            let (r, _) = hits.iter().find(|(_, h)| matches!(h, Hit::Toggle("taskbar", "enabled", _))).unwrap();
            assert_eq!(r.h, layout.height);
            assert!(r.h >= ROW_DESC_H);
            let mut long = view("Taskbar", Pointer::default());
            long.size = v.size;
            long.pages[long.page].rows[0].desc = "Keep the complete name of the command visible when the window is narrow and the explanation needs another line.";
            let mut targets = Vec::new();
            long.draw(p, true, &mut targets);
            let (grown, _) = targets.iter().find(|(_, h)| matches!(h, Hit::Toggle("taskbar", "enabled", _))).unwrap();
            assert!(grown.h >= ROW_DESC_H + 18.0);
            assert_eq!(hit_index(&targets, (grown.x + 1.0, grown.y + grown.h - 1.0)), Some(long.pages.len()));
            let stacked = RowLayout::new(ROW_DESC_H, 440.0, 2, true);
            assert_eq!(stacked.extra, 18.0);
            assert!(stacked.control_y - 17.0 > 33.0 + 36.0);
        });
    }

    #[test]
    fn rows_of_a_card_touch_and_cards_stand_apart() {
        let (ys, total) = stack(&[50.0, 64.0, 50.0, 120.0], &[0..2, 2..3, 3..4]);
        assert_eq!(ys, [0.0, 50.0, 114.0 + CARD_GAP, 164.0 + 2.0 * CARD_GAP]);
        assert_eq!(total, 284.0 + 2.0 * CARD_GAP);
        assert_eq!(stack(&[], &[]), (vec![], 0.0));
    }

    #[test]
    fn the_pointer_is_over_the_topmost_thing() {
        let a = RectF { x: 0.0, y: TOP, w: 100.0, h: 40.0 };
        let b = RectF { x: 60.0, y: TOP + 10.0, w: 20.0, h: 20.0 };
        let hits = [(a, Hit::Nav(0)), (b, Hit::OpenData)];
        assert_eq!(under(&hits, Some((70.0, TOP + 20.0))), Some(b));
        assert_eq!(under(&hits, Some((10.0, TOP + 20.0))), Some(a));
        assert_eq!(under(&hits, Some((10.0, TOP + 50.0))), None);
        assert_eq!(under(&hits, None), None);
    }
}
