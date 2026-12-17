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

#[derive(Debug, PartialEq)]
pub enum Layout {
    View(usize),
    /// `vertical`: side by side. `ratio`: the share of `a`, which dragging the divider changes.
    Split { vertical: bool, ratio: f32, a: Box<Layout>, b: Box<Layout> },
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
            Layout::Split { vertical, ratio, a, b } => {
                let (ra, _, rb) = halves(*vertical, *ratio, r, gap);
                a.rects(ra, gap, out);
                b.rects(rb, gap, out);
            }
        }
    }

    /// Every split's divider inside `r`: the gap, the split's number (as `set_ratio` takes it),
    /// whether it is side by side, and the rect it divides.
    pub fn dividers(&self, r: Rect, gap: f32, out: &mut Vec<(Rect, usize, bool, Rect)>) {
        fn walk(l: &Layout, r: Rect, gap: f32, n: &mut usize, out: &mut Vec<(Rect, usize, bool, Rect)>) {
            if let Layout::Split { vertical, ratio, a, b } = l {
                let (ra, d, rb) = halves(*vertical, *ratio, r, gap);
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
            if let Layout::Split { ratio, a, b, .. } = l {
                if *n == i {
                    *ratio = to.clamp(0.1, 0.9);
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
            Layout::Split { ratio, a, b, .. } if **a == Layout::View(v) || **b == Layout::View(v) => {
                *ratio = to;
                true
            }
            Layout::Split { a, b, .. } => a.ratio_above(v, to) || b.ratio_above(v, to),
            Layout::View(_) => false,
        }
    }

    pub fn split(&mut self, target: usize, new: usize, vertical: bool) -> bool {
        match self {
            Layout::View(v) if *v == target => {
                *self = Layout::Split { vertical, ratio: 0.5, a: Box::new(Layout::View(target)), b: Box::new(Layout::View(new)) };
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
        assert!(l.remove(1));
        let mut o = Vec::new();
        l.order(&mut o);
        assert_eq!(o, vec![0, 1], "view 2 renumbered to 1");
        assert!(l.remove(0));
        assert_eq!(l, Layout::View(0));
        assert!(!l.remove(0), "last view stays");
    }
}
