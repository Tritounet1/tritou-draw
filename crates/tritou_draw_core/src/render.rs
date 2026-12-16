//! Raster rendering (resvg / tiny-skia), contact sheets and PNG encoding.

use resvg::{tiny_skia, usvg};

use crate::error::{Error, Result};
use crate::eval;
use crate::scene::Scene;
use crate::svg::{self, Overlay, SvgOptions};

/// 8-bit RGBA image with **non-premultiplied** alpha (ready for PNG, GIF, APNG).
#[derive(Clone, Debug, PartialEq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

impl Image {
    pub fn new(width: u32, height: u32) -> Image {
        Image {
            width,
            height,
            data: vec![0; (width * height * 4) as usize],
        }
    }

    pub fn filled(width: u32, height: u32, rgba: [u8; 4]) -> Image {
        let mut img = Image::new(width, height);
        for px in img.data.as_chunks_mut::<4>().0 {
            px.copy_from_slice(&rgba);
        }
        img
    }

    pub fn get(&self, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * self.width + x) * 4) as usize;
        [
            self.data[i],
            self.data[i + 1],
            self.data[i + 2],
            self.data[i + 3],
        ]
    }

    pub fn put(&mut self, x: u32, y: u32, c: [u8; 4]) {
        if x < self.width && y < self.height {
            let i = ((y * self.width + x) * 4) as usize;
            self.data[i..i + 4].copy_from_slice(&c);
        }
    }

    /// Composites `src` (non-premultiplied alpha) over this image, at point (x, y).
    pub fn blit_over(&mut self, src: &Image, x: u32, y: u32) {
        for sy in 0..src.height {
            for sx in 0..src.width {
                let (dx, dy) = (x + sx, y + sy);
                if dx >= self.width || dy >= self.height {
                    continue;
                }
                let s = src.get(sx, sy);
                let d = self.get(dx, dy);
                self.put(dx, dy, over(s, d));
            }
        }
    }

    /// Raw copy (replaces the pixels).
    pub fn blit(&mut self, src: &Image, x: u32, y: u32) {
        for sy in 0..src.height {
            let dy = y + sy;
            if dy >= self.height {
                break;
            }
            for sx in 0..src.width {
                let dx = x + sx;
                if dx < self.width {
                    self.put(dx, dy, src.get(sx, sy));
                }
            }
        }
    }

    /// Image composited over an opaque background.
    pub fn flatten(&self, bg: [u8; 4]) -> Image {
        let mut out = Image::filled(self.width, self.height, bg);
        out.blit_over(self, 0, 0);
        out
    }

    pub fn to_png(&self) -> Vec<u8> {
        encode_png(self, &[])
    }
}

fn over(s: [u8; 4], d: [u8; 4]) -> [u8; 4] {
    let sa = s[3] as f64 / 255.0;
    let da = d[3] as f64 / 255.0;
    let oa = sa + da * (1.0 - sa);
    if oa <= 0.0 {
        return [0, 0, 0, 0];
    }
    let ch = |i: usize| -> u8 {
        let v = (s[i] as f64 * sa + d[i] as f64 * da * (1.0 - sa)) / oa;
        v.round().clamp(0.0, 255.0) as u8
    };
    [ch(0), ch(1), ch(2), (oa * 255.0).round() as u8]
}

/// Encodes as PNG, with optional text chunks (`tEXt`/`iTXt`).
pub fn encode_png(img: &Image, texts: &[(&str, &str)]) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, img.width, img.height);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        for (k, v) in texts {
            let _ = enc.add_itxt_chunk((*k).to_string(), (*v).to_string());
        }
        let mut w = enc.write_header().expect("PNG header");
        w.write_image_data(&img.data).expect("PNG data");
    }
    out
}

/// Decodes a PNG and returns its text chunks (to recover an embedded scene).
pub fn png_texts(bytes: &[u8]) -> Vec<(String, String)> {
    let decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    let Ok(reader) = decoder.read_info() else {
        return vec![];
    };
    let info = reader.info();
    let mut out: Vec<(String, String)> = info
        .uncompressed_latin1_text
        .iter()
        .map(|t| (t.keyword.clone(), t.text.clone()))
        .collect();
    for t in &info.utf8_text {
        if let Ok(s) = t.get_text() {
            out.push((t.keyword.clone(), s));
        }
    }
    out
}

/// Rasterizes an SVG at the given scale.
pub fn rasterize(svg_text: &str, scale: f64) -> Result<Image> {
    let opt = usvg::Options::default();
    let tree = usvg::Tree::from_str(svg_text, &opt, &usvg::Resolvers::default())
        .map_err(|e| Error::Render(format!("unreadable internal SVG: {e}")))?;
    let size = tree.size();
    let w = ((size.width() as f64 * scale).round() as u32).max(1);
    let h = ((size.height() as f64 * scale).round() as u32).max(1);
    if (w as u64) * (h as u64) > 64_000_000 {
        return Err(Error::Render(format!(
            "image too large ({w}×{h}): reduce the scale"
        )));
    }
    let mut pixmap =
        tiny_skia::Pixmap::new(w, h).ok_or_else(|| Error::Render("invalid image size".into()))?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale as f32, scale as f32),
        &mut pixmap.as_mut(),
    );
    // tiny-skia works with premultiplied alpha: un-premultiply it for encoding.
    Ok(Image {
        width: w,
        height: h,
        data: pixmap.take_demultiplied(),
    })
}

/// Rendering options of a frame.
#[derive(Clone, Debug)]
pub struct FrameOptions {
    pub scale: f64,
    pub overlay: Overlay,
}

impl Default for FrameOptions {
    fn default() -> Self {
        FrameOptions {
            scale: 1.0,
            overlay: Overlay::default(),
        }
    }
}

/// Renders the scene at rest or at instant `t` of a clip.
pub fn render_frame(
    scene: &Scene,
    clip: Option<&str>,
    t: f64,
    opts: &FrameOptions,
) -> Result<Image> {
    let frame = eval::evaluate(scene, clip, t)?;
    let svg_text = svg::to_svg(
        &frame,
        &SvgOptions {
            embed_scene: None,
            overlay: opts.overlay.clone(),
        },
    );
    rasterize(&svg_text, opts.scale)
}

// ---------------------------------------------------------------------------------------
// Contact sheet
// ---------------------------------------------------------------------------------------

/// Light grey / grey checkerboard that shows transparency.
pub fn checker(width: u32, height: u32, cell: u32) -> Image {
    let mut img = Image::new(width, height);
    for y in 0..height {
        for x in 0..width {
            let dark = ((x / cell) + (y / cell)).is_multiple_of(2);
            let v = if dark { 0xc8 } else { 0xe8 };
            img.put(x, y, [v, v, v, 255]);
        }
    }
    img
}

/// Assembles images of the same size into a labelled grid (checkerboard under each cell).
pub fn contact_sheet(frames: &[(Image, String)], columns: u32) -> Image {
    let Some((first, _)) = frames.first() else {
        return Image::new(1, 1);
    };
    let (fw, fh) = (first.width, first.height);
    let columns = columns.clamp(1, frames.len() as u32);
    let rows = (frames.len() as u32).div_ceil(columns);
    let gap = 6;
    let label_h = crate::font::GLYPH_H * 2 + 6;
    let cell_w = fw + gap;
    let cell_h = fh + label_h + gap;
    let mut sheet = Image::filled(
        columns * cell_w + gap,
        rows * cell_h + gap,
        [0x30, 0x33, 0x3a, 255],
    );
    for (i, (img, label)) in frames.iter().enumerate() {
        let (cx, cy) = (i as u32 % columns, i as u32 / columns);
        let x = gap + cx * cell_w;
        let y = gap + cy * cell_h;
        let mut cell = checker(fw, fh, 8);
        cell.blit_over(img, 0, 0);
        sheet.blit(&cell, x, y + label_h);
        crate::font::draw_text(&mut sheet, label, x + 2, y + 3, 2, [0xf0, 0xf0, 0xf0, 255]);
    }
    sheet
}

/// Scale at which the largest canvas dimension fits in `target` pixels.
pub fn fit_scale(scene: &Scene, target: f64) -> f64 {
    let m = scene.canvas.width.max(scene.canvas.height).max(1) as f64;
    target / m
}

/// Preview options (single image or contact sheet of a clip).
#[derive(Clone, Debug, Default)]
pub struct PreviewOptions {
    pub clip: Option<String>,
    /// Explicit instants (seconds); otherwise `frames` images spread over the clip.
    pub times: Vec<f64>,
    pub frames: Option<usize>,
    /// Target size (longest side) of each image, in pixels. Default 256.
    pub size: Option<f64>,
    pub overlay: Overlay,
    pub columns: Option<u32>,
}

/// Preview instants spread over a clip: [0, duration) for a loop, [0, duration] otherwise.
pub fn preview_times(clip: &crate::scene::Clip, frames: usize) -> Vec<f64> {
    let n = frames.clamp(1, 48);
    if n == 1 {
        return vec![0.0];
    }
    let div = if clip.looping { n } else { n - 1 } as f64;
    (0..n)
        .map(|i| ((clip.duration * i as f64 / div) * 1000.0).round() / 1000.0)
        .collect()
}

/// Renders a preview: one image (rest or one instant) or a labelled contact sheet.
pub fn preview(scene: &Scene, opts: &PreviewOptions) -> Result<(Image, Vec<f64>)> {
    let size = opts.size.unwrap_or(256.0).clamp(16.0, 2048.0);
    let scale = fit_scale(scene, size);
    let fo = FrameOptions {
        scale,
        overlay: opts.overlay.clone(),
    };
    let clip = opts.clip.as_deref();
    let times: Vec<f64> = match (clip, opts.times.is_empty()) {
        (_, false) => opts.times.iter().copied().take(48).collect(),
        (Some(c), true) => preview_times(scene.clip(c)?, opts.frames.unwrap_or(8)),
        (None, true) => vec![0.0],
    };
    if times.len() == 1 {
        let img = render_frame(scene, clip, times[0], &fo)?;
        let mut bg = checker(img.width, img.height, 8);
        bg.blit_over(&img, 0, 0);
        return Ok((bg, times));
    }
    let mut frames = Vec::new();
    for t in &times {
        let img = render_frame(scene, clip, *t, &fo)?;
        frames.push((img, format!("t={}", crate::geom::fmt_num(*t))));
    }
    let cols = opts.columns.unwrap_or_else(|| {
        (times.len() as f64).sqrt().ceil().max(1.0) as u32 + u32::from(times.len() > 4)
    });
    Ok((contact_sheet(&frames, cols), times))
}

/// Pieces whose pivot matters: explicit pivot, or animated by a clip.
pub fn pivot_pieces(scene: &Scene) -> Vec<String> {
    let mut v: Vec<String> = scene
        .clips
        .iter()
        .flat_map(|c| c.tracks.iter().map(|t| t.piece.clone()))
        .collect();
    scene.walk(&mut |p, _, _| {
        if p.pivot.is_some() {
            v.push(p.name.clone());
        }
    });
    v.sort();
    v.dedup();
    v
}
