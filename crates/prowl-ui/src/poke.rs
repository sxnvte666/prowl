//! Undocumented on purpose (owner): keep it out of the docs. What `prowl_core::poke` wakes up,
//! drawn in the units of packaging/prowl.svg (512 wide, the card's edge at `EDGE`).

use egui::{Color32, Pos2, Rect, Shape, Stroke, Vec2};
use prowl_core::{anim::Smooth, poke::Poke, theme::Theme};

const EDGE: f32 = 340.0;
/// From the tips of the ears to the edge.
const TALL: f32 = 264.0;
const EYES: [f32; 2] = [195.0, 317.0];
const BLINK_EVERY: f32 = 4.2;
const BLINK: f32 = 0.22;
/// The icon's colors, not theme tokens: it stays orange in every theme (owner).
const FUR: Color32 = Color32::from_rgb(0xF2, 0xA6, 0x5A);
const PINK: Color32 = Color32::from_rgb(0xEE, 0x80, 0x88);
const DARK: Color32 = Color32::from_rgb(0x13, 0x12, 0x14);

#[derive(Default)]
pub struct Pose {
    rise: Smooth,
    look: [Smooth; 2],
    tilt: Smooth,
    /// How much of each face shows.
    faces: [Smooth; 3],
    t: f32,
    pub pointer: Pos2,
}

/// The outline of `pts` (convex; one or two points too) grown by `r`, with round corners.
fn round(pts: &[(f32, f32)], r: f32) -> Vec<Pos2> {
    let n = pts.len();
    let at = |i: usize| Pos2::new(pts[i % n].0, pts[i % n].1);
    let mut out = Vec::new();
    for i in 0..n {
        let (before, after) = ((at(i) - at(i + n - 1)).angle(), (at(i + 1) - at(i)).angle());
        let turn = if n == 1 { std::f32::consts::TAU } else { (after - before).rem_euclid(std::f32::consts::TAU) };
        let steps = (turn * 6.0).ceil().max(1.0);
        out.extend((0..=steps as usize).map(|k| at(i) + r * Vec2::angled(before - std::f32::consts::FRAC_PI_2 + turn * k as f32 / steps)));
    }
    out
}

fn scale(theme: &Theme) -> f32 {
    theme.dash_icon_size / 180.0
}

impl Pose {
    /// Back to sleep, at once.
    pub fn reset(&mut self) {
        *self = Self { pointer: self.pointer, ..Self::default() };
    }

    /// True while it is up: it blinks and looks around, so every frame is drawn.
    pub fn step(&mut self, poke: &Poke, open: bool, theme: &Theme, dt: f32) -> bool {
        let up = open && poke.awake();
        self.rise.target = if up { 1.0 } else { 0.0 };
        self.tilt.target = [0.0, 0.0, -0.12, 0.12][poke.face()];
        for (i, f) in self.faces.iter_mut().enumerate() {
            f.target = if poke.face() == i + 1 { 1.0 } else { 0.0 };
            f.step(dt, theme.popup_anim_ms);
        }
        self.tilt.step(dt, theme.popup_anim_ms * 1.5);
        self.t += dt;
        self.rise.step(dt, theme.popup_anim_ms * 6.0) || up
    }

    /// How far the card moves down to make room.
    pub fn room(&self, theme: &Theme) -> f32 {
        TALL * scale(theme) * (self.rise.value * 1.8).min(1.0)
    }

    /// Everything but the paws, behind the card. Returns where a click finds it.
    pub fn draw(&mut self, p: &egui::Painter, card: Rect, theme: &Theme, dt: f32) -> Option<Rect> {
        if self.rise.value == 0.0 {
            return None;
        }
        let s = scale(theme);
        let edge = card.center_top();
        let hit = Rect::from_min_max(edge - Vec2::new(134.0, TALL) * s, edge + Vec2::new(134.0, 34.0) * s);
        let p = p.with_clip_rect(Rect::everything_above(card.top()).intersect(p.clip_rect()));

        let off = self.pointer - hit.center();
        let to = if self.pointer.x < 0.0 { Vec2::ZERO } else { off / off.length().max(120.0) * Vec2::new(13.0, 10.0) };
        for (l, t) in self.look.iter_mut().zip([to.x, to.y]) {
            l.target = t;
            l.step(dt, theme.popup_anim_ms);
        }
        let look = Vec2::new(self.look[0].value, self.look[1].value);
        let [purr, wink, wonder] = [0, 1, 2].map(|i| self.faces[i].value);
        let sunk = 1.0 - ((self.rise.value - 0.3) / 0.7).clamp(0.0, 1.0);
        let shake = purr * (self.t * 40.0).sin() * 2.5;
        let turn = egui::emath::Rot2::from_angle(self.tilt.value);
        let place = |q: Pos2| edge + s * (turn * (q - Pos2::new(256.0, EDGE)) + Vec2::new(0.0, sunk * (TALL + 30.0) + shake));
        let fill = |pts: Vec<Pos2>, c: Color32| _ = p.add(Shape::convex_polygon(pts.into_iter().map(place).collect(), c, Stroke::NONE));
        
        let line = |pts: &[(f32, f32)], a: f32| {
            if a > 0.01 {
                p.add(Shape::line(pts.iter().map(|q| place(Pos2::new(q.0, q.1))).collect(), Stroke::new(11.0 * s, FUR.lerp_to_gamma(DARK, a.min(1.0)))));
            }
        };
        // Blended here: see-through colors come out grey on it, and unseen ones still leave an outline.
        let part = |pts: Vec<Pos2>, c: Color32, a: f32| {
            if a > 0.01 {
                fill(pts, FUR.lerp_to_gamma(c, a.min(1.0)));
            }
        };
        let ears = [[(128.0, 236.0), (146.0, 88.0), (246.0, 162.0)], [(266.0, 162.0), (366.0, 88.0), (384.0, 236.0)]];
        for e in &ears {
            fill(round(e, 10.0), FUR);
        }
        let curve = |a: f32, b: f32, c: f32, d: f32, t: f32| { let u = 1.0 - t; u * u * u * a + 3.0 * u * u * t * b + 3.0 * u * t * t * c + t * t * t * d };
        let half: Vec<(f32, f32)> = (0..=12).map(|i| i as f32 / 12.0).map(|t| (curve(122.0, 122.0, 182.0, 256.0, t), curve(260.0, 182.0, 142.0, 142.0, t))).collect();
        let mut head = vec![(122.0, 400.0)];
        head.extend(&half);
        head.extend(half.iter().rev().skip(1).map(|q| (512.0 - q.0, q.1)));
        head.push((390.0, 400.0));
        fill(round(&head, 10.0), FUR);
        // Again inside their smooth outlines: the head's own leaves a seam across them.
        for e in &ears {
            let mut m = egui::Mesh::default();
            for q in round(e, 10.0 - 1.0 / s) {
                m.colored_vertex(place(q), FUR);
            }
            for i in 2..m.vertices.len() as u32 {
                m.add_triangle(0, i - 1, i);
            }
            p.add(Shape::mesh(m));
        }
        fill(round(&[(156.0, 170.0), (164.0, 122.0), (204.0, 154.0)], 1.0), PINK);
        fill(round(&[(308.0, 154.0), (348.0, 122.0), (356.0, 170.0)], 1.0), PINK);

        let phase = self.t % BLINK_EVERY - (BLINK_EVERY - BLINK);
        let lid = if phase > 0.0 { 1.0 - 0.92 * (phase / BLINK * std::f32::consts::PI).sin() } else { 1.0 };
        for (i, x) in EYES.into_iter().enumerate() {
            let open = 1.0 - purr - if i == 1 { wink } else { 0.0 };
            let size = Vec2::new(1.0 + 0.45 * wonder, lid * (1.0 + 0.2 * wonder));
            let c = Pos2::new(x, 253.0);
            part(round(&[(x, 241.0), (x, 265.0)], 15.0).into_iter().map(|q| c + (q - c) * size + look).collect(), DARK, open);
            let arc = |bend: f32| (0..=10).map(|k| k as f32 / 5.0 - 1.0).map(|t| (x + 21.0 * t, 258.0 + bend * (1.0 - t * t))).collect::<Vec<_>>();
            line(&arc(-17.0), purr);
            if i == 1 {
                line(&arc(8.0), wink);
            }
            let cheek = Pos2::new([166.0, 346.0][i], 298.0);
            part(round(&[(cheek.x, cheek.y)], 20.0).into_iter().map(|q| cheek + (q - cheek) * Vec2::new(1.0, 0.55)).collect(), PINK, 0.55 * (purr + wink + wonder).min(1.0));
        }
        part(round(&[(256.0, 312.0), (256.0, 322.0)], 10.0), PINK, wink);
        fill(round(&[(242.0, 296.0), (270.0, 296.0), (256.0, 311.0)], 1.0), PINK);
        Some(hit)
    }

    /// The paws, over the card's edge.
    pub fn draw_paws(&self, p: &egui::Painter, card: Rect, theme: &Theme) {
        let out = ((self.rise.value - 0.2) / 0.4).clamp(0.0, 1.0);
        if out > 0.0 {
            for x in [176.0, 336.0] {
                let r = Rect::from_center_size(card.center_top() + Vec2::new(x - 256.0, 3.0) * scale(theme), Vec2::new(76.0, 62.0 * out) * scale(theme));
                p.rect_filled(r, r.height() / 2.0, FUR);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outlines_grow_around_points_segments_and_triangles() {
        for pts in [&[(5.0, 5.0)][..], &[(0.0, 0.0), (0.0, 9.0)], &[(0.0, 0.0), (9.0, 0.0), (4.0, 7.0)]] {
            let out = round(pts, 2.0);
            let near = |q: &Pos2| pts.iter().map(|c| q.distance(Pos2::new(c.0, c.1))).fold(f32::MAX, f32::min);
            assert!(out.iter().all(|q| (near(q) - 2.0).abs() < 1e-3), "{pts:?} {out:?}");
        }
    }
}
