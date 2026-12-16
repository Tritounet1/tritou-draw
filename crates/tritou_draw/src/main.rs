mod files;
mod mcp;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand, ValueEnum};
use tritou_draw_core::render::{self, FrameOptions, PreviewOptions};
use tritou_draw_core::svg::Overlay;
use tritou_draw_core::{Scene, check, inspect, ops};

use crate::files::{ExportFormat, ExportRequest};

#[derive(Parser)]
#[command(
    name = "tritou-draw",
    version,
    about = "Animated 2D vector illustrations that an AI agent can drive (CLI and MCP server)."
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Clone, Copy, ValueEnum)]
enum Format {
    Png,
    Svg,
    Spritesheet,
    Frames,
    Gif,
    Apng,
}

#[derive(Subcommand)]
enum Command {
    /// Creates an empty scene file.
    New {
        path: PathBuf,
        #[arg(long, default_value_t = 256)]
        width: u32,
        #[arg(long, default_value_t = 256)]
        height: u32,
        /// Background color (#rrggbb); absent = transparent.
        #[arg(long)]
        background: Option<String>,
        #[arg(long)]
        force: bool,
    },
    /// Renders one PNG image (rest pose, or one instant of a clip).
    Render {
        scene: PathBuf,
        #[arg(long, short)]
        output: PathBuf,
        #[arg(long)]
        clip: Option<String>,
        #[arg(long, default_value_t = 0.0)]
        time: f64,
        #[arg(long, default_value_t = 1.0)]
        scale: f64,
        /// Overlays the pivots (yellow = automatic, red = explicit).
        #[arg(long)]
        pivots: bool,
        /// Overlays the bounding boxes.
        #[arg(long)]
        bounds: bool,
    },
    /// Labelled contact sheet of a clip (or image of the rest pose), on a checkerboard.
    Preview {
        scene: PathBuf,
        #[arg(long, short)]
        output: PathBuf,
        #[arg(long)]
        clip: Option<String>,
        #[arg(long, default_value_t = 8)]
        frames: usize,
        #[arg(long, value_delimiter = ',')]
        times: Vec<f64>,
        /// Size of each image (longest side, in pixels).
        #[arg(long, default_value_t = 256.0)]
        size: f64,
        #[arg(long)]
        columns: Option<u32>,
        #[arg(long)]
        pivots: bool,
        #[arg(long)]
        bounds: bool,
    },
    /// Exports: png, svg, spritesheet (+ JSON), frames (PNG sequence), gif, apng.
    Export {
        scene: PathBuf,
        #[arg(long, short, value_enum)]
        format: Format,
        /// Output file (or directory for frames); default: next to the scene.
        #[arg(long, short)]
        output: Option<PathBuf>,
        /// Clip (repeatable for spritesheet; default: all of them / the first one).
        #[arg(long)]
        clip: Vec<String>,
        #[arg(long, default_value_t = 0.0)]
        time: f64,
        #[arg(long, default_value_t = 1.0)]
        scale: f64,
        #[arg(long)]
        columns: Option<u32>,
        /// Replaces a palette color: --palette cape=#a02020 (repeatable).
        #[arg(long, value_parser = parse_kv)]
        palette: Vec<(String, String)>,
        /// Opaque background for the GIF (#rrggbb).
        #[arg(long)]
        background: Option<String>,
    },
    /// Validates and checks the scene (overflows, pivots, loops…). Exit code 1 on error.
    Check {
        scene: PathBuf,
        #[arg(long)]
        clip: Option<String>,
        #[arg(long, default_value_t = 48)]
        samples: usize,
        #[arg(long)]
        json: bool,
    },
    /// Tree of pieces with pivots and bounds.
    Inspect {
        scene: PathBuf,
        #[arg(long)]
        clip: Option<String>,
        #[arg(long, default_value_t = 0.0)]
        time: f64,
        #[arg(long)]
        json: bool,
    },
    /// Applies a batch of JSON operations (same format as the MCP tool scene_edit).
    Edit {
        scene: PathBuf,
        #[arg(long)]
        ops: PathBuf,
        /// Output file; default: overwrites the scene.
        #[arg(long, short)]
        output: Option<PathBuf>,
    },
    /// MCP server on stdio.
    Mcp,
}

fn parse_kv(s: &str) -> Result<(String, String), String> {
    let (k, v) = s
        .split_once('=')
        .ok_or_else(|| format!("expected name=#rrggbb, got `{s}`"))?;
    Ok((
        k.trim().trim_start_matches('$').to_string(),
        v.trim().to_string(),
    ))
}

fn overlay(scene: &Scene, pivots: bool, bounds: bool) -> Overlay {
    let pivot_only = if pivots {
        render::pivot_pieces(scene)
    } else {
        vec![]
    };
    Overlay {
        pivots,
        pivot_only,
        bounds,
        highlight: vec![],
    }
}

fn run(cli: Cli) -> Result<(), String> {
    match cli.command {
        Command::New {
            path,
            width,
            height,
            background,
            force,
        } => {
            if path.exists() && !force {
                return Err(format!(
                    "{} already exists (--force to overwrite it)",
                    path.display()
                ));
            }
            let scene = Scene::new(width, height, background);
            tritou_draw_core::validate::validate(&scene).map_err(|e| e.to_string())?;
            let p = files::write_output(&path, scene.to_json().as_bytes())?;
            println!("{}", p.display());
        }
        Command::Render {
            scene,
            output,
            clip,
            time,
            scale,
            pivots,
            bounds,
        } => {
            let s = files::load_scene(&scene)?;
            let img = render::render_frame(
                &s,
                clip.as_deref(),
                time,
                &FrameOptions {
                    scale,
                    overlay: overlay(&s, pivots, bounds),
                },
            )
            .map_err(|e| e.to_string())?;
            let p = files::write_output(&output, &img.to_png())?;
            println!("{}", p.display());
        }
        Command::Preview {
            scene,
            output,
            clip,
            frames,
            times,
            size,
            columns,
            pivots,
            bounds,
        } => {
            let s = files::load_scene(&scene)?;
            let opts = PreviewOptions {
                clip,
                times,
                frames: Some(frames),
                size: Some(size),
                overlay: overlay(&s, pivots, bounds),
                columns,
            };
            let (img, _) = render::preview(&s, &opts).map_err(|e| e.to_string())?;
            let p = files::write_output(&output, &img.to_png())?;
            println!("{}", p.display());
        }
        Command::Export {
            scene,
            format,
            output,
            clip,
            time,
            scale,
            columns,
            palette,
            background,
        } => {
            let s = files::load_scene(&scene)?;
            let req = ExportRequest {
                format: match format {
                    Format::Png => ExportFormat::Png,
                    Format::Svg => ExportFormat::Svg,
                    Format::Spritesheet => ExportFormat::Spritesheet,
                    Format::Frames => ExportFormat::Frames,
                    Format::Gif => ExportFormat::Gif,
                    Format::Apng => ExportFormat::Apng,
                },
                path: output,
                clips: clip,
                time,
                scale,
                columns,
                palette: palette.into_iter().collect::<BTreeMap<_, _>>(),
                background,
            };
            for p in files::export(&s, Some(&scene), &req)? {
                println!("{}", p.display());
            }
        }
        Command::Check {
            scene,
            clip,
            samples,
            json,
        } => {
            let s = files::load_scene_unchecked(&scene)?;
            let rep = check::check(&s, clip.as_deref(), samples).map_err(|e| e.to_string())?;
            if json {
                println!("{}", serde_json::to_string_pretty(&rep).unwrap_or_default());
            } else {
                for e in &rep.errors {
                    println!("error: {e}");
                }
                for w in &rep.warnings {
                    println!("warning [{}]: {}", w.code, w.message);
                }
                if rep.ok && rep.warnings.is_empty() {
                    println!("ok: no problem found");
                }
            }
            if !rep.ok {
                return Err(format!("{} error(s)", rep.errors.len()));
            }
        }
        Command::Inspect {
            scene,
            clip,
            time,
            json,
        } => {
            let s = files::load_scene(&scene)?;
            let i = inspect::inspect(&s, clip.as_deref(), time).map_err(|e| e.to_string())?;
            if json {
                println!("{}", serde_json::to_string_pretty(&i).unwrap_or_default());
            } else {
                print!("{}", inspect::to_text(&i));
            }
        }
        Command::Edit {
            scene,
            ops: ops_path,
            output,
        } => {
            let mut s = files::load_scene(&scene)?;
            let text = std::fs::read_to_string(&ops_path)
                .map_err(|e| format!("cannot read {}: {e}", ops_path.display()))?;
            let list = ops::parse_ops(&text).map_err(|e| e.to_string())?;
            let n = list.len();
            let warnings = ops::apply(&mut s, list).map_err(|e| e.to_string())?;
            for w in warnings {
                eprintln!("warning: {w}");
            }
            let target = output.unwrap_or(scene);
            let p = files::write_output(&target, s.to_json().as_bytes())?;
            println!("{n} operation(s) applied: {}", p.display());
        }
        Command::Mcp => mcp::serve().map_err(|e| format!("MCP server: {e}"))?,
    }
    Ok(())
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}
