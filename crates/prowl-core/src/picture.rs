//! Image buffers (spec 3.2): a picture decoded when the file opens, with its zoom and pan. The
//! renderer uploads the pixels once and draws them; keys are the `image` layer's.

use std::{
    path::Path,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
};

use image::{RgbaImage, imageops::FilterType};

use crate::{anim::Smooth, editor::Editor};

/// Longest side kept: wgpu's default texture limit. Bigger pictures are scaled down to it.
const MAX_SIDE: u32 = 8192;
/// SVGs are drawn at this many times their size, so they stay sharp zoomed in that far.
const SVG_SCALE: f32 = 2.0;
const ZOOM_STEP: f32 = 1.25;

pub fn is_image(path: &Path) -> bool {
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase());
    matches!(ext.as_deref(), Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "svg"))
}

pub struct Picture {
    /// Tells the renderer's uploaded textures apart.
    pub id: u64,
    /// Size of the picture as the file has it (an SVG: its own size), in pixels.
    pub width: u32,
    pub height: u32,
    /// RGBA mip levels, largest first, until the renderer takes them to upload; the largest's
    /// size (an SVG is drawn at 2×, a huge picture shrunk). Zoom and center are in its pixels.
    pub levels: Vec<RgbaImage>,
    pub upload: [u32; 2],
    /// Screen pixels per uploaded pixel, and the uploaded point at the pane's center. With `fit`
    /// the renderer sets the targets each frame to the whole picture in the pane.
    pub zoom: Smooth,
    pub center: [Smooth; 2],
    pub fit: bool,
}

impl Picture {
    pub fn open(path: &Path) -> Result<Self, String> {
        let svg = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("svg"));
        let (img, width, height) = if svg { render_svg(path)? } else { decode(path)? };
        let img = shrink(img, MAX_SIDE);
        let upload = [img.width(), img.height()];
        let mut levels = vec![img];
        while let Some(l) = levels.last().filter(|l| l.width() > 1 || l.height() > 1) {
            let (w, h) = ((l.width() / 2).max(1), (l.height() / 2).max(1));
            let next = image::imageops::resize(l, w, h, FilterType::Triangle);
            levels.push(next);
        }
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        Ok(Self { id, width, height, levels, upload, zoom: Smooth::default(), center: Default::default(), fit: true })
    }

    /// Zooms by `factor` keeping the picture point `d` screen pixels from the pane's center where it is.
    pub fn zoom_at(&mut self, factor: f32, d: [f32; 2]) {
        let s = self.zoom.target.max(f32::EPSILON);
        let s2 = (s * factor).clamp(0.01, 64.0);
        for (c, d) in self.center.iter_mut().zip(d) {
            let p = c.target + d / s;
            c.target = p - d / s2;
        }
        self.zoom.target = s2;
        self.fit = false;
        self.clamp();
    }

    /// Moves the picture by `d` screen pixels (a drag, or a key's step).
    pub fn pan(&mut self, d: [f32; 2]) {
        let s = self.zoom.target.max(f32::EPSILON);
        for (c, d) in self.center.iter_mut().zip(d) {
            c.target -= d / s;
        }
        self.fit = false;
        self.clamp();
    }

    /// The pane's center stays on the picture.
    fn clamp(&mut self) {
        let [x, y] = &mut self.center;
        x.target = x.target.clamp(0.0, self.upload[0] as f32);
        y.target = y.target.clamp(0.0, self.upload[1] as f32);
    }

    /// "1920×1080  67%", for the status line.
    pub fn describe(&self, out: &mut String) {
        use std::fmt::Write;
        let _ = write!(out, "{}×{}   {:.0}%", self.width, self.height, self.zoom.target * self.levels_scale() * 100.0);
    }

    /// `zoom` is screen pixels per uploaded pixel; this is uploaded pixels per file pixel.
    pub fn levels_scale(&self) -> f32 {
        self.upload[0] as f32 / self.width as f32
    }
}

fn decode(path: &Path) -> Result<(RgbaImage, u32, u32), String> {
    let img = image::ImageReader::open(path).map_err(|e| e.to_string())?.with_guessed_format().map_err(|e| e.to_string())?.decode().map_err(|e| e.to_string())?;
    let img = img.to_rgba8();
    let (w, h) = img.dimensions();
    Ok((img, w, h))
}

fn render_svg(path: &Path) -> Result<(RgbaImage, u32, u32), String> {
    use resvg::usvg;
    // Loading the system fonts takes a while: once, for every SVG with text.
    static FONTS: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
    let fontdb = FONTS.get_or_init(|| {
        let mut db = usvg::fontdb::Database::new();
        db.load_system_fonts();
        // fontdb's generic families are Windows fonts (Arial, Times New Roman): use the system's.
        let fc = |generic: &str| {
            let out = std::process::Command::new("fc-match").args(["-f", "%{family[0]}", generic]).output().ok()?;
            String::from_utf8(out.stdout).ok().filter(|f| !f.is_empty())
        };
        if let Some(f) = fc("sans-serif") {
            db.set_sans_serif_family(f);
        }
        if let Some(f) = fc("serif") {
            db.set_serif_family(f);
        }
        if let Some(f) = fc("monospace") {
            db.set_monospace_family(f);
        }
        Arc::new(db)
    });
    let data = std::fs::read(path).map_err(|e| e.to_string())?;
    // A text without a font family gets the system's serif, as in browsers.
    let font_family = fontdb.face(fontdb.query(&usvg::fontdb::Query { families: &[usvg::fontdb::Family::Serif], ..Default::default() }).unwrap_or_default()).map_or("serif".into(), |f| f.families[0].0.clone());
    let opt = usvg::Options { resources_dir: path.parent().map(Path::to_path_buf), fontdb: fontdb.clone(), font_family, ..Default::default() };
    let tree = usvg::Tree::from_data(&data, &opt).map_err(|e| e.to_string())?;
    let size = tree.size();
    let scale = SVG_SCALE.min(MAX_SIDE as f32 / size.width().max(size.height()));
    let (w, h) = (((size.width() * scale).ceil() as u32).max(1), ((size.height() * scale).ceil() as u32).max(1));
    let img = rasterize(&tree, scale, w, h)?;
    Ok((img, size.width().round().max(1.0) as u32, size.height().round().max(1.0) as u32))
}

fn rasterize(tree: &resvg::usvg::Tree, scale: f32, w: u32, h: u32) -> Result<RgbaImage, String> {
    use resvg::tiny_skia;
    let mut pixmap = tiny_skia::Pixmap::new(w, h).ok_or("SVG too large")?;
    resvg::render(tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
    let rgba = pixmap.pixels().iter().flat_map(|p| {
        let c = p.demultiply();
        [c.red(), c.green(), c.blue(), c.alpha()]
    });
    RgbaImage::from_raw(w, h, rgba.collect()).ok_or("SVG: bad size".into())
}

/// Prowl's icon, `side` pixels wide and high.
pub fn app_icon(side: u32) -> Result<RgbaImage, String> {
    let tree = resvg::usvg::Tree::from_data(include_bytes!("../../../packaging/prowl.svg"), &Default::default()).map_err(|e| e.to_string())?;
    rasterize(&tree, side as f32 / tree.size().width(), side, side)
}

/// A picture (any supported format) scaled down to at most `max` on its longest side: the file
/// manager's preview.
pub fn thumbnail(path: &Path, max: u32) -> Result<RgbaImage, String> {
    let svg = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("svg"));
    let (img, ..) = if svg { render_svg(path)? } else { decode(path)? };
    Ok(shrink(img, max))
}

/// Scales a picture down so its longest side is at most `max`.
fn shrink(img: RgbaImage, max: u32) -> RgbaImage {
    let (w, h) = img.dimensions();
    if w.max(h) <= max {
        return img;
    }
    let s = max as f32 / w.max(h) as f32;
    image::imageops::resize(&img, ((w as f32 * s) as u32).max(1), ((h as f32 * s) as u32).max(1), FilterType::Triangle)
}

impl Editor {
    fn picture(&mut self) -> Option<&mut Picture> {
        let bi = self.view().buf;
        self.buffers[bi].picture.as_deref_mut()
    }
}

pub(crate) fn commands(m: &mut std::collections::HashMap<&'static str, crate::editor::Command>) {
    // shortcut: keys pan by a fixed 80 screen pixels; scale it with the pane if that feels slow on big ones.
    const STEP: f32 = 80.0;
    let cmds: &[(&'static str, crate::editor::Command)] = &[
        ("image.zoom_in", |e| e.picture().into_iter().for_each(|p| p.zoom_at(ZOOM_STEP, [0.0; 2]))),
        ("image.zoom_out", |e| e.picture().into_iter().for_each(|p| p.zoom_at(1.0 / ZOOM_STEP, [0.0; 2]))),
        ("image.fit", |e| e.picture().into_iter().for_each(|p| p.fit = true)),
        ("image.actual_size", |e| {
            if let Some(p) = e.picture() {
                let to = 1.0 / p.levels_scale();
                p.zoom_at(to / p.zoom.target.max(f32::EPSILON), [0.0; 2]);
            }
        }),
        ("image.pan_left", |e| e.picture().into_iter().for_each(|p| p.pan([STEP, 0.0]))),
        ("image.pan_right", |e| e.picture().into_iter().for_each(|p| p.pan([-STEP, 0.0]))),
        ("image.pan_up", |e| e.picture().into_iter().for_each(|p| p.pan([0.0, STEP]))),
        ("image.pan_down", |e| e.picture().into_iter().for_each(|p| p.pan([0.0, -STEP]))),
    ];
    m.extend(cmds.iter().copied());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leader_keys_work_on_an_image() {
        let dir = std::env::temp_dir().join(format!("prowl-picture-leader-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let png = dir.join("a.png");
        RgbaImage::from_pixel(4, 4, image::Rgba([0, 0, 0, 255])).save(&png).unwrap();
        struct NoClip;
        impl crate::editor::Clipboard for NoClip {
            fn get(&mut self) -> Option<String> {
                None
            }
            fn set(&mut self, _: String) {}
        }
        let mut e = Editor::new(vec![crate::buffer::Buffer::open(&png).unwrap()], Box::new(NoClip));
        for k in ["space", "."] {
            e.key(k, None);
        }
        assert!(e.files.is_some(), "SPC . opened the file manager");
        e.files = None;
        e.key("1", Some("1"));
        assert!(e.buf().picture.as_ref().is_some_and(|p| !p.fit), "1 is a key here, not a count");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn opens_png_and_svg_zooms_and_is_never_saved() {
        let dir = std::env::temp_dir().join(format!("prowl-picture-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let png = dir.join("a.png");
        RgbaImage::from_pixel(64, 32, image::Rgba([255, 0, 0, 255])).save(&png).unwrap();
        let p = Picture::open(&png).unwrap();
        assert_eq!((p.width, p.height, p.upload), (64, 32, [64, 32]));
        assert_eq!(p.levels.len(), 7, "64×32 down to 1×1");
        assert_eq!(p.levels[6].dimensions(), (1, 1));

        let svg = dir.join("b.svg");
        std::fs::write(&svg, r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="20"><rect width="10" height="20" fill="blue"/></svg>"#).unwrap();
        let mut p = Picture::open(&svg).unwrap();
        assert_eq!((p.width, p.height, p.upload), (10, 20, [20, 40]), "drawn at 2×");
        assert_eq!(p.levels[0].get_pixel(5, 5).0, [0, 0, 255, 255]);
        assert_eq!(p.levels_scale(), 2.0);

        // The point under the pointer stays put: 10 screen px right of center at zoom 1 is x = 20.
        (p.zoom.target, p.center[0].target, p.center[1].target) = (1.0, 10.0, 20.0);
        p.zoom_at(2.0, [10.0, 0.0]);
        assert_eq!((p.zoom.target, p.center[0].target), (2.0, 15.0));
        assert!(!p.fit);
        p.pan([-1000.0, 0.0]);
        assert_eq!(p.center[0].target, 20.0, "the center stays on the picture");

        let mut b = crate::buffer::Buffer::open(&png).unwrap();
        assert!(b.picture.is_some() && b.rope.len_chars() == 0);
        assert!(b.save().is_err(), "saving would write the empty text over the picture");
        assert!(std::fs::metadata(&png).unwrap().len() > 0);
        assert!(crate::buffer::Buffer::open(&dir.join("missing.png")).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
