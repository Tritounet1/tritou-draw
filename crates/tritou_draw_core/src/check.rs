//! Quality checks, beyond validation: pieces that leave the canvas (at rest or during a
//! clip), inconsistent pivots, loops that do not close, empty groups…

use serde::Serialize;

use crate::anim;
use crate::error::Result;
use crate::eval::{self, Frame, Node};
use crate::geom::{Rect, fmt_num};
use crate::scene::{Prop, Scene};
use crate::validate;

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Issue {
    /// Stable code: out_of_canvas, outside_canvas, pivot_far, pivot_auto, loop_open,
    /// wave_period, empty_group, invisible, key_after_end, static_track.
    pub code: &'static str,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub piece: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clip: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub t: Option<f64>,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct CheckReport {
    pub ok: bool,
    pub errors: Vec<String>,
    pub warnings: Vec<Issue>,
}

fn issue(
    code: &'static str,
    message: String,
    piece: Option<&str>,
    clip: Option<&str>,
    t: Option<f64>,
) -> Issue {
    Issue {
        code,
        message,
        piece: piece.map(str::to_string),
        clip: clip.map(str::to_string),
        t: t.map(|t| (t * 1000.0).round() / 1000.0),
    }
}

/// How far a rectangle overflows the canvas: (left, top, right, bottom) in pixels.
fn overflow(b: &Rect, w: f64, h: f64) -> [f64; 4] {
    [
        (-b.min[0]).max(0.0),
        (-b.min[1]).max(0.0),
        (b.max[0] - w).max(0.0),
        (b.max[1] - h).max(0.0),
    ]
}

fn describe_overflow(o: [f64; 4]) -> String {
    let names = ["on the left", "at the top", "on the right", "at the bottom"];
    let parts: Vec<String> = o
        .iter()
        .zip(names)
        .filter(|(v, _)| **v > 0.5)
        .map(|(v, n)| format!("{} px {n}", fmt_num(v.round())))
        .collect();
    parts.join(", ")
}

fn fully_outside(b: &Rect, w: f64, h: f64) -> bool {
    b.max[0] <= 0.0 || b.max[1] <= 0.0 || b.min[0] >= w || b.min[1] >= h
}

/// Visible pieces that have a shape, with their canvas bounds (visibility is inherited).
fn visible_shapes(frame: &Frame) -> Vec<(String, Rect)> {
    fn rec(n: &Node, out: &mut Vec<(String, Rect)>) {
        if !n.visible || n.opacity <= 0.0 {
            return;
        }
        // A clipped piece (and everything in it) cannot extend past its clipping piece, which is
        // checked on its own.
        if n.clip.is_some() {
            return;
        }
        if let Some(b) = n.own_bounds() {
            out.push((n.name.clone(), b));
        }
        for c in &n.children {
            rec(c, out);
        }
    }
    let mut out = Vec::new();
    for r in &frame.roots {
        rec(r, &mut out);
    }
    out
}

/// Checks the scene (every clip if `clip` is absent).
pub fn check(scene: &Scene, clip: Option<&str>, samples: usize) -> Result<CheckReport> {
    let mut rep = CheckReport::default();
    let soft = match validate::validate(scene) {
        Ok(w) => w,
        Err(crate::Error::Invalid(errs)) => {
            rep.errors = errs;
            return Ok(rep);
        }
        Err(e) => return Err(e),
    };
    for w in soft {
        rep.warnings
            .push(issue("key_after_end", w, None, None, None));
    }
    let (w, h) = (scene.canvas.width as f64, scene.canvas.height as f64);
    let rest = eval::evaluate(scene, None, 0.0)?;
    let rest_shapes = visible_shapes(&rest);
    let mut outside_at_rest = std::collections::HashSet::new();
    for (name, b) in &rest_shapes {
        if fully_outside(b, w, h) {
            rep.warnings.push(issue(
                "outside_canvas",
                format!("`{name}` is entirely outside the canvas at rest"),
                Some(name),
                None,
                None,
            ));
            outside_at_rest.insert(name.clone());
        } else {
            let o = overflow(b, w, h);
            if o.iter().any(|v| *v > 0.5) {
                rep.warnings.push(issue(
                    "out_of_canvas",
                    format!(
                        "`{name}` extends past the canvas at rest ({})",
                        describe_overflow(o)
                    ),
                    Some(name),
                    None,
                    None,
                ));
                outside_at_rest.insert(name.clone());
            }
        }
    }
    // Empty groups and invisible pieces.
    rest.walk(&mut |n, _| {
        if n.shape.is_none() && n.children.is_empty() {
            rep.warnings.push(issue(
                "empty_group",
                format!("`{}` has no shape and no children", n.name),
                Some(&n.name),
                None,
                None,
            ));
        }
    });
    let clips: Vec<&crate::scene::Clip> = match clip {
        Some(c) => vec![scene.clip(c)?],
        None => scene.clips.iter().collect(),
    };
    for c in clips {
        check_clip(scene, c, samples.max(2), &rest, &outside_at_rest, &mut rep)?;
    }
    rep.ok = rep.errors.is_empty();
    Ok(rep)
}

fn check_clip(
    scene: &Scene,
    clip: &crate::scene::Clip,
    samples: usize,
    rest: &Frame,
    outside_at_rest: &std::collections::HashSet<String>,
    rep: &mut CheckReport,
) -> Result<()> {
    let cn = Some(clip.name.as_str());
    let (w, h) = (scene.canvas.width as f64, scene.canvas.height as f64);
    // Overflows during the clip (worst instant per piece).
    let mut worst: std::collections::BTreeMap<String, (f64, [f64; 4])> = Default::default();
    // Regular instants + key instants (where the extremes often are).
    let mut times: Vec<f64> = (0..=samples)
        .map(|i| clip.duration * i as f64 / samples as f64)
        .collect();
    times.extend(
        clip.tracks
            .iter()
            .flat_map(|t| t.keys.iter().map(|k| k.t))
            .filter(|t| *t <= clip.duration),
    );
    times.sort_by(f64::total_cmp);
    times.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
    for t in times {
        let f = eval::evaluate(scene, Some(&clip.name), t)?;
        for (name, b) in visible_shapes(&f) {
            if outside_at_rest.contains(&name) {
                continue;
            }
            let o = overflow(&b, w, h);
            let total: f64 = o.iter().sum();
            if total > 0.5
                && worst
                    .get(&name)
                    .is_none_or(|(_, prev)| total > prev.iter().sum())
            {
                worst.insert(name, (t, o));
            }
        }
    }
    for (name, (t, o)) in worst {
        rep.warnings.push(issue(
            "out_of_canvas",
            format!(
                "clip {}: `{name}` leaves the canvas around t={}s ({})",
                clip.name,
                fmt_num(t),
                describe_overflow(o)
            ),
            Some(&name),
            cn,
            Some(t),
        ));
    }
    for tr in &clip.tracks {
        let who = format!("clip {}: {}.{}", clip.name, tr.piece, tr.prop.name());
        // Loop that does not close (unless the piece is invisible at both ends: the jump cannot
        // be seen, as with particles that respawn).
        let hidden_at_ends = clip.tracks.iter().any(|o| {
            o.piece == tr.piece
                && o.prop == Prop::Opacity
                && [0.0, clip.duration].iter().all(|t| {
                    anim::sample(o, clip, *t, &scene.palette)
                        .ok()
                        .and_then(|v| v.as_num())
                        .is_some_and(|v| v.abs() < 1e-3)
                })
        });
        if clip.looping && !hidden_at_ends {
            let a = anim::sample(tr, clip, 0.0, &scene.palette).ok();
            let b = anim::sample(tr, clip, clip.duration, &scene.palette).ok();
            if let (Some(a), Some(b)) = (a, b)
                && loop_gap(tr.prop, &a, &b) > 1e-3
            {
                let vals = match (a.as_num(), b.as_num()) {
                    (Some(x), Some(y)) => {
                        format!(" ({} at the start, {} at the end)", fmt_num(x), fmt_num(y))
                    }
                    _ => String::new(),
                };
                rep.warnings.push(issue(
                    "loop_open",
                    format!("{who}: the loop does not close{vals}; the piece jumps on every loop. End with the t=0 value at t={}", fmt_num(clip.duration)),
                    Some(&tr.piece),
                    cn,
                    None,
                ));
            }
            if let Some(wv) = &tr.wave
                && let Some(p) = wv.period
            {
                let ratio = clip.duration / p;
                if (ratio - ratio.round()).abs() > 1e-3 {
                    rep.warnings.push(issue(
                        "wave_period",
                        format!("{who}: the period {} does not divide the duration {}: the loop does not close", fmt_num(p), fmt_num(clip.duration)),
                        Some(&tr.piece),
                        cn,
                        None,
                    ));
                }
            }
        }
        // Track that does not move.
        if tr.wave.as_ref().is_some_and(|w| w.amp == 0.0)
            || (tr.wave.is_none()
                && tr.keys.len() > 1
                && tr.keys.windows(2).all(|k| k[0].v == k[1].v))
        {
            rep.warnings.push(issue(
                "static_track",
                format!("{who}: the value never changes"),
                Some(&tr.piece),
                cn,
                None,
            ));
        }
        // Inconsistent pivot for a rotation or a scale.
        if matches!(tr.prop, Prop::Rot | Prop::Scale | Prop::Sx | Prop::Sy)
            && let Some(n) = rest.find(&tr.piece)
            && let Some(b) = n.bounds()
        {
            let p = n.world_pivot();
            let size = b.width().max(b.height()).max(1.0);
            let dx = (b.min[0] - p[0]).max(p[0] - b.max[0]).max(0.0);
            let dy = (b.min[1] - p[1]).max(p[1] - b.max[1]).max(0.0);
            let dist = (dx * dx + dy * dy).sqrt();
            if dist > 0.5 * size {
                rep.warnings.push(issue(
                    "pivot_far",
                    format!(
                        "{who}: the pivot ({}, {}) is {} px away from the piece (size {}): it will sweep a wide arc. Check set_pivot",
                        fmt_num(p[0]), fmt_num(p[1]), fmt_num(dist.round()), fmt_num(size.round())
                    ),
                    Some(&tr.piece),
                    cn,
                    None,
                ));
            } else if n.pivot_auto && tr.prop == Prop::Rot {
                rep.warnings.push(issue(
                    "pivot_auto",
                    format!(
                        "{who}: rotation around the automatic pivot (center of the piece, ({}, {})). For a limb, a cape or a door, place the pivot at the attachment point (set_pivot)",
                        fmt_num(p[0]), fmt_num(p[1])
                    ),
                    Some(&tr.piece),
                    cn,
                    None,
                ));
            }
        }
    }
    Ok(())
}

/// Visible gap between the start and the end of a loop: for a rotation, full turns bring the
/// piece back to the same pose.
fn loop_gap(prop: Prop, a: &anim::Sampled, b: &anim::Sampled) -> f64 {
    let d = a.distance(b);
    if prop == Prop::Rot {
        let turn = d.rem_euclid(360.0);
        turn.min(360.0 - turn)
    } else {
        d
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_overflow_open_loops_and_far_pivots() {
        let s = Scene::from_json(
            r##"{"canvas": {"width": 100, "height": 100}, "layers": [
            {"name": "a", "rect": {"x": 90, "y": 10, "w": 20, "h": 10}},
            {"name": "b", "rect": {"x": 40, "y": 40, "w": 10, "h": 10}, "pivot": [0, 0]},
            {"name": "c", "rect": {"x": 10, "y": 80, "w": 10, "h": 10}}],
            "clips": [{"name": "idle", "duration": 1, "loop": true, "tracks": [
              {"piece": "b", "prop": "rot", "keys": [[0, 0], [1, 10]]},
              {"piece": "c", "prop": "y", "keys": [[0, 0], [0.5, 30], [1, 0]]}]}]}"##,
        )
        .unwrap();
        let r = check(&s, None, 24).unwrap();
        let codes: Vec<&str> = r.warnings.iter().map(|w| w.code).collect();
        assert!(r.ok);
        for c in ["out_of_canvas", "loop_open", "pivot_far"] {
            assert!(codes.contains(&c), "{c} missing from {codes:?}");
        }
        assert!(
            r.warnings
                .iter()
                .any(|w| w.piece.as_deref() == Some("c") && w.t == Some(0.5)),
            "{:?}",
            r.warnings
        );
    }

    #[test]
    fn full_turns_close_the_loop() {
        let open = |prop: &str, from: f64, to: f64| {
            let s = Scene::from_json(&format!(
                r##"{{"canvas": {{"width": 900, "height": 100}}, "layers": [
                {{"name": "a", "rect": {{"x": 10, "y": 40, "w": 10, "h": 10}}}}],
                "clips": [{{"name": "c", "duration": 1, "loop": true, "tracks": [
                  {{"piece": "a", "prop": "{prop}", "keys": [[0, {from}], [1, {to}]]}}]}}]}}"##
            ))
            .unwrap();
            let r = check(&s, None, 8).unwrap();
            r.warnings.iter().any(|w| w.code == "loop_open")
        };
        for (from, to) in [(0.0, 360.0), (0.0, 720.0), (0.0, -360.0), (45.0, 405.0)] {
            assert!(!open("rot", from, to), "rot {from} -> {to}");
        }
        for (from, to) in [(0.0, 350.0), (0.0, 180.0), (10.0, 360.0)] {
            assert!(open("rot", from, to), "rot {from} -> {to}");
        }
        assert!(open("x", 0.0, 360.0), "360 px is not a turn");
    }
}
