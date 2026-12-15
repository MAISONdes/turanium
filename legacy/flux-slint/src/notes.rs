//! Hızlı notlar ve yapılacaklar: `%APPDATA%\Flux\notlar.md` dosyasını okur
//! ve günceller.
//!
//! Kaynak kuralı: dosya izleyici veya zamanlayıcı yok. Dosya yalnızca kullanıcı
//! `notlar` / `yapilacaklar` yazdığında okunur; değiştirilme zamanı değişmemişse
//! bellekteki kopya kullanılır.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::snippets::LocalDateTime;

const MAX_ITEMS: usize = 8;
const HEADER: &str = "# Flux notları\n";

/// Kullanıcının yazdığı sorgudan çıkarılan not/yapılacak komutu.
#[derive(Debug, PartialEq, Eq)]
pub enum NotesQuery<'a> {
    AddNote(&'a str),
    AddTodo(&'a str),
    List,
}

/// Dosyadan okunan tek bir not veya yapılacak satırı.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NoteEntry {
    Note {
        timestamp: Option<String>,
        text: String,
    },
    Todo {
        done: bool,
        text: String,
        /// Aynı `(done, text)` içeriğinin dosyadaki 0 tabanlı sırası.
        occ: usize,
    },
}

impl NoteEntry {
    /// Yapılacak öğesi için kararlı kimlik üretir (`"<durum>:<sıra>:<metin>"`).
    pub fn todo_id(done: bool, occ: usize, text: &str) -> String {
        let state = if done { 'x' } else { ' ' };
        format!("{state}:{occ}:{text}")
    }
}

#[derive(Default)]
pub struct Notes {
    entries: Vec<NoteEntry>,
    mtime: Option<SystemTime>,
    loaded: bool,
}

impl Notes {
    /// Dosyadaki son 8 not/yapılacak satırını en yeni üstte olacak şekilde döndürür.
    pub fn recent(&mut self, mut on_err: impl FnMut(&str)) -> Vec<NoteEntry> {
        if let Err(e) = self.reload_if_needed() {
            on_err(&e);
        }
        recent_entries(&self.entries, MAX_ITEMS)
    }

    /// Dosya sonuna yeni not veya yapılacak satırı ekler (dosya yoksa başlıkla oluşturur).
    pub fn append_line(&mut self, line: &str) -> Result<(), String> {
        let path = path().ok_or_else(|| "APPDATA ortam değişkeni bulunamadı".to_string())?;
        let existing = match std::fs::read_to_string(&path) {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => HEADER.to_string(),
            Err(e) => return Err(format!("notlar.md okunamadı: {e}")),
        };
        let mut next = existing;
        if !next.is_empty() && !next.ends_with('\n') {
            next.push('\n');
        }
        next.push_str(line);
        next.push('\n');
        write_atomic(&path, &next)?;
        self.invalidate();
        Ok(())
    }

    /// Verilen kimliğe sahip yapılacak satırının durumunu (`[ ]` <-> `[x]`) değiştirir.
    pub fn toggle_todo(&mut self, id: &str) -> Result<(), String> {
        let (done, occ, text) = parse_todo_id(id)
            .ok_or_else(|| format!("geçersiz yapılacak kimliği: {id}"))?;
        let path = path().ok_or_else(|| "APPDATA ortam değişkeni bulunamadı".to_string())?;
        let content = std::fs::read_to_string(&path)
            .map_err(|e| format!("notlar.md okunamadı: {e}"))?;
        let updated = toggle_todo_in_text(&content, done, text, occ)
            .ok_or_else(|| "yapılacak satırı dosyada bulunamadı".to_string())?;
        write_atomic(&path, &updated)?;
        self.invalidate();
        Ok(())
    }

    fn invalidate(&mut self) {
        self.loaded = false;
        self.mtime = None;
    }

    fn reload_if_needed(&mut self) -> Result<(), String> {
        let Some(path) = path() else {
            return Err("APPDATA ortam değişkeni bulunamadı".to_string());
        };
        let mtime = match std::fs::metadata(&path).and_then(|m| m.modified()) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                self.entries.clear();
                self.mtime = None;
                self.loaded = true;
                return Ok(());
            }
            Err(e) => return Err(format!("notlar.md bilgisi okunamadı: {e}")),
        };
        if self.loaded && self.mtime == Some(mtime) {
            return Ok(());
        }
        let content = std::fs::read_to_string(&path)
            .map_err(|e| format!("notlar.md okunamadı: {e}"))?;
        self.entries = parse_entries(&content);
        self.mtime = Some(mtime);
        self.loaded = true;
        Ok(())
    }
}

/// `%APPDATA%\Flux\notlar.md` yolunu döndürür.
pub fn path() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|p| PathBuf::from(p).join("Flux").join("notlar.md"))
}

/// Dosya yoksa `# Flux notları` başlığıyla oluşturur.
pub fn ensure_file() -> Result<PathBuf, String> {
    let path = path().ok_or_else(|| "APPDATA ortam değişkeni bulunamadı".to_string())?;
    if !path.exists() {
        write_atomic(&path, HEADER)?;
    }
    Ok(path)
}

fn write_atomic(path: &Path, content: &str) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("klasör oluşturulamadı: {e}"))?;
    }
    let tmp = path.with_extension("md.tmp");
    std::fs::write(&tmp, content.as_bytes()).map_err(|e| format!("geçici dosya yazılamadı: {e}"))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("dosya taşınamadı: {e}"))?;
    Ok(())
}

/// `- YYYY-AA-GG SS:DD <metin>` satırı üretir.
pub fn format_note_line(dt: LocalDateTime, text: &str) -> String {
    format!(
        "- {:04}-{:02}-{:02} {:02}:{:02} {}",
        dt.year,
        dt.month,
        dt.day,
        dt.hour,
        dt.minute,
        text.trim()
    )
}

/// `- [ ] <metin>` satırı üretir.
pub fn format_todo_line(text: &str) -> String {
    format!("- [ ] {}", text.trim())
}

/// Sorguyu ayrıştırır: `not <metin>`, `yap <metin>` veya `notlar`/`yapilacaklar`.
pub fn parse_query(q: &str) -> Option<NotesQuery<'_>> {
    let q = q.trim();
    if q.is_empty() {
        return None;
    }
    if let Some(pos) = q.find(char::is_whitespace) {
        let first = crate::apps::fold(&q[..pos]);
        let rest = q[pos..].trim();
        if !rest.is_empty() {
            match first.as_str() {
                "not" => return Some(NotesQuery::AddNote(rest)),
                "yap" => return Some(NotesQuery::AddTodo(rest)),
                _ => {}
            }
        }
    }
    let fq = crate::apps::fold(q);
    if fq.chars().count() >= 3 && ("notlar".starts_with(&fq) || "yapilacaklar".starts_with(&fq)) {
        return Some(NotesQuery::List);
    }
    None
}

/// `notlar.md` içeriğindeki not ve yapılacak satırlarını sırayla ayrıştırır.
pub fn parse_entries(content: &str) -> Vec<NoteEntry> {
    let mut out = Vec::new();
    let mut counts: HashMap<(bool, String), usize> = HashMap::new();
    for raw in content.lines() {
        let t = raw.trim_end_matches('\r').trim_start();
        if let Some((done, rest)) = parse_todo_line(t) {
            let text = rest.trim().to_string();
            if text.is_empty() {
                continue;
            }
            let occ = *counts
                .entry((done, text.clone()))
                .and_modify(|c| *c += 1)
                .or_insert(0);
            out.push(NoteEntry::Todo { done, text, occ });
        } else if let Some(rest) = t.strip_prefix("- ") {
            let rest = rest.trim();
            if rest.is_empty() {
                continue;
            }
            let (timestamp, text) = split_note_timestamp(rest);
            out.push(NoteEntry::Note { timestamp, text });
        }
    }
    out
}

/// Son `limit` öğeyi en yeni üstte olacak şekilde döndürür.
pub fn recent_entries(entries: &[NoteEntry], limit: usize) -> Vec<NoteEntry> {
    entries.iter().rev().take(limit).cloned().collect()
}

fn parse_todo_line(trimmed: &str) -> Option<(bool, &str)> {
    if let Some(rest) = trimmed.strip_prefix("- [ ] ") {
        Some((false, rest))
    } else if let Some(rest) = trimmed
        .strip_prefix("- [x] ")
        .or_else(|| trimmed.strip_prefix("- [X] "))
    {
        Some((true, rest))
    } else {
        None
    }
}

fn split_note_timestamp(rest: &str) -> (Option<String>, String) {
    let b = rest.as_bytes();
    let has_ts = b.len() >= 17
        && b[0..4].iter().all(u8::is_ascii_digit)
        && b[4] == b'-'
        && b[5..7].iter().all(u8::is_ascii_digit)
        && b[7] == b'-'
        && b[8..10].iter().all(u8::is_ascii_digit)
        && b[10] == b' '
        && b[11..13].iter().all(u8::is_ascii_digit)
        && b[13] == b':'
        && b[14..16].iter().all(u8::is_ascii_digit)
        && b[16] == b' ';
    if has_ts {
        let body = rest[17..].trim();
        if !body.is_empty() {
            return (Some(rest[..16].to_string()), body.to_string());
        }
    }
    (None, rest.to_string())
}

fn parse_todo_id(id: &str) -> Option<(bool, usize, &str)> {
    let mut parts = id.splitn(3, ':');
    let state = parts.next()?;
    let occ_str = parts.next()?;
    let text = parts.next()?;
    let done = match state {
        " " => false,
        "x" => true,
        _ => return None,
    };
    let occ = occ_str.parse::<usize>().ok()?;
    Some((done, occ, text))
}

/// Dosya metni içinde `(done, text)` içeriğiyle eşleşen `target_occ` sırasındaki
/// yapılacak satırını `[ ]` <-> `[x]` arasında değiştirir.
pub fn toggle_todo_in_text(
    content: &str,
    done: bool,
    text: &str,
    target_occ: usize,
) -> Option<String> {
    let mut out = String::with_capacity(content.len());
    let mut seen = 0usize;
    let mut changed = false;

    for seg in content.split_inclusive('\n') {
        let (line, nl) = if let Some(s) = seg.strip_suffix("\r\n") {
            (s, "\r\n")
        } else if let Some(s) = seg.strip_suffix('\n') {
            (s, "\n")
        } else {
            (seg, "")
        };

        let trimmed = line.trim_start();
        let indent = &line[..line.len() - trimmed.len()];
        let mut replaced = false;

        if !changed
            && let Some((line_done, rest)) = parse_todo_line(trimmed)
            && line_done == done
            && rest.trim() == text
        {
            if seen == target_occ {
                let mark = if done { ' ' } else { 'x' };
                out.push_str(indent);
                out.push_str("- [");
                out.push(mark);
                out.push_str("] ");
                out.push_str(rest);
                out.push_str(nl);
                changed = true;
                replaced = true;
            }
            seen += 1;
        }
        if !replaced {
            out.push_str(seg);
        }
    }

    changed.then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dt() -> LocalDateTime {
        LocalDateTime {
            year: 2026,
            month: 12,
            day: 7,
            hour: 5,
            minute: 10,
        }
    }

    #[test]
    fn format_note_and_todo_lines() {
        assert_eq!(format_note_line(dt(), "  deneme notu "), "- 2026-12-07 05:10 deneme notu");
        assert_eq!(format_todo_line("  süt al  "), "- [ ] süt al");
    }

    #[test]
    fn query_parsing_cases() {
        assert_eq!(parse_query("not deneme"), Some(NotesQuery::AddNote("deneme")));
        assert_eq!(parse_query("NOT   toplantı notu "), Some(NotesQuery::AddNote("toplantı notu")));
        assert_eq!(parse_query("yap ekmek al"), Some(NotesQuery::AddTodo("ekmek al")));
        assert_eq!(parse_query("notlar"), Some(NotesQuery::List));
        assert_eq!(parse_query("yapılacaklar"), Some(NotesQuery::List));
        assert_eq!(parse_query("yapilacak"), Some(NotesQuery::List));
        assert_eq!(parse_query("not"), Some(NotesQuery::List));
        assert_eq!(parse_query("yap"), Some(NotesQuery::List));
        assert_eq!(parse_query("notepad"), None);
        assert_eq!(parse_query("note"), None);
        assert_eq!(parse_query("no"), None);
    }

    #[test]
    fn toggle_todo_picks_exact_occurrence_when_duplicate_text() {
        let doc = "\
# Flux notları
- [ ] süt al
- 2026-12-07 05:00 ara not
- [ ] süt al
- [x] ekmek al
";
        // İkinci "- [ ] süt al" satırını işaretle (occ = 1).
        let after_second = toggle_todo_in_text(doc, false, "süt al", 1).unwrap();
        assert_eq!(
            after_second,
            "\
# Flux notları
- [ ] süt al
- 2026-12-07 05:00 ara not
- [x] süt al
- [x] ekmek al
"
        );

        // İlk "- [ ] süt al" satırını işaretle (occ = 0).
        let after_first = toggle_todo_in_text(&after_second, false, "süt al", 0).unwrap();
        assert_eq!(
            after_first,
            "\
# Flux notları
- [x] süt al
- 2026-12-07 05:00 ara not
- [x] süt al
- [x] ekmek al
"
        );

        // "[x] ekmek al" satırını geri al.
        let undone = toggle_todo_in_text(&after_first, true, "ekmek al", 0).unwrap();
        assert!(undone.contains("- [ ] ekmek al"));
    }

    #[test]
    fn recent_entries_returns_last_n_newest_first() {
        let mut doc = String::from("# Flux notları\n");
        for i in 1..=10 {
            doc.push_str(&format!("- 2026-12-07 05:{i:02} not {i}\n"));
        }
        doc.push_str("- [ ] son iş\n");

        let parsed = parse_entries(&doc);
        assert_eq!(parsed.len(), 11);

        let recent = recent_entries(&parsed, 8);
        assert_eq!(recent.len(), 8);
        assert_eq!(
            recent[0],
            NoteEntry::Todo {
                done: false,
                text: "son iş".into(),
                occ: 0,
            }
        );
        assert_eq!(
            recent[1],
            NoteEntry::Note {
                timestamp: Some("2026-12-07 05:10".into()),
                text: "not 10".into(),
            }
        );
        assert_eq!(
            recent[7],
            NoteEntry::Note {
                timestamp: Some("2026-12-07 05:04".into()),
                text: "not 4".into(),
            }
        );
    }

    #[test]
    fn todo_id_roundtrip_with_colons() {
        let id = NoteEntry::todo_id(false, 2, "saat 15:30: toplantı");
        assert_eq!(parse_todo_id(&id), Some((false, 2, "saat 15:30: toplantı")));
    }
}
