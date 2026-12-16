//! Scene editing operations. A batch of operations is all or nothing: if one operation fails
//! or if the final scene is invalid, nothing changes.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::error::{Error, Result, list_names};
use crate::eval::{self, rest_info};
use crate::geom::Affine;
use crate::scene::{Clip, Ease, Key, Piece, Prop, Scale, Scene, Track, Wave};
use crate::validate;

fn yes() -> bool {
    true
}

/// Anchor point in the piece's bounding box (shape + children, at rest).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Anchor {
    Center,
    Top,
    Bottom,
    Left,
    Right,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

/// Frame of a point given by the agent.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum Space {
    /// Canvas coordinates at rest (what preview and inspect show).
    #[default]
    Canvas,
    /// Local coordinates of the piece (those of its geometry).
    Local,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Op {
    /// Adds a piece (with its children). Without `parent`, it becomes a layer.
    Add {
        piece: Piece,
        #[serde(default)]
        parent: Option<String>,
        #[serde(default)]
        before: Option<String>,
        #[serde(default)]
        after: Option<String>,
        #[serde(default)]
        index: Option<usize>,
    },
    /// Changes fields of a piece (JSON merge; `null` restores the default value).
    /// Giving a shape replaces the previous one.
    Set {
        name: String,
        props: Map<String, Value>,
    },
    /// Removes a piece and its children (and the tracks that animate them).
    Remove {
        name: String,
    },
    /// Renames a piece (tracks and clipping references follow).
    Rename {
        name: String,
        to: String,
    },
    /// Changes the parent of a piece or its place in the drawing order. No `parent`: same
    /// parent; `to_root`: becomes a layer. `keep_position` (default): nothing moves.
    Move {
        name: String,
        #[serde(default)]
        parent: Option<String>,
        #[serde(default)]
        to_root: bool,
        #[serde(default)]
        before: Option<String>,
        #[serde(default)]
        after: Option<String>,
        #[serde(default)]
        index: Option<usize>,
        #[serde(default = "yes")]
        keep_position: bool,
    },
    /// Places the pivot (fixed point of rotations / scales) without moving the piece.
    SetPivot {
        name: String,
        #[serde(default)]
        anchor: Option<Anchor>,
        #[serde(default)]
        at: Option<[f64; 2]>,
        #[serde(default)]
        offset: Option<[f64; 2]>,
        #[serde(default)]
        space: Space,
        #[serde(default = "yes")]
        keep_position: bool,
    },
    /// Canvas size and background (`background: null` = transparent).
    Canvas {
        #[serde(default)]
        width: Option<u32>,
        #[serde(default)]
        height: Option<u32>,
        #[serde(default)]
        background: Option<Value>,
    },
    /// Adds / changes (`"#hex"`) or removes (`null`) palette colors.
    Palette {
        set: BTreeMap<String, Option<String>>,
    },
    /// Defines a reusable symbol (or removes it if `piece` is absent).
    Symbol {
        name: String,
        #[serde(default)]
        piece: Option<Piece>,
    },
    /// Creates or replaces a whole clip.
    Clip {
        name: String,
        duration: f64,
        #[serde(default, rename = "loop")]
        looping: bool,
        #[serde(default)]
        fps: Option<f64>,
        tracks: Vec<Track>,
    },
    /// Changes an existing clip without sending its tracks again: duration, loop, fps.
    ClipProps {
        name: String,
        #[serde(default)]
        duration: Option<f64>,
        #[serde(default, rename = "loop")]
        looping: Option<bool>,
        #[serde(default)]
        fps: Option<f64>,
    },
    RemoveClip {
        name: String,
    },
    /// Creates or replaces a single track of an existing clip.
    Track {
        clip: String,
        piece: String,
        prop: Prop,
        #[serde(default)]
        ease: Ease,
        #[serde(default)]
        keys: Vec<Key>,
        #[serde(default)]
        wave: Option<Wave>,
    },
    RemoveTrack {
        clip: String,
        piece: String,
        prop: Prop,
    },
}

fn unknown_piece(scene: &Scene, name: &str) -> Error {
    let hint = if name.contains('/') {
        " (`instance/child` pieces come from a symbol: edit the symbol with the symbol operation)"
    } else {
        ""
    };
    Error::UnknownPiece {
        name: format!("{name}{hint}"),
        available: list_names(scene.piece_names().iter().map(String::as_str)),
    }
}

/// Removes the piece `name` from the tree and returns it with its former parent's name.
fn detach(
    list: &mut Vec<Piece>,
    name: &str,
    parent: Option<&str>,
) -> Option<(Piece, Option<String>, usize)> {
    if let Some(i) = list.iter().position(|p| p.name == name) {
        return Some((list.remove(i), parent.map(str::to_string), i));
    }
    for p in list.iter_mut() {
        let pname = p.name.clone();
        if let Some(found) = detach(&mut p.children, name, Some(&pname)) {
            return Some(found);
        }
    }
    None
}

fn siblings_mut<'a>(scene: &'a mut Scene, parent: Option<&str>) -> Result<&'a mut Vec<Piece>> {
    match parent {
        None => Ok(&mut scene.layers),
        Some(p) => {
            let names = list_names(scene.piece_names().iter().map(String::as_str));
            scene
                .find_mut(p)
                .map(|x| &mut x.children)
                .ok_or(Error::UnknownPiece {
                    name: p.into(),
                    available: names,
                })
        }
    }
}

fn insert_at(
    list: &mut Vec<Piece>,
    piece: Piece,
    before: Option<&str>,
    after: Option<&str>,
    index: Option<usize>,
) -> Result<()> {
    let pos = if let Some(b) = before {
        list.iter().position(|p| p.name == b).ok_or_else(|| {
            Error::InvalidOp(format!("`{b}` is not a sibling of the piece (before)"))
        })?
    } else if let Some(a) = after {
        list.iter().position(|p| p.name == a).ok_or_else(|| {
            Error::InvalidOp(format!("`{a}` is not a sibling of the piece (after)"))
        })? + 1
    } else {
        index.unwrap_or(list.len()).min(list.len())
    };
    list.insert(pos, piece);
    Ok(())
}

/// World matrices of the piece and of its parent, at rest.
fn rest_worlds(scene: &Scene, name: &str) -> Result<(Affine, Affine)> {
    let frame = eval::evaluate(scene, None, 0.0)?;
    let node = frame.find(name).ok_or_else(|| unknown_piece(scene, name))?;
    let parent_world = node
        .world
        .then_apply(&node.local.invert().unwrap_or(Affine::IDENTITY));
    Ok((node.world, parent_world))
}

/// Writes a local transform `m` into `p` (pivot kept). Returns a warning if `m` contains a
/// shear that cannot be represented.
fn set_local(p: &mut Piece, m: &Affine) -> Option<String> {
    let (_, pivot) = rest_info(p);
    let (rot, scale, shear) = m.decompose();
    let lin = Affine([m.0[0], m.0[1], m.0[2], m.0[3], 0.0, 0.0]);
    let ap = lin.apply(pivot);
    let pos = [m.0[4] - pivot[0] + ap[0], m.0[5] - pivot[1] + ap[1]];
    p.pos = if pos[0].abs() < 1e-9 && pos[1].abs() < 1e-9 {
        None
    } else {
        Some([round6(pos[0]), round6(pos[1])])
    };
    p.rot = round6(rot);
    p.scale = Scale::from_xy([round6(scale[0]), round6(scale[1])]);
    (shear > 1e-3).then(|| {
        format!("`{}`: the new parent is stretched unevenly and rotated; the piece is slightly distorted", p.name)
    })
}

fn round6(v: f64) -> f64 {
    let r = (v * 1e6).round() / 1e6;
    if r == 0.0 { 0.0 } else { r }
}

const SHAPE_KEYS: [&str; 7] = [
    "rect", "circle", "ellipse", "polygon", "polyline", "path", "use",
];

fn rename_refs(scene: &mut Scene, from: &str, to: &str) {
    let prefix = format!("{from}/");
    let fix = |n: &mut String| {
        if n == from {
            *n = to.to_string();
        } else if let Some(rest) = n.strip_prefix(&prefix) {
            *n = format!("{to}/{rest}");
        }
    };
    for c in &mut scene.clips {
        for t in &mut c.tracks {
            fix(&mut t.piece);
        }
    }
    fn walk(p: &mut Piece, f: &dyn Fn(&mut String)) {
        if let Some(c) = &mut p.clip {
            f(c);
        }
        for c in &mut p.children {
            walk(c, f);
        }
    }
    for l in &mut scene.layers {
        walk(l, &fix);
    }
}

fn apply_one(scene: &mut Scene, op: Op, warnings: &mut Vec<String>) -> Result<()> {
    match op {
        Op::Add {
            piece,
            parent,
            before,
            after,
            index,
        } => {
            let list = siblings_mut(scene, parent.as_deref())?;
            insert_at(list, piece, before.as_deref(), after.as_deref(), index)?;
        }
        Op::Set { name, props } => {
            let piece = scene
                .find(&name)
                .ok_or_else(|| unknown_piece(scene, &name))?;
            let mut v = serde_json::to_value(piece)?;
            let obj = v.as_object_mut().expect("a piece is an object");
            for k in ["name", "children"] {
                if props.contains_key(k) {
                    return Err(Error::InvalidOp(format!(
                        "set does not change `{k}`: use {}",
                        if k == "name" {
                            "rename"
                        } else {
                            "add / move / remove"
                        }
                    )));
                }
            }
            if props.keys().any(|k| SHAPE_KEYS.contains(&k.as_str())) {
                for k in SHAPE_KEYS {
                    obj.remove(k);
                }
            }
            for (k, val) in props {
                if val.is_null() {
                    obj.remove(&k);
                } else {
                    obj.insert(k, val);
                }
            }
            let new: Piece = serde_json::from_value(v)
                .map_err(|e| Error::InvalidOp(format!("set `{name}`: {e}")))?;
            *scene.find_mut(&name).expect("found above") = new;
        }
        Op::Remove { name } => {
            detach(&mut scene.layers, &name, None).ok_or_else(|| unknown_piece(scene, &name))?;
            // Names still present (expanded instances included).
            let Ok(layers) = eval::expand(scene) else {
                return Ok(());
            };
            let mut still = std::collections::HashSet::new();
            fn rec(p: &Piece, s: &mut std::collections::HashSet<String>) {
                s.insert(p.name.clone());
                for c in &p.children {
                    rec(c, s);
                }
            }
            for p in &layers {
                rec(p, &mut still);
            }
            for c in &mut scene.clips {
                let before = c.tracks.len();
                c.tracks.retain(|t| still.contains(&t.piece));
                let removed = before - c.tracks.len();
                if removed > 0 {
                    warnings.push(format!(
                        "clip {}: {removed} track(s) removed along with `{name}`",
                        c.name
                    ));
                }
            }
            fn unclip(
                p: &mut Piece,
                still: &std::collections::HashSet<String>,
                w: &mut Vec<String>,
            ) {
                if let Some(c) = &p.clip
                    && !still.contains(c)
                {
                    w.push(format!(
                        "`{}` is no longer clipped (`{c}` was removed)",
                        p.name
                    ));
                    p.clip = None;
                }
                for ch in &mut p.children {
                    unclip(ch, still, w);
                }
            }
            for l in &mut scene.layers {
                unclip(l, &still, warnings);
            }
        }
        Op::Rename { name, to } => {
            if scene.find(&to).is_some() {
                return Err(Error::InvalidOp(format!("a piece is already named `{to}`")));
            }
            let p = scene
                .find_mut(&name)
                .ok_or_else(|| Error::InvalidOp(format!("piece `{name}` not found")))?;
            p.name = to.clone();
            rename_refs(scene, &name, &to);
        }
        Op::Move {
            name,
            parent,
            to_root,
            before,
            after,
            index,
            keep_position,
        } => {
            if scene.find(&name).is_none() {
                return Err(unknown_piece(scene, &name));
            }
            if let Some(p) = &parent {
                let moving = scene.find(&name).expect("checked");
                let mut inside = false;
                fn has(p: &Piece, n: &str) -> bool {
                    p.name == n || p.children.iter().any(|c| has(c, n))
                }
                if has(moving, p) {
                    inside = true;
                }
                if inside {
                    return Err(Error::InvalidOp(format!(
                        "`{p}` is `{name}` or one of its descendants: a piece cannot contain itself"
                    )));
                }
                if scene.find(p).is_none() {
                    return Err(unknown_piece(scene, p));
                }
            }
            let (world, _) = rest_worlds(scene, &name)?;
            let (mut piece, old_parent, _) =
                detach(&mut scene.layers, &name, None).expect("checked");
            let new_parent = if to_root { None } else { parent.or(old_parent) };
            if keep_position {
                let parent_world = match &new_parent {
                    None => Affine::IDENTITY,
                    Some(p) => rest_worlds(scene, p)?.0,
                };
                if let Some(inv) = parent_world.invert() {
                    if let Some(w) = set_local(&mut piece, &inv.then_apply(&world)) {
                        warnings.push(w);
                    }
                } else {
                    warnings.push(format!(
                        "the parent of `{name}` has a zero scale: position not kept"
                    ));
                }
            }
            let list = siblings_mut(scene, new_parent.as_deref())?;
            insert_at(list, piece, before.as_deref(), after.as_deref(), index)?;
        }
        Op::SetPivot {
            name,
            anchor,
            at,
            offset,
            space,
            keep_position,
        } => {
            let piece = scene
                .find(&name)
                .ok_or_else(|| unknown_piece(scene, &name))?
                .clone();
            let (bbox, old_pivot) = rest_info(&piece);
            let (world, _) = rest_worlds(scene, &name)?;
            let mut target_local = match (anchor, at) {
                (Some(_), Some(_)) => {
                    return Err(Error::InvalidOp("give anchor or at, not both".into()));
                }
                (None, Some(p)) => match space {
                    Space::Local => p,
                    Space::Canvas => world
                        .invert()
                        .ok_or_else(|| Error::InvalidOp(format!("`{name}` has a zero scale")))?
                        .apply(p),
                },
                (a, None) => {
                    let b = bbox.ok_or_else(|| {
                        Error::InvalidOp(format!("`{name}` has no geometry: give an `at` point"))
                    })?;
                    let (x0, y0, x1, y1) = (b.min[0], b.min[1], b.max[0], b.max[1]);
                    let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
                    match a.unwrap_or(Anchor::Center) {
                        Anchor::Center => [cx, cy],
                        Anchor::Top => [cx, y0],
                        Anchor::Bottom => [cx, y1],
                        Anchor::Left => [x0, cy],
                        Anchor::Right => [x1, cy],
                        Anchor::TopLeft => [x0, y0],
                        Anchor::TopRight => [x1, y0],
                        Anchor::BottomLeft => [x0, y1],
                        Anchor::BottomRight => [x1, y1],
                    }
                }
            };
            if let Some(o) = offset {
                // The offset follows the requested frame.
                let o = match space {
                    Space::Local => o,
                    Space::Canvas => world.invert().map(|i| i.apply_vec(o)).unwrap_or(o),
                };
                target_local = [target_local[0] + o[0], target_local[1] + o[1]];
            }
            let p = scene.find_mut(&name).expect("found");
            if keep_position {
                // pos' = pos + (p - p') - A (p - p'): the local transform stays identical.
                let a = eval::local_matrix([0.0, 0.0], [0.0, 0.0], p.rot, p.scale.xy());
                let d = [
                    old_pivot[0] - target_local[0],
                    old_pivot[1] - target_local[1],
                ];
                let ad = a.apply_vec(d);
                let pos = p.pos_or_zero();
                let new_pos = [round6(pos[0] + d[0] - ad[0]), round6(pos[1] + d[1] - ad[1])];
                p.pos = if new_pos == [0.0, 0.0] {
                    None
                } else {
                    Some(new_pos)
                };
            }
            p.pivot = Some([round6(target_local[0]), round6(target_local[1])]);
        }
        Op::Canvas {
            width,
            height,
            background,
        } => {
            if let Some(w) = width {
                scene.canvas.width = w;
            }
            if let Some(h) = height {
                scene.canvas.height = h;
            }
            match background {
                None => {}
                Some(Value::Null) => scene.canvas.background = None,
                Some(Value::String(s)) => scene.canvas.background = Some(s),
                Some(other) => {
                    return Err(Error::InvalidOp(format!(
                        "background must be a color or null, got {other}"
                    )));
                }
            }
        }
        Op::Palette { set } => {
            for (k, v) in set {
                match v {
                    Some(c) => {
                        scene.palette.insert(k, c);
                    }
                    None => {
                        scene.palette.remove(&k);
                    }
                }
            }
        }
        Op::Symbol { name, piece } => match piece {
            Some(p) => {
                scene.symbols.insert(name, p);
            }
            None => {
                scene
                    .symbols
                    .remove(&name)
                    .ok_or_else(|| Error::UnknownSymbol {
                        name: name.clone(),
                        available: list_names(scene.symbols.keys().map(String::as_str)),
                    })?;
            }
        },
        Op::Clip {
            name,
            duration,
            looping,
            fps,
            tracks,
        } => {
            let clip = Clip {
                name: name.clone(),
                duration,
                looping,
                fps,
                tracks,
            };
            match scene.clips.iter_mut().find(|c| c.name == name) {
                Some(c) => *c = clip,
                None => scene.clips.push(clip),
            }
        }
        Op::ClipProps {
            name,
            duration,
            looping,
            fps,
        } => {
            let names = list_names(scene.clips.iter().map(|c| c.name.as_str()));
            let c = scene
                .clips
                .iter_mut()
                .find(|c| c.name == name)
                .ok_or(Error::UnknownClip {
                    name: name.clone(),
                    available: names,
                })?;
            if let Some(d) = duration {
                c.duration = d;
            }
            if let Some(l) = looping {
                c.looping = l;
            }
            if let Some(f) = fps {
                c.fps = Some(f);
            }
        }
        Op::RemoveClip { name } => {
            let before = scene.clips.len();
            scene.clips.retain(|c| c.name != name);
            if scene.clips.len() == before {
                return Err(scene.clip(&name).expect_err("missing"));
            }
        }
        Op::Track {
            clip,
            piece,
            prop,
            ease,
            keys,
            wave,
        } => {
            scene.clip(&clip)?;
            let c = scene
                .clips
                .iter_mut()
                .find(|c| c.name == clip)
                .expect("checked");
            let track = Track {
                piece: piece.clone(),
                prop,
                ease,
                keys,
                wave,
            };
            match c
                .tracks
                .iter_mut()
                .find(|t| t.piece == piece && t.prop == prop)
            {
                Some(t) => *t = track,
                None => c.tracks.push(track),
            }
        }
        Op::RemoveTrack { clip, piece, prop } => {
            scene.clip(&clip)?;
            let c = scene
                .clips
                .iter_mut()
                .find(|c| c.name == clip)
                .expect("checked");
            let before = c.tracks.len();
            c.tracks.retain(|t| !(t.piece == piece && t.prop == prop));
            if c.tracks.len() == before {
                return Err(Error::InvalidOp(format!(
                    "clip {clip}: no track {piece}.{}",
                    prop.name()
                )));
            }
        }
    }
    Ok(())
}

/// Applies a batch of operations, all or nothing, and validates the result. Returns the
/// warnings.
pub fn apply(scene: &mut Scene, ops: Vec<Op>) -> Result<Vec<String>> {
    let mut work = scene.clone();
    let mut warnings = Vec::new();
    for (i, op) in ops.into_iter().enumerate() {
        apply_one(&mut work, op, &mut warnings).map_err(|e| match e {
            Error::Invalid(v) => Error::Invalid(
                v.into_iter()
                    .map(|m| format!("operation {}: {m}", i + 1))
                    .collect(),
            ),
            other => Error::InvalidOp(format!(
                "operation {}: {}",
                i + 1,
                other.to_string().trim_start_matches("invalid operation: ")
            )),
        })?;
    }
    warnings.extend(validate::validate(&work)?);
    *scene = work;
    Ok(warnings)
}

/// Reads a JSON batch of operations (an array, or an object `{"ops": [...]}`).
pub fn parse_ops(text: &str) -> Result<Vec<Op>> {
    let v: Value = serde_json::from_str(text)?;
    let arr = match v {
        Value::Object(mut o) if o.contains_key("ops") => o.remove("ops").unwrap_or(Value::Null),
        other => other,
    };
    Ok(serde_json::from_value(arr)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn base() -> Scene {
        Scene::from_json(r##"{"canvas": {"width": 100, "height": 100}, "layers": [
            {"name": "body", "rect": {"x": 40, "y": 40, "w": 20, "h": 30}},
            {"name": "arm", "rect": {"x": 60, "y": 40, "w": 20, "h": 6}}],
            "clips": [{"name": "c", "duration": 1, "tracks": [{"piece": "arm", "prop": "rot", "keys": [[0, 0], [1, 20]]}]}]}"##).unwrap()
    }

    fn ops(v: Value) -> Vec<Op> {
        serde_json::from_value(v).unwrap()
    }

    fn center(s: &Scene, name: &str) -> [f64; 2] {
        eval::evaluate(s, None, 0.0)
            .unwrap()
            .find(name)
            .unwrap()
            .own_bounds()
            .unwrap()
            .center()
    }

    #[test]
    fn pivot_and_reparent_keep_positions() {
        let mut s = base();
        apply(
            &mut s,
            ops(json!([
                {"op": "set", "name": "body", "props": {"rot": 30}},
                {"op": "set_pivot", "name": "arm", "anchor": "left"},
                {"op": "set_pivot", "name": "body", "at": [50, 40]}
            ])),
        )
        .unwrap();
        let before = (center(&s, "arm"), center(&s, "body"));
        apply(
            &mut s,
            ops(json!([{"op": "move", "name": "arm", "parent": "body"}])),
        )
        .unwrap();
        let after = (center(&s, "arm"), center(&s, "body"));
        for (a, b) in [(before.0, after.0), (before.1, after.1)] {
            assert!(
                (a[0] - b[0]).abs() < 1e-6 && (a[1] - b[1]).abs() < 1e-6,
                "{a:?} {b:?}"
            );
        }
        assert_eq!(s.find("body").unwrap().children[0].name, "arm");
    }

    #[test]
    fn batches_are_all_or_nothing() {
        let mut s = base();
        let err = apply(
            &mut s,
            ops(json!([
                {"op": "set", "name": "body", "props": {"fill": "#f00"}},
                {"op": "set", "name": "nope", "props": {"fill": "#f00"}}
            ])),
        )
        .unwrap_err();
        assert!(err.to_string().contains("operation 2"), "{err}");
        assert!(s.find("body").unwrap().fill.is_none());
    }

    #[test]
    fn rename_follows_tracks_and_remove_drops_them() {
        let mut s = base();
        apply(
            &mut s,
            ops(json!([{"op": "rename", "name": "arm", "to": "arm_r"}])),
        )
        .unwrap();
        assert_eq!(s.clips[0].tracks[0].piece, "arm_r");
        let w = apply(&mut s, ops(json!([{"op": "remove", "name": "arm_r"}]))).unwrap();
        assert!(s.clips[0].tracks.is_empty());
        assert!(w.iter().any(|w| w.contains("removed")), "{w:?}");
    }

    #[test]
    fn set_replaces_the_shape() {
        let mut s = base();
        apply(&mut s, ops(json!([{"op": "set", "name": "body", "props": {"circle": {"c": [50, 50], "r": 5}}}]))).unwrap();
        assert_eq!(s.find("body").unwrap().kind(), "circle");
    }

    #[test]
    fn track_op_upserts() {
        let mut s = base();
        apply(&mut s, ops(json!([{"op": "track", "clip": "c", "piece": "arm", "prop": "rot", "keys": [[0, 0], [1, 45]]}]))).unwrap();
        assert_eq!(s.clips[0].tracks.len(), 1);
        assert_eq!(s.clips[0].tracks[0].keys[1].v, json!(45));
    }
}
