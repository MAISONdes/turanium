//! Settings' Profiles page: lists workspace profiles and their items, lets the
//! user delete profiles or items, and appends a clipboard path/link via Paste link.

use super::widgets::{self, INSET, Look, Pointer, R_CONTROL, WHITE, faint, lit};
use crate::config::Rgba;
use crate::i18n::tr;
use crate::layout::RectF;
use crate::search::profiles::{MAX_ITEMS, Profile, item_count_label, item_layout_label};
use crate::ui::painter::{Align, Painter, TextStyle};

/// What a press does here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProfilesHit {
    Select(usize),
    RemoveProfile(usize),
    RemoveItem(usize, usize),
    Paste,
}

const TOP: f32 = 62.0;
const CHIP_W: f32 = 150.0;
const CHIP_H: f32 = 42.0;
const GAP: f32 = 10.0;
const ITEM_H: f32 = 30.0;
const LINE_H: f32 = 20.0;
const BUTTON_H: f32 = 30.0;
const BOTTOM: f32 = 20.0;

fn in_row(w: f32) -> usize {
    ((w - 2.0 * INSET + GAP) / (CHIP_W + GAP)).max(1.0) as usize
}

fn chip_at(r: RectF, top: f32, i: usize) -> RectF {
    let n = in_row(r.w);
    let w = (r.w - 2.0 * INSET - (n - 1) as f32 * GAP) / n as f32;
    RectF { x: r.x + INSET + (i % n) as f32 * (w + GAP), y: top + (i / n) as f32 * (CHIP_H + GAP), w, h: CHIP_H }
}

fn grid_h(count: usize, w: f32) -> f32 {
    if count == 0 { 0.0 } else { count.div_ceil(in_row(w)) as f32 * (CHIP_H + GAP) - GAP }
}

fn note(p: &mut Painter, r: RectF, y: f32, words: &str) {
    let st = TextStyle { size: 12.0, color: faint(0x80), ..TextStyle::default() };
    p.text(words, RectF { x: r.x + INSET, y, w: r.w - 2.0 * INSET, h: LINE_H }, &st);
}

/// Draws a profile selector chip leaving room on its right for the remove × button.
fn profile_chip(p: &mut Painter, ptr: &Pointer, r: RectF, name: &str, sub: &str, selected: bool) {
    let look = ptr.look(r);
    if selected {
        let t = p.theme.accent;
        p.round_rect(r, R_CONTROL, Rgba(t.0, t.1, t.2, if look == Look::Pressed { 0x20 } else { 0x2C }));
        p.round_rect_stroke(r, R_CONTROL, 1.5, t);
    } else {
        p.round_rect(r, R_CONTROL, lit(0x0B, look));
        p.round_rect_stroke(r, R_CONTROL, 1.0, faint(if look == Look::Idle { 0x10 } else { 0x20 }));
    }
    let words = RectF { x: r.x + 12.0, w: (r.w - 44.0).max(20.0), ..r };
    let st = TextStyle {
        size: 12.5,
        weight: if selected { 600 } else { 400 },
        color: if selected { WHITE } else { faint(0xDC) },
        ..TextStyle::default()
    };
    p.text(name, RectF { y: r.y + r.h / 2.0 - 16.0, h: 17.0, ..words }, &st);
    let small = TextStyle { size: 11.0, color: faint(0x96), ..TextStyle::default() };
    p.text(sub, RectF { y: r.y + r.h / 2.0 + 1.0, h: 15.0, ..words }, &small);
}

/// Card height for `profiles` with `selected` expanded below the chips.
pub fn height(profiles: &[Profile], selected: usize, w: f32) -> f32 {
    if profiles.is_empty() {
        return TOP + LINE_H + BOTTOM;
    }
    let sel = selected.min(profiles.len() - 1);
    let items = profiles[sel].items.len();
    let items_h = if items == 0 { LINE_H } else { items as f32 * ITEM_H };
    let paste_h = if items < MAX_ITEMS { GAP + LINE_H + 8.0 + BUTTON_H } else { GAP + LINE_H };
    TOP + grid_h(profiles.len(), w) + GAP + 6.0 + items_h + paste_h + BOTTOM
}

/// Draws profile chips, the selected profile's items, and the Paste link action.
pub fn draw(
    p: &mut Painter,
    ptr: &Pointer,
    r: RectF,
    profiles: &[Profile],
    selected: usize,
    said: Option<&str>,
    hits: &mut Vec<(RectF, ProfilesHit)>,
) {
    let x0 = r.x + INSET;
    let w = r.w - 2.0 * INSET;
    let mut y = r.y + TOP;
    if profiles.is_empty() {
        note(p, r, y, tr("No profiles yet."));
        return;
    }
    let sel = selected.min(profiles.len() - 1);
    for (i, prof) in profiles.iter().enumerate() {
        let chip = chip_at(r, y, i);
        let sub = item_count_label(prof.items.len());
        profile_chip(p, ptr, chip, &prof.name, &sub, i == sel);
        hits.push((chip, ProfilesHit::Select(i)));
        let x_btn = RectF { x: chip.x + chip.w - 30.0, w: 26.0, ..chip };
        widgets::cross(p, ptr, x_btn, 9.0);
        hits.push((x_btn, ProfilesHit::RemoveProfile(i)));
    }
    y += grid_h(profiles.len(), r.w) + GAP + 6.0;

    let active = &profiles[sel];
    if active.items.is_empty() {
        note(p, r, y, tr("No items in this profile yet."));
        y += LINE_H;
    } else {
        let name_st = TextStyle { size: 12.5, weight: 600, color: WHITE, ellipsis: true, ..TextStyle::default() };
        let target_st = TextStyle { size: 11.5, color: faint(0x88), ellipsis: true, ..TextStyle::default() };
        let plain_st = TextStyle { size: 12.0, color: WHITE, ellipsis: true, ..TextStyle::default() };
        let layout_st = TextStyle { size: 11.0, color: faint(0x9A), align: Align::Right, ellipsis: true, ..TextStyle::default() };
        for (j, item) in active.items.iter().enumerate() {
            if j > 0 {
                widgets::hairline(p, x0, y, w);
            }
            let line = RectF { x: x0, y, w, h: ITEM_H };
            let mut text_w = (w - 34.0).max(40.0);
            if let Some(badge) = item_layout_label(item) {
                let badge_w = (p.text_width(badge, &layout_st).ceil() + 6.0).min(120.0);
                let bx = x0 + w - 34.0 - badge_w;
                if bx > x0 + 60.0 {
                    p.text(badge, RectF { x: bx, w: badge_w, ..line }, &layout_st);
                    text_w = (bx - x0 - 8.0).max(40.0);
                }
            }
            if item.label.is_empty() {
                p.text(&item.target, RectF { w: text_w, ..line }, &plain_st);
            } else {
                let lw = (text_w * 0.36).clamp(80.0, 200.0).min((text_w - 48.0).max(40.0));
                p.text(&item.label, RectF { w: lw, ..line }, &name_st);
                let tx = x0 + lw + 10.0;
                let tw = (text_w - lw - 10.0).max(40.0);
                p.text(&item.target, RectF { x: tx, w: tw, ..line }, &target_st);
            }
            let x_btn = RectF { x: x0 + w - 28.0, w: 28.0, ..line };
            widgets::cross(p, ptr, x_btn, 10.0);
            hits.push((x_btn, ProfilesHit::RemoveItem(sel, j)));
            y += ITEM_H;
        }
    }

    y += GAP;
    if active.items.len() < MAX_ITEMS {
        note(p, r, y, tr("Copy a path, folder or link, then press Paste link to add it to this profile."));
        y += LINE_H + 8.0;
        let b = widgets::button(p, ptr, x0, y, tr("Paste link"));
        hits.push((b, ProfilesHit::Paste));
        if let Some(said) = said {
            let st = TextStyle { size: 12.0, color: faint(0xB0), ..TextStyle::default() };
            p.text(said, RectF { x: b.x + b.w + 12.0, y: y + 5.0, w: (r.x + r.w - INSET - b.x - b.w - 12.0).max(40.0), h: LINE_H }, &st);
        }
    } else {
        note(p, r, y, tr("This profile is full."));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::profiles::ProfileItem;

    #[test]
    fn profile_chips_items_and_paste_button_stay_inside_the_card() {
        let list = vec![
            Profile {
                name: "Kodlama".into(),
                items: vec![
                    ProfileItem { target: r"shell:AppsFolder\Microsoft.WindowsTerminal_8wekyb3d8bbwe!App".into(), label: "Terminal".into(), layout: Some("left-half".into()) },
                    ProfileItem { target: "https://github.com".into(), label: String::new(), layout: None },
                ],
            },
            Profile { name: "Toplantı".into(), items: vec![] },
        ];
        let h = height(&list, 0, 640.0);
        assert!(h > height(&[], 0, 640.0));
        let mut hits = Vec::new();
        crate::ui::painter::shot::take("settings-profiles-check", 640, h as u32, |p| {
            draw(p, &Pointer::default(), RectF { x: 0.0, y: 0.0, w: 640.0, h }, &list, 0, None, &mut hits);
        });
        assert!(hits.iter().any(|(_, h)| *h == ProfilesHit::Select(0)));
        assert!(hits.iter().any(|(_, h)| *h == ProfilesHit::RemoveProfile(0)));
        assert!(hits.iter().any(|(_, h)| *h == ProfilesHit::RemoveItem(0, 1)));
        assert!(hits.iter().any(|(_, h)| *h == ProfilesHit::Paste));
        assert!(hits.iter().all(|(r, _)| r.x >= 0.0 && r.x + r.w <= 640.0 && r.y + r.h <= h));
    }

    #[test]
    #[ignore = "a picture"]
    fn picture_settings_profiles_layout() {
        let list = vec![
            Profile {
                name: "Kodlama".into(),
                items: vec![
                    ProfileItem { target: r"shell:AppsFolder\Microsoft.WindowsTerminal_8wekyb3d8bbwe!App".into(), label: "Terminal".into(), layout: Some("left-half".into()) },
                    ProfileItem { target: r"D:\Demo\Editor.exe".into(), label: "Editor".into(), layout: Some("right-half".into()) },
                    ProfileItem { target: "https://github.com".into(), label: String::new(), layout: None },
                ],
            },
            Profile { name: "Toplantı".into(), items: vec![] },
        ];
        let h = height(&list, 0, 640.0);
        let mut hits = Vec::new();
        crate::ui::painter::shot::take("settings-profiles-layout", 640, h as u32, |p| {
            draw(p, &Pointer::default(), RectF { x: 0.0, y: 0.0, w: 640.0, h }, &list, 0, None, &mut hits);
        });
    }
}
