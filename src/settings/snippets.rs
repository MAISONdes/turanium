//! Settings' Snippets page: lists saved text snippets with one-click removal.

use super::widgets::{self, INSET, Pointer, faint};
use crate::i18n::tr;
use crate::layout::RectF;
use crate::search::snippets::{PREVIEW_MAX_CHARS, Snippet, preview};
use crate::ui::painter::{Painter, TextStyle};

/// What a press does here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnippetsHit {
    Remove(usize),
}

const TOP: f32 = 62.0;
const ROW_H: f32 = 34.0;
const LINE_H: f32 = 20.0;
const GAP: f32 = 10.0;
const BOTTOM: f32 = 20.0;

/// Card height for `count` snippets.
pub fn height(count: usize) -> f32 {
    let list_h = if count == 0 { LINE_H } else { count as f32 * ROW_H };
    TOP + list_h + GAP + LINE_H + BOTTOM
}

/// Draws the saved snippet list and hint line below the card header.
pub fn draw(p: &mut Painter, ptr: &Pointer, r: RectF, list: &[Snippet], hits: &mut Vec<(RectF, SnippetsHit)>) {
    let x0 = r.x + INSET;
    let w = r.w - 2.0 * INSET;
    let mut y = r.y + TOP;
    if list.is_empty() {
        let st = TextStyle { size: 12.0, color: faint(0x88), ..TextStyle::default() };
        p.text(tr("No snippets yet. Built-in keys: ;date, ;time, ;now"), RectF { x: x0, y, w, h: LINE_H }, &st);
        y += LINE_H;
    } else {
        let key_w = (w * 0.28).clamp(90.0, 180.0);
        let key_st = TextStyle { size: 12.5, weight: 600, color: faint(0xFF), mono: true, ellipsis: true, ..TextStyle::default() };
        let prev_st = TextStyle { size: 12.0, color: faint(0x9E), ellipsis: true, ..TextStyle::default() };
        for (i, s) in list.iter().enumerate() {
            if i > 0 {
                widgets::hairline(p, x0, y, w);
            }
            let line = RectF { x: x0, y, w, h: ROW_H };
            p.text(&s.key, RectF { w: key_w, ..line }, &key_st);
            let prev_x = x0 + key_w + 12.0;
            let prev_w = (w - key_w - 12.0 - 32.0).max(40.0);
            p.text(&preview(&s.text, PREVIEW_MAX_CHARS), RectF { x: prev_x, w: prev_w, ..line }, &prev_st);
            let x_btn = RectF { x: x0 + w - 28.0, w: 28.0, ..line };
            widgets::cross(p, ptr, x_btn, 10.0);
            hits.push((x_btn, SnippetsHit::Remove(i)));
            y += ROW_H;
        }
    }
    y += GAP;
    let hint = TextStyle { size: 12.0, color: faint(0x80), ..TextStyle::default() };
    p.text(
        tr("Click × to remove a snippet. Type ;key = text in Search to add or replace one."),
        RectF { x: x0, y, w, h: LINE_H },
        &hint,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn height_grows_with_each_snippet_and_remove_hits_stay_in_bounds() {
        assert!(height(3) > height(0));
        assert_eq!(height(2) + ROW_H, height(3));

        let list = vec![
            Snippet { key: ";imza".into(), text: "Saygılarımla,\nAli".into() },
            Snippet { key: ";mail".into(), text: "ali@example.com".into() },
        ];
        let h = height(list.len());
        let mut hits = Vec::new();
        crate::ui::painter::shot::take("settings-snippets-check", 640, h as u32, |p| {
            draw(p, &Pointer::default(), RectF { x: 0.0, y: 0.0, w: 640.0, h }, &list, &mut hits);
        });
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].1, SnippetsHit::Remove(0));
        assert_eq!(hits[1].1, SnippetsHit::Remove(1));
        assert!(hits.iter().all(|(r, _)| r.x >= 0.0 && r.x + r.w <= 640.0 && r.y + r.h <= h));
    }
}
