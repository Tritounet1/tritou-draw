//! Inspection: tree of pieces with pivots and bounds in canvas coordinates.

use std::fmt::Write;

use serde::Serialize;

use crate::error::Result;
use crate::eval::{self, Node};
use crate::geom::{Rect, fmt_num};
use crate::scene::Scene;

pub const CONVENTIONS: &str = "Frame: origin at the top left, x to the right, y down, units = canvas pixels. \
rot in degrees, positive = clockwise on screen. pivot and bounds are in canvas coordinates (at rest, or at the requested instant). \
The geometry of a piece is in its parent's frame; when no ancestor has a transform, that is the canvas frame.";

#[derive(Serialize, Clone, Debug)]
pub struct PieceInfo {
    pub name: String,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    pub depth: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<String>,
    /// Piece that comes from a symbol (cannot be edited directly, but can be animated).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub from_symbol: bool,
    pub pivot: [f64; 2],
    pub pivot_auto: bool,
    /// Bounds of the piece and its children (stroke included).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bounds: Option<Rect>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub animated: Vec<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
}

#[derive(Serialize, Clone, Debug)]
pub struct ClipInfo {
    pub name: String,
    pub duration: f64,
    #[serde(rename = "loop")]
    pub looping: bool,
    pub fps: f64,
    pub frames: usize,
    pub tracks: Vec<String>,
}

#[derive(Serialize, Clone, Debug)]
pub struct Inspection {
    pub conventions: &'static str,
    pub width: u32,
    pub height: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background: Option<String>,
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub palette: std::collections::BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub symbols: Vec<String>,
    pub pieces: Vec<PieceInfo>,
    pub clips: Vec<ClipInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clip: Option<String>,
    pub time: f64,
}

fn kind_of(scene: &Scene, name: &str, n: &Node) -> String {
    match scene.find(name) {
        Some(p) => match &p.use_symbol {
            Some(s) => format!("use:{s}"),
            None => p.kind().to_string(),
        },
        None => if n.shape.is_some() { "shape" } else { "group" }.to_string(),
    }
}

pub fn inspect(scene: &Scene, clip: Option<&str>, t: f64) -> Result<Inspection> {
    let frame = eval::evaluate(scene, clip, t)?;
    let mut pieces = Vec::new();
    fn rec(
        n: &Node,
        parent: Option<&str>,
        depth: usize,
        hidden: bool,
        scene: &Scene,
        out: &mut Vec<PieceInfo>,
    ) {
        let hidden = hidden || !n.visible;
        let animated = scene
            .clips
            .iter()
            .flat_map(|c| {
                c.tracks
                    .iter()
                    .filter(|t| t.piece == n.name)
                    .map(move |t| format!("{}:{}", c.name, t.prop.name()))
            })
            .collect();
        out.push(PieceInfo {
            name: n.name.clone(),
            kind: kind_of(scene, &n.name, n),
            parent: parent.map(str::to_string),
            depth,
            children: n.children.iter().map(|c| c.name.clone()).collect(),
            from_symbol: scene.find(&n.name).is_none(),
            pivot: {
                let p = n.world_pivot();
                [
                    (p[0] * 100.0).round() / 100.0,
                    (p[1] * 100.0).round() / 100.0,
                ]
            },
            pivot_auto: n.pivot_auto,
            bounds: n.bounds().map(|b| b.rounded()),
            note: scene.find(&n.name).and_then(|p| p.note.clone()),
            animated,
            hidden,
        });
        for c in &n.children {
            rec(c, Some(&n.name), depth + 1, hidden, scene, out);
        }
    }
    for r in &frame.roots {
        rec(r, None, 0, false, scene, &mut pieces);
    }
    let clips = scene
        .clips
        .iter()
        .map(|c| ClipInfo {
            name: c.name.clone(),
            duration: c.duration,
            looping: c.looping,
            fps: c.fps(),
            frames: c.frame_times().len(),
            tracks: c
                .tracks
                .iter()
                .map(|t| {
                    let what = match &t.wave {
                        Some(w) => format!("wave amp {}", fmt_num(w.amp)),
                        None => format!("{} keys", t.keys.len()),
                    };
                    format!("{}.{} ({what})", t.piece, t.prop.name())
                })
                .collect(),
        })
        .collect();
    Ok(Inspection {
        conventions: CONVENTIONS,
        width: scene.canvas.width,
        height: scene.canvas.height,
        background: scene.canvas.background.clone(),
        palette: scene.palette.clone(),
        symbols: scene.symbols.keys().cloned().collect(),
        pieces,
        clips,
        clip: clip.map(str::to_string),
        time: t,
    })
}

/// Compact text version (one line per piece), easier to read than a large JSON.
pub fn to_text(i: &Inspection) -> String {
    let mut s = String::new();
    let _ = writeln!(s, "{}", i.conventions);
    let _ = writeln!(
        s,
        "canvas {}×{} background {}{}",
        i.width,
        i.height,
        i.background.as_deref().unwrap_or("transparent"),
        match &i.clip {
            Some(c) => format!(" — clip {c} at t={}s", fmt_num(i.time)),
            None => " — at rest".into(),
        }
    );
    if !i.palette.is_empty() {
        let p: Vec<String> = i.palette.iter().map(|(k, v)| format!("${k}={v}")).collect();
        let _ = writeln!(s, "palette: {}", p.join(" "));
    }
    if !i.symbols.is_empty() {
        let _ = writeln!(s, "symbols: {}", i.symbols.join(", "));
    }
    let _ = writeln!(
        s,
        "pieces (drawing order; pivot * = automatic; bounds [x0,y0 → x1,y1]):"
    );
    for p in &i.pieces {
        let b = p
            .bounds
            .map(|b| {
                format!(
                    "[{},{} → {},{}]",
                    fmt_num(b.min[0]),
                    fmt_num(b.min[1]),
                    fmt_num(b.max[0]),
                    fmt_num(b.max[1])
                )
            })
            .unwrap_or_else(|| "[empty]".into());
        let _ = write!(
            s,
            "{}{} ({}) {b} pivot ({}, {}){}",
            "  ".repeat(p.depth + 1),
            p.name,
            p.kind,
            fmt_num(p.pivot[0]),
            fmt_num(p.pivot[1]),
            if p.pivot_auto { "*" } else { "" }
        );
        if p.hidden {
            s.push_str(" hidden");
        }
        if p.from_symbol {
            s.push_str(" (symbol)");
        }
        if !p.animated.is_empty() {
            let _ = write!(s, " anim: {}", p.animated.join(","));
        }
        if let Some(n) = &p.note {
            let _ = write!(s, " — {n}");
        }
        s.push('\n');
    }
    if i.clips.is_empty() {
        s.push_str("clips: none\n");
    }
    for c in &i.clips {
        let _ = writeln!(
            s,
            "clip {}: {}s{} {} fps, {} frames; {}",
            c.name,
            fmt_num(c.duration),
            if c.looping { " looping" } else { "" },
            fmt_num(c.fps),
            c.frames,
            c.tracks.join(", ")
        );
    }
    s
}
