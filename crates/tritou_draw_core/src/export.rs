//! Exports: PNG, static SVG, sprite sheet + JSON (Godot), PNG sequence, GIF, APNG.
//! PNG and SVG files embed the scene JSON so that they can be reopened.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::error::{Error, Result};
use crate::eval;
use crate::render::{self, FrameOptions, Image};
use crate::scene::{Clip, Scene};
use crate::svg::{self, SvgOptions};

/// Keyword of the iTXt chunk that carries the scene in exported PNGs.
pub const PNG_SCENE_KEY: &str = "tritou-draw-scene";

fn frame_opts(scale: f64) -> FrameOptions {
    FrameOptions {
        scale,
        ..Default::default()
    }
}

fn check_scale(scale: f64) -> Result<()> {
    if scale > 0.0 && scale <= 16.0 {
        Ok(())
    } else {
        Err(Error::Export(format!(
            "invalid scale {scale} (must be above 0 and at most 16)"
        )))
    }
}

/// A PNG image (scene embedded).
pub fn png(scene: &Scene, clip: Option<&str>, t: f64, scale: f64) -> Result<Vec<u8>> {
    check_scale(scale)?;
    let img = render::render_frame(scene, clip, t, &frame_opts(scale))?;
    Ok(render::encode_png(
        &img,
        &[(PNG_SCENE_KEY, &scene.to_json())],
    ))
}

/// Static SVG (scene embedded in `<metadata>`).
pub fn svg(scene: &Scene, clip: Option<&str>, t: f64) -> Result<String> {
    let frame = eval::evaluate(scene, clip, t)?;
    Ok(svg::to_svg(
        &frame,
        &SvgOptions {
            embed_scene: Some(scene.to_json()),
            ..Default::default()
        },
    ))
}

/// Recovers the scene embedded in an exported PNG or SVG.
pub fn embedded_scene(bytes: &[u8]) -> Option<String> {
    if bytes.starts_with(b"\x89PNG") {
        return render::png_texts(bytes)
            .into_iter()
            .find(|(k, _)| k == PNG_SCENE_KEY)
            .map(|(_, v)| v);
    }
    std::str::from_utf8(bytes).ok().and_then(svg::extract_scene)
}

fn clips_for<'a>(scene: &'a Scene, names: &[String]) -> Result<Vec<&'a Clip>> {
    if names.is_empty() {
        if scene.clips.is_empty() {
            return Err(Error::Export(
                "the scene has no clip: create one or export a still image".into(),
            ));
        }
        return Ok(scene.clips.iter().collect());
    }
    names.iter().map(|n| scene.clip(n)).collect()
}

/// Renders every frame of a clip.
pub fn clip_frames(scene: &Scene, clip: &Clip, scale: f64) -> Result<Vec<Image>> {
    check_scale(scale)?;
    clip.frame_times()
        .iter()
        .map(|t| render::render_frame(scene, Some(&clip.name), *t, &frame_opts(scale)))
        .collect()
}

/// Sprite sheet: one row per clip (or more, if `columns` wraps it). Returns the PNG and the
/// JSON metadata (frame positions, durations, looping).
pub fn spritesheet(
    scene: &Scene,
    clip_names: &[String],
    scale: f64,
    columns: Option<u32>,
    image_name: &str,
) -> Result<(Vec<u8>, Value)> {
    let clips = clips_for(scene, clip_names)?;
    let mut rendered = Vec::new();
    for c in &clips {
        rendered.push((*c, clip_frames(scene, c, scale)?));
    }
    let (fw, fh) = {
        let f = &rendered[0].1[0];
        (f.width, f.height)
    };
    let max_frames = rendered.iter().map(|(_, f)| f.len()).max().unwrap_or(1) as u32;
    let cols = columns.unwrap_or(max_frames.min(16)).max(1);
    let rows: u32 = rendered
        .iter()
        .map(|(_, f)| (f.len() as u32).div_ceil(cols))
        .sum();
    if (cols * fw) as u64 * (rows * fh) as u64 > 64_000_000 {
        return Err(Error::Export(
            "sheet too large: reduce the scale or export the clips separately".into(),
        ));
    }
    let mut sheet = Image::new(cols * fw, rows * fh);
    let mut row = 0;
    let mut meta_clips = Vec::new();
    for (clip, frames) in &rendered {
        let dt = 1.0 / clip.fps();
        let mut list = Vec::new();
        for (i, img) in frames.iter().enumerate() {
            let (cx, cy) = (i as u32 % cols, row + i as u32 / cols);
            sheet.blit(img, cx * fw, cy * fh);
            list.push(json!({ "x": cx * fw, "y": cy * fh, "w": fw, "h": fh, "duration": (dt * 1e6).round() / 1e6 }));
        }
        row += (frames.len() as u32).div_ceil(cols);
        meta_clips.push(json!({
            "name": clip.name,
            "fps": clip.fps(),
            "loop": clip.looping,
            "duration": clip.duration,
            "frames": list,
        }));
    }
    let meta = json!({
        "generator": format!("{} {}", "tritou-draw", env!("CARGO_PKG_VERSION")),
        "image": image_name,
        "width": sheet.width,
        "height": sheet.height,
        "frame_width": fw,
        "frame_height": fh,
        "scale": scale,
        "clips": meta_clips,
    });
    let bytes = render::encode_png(&sheet, &[(PNG_SCENE_KEY, &scene.to_json())]);
    Ok((bytes, meta))
}

/// PNG sequence of a clip: `(file name, bytes)`.
pub fn frame_sequence(
    scene: &Scene,
    clip_name: &str,
    scale: f64,
    stem: &str,
) -> Result<Vec<(String, Vec<u8>)>> {
    let clip = scene.clip(clip_name)?;
    Ok(clip_frames(scene, clip, scale)?
        .iter()
        .enumerate()
        .map(|(i, img)| (format!("{stem}_{}_{i:04}.png", clip.name), img.to_png()))
        .collect())
}

fn default_clip<'a>(scene: &'a Scene, clip: Option<&str>) -> Result<&'a Clip> {
    match clip {
        Some(c) => scene.clip(c),
        None => scene
            .clips
            .first()
            .ok_or_else(|| Error::Export("the scene has no clip".into())),
    }
}

/// APNG with full alpha, looping forever (or played once if the clip does not loop).
pub fn apng(scene: &Scene, clip: Option<&str>, scale: f64) -> Result<Vec<u8>> {
    let clip = default_clip(scene, clip)?;
    let frames = clip_frames(scene, clip, scale)?;
    let (w, h) = (frames[0].width, frames[0].height);
    let delay_ms = (1000.0 / clip.fps()).round().clamp(1.0, 65535.0) as u16;
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let plays = if clip.looping { 0 } else { 1 };
        enc.set_animated(frames.len() as u32, plays)
            .map_err(|e| Error::Export(e.to_string()))?;
        enc.set_frame_delay(delay_ms, 1000)
            .map_err(|e| Error::Export(e.to_string()))?;
        enc.set_dispose_op(png::DisposeOp::Background)
            .map_err(|e| Error::Export(e.to_string()))?;
        enc.set_blend_op(png::BlendOp::Source)
            .map_err(|e| Error::Export(e.to_string()))?;
        let mut wr = enc
            .write_header()
            .map_err(|e| Error::Export(e.to_string()))?;
        for f in &frames {
            wr.write_image_data(&f.data)
                .map_err(|e| Error::Export(e.to_string()))?;
        }
        wr.finish().map_err(|e| Error::Export(e.to_string()))?;
    }
    Ok(out)
}

/// Animated GIF. GIF alpha is binary: without a background (no `background` and a
/// transparent canvas), pixels below 50 % opacity become transparent.
pub fn gif(
    scene: &Scene,
    clip: Option<&str>,
    scale: f64,
    background: Option<[u8; 4]>,
) -> Result<Vec<u8>> {
    let clip = default_clip(scene, clip)?;
    let frames = clip_frames(scene, clip, scale)?;
    let (w, h) = (frames[0].width, frames[0].height);
    if w > u16::MAX as u32 || h > u16::MAX as u32 {
        return Err(Error::Export("image too large for a GIF".into()));
    }
    let mut out = Vec::new();
    {
        let mut enc = gif::Encoder::new(&mut out, w as u16, h as u16, &[])
            .map_err(|e| Error::Export(e.to_string()))?;
        enc.set_repeat(if clip.looping {
            gif::Repeat::Infinite
        } else {
            gif::Repeat::Finite(0)
        })
        .map_err(|e| Error::Export(e.to_string()))?;
        // Delays are in hundredths: the rounding is spread out to keep the right total duration.
        let ideal = 100.0 / clip.fps();
        let mut acc = 0.0;
        for f in &frames {
            let mut img = match background {
                Some(bg) => f.flatten(bg),
                None => f.clone(),
            };
            for px in img.data.as_chunks_mut::<4>().0 {
                px[3] = if px[3] >= 128 { 255 } else { 0 };
            }
            let mut frame = gif::Frame::from_rgba_speed(w as u16, h as u16, &mut img.data, 10);
            acc += ideal;
            let d = acc.round();
            acc -= d;
            frame.delay = d.max(2.0) as u16;
            frame.dispose = gif::DisposalMethod::Background;
            enc.write_frame(&frame)
                .map_err(|e| Error::Export(e.to_string()))?;
        }
    }
    Ok(out)
}

/// Replaces palette colors (color variants).
pub fn with_palette(scene: &Scene, overrides: &BTreeMap<String, String>) -> Scene {
    let mut s = scene.clone();
    for (k, v) in overrides {
        s.palette.insert(k.clone(), v.clone());
    }
    s
}
