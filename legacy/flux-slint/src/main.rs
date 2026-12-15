// Release derlemesinde konsol penceresi açılmasın.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod apps;
mod audio;
mod calc;
mod clipboard;
mod display;
mod filesearch;
mod focus;
mod hwmon;
mod install;
mod media;
mod notes;
mod pathopen;
mod profiles;
mod snippets;
mod theme;
mod url;
mod usage;
mod win;
mod winmgmt;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use slint::winit_030::{EventResult, WinitWindowAccessor, winit};
use slint::{ComponentHandle, Image, ModelRc, Rgba8Pixel, SharedPixelBuffer, SharedString, Timer, TimerMode, VecModel};
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

const DEFAULT_TOOLTIP: &str = "Flux · Alt+Space";

slint::include_modules!();

struct App {
    ui: Bar,
    index: Arc<RwLock<Vec<apps::AppEntry>>>,
    /// Son indeks taramasının başladığı an; en fazla dakikada bir taranır.
    index_built: Cell<Option<Instant>>,
    /// Flux'tan açılan uygulamaların sayacı (aramada sık açılanlar öne çıkar).
    launches: RefCell<apps::Launches>,
    items: RefCell<Vec<Item>>,
    usage: RefCell<usage::UsageMeter>,
    usage_timer: Timer,
    /// Sistem donanım izleyicisi; yalnızca pencere açıkken kaynak tutar.
    hwmon: RefCell<hwmon::HwMonitor>,
    media: media::Media,
    /// Pencere açıkken medya ilerlemesini ve donanım kutusunu saniyede bir günceller.
    media_timer: Timer,
    cover_version: Cell<u64>,
    cover: RefCell<Image>,
    hidden_at: RefCell<Option<Instant>>,
    /// Pano geçmişi modu (Ctrl+Alt+V).
    clip_mode: Cell<bool>,
    /// Flux açılmadan önce öndeki pencere; yapıştırma oraya yapılır.
    prev_window: Cell<isize>,
    /// Deneme modu (--show): odak kaybında gizlenme.
    pinned: bool,
    /// Parlaklık denetimi var mı? `None`: henüz denenmedi (ilk parlaklık
    /// komutunda tembelce denenir, sonra bellekte kalır).
    bright_supported: Cell<Option<bool>>,
    /// Son okunan/ayarlanan parlaklık.
    bright_value: Cell<Option<u8>>,
    /// Değer bu açılışta okundu mu? (her açılışta bayatlar; okuma yalnızca
    /// kullanıcı parlaklık yazınca yapılır)
    bright_fresh: Cell<bool>,
    /// Bir WMI iş parçacığı çalışıyor mu?
    bright_busy: Cell<bool>,
    /// Son başarısız ayar: (eylem kimliği, kısa hata). Bir sonraki tazelemede
    /// o öğenin alt satırında gösterilir.
    setting_error: RefCell<Option<(String, String)>>,
    /// Son başarısız yönetici başlatması: (hedef, kısa hata).
    app_error: RefCell<Option<(String, String)>>,
    /// Metin kısaltmaları önbelleği (`%APPDATA%\Flux\kisaltmalar.txt`).
    snippets: RefCell<snippets::Snippets>,
    /// Hızlı notlar ve yapılacaklar önbelleği (`%APPDATA%\Flux\notlar.md`).
    notes: RefCell<notes::Notes>,
    /// Çalışma alanı profilleri önbelleği (`%APPDATA%\Flux\profiller.txt`).
    profiles: RefCell<profiles::Profiles>,
    /// Odak zamanlayıcısı durumu (yalnızca oturum varken tek seferlik zamanlayıcı bekler).
    focus: RefCell<focus::Focus>,
    focus_timer: Timer,
    /// Dosya arama gecikme zamanlayıcısı (250 ms) ve son sorgu durumu.
    file_timer: Timer,
    file_search: RefCell<FileSearchState>,
    /// İpucu metnini güncellemek için sistem tepsisi simgesi.
    tray: RefCell<Option<TrayIcon>>,
    /// Otomatik başlatma durumunu yansıtan işaretlenebilir tepsi öğesi.
    autostart_item: RefCell<Option<CheckMenuItem>>,
}

#[derive(Default)]
struct FileSearchState {
    pending: Option<String>,
    results_for: Option<String>,
    results: Vec<filesearch::FileResult>,
    searching: bool,
}

thread_local! {
    static APP: RefCell<Option<Rc<App>>> = const { RefCell::new(None) };
}

fn with_app(f: impl FnOnce(&Rc<App>)) {
    APP.with(|a| {
        if let Some(app) = a.borrow().as_ref() {
            f(app)
        }
    });
}

impl App {
    fn search(&self, q: &str) {
        if self.clip_mode.get() {
            return self.search_clipboard(q);
        }
        let q = q.trim();
        if filesearch::parse_query(q).is_none() {
            self.cancel_file_search();
        }
        let mut out = Vec::new();
        if !q.is_empty() {
            self.focus.borrow_mut().clear_done();
            if q.starts_with(';') {
                out = self.snippet_items(q);
            } else {
                let path_query = pathopen::parse(q);
                if let Some(pq) = &path_query {
                    out.extend(self.path_items(pq));
                }
                if let Some(addr) = url::detect(q) {
                    out.push(Item {
                        kind: "url".into(),
                        title: format!("Bağlantıyı aç: {addr}").into(),
                        subtitle: "Varsayılan tarayıcı".into(),
                        id: addr.into(),
                    });
                }
                let ql = q.to_lowercase();
                if ["pano", "clipboard", "kopyala"].iter().any(|w| w.starts_with(&ql)) {
                    out.push(Item {
                        kind: "mode-clip".into(),
                        title: "Pano geçmişi".into(),
                        subtitle: format!("{} öğe · Ctrl+Alt+V", clipboard::len()).into(),
                        id: SharedString::new(),
                    });
                }
                out.extend(self.media_commands(q));
                out.extend(self.window_commands(q));
                out.extend(self.settings_commands(q));
                out.extend(self.snippet_commands(q));
                out.extend(self.notes_commands(q));
                out.extend(self.profile_commands(q));
                out.extend(self.focus_commands(q));
                out.extend(self.file_commands(q));
                if let Some(v) = calc::eval(q) {
                    let text = calc::format(v);
                    out.push(Item {
                        kind: "calc".into(),
                        title: format!("= {text}").into(),
                        subtitle: "Hesap makinesi · Enter ile kopyala".into(),
                        id: text.into(),
                    });
                }
                let index = self.index.read().unwrap();
                let app_err = self.app_error.borrow();
                for i in apps::search(&index, q, 7, &self.launches.borrow()) {
                    let a = &index[i];
                    let subtitle = match app_err.as_ref() {
                        Some((id, msg)) if id == &a.target => format!("Olmadı: {msg}"),
                        _ => "Uygulama".to_string(),
                    };
                    out.push(Item {
                        kind: "app".into(),
                        title: a.name.as_str().into(),
                        subtitle: subtitle.into(),
                        id: a.target.as_str().into(),
                    });
                }
                if path_query.is_none() {
                    out.push(Item {
                        kind: "web".into(),
                        title: format!("Web'de ara: {q}").into(),
                        subtitle: "Varsayılan tarayıcı".into(),
                        id: q.into(),
                    });
                }
            }
        } else if let Some(item) = self.focus_done_item() {
            out.push(item);
        }
        self.ui.set_items(ModelRc::new(VecModel::from(out.clone())));
        self.ui.set_selected(0);
        *self.items.borrow_mut() = out;
    }

    fn activate(&self, i: usize) {
        let Some(item) = self.items.borrow().get(i).cloned() else { return };
        match item.kind.as_str() {
            "calc" => {
                let _ = clipboard_win::set_clipboard_string(&item.id);
                self.ui.set_query(item.id.clone());
                self.search(&item.id);
            }
            "app" => {
                if self.open(item.id.to_string()) {
                    self.record_launch(&item.id);
                }
            }
            "file" if !item.id.is_empty() => {
                self.open(item.id.to_string());
            }
            "url" | "path" => {
                self.open(item.id.to_string());
            }
            "web" => {
                self.open(format!("https://www.google.com/search?q={}", percent_encode(&item.id)));
            }
            "clip" => self.paste_clip(&item.id, true),
            "mode-clip" => self.set_clip_mode(true),
            "win" => {
                if let Some(action) = winmgmt::Action::from_id(&item.id) {
                    self.window_action(action);
                }
            }
            "setting" => self.apply_setting(&item.id),
            "snippet" => self.paste_text(&item.id, true),
            "snippet-edit" => self.open_snippets_file(),
            "note-add" => self.add_note(&item.id, false),
            "todo-add" => self.add_note(&item.id, true),
            "note-item" | "notes-open" => self.open_notes_file(),
            "todo-item" => self.toggle_todo(&item.id),
            "profile" => self.run_profile(&item.id),
            "profiles-edit" => self.open_profiles_file(),
            "focus-start" => self.start_focus_by_id(&item.id),
            "focus-stop" => self.stop_focus(),
            "focus-done" => {
                self.focus.borrow_mut().clear_done();
                self.start_focus_by_id(&item.id);
            }
            "media" => {
                match item.id.as_str() {
                    "toggle" => self.media.toggle(),
                    "next" => self.media.next(),
                    "previous" => self.media.previous(),
                    _ => {}
                }
                // Kartı göstermek için aramayı temizle.
                self.ui.set_query(SharedString::new());
                self.search("");
            }
            _ => {}
        }
    }

    /// Shift+Enter: pano/kısaltmayı yalnızca panoya kopyala; dosyayı Gezgin'de seçili aç.
    fn activate_alt(&self, i: usize) {
        let Some(item) = self.items.borrow().get(i).cloned() else { return };
        match item.kind.as_str() {
            "clip" => self.paste_clip(&item.id, false),
            "snippet" => self.paste_text(&item.id, false),
            "file" if !item.id.is_empty() => self.reveal_file(&item.id),
            "path" => self.reveal_file(&item.id),
            _ => self.activate(i),
        }
    }

    /// Ctrl+Shift+Enter: uygulama öğesini yönetici olarak aç; diğer türlerde normal aç.
    fn activate_admin(self: &Rc<Self>, i: usize) {
        let Some(item) = self.items.borrow().get(i).cloned() else { return };
        if item.kind.as_str() != "app" {
            self.activate(i);
            return;
        }
        *self.app_error.borrow_mut() = None;
        self.hide();
        let target = item.id.to_string();
        match win::shell_open_admin(&target) {
            Ok(true) => {
                log(&format!("open admin {target}"));
                self.record_launch(&item.id);
            }
            Ok(false) => {
                log(&format!("open admin iptal edildi: {target}"));
            }
            Err(e) => {
                log(&e);
                *self.app_error.borrow_mut() = Some((target, short_error(&e)));
                let q = self.ui.get_query();
                self.search(&q);
                let n = self.items.borrow().len() as i32;
                if n > 0 {
                    self.ui.set_selected((i as i32).clamp(0, n - 1));
                }
                self.present_window();
            }
        }
    }

    fn search_clipboard(&self, q: &str) {
        let out: Vec<Item> = clipboard::search(q, 8)
            .into_iter()
            .map(|e| {
                let chars = e.text.chars().count();
                let lines = e.text.lines().count();
                let size = if lines > 1 { format!("{lines} satır") } else { format!("{chars} karakter") };
                Item {
                    kind: "clip".into(),
                    title: clipboard::preview(&e.text, 90).into(),
                    subtitle: format!("{} · {size}", clipboard::ago(e.at)).into(),
                    id: e.id.to_string().into(),
                }
            })
            .collect();
        self.ui.set_items(ModelRc::new(VecModel::from(out.clone())));
        self.ui.set_selected(0);
        *self.items.borrow_mut() = out;
    }

    fn set_clip_mode(&self, on: bool) {
        if on {
            self.focus.borrow_mut().clear_done();
        }
        self.clip_mode.set(on);
        self.ui.set_clip_mode(on);
        if on {
            self.update_clip_placeholder();
            self.ui.set_hint("Enter yapıştır   Shift+Enter kopyala   Esc kapat".into());
        } else {
            self.ui.set_placeholder("Uygulama ara, hesapla ya da web'de ara…".into());
            self.ui.set_hint("↑↓ seç   Enter aç   Ctrl+Shift+Enter yönetici   Esc kapat".into());
        }
        self.ui.set_query(SharedString::new());
        self.search("");
    }

    fn update_clip_placeholder(&self) {
        let n = clipboard::len();
        self.ui.set_placeholder(if n == 0 {
            "Pano geçmişi boş: bir şey kopyala".into()
        } else {
            format!("Pano geçmişinde ara ({n} öğe)…").into()
        });
    }

    /// Metni panoya koy; `paste` ise önceki pencereye geri dönüp Ctrl+V gönder.
    fn paste_text(&self, text: &str, paste: bool) {
        let _ = clipboard_win::set_clipboard_string(text);
        self.hide();
        if paste {
            let prev = self.prev_window.get();
            // Önce pencere öne gelsin, sonra tuş gönderilsin.
            Timer::single_shot(Duration::from_millis(50), move || {
                win::focus_window(prev);
                Timer::single_shot(Duration::from_millis(60), win::send_paste);
            });
        }
    }

    /// Öğeyi panoya koy; `paste` ise önceki pencereye geri dönüp Ctrl+V gönder.
    fn paste_clip(&self, id: &str, paste: bool) {
        let Some(text) = id.parse().ok().and_then(clipboard::get) else { return };
        self.paste_text(&text, paste);
    }

    /// `;` ile başlayan sorgu için kısaltmaları listeler (en fazla 8).
    fn snippet_items(&self, q: &str) -> Vec<Item> {
        let dt = snippets::local_now();
        let matches = self.snippets.borrow_mut().search(q, dt, log);
        matches
            .into_iter()
            .map(|m| Item {
                kind: "snippet".into(),
                title: m.key.into(),
                subtitle: m.preview.into(),
                id: m.text.into(),
            })
            .collect()
    }

    /// "kısaltmalar" / "kisaltma" yazınca kısaltma dosyasını düzenleyicide açma öğesi.
    fn snippet_commands(&self, q: &str) -> Vec<Item> {
        if !snippets::matches_edit_command(q) {
            return Vec::new();
        }
        vec![Item {
            kind: "snippet-edit".into(),
            title: "Kısaltmaları düzenle".into(),
            subtitle: "kisaltmalar.txt · varsayılan düzenleyicide aç".into(),
            id: SharedString::new(),
        }]
    }

    fn open_snippets_file(&self) {
        match snippets::ensure_file() {
            Ok(path) => {
                self.open(path.to_string_lossy().into_owned());
            }
            Err(e) => log(&format!("kisaltmalar.txt açılamadı: {e}")),
        }
    }

    /// "not <metin>", "yap <metin>", "notlar" veya "yapilacaklar" komutları.
    fn notes_commands(&self, q: &str) -> Vec<Item> {
        let Some(cmd) = notes::parse_query(q) else {
            return Vec::new();
        };
        match cmd {
            notes::NotesQuery::AddNote(text) => vec![Item {
                kind: "note-add".into(),
                title: format!("Not ekle: {text}").into(),
                subtitle: "notlar.md dosyasına ekle · Enter ile kaydet".into(),
                id: text.into(),
            }],
            notes::NotesQuery::AddTodo(text) => vec![Item {
                kind: "todo-add".into(),
                title: format!("Yapılacak ekle: {text}").into(),
                subtitle: "notlar.md · yapılacaklar listesine ekle".into(),
                id: text.into(),
            }],
            notes::NotesQuery::List => {
                let recent = self.notes.borrow_mut().recent(log);
                let mut out: Vec<Item> = recent
                    .into_iter()
                    .map(|e| match e {
                        notes::NoteEntry::Note { timestamp, text } => Item {
                            kind: "note-item".into(),
                            title: text.into(),
                            subtitle: match timestamp {
                                Some(ts) => format!("Not · {ts}").into(),
                                None => "Not".into(),
                            },
                            id: SharedString::new(),
                        },
                        notes::NoteEntry::Todo { done, text, occ } => {
                            let mark = if done { "[x]" } else { "[ ]" };
                            let sub = if done {
                                "Yapılacak · tamamlandı · Enter ile geri al"
                            } else {
                                "Yapılacak · Enter ile tamamla"
                            };
                            Item {
                                kind: "todo-item".into(),
                                title: format!("{mark} {text}").into(),
                                subtitle: sub.into(),
                                id: notes::NoteEntry::todo_id(done, occ, &text).into(),
                            }
                        }
                    })
                    .collect();
                out.push(Item {
                    kind: "notes-open".into(),
                    title: "Notları aç".into(),
                    subtitle: "notlar.md dosyasını düzenleyicide aç".into(),
                    id: SharedString::new(),
                });
                out
            }
        }
    }

    fn add_note(&self, text: &str, is_todo: bool) {
        let line = if is_todo {
            notes::format_todo_line(text)
        } else {
            notes::format_note_line(snippets::local_now(), text)
        };
        if let Err(e) = self.notes.borrow_mut().append_line(&line) {
            log(&format!("notlar.md yazılamadı: {e}"));
        }
        self.ui.set_query(SharedString::new());
        self.search("");
    }

    fn toggle_todo(&self, id: &str) {
        if let Err(e) = self.notes.borrow_mut().toggle_todo(id) {
            log(&format!("yapılacak güncellenemedi: {e}"));
        }
        self.refresh_query();
    }

    fn open_notes_file(&self) {
        match notes::ensure_file() {
            Ok(path) => {
                self.open(path.to_string_lossy().into_owned());
            }
            Err(e) => log(&format!("notlar.md açılamadı: {e}")),
        }
    }

    /// "profil", "profiller" veya "profil <ad>" komutları.
    fn profile_commands(&self, q: &str) -> Vec<Item> {
        let Some(pq) = profiles::parse_query(q) else {
            return Vec::new();
        };
        let matches = self.profiles.borrow_mut().search(&pq, log);
        let mut out: Vec<Item> = matches
            .into_iter()
            .map(|p| Item {
                kind: "profile".into(),
                title: format!("Profil: {}", p.name).into(),
                subtitle: format!("{} öğe", p.items.len()).into(),
                id: p.name.into(),
            })
            .collect();
        out.push(Item {
            kind: "profiles-edit".into(),
            title: "Profilleri düzenle".into(),
            subtitle: "profiller.txt · varsayılan düzenleyicide aç".into(),
            id: SharedString::new(),
        });
        out
    }

    fn open_profiles_file(&self) {
        match profiles::ensure_file() {
            Ok(path) => {
                self.open(path.to_string_lossy().into_owned());
            }
            Err(e) => log(&format!("profiller.txt açılamadı: {e}")),
        }
    }

    fn run_profile(&self, name: &str) {
        let profile = self.profiles.borrow_mut().find(name, log);
        self.hide();
        let Some(profile) = profile else {
            log(&format!("profil bulunamadı: {name}"));
            return;
        };
        for entry in profile.items {
            match entry.layout {
                None => match win::shell_open(&entry.target) {
                    Ok(()) => log(&format!("profil açıldı: {}", entry.target)),
                    Err(e) => log(&e),
                },
                Some(action) => {
                    let fallback_stem = profiles::exe_stem(&entry.target);
                    let excluded = fallback_stem
                        .as_deref()
                        .map(win::existing_windows_by_exe_stem)
                        .unwrap_or_default();
                    match win::shell_open_with_pid(&entry.target) {
                        Ok(Some(pid)) => {
                            log(&format!("profil açıldı (pid {pid}): {}", entry.target));
                            schedule_profile_snap(pid, fallback_stem, excluded, action, entry.target, 0);
                        }
                        Ok(None) if fallback_stem.is_some() => {
                            log(&format!(
                                "profil açıldı (pid alınamadı, yedek arama denenecek): {}",
                                entry.target
                            ));
                            schedule_profile_snap(0, fallback_stem, excluded, action, entry.target, 0);
                        }
                        Ok(None) => {
                            log(&format!("profil açıldı (pid alınamadı, yerleşim atlandı): {}", entry.target));
                        }
                        Err(e) => log(&e),
                    }
                }
            }
        }
    }

    fn cancel_file_search(&self) {
        self.file_timer.stop();
        *self.file_search.borrow_mut() = FileSearchState::default();
    }

    /// `dosya <metin>` veya `?<metin>` (en az 2 karakter) için Windows Arama dizini öğeleri.
    fn file_commands(&self, q: &str) -> Vec<Item> {
        let Some(term) = filesearch::parse_query(q) else {
            return Vec::new();
        };
        let mut state = self.file_search.borrow_mut();
        if state.results_for.as_deref() == Some(term) && !state.searching {
            if state.results.is_empty() {
                return vec![Item {
                    kind: "file-empty".into(),
                    title: "Dosya bulunamadı (yalnızca dizine eklenmiş klasörler aranır)".into(),
                    subtitle: "Windows Arama dizini".into(),
                    id: SharedString::new(),
                }];
            }
            return state
                .results
                .iter()
                .map(|f| Item {
                    kind: "file".into(),
                    title: f.name.as_str().into(),
                    subtitle: f.short_dir.as_str().into(),
                    id: f.path.as_str().into(),
                })
                .collect();
        }
        if state.searching && state.pending.as_deref() == Some(term) {
            return vec![Item {
                kind: "file-pending".into(),
                title: "Aranıyor…".into(),
                subtitle: format!("Windows Arama dizini: {term}").into(),
                id: SharedString::new(),
            }];
        }
        state.pending = Some(term.to_string());
        state.results_for = None;
        state.results.clear();
        state.searching = true;
        drop(state);

        let term_owned = term.to_string();
        self.file_timer.stop();
        self.file_timer.start(TimerMode::SingleShot, Duration::from_millis(250), move || {
            with_app(|a| a.start_file_search(term_owned.clone()));
        });

        vec![Item {
            kind: "file-pending".into(),
            title: "Aranıyor…".into(),
            subtitle: format!("Windows Arama dizini: {term}").into(),
            id: SharedString::new(),
        }]
    }

    fn start_file_search(&self, term: String) {
        if !self.is_visible() || self.clip_mode.get() {
            return;
        }
        let current = self.ui.get_query();
        if filesearch::parse_query(&current) != Some(term.as_str()) {
            return;
        }
        let should_run = {
            let state = self.file_search.borrow();
            state.searching && state.pending.as_deref() == Some(term.as_str())
        };
        if !should_run {
            return;
        }
        std::thread::spawn(move || {
            let res = filesearch::search(&term);
            let _ = slint::invoke_from_event_loop(move || {
                with_app(|a| a.finish_file_search(&term, res));
            });
        });
    }

    fn finish_file_search(&self, term: &str, res: Result<Vec<filesearch::FileResult>, String>) {
        let current = self.ui.get_query();
        if !self.is_visible()
            || self.clip_mode.get()
            || filesearch::parse_query(&current) != Some(term)
        {
            return;
        }
        let results = match res {
            Ok(list) => list,
            Err(e) => {
                log(&format!("dosya araması hatası: {e}"));
                Vec::new()
            }
        };
        {
            let mut state = self.file_search.borrow_mut();
            state.pending = None;
            state.results_for = Some(term.to_string());
            state.results = results;
            state.searching = false;
        }
        self.refresh_query();
    }

    fn reveal_file(&self, path: &str) {
        self.hide();
        match win::shell_select(path) {
            Ok(()) => log(&format!("reveal {path}")),
            Err(e) => log(&e),
        }
    }

    /// Tanınan yol için doğrudan açma öğesi ve en fazla 7 tamamlama önerisi üretir.
    fn path_items(&self, pq: &pathopen::PathQuery) -> Vec<Item> {
        let mut out = Vec::new();
        if pq.is_network {
            out.push(Item {
                kind: "path".into(),
                title: format!("Aç: {}", pq.path).into(),
                subtitle: "Ağ yolu".into(),
                id: pq.path.as_str().into(),
            });
            return out;
        }
        if let Ok(meta) = std::fs::metadata(&pq.path) {
            out.push(Item {
                kind: "path".into(),
                title: format!("Aç: {}", pq.path).into(),
                subtitle: if meta.is_dir() { "Klasör" } else { "Dosya" }.into(),
                id: pq.path.as_str().into(),
            });
        }
        for s in pathopen::suggestions(pq, 8)
            .into_iter()
            .filter(|s| !s.path.eq_ignore_ascii_case(&pq.path))
            .take(7)
        {
            let title = if s.is_dir { format!("{}\\", s.name) } else { s.name };
            let parent = std::path::Path::new(&s.path)
                .parent()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default();
            out.push(Item {
                kind: "path".into(),
                title: title.into(),
                subtitle: parent.into(),
                id: s.path.into(),
            });
        }
        out
    }

    /// "odak", "pomodoro", "odak 50", "mola", "mola 10" komutları.
    fn focus_commands(&self, q: &str) -> Vec<Item> {
        let Some(cmd) = focus::parse_command(q) else {
            return Vec::new();
        };
        let guard = self.focus.borrow();
        if let Some(active) = guard.active() {
            return vec![Item {
                kind: "focus-stop".into(),
                title: active.status_title(Instant::now()).into(),
                subtitle: "Çalışan oturum · Enter ile durdur".into(),
                id: SharedString::new(),
            }];
        }
        let sub = match cmd.kind {
            focus::FocusKind::Focus => "Odak zamanlayıcısı · Enter ile başlat",
            focus::FocusKind::Break => "Mola zamanlayıcısı · Enter ile başlat",
        };
        vec![Item {
            kind: "focus-start".into(),
            title: cmd.title().into(),
            subtitle: sub.into(),
            id: cmd.id().into(),
        }]
    }

    fn focus_done_item(&self) -> Option<Item> {
        let banner = self.focus.borrow().done()?;
        Some(Item {
            kind: "focus-done".into(),
            title: banner.title().into(),
            subtitle: banner.subtitle().into(),
            id: banner.next_command().id().into(),
        })
    }

    fn start_focus_by_id(&self, id: &str) {
        let Some(cmd) = focus::FocusCommand::from_id(id) else {
            return;
        };
        let now_mono = Instant::now();
        let now_local = snippets::local_now();
        let (sid, tooltip, minutes) = {
            let mut focus = self.focus.borrow_mut();
            let sess = focus.start(cmd, now_mono, now_local);
            (sess.id, sess.tray_tooltip(), cmd.minutes)
        };
        self.set_tray_tooltip(&tooltip);
        self.focus_timer.stop();
        self.focus_timer.start(
            TimerMode::SingleShot,
            Duration::from_secs(u64::from(minutes) * 60),
            move || with_app(|a| a.finish_focus(sid, minutes)),
        );
        log(&format!("odak başlatıldı: {} ({minutes} dk)", cmd.kind.label()));
        self.hide();
    }

    fn stop_focus(&self) {
        self.focus_timer.stop();
        if self.focus.borrow_mut().stop() {
            self.set_tray_tooltip(DEFAULT_TOOLTIP);
            log("odak durduruldu");
        }
        self.hide();
    }

    fn finish_focus(self: &Rc<Self>, id: u64, minutes: u32) {
        if !self.focus.borrow_mut().finish(id, minutes) {
            return;
        }
        self.set_tray_tooltip(DEFAULT_TOOLTIP);
        focus::beep();
        log(&format!("odak tamamlandı ({minutes} dk)"));
        if self.is_visible() {
            self.set_clip_mode(false);
            self.ui.set_query(SharedString::new());
            self.search("");
            self.ui.window().with_winit_window(|w| w.focus_window());
            self.ui.invoke_focus_input();
        } else {
            self.show_mode(false);
        }
    }

    fn set_tray_tooltip(&self, text: &str) {
        if let Some(tray) = self.tray.borrow().as_ref() {
            if let Err(e) = tray.set_tooltip(Some(text)) {
                log(&format!("tepsi ipucu güncellenemedi: {e}"));
            }
        }
    }

    /// "oynat", "sonraki", "önceki" gibi yazınca medya komutları.
    fn media_commands(&self, q: &str) -> Vec<Item> {
        const COMMANDS: &[(&str, &[&str])] = &[
            ("toggle", &["oynat", "duraklat", "durdur", "play", "pause", "müzik"]),
            ("next", &["sonraki", "ileri", "next", "skip"]),
            ("previous", &["önceki", "geri", "previous", "prev"]),
        ];
        let snap = self.media.snapshot();
        let q = q.to_lowercase();
        if !snap.has_session || q.chars().count() < 2 {
            return Vec::new();
        }
        let song = if snap.artist.is_empty() { snap.title.clone() } else { format!("{} – {}", snap.title, snap.artist) };
        COMMANDS
            .iter()
            .filter(|(_, words)| words.iter().any(|w| w.starts_with(&q)))
            .map(|(id, _)| {
                let title = match *id {
                    "toggle" if snap.playing => "Duraklat",
                    "toggle" => "Oynat",
                    "next" => "Sonraki parça",
                    _ => "Önceki parça",
                };
                Item {
                    kind: "media".into(),
                    title: format!("{title}: {song}").into(),
                    subtitle: format!("Medya · {}", snap.app).into(),
                    id: (*id).into(),
                }
            })
            .collect()
    }

    /// "sol yarı", "ortala", "pencere" gibi yazınca pencere komutları. Yalnızca
    /// Flux'tan önce öndeki pencere geçerli bir hedefse gösterilir.
    fn window_commands(&self, q: &str) -> Vec<Item> {
        use winmgmt::Action::*;
        // (eylem, başlık, kısayol, anahtar kelimeler)
        const COMMANDS: &[(winmgmt::Action, &str, &str, &[&str])] = &[
            (LeftHalf, "Sol yarıya yasla", "Ctrl+Alt+←", &["sol yarı", "left half", "left"]),
            (RightHalf, "Sağ yarıya yasla", "Ctrl+Alt+→", &["sağ yarı", "right half", "right"]),
            (TopHalf, "Üst yarıya yasla", "", &["üst yarı", "top half", "top"]),
            (BottomHalf, "Alt yarıya yasla", "", &["alt yarı", "bottom half", "bottom"]),
            (TopLeft, "Sol üst köşeye yasla", "", &["sol üst", "üst sol", "top left"]),
            (TopRight, "Sağ üst köşeye yasla", "", &["sağ üst", "üst sağ", "top right"]),
            (BottomLeft, "Sol alt köşeye yasla", "", &["sol alt", "alt sol", "bottom left"]),
            (BottomRight, "Sağ alt köşeye yasla", "", &["sağ alt", "alt sağ", "bottom right"]),
            (Maximize, "Büyüt / eski boyut", "Ctrl+Alt+↑", &["büyüt", "maximize", "maximise"]),
            (Center, "Ortala", "Ctrl+Alt+↓", &["ortala", "center", "centre"]),
            (NextMonitor, "Diğer monitöre taşı", "", &["diğer monitör", "monitör", "monitor", "next monitor"]),
            (ToggleTopmost, "Her zaman üstte", "", &["üstte tut", "her zaman üstte", "always on top", "pin", "sabitle"]),
        ];
        let q = apps::fold(q);
        if q.chars().count() < 2 {
            return Vec::new();
        }
        let prev = self.prev_window.get();
        if !winmgmt::is_valid_target(prev) {
            return Vec::new();
        }
        let all = "pencere".starts_with(&q) || "window".starts_with(&q);
        COMMANDS
            .iter()
            .filter(|(_, _, _, words)| all || words.iter().any(|w| apps::fold(w).starts_with(&q)))
            .map(|(action, title, key, _)| {
                let title = match action {
                    ToggleTopmost if winmgmt::is_topmost(prev) => "Her zaman üstte: kapat",
                    ToggleTopmost => "Her zaman üstte: aç",
                    _ => *title,
                };
                Item {
                    kind: "win".into(),
                    title: title.into(),
                    subtitle: if key.is_empty() { "Pencere".into() } else { format!("Pencere · {key}").into() },
                    id: action.id().into(),
                }
            })
            .collect()
    }

    /// Komut çubuğunu gizle, sonra eylemi önceki pencereye uygula.
    fn window_action(&self, action: winmgmt::Action) {
        let prev = self.prev_window.get();
        self.hide();
        // Önce Flux gizlensin ve pencere öne gelsin, sonra taşı.
        Timer::single_shot(Duration::from_millis(50), move || {
            win::focus_window(prev);
            apply_window_action(prev, action);
        });
    }

    /// "ses", "sessiz", "karanlık", "tema", "parlaklık 60" gibi yazınca hızlı
    /// ayar komutları. Sistem durumu yalnızca ilgili sözcük yazılınca okunur.
    fn settings_commands(&self, q: &str) -> Vec<Item> {
        let queries = parse_settings(q);
        if queries.is_empty() {
            return Vec::new();
        }
        let needs_audio = queries
            .iter()
            .any(|c| matches!(c, SettingQuery::AudioList | SettingQuery::SetVolume(_) | SettingQuery::MuteToggle));
        let audio = if needs_audio {
            audio::status().map_err(|e| log(&format!("ses durumu okunamadı: {e}"))).ok()
        } else {
            None
        };
        let item = |title: String, subtitle: String, action: SettingAction| Item {
            kind: "setting".into(),
            title: title.into(),
            subtitle: subtitle.into(),
            id: action.id().into(),
        };
        let mut light_now: Option<bool> = None;
        let mut out = Vec::new();
        for c in queries {
            match c {
                SettingQuery::AudioList => {
                    let Some(s) = &audio else { continue };
                    for d in &s.devices {
                        let sub = if d.is_default { "Ses çıkışı · varsayılan" } else { "Ses çıkışı · varsayılan yap" };
                        out.push(item(d.name.clone(), sub.into(), SettingAction::AudioDefault(d.id.clone())));
                    }
                    if let Some(v) = s.volume {
                        let (title, sub) = if s.muted {
                            (format!("Ses: %{v} (sessiz)"), "Sesi aç")
                        } else {
                            (format!("Ses: %{v}"), "Sessize al")
                        };
                        out.push(item(title, sub.into(), SettingAction::MuteToggle));
                    }
                }
                SettingQuery::SetVolume(n) => {
                    if let Some(v) = audio.as_ref().and_then(|s| s.volume) {
                        out.push(item(format!("Ses seviyesini %{n} yap"), format!("Ses · şu an %{v}"), SettingAction::Volume(n)));
                    }
                }
                SettingQuery::MuteToggle => {
                    if let Some(s) = &audio
                        && let Some(v) = s.volume
                    {
                        let (title, sub) =
                            if s.muted { ("Sesi aç", format!("Ses · %{v} · sessiz")) } else { ("Sessize al", format!("Ses · %{v}")) };
                        out.push(item(title.into(), sub, SettingAction::MuteToggle));
                    }
                }
                SettingQuery::Theme(req) => {
                    let light = *light_now.get_or_insert_with(theme::is_light);
                    let Some(target) = theme_target(req, light) else { continue };
                    let action = SettingAction::Theme { light: target };
                    let id = action.id();
                    if out.iter().any(|it: &Item| it.id == id.as_str()) {
                        continue;
                    }
                    let title = if target { "Aydınlık moda geç" } else { "Karanlık moda geç" };
                    let now = if light { "aydınlık" } else { "karanlık" };
                    out.push(item(title.into(), format!("Tema · şu an {now}"), action));
                }
                SettingQuery::Brightness(n) => {
                    if self.bright_supported.get() == Some(false) {
                        continue;
                    }
                    // İlk denemede ya da bu açılışta henüz okunmadıysa arka planda oku;
                    // sonuç gelince arama yenilenir.
                    if !self.bright_fresh.get() {
                        self.refresh_brightness();
                    }
                    if self.bright_supported.get() != Some(true) {
                        continue;
                    }
                    let Some(cur) = self.bright_value.get() else { continue };
                    if let Some(n) = n {
                        out.push(item(
                            format!("Parlaklığı %{n} yap"),
                            format!("Parlaklık · şu an %{cur}"),
                            SettingAction::Brightness(n),
                        ));
                    }
                    out.push(Item {
                        kind: "setting".into(),
                        title: format!("Parlaklık: %{cur}").into(),
                        subtitle: "Dahili ekran · \"parlaklık 60\" gibi yaz".into(),
                        id: "brightness-info".into(),
                    });
                }
            }
        }
        // Son başarısız ayarı ilgili öğenin altında göster.
        if let Some((id, msg)) = self.setting_error.borrow().as_ref() {
            for it in out.iter_mut().filter(|it| it.id == id.as_str()) {
                it.subtitle = format!("Olmadı: {msg}").into();
            }
        }
        out
    }

    /// Ayar öğesini uygula; komut çubuğu açık kalır ve yeni durum gösterilir.
    fn apply_setting(&self, id: &str) {
        *self.setting_error.borrow_mut() = None;
        let Some(action) = SettingAction::from_id(id) else {
            self.refresh_query();
            return;
        };
        let result = match &action {
            SettingAction::AudioDefault(dev) => audio::set_default(dev),
            SettingAction::Volume(n) => audio::set_volume(*n),
            SettingAction::MuteToggle => audio::toggle_mute().map(|_| ()),
            SettingAction::Theme { light } => theme::set_light(*light).map(|()| self.apply_theme()),
            SettingAction::Brightness(n) => {
                // WMI yavaş olabilir: kısa ömürlü iş parçacığında ayarla.
                self.set_brightness(*n, id.to_string());
                return;
            }
        };
        self.setting_done(id, result);
    }

    fn setting_done(&self, id: &str, result: Result<(), String>) {
        let is_ok = result.is_ok();
        match result {
            Ok(()) => log(&format!("ayar uygulandı: {id}")),
            Err(e) => {
                log(&format!("ayar uygulanamadı {id}: {e}"));
                *self.setting_error.borrow_mut() = Some((id.to_string(), short_error(&e)));
            }
        }
        self.refresh_query();
        // Windows yeni varsayılan aygıtın ses durumunu gecikmeyle güncelleyebilir.
        if is_ok && matches!(SettingAction::from_id(id), Some(SettingAction::AudioDefault(_))) {
            Timer::single_shot(Duration::from_millis(300), || {
                with_app(|a| a.refresh_query());
            });
        }
    }

    /// Açık aramayı yeniden çalıştır; seçili satır mümkünse yerinde kalsın.
    fn refresh_query(&self) {
        if !self.is_visible() || self.clip_mode.get() {
            return;
        }
        let sel = self.ui.get_selected();
        self.search(&self.ui.get_query());
        let n = self.items.borrow().len() as i32;
        if n > 0 {
            self.ui.set_selected(sel.clamp(0, n - 1));
        }
    }

    /// Windows uygulama temasını oku ve arayüze uygula.
    fn apply_theme(&self) {
        self.ui.global::<Theme>().set_dark(!theme::is_light());
    }

    /// Parlaklığı arka planda oku (aynı anda tek okuma).
    fn refresh_brightness(&self) {
        if self.bright_busy.replace(true) {
            return;
        }
        std::thread::spawn(|| {
            let r = display::read();
            let _ = slint::invoke_from_event_loop(move || with_app(|a| a.brightness_read_done(r)));
        });
    }

    fn brightness_read_done(&self, r: Result<Option<u8>, String>) {
        self.bright_busy.set(false);
        self.bright_fresh.set(true);
        match r {
            Ok(Some(v)) => {
                self.bright_supported.set(Some(true));
                self.bright_value.set(Some(v));
            }
            Ok(None) => {
                log("parlaklık: desteklenen dahili ekran yok");
                self.bright_supported.set(Some(false));
            }
            Err(e) => {
                log(&format!("parlaklık okunamadı: {e}"));
                if self.bright_supported.get().is_none() {
                    self.bright_supported.set(Some(false));
                }
            }
        }
        self.refresh_query();
    }

    fn set_brightness(&self, level: u8, id: String) {
        std::thread::spawn(move || {
            let r = display::set(level);
            let _ = slint::invoke_from_event_loop(move || {
                with_app(|a| {
                    if r.is_ok() {
                        a.bright_value.set(Some(level));
                        a.bright_fresh.set(true);
                    }
                    a.setting_done(&id, r);
                })
            });
        });
    }

    /// Medya durumunu arayüze yansıt. Windows bir değişiklik bildirdiğinde ve
    /// pencere açıkken saniyede bir çağrılır.
    fn refresh_media(&self) {
        let snap = self.media.snapshot();
        if snap.cover_version != self.cover_version.get() {
            self.cover_version.set(snap.cover_version);
            *self.cover.borrow_mut() = match &snap.cover {
                Some(px) if px.len() == (media::COVER_SIZE * media::COVER_SIZE * 4) as usize => {
                    let buf = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
                        px,
                        media::COVER_SIZE,
                        media::COVER_SIZE,
                    );
                    Image::from_rgba8(buf)
                }
                _ => Image::default(),
            };
        }
        let cover = self.cover.borrow().clone();
        let has_cover = cover.size().width > 0;

        let (progress, time) = match self.is_visible().then(|| self.media.timeline()).flatten() {
            Some(t) => (
                (t.position / t.duration) as f32,
                format!("{} / {}", mmss(t.position), mmss(t.duration)),
            ),
            None => (-1.0, String::new()),
        };

        self.ui.set_media(MediaInfo {
            visible: snap.has_session,
            title: snap.title.into(),
            artist: snap.artist.into(),
            app: snap.app.into(),
            playing: snap.playing,
            cover,
            has_cover,
            progress,
            time: time.into(),
        });
    }

    fn open(&self, target: String) -> bool {
        // Önce gizlen: açılan uygulama ya da tarayıcı öne gelebilsin.
        self.hide();
        match win::shell_open(&target) {
            Ok(()) => {
                log(&format!("open {target}"));
                true
            }
            Err(e) => {
                log(&e);
                false
            }
        }
    }

    /// Açılışı say ve dosyaya yaz (dosya küçük; sadece açılışta yazılır).
    fn record_launch(&self, key: &str) {
        let mut l = self.launches.borrow_mut();
        l.record(key, apps::now_secs());
        if let Err(e) = l.save() {
            log(&format!("launches.tsv yazılamadı: {e}"));
        }
    }

    /// Uygulama listesini arka planda tazele (Store uygulamaları dahil).
    /// En fazla dakikada bir; boştayken hiçbir izleyici çalışmaz.
    fn refresh_index(&self) {
        if self.index_built.get().is_some_and(|t| t.elapsed() < Duration::from_secs(60)) {
            return;
        }
        self.index_built.set(Some(Instant::now()));
        let index = self.index.clone();
        std::thread::spawn(move || {
            let fresh = apps::build_index();
            let changed = {
                let mut w = index.write().unwrap();
                let changed = w.len() != fresh.len();
                *w = fresh;
                changed
            };
            // Liste değiştiyse açık aramayı yeni listeyle yenile.
            if changed {
                let _ = slint::invoke_from_event_loop(|| {
                    with_app(|a| {
                        let q = a.ui.get_query();
                        if a.is_visible() && !a.clip_mode.get() && !q.trim().is_empty() {
                            a.search(&q);
                        }
                    })
                });
            }
        });
    }

    fn is_visible(&self) -> bool {
        self.ui.window().is_visible()
    }

    fn show(self: &Rc<Self>) {
        self.show_mode(false);
    }

    /// Ctrl+Alt+V: pano modunda aç; zaten açıksa moda geç ya da kapat.
    fn toggle_clipboard(self: &Rc<Self>) {
        if self.is_visible() {
            if self.clip_mode.get() {
                self.hide();
            } else {
                self.set_clip_mode(true);
            }
        } else {
            self.show_mode(true);
        }
    }

    fn show_mode(self: &Rc<Self>, clip: bool) {
        // Yapıştırma için kullanıcının çalıştığı pencereyi hatırla.
        self.prev_window.set(win::foreground_window());
        // Windows temasını izle (izleyici yok: her açılışta bir kayıt defteri okuması).
        self.apply_theme();
        // Parlaklık bu açılışta ilk gerekince yeniden okunsun; eski hata gösterilmesin.
        self.bright_fresh.set(false);
        *self.setting_error.borrow_mut() = None;
        *self.app_error.borrow_mut() = None;
        self.set_clip_mode(clip);
        self.refresh_index();

        self.ui.set_query(SharedString::new());
        self.search("");
        self.present_window();
    }

    fn present_window(self: &Rc<Self>) {
        // Donanım izleyici kaynaklarını aç ve ilk fark tabanını kur.
        self.hwmon.borrow_mut().start();

        let _ = self.ui.show();
        self.ui.window().with_winit_window(|w| {
            win::place_and_style(w);
            w.focus_window();
        });
        self.ui.invoke_focus_input();

        // Kaynak ölçümü sadece pencere açıkken, 2 saniyede bir.
        self.refresh_usage();
        let weak = Rc::downgrade(self);
        self.usage_timer.start(TimerMode::Repeated, Duration::from_secs(2), move || {
            if let Some(app) = weak.upgrade() {
                app.refresh_usage();
            }
        });

        // Medya ilerleme çubuğu ve sistem donanım kutusu: sadece pencere açıkken, saniyede bir.
        self.refresh_media();
        self.refresh_hw();
        let weak = Rc::downgrade(self);
        self.media_timer.start(TimerMode::Repeated, Duration::from_secs(1), move || {
            if let Some(app) = weak.upgrade() {
                if app.media.snapshot().has_session {
                    app.refresh_media();
                }
                app.refresh_hw();
            }
        });
    }

    fn hide(&self) {
        self.focus.borrow_mut().clear_done();
        self.cancel_file_search();
        if !self.is_visible() {
            self.hwmon.borrow_mut().stop();
            return;
        }
        log("hide");
        self.usage_timer.stop();
        self.media_timer.stop();
        self.hwmon.borrow_mut().stop();
        let _ = self.ui.hide();
        *self.hidden_at.borrow_mut() = Some(Instant::now());
        win::trim_working_set();
    }

    fn toggle(self: &Rc<Self>) {
        if self.is_visible() {
            self.hide();
            return;
        }
        // Tepsi simgesine tıklamak önce pencerenin odağını kaybettirip gizler;
        // hemen ardından gelen tıklama onu tekrar açmasın.
        if let Some(t) = *self.hidden_at.borrow() {
            if t.elapsed() < Duration::from_millis(250) {
                return;
            }
        }
        self.show();
    }

    fn refresh_usage(&self) {
        let u = self.usage.borrow_mut().sample();
        self.ui
            .set_usage_text(format!("Flux: {:.0} MB · CPU {:.1}%", u.ram_mb, u.cpu).into());
    }

    fn refresh_hw(&self) {
        let info = self.hwmon.borrow_mut().sample();
        self.ui.set_hw(info);
    }

    /// Varsayılan ses çıkışının düzeyini `delta` kadar değiştirir (0–100 sınırı; sessiz durumu korunur).
    fn adjust_volume(&self, delta: i16) {
        let status = match audio::status() {
            Ok(s) => s,
            Err(e) => {
                log(&format!("ses durumu okunamadı: {e}"));
                return;
            }
        };
        let Some(cur) = status.volume else { return };
        let next = clamp_volume_step(cur, delta);
        if let Err(e) = audio::set_volume(next) {
            log(&format!("ses düzeyi ayarlanamadı: {e}"));
            return;
        }
        if !self.clip_mode.get() && !self.ui.get_query().trim().is_empty() {
            self.refresh_query();
        }
    }
}

/// `FLUX_LOG` ortam değişkeni bir dosya yolu gösteriyorsa olayları oraya yazar.
fn log(msg: &str) {
    use std::io::Write;
    if let Some(path) = std::env::var_os("FLUX_LOG") {
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
            let _ = writeln!(f, "[{:?}] {msg}", std::time::SystemTime::now());
        }
    }
}

/// Yerleşimli profil hedefi için 0,7 / 1,5 / 3 / 5 saniyede bir üst düzey pencere arar.
/// Önce PID ile arar; bulunamazsa ve hedef `.exe` gövdesi varsa başlatma öncesinde
/// açık olan tutamaçları (`excluded`) atlayarak süreç adına göre yedek arama yapar.
/// Pencere bulununca `winmgmt::apply` ile yaslar ve kalan denemeleri iptal eder.
fn schedule_profile_snap(
    pid: u32,
    fallback_stem: Option<String>,
    excluded: std::collections::HashSet<isize>,
    action: winmgmt::Action,
    target: String,
    step: usize,
) {
    // Önceki adımlarla toplam süreler: 0,7 sn -> 1,5 sn -> 3,0 sn -> 5,0 sn.
    const DELAYS_MS: [u64; 4] = [700, 800, 1500, 2000];
    let Some(&delay) = DELAYS_MS.get(step) else {
        log(&format!("profil penceresi bulunamadı (pid {pid}): {target}"));
        return;
    };
    Timer::single_shot(Duration::from_millis(delay), move || {
        let by_pid = if pid != 0 { win::find_window_by_pid(pid) } else { None };
        let hwnd = by_pid.or_else(|| {
            fallback_stem
                .as_deref()
                .and_then(|stem| win::find_window_by_exe_stem(stem, &excluded))
        });
        if let Some(hwnd) = hwnd {
            let via = if by_pid.is_some() { "pid" } else { "yedek exe" };
            match winmgmt::apply(hwnd, action) {
                Ok(()) => log(&format!("profil penceresi yerleştirildi ({via}, pid {pid}, {action:?}): {target}")),
                Err(e) => log(&format!("profil penceresi yerleştirilemedi ({via}, pid {pid}, {action:?}): {e}")),
            }
            return;
        }
        schedule_profile_snap(pid, fallback_stem, excluded, action, target, step + 1);
    });
}

/// Pencere eylemini uygular ve sonucu günlüğe yazar.
fn apply_window_action(hwnd: isize, action: winmgmt::Action) {
    match winmgmt::apply(hwnd, action) {
        Ok(()) if action == winmgmt::Action::ToggleTopmost => {
            let state = if winmgmt::is_topmost(hwnd) { "açık" } else { "kapalı" };
            log(&format!("pencere {action:?}: her zaman üstte {state}"));
        }
        Ok(()) => log(&format!("pencere {action:?}")),
        Err(e) => log(&format!("pencere {action:?} uygulanamadı: {e}")),
    }
}

// --- Hızlı ayarlar: saf ayrıştırma (birim testli) -----------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
enum ThemeReq {
    Dark,
    Light,
    /// "tema": şu ankinin tersi.
    Toggle,
}

/// Yazılan sorgudan çıkarılan ayar isteği.
#[derive(Clone, Copy, Debug, PartialEq)]
enum SettingQuery {
    /// Çıkış aygıtları + ses düzeyi/sessiz öğesi.
    AudioList,
    SetVolume(u8),
    MuteToggle,
    Theme(ThemeReq),
    /// Parlaklık bilgisi; sayı varsa ayarlama öğesi de.
    Brightness(Option<u8>),
}

// Anahtar sözcükler doğal yazımıyla; eşleşmede `apps::fold` ile katlanır.
const AUDIO_WORDS: &[&str] = &["ses", "sound", "hoparlör", "kulaklık", "audio", "volume"];
const MUTE_WORDS: &[&str] = &["sessiz", "sessize al", "mute"];
const DARK_WORDS: &[&str] = &["karanlık", "karanlık mod", "koyu", "koyu tema", "dark", "dark mode"];
const LIGHT_WORDS: &[&str] = &["aydınlık", "aydınlık mod", "açık tema", "light", "light mode"];
const THEME_WORDS: &[&str] = &["tema", "theme"];
const BRIGHT_WORDS: &[&str] = &["parlaklık", "parlak", "brightness"];

/// "40", "%40", "40%" → 40; 100'ün üstü 100, eksi değerler 0 olur.
fn parse_percent(tok: &str) -> Option<u8> {
    let t = tok.trim_matches('%');
    let (neg, digits) = match t.strip_prefix('-') {
        Some(d) => (true, d),
        None => (false, t),
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if neg {
        return Some(0);
    }
    // Çok uzun sayılar u64'e sığmasa da 100'e sınırlanır.
    Some(digits.parse::<u64>().map_or(100, |n| n.min(100)) as u8)
}

/// Sorguyu ayar isteklerine çevirir. Anahtar sözcük katlanmış metinde ön ek
/// olarak eşleşir (en az 2 harf); sonda bir sayı varsa ses/parlaklık değeri sayılır.
fn parse_settings(q: &str) -> Vec<SettingQuery> {
    let folded = apps::fold(q);
    let mut words: Vec<&str> = folded.split_whitespace().collect();
    let num = if words.len() >= 2 { words.last().and_then(|w| parse_percent(w)) } else { None };
    if num.is_some() {
        words.pop();
    }
    let kw = words.join(" ");
    let len = kw.chars().count();
    if len < 2 {
        return Vec::new();
    }
    let hit = |list: &[&str]| list.iter().any(|w| apps::fold(w).starts_with(&kw));
    // Parlaklık okuması WMI gerektirir; "pa" (Paint…) gibi kısa önekler onu
    // tetiklemesin diye en az 3 harf.
    let bright = len >= 3 && hit(BRIGHT_WORDS);
    let mut out = Vec::new();
    match num {
        Some(n) => {
            if hit(AUDIO_WORDS) {
                out.push(SettingQuery::SetVolume(n));
            }
            if bright {
                out.push(SettingQuery::Brightness(Some(n)));
            }
        }
        None => {
            let audio = hit(AUDIO_WORDS);
            if audio {
                out.push(SettingQuery::AudioList);
            }
            // Ses listesi zaten sessiz öğesini içerir.
            if !audio && hit(MUTE_WORDS) {
                out.push(SettingQuery::MuteToggle);
            }
            if hit(DARK_WORDS) {
                out.push(SettingQuery::Theme(ThemeReq::Dark));
            }
            if hit(LIGHT_WORDS) {
                out.push(SettingQuery::Theme(ThemeReq::Light));
            }
            if hit(THEME_WORDS) {
                out.push(SettingQuery::Theme(ThemeReq::Toggle));
            }
            if bright {
                out.push(SettingQuery::Brightness(None));
            }
        }
    }
    out
}

/// Tema isteği bir şey değiştirecekse hedef (true = aydınlık), yoksa `None`.
fn theme_target(req: ThemeReq, light_now: bool) -> Option<bool> {
    match req {
        ThemeReq::Dark => light_now.then_some(false),
        ThemeReq::Light => (!light_now).then_some(true),
        ThemeReq::Toggle => Some(!light_now),
    }
}

/// Bir ayar öğesinin çalıştırılabilir eylemi; öğe kimliği olarak saklanır.
#[derive(Clone, Debug, PartialEq)]
enum SettingAction {
    AudioDefault(String),
    Volume(u8),
    MuteToggle,
    Theme { light: bool },
    Brightness(u8),
}

impl SettingAction {
    fn id(&self) -> String {
        match self {
            Self::AudioDefault(dev) => format!("audio-default:{dev}"),
            Self::Volume(n) => format!("volume:{n}"),
            Self::MuteToggle => "mute-toggle".into(),
            Self::Theme { light: true } => "theme:light".into(),
            Self::Theme { light: false } => "theme:dark".into(),
            Self::Brightness(n) => format!("brightness:{n}"),
        }
    }

    fn from_id(id: &str) -> Option<Self> {
        if id == "mute-toggle" {
            return Some(Self::MuteToggle);
        }
        let (kind, arg) = id.split_once(':')?;
        match kind {
            "audio-default" if !arg.is_empty() => Some(Self::AudioDefault(arg.to_string())),
            "volume" => Some(Self::Volume(arg.parse::<u8>().ok()?.min(100))),
            "brightness" => Some(Self::Brightness(arg.parse::<u8>().ok()?.min(100))),
            "theme" if arg == "light" => Some(Self::Theme { light: true }),
            "theme" if arg == "dark" => Some(Self::Theme { light: false }),
            _ => None,
        }
    }
}

/// Öğe alt satırına sığacak kısa hata metni.
fn short_error(e: &str) -> String {
    const MAX: usize = 70;
    if e.chars().count() <= MAX {
        e.to_string()
    } else {
        format!("{}…", e.chars().take(MAX).collect::<String>())
    }
}

/// Mevcut ses yüzdesine adım ekler ve 0–100 aralığına sınırlar.
fn clamp_volume_step(current: u8, delta: i16) -> u8 {
    (i16::from(current) + delta).clamp(0, 100) as u8
}

fn mmss(seconds: f64) -> String {
    let s = seconds.max(0.0) as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Yardımcı GPU izleme kipi: pencere, tepsi, kısayol ve tek kopya kilidi başlatılmaz.
    let mut raw_args = std::env::args().skip(1);
    if raw_args.any(|a| a == "--gpu-agent") {
        let parent_pid = raw_args.next().and_then(|s| s.parse::<u32>().ok());
        hwmon::run_gpu_agent(parent_pid);
        return Ok(());
    }

    // Kurulum/kaldırma parametreleri arayüz ve tek kopya kilidinden önce işlenir.
    let cli_action = match install::parse_cli(std::env::args().skip(1)) {
        Ok(action) => action,
        Err(err) => {
            install::report_cli_error(&err);
            return Ok(());
        }
    };
    match install::handle_cli_action(&cli_action) {
        Ok(true) => return Ok(()),
        Ok(false) => {}
        Err(err) => {
            install::report_cli_error(&err);
            return Ok(());
        }
    }

    let dev_flags = match &cli_action {
        install::CliAction::DevFlags(flags) => flags.clone(),
        _ => Vec::new(),
    };
    let _instance_guard = match install::acquire_single_instance(&dev_flags) {
        Ok(install::InstanceAcquire::Primary(guard)) => Some(guard),
        Ok(install::InstanceAcquire::AlreadyRunning) => return Ok(()),
        Err(err) => {
            log(&format!("tek kopya koruyucusu başlatılamadı: {err}"));
            None
        }
    };

    // Pencere görev çubuğunda görünmesin.
    slint::BackendSelector::new()
        .with_winit_window_attributes_hook(|attrs| {
            use winit::platform::windows::WindowAttributesExtWindows;
            attrs.with_skip_taskbar(true)
        })
        .select()?;

    let ui = Bar::new()?;
    let app = Rc::new(App {
        ui,
        // Kısayollar hemen (hızlı, COM yok); Store uygulamaları aşağıdaki
        // ilk arka plan taramasıyla eklenir.
        index: Arc::new(RwLock::new(apps::build_lnk_index())),
        index_built: Cell::new(None),
        launches: RefCell::new(apps::Launches::load()),
        items: RefCell::new(Vec::new()),
        usage: RefCell::new(usage::UsageMeter::new()),
        usage_timer: Timer::default(),
        hwmon: RefCell::new(hwmon::HwMonitor::new()),
        // Windows bir medya değişikliği bildirince arayüzü güncelle.
        media: media::Media::start(|| {
            let _ = slint::invoke_from_event_loop(|| with_app(|a| a.refresh_media()));
        }),
        media_timer: Timer::default(),
        cover_version: Cell::new(0),
        cover: RefCell::new(Image::default()),
        hidden_at: RefCell::new(None),
        clip_mode: Cell::new(false),
        prev_window: Cell::new(0),
        pinned: std::env::args().any(|a| a == "--show"),
        bright_supported: Cell::new(None),
        bright_value: Cell::new(None),
        bright_fresh: Cell::new(false),
        bright_busy: Cell::new(false),
        setting_error: RefCell::new(None),
        app_error: RefCell::new(None),
        snippets: RefCell::new(snippets::Snippets::default()),
        notes: RefCell::new(notes::Notes::default()),
        profiles: RefCell::new(profiles::Profiles::default()),
        focus: RefCell::new(focus::Focus::default()),
        focus_timer: Timer::default(),
        file_timer: Timer::default(),
        file_search: RefCell::new(FileSearchState::default()),
        tray: RefCell::new(None),
        autostart_item: RefCell::new(None),
    });
    APP.with(|a| *a.borrow_mut() = Some(app.clone()));
    app.refresh_index();

    app.ui.on_edited(|q| {
        with_app(|a| {
            *a.app_error.borrow_mut() = None;
            a.search(&q);
        })
    });
    app.ui.on_activate(|i| with_app(|a| a.activate(i as usize)));
    app.ui.on_activate_alt(|i| with_app(|a| a.activate_alt(i as usize)));
    app.ui.on_activate_admin(|i| with_app(|a| a.activate_admin(i as usize)));

    // Pano geçmişi: her kopyalamada Windows haber verir; pano modu açıksa listeyi tazele.
    if let Err(e) = clipboard::start(|| {
        with_app(|a| {
            if a.is_visible() && a.clip_mode.get() {
                a.update_clip_placeholder();
                a.search(&a.ui.get_query());
            }
        })
    }) {
        log(&format!("pano dinleyicisi başlatılamadı: {e}"));
    }
    app.ui.on_dismiss(|| with_app(|a| a.hide()));
    app.ui.on_media_previous(|| with_app(|a| a.media.previous()));
    app.ui.on_media_toggle(|| with_app(|a| a.media.toggle()));
    app.ui.on_media_next(|| with_app(|a| a.media.next()));
    app.ui.on_volume_up(|| with_app(|a| a.adjust_volume(5)));
    app.ui.on_volume_down(|| with_app(|a| a.adjust_volume(-5)));

    // Başka bir yere tıklanınca gizlen.
    app.ui.window().on_winit_window_event(|_, event| {
        if matches!(event, winit::event::WindowEvent::Focused(_) | winit::event::WindowEvent::Occluded(_)) {
            log(&format!("{event:?}"));
        }
        match event {
            winit::event::WindowEvent::Focused(false) => with_app(|a| {
                if !a.pinned {
                    a.hide()
                }
            }),
            winit::event::WindowEvent::CloseRequested => {
                with_app(|a| a.hide());
                return EventResult::PreventDefault;
            }
            _ => {}
        }
        EventResult::Propagate
    });

    // Global kısayol: Alt+Space
    let hotkeys = GlobalHotKeyManager::new()?;
    let hotkey = HotKey::new(Some(Modifiers::ALT), Code::Space);
    hotkeys.register(hotkey)?;
    let hotkey_id = hotkey.id();

    // Medya kısayolları. Başka bir program aynı kısayolu almışsa sessizce atla.
    let ctrl_alt = Some(Modifiers::CONTROL | Modifiers::ALT);
    // Ctrl+Alt+Space başka programlarca sık alınıyor; Home, PageUp/PageDown'ın yanında.
    let play_key = HotKey::new(ctrl_alt, Code::Home);
    let next_key = HotKey::new(ctrl_alt, Code::PageDown);
    let prev_key = HotKey::new(ctrl_alt, Code::PageUp);
    let clip_key = HotKey::new(ctrl_alt, Code::KeyV);
    for key in [play_key, next_key, prev_key, clip_key] {
        if let Err(e) = hotkeys.register(key) {
            log(&format!("kısayol alınamadı {key:?}: {e}"));
        }
    }
    let (play_id, next_id, prev_id, clip_id) = (play_key.id(), next_key.id(), prev_key.id(), clip_key.id());

    // Pencere yönetimi: yalnızca Ctrl+Alt+ok tuşları (Türkçe Q klavyede
    // Ctrl+Alt = AltGr olduğundan harf/rakam tuşları kullanılmaz).
    let win_keys = [
        (HotKey::new(ctrl_alt, Code::ArrowLeft), winmgmt::Action::LeftHalf),
        (HotKey::new(ctrl_alt, Code::ArrowRight), winmgmt::Action::RightHalf),
        (HotKey::new(ctrl_alt, Code::ArrowUp), winmgmt::Action::Maximize),
        (HotKey::new(ctrl_alt, Code::ArrowDown), winmgmt::Action::Center),
    ];
    for (key, _) in win_keys {
        if let Err(e) = hotkeys.register(key) {
            log(&format!("kısayol alınamadı {key:?}: {e}"));
        }
    }
    // Dizi Copy: olay işleyicisindeki iç kapanışa kopyalanabilsin.
    let win_ids: [(u32, winmgmt::Action); 4] = win_keys.map(|(k, a)| (k.id(), a));

    GlobalHotKeyEvent::set_event_handler(Some(move |e: GlobalHotKeyEvent| {
        if e.state != HotKeyState::Pressed {
            return;
        }
        let id = e.id;
        let _ = slint::invoke_from_event_loop(move || {
            with_app(|a| {
                if id == hotkey_id {
                    a.toggle();
                } else if id == clip_id {
                    a.toggle_clipboard();
                } else if id == play_id {
                    a.media.toggle();
                } else if id == next_id {
                    a.media.next();
                } else if id == prev_id {
                    a.media.previous();
                } else if let Some((_, action)) = win_ids.iter().find(|(wid, _)| *wid == id) {
                    // Kısayol anında öndeki pencere (Flux genelde gizlidir).
                    apply_window_action(win::foreground_window(), *action);
                }
            })
        });
    }));

    // Sistem tepsisi
    // Tepsi menüsünden de medya kontrolü
    let media_toggle = MenuItem::with_id("media-toggle", "Oynat/Duraklat (Ctrl+Alt+Home)", true, None);
    let media_next = MenuItem::with_id("media-next", "Sonraki parça (Ctrl+Alt+PageDown)", true, None);
    let open = MenuItem::with_id("open", "Aç (Alt+Space)", true, None);
    let clip_open = MenuItem::with_id("clip-open", "Pano geçmişi (Ctrl+Alt+V)", true, None);
    let clip_clear = MenuItem::with_id("clip-clear", "Pano geçmişini temizle", true, None);
    let autostart_item = CheckMenuItem::with_id(
        "autostart",
        "Windows ile başlat",
        true,
        install::is_autostart_enabled(),
        None,
    );
    let quit = MenuItem::with_id("quit", "Çıkış", true, None);
    let separator = tray_icon::menu::PredefinedMenuItem::separator();
    let menu = Menu::with_items(&[
        &open,
        &clip_open,
        &separator,
        &media_toggle,
        &media_next,
        &separator,
        &clip_clear,
        &autostart_item,
    ])?;
    if install::is_running_from_install_dir() {
        let uninstall = MenuItem::with_id("uninstall", "Flux'ı kaldır", true, None);
        menu.append(&uninstall)?;
    }
    menu.append(&quit)?;
    let tray = TrayIconBuilder::new()
        .with_icon(Icon::from_resource(1, None)?)
        .with_tooltip(DEFAULT_TOOLTIP)
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .build()?;
    *app.tray.borrow_mut() = Some(tray);
    *app.autostart_item.borrow_mut() = Some(autostart_item);

    TrayIconEvent::set_event_handler(Some(|e: TrayIconEvent| {
        if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
            let _ = slint::invoke_from_event_loop(|| with_app(|a| a.toggle()));
        }
    }));
    MenuEvent::set_event_handler(Some(Arc::new(|e: MenuEvent| {
        let id = e.id().0.clone();
        let _ = slint::invoke_from_event_loop(move || match id.as_str() {
            "open" => with_app(|a| a.show()),
            "clip-open" => with_app(|a| a.show_mode(true)),
            "clip-clear" => clipboard::clear(),
            "media-toggle" => with_app(|a| a.media.toggle()),
            "media-next" => with_app(|a| a.media.next()),
            "autostart" => with_app(|a| {
                if let Some(item) = a.autostart_item.borrow().as_ref() {
                    let desired = item.is_checked();
                    if let Err(err) = install::set_autostart_for_current(desired) {
                        log(&format!("otomatik başlatma güncellenemedi: {err}"));
                        item.set_checked(!desired);
                    }
                }
            }),
            "uninstall" => install::launch_uninstall_from_tray(),
            "quit" => {
                let _ = slint::quit_event_loop();
            }
            _ => {}
        });
    })));

    win::trim_working_set();
    // `flux.exe --show`: açılışta komut çubuğunu hemen göster (geliştirme ve deneme için).
    // `flux.exe --show --query chr`: bir aramayı da önceden doldur.
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--show") {
        let query = args
            .iter()
            .position(|a| a == "--query")
            .and_then(|i| args.get(i + 1).cloned());
        // `--activate web`: bu türdeki ilk sonucu Enter'a basılmış gibi aç.
        let activate = args
            .iter()
            .position(|a| a == "--activate")
            .and_then(|i| args.get(i + 1).cloned());
        // `--clip`: pano modunda aç.
        let clip = args.iter().any(|a| a == "--clip");
        Timer::single_shot(Duration::from_millis(100), move || {
            with_app(|a| {
                a.show_mode(clip);
                if let Some(q) = &query {
                    a.ui.set_query(q.as_str().into());
                    a.search(q);
                }
                if let Some(kind) = &activate {
                    let pos = a.items.borrow().iter().position(|it| it.kind == kind.as_str());
                    if let Some(i) = pos {
                        a.activate(i);
                    }
                }
            })
        });
    }
    slint::run_event_loop_until_quit()?;
    APP.with(|a| a.borrow_mut().take());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::SettingQuery::*;
    use super::ThemeReq::*;
    use super::*;

    #[test]
    fn audio_keywords() {
        assert_eq!(parse_settings("ses"), vec![AudioList]);
        assert_eq!(parse_settings("Sound"), vec![AudioList]);
        assert_eq!(parse_settings("hoparlör"), vec![AudioList]);
        assert_eq!(parse_settings("hoparlor"), vec![AudioList]);
        assert_eq!(parse_settings("KULAKLIK"), vec![AudioList]);
        assert_eq!(parse_settings("aud"), vec![AudioList]);
        // "se" hem "ses" hem "sessiz"; ses listesi sessiz öğesini zaten içerir.
        assert_eq!(parse_settings("se"), vec![AudioList]);
        assert_eq!(parse_settings("sessiz"), vec![MuteToggle]);
        assert_eq!(parse_settings("mute"), vec![MuteToggle]);
    }

    #[test]
    fn too_short_or_unrelated() {
        assert!(parse_settings("").is_empty());
        assert!(parse_settings("s").is_empty());
        assert!(parse_settings("40").is_empty());
        assert!(parse_settings("chrome").is_empty());
        assert!(parse_settings("tema 40").is_empty());
        assert!(parse_settings("sessiz 40").is_empty());
    }

    #[test]
    fn volume_numbers_clamped() {
        assert_eq!(parse_settings("ses 40"), vec![SetVolume(40)]);
        assert_eq!(parse_settings("volume 75"), vec![SetVolume(75)]);
        assert_eq!(parse_settings("ses %30"), vec![SetVolume(30)]);
        assert_eq!(parse_settings("ses 30%"), vec![SetVolume(30)]);
        assert_eq!(parse_settings("ses 150"), vec![SetVolume(100)]);
        assert_eq!(parse_settings("ses 99999999999999999999999"), vec![SetVolume(100)]);
        assert_eq!(parse_settings("ses -5"), vec![SetVolume(0)]);
        assert_eq!(parse_settings("ses 0"), vec![SetVolume(0)]);
    }

    #[test]
    fn brightness_with_turkish_folding() {
        assert_eq!(parse_settings("parlaklık"), vec![Brightness(None)]);
        assert_eq!(parse_settings("parlaklik 60"), vec![Brightness(Some(60))]);
        assert_eq!(parse_settings("PARLAKLIK 60"), vec![Brightness(Some(60))]);
        assert_eq!(parse_settings("parlak 200"), vec![Brightness(Some(100))]);
        assert_eq!(parse_settings("brightness 5"), vec![Brightness(Some(5))]);
        // İki harf WMI'yi tetiklemesin ("pa" → Paint).
        assert!(parse_settings("pa").is_empty());
        assert_eq!(parse_settings("par"), vec![Brightness(None)]);
    }

    #[test]
    fn theme_keywords() {
        assert_eq!(parse_settings("karanlık"), vec![Theme(Dark)]);
        assert_eq!(parse_settings("karanlik mod"), vec![Theme(Dark)]);
        assert_eq!(parse_settings("koyu"), vec![Theme(Dark)]);
        assert_eq!(parse_settings("dark"), vec![Theme(Dark)]);
        assert_eq!(parse_settings("aydınlık"), vec![Theme(Light)]);
        assert_eq!(parse_settings("Açık tema"), vec![Theme(Light)]);
        assert_eq!(parse_settings("light"), vec![Theme(Light)]);
        assert_eq!(parse_settings("tema"), vec![Theme(Toggle)]);
        assert_eq!(parse_settings("theme"), vec![Theme(Toggle)]);
    }

    #[test]
    fn theme_targets_only_changes() {
        assert_eq!(theme_target(Dark, true), Some(false));
        assert_eq!(theme_target(Dark, false), None);
        assert_eq!(theme_target(Light, false), Some(true));
        assert_eq!(theme_target(Light, true), None);
        assert_eq!(theme_target(Toggle, true), Some(false));
        assert_eq!(theme_target(Toggle, false), Some(true));
    }

    #[test]
    fn action_ids_roundtrip() {
        let actions = [
            SettingAction::AudioDefault("{0.0.0.00000000}.{a1b2c3d4-0000-1111-2222-333344445555}".into()),
            SettingAction::Volume(40),
            SettingAction::MuteToggle,
            SettingAction::Theme { light: true },
            SettingAction::Theme { light: false },
            SettingAction::Brightness(60),
        ];
        for a in actions {
            assert_eq!(SettingAction::from_id(&a.id()), Some(a));
        }
        assert_eq!(SettingAction::Volume(40).id(), "volume:40");
        assert_eq!(SettingAction::Theme { light: false }.id(), "theme:dark");
        assert_eq!(SettingAction::from_id("volume:250"), Some(SettingAction::Volume(100)));
        assert_eq!(SettingAction::from_id("volume:300"), None);
        assert_eq!(SettingAction::from_id("brightness:x"), None);
        assert_eq!(SettingAction::from_id("brightness-info"), None);
        assert_eq!(SettingAction::from_id("audio-default:"), None);
        assert_eq!(SettingAction::from_id("theme:blue"), None);
    }

    #[test]
    fn short_error_truncates() {
        assert_eq!(short_error("kısa"), "kısa");
        let long = "ç".repeat(100);
        assert_eq!(short_error(&long).chars().count(), 71);
    }

    #[test]
    fn volume_step_clamps_to_0_100() {
        assert_eq!(clamp_volume_step(50, 5), 55);
        assert_eq!(clamp_volume_step(50, -5), 45);
        assert_eq!(clamp_volume_step(98, 5), 100);
        assert_eq!(clamp_volume_step(100, 5), 100);
        assert_eq!(clamp_volume_step(3, -5), 0);
        assert_eq!(clamp_volume_step(0, -5), 0);
    }
}
