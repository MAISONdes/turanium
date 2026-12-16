//! The Notes tab: short notes, kept in `data\notes.json` by themselves.

pub mod panel;

use serde::{Deserialize, Serialize};

/// The most notes there are.
pub const MOST: usize = 100;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Note {
    pub text: String,
    /// When it was last written in (ms since 1970).
    pub at_ms: i64,
}

impl Note {
    pub fn is_blank(&self) -> bool {
        self.text.trim().is_empty()
    }

    /// Its first line with something in it.
    pub fn title(&self) -> &str {
        self.text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or(crate::i18n::tr("New note"))
    }
}

/// Without the blank ones, the last written in first.
pub fn tidied(notes: &[Note]) -> Vec<Note> {
    let mut out: Vec<Note> = notes.iter().filter(|n| !n.is_blank()).cloned().collect();
    out.sort_by_key(|n| std::cmp::Reverse(n.at_ms));
    out
}

/// Saves a new note at the top of `file`, returning it unless `text` is blank
/// or the list is already full.
pub fn append_note(file: &std::path::Path, text: &str, at_ms: i64) -> std::io::Result<Option<Note>> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let mut notes = tidied(&crate::kept::load::<Vec<Note>>(file));
    if notes.len() >= MOST {
        return Ok(None);
    }
    // Sort ahead of existing notes even when added within the same millisecond.
    let at_ms = at_ms.max(notes.iter().map(|n| n.at_ms + 1).max().unwrap_or(at_ms));
    let note = Note { text: text.to_string(), at_ms };
    notes.insert(0, note.clone());
    crate::kept::save(file, &tidied(&notes))?;
    Ok(Some(note))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(text: &str, at_ms: i64) -> Note {
        Note { text: text.into(), at_ms }
    }

    #[test]
    fn a_note_is_called_by_its_first_words() {
        assert_eq!(note("\n  Shopping \nmilk", 0).title(), "Shopping");
        assert_eq!(note(" \n", 0).title(), "New note");
    }

    #[test]
    fn the_last_written_comes_first_and_blank_ones_go() {
        let n = tidied(&[note("old", 1), note("  ", 9), note("new", 5)]);
        assert_eq!(n, [note("new", 5), note("old", 1)]);
    }

    #[test]
    fn appending_a_note_saves_it_first_without_dropping_existing_ones() {
        let file = crate::kept::test_file("notes-append");
        let _ = std::fs::remove_file(&file);
        assert_eq!(append_note(&file, "   ", 10).unwrap(), None);
        let first = append_note(&file, "first", 10).unwrap().unwrap();
        let second = append_note(&file, "second", 10).unwrap().unwrap();
        assert!(second.at_ms > first.at_ms);
        let loaded = tidied(&crate::kept::load::<Vec<Note>>(&file));
        assert_eq!(loaded, [second, first]);
        std::fs::remove_file(&file).unwrap();
    }
}
