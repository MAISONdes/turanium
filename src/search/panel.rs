//! The Search tab: a field, and what it finds below.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, VIRTUAL_KEY, VK_CONTROL, VK_DOWN, VK_LEFT, VK_MENU, VK_NEXT, VK_PRIOR, VK_RETURN,
    VK_RIGHT, VK_SHIFT, VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};

use super::commands::{self, AudioState, Command, CommandState};
use super::index::Files;
use super::pathopen::{self, PathListing};
use super::profiles::{self, ProfileAction, ProfileCache};
use super::recent::Recent;
use super::shell::{AdminOutcome, Shell, admin_target, open_admin, show_in_folder};
use super::snippets::{self, SnippetAction, SnippetCache};
use super::{AppItem, Found, News, Target, rank_all};
use crate::calendar::remind;
use crate::clipboard::panel::now_unix_ms;
use crate::clipboard::watch::{Payload, write};
use crate::config::{Rgba, data_dir};
use crate::controls::system;
use crate::events::{AppEvent, EventSender};
use crate::i18n::tr;
use crate::layout::RectF;
use crate::log;
use crate::net::{self, url_encode};
use crate::panels::{Ctx, Panel, PanelId};
use crate::popups::PopupKind;
use crate::render::image::upload_pbgra;
use crate::taskbar::pins;
use crate::ui::field::Field;
use crate::ui::hit::{Action, HitRegion};
use crate::ui::painter::{Align, Painter, TextStyle};

const FIELD_H: f32 = 34.0;
const FIELD_GAP: f32 = 8.0;
const ROW_H: f32 = 30.0;
/// What was opened before, in two columns.
const RECENT_HEAD: f32 = 24.0;
/// The shortest a recent row gets; rows grow from it to fill the list.
const RECENT_ROW: f32 = 26.0;
const COLUMNS: usize = 2;
const COLUMN_GAP: f32 = 12.0;
const FORGET_W: f32 = 24.0;
const ICON: f32 = 18.0;
/// Icons are kept at this size (px) and drawn smaller.
const ICON_PX: i32 = 32;
const MOST_ICONS: usize = 300;
const DETAIL_W: f32 = 190.0;
const SHOW_W: f32 = 26.0;
const WEB: &str = "https://www.google.com/search?q=";

const GLYPH_SEARCH: char = '\u{E721}';
const GLYPH_APP: char = '\u{ECAA}';
const GLYPH_SETTINGS: char = '\u{E713}';
const GLYPH_FILE: char = '\u{E8A5}';
const GLYPH_WEB: char = '\u{E774}';
const GLYPH_FORGET: char = '\u{E711}';
const GLYPH_FOLDER: char = '\u{E838}';
const GLYPH_SUM: char = '\u{E8EF}';
const GLYPH_COMMAND: char = '\u{E945}';
const GLYPH_SNIPPET: char = '\u{E943}';
const GLYPH_PROFILE: char = '\u{E737}';

#[derive(Clone, Copy, PartialEq, Eq)]
enum OpenMode {
    Normal,
    /// Ctrl+Enter: reveal a file in Explorer.
    Show,
    /// Ctrl+Shift+Enter: run an app or exe/lnk as administrator.
    Admin,
}

fn shift_held() -> bool {
    unsafe { GetKeyState(VK_SHIFT.0.into()) < 0 }
}

fn ctrl_only_held() -> bool {
    unsafe { GetKeyState(VK_CONTROL.0.into()) < 0 && GetKeyState(VK_MENU.0.into()) >= 0 }
}

#[derive(Clone, Debug, PartialEq)]
pub enum SearchAction {
    /// Type here.
    Focus,
    Open(usize),
    /// Open the folder a file is in.
    Show(usize),
    /// Take one, or all, off what was opened before.
    Forget(usize),
    ForgetAll,
}

#[derive(Default)]
pub struct SearchPanel {
    field: Field,
    apps: Vec<AppItem>,
    /// The files for what is typed (or was, until new ones come).
    files: Vec<String>,
    /// Windows' search can't be asked.
    no_files: bool,
    asked: u64,
    found: Vec<Found>,
    /// What was opened before; it stands in `found` while nothing is typed.
    recent: Recent,
    selected: usize,
    /// The web row was gone to on purpose: Enter may send the words there.
    web_meant: bool,
    /// Error text key shown on the selected result when opening failed.
    failed: Option<&'static str>,
    /// The first row on view.
    top: usize,
    rows: usize,
    icons: HashMap<String, ID2D1Bitmap1>,
    icons_asked: HashSet<String>,
    shell: Option<Shell>,
    index: Option<Files>,
    tx: Option<EventSender>,
    /// Parent directory, exact query and latest listing for a typed local path.
    path_dir: Option<String>,
    path_query: Option<String>,
    path_listing: Option<PathListing>,
    /// Live system state for typed commands, fetched lazily off the UI thread.
    cmd_state: CommandState,
    audio_asked: bool,
    bright_asked: bool,
    bright_supported: Option<bool>,
    theme_asked: bool,
    /// Cached snippets and workspace profiles, reloaded only when changed on disk.
    snippets: SnippetCache,
    profiles: ProfileCache,
    snippets_path: Option<PathBuf>,
    profiles_path: Option<PathBuf>,
    /// Popups waiting for the island to deliver (e.g. profile launch summary).
    pending_popups: Vec<PopupKind>,
    #[cfg(test)]
    now_override: Option<snippets::LocalDateTime>,
}

fn faint(c: Rgba, a: u8) -> Rgba {
    Rgba(c.0, c.1, c.2, a)
}

/// How many recent rows fit in `room`, and how tall each is so that
/// they fill it with no gap under the last one.
fn recent_fit(room: f32) -> (usize, f32) {
    let rows = ((room / RECENT_ROW).floor() as usize).max(1);
    (rows, room.max(RECENT_ROW) / rows as f32)
}

/// The first row on view so that `selected` shows among `rows`.
fn scrolled(top: usize, selected: usize, rows: usize, count: usize) -> usize {
    let top = top.min(selected).max((selected + 1).saturating_sub(rows));
    top.min(count.saturating_sub(rows))
}

/// Where an arrow or page key moves the selection.
fn moved(selected: usize, key: VIRTUAL_KEY, rows: usize, count: usize) -> Option<usize> {
    let last = count.checked_sub(1)?;
    Some(match key {
        VK_DOWN => (selected + 1).min(last),
        VK_UP => selected.saturating_sub(1),
        VK_NEXT => (selected + rows.max(1)).min(last),
        VK_PRIOR => selected.saturating_sub(rows.max(1)),
        _ => return None,
    })
}

/// The same among columns of `rows`, with the keys for left and right.
fn moved_across(selected: usize, key: VIRTUAL_KEY, rows: usize, count: usize) -> Option<usize> {
    match key {
        VK_RIGHT => Some(if selected + rows < count { selected + rows } else { selected }),
        VK_LEFT => Some(if selected >= rows { selected - rows } else { selected }),
        _ => moved(selected, key, rows, count),
    }
}

/// Whose icon a result shows; settings, links, commands and the web have a glyph.
fn icon_of(t: &Target) -> Option<String> {
    match t {
        Target::App(id) => Some(format!("shell:AppsFolder\\{id}")),
        // Never touch UNC shares from the icon loader.
        Target::File(path) if !path.starts_with("\\\\") => Some(path.clone()),
        Target::File(_)
        | Target::Page(_)
        | Target::Web(_)
        | Target::Link(_)
        | Target::Answer(_)
        | Target::Command(_)
        | Target::Snippet(_)
        | Target::Profile(_) => None,
    }
}

fn is_folder_row(f: &Found) -> bool {
    match &f.target {
        Target::File(path) => path.starts_with("\\\\") || path.ends_with('\\') || f.name.ends_with('\\') || f.detail == tr("Folder"),
        _ => false,
    }
}

fn glyph_of(f: &Found) -> char {
    match &f.target {
        Target::App(_) => GLYPH_APP,
        Target::Page(_) => GLYPH_SETTINGS,
        Target::File(_) if is_folder_row(f) => GLYPH_FOLDER,
        Target::File(_) => GLYPH_FILE,
        Target::Web(_) | Target::Link(_) => GLYPH_WEB,
        Target::Answer(_) => GLYPH_SUM,
        Target::Command(_) => GLYPH_COMMAND,
        Target::Snippet(_) => GLYPH_SNIPPET,
        Target::Profile(_) => GLYPH_PROFILE,
    }
}

/// False when it couldn't be opened.
fn open(t: &Target) -> bool {
    unsafe {
        // What opens may come to the front.
        let _ = AllowSetForegroundWindow(ASFW_ANY);
    }
    match t {
        Target::App(id) => return pins::launch_app(id),
        Target::File(path) if path.starts_with("\\\\") => {
            // Open network paths off the UI thread on an STA COM thread so an unreachable share never stalls it.
            let p = path.clone();
            super::shell::spawn_sta("search-open", move || system::open(&p));
        }
        Target::File(path) => return pins::launch(path),
        Target::Page(address) => system::open(address),
        Target::Link(url) => system::open(url),
        Target::Web(words) => system::open(&format!("{WEB}{}", url_encode(words))),
        // Handled directly by `run`.
        Target::Answer(_) | Target::Command(_) | Target::Snippet(_) | Target::Profile(_) => return false,
    }
    true
}

/// False when the clipboard couldn't be had.
fn copy_answer(answer: &str, hwnd: windows::Win32::Foundation::HWND) -> bool {
    match write(hwnd, Payload::Text(answer)) {
        Ok(()) => true,
        Err(e) => {
            log::debug(&format!("copying the answer failed: {e}"));
            false
        }
    }
}

impl SearchPanel {
    pub fn new() -> Self {
        Self::default()
    }

    fn look(&mut self) {
        self.asked += 1;
        let text = self.field.text.clone();
        if text.trim().starts_with(';') {
            self.files.clear();
            self.path_dir = None;
            self.path_query = None;
            self.path_listing = None;
            if let Some(p) = &self.snippets_path {
                self.snippets.reload_if_changed(p);
            }
        } else if let Some(pq) = pathopen::parse(&text) {
            self.files.clear();
            if pq.is_network {
                self.path_dir = None;
                self.path_query = None;
                self.path_listing = None;
            } else {
                let dir = pathopen::dir_of(&pq).map(|(d, _)| d.to_string());
                let same_dir = self
                    .path_dir
                    .as_deref()
                    .zip(dir.as_deref())
                    .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b));
                if !same_dir {
                    self.path_listing = None;
                    self.path_query = None;
                } else if let Some(listing) = &self.path_listing {
                    let exact = self.path_query.as_deref() == Some(text.as_str());
                    self.path_listing = Some(pathopen::narrow(listing, &pq, exact));
                    if !exact {
                        self.path_query = None;
                    }
                }
                self.path_dir = dir;
                if let Some(tx) = self.tx.clone() {
                    let asked = self.asked;
                    let query = text.clone();
                    net::spawn("search-path", move || {
                        let listing = pathopen::list(&pq, pathopen::MAX_SUGGESTIONS);
                        tx.send(AppEvent::Search(News::Path { asked, query, listing }));
                    });
                }
            }
        } else {
            self.path_dir = None;
            self.path_query = None;
            self.path_listing = None;
            if let Some(i) = &self.index {
                i.ask(self.asked, &text);
            }
            // Until the new files are there, the old ones that still fit stay.
            self.files.retain(|p| super::score(super::split_path(p).0, &text).is_some());
            if profiles::parse_query(&text).is_some()
                && let Some(p) = &self.profiles_path
            {
                self.profiles.reload_if_changed(p);
            }
            self.probe_commands(&text);
        }
        self.selected = 0;
        self.web_meant = false;
        self.refresh();
    }

    fn probe_commands(&mut self, text: &str) {
        let Some(tx) = self.tx.clone() else { return };
        let queries = commands::parse(text);
        if queries.is_empty() {
            return;
        }
        if commands::needs_audio(&queries) && !self.audio_asked {
            self.audio_asked = true;
            let tx = tx.clone();
            net::spawn("search-audio", move || {
                tx.send(AppEvent::Search(News::Audio(commands::read_audio())));
            });
        }
        if commands::needs_brightness(&queries) && !self.bright_asked && self.bright_supported != Some(false) {
            self.bright_asked = true;
            let tx = tx.clone();
            net::spawn("search-brightness", move || {
                tx.send(AppEvent::Search(News::Brightness(commands::read_brightness())));
            });
        }
        if commands::needs_theme(&queries) && !self.theme_asked {
            self.theme_asked = true;
            net::spawn("search-theme", move || {
                tx.send(AppEvent::Search(News::LightTheme(commands::read_light_theme())));
            });
        }
    }

    fn refresh(&mut self) {
        self.failed = None;
        // The same result stays selected when better ones come in above it.
        let was = self.found.get(self.selected).filter(|_| self.selected > 0).cloned();
        self.found = if self.shows_recent() {
            self.recent.list().to_vec()
        } else {
            #[cfg(test)]
            let now = self.now_override.unwrap_or_else(snippets::local_now);
            #[cfg(not(test))]
            let now = snippets::local_now();
            rank_all(
                &self.apps,
                &self.files,
                &self.field.text,
                self.path_listing.as_ref(),
                &self.cmd_state,
                &self.snippets.list,
                &self.profiles.list,
                now,
            )
        };
        self.selected = was.and_then(|w| self.found.iter().position(|f| *f == w)).unwrap_or(0);
        self.top = scrolled(self.top, self.selected, self.rows.max(1), self.found.len());
        self.want_icons();
    }

    /// Tab completes a selected local path suggestion (folders get a trailing `\`).
    fn complete_path(&mut self) -> bool {
        let Some(listing) = &self.path_listing else { return false };
        let Some(selected) = self.found.get(self.selected) else { return false };
        let Some(next) = pathopen::tab_complete(&self.field.text, &selected.target, listing) else { return false };
        self.field.set(next);
        self.look();
        true
    }

    /// Nothing is typed.
    fn shows_recent(&self) -> bool {
        self.field.text.trim().is_empty()
    }

    fn want_icons(&mut self) {
        let Some(shell) = &self.shell else { return };
        if self.icons.len() > MOST_ICONS {
            self.icons.clear();
            self.icons_asked.clear();
        }
        for of in self.found.iter().filter_map(|f| icon_of(&f.target)) {
            if self.icons_asked.insert(of.clone()) {
                shell.icon(&of, ICON_PX);
            }
        }
    }

    /// Sets the row warning and returns `false` when `i` cannot run as administrator.
    fn check_admin(&mut self, i: usize) -> bool {
        let Some(f) = self.found.get(i) else { return false };
        if admin_target(&f.target).is_some() {
            true
        } else {
            self.selected = i;
            self.failed = Some(k!("This can't be opened as administrator"));
            false
        }
    }

    fn run(&mut self, i: usize, mode: OpenMode, ctx: &Ctx) {
        let Some(f) = self.found.get(i).cloned() else { return };
        if mode == OpenMode::Admin {
            if !self.check_admin(i) {
                return;
            }
            let asked = self.asked;
            let tx = ctx.tx.clone();
            let target = f.target.clone();
            // ShellExecuteExW needs STA COM and may wait on the UAC prompt.
            let spawned = std::thread::Builder::new().name("search-admin".into()).spawn(move || {
                let outcome = open_admin(&target);
                tx.send(AppEvent::Search(News::AdminDone { asked, index: i, found: f, outcome }));
            });
            if let Err(e) = spawned {
                log::debug(&format!("admin launch thread failed: {e}"));
                self.selected = i;
                self.failed = Some(k!("Couldn't be opened"));
            }
            return;
        }
        if let Target::Command(cmd) = &f.target {
            self.selected = i;
            self.failed = None;
            self.run_command(cmd.clone(), ctx);
            return;
        }
        if let Target::Snippet(action) = &f.target {
            self.selected = i;
            self.failed = None;
            self.run_snippet(action.clone(), ctx);
            return;
        }
        if let Target::Profile(action) = &f.target {
            self.selected = i;
            self.failed = None;
            self.run_profile(action.clone(), ctx);
            return;
        }
        let opened = match &f.target {
            Target::File(path) if mode == OpenMode::Show => {
                let p = path.clone();
                super::shell::spawn_sta("search-show", move || {
                    let _ = show_in_folder(&p);
                });
                true
            }
            Target::Answer(answer) => copy_answer(answer, ctx.hwnd),
            t => open(t),
        };
        self.selected = i;
        self.failed = (!opened).then_some(k!("Couldn't be opened"));
        if opened {
            self.recent.add(&f);
            // The keyboard goes to what opens, not back to the window before.
            self.field.let_go();
            ctx.tx.send(AppEvent::CloseIsland);
        }
    }

    fn run_command(&mut self, cmd: Command, ctx: &Ctx) {
        if matches!(cmd, Command::BrightnessInfo) {
            return;
        }
        if let Command::StartTimer { kind, minutes } = cmd {
            ctx.tx.send(AppEvent::StartTimer { kind, minutes });
            self.field.let_go();
            ctx.tx.send(AppEvent::CloseIsland);
            return;
        }
        if let Command::Window(action) = cmd {
            if let Some(win) = self.cmd_state.window {
                self.field.release();
                ctx.tx.send(AppEvent::CloseAndArrange { hwnd: win.hwnd, action });
            }
            return;
        }
        let tx = ctx.tx.clone();
        net::spawn("search-cmd", move || match cmd.clone() {
            Command::SetVolume(n) => {
                let volume = commands::set_volume(n);
                tx.send(AppEvent::Search(News::CommandDone { cmd, ok: volume.is_some(), volume, brightness: None, light_theme: None }));
            }
            Command::ToggleMute => {
                let volume = commands::toggle_mute();
                tx.send(AppEvent::Search(News::CommandDone { cmd, ok: volume.is_some(), volume, brightness: None, light_theme: None }));
            }
            Command::SetMute(muted) => {
                let volume = commands::set_mute(muted);
                tx.send(AppEvent::Search(News::CommandDone { cmd, ok: volume.is_some(), volume, brightness: None, light_theme: None }));
            }
            Command::SetBrightness(n) => {
                let brightness = commands::set_brightness(n);
                tx.send(AppEvent::Search(News::CommandDone { cmd, ok: brightness.is_some(), volume: None, brightness, light_theme: None }));
            }
            Command::BrightnessInfo | Command::StartTimer { .. } | Command::Window(_) => {}
            Command::SetTheme { light } => {
                let ok = match commands::set_light_theme(light) {
                    Ok(()) => true,
                    Err(e) => {
                        log::debug(&format!("theme switch failed: {e}"));
                        false
                    }
                };
                tx.send(AppEvent::Search(News::CommandDone {
                    cmd,
                    ok,
                    volume: None,
                    brightness: None,
                    light_theme: ok.then_some(light),
                }));
            }
            Command::AddNote(text) => {
                let path = data_dir().join("notes.json");
                let ok = match crate::notes::append_note(&path, &text, now_unix_ms()) {
                    Ok(Some(note)) => {
                        tx.send(AppEvent::Search(News::NoteAdded(note)));
                        true
                    }
                    Ok(None) => false,
                    Err(e) => {
                        log::debug(&format!("adding note from search failed: {e}"));
                        false
                    }
                };
                tx.send(AppEvent::Search(News::CommandDone { cmd, ok, volume: None, brightness: None, light_theme: None }));
            }
            Command::AddTodo(text) => {
                let path = data_dir().join("todos.json");
                let ok = match crate::todo::append_todo(&path, &text, remind::now(), now_unix_ms() as u64) {
                    Ok(Some(item)) => {
                        tx.send(AppEvent::Search(News::TodoAdded(item)));
                        true
                    }
                    Ok(None) => false,
                    Err(e) => {
                        log::debug(&format!("adding todo from search failed: {e}"));
                        false
                    }
                };
                tx.send(AppEvent::Search(News::CommandDone { cmd, ok, volume: None, brightness: None, light_theme: None }));
            }
        });
    }

    fn run_snippet(&mut self, action: SnippetAction, ctx: &Ctx) {
        match action {
            SnippetAction::Paste { key, text } => {
                #[cfg(test)]
                let now = self.now_override.unwrap_or_else(snippets::local_now);
                #[cfg(not(test))]
                let now = snippets::local_now();
                let live = snippets::live_value(&key, &self.snippets.list, now).unwrap_or(text);
                if copy_answer(&live, ctx.hwnd) {
                    // Return focus to the previous window, hide the island, then send Ctrl+V.
                    self.field.release();
                    ctx.tx.send(AppEvent::CloseAndPaste);
                } else {
                    self.failed = Some(k!("Couldn't be opened"));
                }
            }
            SnippetAction::Save { key, text } => {
                let path = self.snippets_path.clone().unwrap_or_else(|| data_dir().join("snippets.json"));
                let tx = ctx.tx.clone();
                net::spawn("search-snippet", move || match snippets::upsert(&path, &key, &text) {
                    Ok(Some(list)) => tx.send(AppEvent::Search(News::SnippetsSaved { ok: true, list: Some(list) })),
                    Ok(None) => tx.send(AppEvent::Search(News::SnippetsSaved { ok: false, list: None })),
                    Err(e) => {
                        log::debug(&format!("saving snippet failed: {e}"));
                        tx.send(AppEvent::Search(News::SnippetsSaved { ok: false, list: None }));
                    }
                });
            }
        }
    }

    fn run_profile(&mut self, action: ProfileAction, ctx: &Ctx) {
        let path = self.profiles_path.clone().unwrap_or_else(|| data_dir().join("profiles.json"));
        let tx = ctx.tx.clone();
        match action {
            ProfileAction::Launch(name) => {
                if let Some(p) = &self.profiles_path {
                    self.profiles.reload_if_changed(p);
                }
                let folded = super::fold(&name);
                let Some(profile) = self.profiles.list.iter().find(|p| super::fold(&p.name) == folded).cloned() else {
                    self.failed = Some(k!("Couldn't be opened"));
                    return;
                };
                self.field.let_go();
                ctx.tx.send(AppEvent::CloseIsland);
                super::shell::spawn_sta("search-profile", move || {
                    let name = profile.name.clone();
                    profiles::launch_and_snap(&profile, |opened, total| {
                        tx.send(AppEvent::Search(News::ProfileLaunched { name, opened, total }));
                    });
                });
            }
            ProfileAction::Create(name) => {
                net::spawn("search-profile-save", move || match profiles::create(&path, &name) {
                    Ok(Some(list)) => tx.send(AppEvent::Search(News::ProfilesSaved { ok: true, list: Some(list) })),
                    Ok(None) => tx.send(AppEvent::Search(News::ProfilesSaved { ok: false, list: None })),
                    Err(e) => {
                        log::debug(&format!("creating profile failed: {e}"));
                        tx.send(AppEvent::Search(News::ProfilesSaved { ok: false, list: None }));
                    }
                });
            }
            ProfileAction::AddItem { profile, item } => {
                net::spawn("search-profile-save", move || match profiles::add_item(&path, &profile, item) {
                    Ok(Some(list)) => tx.send(AppEvent::Search(News::ProfilesSaved { ok: true, list: Some(list) })),
                    Ok(None) => tx.send(AppEvent::Search(News::ProfilesSaved { ok: false, list: None })),
                    Err(e) => {
                        log::debug(&format!("adding profile item failed: {e}"));
                        tx.send(AppEvent::Search(News::ProfilesSaved { ok: false, list: None }));
                    }
                });
            }
        }
    }

    /// Enter: the selected result. The web row only when it was gone to: it
    /// may be there alone because the files haven't come yet, and a file's
    /// name is nobody else's business.
    fn enter(&mut self, mode: OpenMode, ctx: &Ctx) {
        if self.waits_for_word() && mode != OpenMode::Admin {
            self.web_meant = true;
        } else {
            if mode == OpenMode::Admin {
                self.web_meant = true;
            }
            self.run(self.selected, mode, ctx);
        }
    }

    /// The web row is selected only for want of others.
    fn waits_for_word(&self) -> bool {
        !self.web_meant && self.found.get(self.selected).is_some_and(|f| matches!(f.target, Target::Web(_)))
    }

    fn draw_selection(p: &mut Painter, r: RectF) {
        let theme = p.theme;
        p.round_rect(r, 9.0, faint(theme.text, 0x1C));
        // The light theme needs a darker teal on its pale fill.
        let accent = if theme.text.1 < 128 { Rgba(0, 96, 104, 255) } else { theme.accent };
        let bar = RectF { x: r.x, y: r.y + (r.h - 16.0) / 2.0, w: 3.0, h: 16.0 };
        p.round_rect(bar, 1.5, accent);
    }

    fn draw_row(&self, p: &mut Painter, r: RectF, i: usize, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let f = &self.found[i];
        let here = i == self.selected && !self.waits_for_word();
        if here {
            Self::draw_selection(p, r);
        }
        let x = self.draw_icon(p, r, f);
        hits.push(HitRegion { rect: r, action: Action::Search(SearchAction::Open(i)), drag: false });
        let mut right = r.x + r.w - 10.0;
        if here && matches!(f.target, Target::File(_)) {
            let b = RectF { x: right - SHOW_W + 4.0, y: r.y, w: SHOW_W, h: r.h };
            p.icon(GLYPH_FOLDER, b, 13.0, theme.text);
            hits.push(HitRegion { rect: b, action: Action::Search(SearchAction::Show(i)), drag: false });
            right = b.x - 4.0;
        }
        let detail = match self.failed {
            Some(err) if here => tr(err),
            _ => f.shown_detail(),
        };
        let detail_st = TextStyle { size: 11.5, color: theme.subtext, align: Align::Right, ..TextStyle::default() };
        let name_st = TextStyle { size: 13.0, weight: if here { 600 } else { 400 }, color: theme.text, ..TextStyle::default() };
        let name_w = if detail.is_empty() {
            right - x
        } else if here && self.failed.is_some() {
            let need = (p.text_width(detail, &detail_st) + 12.0).max(DETAIL_W);
            (right - x - need).max(80.0)
        } else {
            (right - x - DETAIL_W).max(120.0).max((p.text_width(f.shown_name(), &name_st) + 2.0).min(right - x - 60.0))
        };
        p.text(f.shown_name(), RectF { x, y: r.y, w: name_w, h: r.h }, &name_st);
        let dx = x + name_w + 10.0;
        if !detail.is_empty() && right > dx {
            p.text(detail, RectF { x: dx, y: r.y, w: right - dx, h: r.h }, &detail_st);
        }
    }

    fn recent_title(&self) -> &str {
        self.failed.map(tr).unwrap_or_else(|| tr("Recent"))
    }

    fn draw_recent(&self, p: &mut Painter, list: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let head = RectF { x: list.x + 9.0, w: list.w - 18.0, h: RECENT_HEAD, ..list };
        let st = TextStyle { size: 11.5, weight: 600, color: theme.subtext, ..TextStyle::default() };
        let title = self.recent_title();
        p.text(tr("Clear"), head, &TextStyle { align: Align::Right, ..st });
        let clear_w = p.text_width(tr("Clear"), &st).ceil() + 18.0;
        let color = if self.failed.is_some() { theme.text } else { theme.subtext };
        p.text(title, RectF { w: head.w - clear_w, ..head }, &TextStyle { color, ..st });
        let clear = RectF { x: head.x + head.w - clear_w + 9.0, w: clear_w, ..head };
        hits.push(HitRegion { rect: clear, action: Action::Search(SearchAction::ForgetAll), drag: false });
        let w = (list.w - COLUMN_GAP * (COLUMNS - 1) as f32) / COLUMNS as f32;
        let (_, row_h) = recent_fit(list.h - RECENT_HEAD);
        for i in 0..self.found.len().min(self.rows * COLUMNS) {
            let (column, row) = (i / self.rows, i % self.rows);
            let r = RectF { x: list.x + column as f32 * (w + COLUMN_GAP), y: list.y + RECENT_HEAD + row as f32 * row_h, w, h: row_h };
            self.draw_recent_row(p, r, i, hits);
        }
    }

    fn draw_recent_row(&self, p: &mut Painter, r: RectF, i: usize, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let f = &self.found[i];
        let here = i == self.selected && !self.waits_for_word();
        if here {
            Self::draw_selection(p, r);
        }
        let x = self.draw_icon(p, r, f);
        let forget = RectF { x: r.x + r.w - FORGET_W - 4.0, w: FORGET_W, ..r };
        p.icon(GLYPH_FORGET, forget, 9.0, theme.subtext);
        let st = TextStyle { size: 13.0, color: theme.text, ..TextStyle::default() };
        p.text(f.shown_name(), RectF { x, w: forget.x - x - 4.0, ..r }, &st);
        hits.push(HitRegion { rect: r, action: Action::Search(SearchAction::Open(i)), drag: false });
        hits.push(HitRegion { rect: forget, action: Action::Search(SearchAction::Forget(i)), drag: false });
    }

    /// Draws a row's icon; where its name starts.
    fn draw_icon(&self, p: &mut Painter, r: RectF, f: &Found) -> f32 {
        let icon = RectF { x: r.x + 9.0, y: r.y + (r.h - ICON) / 2.0, w: ICON, h: ICON };
        let color = p.theme.subtext;
        match icon_of(&f.target).and_then(|of| self.icons.get(&of)) {
            Some(bmp) => p.scaled_image(bmp, icon),
            None => p.icon(glyph_of(f), icon, 14.0, color),
        }
        icon.x + ICON + 10.0
    }

    fn draw_hint(&self, p: &mut Painter, r: RectF) {
        let theme = p.theme.clone();
        let st = TextStyle { size: 12.5, color: theme.subtext, align: Align::Center, ..TextStyle::default() };
        let small = TextStyle { size: 11.5, ..st };
        let y = r.y + r.h / 2.0 - 30.0;
        p.text(tr("Apps, Windows settings and your files, by name"), RectF { y, h: 20.0, ..r }, &st);
        if self.no_files {
            p.text(tr("Windows' search isn't running, so files are left out"), RectF { y: y + 22.0, h: 20.0, ..r }, &small);
        } else {
            p.text(tr("Enter opens  ·  Ctrl+Enter shows the folder  ·  Esc closes"), RectF { y: y + 22.0, h: 20.0, ..r }, &small);
            p.text(tr("Ctrl+Shift+Enter as administrator"), RectF { y: y + 42.0, h: 20.0, ..r }, &small);
        }
    }
}

impl Panel for SearchPanel {
    fn id(&self) -> PanelId {
        PanelId::Search
    }

    fn on_open(&mut self, ctx: &mut Ctx) {
        self.tx = Some(ctx.tx.clone());
        let shell = self.shell.get_or_insert_with(|| Shell::start(ctx.tx.clone()));
        // Apps may have been installed since; the old list serves meanwhile.
        shell.apps();
        self.index.get_or_insert_with(|| Files::start(ctx.tx.clone()));
        if !self.recent.is_loaded() {
            self.recent = Recent::load(data_dir().join("search.json"));
        }
        self.snippets_path.get_or_insert_with(|| data_dir().join("snippets.json"));
        self.profiles_path.get_or_insert_with(|| data_dir().join("profiles.json"));
        let has_widgets = crate::panels::panel_order(&ctx.cfg.panels).contains(&PanelId::Widgets);
        self.cmd_state.timer = has_widgets.then(|| {
            (
                crate::widgets::timer::clamp_minutes(ctx.cfg.widgets.focus_minutes),
                crate::widgets::timer::clamp_minutes(ctx.cfg.widgets.break_minutes),
            )
        });
        let target = crate::window::arrange::target();
        self.cmd_state.window = crate::window::arrange::is_valid_target(target).then(|| commands::WindowState {
            hwnd: target,
            topmost: crate::window::arrange::is_topmost(target),
            multi_monitor: crate::window::arrange::monitor_count() > 1,
            keys: ctx.cfg.windows.keys,
        });
        self.refresh();
    }

    fn on_close(&mut self, _ctx: &mut Ctx) {
        self.field.release();
        self.field.clear();
        self.files.clear();
        self.found.clear();
        self.path_dir = None;
        self.path_query = None;
        self.path_listing = None;
        self.failed = None;
        self.cmd_state = CommandState::default();
        self.audio_asked = false;
        self.bright_asked = false;
        self.bright_supported = None;
        self.theme_asked = false;
        self.selected = 0;
        self.top = 0;
        // Answers still on their way are for a search that is over.
        self.asked += 1;
    }

    fn draw(&mut self, p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let bar = RectF { h: FIELD_H, ..area };
        p.round_rect(bar, FIELD_H / 2.0, faint(theme.text, if self.field.active() { 0x20 } else { 0x14 }));
        p.icon(GLYPH_SEARCH, RectF { x: bar.x + 8.0, w: 28.0, ..bar }, 14.0, theme.subtext);
        self.field.draw(p, RectF { x: bar.x + 40.0, w: bar.w - 56.0, ..bar }, tr("Search"), 14.0);
        hits.push(HitRegion { rect: bar, action: Action::Search(SearchAction::Focus), drag: false });
        let list = RectF { y: area.y + FIELD_H + FIELD_GAP, h: area.h - FIELD_H - FIELD_GAP, ..area };
        if self.shows_recent() && !self.found.is_empty() {
            self.rows = recent_fit(list.h - RECENT_HEAD).0;
            self.draw_recent(p, list, hits);
            return;
        }
        self.rows = ((list.h / ROW_H).floor() as usize).max(1);
        self.top = scrolled(self.top, self.selected, self.rows, self.found.len());
        if self.found.is_empty() {
            self.draw_hint(p, list);
            return;
        }
        for (k, i) in (self.top..self.found.len()).take(self.rows).enumerate() {
            self.draw_row(p, RectF { y: list.y + k as f32 * ROW_H, h: ROW_H, ..list }, i, hits);
        }
    }

    fn on_action(&mut self, a: &Action, ctx: &mut Ctx) -> bool {
        let Action::Search(a) = a else { return false };
        match a {
            SearchAction::Focus => self.field.focus(ctx.hwnd),
            SearchAction::Open(i) => self.run(*i, OpenMode::Normal, ctx),
            SearchAction::Show(i) => self.run(*i, OpenMode::Show, ctx),
            SearchAction::Forget(i) => {
                if let Some(f) = self.found.get(*i) {
                    self.recent.forget(&f.target);
                    self.refresh();
                }
            }
            SearchAction::ForgetAll => {
                self.recent.clear();
                self.refresh();
            }
        }
        true
    }

    fn on_char(&mut self, c: char, ctx: &mut Ctx) -> bool {
        match c {
            '\r' => self.enter(OpenMode::Normal, ctx),
            // Ctrl+Enter sends '\n'; handled via WM_KEYDOWN (VK_RETURN+Ctrl) so Ctrl+J doesn't misfire.
            '\n' => return false,
            // Tab is handled on key-down (`VK_TAB`).
            '\t' => return false,
            '\u{1b}' if self.field.text.trim().is_empty() => ctx.tx.send(AppEvent::CloseIsland),
            _ => {
                let before = self.field.text.clone();
                let changed = self.field.on_char(c, ctx.hwnd, true);
                if self.field.text == before {
                    return changed;
                }
                self.look();
            }
        }
        true
    }

    fn on_key(&mut self, key: VIRTUAL_KEY, ctx: &mut Ctx) -> bool {
        if key == VK_TAB {
            return self.complete_path();
        }
        if key == VK_RETURN && ctrl_only_held() {
            self.enter(if shift_held() { OpenMode::Admin } else { OpenMode::Show }, ctx);
            return true;
        }
        // When text is present, left/right/home/end/delete/Shift+Insert edit the query field;
        // when empty (`shows_recent()`), left/right navigate the 2-column recent grid.
        if !self.shows_recent() || !matches!(key, VK_LEFT | VK_RIGHT) {
            let before = self.field.text.clone();
            if self.field.on_key(key, ctx.hwnd, true) {
                if self.field.text != before {
                    self.look();
                }
                return true;
            }
        }
        let to = if self.shows_recent() {
            moved_across(self.selected, key, self.rows, self.found.len())
        } else {
            moved(self.selected, key, self.rows, self.found.len())
        };
        let Some(to) = to else { return false };
        if to == self.selected {
            return false;
        }
        self.selected = to;
        (self.web_meant, self.failed) = (true, None);
        true
    }

    fn on_wheel(&mut self, delta: i32) -> bool {
        // The wheel moves the selection, a row a notch.
        let key = if delta > 0 { VK_UP } else { VK_DOWN };
        let to = moved(self.selected, key, self.rows, self.found.len());
        let changed = to.is_some_and(|t| t != self.selected);
        self.selected = to.unwrap_or(self.selected);
        if changed {
            (self.web_meant, self.failed) = (true, None);
        }
        changed
    }

    fn holds_open(&self) -> bool {
        self.field.has_keyboard()
    }

    fn on_event(&mut self, e: &AppEvent, ctx: &mut Ctx) -> bool {
        let AppEvent::Search(news) = e else { return false };
        match news {
            News::Apps(list) => {
                self.apps = list.clone();
                self.refresh();
            }
            News::Files { asked, paths } => {
                if *asked != self.asked {
                    return false;
                }
                if paths.is_none() {
                    self.no_files = true;
                } else if super::index::has_query(&self.field.text) {
                    self.no_files = false;
                }
                self.files = paths.clone().unwrap_or_default();
                self.refresh();
            }
            News::Icon { of, size, pixels } => match upload_pbgra(ctx.dev, size.0, size.1, pixels) {
                Ok(bmp) => {
                    self.icons.insert(of.clone(), bmp);
                }
                Err(e) => log::debug(&format!("search icon failed: {e}")),
            },
            News::Path { asked, query, listing } => {
                if *asked != self.asked || *query != self.field.text {
                    return false;
                }
                self.path_query = Some(query.clone());
                self.path_listing = Some(listing.clone());
                self.refresh();
            }
            News::Audio(vol) => {
                self.cmd_state.audio = match vol {
                    Some((pct, muted)) => AudioState::Ready(*pct, *muted),
                    None => AudioState::Unavailable,
                };
                self.refresh();
            }
            News::Brightness(val) => {
                self.bright_supported = Some(val.is_some());
                self.cmd_state.brightness = *val;
                self.refresh();
            }
            News::LightTheme(light) => {
                self.cmd_state.light_theme = Some(*light);
                self.refresh();
            }
            News::AdminDone { asked, index, found, outcome } => match outcome {
                AdminOutcome::Opened => {
                    self.recent.add(found);
                    if *asked == self.asked {
                        self.field.let_go();
                        ctx.tx.send(AppEvent::CloseIsland);
                    }
                }
                AdminOutcome::Cancelled => {
                    // UAC cancelled: keep the island open with no error, only if this search is still active.
                    if *asked == self.asked {
                        self.failed = None;
                        self.field.focus(ctx.hwnd);
                    }
                }
                AdminOutcome::Failed => {
                    if *asked == self.asked {
                        self.selected = (*index).min(self.found.len().saturating_sub(1));
                        self.failed = Some(k!("Couldn't be opened"));
                    }
                }
            },
            News::CommandDone { cmd, ok, volume, brightness, light_theme } => {
                if let Some((pct, muted)) = volume {
                    self.cmd_state.audio = AudioState::Ready(*pct, *muted);
                }
                if let Some(b) = brightness {
                    self.bright_supported = Some(true);
                    self.cmd_state.brightness = Some(*b);
                }
                if let Some(light) = light_theme {
                    self.cmd_state.light_theme = Some(*light);
                }
                if !*ok {
                    self.failed = Some(if matches!(cmd, Command::AddNote(_) | Command::AddTodo(_)) {
                        k!("It couldn't be saved")
                    } else {
                        k!("Couldn't be opened")
                    });
                } else if matches!(cmd, Command::AddNote(_) | Command::AddTodo(_))
                    || (matches!(cmd, Command::SetTheme { .. }) && commands::rows(&self.field.text, &self.cmd_state).is_empty())
                {
                    self.field.clear();
                    self.look();
                } else {
                    self.refresh();
                }
            }
            News::NoteAdded(_) | News::TodoAdded(_) => return false,
            News::SnippetsSaved { ok, list } => {
                if let Some(list) = list {
                    self.snippets.set(list.clone(), self.snippets_path.as_deref());
                }
                if !*ok {
                    self.failed = Some(k!("It couldn't be saved"));
                } else {
                    self.field.clear();
                    self.look();
                }
            }
            News::ProfilesSaved { ok, list } => {
                if let Some(list) = list {
                    self.profiles.set(list.clone(), self.profiles_path.as_deref());
                }
                if !*ok {
                    self.failed = Some(k!("It couldn't be saved"));
                } else {
                    self.field.clear();
                    self.look();
                }
            }
            News::ProfileLaunched { name, opened, total } => {
                self.pending_popups.push(PopupKind::Note {
                    glyph: GLYPH_PROFILE,
                    title: name.clone(),
                    detail: profiles::launch_summary(*opened, *total),
                });
                return false;
            }
        }
        true
    }

    fn take_popups(&mut self) -> Vec<PopupKind> {
        std::mem::take(&mut self.pending_popups)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_fits_five_rows_at_the_default_height_and_fills_the_list() {
        // The island's default open height (260) less the tabs, margins,
        // search field and the "Recent" line.
        let room = 260.0 - 40.0 - 6.0 - 16.0 - FIELD_H - FIELD_GAP - RECENT_HEAD;
        let (rows, h) = recent_fit(room);
        assert_eq!(rows, 5);
        assert!((rows as f32 * h - room).abs() < 0.01, "no gap under the last row");
        assert_eq!(recent_fit(10.0).0, 1, "always one row");
    }

    #[test]
    fn the_selected_row_is_always_on_view() {
        assert_eq!(scrolled(0, 0, 5, 12), 0);
        assert_eq!(scrolled(0, 5, 5, 12), 1);
        assert_eq!(scrolled(4, 2, 5, 12), 2);
        // A shorter list never leaves empty rows below it.
        assert_eq!(scrolled(7, 2, 5, 3), 0);
    }

    #[test]
    fn keys_move_the_selection_and_stop_at_the_ends() {
        assert_eq!(moved(0, VK_DOWN, 5, 3), Some(1));
        assert_eq!(moved(2, VK_DOWN, 5, 3), Some(2));
        assert_eq!(moved(0, VK_UP, 5, 3), Some(0));
        assert_eq!(moved(1, VK_NEXT, 5, 12), Some(6));
        assert_eq!(moved(0, VK_DOWN, 5, 0), None);
        assert_eq!(moved(0, VIRTUAL_KEY(0x41), 5, 3), None);
    }

    #[test]
    fn left_and_right_go_to_the_other_column_if_there_is_a_row() {
        assert_eq!(moved_across(1, VK_RIGHT, 5, 10), Some(6));
        assert_eq!(moved_across(6, VK_LEFT, 5, 10), Some(1));
        assert_eq!(moved_across(3, VK_RIGHT, 5, 7), Some(3));
        assert_eq!(moved_across(1, VK_LEFT, 5, 7), Some(1));
        assert_eq!(moved_across(4, VK_DOWN, 5, 7), Some(5));
    }

    fn opened(names: &[&str]) -> SearchPanel {
        let mut s = SearchPanel::new();
        for n in names.iter().rev() {
            s.recent.add(&Found { name: n.to_string(), detail: String::new(), target: Target::File(format!("D:\\{n}")) });
        }
        s.refresh();
        s
    }

    #[test]
    fn a_recent_error_leaves_the_name_and_clears_when_selection_moves() {
        let mut s = opened(&["first.pdf", "second.pdf"]);
        s.failed = Some("Couldn't be opened");
        assert_eq!(s.recent_title(), tr("Couldn't be opened"));
        assert_eq!(s.found[0].shown_name(), "first.pdf");
        assert!(s.on_wheel(-120));
        assert_eq!(s.recent_title(), tr("Recent"));
    }

    #[test]
    fn what_was_opened_shows_until_something_is_typed() {
        let mut s = opened(&["b.txt", "a.txt"]);
        assert_eq!(s.found.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["b.txt", "a.txt"]);
        s.field.text = "bluetooth".into();
        s.look();
        assert!(s.found.iter().all(|f| f.name != "b.txt"));
        s.field.text.clear();
        s.look();
        assert_eq!(s.found.len(), 2);
    }

    /// Run with NP_SHOTS set to look at it.
    #[test]
    fn ten_fit_and_each_can_be_opened_or_taken_off() {
        let names = ["Holiday plan.docx", "A file with quite a long name that has to be cut somewhere.pdf", "Budget.xlsx", "Photos", "Song.mp3", "Notes.txt", "Invoice.pdf", "Report.docx", "Slides.pptx", "Plan.png"];
        let mut s = opened(&names);
        let mut hits = Vec::new();
        crate::ui::painter::shot::take("search-recent", 528, 198, |p| s.draw(p, RectF { x: 0.0, y: 0.0, w: 528.0, h: 198.0 }, &mut hits));
        let has = |a: SearchAction| hits.iter().any(|h| matches!(&h.action, Action::Search(b) if *b == a));
        assert!(has(SearchAction::Open(9)) && has(SearchAction::Forget(9)) && has(SearchAction::ForgetAll));
        assert!(hits.iter().all(|h| h.rect.y + h.rect.h <= 198.0));
    }

    #[test]
    fn the_web_row_is_only_meant_when_gone_to() {
        let mut s = SearchPanel::new();
        s.field.text = "my salary".into();
        s.look();
        assert!(s.found.len() == 1 && s.waits_for_word());
        s.web_meant = true;
        assert!(!s.waits_for_word());
        // Typing on takes it back; a file needs no second word.
        s.look();
        assert!(s.waits_for_word());
        s.files = vec!["D:\\my salary.xlsx".into()];
        s.refresh();
        assert!(!s.waits_for_word());
    }

    #[test]
    fn typing_finds_at_once_and_late_answers_are_dropped() {
        let mut s = SearchPanel::new();
        s.apps = vec![AppItem { name: "Notepad".into(), id: "n".into() }];
        s.field.text = "note".into();
        s.look();
        assert_eq!(s.found[0].name, "Notepad");
        s.files = vec!["D:\\notes.txt".into(), "D:\\other.txt".into()];
        s.look();
        assert_eq!(s.files, ["D:\\notes.txt"]);
        assert_eq!(s.asked, 2);
    }

    #[test]
    fn tab_completes_a_selected_folder_suggestion_in_the_panel() {
        let mut s = SearchPanel::new();
        s.field.text = r"C:\Users\Pub".into();
        s.path_dir = Some(r"C:\Users\".into());
        s.path_listing = Some(PathListing {
            direct: None,
            entries: vec![pathopen::PathEntry { path: r"C:\Users\Public".into(), name: "Public".into(), is_dir: true }],
        });
        s.refresh();
        assert!(s.complete_path());
        assert_eq!(s.field.text, r"C:\Users\Public\");
        // Tab does nothing when a regular result is selected.
        s.field.text = "bluetooth".into();
        s.look();
        assert!(!s.complete_path());
    }

    #[test]
    fn typing_further_in_the_same_folder_refilters_and_drops_stale_direct_row() {
        let mut s = SearchPanel::new();
        s.field.text = r"C:\Users\P".into();
        s.path_dir = Some(r"C:\Users\".into());
        s.path_query = Some(r"C:\Users\P".into());
        s.path_listing = Some(PathListing {
            direct: Some(true),
            entries: vec![
                pathopen::PathEntry { path: r"C:\Users\Photos".into(), name: "Photos".into(), is_dir: true },
                pathopen::PathEntry { path: r"C:\Users\Public".into(), name: "Public".into(), is_dir: true },
                pathopen::PathEntry { path: r"C:\Users\plan.txt".into(), name: "plan.txt".into(), is_dir: false },
            ],
        });
        s.refresh();
        assert_eq!(s.found.len(), 4);

        // Typing another letter in the same folder refilters immediately and hides the stale direct row.
        s.field.text = r"C:\Users\Pu".into();
        s.look();
        let names: Vec<&str> = s.found.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["Public\\"]);
        assert_eq!(s.path_query, None);
    }

    #[test]
    fn admin_check_rejects_non_elevatable_rows_with_a_warning() {
        let mut s = SearchPanel::new();
        s.found = vec![
            Found { name: "Public\\".into(), detail: tr("Folder").into(), target: Target::File(r"C:\Users\Public".into()) },
            Found { name: "notes.txt".into(), detail: tr("File").into(), target: Target::File(r"C:\Users\notes.txt".into()) },
            Found { name: "Open https://github.com".into(), detail: k!("Link").into(), target: Target::Link("https://github.com".into()) },
            Found { name: "Mute".into(), detail: "Volume 50%".into(), target: Target::Command(Command::ToggleMute) },
            Found { name: "Display".into(), detail: k!("Settings").into(), target: Target::Page("ms-settings:display") },
            Found { name: "Search the web".into(), detail: String::new(), target: Target::Web("rust".into()) },
            Found { name: "Terminal".into(), detail: k!("App").into(), target: Target::App("Microsoft.WindowsTerminal_8wekyb3d8bbwe!App".into()) },
            Found { name: "cmd.exe".into(), detail: tr("File").into(), target: Target::File(r"C:\Windows\System32\cmd.exe".into()) },
        ];
        for i in 0..6 {
            s.failed = None;
            assert!(!s.check_admin(i), "row {i} must not elevate");
            assert_eq!(s.selected, i);
            assert_eq!(s.failed, Some("This can't be opened as administrator"));
        }
        for i in 6..8 {
            s.failed = None;
            assert!(s.check_admin(i), "row {i} can elevate");
            assert_eq!(s.failed, None);
        }
    }

    #[test]
    fn folder_suggestions_use_the_folder_glyph_and_files_use_the_file_glyph() {
        let dir_suggestion = Found { name: "Projects\\".into(), detail: tr("Folder").into(), target: Target::File(r"D:\Demo\Projects".into()) };
        let direct_dir = Found { name: r"C:\Users\Public".into(), detail: tr("Folder").into(), target: Target::File(r"C:\Users\Public".into()) };
        let unc = Found { name: r"\\server\share".into(), detail: tr("Network path").into(), target: Target::File(r"\\server\share".into()) };
        let file = Found { name: "plan.docx".into(), detail: tr("File").into(), target: Target::File(r"D:\Demo\plan.docx".into()) };
        assert_eq!(glyph_of(&dir_suggestion), GLYPH_FOLDER);
        assert_eq!(glyph_of(&direct_dir), GLYPH_FOLDER);
        assert_eq!(glyph_of(&unc), GLYPH_FOLDER);
        assert_eq!(glyph_of(&file), GLYPH_FILE);
    }

    #[test]
    #[ignore = "a picture for the README"]
    fn picture_search() {
        let mut s = opened(&["Holiday plan.docx", "Budget.xlsx", "Photos", "Evening.mp3", "Notes.txt", "Invoice.pdf", "Report.docx", "Slides.pptx"]);
        crate::ui::painter::shot::tab(PanelId::Search, |p, area, hits| s.draw(p, area, hits));
    }

    /// A Search tab with `text` typed and made-up data; nothing is read from the PC.
    fn typed_for_picture(text: &str, listing: Option<PathListing>, state: CommandState) -> SearchPanel {
        let mut s = SearchPanel::new();
        s.apps = vec![
            AppItem { name: "Calendar".into(), id: "id-calendar".into() },
            AppItem { name: "Paint".into(), id: "id-paint".into() },
        ];
        s.field.text = text.into();
        s.path_listing = listing;
        s.cmd_state = state;
        s.refresh();
        s
    }

    #[test]
    #[ignore = "a picture"]
    fn picture_search_turanium_link() {
        let mut s = typed_for_picture("github.com", None, CommandState::default());
        assert!(matches!(s.found[0].target, Target::Link(_)));
        crate::ui::painter::shot::tab_as("search-turanium-link", PanelId::Search, |p, area, hits| s.draw(p, area, hits));
    }

    #[test]
    #[ignore = "a picture"]
    fn picture_search_turanium_path() {
        let entry = |name: &str, is_dir: bool| pathopen::PathEntry { path: format!(r"D:\Demo\{name}"), name: name.into(), is_dir };
        let listing = PathListing {
            direct: None,
            entries: vec![entry("Projects", true), entry("Photos", true), entry("Plans", true), entry("plan-2027.docx", false), entry("price list.xlsx", false)],
        };
        let mut s = typed_for_picture(r"D:\Demo\P", Some(listing), CommandState::default());
        assert!(s.found.iter().all(|f| !matches!(f.target, Target::Web(_))));
        crate::ui::painter::shot::tab_as("search-turanium-path", PanelId::Search, |p, area, hits| s.draw(p, area, hits));
    }

    #[test]
    #[ignore = "a picture"]
    fn picture_search_turanium_volume() {
        let state = CommandState { audio: AudioState::Ready(55, false), brightness: Some(70), light_theme: Some(true), ..CommandState::default() };
        let mut s = typed_for_picture("ses 40", None, state);
        assert_eq!(s.found[0].target, Target::Command(Command::SetVolume(40)));
        crate::ui::painter::shot::tab_as("search-turanium-volume", PanelId::Search, |p, area, hits| s.draw(p, area, hits));
    }

    #[test]
    #[ignore = "a picture"]
    fn picture_search_turanium_dark() {
        let state = CommandState { audio: AudioState::Ready(55, false), brightness: Some(70), light_theme: Some(true), ..CommandState::default() };
        let mut s = typed_for_picture("karanlık", None, state);
        assert_eq!(s.found[0].target, Target::Command(Command::SetTheme { light: false }));
        crate::ui::painter::shot::tab_as("search-turanium-dark", PanelId::Search, |p, area, hits| s.draw(p, area, hits));
    }

    #[test]
    #[ignore = "a picture"]
    fn picture_search_snippets() {
        let mut s = SearchPanel::new();
        s.now_override = Some(snippets::LocalDateTime { year: 2026, month: 12, day: 16, hour: 10, minute: 30 });
        s.snippets.set(
            vec![
                snippets::Snippet { key: ";imza".into(), text: "Saygılarımla,\nÖrnek Kullanıcı".into() },
                snippets::Snippet { key: ";mail".into(), text: "ornek@example.com".into() },
                snippets::Snippet { key: ";adres".into(), text: "Cumhuriyet Cad. No: 10, Kadıköy".into() },
            ],
            None,
        );
        s.field.text = ";".into();
        s.refresh();
        assert!(matches!(s.found[0].target, Target::Snippet(_)));
        crate::ui::painter::shot::tab_as("search-snippets", PanelId::Search, |p, area, hits| s.draw(p, area, hits));
    }

    #[test]
    #[ignore = "a picture"]
    fn picture_search_profiles() {
        let mut s = SearchPanel::new();
        s.profiles.set(
            vec![
                profiles::Profile {
                    name: "Kodlama".into(),
                    items: vec![
                        profiles::ProfileItem { target: "https://github.com".into(), label: String::new(), layout: None },
                        profiles::ProfileItem { target: r"D:\Demo\Projects".into(), label: String::new(), layout: Some("left-half".into()) },
                    ],
                },
                profiles::Profile {
                    name: "Toplantı".into(),
                    items: vec![profiles::ProfileItem { target: "https://meet.example.com".into(), label: String::new(), layout: None }],
                },
            ],
            None,
        );
        s.field.text = "profil".into();
        s.refresh();
        assert!(matches!(s.found[0].target, Target::Profile(_)));
        crate::ui::painter::shot::tab_as("search-profiles", PanelId::Search, |p, area, hits| s.draw(p, area, hits));
    }

    #[test]
    #[ignore = "a picture"]
    fn picture_search_windows() {
        let state = CommandState {
            window: Some(commands::WindowState {
                hwnd: 1,
                topmost: false,
                multi_monitor: true,
                keys: crate::config::WindowKeys::CtrlAlt,
            }),
            ..CommandState::default()
        };
        let mut s = typed_for_picture("pencere", None, state);
        assert_eq!(s.found[0].target, Target::Command(Command::Window(crate::window::arrange::Action::LeftHalf)));
        crate::ui::painter::shot::tab_as("search-windows", PanelId::Search, |p, area, hits| s.draw(p, area, hits));
    }
}
