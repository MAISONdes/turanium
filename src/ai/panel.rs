//! A tile for every assistant the user keeps (#27).

use super::{Face, Tile, tiles};
use crate::config::Rgba;
use crate::controls::system;
use crate::events::AppEvent;
use crate::layout::RectF;
use crate::panels::{Ctx, Panel, PanelId};
use crate::ui::brand::Brands;
use crate::ui::hit::{Action, HitRegion};
use crate::ui::painter::{Align, Painter, TextStyle};

const COLUMNS: usize = 7;
const GAP: f32 = 6.0;
const RADIUS: f32 = 16.0;
const TILE_ALPHA: u8 = 0x12;
const LOGO: f32 = 30.0;
const LABEL_H: f32 = 16.0;
/// Between a logo and its name.
const SPACE: f32 = 10.0;

/// A website's tile and an app's until its icon is read.
const GLYPH_SITE: char = '\u{E774}';
const GLYPH_APP: char = '\u{E71D}';

pub struct AiPanel {
    brands: Brands,
    tiles: Vec<Tile>,
}

impl Default for AiPanel {
    fn default() -> Self {
        Self { brands: Brands::default(), tiles: tiles(&Default::default()) }
    }
}

/// Tile number `i` of `n`: up to seven a row, fewer share the width.
fn tile(i: usize, n: usize, area: RectF) -> RectF {
    let cols = n.clamp(1, COLUMNS);
    let rows = n.div_ceil(cols).max(1);
    let w = (area.w - GAP * (cols - 1) as f32) / cols as f32;
    let h = (area.h - GAP * (rows - 1) as f32) / rows as f32;
    RectF { x: area.x + (i % cols) as f32 * (w + GAP), y: area.y + (i / cols) as f32 * (h + GAP), w, h }
}

fn label_lines(name: &str, fits: impl Fn(&str) -> bool) -> (&str, Option<&str>) {
    if !fits(name) {
        let split = name.char_indices().skip(1)
            .filter(|(_, c)| c.is_whitespace() || c.is_uppercase())
            .map(|(i, _)| (name[..i].trim_end(), name[i..].trim_start()))
            .filter(|(a, b)| !a.is_empty() && !b.is_empty() && fits(a) && fits(b))
            .min_by_key(|(a, b)| a.len().abs_diff(b.len()));
        if let Some((a, b)) = split { return (a, Some(b)) }
    }
    (name, None)
}

impl Panel for AiPanel {
    fn id(&self) -> PanelId {
        PanelId::Ai
    }

    fn on_open(&mut self, ctx: &mut Ctx) {
        self.tiles = tiles(&ctx.cfg.ai);
        if self.tiles.iter().any(|t| matches!(t.face, Face::App(_))) {
            crate::ui::app_icons::start(ctx.tx.clone());
        }
    }

    fn on_close(&mut self, _ctx: &mut Ctx) {}

    fn draw(&mut self, p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let name = TextStyle { size: 11.0, weight: 600, color: theme.text, align: Align::Center, ..TextStyle::default() };
        let n = self.tiles.len();
        for (i, t) in self.tiles.iter().enumerate() {
            let r = tile(i, n, area);
            p.round_rect(r, RADIUS, Rgba(theme.text.0, theme.text.1, theme.text.2, TILE_ALPHA));
            let (first, second) = label_lines(&t.name, |s| p.text_width(s, &name).ceil() <= r.w);
            let labels = if second.is_some() { 2.0 * LABEL_H } else { LABEL_H };
            let space = SPACE.min((r.h - labels - LOGO).max(2.0));
            let side = LOGO.min(r.h - labels - space);
            let y = r.y + (r.h - side - space - labels) / 2.0;
            let logo = RectF { x: r.x + (r.w - side) / 2.0, y, w: side, h: side };
            match &t.face {
                Face::Brand(b) => self.brands.draw(p, *b, logo),
                Face::App(source) => match crate::ui::app_icons::get(source) {
                    Some(bmp) => p.scaled_image(&bmp, logo),
                    None => p.icon(GLYPH_APP, logo, 22.0, theme.subtext),
                },
                Face::Site => p.icon(GLYPH_SITE, logo, 22.0, theme.text),
            }
            let line = RectF { y: y + side + space, h: LABEL_H, ..r };
            p.text(first, line, &name);
            if let Some(second) = second {
                p.text(second, RectF { y: line.y + LABEL_H, ..line }, &name);
            }
            hits.push(HitRegion { rect: r, action: Action::Ai(i), drag: false });
        }
    }

    fn on_action(&mut self, a: &Action, ctx: &mut Ctx) -> bool {
        if let Action::Ai(i) = a
            && let Some(t) = self.tiles.get(*i)
        {
            if super::is_site(&t.target) {
                system::open(&t.target);
            } else if super::opens(&t.target) && !crate::taskbar::pins::invoke_item(&t.target) {
                crate::log::debug("ai: the app did not start");
            }
            ctx.tx.send(AppEvent::CloseIsland);
        }
        false
    }

    fn on_event(&mut self, _e: &AppEvent, _ctx: &mut Ctx) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_brands_break_between_words() {
        assert_eq!(label_lines("NotebookLM", |s| s.len() <= 8), ("Notebook", Some("LM")));
        assert_eq!(label_lines("HuggingChat", |s| s.len() <= 8), ("Hugging", Some("Chat")));
    }

    #[test]
    fn a_name_that_fits_or_has_no_word_break_stays_on_one_line() {
        assert_eq!(label_lines("Claude", |s| s.len() <= 8), ("Claude", None));
        assert_eq!(label_lines("Perplexity", |s| s.len() <= 8), ("Perplexity", None));
    }

    #[test]
    fn every_assistant_has_a_tile_of_its_own_with_room_for_its_name() {
        let area = RectF { x: 0.0, y: 0.0, w: 528.0, h: 202.0 };
        let mut hits = Vec::new();
        crate::ui::painter::shot::take("ai", 528, 202, |p| {
            AiPanel::default().draw(p, area, &mut hits);
            let st = TextStyle { size: 11.0, weight: 600, ..TextStyle::default() };
            for l in &super::super::LINKS {
                for w in [464.0, 504.0, 528.0] {
                    let width = tile(0, super::super::LINKS.len(), RectF { w, ..area }).w;
                    let fits = |s: &str| p.text_width(s, &st).ceil() <= width;
                    let (first, second) = label_lines(l.name, fits);
                    assert!(fits(first) && second.is_none_or(fits), "{} at {w}", l.name);
                }
                assert!(l.url.starts_with("https://"));
            }
        });
        assert_eq!(hits.len(), super::super::LINKS.len());
        let last = hits.last().unwrap().rect;
        assert!(last.x + last.w <= area.w + 0.01 && last.y + last.h <= area.h + 0.01);
    }

    #[test]
    #[ignore = "a picture for the README"]
    fn picture_ai() {
        crate::ui::painter::shot::tab(PanelId::Ai, |p, area, hits| AiPanel::default().draw(p, area, hits));
    }
}
