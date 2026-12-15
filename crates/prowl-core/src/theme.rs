//! The single `Theme` struct for M0, and the only file with color literals (spec 3.5).
//! shortcut: values are compiled in; M1 replaces this with theme files, tokens and live reload.

/// sRGB color as 0xRRGGBB.
pub type Rgb = u32;

pub struct Theme {
    pub bg: Rgb,
    pub cursorline: Rgb,
    pub text: Rgb,
    pub cursor: Rgb,
    /// Code font size and line height, in logical pixels.
    pub font_size: f32,
    pub line_height: f32,
    pub padding: f32,
    /// Corner radius of cursor and cursorline. shortcut: only the egui spike view rounds; the wgpu renderer draws square quads.
    pub radius: f32,
    pub cursor_anim_ms: f32,
    pub scroll_anim_ms: f32,
}

impl Theme {
    /// Dark default, colors taken from the design mockup.
    pub fn dark() -> Self {
        Self {
            bg: 0x15141A,
            cursorline: 0x1E1D26,
            text: 0xD8D5E2,
            cursor: 0xF0A45D,
            font_size: 15.0,
            line_height: 24.0,
            padding: 16.0,
            radius: 0.0,
            cursor_anim_ms: 80.0,
            scroll_anim_ms: 120.0,
        }
    }
}

pub fn rgb_bytes(c: Rgb) -> [u8; 3] {
    [(c >> 16) as u8, (c >> 8) as u8, c as u8]
}

/// Linear RGBA for a shader writing to an sRGB surface.
pub fn linear(c: Rgb) -> [f32; 4] {
    let f = |b: u8| {
        let s = b as f32 / 255.0;
        if s <= 0.04045 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
    };
    let [r, g, b] = rgb_bytes(c);
    [f(r), f(g), f(b), 1.0]
}
