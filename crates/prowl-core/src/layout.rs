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
    /// `vertical`: side by side.
    Split { vertical: bool, a: Box<Layout>, b: Box<Layout> },
}

impl Layout {
    /// Each view's rect inside `r`, with `gap` pixels between siblings.
    pub fn rects(&self, r: Rect, gap: f32, out: &mut Vec<(usize, Rect)>) {
        match self {
            Layout::View(v) => out.push((*v, r)),
            Layout::Split { vertical: true, a, b } => {
                let w = ((r.w - gap) / 2.0).floor();
                a.rects(Rect { w, ..r }, gap, out);
                b.rects(Rect { x: r.x + w + gap, w: r.w - w - gap, ..r }, gap, out);
            }
            Layout::Split { vertical: false, a, b } => {
                let h = ((r.h - gap) / 2.0).floor();
                a.rects(Rect { h, ..r }, gap, out);
                b.rects(Rect { y: r.y + h + gap, h: r.h - h - gap, ..r }, gap, out);
            }
        }
    }

    pub fn split(&mut self, target: usize, new: usize, vertical: bool) -> bool {
        match self {
            Layout::View(v) if *v == target => {
                *self = Layout::Split { vertical, a: Box::new(Layout::View(target)), b: Box::new(Layout::View(new)) };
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
        assert!(l.remove(1));
        let mut o = Vec::new();
        l.order(&mut o);
        assert_eq!(o, vec![0, 1], "view 2 renumbered to 1");
        assert!(l.remove(0));
        assert_eq!(l, Layout::View(0));
        assert!(!l.remove(0), "last view stays");
    }
}
