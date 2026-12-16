//! MCP server on stdio (JSON-RPC 2.0, one message per line), written by hand:
//! synchronous, no extra dependency, and rolls back if a tool panics.

use std::io::{BufRead, Write};
use std::path::PathBuf;

use serde_json::{Value, json};
use tritou_draw_core::ops::{self, Op};
use tritou_draw_core::render::{self, PreviewOptions};
use tritou_draw_core::svg::Overlay;
use tritou_draw_core::{Scene, check, inspect, validate};

use crate::files::{self, ExportFormat, ExportRequest};

const SUPPORTED_PROTOCOLS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

fn negotiate_protocol(requested: Option<&str>) -> &'static str {
    requested
        .and_then(|r| SUPPORTED_PROTOCOLS.iter().copied().find(|v| *v == r))
        .unwrap_or(SUPPORTED_PROTOCOLS[0])
}

const SERVER_NAME: &str = env!("CARGO_BIN_NAME");

const INSTRUCTIONS: &str = "Server for animated 2D vector illustrations (portraits, cards, icons). \
Order of work: scene_new (or scene_open) → draw with scene_edit (op add) or by writing the whole JSON with scene_set → \
preview to LOOK at the result → set_pivot and parent BEFORE animating → clip → preview of the clip (contact sheet) and check → export. \
Every change is saved at once to the scene file (readable JSON, editable again later); undo reverts the last one. \
Frame: canvas pixels, origin at the top left, y DOWN, rot in degrees, positive = clockwise. \
A piece = at most one shape (rect {x,y,w,h,r}, circle {c:[x,y],r}, ellipse {c,r:[rx,ry]}, polygon [[x,y]…], polyline, path \"M… C… Z\" (SVG syntax), \
or use: \"symbol\") + fill + stroke + children. Without a shape it is a group. Draw directly in canvas coordinates: leave pos/rot/scale at their defaults. \
Drawing order = list order (first = at the back); children are drawn after their parent. \
Style: the fill / stroke of a SHAPE applies only to itself; that of a GROUP is inherited by its children. A shape without fill is black. \
stroke {color, width, join, cap, dash, behind:true = drawn under the fill, ideal for a cartoon outline}. \
Colors \"#rrggbb\", \"#rrggbbaa\" or \"$name\" from the palette (op palette): use the palette for team or faction colors, which can be recolored on export. \
Gradients: {\"linear\": {from:[x,y], to:[x,y], stops:[[0,\"#fff\"],[1,\"#000\",0.5]]}} or {\"radial\": {c, r, focal?, stops}}. \
clip: \"name\" clips a piece with the shape of another one (inner shadows); blur: standard deviation, for glows. \
Pivot: fixed point of rotations and scales. Without an explicit pivot it is the center of the piece: place it at the attachment point (shoulder, neck, where a cape is attached, hinge) with set_pivot (anchor top/left/… or at [x,y] in canvas coordinates). \
Animation: clips made of tracks {piece, prop, keys:[[t, v], [t, v, \"ease\"]…]} or {piece, prop, wave:{amp, period, phase}}. \
Props: x, y, rot (added to the rest value), scale, sx, sy, opacity (multiply the rest value), fill, stroke_color, stroke_width, path (morphing: same sequence of commands), visible (these replace the value). \
Easing (applies to the segment that starts at the key): linear, step, smooth, in, out, in_out, sine_*, quad_*, back_in/out/in_out, elastic_out, bounce_out. \
Loop: the last key must equal the first one (for rot, up to a whole number of turns: 0 → 360); a wave whose period divides the duration always closes. \
For a cape or a flame: a chain of 2-3 segments, each parented to the previous one, rotating with phase-shifted waves (phase 0, 0.15, 0.3), or path morphing. \
Export: spritesheet (PNG + JSON for Godot), frames, gif, apng, png, svg. Exported PNG and SVG files embed the scene: scene_open reopens them.";

fn s(d: &str) -> Value {
    json!({ "type": "string", "description": d })
}
fn num(d: &str) -> Value {
    json!({ "type": "number", "description": d })
}
fn vec2(d: &str) -> Value {
    json!({ "type": "array", "items": { "type": "number" }, "minItems": 2, "maxItems": 2, "description": d })
}

fn piece_schema() -> Value {
    json!({
        "type": "object",
        "required": ["name"],
        "description": "Piece. At most one shape among rect, circle, ellipse, polygon, polyline, path, use. Child pieces go in children (same format).",
        "properties": {
            "name": s("Unique name (no / or ~)."),
            "note": s("Free comment."),
            "rect": { "type": "object", "description": "{x, y, w, h, r?} r = corner radius." },
            "circle": { "type": "object", "description": "{c: [x, y], r}" },
            "ellipse": { "type": "object", "description": "{c: [x, y], r: [rx, ry]}" },
            "polygon": { "type": "array", "description": "[[x, y], …] closed." },
            "polyline": { "type": "array", "description": "[[x, y], …] open (set fill to \"none\" and give it a stroke)." },
            "path": s("SVG path (M L H V C S Q T A Z, relative or absolute)."),
            "use": s("Name of a symbol to instantiate; its children become <instance>/<child>, where <instance> is the name of this piece."),
            "fill": { "description": "Color \"#rrggbb[aa]\" / \"$palette\" / \"none\", or {linear: {from, to, stops}}, or {radial: {c, r, focal?, stops}}." },
            "stroke": { "description": "A color alone (width 1) or {color, width, join: round|miter|bevel, cap: round|butt|square, dash: [..], opacity, behind}." },
            "pos": vec2("Offset [x, y] (default [0, 0])."),
            "pivot": vec2("Pivot in local coordinates (prefer the set_pivot tool)."),
            "rot": num("Rest rotation, in degrees, clockwise."),
            "scale": { "description": "Number or [sx, sy]." },
            "opacity": num("0..1"),
            "visible": { "type": "boolean" },
            "clip": s("Name of the piece whose shape clips this one (and its children)."),
            "blur": num("Gaussian blur (standard deviation, px)."),
            "children": { "type": "array", "items": { "type": "object" } }
        }
    })
}

fn track_schema() -> Value {
    json!({
        "type": "object",
        "required": ["piece", "prop"],
        "properties": {
            "piece": s("Name of the piece."),
            "prop": { "type": "string", "enum": ["x", "y", "rot", "scale", "sx", "sy", "opacity", "fill", "stroke_color", "stroke_width", "path", "visible"] },
            "ease": s("Default easing of the segments (linear if absent; smooth / in_out for natural motion)."),
            "keys": { "type": "array", "description": "[[t, v], [t, v, \"ease\"], …], t in seconds, sorted. v: number, color, SVG path or boolean depending on prop.", "items": {} },
            "wave": { "type": "object", "description": "{amp, period? (default: clip duration), phase? (fraction 0..1), center?}: sine oscillation instead of keys." }
        }
    })
}

fn tools() -> Value {
    json!([
        {
            "name": "scene_new",
            "description": "Creates an empty scene and saves it (it becomes the open scene). Tip: use a name ending in .t2d.json.",
            "inputSchema": { "type": "object", "required": ["path", "width", "height"], "additionalProperties": false, "properties": {
                "path": s("Scene file to create (.t2d.json)."),
                "width": { "type": "integer", "minimum": 1, "maximum": 8192 },
                "height": { "type": "integer", "minimum": 1, "maximum": 8192 },
                "background": s("Background color; absent = transparent (recommended for sprites)."),
                "palette": { "type": "object", "description": "Named colors {\"skin\": \"#e8b88a\", …}." },
                "overwrite": { "type": "boolean", "description": "Overwrite an existing file (default false)." }
            } }
        },
        {
            "name": "scene_open",
            "description": "Opens a scene: .t2d.json, or a PNG / SVG exported by this tool (embedded scene). Returns the tree of pieces.",
            "inputSchema": { "type": "object", "required": ["path"], "additionalProperties": false, "properties": { "path": s("File to open.") } }
        },
        {
            "name": "scene_save",
            "description": "Saves the scene (automatic after every change); with path, saves under another name, which becomes the current file.",
            "inputSchema": { "type": "object", "additionalProperties": false, "properties": { "path": s("New path (optional).") } }
        },
        {
            "name": "scene_get",
            "description": "Returns the JSON source of the scene, or only of a piece, a clip or a symbol (to read it again before changing it).",
            "inputSchema": { "type": "object", "additionalProperties": false, "properties": {
                "piece": s("Piece name."), "clip": s("Clip name."), "symbol": s("Symbol name.")
            } }
        },
        {
            "name": "scene_set",
            "description": "Replaces the whole scene with this JSON {canvas, palette?, symbols?, layers, clips?} (validated; refused if invalid). Handy for writing an illustration in one go.",
            "inputSchema": { "type": "object", "required": ["scene"], "additionalProperties": false, "properties": {
                "scene": { "type": "object", "description": "Complete scene (same format as the file)." },
                "preview": { "type": "boolean", "description": "Also returns a preview of the rest pose (default true)." }
            } }
        },
        {
            "name": "scene_edit",
            "description": "Applies a batch of operations, all or nothing. Ops: add {piece, parent?, before?|after?|index?}; set {name, props:{…}} (merge, null = default, a new shape replaces the old one); remove {name}; rename {name, to}; move {name, parent?|to_root?, before?|after?|index?, keep_position?}; set_pivot {name, anchor?|at?, offset?, space?}; canvas {width?, height?, background?}; palette {set:{name: \"#hex\" | null}}; symbol {name, piece?}; clip {name, duration, loop?, fps?, tracks}; clip_props {name, duration?, loop?, fps?}; remove_clip {name}; track {clip, piece, prop, keys|wave, ease?}; remove_track {clip, piece, prop}.",
            "inputSchema": { "type": "object", "required": ["ops"], "additionalProperties": false, "properties": {
                "ops": { "type": "array", "items": { "type": "object", "required": ["op"], "properties": {
                    "op": { "type": "string" },
                    "piece": { "anyOf": [{ "type": "string", "description": "track / remove_track: name of the animated piece." }, piece_schema()] }
                } } },
                "preview": { "type": "boolean", "description": "Also returns a preview of the rest pose (default false)." }
            } }
        },
        {
            "name": "scene_inspect",
            "description": "Tree of pieces (drawing order) with type, bounds and pivot in canvas coordinates, the tracks that animate them, and the list of clips. Optional clip/time for the state at one instant.",
            "inputSchema": { "type": "object", "additionalProperties": false, "properties": {
                "clip": s("Clip to evaluate (optional)."), "time": num("Instant in seconds (default 0)."),
                "json": { "type": "boolean", "description": "Detailed JSON instead of compact text." }
            } }
        },
        {
            "name": "set_pivot",
            "description": "Places the pivot of a piece (fixed point of its rotations and scales) without moving the piece. Do it before animating: shoulder for an arm, neck for a head, top of a cape, base of a flame.",
            "inputSchema": { "type": "object", "required": ["piece"], "additionalProperties": false, "properties": {
                "piece": s("Name of the piece."),
                "anchor": { "type": "string", "enum": ["center", "top", "bottom", "left", "right", "top_left", "top_right", "bottom_left", "bottom_right"], "description": "Point of the bounding box (shape + children)." },
                "at": vec2("Explicit point, in canvas coordinates by default."),
                "offset": vec2("Offset added to the point."),
                "space": { "type": "string", "enum": ["canvas", "local"], "description": "Frame of at / offset (default canvas)." }
            } }
        },
        {
            "name": "parent",
            "description": "Attaches a piece to a parent (or makes it a layer if parent is absent) without moving it: it will follow the parent's movements (hand → forearm → arm → torso).",
            "inputSchema": { "type": "object", "required": ["piece"], "additionalProperties": false, "properties": {
                "piece": s("Piece to attach."), "parent": s("New parent; absent = root layer."),
                "before": s("Draw just before (behind) this sibling."), "after": s("Draw just after (in front of) this sibling."),
                "index": { "type": "integer", "minimum": 0, "description": "Position among the siblings (0 = at the back)." }
            } }
        },
        {
            "name": "clip",
            "description": "Creates or replaces an animation clip. Returns its summary and the check warnings for this clip (loop that does not close, pivot, overflow). Then look at it with preview.",
            "inputSchema": { "type": "object", "required": ["name", "duration", "tracks"], "additionalProperties": false, "properties": {
                "name": s("Name (idle, attack, hit…). Replaces a clip with the same name."),
                "duration": num("Duration in seconds."),
                "loop": { "type": "boolean", "description": "Looping clip (default false)." },
                "fps": num("Frames per second on export (default 12)."),
                "tracks": { "type": "array", "items": track_schema() }
            } }
        },
        {
            "name": "remove_clip",
            "description": "Deletes a clip.",
            "inputSchema": { "type": "object", "required": ["name"], "additionalProperties": false, "properties": { "name": s("Name of the clip.") } }
        },
        {
            "name": "preview",
            "description": "Returns an IMAGE: the rest pose, one instant, or a labelled contact sheet of a clip (checkerboard background = transparency). pivots: true overlays the pivots (yellow = auto, red = explicit); highlight outlines pieces.",
            "inputSchema": { "type": "object", "additionalProperties": false, "properties": {
                "clip": s("Clip to show."),
                "time": num("A single instant (seconds)."),
                "times": { "type": "array", "items": { "type": "number" }, "maxItems": 48, "description": "Explicit instants." },
                "frames": { "type": "integer", "minimum": 1, "maximum": 48, "description": "Number of images spread over the clip (default 8)." },
                "size": num("Size of each image, longest side in px (default 256; 384-512 to judge the details of a single image)."),
                "pivots": { "description": "true: pivots of the pieces that are animated or have an explicit pivot (all pieces if there are none); or a list of piece names." },
                "bounds": { "type": "boolean" },
                "highlight": { "type": "array", "items": { "type": "string" }, "description": "Pieces to outline in magenta." }
            } }
        },
        {
            "name": "check",
            "description": "Validates the scene and reports: pieces outside the canvas (at rest and during clips, with the instant), pivots far from their piece or left automatic for a rotation, loops that do not close, wave periods that do not divide the duration, empty groups, tracks that do not move.",
            "inputSchema": { "type": "object", "additionalProperties": false, "properties": {
                "clip": s("Check only this clip."), "samples": { "type": "integer", "minimum": 2, "maximum": 240, "description": "Instants sampled per clip (default 48)." }
            } }
        },
        {
            "name": "export",
            "description": "Exports: spritesheet (PNG + JSON with frames/durations, each clip starting on a new row, for Godot), frames (directory of PNG files), gif, apng, png (one image), svg (static). Without path: next to the scene. PNG/SVG files embed the scene (they can be reopened).",
            "inputSchema": { "type": "object", "required": ["format"], "additionalProperties": false, "properties": {
                "format": { "type": "string", "enum": ["spritesheet", "frames", "gif", "apng", "png", "svg"] },
                "path": s("Output file (directory for frames)."),
                "clip": s("Clip (default: all for spritesheet, the first one otherwise; png/svg: rest pose if absent)."),
                "clips": { "type": "array", "items": { "type": "string" }, "description": "Several clips for spritesheet." },
                "time": num("Instant for png / svg."),
                "scale": num("Scale factor (default 1; 2 = double resolution)."),
                "columns": { "type": "integer", "minimum": 1, "description": "Columns of the sheet (default: frame count of the longest clip, max 16)." },
                "palette": { "type": "object", "description": "Palette replacements for this export (color variant), e.g. {\"cape\": \"#7a2a9a\"}." },
                "background": s("Opaque background for the GIF (otherwise on/off transparency).")
            } }
        },
        {
            "name": "undo",
            "description": "Reverts the last change (up to 50) and saves the file again.",
            "inputSchema": { "type": "object", "additionalProperties": false, "properties": {} }
        }
    ])
}

const HISTORY: usize = 50;

/// `dir/<name>.t2d.json`, or `<name>_extracted.t2d.json`, `<name>_extracted_2.t2d.json`… if taken.
fn fresh_scene_path(export: &std::path::Path) -> PathBuf {
    let stem = files::stem(export);
    let first = export.with_file_name(format!("{stem}.t2d.json"));
    if !first.exists() {
        return first;
    }
    (1..)
        .map(|i| {
            let suffix = if i == 1 {
                String::new()
            } else {
                format!("_{i}")
            };
            export.with_file_name(format!("{stem}_extracted{suffix}.t2d.json"))
        })
        .find(|p| !p.exists())
        .expect("a free name")
}

pub(crate) struct Session {
    scene: Option<Scene>,
    path: Option<PathBuf>,
    history: Vec<Scene>,
}

type Reply = (String, Option<Vec<u8>>);

fn text(v: &Value) -> String {
    serde_json::to_string(v).unwrap_or_default()
}

fn arg_str<'a>(a: &'a Value, k: &str) -> Option<&'a str> {
    a.get(k).and_then(Value::as_str)
}

fn arg_f64(a: &Value, k: &str) -> Option<f64> {
    a.get(k).and_then(Value::as_f64)
}

fn arg_bool(a: &Value, k: &str) -> Option<bool> {
    a.get(k).and_then(Value::as_bool)
}

impl Session {
    pub(crate) fn new() -> Session {
        Session {
            scene: None,
            path: None,
            history: Vec::new(),
        }
    }

    fn scene(&self) -> Result<&Scene, String> {
        self.scene
            .as_ref()
            .ok_or_else(|| "no open scene: call scene_new or scene_open first".to_string())
    }

    fn save(&self) -> Result<Option<PathBuf>, String> {
        match (&self.scene, &self.path) {
            (Some(s), Some(p)) => files::write_output(p, s.to_json().as_bytes()).map(Some),
            _ => Ok(None),
        }
    }

    /// Applies operations, pushes the previous state on the undo stack and saves.
    fn mutate(&mut self, list: Vec<Op>) -> Result<(Vec<String>, Option<PathBuf>), String> {
        let mut work = self.scene()?.clone();
        let warnings = ops::apply(&mut work, list).map_err(|e| e.to_string())?;
        let old = self.scene.replace(work).expect("open scene");
        self.history.push(old);
        if self.history.len() > HISTORY {
            self.history.remove(0);
        }
        Ok((warnings, self.save()?))
    }

    fn rest_preview(&self) -> Result<Vec<u8>, String> {
        let (img, _) = render::preview(
            self.scene()?,
            &PreviewOptions {
                size: Some(320.0),
                ..Default::default()
            },
        )
        .map_err(|e| e.to_string())?;
        Ok(img.to_png())
    }

    fn tree(&self) -> Result<String, String> {
        let i = inspect::inspect(self.scene()?, None, 0.0).map_err(|e| e.to_string())?;
        Ok(inspect::to_text(&i))
    }

    pub(crate) fn call(&mut self, name: &str, args: Value) -> Result<Reply, String> {
        let a = if args.is_object() { args } else { json!({}) };
        let op = |kind: &str, a: &Value| -> Result<Op, String> {
            let mut o = a.clone();
            o["op"] = json!(kind);
            serde_json::from_value(o).map_err(|e| format!("invalid arguments: {e}"))
        };
        match name {
            "scene_new" => {
                let path = PathBuf::from(arg_str(&a, "path").ok_or("`path` is required")?);
                if path.exists() && !arg_bool(&a, "overwrite").unwrap_or(false) {
                    return Err(format!(
                        "{} already exists: scene_open to reopen it, or overwrite: true to overwrite it",
                        path.display()
                    ));
                }
                let w = a
                    .get("width")
                    .and_then(Value::as_u64)
                    .ok_or("`width` is required")? as u32;
                let h = a
                    .get("height")
                    .and_then(Value::as_u64)
                    .ok_or("`height` is required")? as u32;
                let mut scene = Scene::new(w, h, arg_str(&a, "background").map(str::to_string));
                if let Some(p) = a.get("palette") {
                    scene.palette = serde_json::from_value(p.clone())
                        .map_err(|e| format!("invalid palette: {e}"))?;
                }
                validate::validate(&scene).map_err(|e| e.to_string())?;
                self.scene = Some(scene);
                self.path = Some(path);
                self.history.clear();
                let saved = self.save()?;
                Ok((
                    text(&json!({ "ok": true, "saved": saved, "width": w, "height": h })),
                    None,
                ))
            }
            "scene_open" => {
                let path = PathBuf::from(arg_str(&a, "path").ok_or("`path` is required")?);
                let scene = files::load_scene(&path)?;
                let is_json = !path.extension().is_some_and(|e| e == "png" || e == "svg");
                self.scene = Some(scene);
                self.history.clear();
                // A scene extracted from an export is saved next to it, in a file that never
                // overwrites an existing scene (which may have changed since the export).
                self.path = Some(if is_json {
                    path.clone()
                } else {
                    fresh_scene_path(&path)
                });
                let mut t = self.tree()?;
                if !is_json {
                    t.push_str(&format!(
                        "\n(scene extracted from {}; changes will be saved to {})\n",
                        path.display(),
                        self.path.as_ref().expect("set above").display()
                    ));
                }
                Ok((t, None))
            }
            "scene_save" => {
                self.scene()?;
                if let Some(p) = arg_str(&a, "path") {
                    self.path = Some(PathBuf::from(p));
                }
                let saved = self.save()?.ok_or("no file path: give path")?;
                Ok((text(&json!({ "ok": true, "saved": saved })), None))
            }
            "scene_get" => {
                let scene = self.scene()?;
                let v = if let Some(p) = arg_str(&a, "piece") {
                    serde_json::to_value(scene.find(p).ok_or_else(|| {
                        format!("unknown piece `{p}` (pieces that come from a symbol are read with symbol). Pieces: {}", scene.piece_names().join(", "))
                    })?)
                    .map_err(|e| e.to_string())?
                } else if let Some(c) = arg_str(&a, "clip") {
                    serde_json::to_value(scene.clip(c).map_err(|e| e.to_string())?)
                        .map_err(|e| e.to_string())?
                } else if let Some(sy) = arg_str(&a, "symbol") {
                    serde_json::to_value(
                        scene
                            .symbols
                            .get(sy)
                            .ok_or_else(|| format!("unknown symbol `{sy}`"))?,
                    )
                    .map_err(|e| e.to_string())?
                } else {
                    serde_json::to_value(scene).map_err(|e| e.to_string())?
                };
                Ok((tritou_draw_core::pretty::to_string(&v), None))
            }
            "scene_set" => {
                self.scene()?;
                let new: Scene =
                    serde_json::from_value(a.get("scene").cloned().ok_or("`scene` is required")?)
                        .map_err(|e| format!("invalid scene: {e}"))?;
                let warnings = validate::validate(&new).map_err(|e| e.to_string())?;
                let old = self.scene.replace(new).expect("open scene");
                self.history.push(old);
                let saved = self.save()?;
                let img = if arg_bool(&a, "preview").unwrap_or(true) {
                    Some(self.rest_preview()?)
                } else {
                    None
                };
                let body = format!(
                    "{}\n{}",
                    text(&json!({ "ok": true, "saved": saved, "warnings": warnings })),
                    self.tree()?
                );
                Ok((body, img))
            }
            "scene_edit" => {
                let list: Vec<Op> =
                    serde_json::from_value(a.get("ops").cloned().unwrap_or(Value::Null))
                        .map_err(|e| format!("invalid ops: {e}"))?;
                let n = list.len();
                let (warnings, saved) = self.mutate(list)?;
                let img = if arg_bool(&a, "preview").unwrap_or(false) {
                    Some(self.rest_preview()?)
                } else {
                    None
                };
                Ok((
                    text(
                        &json!({ "ok": true, "applied": n, "warnings": warnings, "saved": saved }),
                    ),
                    img,
                ))
            }
            "scene_inspect" => {
                let i = inspect::inspect(
                    self.scene()?,
                    arg_str(&a, "clip"),
                    arg_f64(&a, "time").unwrap_or(0.0),
                )
                .map_err(|e| e.to_string())?;
                if arg_bool(&a, "json").unwrap_or(false) {
                    Ok((text(&json!(i)), None))
                } else {
                    Ok((inspect::to_text(&i), None))
                }
            }
            "set_pivot" => {
                let mut o = a.clone();
                if let Some(obj) = o.as_object_mut()
                    && let Some(p) = obj.remove("piece")
                {
                    obj.insert("name".into(), p);
                }
                let opv = op("set_pivot", &o)?;
                let piece = arg_str(&a, "piece").unwrap_or_default().to_string();
                let (warnings, saved) = self.mutate(vec![opv])?;
                let i = inspect::inspect(self.scene()?, None, 0.0).map_err(|e| e.to_string())?;
                let info = i.pieces.into_iter().find(|p| p.name == piece);
                Ok((
                    text(
                        &json!({ "ok": true, "warnings": warnings, "saved": saved, "piece": info }),
                    ),
                    None,
                ))
            }
            "parent" => {
                let piece = arg_str(&a, "piece")
                    .ok_or("`piece` is required")?
                    .to_string();
                let parent = arg_str(&a, "parent").map(str::to_string);
                let opv = Op::Move {
                    name: piece.clone(),
                    to_root: parent.is_none(),
                    parent,
                    before: arg_str(&a, "before").map(str::to_string),
                    after: arg_str(&a, "after").map(str::to_string),
                    index: a.get("index").and_then(Value::as_u64).map(|v| v as usize),
                    keep_position: true,
                };
                let (warnings, saved) = self.mutate(vec![opv])?;
                Ok((
                    format!(
                        "{}\n{}",
                        text(&json!({ "ok": true, "warnings": warnings, "saved": saved })),
                        self.tree()?
                    ),
                    None,
                ))
            }
            "clip" => {
                let opv = op("clip", &a)?;
                let name = arg_str(&a, "name").unwrap_or_default().to_string();
                let (warnings, saved) = self.mutate(vec![opv])?;
                let scene = self.scene()?;
                let rep = check::check(scene, Some(&name), 48).map_err(|e| e.to_string())?;
                let clip_warnings: Vec<String> = rep
                    .warnings
                    .iter()
                    .filter(|w| w.clip.as_deref() == Some(&name))
                    .map(|w| w.message.clone())
                    .collect();
                let c = scene.clip(&name).map_err(|e| e.to_string())?;
                Ok((
                    text(&json!({
                        "ok": true, "saved": saved, "warnings": warnings, "check": clip_warnings,
                        "clip": { "name": c.name, "duration": c.duration, "loop": c.looping, "fps": c.fps(), "frames": c.frame_times().len(), "tracks": c.tracks.len() }
                    })),
                    None,
                ))
            }
            "remove_clip" => {
                let (warnings, saved) = self.mutate(vec![op("remove_clip", &a)?])?;
                Ok((
                    text(&json!({ "ok": true, "warnings": warnings, "saved": saved })),
                    None,
                ))
            }
            "preview" => {
                let scene = self.scene()?;
                let mut times: Vec<f64> = a
                    .get("times")
                    .and_then(Value::as_array)
                    .map(|l| l.iter().filter_map(Value::as_f64).collect())
                    .unwrap_or_default();
                if let Some(t) = arg_f64(&a, "time") {
                    times = vec![t];
                }
                let highlight: Vec<String> = a
                    .get("highlight")
                    .and_then(Value::as_array)
                    .map(|l| {
                        l.iter()
                            .filter_map(|v| v.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default();
                let rest = tritou_draw_core::eval::evaluate(scene, None, 0.0)
                    .map_err(|e| e.to_string())?;
                for h in &highlight {
                    if rest.find(h).is_none() {
                        return Err(format!(
                            "highlight: unknown piece `{h}`. Pieces: {}",
                            scene.piece_names().join(", ")
                        ));
                    }
                }
                // pivots: true = pieces that are animated or have an explicit pivot (all of them if
                // there are none), or a list of names.
                let (pivots, pivot_only) = match a.get("pivots") {
                    Some(Value::Bool(b)) => (
                        *b,
                        if *b {
                            render::pivot_pieces(scene)
                        } else {
                            vec![]
                        },
                    ),
                    Some(Value::Array(l)) => (
                        true,
                        l.iter()
                            .filter_map(|v| v.as_str().map(str::to_string))
                            .collect(),
                    ),
                    _ => (false, vec![]),
                };
                let opts = PreviewOptions {
                    clip: arg_str(&a, "clip").map(str::to_string),
                    times,
                    frames: a.get("frames").and_then(Value::as_u64).map(|v| v as usize),
                    size: arg_f64(&a, "size"),
                    overlay: Overlay {
                        pivots,
                        pivot_only,
                        bounds: arg_bool(&a, "bounds").unwrap_or(false),
                        highlight,
                    },
                    columns: None,
                };
                let (img, times) = render::preview(scene, &opts).map_err(|e| e.to_string())?;
                let summary = json!({ "clip": opts.clip, "times": times, "width": img.width, "height": img.height });
                Ok((text(&summary), Some(img.to_png())))
            }
            "check" => {
                let samples = a.get("samples").and_then(Value::as_u64).unwrap_or(48) as usize;
                let rep = check::check(self.scene()?, arg_str(&a, "clip"), samples)
                    .map_err(|e| e.to_string())?;
                Ok((text(&json!(rep)), None))
            }
            "export" => {
                let scene = self.scene()?;
                let format =
                    ExportFormat::parse(arg_str(&a, "format").ok_or("`format` is required")?)?;
                let mut clips: Vec<String> = a
                    .get("clips")
                    .and_then(Value::as_array)
                    .map(|l| {
                        l.iter()
                            .filter_map(|v| v.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default();
                if let Some(c) = arg_str(&a, "clip") {
                    clips.insert(0, c.to_string());
                }
                let palette = match a.get("palette") {
                    Some(p) => serde_json::from_value(p.clone())
                        .map_err(|e| format!("invalid palette: {e}"))?,
                    None => Default::default(),
                };
                let req = ExportRequest {
                    format,
                    path: arg_str(&a, "path").map(PathBuf::from),
                    clips,
                    time: arg_f64(&a, "time").unwrap_or(0.0),
                    scale: arg_f64(&a, "scale").unwrap_or(1.0),
                    columns: a.get("columns").and_then(Value::as_u64).map(|v| v as u32),
                    palette,
                    background: arg_str(&a, "background").map(str::to_string),
                };
                let written = files::export(scene, self.path.as_deref(), &req)?;
                let shown: Vec<&PathBuf> = written.iter().take(8).collect();
                Ok((
                    text(&json!({ "ok": true, "files": shown, "count": written.len() })),
                    None,
                ))
            }
            "undo" => {
                let prev = self.history.pop().ok_or("nothing to undo")?;
                self.scene = Some(prev);
                let saved = self.save()?;
                Ok((
                    text(&json!({ "ok": true, "saved": saved, "remaining": self.history.len() })),
                    None,
                ))
            }
            other => Err(format!("unknown tool: {other}")),
        }
    }
}

/// Runs a tool call; a panic becomes a tool error and the scene is restored to its state
/// before the call.
fn guarded(session: &mut Session, name: &str, args: Value) -> Result<Reply, String> {
    let snapshot = (session.scene.clone(), session.history.len());
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| session.call(name, args))) {
        Ok(r) => r,
        Err(payload) => {
            session.scene = snapshot.0;
            session.history.truncate(snapshot.1);
            let reason = payload
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| payload.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "unknown panic".into());
            Err(format!(
                "internal error in {name}: {reason}. This call did not change the scene"
            ))
        }
    }
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        for k in 0..4 {
            if k <= chunk.len() {
                out.push(ALPHABET[((n >> (18 - 6 * k)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn response(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn error(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

pub(crate) fn handle(session: &mut Session, message: Value) -> Option<Value> {
    let id = message.get("id").cloned()?;
    let method = message
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    Some(match method {
        "initialize" => {
            let version = negotiate_protocol(params.get("protocolVersion").and_then(Value::as_str));
            response(
                id,
                json!({
                    "protocolVersion": version,
                    "capabilities": { "tools": { "listChanged": false } },
                    "serverInfo": { "name": SERVER_NAME, "version": env!("CARGO_PKG_VERSION") },
                    "instructions": INSTRUCTIONS,
                }),
            )
        }
        "ping" => response(id, json!({})),
        "tools/list" => response(id, json!({ "tools": tools() })),
        "tools/call" => {
            let name = params
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let args = params.get("arguments").cloned().unwrap_or(Value::Null);
            let (content, is_error) = match guarded(session, name, args) {
                Ok((body, image)) => {
                    let mut content = vec![json!({ "type": "text", "text": body })];
                    if let Some(png) = image {
                        content.push(json!({ "type": "image", "mimeType": "image/png", "data": base64(&png) }));
                    }
                    (content, false)
                }
                Err(e) => (
                    vec![json!({ "type": "text", "text": format!("error: {e}") })],
                    true,
                ),
            };
            response(id, json!({ "content": content, "isError": is_error }))
        }
        _ => error(id, -32601, &format!("unknown method: {method}")),
    })
}

pub fn serve() -> std::io::Result<()> {
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout().lock();
    let mut session = Session::new();
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(message) => handle(&mut session, message),
            Err(e) => Some(error(Value::Null, -32700, &format!("unreadable JSON: {e}"))),
        };
        if let Some(reply) = reply {
            writeln!(
                stdout,
                "{}",
                serde_json::to_string(&reply).unwrap_or_default()
            )?;
            stdout.flush()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(s: &mut Session, tool: &str, args: Value) -> Value {
        handle(s, json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": tool, "arguments": args } })).unwrap()
    }

    fn ok(r: &Value) -> bool {
        r["result"]["isError"] == json!(false)
    }

    #[test]
    fn initialize_negotiates_and_lists_tools() {
        let mut s = Session::new();
        let r = handle(&mut s, json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-06-18" } })).unwrap();
        assert_eq!(r["result"]["protocolVersion"], json!("2025-06-18"));
        let r = handle(
            &mut s,
            json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
        )
        .unwrap();
        let names: Vec<&str> = r["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        for n in [
            "scene_new",
            "scene_edit",
            "preview",
            "clip",
            "check",
            "export",
            "undo",
        ] {
            assert!(names.contains(&n), "{n}");
        }
        assert!(
            handle(
                &mut s,
                json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })
            )
            .is_none()
        );
    }

    #[test]
    fn full_session_edit_preview_clip_export_undo() {
        let dir = std::env::temp_dir().join(format!("tritou-draw-mcp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("a.t2d.json");
        let mut s = Session::new();
        let r = call(&mut s, "scene_edit", json!({ "ops": [] }));
        assert!(!ok(&r) && r.to_string().contains("scene_new"), "{r}");
        assert!(ok(&call(
            &mut s,
            "scene_new",
            json!({ "path": path, "width": 64, "height": 64 })
        )));
        let r = call(
            &mut s,
            "scene_edit",
            json!({ "ops": [
            { "op": "add", "piece": { "name": "body", "rect": { "x": 20, "y": 20, "w": 24, "h": 30 }, "fill": "#36c" } },
            { "op": "add", "piece": { "name": "arm", "rect": { "x": 40, "y": 22, "w": 16, "h": 5 }, "fill": "#24a" } }
        ], "preview": true }),
        );
        assert!(ok(&r), "{r}");
        assert_eq!(r["result"]["content"][1]["type"], json!("image"));
        assert!(ok(&call(
            &mut s,
            "set_pivot",
            json!({ "piece": "arm", "anchor": "left" })
        )));
        assert!(ok(&call(
            &mut s,
            "parent",
            json!({ "piece": "arm", "parent": "body" })
        )));
        let r = call(
            &mut s,
            "clip",
            json!({ "name": "greet", "duration": 1, "loop": true, "tracks": [
            { "piece": "arm", "prop": "rot", "keys": [[0, 0], [0.5, -40]] } ] }),
        );
        assert!(
            ok(&r) && r.to_string().contains("the loop does not close"),
            "{r}"
        );
        let r = call(
            &mut s,
            "scene_edit",
            json!({ "ops": [
            { "op": "track", "clip": "greet", "piece": "arm", "prop": "rot", "keys": [[0, 0], [0.5, -40], [1, 0]] } ] }),
        );
        assert!(ok(&r), "{r}");
        let r = call(&mut s, "check", json!({}));
        assert!(!r.to_string().contains("loop_open"), "{r}");
        let r = call(&mut s, "preview", json!({ "clip": "greet", "frames": 4 }));
        assert!(
            ok(&r) && r["result"]["content"][1]["mimeType"] == json!("image/png"),
            "{r}"
        );
        let r = call(&mut s, "export", json!({ "format": "spritesheet" }));
        assert!(ok(&r), "{r}");
        assert!(dir.join("a_sheet.png").is_file() && dir.join("a_sheet.json").is_file());
        // Error: nothing changes.
        let r = call(
            &mut s,
            "scene_edit",
            json!({ "ops": [{ "op": "remove", "name": "unknown" }] }),
        );
        assert!(!ok(&r) && r.to_string().contains("body"), "{r}");
        assert!(ok(&call(&mut s, "undo", json!({}))));
        assert!(ok(&call(&mut s, "undo", json!({}))));
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(
            !saved.contains("greet"),
            "undo must remove the clip from the file"
        );
        // Reopen from the PNG export.
        let r = call(
            &mut s,
            "scene_open",
            json!({ "path": dir.join("a_sheet.png") }),
        );
        assert!(ok(&r) && r.to_string().contains("arm"), "{r}");
        assert!(
            dir.join("a_sheet.t2d.json").is_file() || ok(&call(&mut s, "scene_save", json!({})))
        );
        // The original scene is not overwritten by a scene extracted from its a.png export.
        assert!(ok(&call(
            &mut s,
            "export",
            json!({ "format": "png", "path": dir.join("a.png") })
        )));
        assert!(ok(&call(
            &mut s,
            "scene_open",
            json!({ "path": dir.join("a.png") })
        )));
        assert!(ok(&call(
            &mut s,
            "scene_edit",
            json!({ "ops": [{ "op": "remove", "name": "arm" }] })
        )));
        assert!(std::fs::read_to_string(&path).unwrap().contains("arm"));
        assert!(dir.join("a_extracted.t2d.json").is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
