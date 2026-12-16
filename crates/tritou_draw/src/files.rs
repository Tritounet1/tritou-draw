//! File reading / writing and exports, shared by the CLI and the MCP server.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use tritou_draw_core::{Scene, color, export, validate};

/// Writes `bytes` to `path` (creating missing directories) and returns the absolute path.
pub(crate) fn write_output(path: &Path, bytes: &[u8]) -> Result<PathBuf, String> {
    let absolute = std::path::absolute(path)
        .map_err(|e| format!("cannot resolve path {}: {e}", path.display()))?;
    if let Some(dir) = absolute.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    }
    std::fs::write(&absolute, bytes)
        .map_err(|e| format!("cannot write {}: {e}", absolute.display()))?;
    Ok(std::fs::canonicalize(&absolute).unwrap_or(absolute))
}

/// Reads a scene from a .json file, or from an exported PNG / SVG that embeds it. Does not
/// validate it (so that check can list the errors).
pub(crate) fn load_scene_unchecked(path: &Path) -> Result<Scene, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let text = if bytes.starts_with(b"\x89PNG")
        || path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("svg"))
    {
        export::embedded_scene(&bytes).ok_or_else(|| {
            format!(
                "{} does not contain an embedded tritou-draw scene",
                path.display()
            )
        })?
    } else {
        String::from_utf8(bytes).map_err(|_| format!("{} is not UTF-8 text", path.display()))?
    };
    Scene::from_json(&text).map_err(|e| format!("{}: {e}", path.display()))
}

pub(crate) fn load_scene(path: &Path) -> Result<Scene, String> {
    let s = load_scene_unchecked(path)?;
    validate::validate(&s).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(s)
}

/// Base name of a scene: `foot_soldier.t2d.json` → `foot_soldier`.
pub(crate) fn stem(path: &Path) -> String {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("scene");
    let mut s = name;
    for ext in [".json", ".png", ".svg", ".t2d"] {
        s = s.strip_suffix(ext).unwrap_or(s);
    }
    if s.is_empty() {
        "scene".into()
    } else {
        s.to_string()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ExportFormat {
    Png,
    Svg,
    Spritesheet,
    Frames,
    Gif,
    Apng,
}

impl ExportFormat {
    pub(crate) fn parse(s: &str) -> Result<ExportFormat, String> {
        Ok(match s {
            "png" => ExportFormat::Png,
            "svg" => ExportFormat::Svg,
            "spritesheet" | "sheet" => ExportFormat::Spritesheet,
            "frames" => ExportFormat::Frames,
            "gif" => ExportFormat::Gif,
            "apng" => ExportFormat::Apng,
            other => {
                return Err(format!(
                    "unknown format `{other}`: png, svg, spritesheet, frames, gif or apng"
                ));
            }
        })
    }
}

pub(crate) struct ExportRequest {
    pub format: ExportFormat,
    pub path: Option<PathBuf>,
    pub clips: Vec<String>,
    pub time: f64,
    pub scale: f64,
    pub columns: Option<u32>,
    pub palette: BTreeMap<String, String>,
    pub background: Option<String>,
}

/// Exports and returns the written files. Without a path, files go next to the scene
/// (`<name>.png`, `<name>_sheet.png` + `.json`, `<name>_<clip>.gif`, `<name>_<clip>_frames/`…).
pub(crate) fn export(
    scene: &Scene,
    scene_path: Option<&Path>,
    req: &ExportRequest,
) -> Result<Vec<PathBuf>, String> {
    let scene = &export::with_palette(scene, &req.palette);
    validate::validate(scene).map_err(|e| e.to_string())?;
    let dir = scene_path
        .and_then(|p| p.parent())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let stem = scene_path.map(stem).unwrap_or_else(|| "scene".into());
    let clip_suffix = req
        .clips
        .first()
        .map(|c| format!("_{c}"))
        .unwrap_or_default();
    let default = |suffix: &str| dir.join(format!("{stem}{suffix}"));
    let e = |e: tritou_draw_core::Error| e.to_string();
    let first_clip = req.clips.first().map(String::as_str);
    match req.format {
        ExportFormat::Png => {
            let path = req.path.clone().unwrap_or_else(|| default(".png"));
            Ok(vec![write_output(
                &path,
                &export::png(scene, first_clip, req.time, req.scale).map_err(e)?,
            )?])
        }
        ExportFormat::Svg => {
            let path = req.path.clone().unwrap_or_else(|| default(".svg"));
            Ok(vec![write_output(
                &path,
                export::svg(scene, first_clip, req.time)
                    .map_err(e)?
                    .as_bytes(),
            )?])
        }
        ExportFormat::Spritesheet => {
            let png_path = req.path.clone().unwrap_or_else(|| default("_sheet.png"));
            let png_path = if png_path.extension().is_some_and(|x| x == "png") {
                png_path
            } else {
                png_path.with_extension("png")
            };
            let image_name = png_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("sheet.png")
                .to_string();
            let (bytes, mut meta) =
                export::spritesheet(scene, &req.clips, req.scale, req.columns, &image_name)
                    .map_err(e)?;
            if let Some(sp) = scene_path {
                meta["scene"] =
                    serde_json::json!(sp.file_name().and_then(|n| n.to_str()).unwrap_or_default());
            }
            let a = write_output(&png_path, &bytes)?;
            let json_path = png_path.with_extension("json");
            let b = write_output(
                &json_path,
                tritou_draw_core::pretty::to_string(&meta).as_bytes(),
            )?;
            Ok(vec![a, b])
        }
        ExportFormat::Frames => {
            let clip = match first_clip {
                Some(c) => c.to_string(),
                None => scene
                    .clips
                    .first()
                    .map(|c| c.name.clone())
                    .ok_or("the scene has no clip")?,
            };
            let out_dir = req
                .path
                .clone()
                .unwrap_or_else(|| default(&format!("_{clip}_frames")));
            let mut written = Vec::new();
            for (name, bytes) in
                export::frame_sequence(scene, &clip, req.scale, &stem).map_err(e)?
            {
                written.push(write_output(&out_dir.join(name), &bytes)?);
            }
            Ok(written)
        }
        ExportFormat::Gif => {
            let suffix = if clip_suffix.is_empty() {
                scene
                    .clips
                    .first()
                    .map(|c| format!("_{}", c.name))
                    .unwrap_or_default()
            } else {
                clip_suffix
            };
            let path = req
                .path
                .clone()
                .unwrap_or_else(|| default(&format!("{suffix}.gif")));
            let bg = match &req.background {
                Some(b) => Some(color::parse(b, &scene.palette)?.to_u8()),
                None => None,
            };
            Ok(vec![write_output(
                &path,
                &export::gif(scene, first_clip, req.scale, bg).map_err(e)?,
            )?])
        }
        ExportFormat::Apng => {
            let suffix = if clip_suffix.is_empty() {
                scene
                    .clips
                    .first()
                    .map(|c| format!("_{}", c.name))
                    .unwrap_or_default()
            } else {
                clip_suffix
            };
            let path = req
                .path
                .clone()
                .unwrap_or_else(|| default(&format!("{suffix}.apng.png")));
            Ok(vec![write_output(
                &path,
                &export::apng(scene, first_clip, req.scale).map_err(e)?,
            )?])
        }
    }
}
