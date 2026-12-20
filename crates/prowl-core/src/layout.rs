//! Window splits as a binary tree of view indices.

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

/// Grows view `v` of `panes` over `area`, `t` of the way; the others slide out of it at their own
/// size, so nothing in them wraps anew or sees its terminal shrink. Those wholly out are dropped.
pub fn maximize(panes: &mut Vec<(usize, Rect)>, v: usize, area: Rect, t: f32) {
    let Some(&(_, w)) = panes.iter().find(|p| p.0 == v) else { return };
    let (right, bottom) = (area.x + area.w - w.x - w.w, area.y + area.h - w.y - w.h);
    let side = |at: f32, size: f32, from: f32, len: f32, before: f32, after: f32| {
        if at >= from + len { (after * t).round() } else if at + size <= from { -(before * t).round() } else { 0.0 }
    };
    for (i, r) in panes.iter_mut() {
        if *i == v {
            let (l, u) = (((w.x - area.x) * t).round(), ((w.y - area.y) * t).round());
            *r = Rect { x: w.x - l, y: w.y - u, w: w.w + l + (right * t).round(), h: w.h + u + (bottom * t).round() };
        } else {
            r.x += side(r.x, r.w, w.x, w.w, w.x - area.x, right);
            r.y += side(r.y, r.h, w.y, w.h, w.y - area.y, bottom);
        }
    }
    panes.retain(|(_, r)| r.x < area.x + area.w && r.x + r.w > area.x && r.y < area.y + area.h && r.y + r.h > area.y);
}

#[derive(Debug, PartialEq)]
pub enum Layout {
    View(usize),
    /// `vertical`: side by side. `ratio`: the share of `a`, which dragging the divider changes;
    /// `shown` glides to it (`step`) when a key resizes.
    Split { vertical: bool, ratio: f32, shown: f32, a: Box<Layout>, b: Box<Layout> },
}

/// The two sides of a split of `r` and the gap between them.
fn halves(vertical: bool, ratio: f32, r: Rect, gap: f32) -> (Rect, Rect, Rect) {
    if vertical {
        let w = ((r.w - gap) * ratio).floor();
        (Rect { w, ..r }, Rect { x: r.x + w, w: gap, ..r }, Rect { x: r.x + w + gap, w: r.w - w - gap, ..r })
    } else {
        let h = ((r.h - gap) * ratio).floor();
        (Rect { h, ..r }, Rect { y: r.y + h, h: gap, ..r }, Rect { y: r.y + h + gap, h: r.h - h - gap, ..r })
    }
}

impl Layout {
    /// Each view's rect inside `r`, with `gap` pixels between siblings.
    pub fn rects(&self, r: Rect, gap: f32, out: &mut Vec<(usize, Rect)>) {
        match self {
            Layout::View(v) => out.push((*v, r)),
            Layout::Split { vertical, shown, a, b, .. } => {
                let (ra, _, rb) = halves(*vertical, *shown, r, gap);
                a.rects(ra, gap, out);
                b.rects(rb, gap, out);
            }
        }
    }

    /// Every split's divider inside `r`: the gap, the split's number (as `set_ratio` takes it),
    /// whether it is side by side, and the rect it divides.
    pub fn dividers(&self, r: Rect, gap: f32, out: &mut Vec<(Rect, usize, bool, Rect)>) {
        fn walk(l: &Layout, r: Rect, gap: f32, n: &mut usize, out: &mut Vec<(Rect, usize, bool, Rect)>) {
            if let Layout::Split { vertical, shown, a, b, .. } = l {
                let (ra, d, rb) = halves(*vertical, *shown, r, gap);
                out.push((d, *n, *vertical, r));
                *n += 1;
                walk(a, ra, gap, n, out);
                walk(b, rb, gap, n, out);
            }
        }
        walk(self, r, gap, &mut 0, out);
    }

    /// Sets the share of the first side of split number `i` (as `dividers` numbers them).
    pub fn set_ratio(&mut self, i: usize, to: f32) {
        fn walk(l: &mut Layout, i: usize, to: f32, n: &mut usize) {
            if let Layout::Split { ratio, shown, a, b, .. } = l {
                if *n == i {
                    *ratio = to.clamp(0.1, 0.9);
                    *shown = *ratio;
                }
                *n += 1;
                walk(a, i, to, n);
                walk(b, i, to, n);
            }
        }
        walk(self, i, to, &mut 0);
    }

    /// Sets the share of the first side of the split that view `v` is directly in.
    pub fn ratio_above(&mut self, v: usize, to: f32) -> bool {
        match self {
            Layout::Split { ratio, shown, a, b, .. } if **a == Layout::View(v) || **b == Layout::View(v) => {
                (*ratio, *shown) = (to, to);
                true
            }
            Layout::Split { a, b, .. } => a.ratio_above(v, to) || b.ratio_above(v, to),
            Layout::View(_) => false,
        }
    }

    /// Moves the divider of the innermost split around view `v` that is side by side (`vertical`)
    /// or stacked by `by` of its share, gliding; false when there is no such split.
    pub fn nudge(&mut self, v: usize, vertical: bool, by: f32) -> bool {
        // Some(done) once `v` is found below.
        fn walk(l: &mut Layout, v: usize, vertical: bool, by: f32) -> Option<bool> {
            match l {
                Layout::View(x) => (*x == v).then_some(false),
                Layout::Split { vertical: sv, ratio, a, b, .. } => {
                    let done = walk(a, v, vertical, by).or_else(|| walk(b, v, vertical, by))?;
                    if !done && *sv == vertical {
                        *ratio = (*ratio + by).clamp(0.1, 0.9);
                        return Some(true);
                    }
                    Some(done)
                }
            }
        }
        walk(self, v, vertical, by) == Some(true)
    }

    /// Every split back to halves, gliding.
    pub fn equalize(&mut self) {
        if let Layout::Split { ratio, a, b, .. } = self {
            *ratio = 0.5;
            a.equalize();
            b.equalize();
        }
    }

    /// Glides each split toward its ratio; true while any moves.
    pub fn step(&mut self, dt: f32, duration_ms: f32) -> bool {
        match self {
            Layout::View(_) => false,
            Layout::Split { ratio, shown, a, b, .. } => {
                let mut s = crate::anim::Smooth { value: *shown, target: *ratio };
                let moving = s.step(dt, duration_ms);
                *shown = s.value;
                moving | a.step(dt, duration_ms) | b.step(dt, duration_ms)
            }
        }
    }

    pub fn split(&mut self, target: usize, new: usize, vertical: bool) -> bool {
        match self {
            Layout::View(v) if *v == target => {
                *self = Layout::Split { vertical, ratio: 0.5, shown: 0.5, a: Box::new(Layout::View(target)), b: Box::new(Layout::View(new)) };
                true
            }
            Layout::View(_) => false,
            Layout::Split { a, b, .. } => a.split(target, new, vertical) || b.split(target, new, vertical),
        }
    }

    /// Removes view `target` (its sibling takes the parent's place) and shifts higher indices down.
    pub fn remove(&mut self, target: usize) -> bool {
        let keep = match self {
            Layout::Split { a, b, .. } if **a == Layout::View(target) => std::mem::replace(&mut **b, Layout::View(0)),
            Layout::Split { a, b, .. } if **b == Layout::View(target) => std::mem::replace(&mut **a, Layout::View(0)),
            Layout::Split { a, b, .. } => {
                let found = a.remove(target) || b.remove(target);
                if found {
                    self.renumber(target);
                }
                return found;
            }
            Layout::View(_) => return false,
        };
        *self = keep;
        self.renumber(target);
        true
    }

    fn renumber(&mut self, removed: usize) {
        match self {
            Layout::View(v) if *v > removed => *v -= 1,
            Layout::View(_) => {}
            Layout::Split { a, b, .. } => {
                a.renumber(removed);
                b.renumber(removed);
            }
        }
    }

    pub fn order(&self, out: &mut Vec<usize>) {
        match self {
            Layout::View(v) => out.push(*v),
            Layout::Split { a, b, .. } => {
                a.order(out);
                b.order(out);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_maximized_pane_pushes_the_others_out_at_their_size() {
        let area = Rect { x: 0.0, y: 0.0, w: 101.0, h: 51.0 };
        let mut l = Layout::View(0);
        l.split(0, 1, true);
        l.split(1, 2, false);
        let at = |v: usize, t: f32| {
            let mut r = Vec::new();
            l.rects(area, 1.0, &mut r);
            maximize(&mut r, v, area, t);
            r
        };
        for v in 0..3 {
            assert_eq!(at(v, 1.0), [(v, area)], "alone, over everything");
        }
        let half = at(2, 0.5);
        assert_eq!(half[0].1, Rect { x: -26.0, y: 0.0, w: 50.0, h: 51.0 });
        assert_eq!(half[1].1, Rect { x: 51.0, y: -13.0, w: 50.0, h: 25.0 });
        assert_eq!(half[2].1, Rect { x: 25.0, y: 13.0, w: 76.0, h: 38.0 });
        assert_eq!(at(2, 0.0).len(), 3);
    }

    #[test]
    fn split_rects_and_remove() {
        let mut l = Layout::View(0);
        assert!(l.split(0, 1, true));
        assert!(l.split(1, 2, false));
        let mut r = Vec::new();
        l.rects(Rect { x: 0.0, y: 0.0, w: 101.0, h: 51.0 }, 1.0, &mut r);
        assert_eq!(r[0], (0, Rect { x: 0.0, y: 0.0, w: 50.0, h: 51.0 }));
        assert_eq!(r[1], (1, Rect { x: 51.0, y: 0.0, w: 50.0, h: 25.0 }));
        assert_eq!(r[2], (2, Rect { x: 51.0, y: 26.0, w: 50.0, h: 25.0 }));
        let mut d = Vec::new();
        l.dividers(Rect { x: 0.0, y: 0.0, w: 101.0, h: 51.0 }, 1.0, &mut d);
        assert_eq!(d[0].0, Rect { x: 50.0, y: 0.0, w: 1.0, h: 51.0 });
        assert_eq!((d[1].1, d[1].2, d[1].0), (1, false, Rect { x: 51.0, y: 25.0, w: 50.0, h: 1.0 }));
        l.set_ratio(0, 0.3);
        r.clear();
        l.rects(Rect { x: 0.0, y: 0.0, w: 101.0, h: 51.0 }, 1.0, &mut r);
        assert_eq!((r[0].1.w, r[1].1.x), (30.0, 31.0));
        l.set_ratio(0, 0.0);
        assert!(matches!(l, Layout::Split { ratio: 0.1, .. }), "a side never vanishes");
        // Keys move the innermost divider of their direction, gliding there.
        assert!(l.nudge(2, false, 0.1) && l.nudge(2, true, 0.2));
        assert!(matches!(&l, Layout::Split { ratio, shown, b, .. } if (*ratio - 0.3).abs() < 1e-6 && *shown == 0.1 && matches!(**b, Layout::Split { ratio: 0.6, .. })));
        while l.step(1.0 / 60.0, 100.0) {}
        assert!(matches!(&l, Layout::Split { shown, .. } if (*shown - 0.3).abs() < 1e-6));
        assert!(!Layout::View(0).nudge(0, true, 0.1), "no split to move");
        assert!(l.remove(1));
        let mut o = Vec::new();
        l.order(&mut o);
        assert_eq!(o, vec![0, 1], "view 2 renumbered to 1");
        assert!(l.remove(0));
        assert_eq!(l, Layout::View(0));
        assert!(!l.remove(0), "last view stays");
    }
}
