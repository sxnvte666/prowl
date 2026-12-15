//! Throwaway state for the M0 toolkit spike (spec 2.1): a read-only text view with an
//! animated cursor and smooth scrolling. Positions are in cells; renderers scale them.

use crate::{anim::Smooth, theme::Theme};

/// Throwaway spike input. Not commands: the command registry arrives in M2.
#[derive(Clone, Copy)]
pub enum Move {
    Up,
    Down,
    Left,
    Right,
    PageUp,
    PageDown,
}

pub struct SpikeView {
    line_lens: Vec<usize>,
    pub row: usize,
    pub col: usize,
    pub cursor_x: Smooth,
    pub cursor_y: Smooth,
    /// First visible row, fractional while animating.
    pub scroll: Smooth,
    pub visible_rows: usize,
}

impl SpikeView {
    pub fn new(text: &str) -> Self {
        Self {
            line_lens: text.lines().map(|l| l.chars().count()).collect(),
            row: 0,
            col: 0,
            cursor_x: Smooth::default(),
            cursor_y: Smooth::default(),
            scroll: Smooth::default(),
            visible_rows: 1,
        }
    }

    pub fn apply(&mut self, m: Move) {
        let last = self.line_lens.len().saturating_sub(1);
        let page = self.visible_rows.max(1);
        match m {
            Move::Up => self.row = self.row.saturating_sub(1),
            Move::Down => self.row = (self.row + 1).min(last),
            Move::Left => self.col = self.col.saturating_sub(1),
            Move::Right => self.col += 1,
            Move::PageUp => self.row = self.row.saturating_sub(page),
            Move::PageDown => self.row = (self.row + page).min(last),
        }
        self.col = self.col.min(self.line_lens.get(self.row).copied().unwrap_or(0));
        let top = self.scroll.target as usize;
        if self.row < top {
            self.scroll.target = self.row as f32;
        } else if self.row >= top + page {
            self.scroll.target = (self.row + 1 - page) as f32;
        }
        self.cursor_x.target = self.col as f32;
        self.cursor_y.target = self.row as f32;
    }

    /// Advances animations by `dt` seconds. Returns true while anything still moves.
    pub fn tick(&mut self, dt: f32, theme: &Theme) -> bool {
        let x = self.cursor_x.step(dt, theme.cursor_anim_ms);
        let y = self.cursor_y.step(dt, theme.cursor_anim_ms);
        let s = self.scroll.step(dt, theme.scroll_anim_ms);
        x | y | s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_clamps_and_scroll_follows() {
        let mut v = SpikeView::new("abc\na\n\nabcdef\nx\ny");
        v.visible_rows = 2;
        for _ in 0..3 {
            v.apply(Move::Right);
        }
        assert_eq!((v.row, v.col), (0, 3));
        v.apply(Move::Down);
        assert_eq!((v.row, v.col), (1, 1));
        v.apply(Move::Down);
        assert_eq!(v.scroll.target, 1.0);
        v.apply(Move::PageDown);
        assert_eq!((v.row, v.scroll.target), (4, 3.0));
        v.apply(Move::PageDown);
        assert_eq!(v.row, 5);
        v.apply(Move::PageUp);
        v.apply(Move::PageUp);
        assert_eq!((v.row, v.scroll.target), (1, 1.0));
        while v.tick(1.0 / 60.0, &Theme::dark()) {}
        assert_eq!(v.cursor_y.value, 1.0);
    }
}
