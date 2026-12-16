//! Strict scene validation: anything that would prevent a correct render is an error.
//! Editing operations are refused (all or nothing) if the resulting scene is invalid.

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::anim::{self, Sampled};
use crate::color;
use crate::error::{Error, Result, list_names};
use crate::eval;
use crate::path;
use crate::scene::{Paint, Piece, Prop, Scene};

pub const MAX_CANVAS: u32 = 8192;

fn check_name(name: &str, what: &str, errs: &mut Vec<String>) {
    if name.trim().is_empty() {
        errs.push(format!("{what} without a name"));
    } else if name.contains('/')
        || name.contains('~')
        || name.contains('"')
        || name.contains('<')
        || name.contains('&')
    {
        errs.push(format!(
            "{what} `{name}`: the characters / ~ \" < & are reserved"
        ));
    }
}

fn check_num(v: f64, what: &str, errs: &mut Vec<String>) {
    if !v.is_finite() {
        errs.push(format!("{what}: invalid number"));
    }
}

fn check_paint(p: &Paint, palette: &BTreeMap<String, String>, what: &str, errs: &mut Vec<String>) {
    let (colors, stops): (Vec<&str>, &[crate::scene::Stop]) = match p {
        Paint::Color(c) => (vec![c.as_str()], &[]),
        Paint::Linear(l) => (l.stops.iter().map(|s| s.color.as_str()).collect(), &l.stops),
        Paint::Radial(r) => {
            if r.r <= 0.0 {
                errs.push(format!("{what}: gradient radius ≤ 0"));
            }
            (r.stops.iter().map(|s| s.color.as_str()).collect(), &r.stops)
        }
    };
    if !matches!(p, Paint::Color(_)) && stops.is_empty() {
        errs.push(format!("{what}: gradient without stops"));
    }
    for c in colors {
        if let Err(e) = color::parse(c, palette) {
            errs.push(format!("{what}: {e}"));
        }
    }
    for s in stops {
        if !(0.0..=1.0).contains(&s.at) {
            errs.push(format!("{what}: stop position {} outside [0, 1]", s.at));
        }
    }
}

fn check_piece(p: &Piece, scene: &Scene, errs: &mut Vec<String>, in_symbol: bool) {
    let who = format!("piece `{}`", p.name);
    check_name(&p.name, "piece", errs);
    if p.shape_count() > 1 {
        errs.push(format!(
            "{who}: only one shape per piece (rect, circle, ellipse, polygon, polyline, path or use); make the others children"
        ));
    }
    for (v, w) in [(p.rot, "rot"), (p.opacity, "opacity")] {
        check_num(v, &format!("{who}.{w}"), errs);
    }
    if !(0.0..=1.0).contains(&p.opacity) {
        errs.push(format!("{who}: opacity {} outside [0, 1]", p.opacity));
    }
    if let Some(r) = &p.rect
        && (r.w < 0.0 || r.h < 0.0 || r.r < 0.0)
    {
        errs.push(format!("{who}: rect with a negative w, h or r"));
    }
    if let Some(c) = &p.circle
        && c.r < 0.0
    {
        errs.push(format!("{who}: negative radius"));
    }
    if let Some(e) = &p.ellipse
        && (e.r[0] < 0.0 || e.r[1] < 0.0)
    {
        errs.push(format!("{who}: negative radius"));
    }
    if let Some(pts) = &p.polygon
        && pts.len() < 3
    {
        errs.push(format!("{who}: a polygon needs at least 3 points"));
    }
    if let Some(pts) = &p.polyline
        && pts.len() < 2
    {
        errs.push(format!("{who}: a polyline needs at least 2 points"));
    }
    if let Some(d) = &p.path
        && let Err(e) = path::parse(d)
    {
        errs.push(format!("{who}: {e}"));
    }
    if let Some(s) = &p.use_symbol
        && !scene.symbols.contains_key(s)
    {
        errs.push(format!(
            "{who}: unknown symbol `{s}`. Symbols: {}",
            list_names(scene.symbols.keys().map(String::as_str))
        ));
    }
    if let Some(f) = &p.fill {
        check_paint(f, &scene.palette, &format!("{who}.fill"), errs);
    }
    if let Some(s) = &p.stroke {
        check_paint(&s.color, &scene.palette, &format!("{who}.stroke"), errs);
        if s.width < 0.0 || !s.width.is_finite() {
            errs.push(format!("{who}: invalid stroke width"));
        }
    }
    if let Some(b) = p.blur
        && (b < 0.0 || !b.is_finite())
    {
        errs.push(format!("{who}: blur must be ≥ 0"));
    }
    let _ = in_symbol;
    for c in &p.children {
        check_piece(c, scene, errs, in_symbol);
    }
}

/// Validates the scene. Returns minor warnings, or every error at once.
pub fn validate(scene: &Scene) -> Result<Vec<String>> {
    let mut errs = Vec::new();
    let mut warns = Vec::new();
    let c = &scene.canvas;
    if c.width == 0 || c.height == 0 || c.width > MAX_CANVAS || c.height > MAX_CANVAS {
        errs.push(format!(
            "canvas {}×{}: each side must be between 1 and {MAX_CANVAS}",
            c.width, c.height
        ));
    }
    if let Some(bg) = &c.background
        && let Err(e) = color::parse(bg, &scene.palette)
    {
        errs.push(format!("canvas background: {e}"));
    }
    for (k, v) in &scene.palette {
        check_name(k, "palette entry", &mut errs);
        if let Err(e) = color::parse_literal(v) {
            errs.push(format!("palette `{k}`: {e}"));
        }
    }
    for (k, s) in &scene.symbols {
        check_name(k, "symbol", &mut errs);
        check_piece(s, scene, &mut errs, true);
    }
    for l in &scene.layers {
        check_piece(l, scene, &mut errs, false);
    }
    // Unique names, expanded instances included.
    let expanded = match eval::expand(scene) {
        Ok(e) => e,
        Err(e) => {
            errs.push(e.to_string());
            return Err(Error::Invalid(errs));
        }
    };
    let mut pieces: HashMap<String, &Piece> = HashMap::new();
    let mut dups = HashSet::new();
    fn collect<'a>(p: &'a Piece, map: &mut HashMap<String, &'a Piece>, dups: &mut HashSet<String>) {
        if map.insert(p.name.clone(), p).is_some() {
            dups.insert(p.name.clone());
        }
        for c in &p.children {
            collect(c, map, dups);
        }
    }
    for l in &expanded {
        collect(l, &mut pieces, &mut dups);
    }
    for d in &dups {
        errs.push(format!(
            "the name `{d}` is used by several pieces; each piece must have a unique name"
        ));
    }
    // Clipping references.
    for p in pieces.values() {
        if let Some(cn) = &p.clip {
            match pieces.get(cn) {
                None => errs.push(format!(
                    "piece `{}`: clip `{cn}` does not match any piece",
                    p.name
                )),
                Some(t) if t.shape_count() == 0 => errs.push(format!(
                    "piece `{}`: the clipping piece `{cn}` has no shape",
                    p.name
                )),
                _ => {}
            }
        }
    }
    // Clips.
    let names = || list_names(pieces.keys().map(String::as_str));
    let mut clip_names = HashSet::new();
    for clip in &scene.clips {
        let cw = format!("clip `{}`", clip.name);
        check_name(&clip.name, "clip", &mut errs);
        if !clip_names.insert(clip.name.clone()) {
            errs.push(format!("{cw} defined twice"));
        }
        if !(clip.duration > 0.0 && clip.duration.is_finite()) {
            errs.push(format!("{cw}: duration must be > 0"));
        }
        if let Some(f) = clip.fps
            && !(f > 0.0 && f <= 120.0)
        {
            errs.push(format!("{cw}: fps must be above 0 and at most 120"));
        }
        let mut seen = HashSet::new();
        for tr in &clip.tracks {
            let tw = format!("{cw}, track {}.{}", tr.piece, tr.prop.name());
            let Some(piece) = pieces.get(&tr.piece) else {
                errs.push(format!("{tw}: unknown piece. Pieces: {}", names()));
                continue;
            };
            if !seen.insert((tr.piece.clone(), tr.prop)) {
                errs.push(format!(
                    "{tw}: two tracks animate the same property; merge their keys"
                ));
            }
            match (&tr.wave, tr.keys.is_empty()) {
                (Some(_), false) => errs.push(format!("{tw}: give either keys or wave, not both")),
                (None, true) => errs.push(format!("{tw}: neither keys nor wave")),
                _ => {}
            }
            if tr.wave.is_some() && !matches!(tr.prop.kind(), crate::scene::ValueKind::Number) {
                errs.push(format!("{tw}: wave only applies to numeric properties"));
            }
            if let Some(w) = &tr.wave
                && let Some(p) = w.period
                && p <= 0.0
            {
                errs.push(format!("{tw}: period ≤ 0"));
            }
            if let Some(w) = &tr.wave
                && tr.prop == Prop::Opacity
            {
                let c = w.center.unwrap_or(1.0);
                if c - w.amp.abs() < -1e-9 || c + w.amp.abs() > 1.0 + 1e-9 {
                    errs.push(format!(
                        "{tw}: opacity oscillates between {} and {}, outside [0, 1] (adjust center and amp; it multiplies the rest opacity)",
                        c - w.amp.abs(),
                        c + w.amp.abs()
                    ));
                }
            }
            match tr.prop {
                Prop::StrokeColor | Prop::StrokeWidth if piece.stroke.is_none() => errs.push(
                    format!("{tw}: the piece has no stroke to animate; give it one"),
                ),
                Prop::Path if piece.path.is_none() => {
                    errs.push(format!("{tw}: only a `path` piece can be morphed"))
                }
                _ => {}
            }
            let mut prev = f64::NEG_INFINITY;
            let mut first_path: Option<path::PathData> = match (&tr.prop, &piece.path) {
                (Prop::Path, Some(d)) => path::parse(d).ok(),
                _ => None,
            };
            for k in &tr.keys {
                if !(k.t >= 0.0 && k.t.is_finite()) {
                    errs.push(format!("{tw}: invalid key time {}", k.t));
                }
                if k.t < prev {
                    errs.push(format!(
                        "{tw}: keys not sorted by time ({} after {prev})",
                        k.t
                    ));
                }
                prev = k.t;
                if k.t > clip.duration + 1e-9 {
                    warns.push(format!(
                        "{tw}: key at t={} is past the duration {} (ignored on export)",
                        k.t, clip.duration
                    ));
                }
                match anim::key_value(tr.prop, &k.v, &scene.palette) {
                    Err(e) => errs.push(format!("{tw}: {e}")),
                    Ok(Sampled::Path(pd)) => {
                        if let Some(f) = &first_path {
                            if let Err(e) = f.compatible(&pd) {
                                errs.push(format!("{tw}: key t={}: {e}", k.t));
                            }
                        } else {
                            first_path = Some(pd);
                        }
                    }
                    Ok(Sampled::Num(v))
                        if tr.prop == Prop::Opacity && !(0.0..=1.0).contains(&v) =>
                    {
                        errs.push(format!("{tw}: opacity {v} outside [0, 1]"))
                    }
                    Ok(_) => {}
                }
            }
        }
    }
    if errs.is_empty() {
        Ok(warns)
    } else {
        Err(Error::Invalid(errs))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn errors(text: &str) -> String {
        match validate(&Scene::from_json(text).unwrap()) {
            Ok(_) => String::new(),
            Err(e) => e.to_string(),
        }
    }

    #[test]
    fn reports_common_mistakes_at_once() {
        let e = errors(
            r##"{"canvas": {"width": 64, "height": 64}, "layers": [
            {"name": "a", "circle": {"c": [1, 1], "r": 2}, "rect": {"x": 0, "y": 0, "w": 1, "h": 1}},
            {"name": "a", "path": "L 3 3", "fill": "$missing"}],
            "clips": [{"name": "c", "duration": 1, "tracks": [
              {"piece": "zz", "prop": "rot", "keys": [[0, 0]]},
              {"piece": "a", "prop": "rot", "keys": [[0.5, 0], [0.2, "x"]]}]}]}"##,
        );
        for needle in [
            "only one shape",
            "several pieces",
            "start with M",
            "$missing",
            "unknown piece",
            "not sorted",
            "expects a number",
        ] {
            assert!(e.contains(needle), "missing `{needle}` in:\n{e}");
        }
    }

    #[test]
    fn path_morph_needs_same_structure() {
        let e = errors(
            r##"{"canvas": {"width": 64, "height": 64}, "layers": [{"name": "cape", "path": "M0 0 L10 0 L5 10 Z"}],
            "clips": [{"name": "c", "duration": 1, "tracks": [{"piece": "cape", "prop": "path", "keys": [[0, "M0 0 L10 0 L5 10 Z"], [1, "M0 0 L10 0 Z"]]}]}]}"##,
        );
        assert!(e.contains("different structures"), "{e}");
    }
}
