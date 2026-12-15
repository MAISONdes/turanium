//! Pano geçmişi: kopyalanan metinleri hafızada tutar.
//!
//! Kaynak kuralı: sorgulama yok. Görünmez bir "yalnız mesaj" penceresi
//! Windows'tan WM_CLIPBOARDUPDATE bildirimini alır; her kopyalamada bir kez
//! çalışır. Geçmiş yalnızca bellekte durur, diske yazılmaz.
//!
//! Gizlilik: parola yöneticileri kopyaladıkları içeriği özel biçimlerle
//! işaretler ("ExcludeClipboardContentFromMonitorProcessing",
//! "CanIncludeInClipboardHistory" = 0). Bu içerikler kaydedilmez.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::time::Instant;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::DataExchange::AddClipboardFormatListener;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, HWND_MESSAGE, RegisterClassW, WINDOW_EX_STYLE, WINDOW_STYLE,
    WNDCLASSW,
};
use windows::core::w;

/// En fazla bu kadar öğe tutulur.
pub const MAX_ENTRIES: usize = 100;
/// Tüm geçmişin toplam boyut sınırı; aşılırsa en eskiler silinir.
const MAX_TOTAL_BYTES: usize = 2 * 1024 * 1024;
/// Bundan büyük tek bir kopyalama kaydedilmez (ör. dev bir günlük dosyası).
const MAX_ENTRY_BYTES: usize = 256 * 1024;

const WM_CLIPBOARDUPDATE: u32 = 0x031D;

#[derive(Clone)]
pub struct Entry {
    pub id: u64,
    pub text: String,
    pub at: Instant,
}

#[derive(Default)]
struct History {
    entries: VecDeque<Entry>, // en yeni başta
    next_id: u64,
    total_bytes: usize,
}

impl History {
    fn push(&mut self, text: String) -> bool {
        if text.trim().is_empty() || text.len() > MAX_ENTRY_BYTES {
            return false;
        }
        // Aynı metin zaten varsa en üste taşı.
        if let Some(pos) = self.entries.iter().position(|e| e.text == text) {
            let mut e = self.entries.remove(pos).unwrap();
            e.at = Instant::now();
            self.entries.push_front(e);
            return true;
        }
        self.total_bytes += text.len();
        self.next_id += 1;
        self.entries.push_front(Entry { id: self.next_id, text, at: Instant::now() });
        while self.entries.len() > MAX_ENTRIES || self.total_bytes > MAX_TOTAL_BYTES {
            match self.entries.pop_back() {
                Some(old) => self.total_bytes -= old.text.len(),
                None => break,
            }
        }
        true
    }
}

thread_local! {
    static HISTORY: RefCell<History> = RefCell::new(History::default());
    static ON_CHANGE: RefCell<Option<Box<dyn Fn()>>> = const { RefCell::new(None) };
}

/// Dinlemeyi başlatır. Ana (arayüz) iş parçacığında çağrılmalı: bildirimler bu
/// iş parçacığının mesaj döngüsüne gelir.
pub fn start(on_change: impl Fn() + 'static) -> Result<(), String> {
    ON_CHANGE.with(|c| *c.borrow_mut() = Some(Box::new(on_change)));
    unsafe {
        let instance = GetModuleHandleW(None).map_err(|e| e.to_string())?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(wnd_proc),
            hInstance: instance.into(),
            lpszClassName: w!("FluxClipboardListener"),
            ..Default::default()
        };
        RegisterClassW(&class);
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("FluxClipboardListener"),
            w!(""),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(instance.into()),
            None,
        )
        .map_err(|e| e.to_string())?;
        AddClipboardFormatListener(hwnd).map_err(|e| e.to_string())?;
    }
    // Açılışta panoda duran metni de al.
    capture();
    Ok(())
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_CLIPBOARDUPDATE {
        capture();
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn capture() {
    if is_private() {
        return;
    }
    let Ok(text) = clipboard_win::get_clipboard_string() else { return };
    let changed = HISTORY.with(|h| h.borrow_mut().push(text));
    if changed {
        ON_CHANGE.with(|c| {
            if let Some(f) = c.borrow().as_ref() {
                f()
            }
        });
    }
}

/// Parola yöneticilerinin "kaydetme" işaretlerini kontrol et.
fn is_private() -> bool {
    use clipboard_win::raw::{is_format_avail, register_format};
    if let Some(f) = register_format("ExcludeClipboardContentFromMonitorProcessing") {
        if is_format_avail(f.get()) {
            return true;
        }
    }
    if let Some(f) = register_format("CanIncludeInClipboardHistory") {
        if is_format_avail(f.get()) {
            let value = clipboard_win::get_clipboard(clipboard_win::formats::RawData(f.get())).unwrap_or_default();
            // DWORD 0 = geçmişe ekleme.
            if value.len() >= 4 && value[..4] == [0, 0, 0, 0] {
                return true;
            }
        }
    }
    false
}

/// Sorguya uyan öğeler, en yeni başta. Boş sorgu hepsini döndürür.
pub fn search(query: &str, limit: usize) -> Vec<Entry> {
    let q = query.trim().to_lowercase();
    HISTORY.with(|h| {
        h.borrow()
            .entries
            .iter()
            .filter(|e| q.is_empty() || e.text.to_lowercase().contains(&q))
            .take(limit)
            .cloned()
            .collect()
    })
}

pub fn get(id: u64) -> Option<String> {
    HISTORY.with(|h| h.borrow().entries.iter().find(|e| e.id == id).map(|e| e.text.clone()))
}

pub fn len() -> usize {
    HISTORY.with(|h| h.borrow().entries.len())
}

pub fn clear() {
    HISTORY.with(|h| *h.borrow_mut() = History::default());
}

/// Listede gösterilecek tek satırlık önizleme.
pub fn preview(text: &str, max_chars: usize) -> String {
    let one_line: String = text
        .trim()
        .replace('\n', " ⏎ ")
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let one_line = one_line.split_whitespace().collect::<Vec<_>>().join(" ");
    if one_line.chars().count() > max_chars {
        one_line.chars().take(max_chars).collect::<String>() + "…"
    } else {
        one_line
    }
}

/// "az önce", "5 dk önce", "2 sa önce", "3 gün önce"
pub fn ago(at: Instant) -> String {
    let s = at.elapsed().as_secs();
    match s {
        0..=59 => "az önce".into(),
        60..=3599 => format!("{} dk önce", s / 60),
        3600..=86399 => format!("{} sa önce", s / 3600),
        _ => format!("{} gün önce", s / 86400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dedupe_and_limits() {
        let mut h = History::default();
        assert!(h.push("a".into()));
        assert!(h.push("b".into()));
        assert!(h.push("a".into())); // tekrar → en üste
        assert_eq!(h.entries.len(), 2);
        assert_eq!(h.entries[0].text, "a");
        assert!(!h.push("   ".into())); // boş metin kaydedilmez
        assert!(!h.push("x".repeat(MAX_ENTRY_BYTES + 1)));
        for i in 0..150 {
            h.push(format!("öğe {i}"));
        }
        assert_eq!(h.entries.len(), MAX_ENTRIES);
        assert_eq!(h.entries[0].text, "öğe 149");
    }

    #[test]
    fn preview_is_one_line() {
        assert_eq!(preview("  merhaba\n  dünya \t!", 50), "merhaba ⏎ dünya !");
        assert_eq!(preview("abcdef", 3), "abc…");
    }
}
