//! The pill (decision 0025): what `prowl_core::pill` says, on a small sheet that rises from the bottom
//! edge; a key menu grows in its place, and a short handle marks where it is while it hides.

use std::sync::Arc;

use egui::{Align2, Color32, FontId, Galley, Pos2, Rect, Stroke, TextFormat, Vec2};
use prowl_core::{
    anim::Smooth,
    keymap::KeyMenu,
    pill::{Pill, Tone},
    theme::{Rgb, Theme},
};

use crate::{Hits, Status, clipped, color, cut_at, sheet};

/// The debugger's buttons: a command and its icon, lines on a 24 by 24 grid.
type Icon = &'static [&'static [(f32, f32)]];
const CONTINUE: Icon = &[&[(8.0, 5.0), (19.0, 12.0), (8.0, 19.0), (8.0, 5.0)]];
const PAUSE: Icon = &[&[(8.5, 6.0), (8.5, 18.0)], &[(15.5, 6.0), (15.5, 18.0)]];
const OVER: Icon = &[&[(4.0, 14.0), (4.6, 10.9), (6.5, 8.2), (9.3, 6.5), (12.5, 6.0), (15.6, 7.0), (18.0, 9.0), (19.5, 11.0)], &[(20.0, 5.0), (20.0, 11.0), (14.0, 11.0)], DOWN_DOT];
const INTO: Icon = &[&[(12.0, 3.0), (12.0, 14.5)], &[(7.0, 10.0), (12.0, 15.0), (17.0, 10.0)], DOWN_DOT];
const OUT: Icon = &[&[(12.0, 15.0), (12.0, 3.5)], &[(7.0, 8.0), (12.0, 3.0), (17.0, 8.0)], DOWN_DOT];
const DOWN_DOT: &[(f32, f32)] = &[(11.0, 19.5), (12.0, 18.5), (13.0, 19.5), (12.0, 20.5), (11.0, 19.5)];
const RESTART: Icon = &[&[(19.0, 12.0), (18.1, 15.5), (15.5, 18.1), (12.0, 19.0), (8.5, 18.1), (5.9, 15.5), (5.0, 12.0), (5.9, 8.5), (8.5, 5.9), (12.0, 5.0), (15.0, 5.7), (18.5, 8.0)], &[(19.0, 3.0), (19.0, 8.0), (14.0, 8.0)]];
const STOP: Icon = &[&[(6.5, 6.5), (17.5, 6.5), (17.5, 17.5), (6.5, 17.5), (6.5, 6.5)]];

#[derive(Default)]
pub(crate) struct Shown {
    fade: Smooth,
    /// Its width, how far it moved up off the text cursor, and a build's progress.
    width: Smooth,
    lift: Smooth,
    progress: Smooth,
    handle: Smooth,
    /// What it shows, kept to fade it out; the key menu likewise.
    last: Pill,
    menu: (KeyMenu, Smooth),
    pub(crate) hits: Hits,
}

fn tone(t: Tone, theme: &Theme) -> Rgb {
    match t {
        Tone::Text => theme.popup_text,
        Tone::Muted => theme.popup_muted,
        Tone::Accent => theme.popup_accent,
        Tone::Ok => theme.mode_insert,
        Tone::Warn => theme.diagnostic[1],
        Tone::Error => theme.diagnostic[0],
        Tone::Normal => theme.mode_normal,
        Tone::Insert => theme.mode_insert,
        Tone::Visual => theme.mode_visual,
        Tone::Command => theme.mode_command,
        Tone::Replace => theme.mode_replace,
        Tone::Tick => theme.popup_border,
    }
}

/// How far a sheet at the bottom is from the window's edge.
pub(crate) fn margin(theme: &Theme) -> f32 {
    2.0 * theme.padding
}

impl Shown {
    /// `cursor`: the text cursor's cell, which the pill moves up from; `covered`: a prompt or the file
    /// manager is where the handle would be. True while anything moves.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draw(&mut self, p: &egui::Painter, screen: Rect, theme: &Theme, font: &FontId, s: &Status, cursor: Option<Rect>, covered: bool, dt: f32) -> bool {
        let pad = theme.padding;
        let mut moving = self.draw_keys(p, screen, theme, font, s.keys, dt);
        self.handle.target = (s.pill.is_none() && s.keys.is_none() && !covered) as u8 as f32;
        moving |= self.handle.step(dt, theme.popup_anim_ms);
        if self.handle.value > 0.0 {
            let r = Rect::from_center_size(Pos2::new(screen.center().x, screen.bottom() - pad), Vec2::new(3.5 * pad, pad / 3.0));
            let c = if s.errors { theme.diagnostic[0] } else { theme.statusline_handle };
            p.rect_filled(r, if theme.rounded { r.height() / 2.0 } else { 0.0 }, color(c).gamma_multiply(self.handle.value));
        }

        if let Some(new) = s.pill.filter(|n| **n != self.last) {
            self.last.clone_from(new);
        }
        self.hits = Hits::default();
        let fresh = self.fade.value == 0.0;
        self.fade.target = s.pill.is_some() as u8 as f32;
        moving |= self.fade.step(dt, theme.fade_ms(&self.fade));
        if self.fade.value == 0.0 {
            return moving;
        }

        // What is in it, from left to right: x from its left edge.
        let (h, side, gap, dot) = (theme.pill_height, 1.5 * pad, 1.4 * pad, theme.ui_font_size * 0.25);
        let most = screen.width() - 2.0 * margin(theme);
        let mut x = side + if self.last.dot.is_some() { 2.0 * dot + 0.7 * pad } else { 0.0 };
        let mut texts: Vec<(f32, Option<Arc<Galley>>)> = Vec::with_capacity(self.last.parts.len());
        for (t, text) in &self.last.parts {
            // One that is too long ends in "…"; what no longer fits is left out.
            let room = most - side - x;
            if room < font.size {
                break;
            }
            let g = (*t != Tone::Tick).then(|| p.layout_job(clipped(text, font, tone(*t, theme), room)));
            let w = g.as_ref().map_or(theme.border_width, |g| g.size().x);
            texts.push((x, g));
            x += w + gap;
        }
        // The keys: each a button for what it runs.
        let mut keys = Vec::with_capacity(self.last.keys.len());
        for (i, (key, what, cmd)) in self.last.keys.iter().enumerate() {
            let mut job = clipped(key, font, theme.popup_text, most);
            job.append(what, pad / 2.0, TextFormat::simple(font.clone(), color(theme.popup_muted)));
            let g = p.layout_job(job);
            if x + g.size().x > most - side {
                break;
            }
            if i == 0 {
                texts.push((x, None));
                x += theme.border_width + gap;
            }
            let w = g.size().x;
            keys.push((x, w, *cmd));
            texts.push((x, Some(g)));
            x += w + gap;
        }
        let icon = h * 0.8;
        let buttons_x = x;
        let w = match self.last.debugger {
            Some(_) => x + gap * 0.6 + 6.0 * icon + pad / 2.0,
            None => x - gap + side,
        };

        let rest = Rect::from_min_size(Pos2::new(screen.center().x - w / 2.0, screen.bottom() - margin(theme) - h), Vec2::new(w, h));
        self.lift.target = cursor.filter(|c| c.intersects(rest.expand(pad / 2.0))).map_or(0.0, |c| rest.bottom() - c.top() + pad / 2.0);
        self.width.target = w;
        self.progress.target = self.last.progress.unwrap_or(0.0);
        for s in [&mut self.lift, &mut self.width, &mut self.progress] {
            if fresh {
                s.value = s.target;
            }
            moving |= s.step(dt, theme.popup_anim_ms);
        }
        let size = Vec2::new(self.width.value, h);
        let y = rest.top() - self.lift.value + (1.0 - self.fade.value) * 1.5 * pad;
        let r = Rect::from_min_size(Pos2::new(screen.center().x - size.x / 2.0, y), size);
        let mut p = p.clone();
        p.multiply_opacity(self.fade.value);
        sheet(&p, r, theme);
        if self.last.progress.is_some() {
            // The pill's own shape in the accent color, all but its lower edge cut away.
            let line = Rect::from_min_max(Pos2::new(r.left(), r.bottom() - theme.cursor_width), Pos2::new(r.left() + r.width() * self.progress.value, r.bottom()));
            p.with_clip_rect(line.intersect(p.clip_rect())).rect_filled(r, theme.sheet_radius.min(h / 2.0), color(theme.popup_accent));
        }
        let p = p.with_clip_rect(r.intersect(p.clip_rect()));
        let cy = r.center().y;
        if let Some(t) = self.last.dot {
            p.circle_filled(Pos2::new(r.left() + side + dot, cy), dot, color(tone(t, theme)));
        }
        let tick = |x: f32| p.rect_filled(Rect::from_center_size(Pos2::new(r.left() + x, cy), Vec2::new(theme.border_width, h * 0.35)), 0.0, color(theme.popup_border));
        for (x, g) in texts {
            match g {
                Some(g) => {
                    p.galley(Pos2::new(r.left() + x, cy - g.size().y / 2.0), g, Color32::PLACEHOLDER);
                }
                None => {
                    tick(x);
                }
            }
        }
        if let Some(runs) = self.last.debugger {
            tick(buttons_x);
            let (go, stop) = (theme.debug_go, theme.debug_error);
            let first = if runs { ("debug.pause", PAUSE, theme.popup_text) } else { ("debug.continue", CONTINUE, go) };
            let c = theme.popup_text;
            for (i, (cmd, lines, c)) in [first, ("debug.next", OVER, c), ("debug.step_in", INTO, c), ("debug.step_out", OUT, c), ("debug.restart", RESTART, c), ("debug.stop", STOP, stop)].into_iter().enumerate() {
                let cell = Rect::from_center_size(Pos2::new(r.left() + buttons_x + gap * 0.6 + icon * (i as f32 + 0.5), cy), Vec2::splat(icon));
                let scale = theme.ui_font_size * 1.15 / 24.0;
                for line in lines {
                    let points = line.iter().map(|(x, y)| cell.center() + Vec2::new(x - 12.0, y - 12.0) * scale).collect();
                    p.add(egui::Shape::line(points, Stroke::new(1.5 * theme.border_width, color(c))));
                }
                self.hits.buttons.push((cell, cmd));
            }
        }
        for (x, w, cmd) in keys.into_iter().filter(|k| !k.2.is_empty()) {
            self.hits.buttons.push((Rect::from_x_y_ranges(r.left() + x - gap / 2.0..=r.left() + x + w + gap / 2.0, r.y_range()), cmd));
        }
        if s.pill.is_some() {
            self.hits.card = Some(r);
        } else {
            self.hits.buttons.clear();
        }
        moving
    }

    /// A key menu: a row per key over its title, two columns when there are many.
    fn draw_keys(&mut self, p: &egui::Painter, screen: Rect, theme: &Theme, font: &FontId, menu: Option<&KeyMenu>, dt: f32) -> bool {
        let (last, fade) = &mut self.menu;
        if let Some(m) = menu.filter(|m| *m != last) {
            last.clone_from(m);
        }
        fade.target = menu.is_some() as u8 as f32;
        let moving = fade.step(dt, theme.fade_ms(fade));
        if fade.value == 0.0 {
            return moving;
        }
        let (title, items) = &*last;
        let (pad, rh, h) = (theme.padding, theme.row_height, theme.pill_height);
        let mono = FontId::monospace(theme.ui_font_size);
        let width = |t: &String, f: &FontId| p.layout_no_wrap(t.clone(), f.clone(), Color32::PLACEHOLDER).size().x;
        let key_w = items.iter().map(|i| width(&i.0, &mono)).fold(0.0, f32::max) + 1.2 * pad;
        let columns = if items.len() > 10 { 2 } else { 1 };
        let rows = items.len().div_ceil(columns);
        let most = (screen.width() - 2.0 * margin(theme)) / columns as f32;
        let col = (items.iter().map(|i| width(&i.1, font)).fold(0.0, f32::max) + key_w + 3.0 * pad).clamp((theme.popup_width / 2.0).min(most), most);
        let size = Vec2::new(col * columns as f32, pad + rh * rows as f32 + h);
        let bottom = screen.bottom() - margin(theme) + (1.0 - fade.value) * 1.5 * pad;
        let r = Rect::from_min_size(Pos2::new(screen.center().x - size.x / 2.0, bottom - size.y), size);
        let mut p = p.clone();
        p.multiply_opacity(fade.value);
        sheet(&p, r, theme);
        for (i, (key, what)) in items.iter().enumerate() {
            let x = r.left() + 1.5 * pad + (i / rows) as f32 * col;
            let cy = r.top() + pad / 2.0 + rh * ((i % rows) as f32 + 0.5);
            p.text(Pos2::new(x, cy), Align2::LEFT_CENTER, key, mono.clone(), color(theme.popup_match));
            cut_at(&p, x + key_w, x + col - 1.5 * pad, cy, what, font, theme.popup_text);
        }
        p.rect_filled(Rect::from_min_size(Pos2::new(r.left() + 1.5 * pad, r.bottom() - h), Vec2::new(r.width() - 3.0 * pad, theme.border_width)), 0.0, color(theme.popup_border));
        let y = r.bottom() - h / 2.0;
        p.text(Pos2::new(r.left() + 1.5 * pad, y), Align2::LEFT_CENTER, title, font.clone(), color(theme.popup_text));
        p.text(Pos2::new(r.right() - 1.5 * pad, y), Align2::RIGHT_CENTER, "Esc", font.clone(), color(theme.popup_muted));
        moving
    }
}
