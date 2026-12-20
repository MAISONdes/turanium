//! A one-line text field in the island: what is typed, clipboard editing
//! (Ctrl+V/C/X/A/Z, Ctrl+Backspace, Shift+Insert), cursor movement and selection,
//! and the keyboard, which it takes when clicked and hands back when done.

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, VIRTUAL_KEY, VK_CONTROL, VK_DELETE, VK_END, VK_HOME, VK_INSERT, VK_LEFT, VK_MENU,
    VK_RIGHT, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, IsWindow, SetForegroundWindow};

use crate::clipboard::watch::{self, Payload};
use crate::layout::RectF;
use crate::log;
use crate::ui::painter::{Painter, TextStyle};

/// Room for a typed path or a snippet's text (`;key = text`); the field
/// scrolls sideways, so a long line still shows its end.
pub const MAX_TEXT: usize = 1000;
const MAX_UNDO: usize = 32;

/// Control characters produced by Windows `TranslateMessage` for Ctrl+letter.
const CTRL_A: char = '\u{1}';
const CTRL_C: char = '\u{3}';
const CTRL_V: char = '\u{16}';
const CTRL_X: char = '\u{18}';
const CTRL_Z: char = '\u{1a}';
const CTRL_BACKSPACE: char = '\u{7f}';
const CARET_H: f32 = 14.0;

fn held(key: VIRTUAL_KEY) -> bool {
    unsafe { GetKeyState(key.0 as i32) < 0 }
}

/// True when Ctrl is held without Alt (so Turkish/EU AltGr is never treated as Ctrl).
fn ctrl_only() -> bool {
    held(VK_CONTROL) && !held(VK_MENU)
}

/// The keyboard while something in the island is typed into.
#[derive(Default)]
pub struct Keyboard {
    active: bool,
    /// The window that had the keyboard before, and the island's own.
    prev: Option<isize>,
    own: isize,
}

impl Keyboard {
    pub fn active(&self) -> bool {
        self.active
    }

    /// Takes the keyboard for the island's window.
    pub fn focus(&mut self, hwnd: HWND) {
        if self.has_keyboard() {
            return;
        }
        self.active = true;
        self.own = hwnd.0 as isize;
        let prev = unsafe { GetForegroundWindow() };
        if prev != hwnd && !prev.0.is_null() {
            self.prev = Some(prev.0 as isize);
        }
        unsafe {
            let _ = SetForegroundWindow(hwnd);
        }
    }

    /// Whether what is typed comes here: the user may have clicked into
    /// another window since.
    pub fn has_keyboard(&self) -> bool {
        self.active && unsafe { GetForegroundWindow() }.0 as isize == self.own
    }

    /// Active for drawing: verifies foreground when bound to a real window,
    /// while still rendering the caret in headless `picture_` tests (`own == 0`).
    pub fn shown_active(&self) -> bool {
        self.active && (self.own == 0 || unsafe { GetForegroundWindow() }.0 as isize == self.own)
    }

    /// Done, with the keyboard about to go elsewhere by itself.
    pub fn let_go(&mut self) {
        self.active = false;
        self.prev = None;
    }

    /// Gives the keyboard back to the window that had it, unless the user
    /// has already moved on to another.
    pub fn release(&mut self) {
        let ours = self.has_keyboard();
        self.active = false;
        if let Some(h) = self.prev.take().filter(|&raw| ours && raw != 0) {
            let hwnd = HWND(h as *mut _);
            unsafe {
                if IsWindow(Some(hwnd)).as_bool() {
                    let _ = SetForegroundWindow(hwnd);
                }
            }
        }
    }
}

#[derive(Default)]
pub struct Field {
    pub text: String,
    keys: Keyboard,
    /// Caret and selection anchor byte offsets in `self.text` (always clamped on use).
    caret: usize,
    anchor: usize,
    /// Last `self.text.len()` observed by `Field` so external edits (`field.text = ...`)
    /// automatically snap the caret to the end and clear stale selection.
    synced_len: usize,
    undo: Vec<(String, usize)>,
}

impl Field {
    /// Being typed into, for a picture: without a window.
    #[cfg(test)]
    pub fn typed(text: &str) -> Field {
        let len = text.len();
        Field {
            text: text.into(),
            keys: Keyboard { active: true, ..Keyboard::default() },
            caret: len,
            anchor: len,
            synced_len: len,
            undo: Vec::new(),
        }
    }

    pub fn active(&self) -> bool {
        self.keys.active()
    }

    pub fn focus(&mut self, hwnd: HWND) {
        self.keys.focus(hwnd);
    }

    pub fn has_keyboard(&self) -> bool {
        self.keys.has_keyboard()
    }

    pub fn let_go(&mut self) {
        self.keys.let_go();
    }

    pub fn release(&mut self) {
        self.keys.release();
    }

    /// Replaces the text cleanly, moving the caret to the end and clearing any selection.
    pub fn set(&mut self, text: impl Into<String>) {
        self.text = text.into();
        let len = self.text.len();
        self.caret = len;
        self.anchor = len;
        self.synced_len = len;
    }

    /// Empties the field cleanly, clearing caret and selection.
    pub fn clear(&mut self) {
        self.text.clear();
        self.caret = 0;
        self.anchor = 0;
        self.synced_len = 0;
    }

    /// Ensures `caret` and `anchor` are valid UTF-8 char boundaries in `self.text`.
    /// If external code mutated `self.text` directly, snaps caret to the end.
    fn sync_cursor(&mut self) {
        let len = self.text.len();
        if len != self.synced_len {
            self.caret = len;
            self.anchor = len;
            self.synced_len = len;
            return;
        }
        self.caret = clamp_boundary(&self.text, self.caret);
        self.anchor = clamp_boundary(&self.text, self.anchor);
    }

    fn sel_range(&self) -> (usize, usize) {
        let len = self.text.len();
        if len != self.synced_len {
            return (len, len);
        }
        let c = clamp_boundary(&self.text, self.caret);
        let a = clamp_boundary(&self.text, self.anchor);
        (c.min(a), c.max(a))
    }

    fn push_undo(&mut self) {
        if self.undo.last().is_some_and(|(t, _)| t == &self.text) {
            return;
        }
        if self.undo.len() >= MAX_UNDO {
            self.undo.remove(0);
        }
        self.undo.push((self.text.clone(), self.caret));
    }

    fn finish_edit(&mut self) {
        self.synced_len = self.text.len();
    }

    fn delete_selection(&mut self) -> bool {
        self.sync_cursor();
        let (lo, hi) = (self.caret.min(self.anchor), self.caret.max(self.anchor));
        if lo == hi {
            return false;
        }
        self.push_undo();
        self.text.replace_range(lo..hi, "");
        self.caret = lo;
        self.anchor = lo;
        self.finish_edit();
        true
    }

    /// Pastes text into the field (normalizing line breaks to single spaces,
    /// replacing any active selection, and respecting `MAX_TEXT`).
    pub fn paste(&mut self, raw: &str) -> bool {
        let clean = normalize_paste(raw);
        if clean.is_empty() {
            return false;
        }
        self.sync_cursor();
        let (lo, hi) = (self.caret.min(self.anchor), self.caret.max(self.anchor));
        let remaining_chars = self.text[..lo].chars().count() + self.text[hi..].chars().count();
        let room = MAX_TEXT.saturating_sub(remaining_chars);
        if room == 0 {
            return false;
        }
        let insert: String = clean.chars().take(room).collect();
        if insert.is_empty() {
            return false;
        }
        self.push_undo();
        self.text.replace_range(lo..hi, &insert);
        self.caret = lo + insert.len();
        self.anchor = self.caret;
        self.finish_edit();
        true
    }

    /// Reads the clipboard (and optionally `CF_HDROP` file paths) and pastes into the field.
    pub fn paste_from(&mut self, hwnd: HWND, allow_files: bool) -> bool {
        let Some(t) = watch::read_paste(hwnd, MAX_TEXT, allow_files) else {
            return false;
        };
        self.paste(&t)
    }

    /// Copies the selected text (or the whole field when nothing is selected) to the clipboard.
    pub fn copy_to(&self, hwnd: HWND) -> bool {
        let (lo, hi) = self.sel_range();
        let slice = if lo < hi { &self.text[lo..hi] } else { self.text.as_str() };
        if slice.is_empty() {
            return false;
        }
        if let Err(e) = watch::write(hwnd, Payload::Text(slice)) {
            log::debug(&format!("copying from a field failed: {e}"));
            return false;
        }
        true
    }

    /// Cuts the selected text (or the whole field when nothing is selected) to the clipboard.
    pub fn cut_to(&mut self, hwnd: HWND) -> bool {
        self.sync_cursor();
        let (lo, hi) = (self.caret.min(self.anchor), self.caret.max(self.anchor));
        if lo == hi {
            if self.text.is_empty() {
                return false;
            }
            if !self.copy_to(hwnd) {
                return false;
            }
            self.push_undo();
            self.clear();
            return true;
        }
        if !self.copy_to(hwnd) {
            return false;
        }
        self.delete_selection()
    }

    pub fn select_all(&mut self) -> bool {
        self.sync_cursor();
        if self.text.is_empty() {
            return false;
        }
        let changed = self.anchor != 0 || self.caret != self.text.len();
        self.anchor = 0;
        self.caret = self.text.len();
        changed
    }

    /// Processes a typed character without clipboard access (kept for unit tests).
    pub fn type_char(&mut self, c: char) {
        self.on_char_inner(c, None, false);
    }

    /// Processes `WM_CHAR` including Ctrl+A/C/X/V/Z and Ctrl+Backspace.
    /// Returns true when the field's text, selection, or caret changed.
    pub fn on_char(&mut self, c: char, hwnd: HWND, allow_files: bool) -> bool {
        self.on_char_inner(c, Some(hwnd), allow_files)
    }

    fn on_char_inner(&mut self, c: char, hwnd: Option<HWND>, allow_files: bool) -> bool {
        self.sync_cursor();
        match c {
            CTRL_A => self.select_all(),
            CTRL_C => {
                if let Some(h) = hwnd {
                    let _ = self.copy_to(h);
                }
                false
            }
            CTRL_X => hwnd.is_some_and(|h| self.cut_to(h)),
            CTRL_V => hwnd.is_some_and(|h| self.paste_from(h, allow_files)),
            CTRL_Z => {
                if let Some((prev, pos)) = self.undo.pop() {
                    self.text = prev;
                    self.caret = clamp_boundary(&self.text, pos);
                    self.anchor = self.caret;
                    self.finish_edit();
                    true
                } else {
                    false
                }
            }
            CTRL_BACKSPACE => {
                if self.delete_selection() {
                    return true;
                }
                if self.caret == 0 {
                    return false;
                }
                let start = prev_word(&self.text, self.caret);
                self.push_undo();
                self.text.replace_range(start..self.caret, "");
                self.caret = start;
                self.anchor = start;
                self.finish_edit();
                true
            }
            '\u{8}' => {
                if self.delete_selection() {
                    return true;
                }
                if self.caret == 0 {
                    return false;
                }
                let prev = prev_char(&self.text, self.caret);
                self.push_undo();
                self.text.replace_range(prev..self.caret, "");
                self.caret = prev;
                self.anchor = prev;
                self.finish_edit();
                true
            }
            '\u{1b}' => {
                if self.text.is_empty() {
                    return false;
                }
                self.push_undo();
                self.clear();
                true
            }
            c if c.is_control() => false,
            c => {
                let (lo, hi) = (self.caret.min(self.anchor), self.caret.max(self.anchor));
                let remaining = self.text[..lo].chars().count() + self.text[hi..].chars().count();
                if remaining >= MAX_TEXT {
                    return false;
                }
                self.push_undo();
                let mut buf = [0u8; 4];
                let s = c.encode_utf8(&mut buf);
                self.text.replace_range(lo..hi, s);
                self.caret = lo + s.len();
                self.anchor = self.caret;
                self.finish_edit();
                true
            }
        }
    }

    /// Processes navigation and editing keys (`←/→/Home/End/Delete`, `Shift+Insert`,
    /// `Ctrl+Insert`, `Shift+Delete`). Returns true if the key was handled.
    pub fn on_key(&mut self, key: VIRTUAL_KEY, hwnd: HWND, allow_files: bool) -> bool {
        self.sync_cursor();
        let word = ctrl_only();
        let select = held(VK_SHIFT);
        match key {
            VK_INSERT if select && !word => {
                let _ = self.paste_from(hwnd, allow_files);
                true
            }
            VK_INSERT if word && !select => {
                let _ = self.copy_to(hwnd);
                true
            }
            VK_DELETE if select && !word => {
                let _ = self.cut_to(hwnd);
                true
            }
            VK_DELETE => {
                if !self.delete_selection() && self.caret < self.text.len() {
                    let end = if word {
                        next_word(&self.text, self.caret)
                    } else {
                        next_char(&self.text, self.caret)
                    };
                    self.push_undo();
                    self.text.replace_range(self.caret..end, "");
                    self.anchor = self.caret;
                    self.finish_edit();
                }
                true
            }
            VK_LEFT => {
                let (lo, hi) = (self.caret.min(self.anchor), self.caret.max(self.anchor));
                if !select && lo < hi {
                    self.caret = lo;
                } else {
                    self.caret = if word {
                        prev_word(&self.text, self.caret)
                    } else {
                        prev_char(&self.text, self.caret)
                    };
                }
                if !select {
                    self.anchor = self.caret;
                }
                true
            }
            VK_RIGHT => {
                let (lo, hi) = (self.caret.min(self.anchor), self.caret.max(self.anchor));
                if !select && lo < hi {
                    self.caret = hi;
                } else {
                    self.caret = if word {
                        next_word(&self.text, self.caret)
                    } else {
                        next_char(&self.text, self.caret)
                    };
                }
                if !select {
                    self.anchor = self.caret;
                }
                true
            }
            VK_HOME => {
                self.caret = 0;
                if !select {
                    self.anchor = 0;
                }
                true
            }
            VK_END => {
                self.caret = self.text.len();
                if !select {
                    self.anchor = self.caret;
                }
                true
            }
            _ => false,
        }
    }

    /// Whether any text is currently selected.
    pub fn has_selection(&self) -> bool {
        let (lo, hi) = self.sel_range();
        lo < hi
    }

    /// Whether Ctrl+A chose all of the text.
    pub fn all_selected(&self) -> bool {
        !self.text.is_empty() && self.sel_range() == (0, self.text.len())
    }

    /// The text (or `hint` while empty and unused) in `r`, with selection and caret.
    pub fn draw(&self, p: &mut Painter, r: RectF, hint: &str, size: f32) {
        let active = self.keys.shown_active();
        let hinting = self.text.is_empty() && !active;
        let (text, color) = if hinting { (hint, p.theme.subtext) } else { (self.text.as_str(), p.theme.text) };
        let st = TextStyle { size, color, ..TextStyle::default() };
        let tw = p.text_width(text, &st).ceil();
        let caret = if self.text.len() == self.synced_len {
            clamp_boundary(&self.text, self.caret)
        } else {
            self.text.len()
        };
        let caret_px = if hinting || caret == text.len() {
            tw
        } else {
            p.text_width(&text[..caret], &st).ceil()
        };
        // Keep the caret inside the visible box when the line is wider than `r.w`.
        let max_over = (tw + 3.0 - r.w).max(0.0);
        let over = if active { (caret_px + 3.0 - r.w).max(0.0).min(max_over) } else { 0.0 };

        let (sel_lo, sel_hi) = self.sel_range();
        if active && sel_lo < sel_hi {
            let x0 = p.text_width(&text[..sel_lo], &st) - over;
            let x1 = p.text_width(&text[..sel_hi], &st) - over;
            let left = (r.x + x0 - 2.0).max(r.x - 2.0);
            let right = (r.x + x1 + 2.0).min(r.x + r.w + 2.0);
            if right > left {
                let a = p.theme.accent;
                let mark = RectF {
                    x: left,
                    y: r.y + (r.h - CARET_H - 4.0) / 2.0,
                    w: right - left,
                    h: CARET_H + 4.0,
                };
                p.round_rect(mark, 3.0, crate::config::Rgba(a.0, a.1, a.2, 0x70));
            }
        }
        if max_over > 0.0 {
            p.push_clip(r);
            p.text(text, RectF { x: r.x - over, w: tw + 2.0, ..r }, &st);
            p.pop_clip();
        } else {
            p.text(text, r, &st);
        }
        if active {
            // A drawn caret, centred in the box (a typed "|" sits low).
            let x = caret_x(r.x, r.w, (caret_px - over).max(0.0));
            let caret_rect = RectF { x, y: r.y + (r.h - CARET_H) / 2.0, w: 1.5, h: CARET_H };
            let c = p.theme.text;
            p.round_rect(caret_rect, 0.75, c);
        }
    }
}

/// Normalizes multiline clipboard text for a single-line field: CRLF/LF/CR/tabs become spaces,
/// other control characters are stripped.
pub fn normalize_paste(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(MAX_TEXT * 4));
    let mut prev_cr = false;
    for c in raw.chars() {
        match c {
            '\r' => {
                out.push(' ');
                prev_cr = true;
            }
            '\n' => {
                if !prev_cr {
                    out.push(' ');
                }
                prev_cr = false;
            }
            '\t' => {
                out.push(' ');
                prev_cr = false;
            }
            c if c.is_control() => {
                prev_cr = false;
            }
            c => {
                out.push(c);
                prev_cr = false;
            }
        }
    }
    out
}

fn clamp_boundary(s: &str, mut at: usize) -> usize {
    if at >= s.len() {
        return s.len();
    }
    while at > 0 && !s.is_char_boundary(at) {
        at -= 1;
    }
    at
}

fn prev_char(s: &str, at: usize) -> usize {
    s[..at].char_indices().next_back().map_or(0, |(i, _)| i)
}

fn next_char(s: &str, at: usize) -> usize {
    s[at..].chars().next().map_or(s.len(), |c| at + c.len_utf8())
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn prev_word(s: &str, mut at: usize) -> usize {
    while at > 0 {
        let p = prev_char(s, at);
        if s[p..at].chars().next().is_some_and(|c| !c.is_whitespace()) {
            break;
        }
        at = p;
    }
    if at == 0 {
        return 0;
    }
    let word = s[prev_char(s, at)..at].chars().next().is_some_and(is_word_char);
    while at > 0 {
        let p = prev_char(s, at);
        let c = s[p..at].chars().next().unwrap_or(' ');
        if c.is_whitespace() || is_word_char(c) != word {
            break;
        }
        at = p;
    }
    at
}

fn next_word(s: &str, mut at: usize) -> usize {
    let len = s.len();
    if at >= len {
        return len;
    }
    let word = s[at..].chars().next().is_some_and(is_word_char);
    while at < len {
        let c = s[at..].chars().next().unwrap_or(' ');
        if c.is_whitespace() || is_word_char(c) != word {
            break;
        }
        at += c.len_utf8();
    }
    while at < len {
        let c = s[at..].chars().next().unwrap_or('a');
        if !c.is_whitespace() {
            break;
        }
        at += c.len_utf8();
    }
    at
}

/// Where the caret goes: just after the typed text, never past the field's end.
fn caret_x(field_x: f32, field_w: f32, text_w: f32) -> f32 {
    field_x + text_w.min(field_w - 2.0) + 1.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caret_sits_after_the_text_and_never_past_the_field() {
        assert_eq!(caret_x(100.0, 80.0, 0.0), 101.0);
        assert_eq!(caret_x(100.0, 80.0, 30.0), 131.0);
        assert_eq!(caret_x(100.0, 80.0, 500.0), 179.0);
    }

    #[test]
    fn typing_edits_the_text() {
        let mut f = Field::typed("ab");
        f.type_char('c');
        assert_eq!(f.text, "abc");
        f.type_char('\u{8}');
        assert_eq!(f.text, "ab");
        f.type_char('\u{1b}');
        assert_eq!(f.text, "");
        f.type_char('\u{8}');
        assert_eq!(f.text, "");
        f.set("ab");
        f.type_char('\r');
        assert_eq!(f.text, "ab");
        f.type_char('é');
        assert_eq!(f.text, "abé");
        let long = "x".repeat(MAX_TEXT);
        f.set(long.clone());
        f.type_char('y');
        assert_eq!(f.text, long);
    }

    #[test]
    fn ctrl_a_selects_everything_and_the_next_key_replaces_it() {
        let mut f = Field::typed("chrome");
        f.type_char(CTRL_A);
        assert!(f.all_selected() && f.text == "chrome");
        f.type_char('x');
        assert!(!f.all_selected());
        assert_eq!(f.text, "x");
        f.type_char(CTRL_A);
        f.type_char('\u{8}');
        assert_eq!(f.text, "", "Backspace clears what is selected");
        // Nothing to select in an empty field.
        f.type_char(CTRL_A);
        assert!(!f.all_selected());
    }

    #[test]
    fn paste_replaces_selection_normalizes_newlines_and_supports_undo() {
        let mut f = Field::typed("hello world");
        f.type_char(CTRL_A);
        assert!(f.paste("line1\r\nline2\tend"));
        assert_eq!(f.text, "line1 line2 end");
        assert!(!f.has_selection());
        // Ctrl+Z undoes the paste.
        f.type_char(CTRL_Z);
        assert_eq!(f.text, "hello world");
    }

    #[test]
    fn ctrl_backspace_deletes_last_word() {
        let mut f = Field::typed("hello turanium   ");
        f.type_char(CTRL_BACKSPACE);
        assert_eq!(f.text, "hello ");
        f.type_char(CTRL_BACKSPACE);
        assert_eq!(f.text, "");
    }

    #[test]
    fn set_clears_previous_ctrl_a_selection() {
        let mut f = Field::typed("C:\\Users");
        f.type_char(CTRL_A);
        assert!(f.all_selected());
        f.set("C:\\Users\\Public\\");
        assert!(!f.all_selected());
        f.type_char('a');
        assert_eq!(f.text, "C:\\Users\\Public\\a");
    }
}
