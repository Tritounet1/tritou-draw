//! Evaluates a scene at a given instant: symbol instantiation, automatic pivots, clip
//! tracks, world transforms and bounds.

use std::collections::{BTreeMap, HashMap};

use crate::anim::{self, Sampled};
use crate::color::{self, Rgba};
use crate::error::{Error, Result, list_names};
use crate::geom::{Affine, Rect, fmt_num};
use crate::path::{self, PathData};
use crate::scene::{Cap, Join, Paint, Piece, Prop, Scene, Stroke};

/// Maximum nesting depth of symbols (guards against cycles).
const MAX_SYMBOL_DEPTH: usize = 12;

/// Resolved paint (palette applied, stop opacity included).
#[derive(Clone, Debug, PartialEq)]
pub enum RPaint {
    None,
    Color(Rgba),
    Linear {
        from: [f64; 2],
        to: [f64; 2],
        stops: Vec<(f64, Rgba)>,
    },
    Radial {
        c: [f64; 2],
        r: f64,
        focal: Option<[f64; 2]>,
        stops: Vec<(f64, Rgba)>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct RStroke {
    pub paint: RPaint,
    pub width: f64,
    pub join: Join,
    pub cap: Cap,
    pub dash: Vec<f64>,
    pub opacity: f64,
    pub behind: bool,
}

/// Evaluated node.
#[derive(Clone, Debug)]
pub struct Node {
    pub name: String,
    /// Geometry of the piece's own shape, in local coordinates.
    pub shape: Option<PathData>,
    /// `true` if the shape is open (polyline): no default fill expected.
    pub fill: Option<RPaint>,
    pub stroke: Option<RStroke>,
    /// Effective (inherited) stroke width, for the bounds.
    pub stroke_width_eff: f64,
    pub local: Affine,
    pub world: Affine,
    pub pivot: [f64; 2],
    pub pivot_auto: bool,
    pub opacity: f64,
    pub visible: bool,
    pub clip: Option<String>,
    pub blur: Option<f64>,
    pub children: Vec<Node>,
}

impl Node {
    pub fn walk<'a>(&'a self, f: &mut dyn FnMut(&'a Node, usize)) {
        fn rec<'a>(n: &'a Node, d: usize, f: &mut dyn FnMut(&'a Node, usize)) {
            f(n, d);
            for c in &n.children {
                rec(c, d + 1, f);
            }
        }
        rec(self, 0, f);
    }

    /// Bounds of the piece's own shape in canvas coordinates (stroke included).
    pub fn own_bounds(&self) -> Option<Rect> {
        let p = self.shape.as_ref()?.to_skia()?;
        let w = self.world.0;
        let ts = resvg::tiny_skia::Transform::from_row(
            w[0] as f32,
            w[1] as f32,
            w[2] as f32,
            w[3] as f32,
            w[4] as f32,
            w[5] as f32,
        );
        let b = p.transform(ts)?.compute_tight_bounds()?;
        let r = Rect {
            min: [b.left() as f64, b.top() as f64],
            max: [b.right() as f64, b.bottom() as f64],
        };
        Some(r.inflate(self.stroke_width_eff * self.world.mean_scale() / 2.0))
    }

    /// Bounds of the piece and its visible children, in canvas coordinates.
    pub fn bounds(&self) -> Option<Rect> {
        let mut r = self.own_bounds();
        for c in &self.children {
            if c.visible {
                r = Rect::union(r, c.bounds());
            }
        }
        r
    }

    pub fn world_pivot(&self) -> [f64; 2] {
        // local · pivot = pos + pivot, so world · pivot is the fixed point in canvas coordinates.
        self.world.apply(self.pivot)
    }
}

/// Scene evaluated at a given instant.
#[derive(Clone, Debug)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub background: Option<Rgba>,
    pub roots: Vec<Node>,
    pub time: f64,
    pub clip: Option<String>,
}

impl Frame {
    pub fn walk<'a>(&'a self, f: &mut dyn FnMut(&'a Node, usize)) {
        for r in &self.roots {
            r.walk(f);
        }
    }

    pub fn find(&self, name: &str) -> Option<&Node> {
        let mut found = None;
        self.walk(&mut |n, _| {
            if found.is_none() && n.name == name {
                found = Some(n);
            }
        });
        found
    }
}

// ---------------------------------------------------------------------------------------
// Symbol instantiation
// ---------------------------------------------------------------------------------------

fn prefix_names(p: &mut Piece, prefix: &str, internal: &[String]) {
    p.name = format!("{prefix}/{}", p.name);
    if let Some(c) = &p.clip
        && internal.contains(c)
    {
        p.clip = Some(format!("{prefix}/{c}"));
    }
    for c in &mut p.children {
        prefix_names(c, prefix, internal);
    }
}

fn collect_names(p: &Piece, out: &mut Vec<String>) {
    out.push(p.name.clone());
    for c in &p.children {
        collect_names(c, out);
    }
}

fn expand_piece(p: &Piece, scene: &Scene, depth: usize) -> Result<Piece> {
    if depth > MAX_SYMBOL_DEPTH {
        return Err(Error::Invalid(vec![format!(
            "symbols nested too deeply around `{}` (cycle?)",
            p.name
        )]));
    }
    let mut out = if let Some(sym_name) = &p.use_symbol {
        let sym = scene
            .symbols
            .get(sym_name)
            .ok_or_else(|| Error::UnknownSymbol {
                name: sym_name.clone(),
                available: list_names(scene.symbols.keys().map(String::as_str)),
            })?;
        let sym = expand_piece(sym, scene, depth + 1)?;
        let mut internal = Vec::new();
        for c in &sym.children {
            collect_names(c, &mut internal);
        }
        let mut children = sym.children.clone();
        for c in &mut children {
            prefix_names(c, &p.name, &internal);
        }
        for c in &p.children {
            children.push(expand_piece(c, scene, depth)?);
        }
        Piece {
            name: p.name.clone(),
            note: p.note.clone().or(sym.note.clone()),
            rect: sym.rect.clone(),
            circle: sym.circle.clone(),
            ellipse: sym.ellipse.clone(),
            polygon: sym.polygon.clone(),
            polyline: sym.polyline.clone(),
            path: sym.path.clone(),
            use_symbol: None,
            fill: p.fill.clone().or(sym.fill.clone()),
            stroke: p.stroke.clone().or(sym.stroke.clone()),
            pos: p.pos,
            pivot: p.pivot.or(sym.pivot),
            rot: p.rot,
            scale: p.scale,
            opacity: p.opacity * sym.opacity,
            visible: p.visible,
            clip: p
                .clip
                .clone()
                .or_else(|| sym.clip.as_ref().map(|c| format!("{}/{c}", p.name))),
            blur: p.blur.or(sym.blur),
            children,
        }
    } else {
        let mut q = p.clone();
        q.children = p
            .children
            .iter()
            .map(|c| expand_piece(c, scene, depth))
            .collect::<Result<_>>()?;
        q
    };
    if out.use_symbol.is_some() {
        out.use_symbol = None;
    }
    Ok(out)
}

/// Layers with instances replaced by the content of their symbols. The children of an
/// instance `guard` of the symbol `eye` are named `guard/<name in the symbol>`.
pub fn expand(scene: &Scene) -> Result<Vec<Piece>> {
    scene
        .layers
        .iter()
        .map(|l| expand_piece(l, scene, 0))
        .collect()
}

// ---------------------------------------------------------------------------------------
// Geometry
// ---------------------------------------------------------------------------------------

fn n(v: f64) -> String {
    fmt_num(v)
}

/// SVG path equivalent to the piece's own shape.
pub fn shape_d(p: &Piece) -> Option<String> {
    if let Some(r) = &p.rect {
        let rr = r.r.max(0.0).min(r.w.abs() / 2.0).min(r.h.abs() / 2.0);
        if rr <= 0.0 {
            return Some(format!(
                "M{} {} H{} V{} H{} Z",
                n(r.x),
                n(r.y),
                n(r.x + r.w),
                n(r.y + r.h),
                n(r.x)
            ));
        }
        let (x0, y0, x1, y1) = (r.x, r.y, r.x + r.w, r.y + r.h);
        return Some(format!(
            "M{} {} H{} A{r} {r} 0 0 1 {} {} V{} A{r} {r} 0 0 1 {} {} H{} A{r} {r} 0 0 1 {} {} V{} A{r} {r} 0 0 1 {} {} Z",
            n(x0 + rr),
            n(y0),
            n(x1 - rr),
            n(x1),
            n(y0 + rr),
            n(y1 - rr),
            n(x1 - rr),
            n(y1),
            n(x0 + rr),
            n(x0),
            n(y1 - rr),
            n(y0 + rr),
            n(x0 + rr),
            n(y0),
            r = n(rr)
        ));
    }
    let ellipse = |c: [f64; 2], rx: f64, ry: f64| {
        format!(
            "M{} {} A{} {} 0 1 1 {} {} A{} {} 0 1 1 {} {} Z",
            n(c[0] - rx),
            n(c[1]),
            n(rx),
            n(ry),
            n(c[0] + rx),
            n(c[1]),
            n(rx),
            n(ry),
            n(c[0] - rx),
            n(c[1])
        )
    };
    if let Some(c) = &p.circle {
        return Some(ellipse(c.c, c.r, c.r));
    }
    if let Some(e) = &p.ellipse {
        return Some(ellipse(e.c, e.r[0], e.r[1]));
    }
    let poly = |pts: &Vec<[f64; 2]>, close: bool| {
        let mut s = String::new();
        for (i, q) in pts.iter().enumerate() {
            s.push_str(if i == 0 { "M" } else { " L" });
            s.push_str(&format!("{} {}", n(q[0]), n(q[1])));
        }
        if close {
            s.push_str(" Z");
        }
        s
    };
    if let Some(pts) = &p.polygon {
        return Some(poly(pts, true));
    }
    if let Some(pts) = &p.polyline {
        return Some(poly(pts, false));
    }
    p.path.clone()
}

/// Local transform: T(pos) · T(pivot) · R(rot) · S(scale) · T(-pivot).
pub fn local_matrix(pos: [f64; 2], pivot: [f64; 2], rot: f64, scale: [f64; 2]) -> Affine {
    Affine::translate(pos[0] + pivot[0], pos[1] + pivot[1])
        .then_apply(&Affine::rotate_deg(rot))
        .then_apply(&Affine::scale(scale[0], scale[1]))
        .then_apply(&Affine::translate(-pivot[0], -pivot[1]))
}

/// Bounding box of a piece at rest in its local frame (shape + children), and its effective
/// pivot. Path errors are ignored here (validation reports them).
pub fn rest_info(p: &Piece) -> (Option<Rect>, [f64; 2]) {
    let mut bbox = shape_d(p)
        .and_then(|d| path::parse(&d).ok())
        .and_then(|pd| pd.bounds());
    for c in &p.children {
        let (cb, cp) = rest_info(c);
        if let Some(cb) = cb {
            let m = local_matrix(c.pos_or_zero(), cp, c.rot, c.scale.xy());
            bbox = Rect::union(bbox, Some(cb.transformed(&m)));
        }
    }
    let pivot = p
        .pivot
        .unwrap_or_else(|| bbox.map(|b| b.center()).unwrap_or([0.0, 0.0]));
    (bbox, pivot)
}

fn resolve_paint(
    p: &Paint,
    palette: &BTreeMap<String, String>,
) -> std::result::Result<RPaint, String> {
    let stops = |s: &[crate::scene::Stop]| -> std::result::Result<Vec<(f64, Rgba)>, String> {
        s.iter()
            .map(|st| {
                let mut c = color::parse(&st.color, palette)?;
                c.a *= st.opacity;
                Ok((st.at, c))
            })
            .collect()
    };
    Ok(match p {
        Paint::Color(s) => {
            let c = color::parse(s, palette)?;
            if c.a == 0.0 {
                RPaint::None
            } else {
                RPaint::Color(c)
            }
        }
        Paint::Linear(l) => RPaint::Linear {
            from: l.from,
            to: l.to,
            stops: stops(&l.stops)?,
        },
        Paint::Radial(r) => RPaint::Radial {
            c: r.c,
            r: r.r,
            focal: r.focal,
            stops: stops(&r.stops)?,
        },
    })
}

fn resolve_stroke(
    s: &Stroke,
    palette: &BTreeMap<String, String>,
) -> std::result::Result<RStroke, String> {
    Ok(RStroke {
        paint: resolve_paint(&s.color, palette)?,
        width: s.width,
        join: s.join,
        cap: s.cap,
        dash: s.dash.clone(),
        opacity: s.opacity,
        behind: s.behind,
    })
}

// ---------------------------------------------------------------------------------------
// Evaluation
// ---------------------------------------------------------------------------------------

type Overrides = HashMap<String, Vec<(Prop, Sampled)>>;

/// Values of every track of a clip at instant `t` (clip time, not wrapped).
pub fn sample_clip(scene: &Scene, clip_name: &str, t: f64) -> Result<Overrides> {
    let clip = scene.clip(clip_name)?;
    let t = anim::clip_time(clip, t);
    let mut out: Overrides = HashMap::new();
    for tr in &clip.tracks {
        let v = anim::sample(tr, clip, t, &scene.palette).map_err(|e| {
            Error::Invalid(vec![format!(
                "clip {}: track {}.{}: {e}",
                clip.name,
                tr.piece,
                tr.prop.name()
            )])
        })?;
        out.entry(tr.piece.clone()).or_default().push((tr.prop, v));
    }
    Ok(out)
}

struct Ctx<'a> {
    palette: &'a BTreeMap<String, String>,
    overrides: &'a Overrides,
}

fn eval_piece(
    p: &Piece,
    parent_world: &Affine,
    inherited_stroke_w: f64,
    ctx: &Ctx,
) -> Result<Node> {
    let (_, rest_pivot) = rest_info(p);
    let mut pos = p.pos_or_zero();
    let mut rot = p.rot;
    let mut scale = p.scale.xy();
    let mut opacity = p.opacity;
    let mut visible = p.visible;
    let wrap = |e: String| Error::Invalid(vec![format!("piece {}: {e}", p.name)]);
    let mut fill = p
        .fill
        .as_ref()
        .map(|f| resolve_paint(f, ctx.palette))
        .transpose()
        .map_err(wrap)?;
    let mut stroke = p
        .stroke
        .as_ref()
        .map(|s| resolve_stroke(s, ctx.palette))
        .transpose()
        .map_err(wrap)?;
    let mut shape_text = shape_d(p);
    let mut shape: Option<PathData> = None;
    if let Some(list) = ctx.overrides.get(&p.name) {
        for (prop, v) in list {
            match (prop, v) {
                (Prop::X, Sampled::Num(d)) => pos[0] += d,
                (Prop::Y, Sampled::Num(d)) => pos[1] += d,
                (Prop::Rot, Sampled::Num(d)) => rot += d,
                (Prop::Scale, Sampled::Num(s)) => {
                    scale[0] *= s;
                    scale[1] *= s;
                }
                (Prop::Sx, Sampled::Num(s)) => scale[0] *= s,
                (Prop::Sy, Sampled::Num(s)) => scale[1] *= s,
                (Prop::Opacity, Sampled::Num(o)) => opacity *= o,
                (Prop::Fill, Sampled::Color(c)) => {
                    fill = Some(if c.a == 0.0 {
                        RPaint::None
                    } else {
                        RPaint::Color(*c)
                    })
                }
                (Prop::StrokeColor, Sampled::Color(c)) => {
                    if let Some(s) = &mut stroke {
                        s.paint = RPaint::Color(*c);
                    }
                }
                (Prop::StrokeWidth, Sampled::Num(w)) => {
                    if let Some(s) = &mut stroke {
                        s.width = w.max(0.0);
                    }
                }
                (Prop::Path, Sampled::Path(pd)) => {
                    shape = Some(pd.clone());
                    shape_text = None;
                }
                (Prop::Visible, Sampled::Bool(b)) => visible = *b,
                _ => {}
            }
        }
    }
    if shape.is_none()
        && let Some(d) = shape_text
    {
        shape = Some(path::parse(&d).map_err(wrap)?);
    }
    let local = local_matrix(pos, rest_pivot, rot, scale);
    let world = parent_world.then_apply(&local);
    let stroke_w = match &stroke {
        Some(s) if s.paint == RPaint::None => 0.0,
        Some(s) => s.width,
        None => inherited_stroke_w,
    };
    // Only a group (a piece without a shape) passes its style on to its children.
    let inherited_for_children = if shape.is_some() {
        inherited_stroke_w
    } else {
        stroke_w
    };
    let children = p
        .children
        .iter()
        .map(|c| eval_piece(c, &world, inherited_for_children, ctx))
        .collect::<Result<_>>()?;
    Ok(Node {
        name: p.name.clone(),
        shape,
        fill,
        stroke,
        stroke_width_eff: stroke_w,
        local,
        world,
        // local · pivot = pos + pivot: the pivot stays fixed when the piece rotates.
        pivot: rest_pivot,
        pivot_auto: p.pivot.is_none(),
        opacity,
        visible,
        clip: p.clip.clone(),
        blur: p.blur,
        children,
    })
}

/// Evaluates the scene at rest (`clip = None`) or at instant `t` of a clip.
pub fn evaluate(scene: &Scene, clip: Option<&str>, t: f64) -> Result<Frame> {
    let layers = expand(scene)?;
    let overrides = match clip {
        Some(c) => sample_clip(scene, c, t)?,
        None => HashMap::new(),
    };
    let ctx = Ctx {
        palette: &scene.palette,
        overrides: &overrides,
    };
    let roots = layers
        .iter()
        .map(|l| eval_piece(l, &Affine::IDENTITY, 0.0, &ctx))
        .collect::<Result<_>>()?;
    let background = match &scene.canvas.background {
        Some(b) => {
            let c = color::parse(b, &scene.palette)
                .map_err(|e| Error::Invalid(vec![format!("canvas background: {e}")]))?;
            (c.a > 0.0).then_some(c)
        }
        None => None,
    };
    Ok(Frame {
        width: scene.canvas.width,
        height: scene.canvas.height,
        background,
        roots,
        time: t,
        clip: clip.map(str::to_string),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scene(text: &str) -> Scene {
        Scene::from_json(text).unwrap()
    }

    #[test]
    fn auto_pivot_is_the_bbox_centre_and_rotation_keeps_it_fixed() {
        let s = scene(
            r##"{"canvas": {"width": 100, "height": 100}, "layers": [
            {"name": "arm", "rect": {"x": 40, "y": 40, "w": 20, "h": 10}}],
            "clips": [{"name": "c", "duration": 1, "tracks": [{"piece": "arm", "prop": "rot", "keys": [[0, 0], [1, 90]]}]}]}"##,
        );
        let f = evaluate(&s, Some("c"), 1.0).unwrap();
        let n = f.find("arm").unwrap();
        assert_eq!(n.pivot, [50.0, 45.0]);
        let b = n.bounds().unwrap();
        assert!(
            (b.center()[0] - 50.0).abs() < 1e-3 && (b.center()[1] - 45.0).abs() < 1e-3,
            "{b:?}"
        );
        assert!((b.width() - 10.0).abs() < 1e-3, "{b:?}");
    }

    #[test]
    fn explicit_pivot_and_parenting() {
        let s = scene(
            r##"{"canvas": {"width": 100, "height": 100}, "layers": [
            {"name": "arm", "rect": {"x": 50, "y": 50, "w": 20, "h": 4}, "pivot": [50, 52], "rot": 90,
             "children": [{"name": "hand", "circle": {"c": [70, 52], "r": 2}}]}]}"##,
        );
        let f = evaluate(&s, None, 0.0).unwrap();
        let hand = f.find("hand").unwrap();
        let c = hand.bounds().unwrap().center();
        assert!(
            (c[0] - 50.0).abs() < 1e-3 && (c[1] - 72.0).abs() < 1e-3,
            "{c:?}"
        );
    }

    #[test]
    fn symbols_are_instanced_with_prefixed_names() {
        let s = scene(
            r##"{"canvas": {"width": 100, "height": 100},
            "symbols": {"eye": {"name": "eye", "circle": {"c": [0, 0], "r": 4}, "fill": "#fff",
                                 "children": [{"name": "pupil", "circle": {"c": [0, 0], "r": 2}}]}},
            "layers": [{"name": "l", "use": "eye", "pos": [30, 40]}, {"name": "r", "use": "eye", "pos": [60, 40]}]}"##,
        );
        let f = evaluate(&s, None, 0.0).unwrap();
        let p = f.find("r/pupil").unwrap();
        let c = p.bounds().unwrap().center();
        assert!((c[0] - 60.0).abs() < 1e-3 && (c[1] - 40.0).abs() < 1e-3);
        assert!(f.find("l/pupil").is_some());
    }

    #[test]
    fn symbol_cycles_are_reported() {
        let s = scene(
            r##"{"canvas": {"width": 10, "height": 10},
            "symbols": {"a": {"name": "a", "children": [{"name": "x", "use": "a"}]}},
            "layers": [{"name": "i", "use": "a"}]}"##,
        );
        assert!(
            evaluate(&s, None, 0.0)
                .unwrap_err()
                .to_string()
                .contains("cycle")
        );
    }
}
