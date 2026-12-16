//! Turanium's mark beside its name in Settings: the app icon's flat small
//! drawing (a crystal, a turquoise T, an amber core), from the same 256-unit
//! grid as `res/icon/make_icon.py`, so the two never drift apart.

use windows::Foundation::Numerics::Vector2;

use crate::config::Rgba;
use crate::ui::painter::Painter;

/// The icon's small drawing (what it uses at 16 to 24 px): colour, then
/// corners on a 256-unit square.
const MARK: [(Rgba, &[f32]); 3] = [
    (Rgba(0x1B, 0x35, 0x4E, 0xFF), &[64., 10., 192., 10., 246., 64., 246., 174., 164., 246., 92., 246., 10., 174., 10., 64.]),
    (Rgba(0x46, 0xF5, 0xEC, 0xFF), &[30., 65., 87., 65., 128., 104., 169., 65., 226., 65., 210., 111., 155., 111., 155., 177., 101., 222., 101., 111., 46., 111.]),
    (Rgba(0xFF, 0xB4, 0x41, 0xFF), &[128., 24., 161., 56., 128., 88., 95., 56.]),
];

/// The mark's shapes placed in a square of `side` DIPs at (`x`, `y`).
pub fn shapes(x: f32, y: f32, side: f32) -> Vec<(Rgba, Vec<Vector2>)> {
    let k = side / 256.0;
    MARK.iter()
        .map(|(c, pts)| (*c, pts.chunks(2).map(|p| Vector2 { x: x + p[0] * k, y: y + p[1] * k }).collect()))
        .collect()
}

pub fn draw(p: &mut Painter, x: f32, y: f32, side: f32) {
    for (c, pts) in shapes(x, y, side) {
        p.fill_polygon(&pts, c);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mark_stays_inside_its_square() {
        for (_, pts) in shapes(20.0, 24.0, 26.0) {
            assert!(pts.iter().all(|v| (20.0..=46.0).contains(&v.x) && (24.0..=50.0).contains(&v.y)));
        }
    }

    #[test]
    fn the_core_sits_above_the_t_like_the_icon() {
        let s = shapes(0.0, 0.0, 256.0);
        let top = |pts: &[Vector2]| pts.iter().map(|v| v.y).fold(f32::MAX, f32::min);
        assert!(top(&s[2].1) < top(&s[1].1), "the amber core is above the T");
    }
}
