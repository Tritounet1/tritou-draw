//! Scene model, serialized as JSON. The scene file is the single source of truth: reopening
//! it is enough to replay or edit an illustration and its animations.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const FORMAT_VERSION: u32 = 1;

fn version_default() -> u32 {
    FORMAT_VERSION
}
fn is_true(b: &bool) -> bool {
    *b
}
fn yes() -> bool {
    true
}
fn is_zero(v: &f64) -> bool {
    *v == 0.0
}
fn is_one(v: &f64) -> bool {
    *v == 1.0
}
fn one() -> f64 {
    1.0
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Scene {
    #[serde(default = "version_default")]
    pub version: u32,
    pub canvas: Canvas,
    /// Named colors, usable anywhere as `$name`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub palette: BTreeMap<String, String>,
    /// Reusable pieces, instantiated with `"use": "name"`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub symbols: BTreeMap<String, Piece>,
    /// Layers, from back to front. Each layer is a piece (usually a group).
    #[serde(default)]
    pub layers: Vec<Piece>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clips: Vec<Clip>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Canvas {
    pub width: u32,
    pub height: u32,
    /// Background color; absent = transparent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<String>,
}

impl Scene {
    pub fn new(width: u32, height: u32, background: Option<String>) -> Scene {
        Scene {
            version: FORMAT_VERSION,
            canvas: Canvas {
                width,
                height,
                background,
            },
            palette: BTreeMap::new(),
            symbols: BTreeMap::new(),
            layers: Vec::new(),
            clips: Vec::new(),
        }
    }

    pub fn from_json(text: &str) -> crate::Result<Scene> {
        Ok(serde_json::from_str(text)?)
    }

    pub fn to_json(&self) -> String {
        crate::pretty::to_string(&serde_json::to_value(self).unwrap_or(Value::Null))
    }

    /// Visits every named piece of the scene (symbols excluded), depth first.
    pub fn walk(&self, f: &mut dyn FnMut(&Piece, Option<&Piece>, usize)) {
        fn rec(
            p: &Piece,
            parent: Option<&Piece>,
            depth: usize,
            f: &mut dyn FnMut(&Piece, Option<&Piece>, usize),
        ) {
            f(p, parent, depth);
            for c in &p.children {
                rec(c, Some(p), depth + 1, f);
            }
        }
        for l in &self.layers {
            rec(l, None, 0, f);
        }
    }

    pub fn piece_names(&self) -> Vec<String> {
        let mut v = Vec::new();
        self.walk(&mut |p, _, _| v.push(p.name.clone()));
        v
    }

    pub fn find(&self, name: &str) -> Option<&Piece> {
        fn rec<'a>(list: &'a [Piece], name: &str) -> Option<&'a Piece> {
            for p in list {
                if p.name == name {
                    return Some(p);
                }
                if let Some(f) = rec(&p.children, name) {
                    return Some(f);
                }
            }
            None
        }
        rec(&self.layers, name)
    }

    pub fn find_mut(&mut self, name: &str) -> Option<&mut Piece> {
        fn rec<'a>(list: &'a mut [Piece], name: &str) -> Option<&'a mut Piece> {
            for p in list {
                if p.name == name {
                    return Some(p);
                }
                if let Some(f) = rec(&mut p.children, name) {
                    return Some(f);
                }
            }
            None
        }
        rec(&mut self.layers, name)
    }

    pub fn clip(&self, name: &str) -> crate::Result<&Clip> {
        self.clips
            .iter()
            .find(|c| c.name == name)
            .ok_or_else(|| crate::Error::UnknownClip {
                name: name.into(),
                available: crate::error::list_names(self.clips.iter().map(|c| c.name.as_str())),
            })
    }
}

/// A piece: a shape (or none, which makes it a group), a style, a transform around a pivot,
/// and children drawn after it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(deny_unknown_fields)]
pub struct Piece {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,

    // --- Shape (at most one) ---
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rect: Option<RectShape>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub circle: Option<Circle>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ellipse: Option<Ellipse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub polygon: Option<Vec<[f64; 2]>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub polyline: Option<Vec<[f64; 2]>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, rename = "use", skip_serializing_if = "Option::is_none")]
    pub use_symbol: Option<String>,

    // --- Style (a group's style is inherited by children that do not override it) ---
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill: Option<Paint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke: Option<Stroke>,

    // --- Transform ---
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pos: Option<[f64; 2]>,
    /// Fixed point of rotations and scales, in local coordinates. Absent = center of the
    /// piece's bounding box (shape and children) at rest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pivot: Option<[f64; 2]>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub rot: f64,
    #[serde(default, skip_serializing_if = "Scale::is_one")]
    pub scale: Scale,
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub opacity: f64,
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub visible: bool,

    // --- Effects ---
    /// Clips the piece (and its children) with the shape of another piece, given by name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip: Option<String>,
    /// Gaussian blur (standard deviation in canvas pixels), for glows and soft shadows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blur: Option<f64>,

    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<Piece>,
}

impl Piece {
    pub fn group(name: &str) -> Piece {
        Piece {
            name: name.into(),
            opacity: 1.0,
            visible: true,
            ..Default::default()
        }
    }

    /// Number of declared shapes (must be 0 or 1).
    pub fn shape_count(&self) -> usize {
        [
            self.rect.is_some(),
            self.circle.is_some(),
            self.ellipse.is_some(),
            self.polygon.is_some(),
            self.polyline.is_some(),
            self.path.is_some(),
            self.use_symbol.is_some(),
        ]
        .iter()
        .filter(|b| **b)
        .count()
    }

    pub fn kind(&self) -> &'static str {
        if self.rect.is_some() {
            "rect"
        } else if self.circle.is_some() {
            "circle"
        } else if self.ellipse.is_some() {
            "ellipse"
        } else if self.polygon.is_some() {
            "polygon"
        } else if self.polyline.is_some() {
            "polyline"
        } else if self.path.is_some() {
            "path"
        } else if self.use_symbol.is_some() {
            "use"
        } else {
            "group"
        }
    }

    pub fn pos_or_zero(&self) -> [f64; 2] {
        self.pos.unwrap_or([0.0, 0.0])
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct RectShape {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    /// Radius of the rounded corners.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub r: f64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Circle {
    pub c: [f64; 2],
    pub r: f64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Ellipse {
    pub c: [f64; 2],
    pub r: [f64; 2],
}

/// Scale: a number (uniform) or `[sx, sy]`.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(untagged)]
pub enum Scale {
    Uniform(f64),
    Xy([f64; 2]),
}

impl Default for Scale {
    fn default() -> Self {
        Scale::Uniform(1.0)
    }
}

impl Scale {
    pub fn xy(&self) -> [f64; 2] {
        match *self {
            Scale::Uniform(s) => [s, s],
            Scale::Xy(v) => v,
        }
    }
    pub fn from_xy(v: [f64; 2]) -> Scale {
        if (v[0] - v[1]).abs() < 1e-9 {
            Scale::Uniform(v[0])
        } else {
            Scale::Xy(v)
        }
    }
    fn is_one(&self) -> bool {
        self.xy() == [1.0, 1.0]
    }
}

/// Fill: a color (`"#rrggbb"`, `"$palette"`, `"none"`) or a gradient
/// `{"linear": {...}}` / `{"radial": {...}}`.
#[derive(Clone, Debug, PartialEq)]
pub enum Paint {
    Color(String),
    Linear(Linear),
    Radial(Radial),
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Linear {
    pub from: [f64; 2],
    pub to: [f64; 2],
    pub stops: Vec<Stop>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Radial {
    pub c: [f64; 2],
    pub r: f64,
    /// Focal point (off-center highlight), the center by default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focal: Option<[f64; 2]>,
    pub stops: Vec<Stop>,
}

/// Gradient stop: `[position 0..1, color]` or `[position, color, opacity]`.
#[derive(Clone, Debug, PartialEq)]
pub struct Stop {
    pub at: f64,
    pub color: String,
    pub opacity: f64,
}

impl Serialize for Stop {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if self.opacity == 1.0 {
            (self.at, &self.color).serialize(s)
        } else {
            (self.at, &self.color, self.opacity).serialize(s)
        }
    }
}

impl<'de> Deserialize<'de> for Stop {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let v = Value::deserialize(d)?;
        let bad = || {
            D::Error::custom(format!(
                "invalid gradient stop {v}: expected [position, \"color\"] or [position, \"color\", opacity]"
            ))
        };
        let arr = v.as_array().ok_or_else(bad)?;
        if !(2..=3).contains(&arr.len()) {
            return Err(bad());
        }
        Ok(Stop {
            at: arr[0].as_f64().ok_or_else(bad)?,
            color: arr[1].as_str().ok_or_else(bad)?.to_string(),
            opacity: match arr.get(2) {
                Some(o) => o.as_f64().ok_or_else(bad)?,
                None => 1.0,
            },
        })
    }
}

impl Serialize for Paint {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Paint::Color(c) => c.serialize(s),
            Paint::Linear(l) => json!({ "linear": l }).serialize(s),
            Paint::Radial(r) => json!({ "radial": r }).serialize(s),
        }
    }
}

impl<'de> Deserialize<'de> for Paint {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let v = Value::deserialize(d)?;
        if let Some(s) = v.as_str() {
            return Ok(Paint::Color(s.to_string()));
        }
        if let Some(obj) = v.as_object()
            && obj.len() == 1
        {
            if let Some(l) = obj.get("linear") {
                return serde_json::from_value(l.clone())
                    .map(Paint::Linear)
                    .map_err(|e| D::Error::custom(format!("linear gradient: {e}")));
            }
            if let Some(r) = obj.get("radial") {
                return serde_json::from_value(r.clone())
                    .map(Paint::Radial)
                    .map_err(|e| D::Error::custom(format!("radial gradient: {e}")));
            }
        }
        Err(D::Error::custom(format!(
            "invalid paint {v}: expected a color (\"#rrggbb\", \"$name\", \"none\") or {{\"linear\": {{from, to, stops}}}} or {{\"radial\": {{c, r, stops}}}}"
        )))
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum Join {
    Miter,
    #[default]
    Round,
    Bevel,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum Cap {
    Butt,
    #[default]
    Round,
    Square,
}

/// Stroke. Short form: a color (width 1) or `"none"`.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Stroke {
    pub color: Paint,
    pub width: f64,
    #[serde(skip_serializing_if = "is_default_join")]
    pub join: Join,
    #[serde(skip_serializing_if = "is_default_cap")]
    pub cap: Cap,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub dash: Vec<f64>,
    #[serde(skip_serializing_if = "is_one")]
    pub opacity: f64,
    /// Draws the stroke under the fill (a cartoon outline that does not eat into the shape;
    /// only the outer half of the width stays visible).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub behind: bool,
}

fn is_default_join(j: &Join) -> bool {
    *j == Join::Round
}
fn is_default_cap(c: &Cap) -> bool {
    *c == Cap::Round
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StrokeFull {
    color: Paint,
    #[serde(default = "one")]
    width: f64,
    #[serde(default)]
    join: Join,
    #[serde(default)]
    cap: Cap,
    #[serde(default)]
    dash: Vec<f64>,
    #[serde(default = "one")]
    opacity: f64,
    #[serde(default)]
    behind: bool,
}

impl<'de> Deserialize<'de> for Stroke {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let v = Value::deserialize(d)?;
        if let Some(s) = v.as_str() {
            return Ok(Stroke {
                color: Paint::Color(s.into()),
                width: 1.0,
                join: Join::Round,
                cap: Cap::Round,
                dash: vec![],
                opacity: 1.0,
                behind: false,
            });
        }
        let f: StrokeFull = serde_json::from_value(v)
            .map_err(|e| D::Error::custom(format!("invalid stroke: {e} (expected {{\"color\", \"width\", \"join\", \"cap\", \"dash\", \"opacity\", \"behind\"}} or a color)")))?;
        Ok(Stroke {
            color: f.color,
            width: f.width,
            join: f.join,
            cap: f.cap,
            dash: f.dash,
            opacity: f.opacity,
            behind: f.behind,
        })
    }
}

// ---------------------------------------------------------------------------------------
// Animation
// ---------------------------------------------------------------------------------------

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Clip {
    pub name: String,
    /// Duration in seconds.
    pub duration: f64,
    #[serde(default, rename = "loop", skip_serializing_if = "std::ops::Not::not")]
    pub looping: bool,
    /// Frames per second on export (default 12).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fps: Option<f64>,
    pub tracks: Vec<Track>,
}

pub const DEFAULT_FPS: f64 = 12.0;

impl Clip {
    pub fn fps(&self) -> f64 {
        self.fps.unwrap_or(DEFAULT_FPS)
    }

    /// Instants of the exported frames: over [0, duration) for a loop (the last frame is not
    /// duplicated), over [0, duration] otherwise.
    pub fn frame_times(&self) -> Vec<f64> {
        let n = ((self.duration * self.fps()).round() as usize).max(1);
        let count = if self.looping { n } else { n + 1 };
        (0..count)
            .map(|i| self.duration * i as f64 / n as f64)
            .collect()
    }
}

/// Animated property. Transforms are relative to rest: `x`, `y`, `rot` are added,
/// `scale`, `sx`, `sy`, `opacity` multiply. The others replace the value.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Prop {
    X,
    Y,
    Rot,
    Scale,
    Sx,
    Sy,
    Opacity,
    Fill,
    StrokeColor,
    StrokeWidth,
    Path,
    Visible,
}

impl Prop {
    pub fn kind(self) -> ValueKind {
        match self {
            Prop::Fill | Prop::StrokeColor => ValueKind::Color,
            Prop::Path => ValueKind::Path,
            Prop::Visible => ValueKind::Bool,
            _ => ValueKind::Number,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Prop::X => "x",
            Prop::Y => "y",
            Prop::Rot => "rot",
            Prop::Scale => "scale",
            Prop::Sx => "sx",
            Prop::Sy => "sy",
            Prop::Opacity => "opacity",
            Prop::Fill => "fill",
            Prop::StrokeColor => "stroke_color",
            Prop::StrokeWidth => "stroke_width",
            Prop::Path => "path",
            Prop::Visible => "visible",
        }
    }
    /// Neutral "at rest" value of relative properties.
    pub fn rest(self) -> Option<f64> {
        match self {
            Prop::X | Prop::Y | Prop::Rot => Some(0.0),
            Prop::Scale | Prop::Sx | Prop::Sy | Prop::Opacity => Some(1.0),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ValueKind {
    Number,
    Color,
    Path,
    Bool,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum Ease {
    #[default]
    Linear,
    Step,
    /// Alias of sine_in_out: smooth start and end.
    Smooth,
    In,
    Out,
    InOut,
    QuadIn,
    QuadOut,
    QuadInOut,
    SineIn,
    SineOut,
    SineInOut,
    BackIn,
    BackOut,
    BackInOut,
    ElasticOut,
    BounceOut,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Track {
    pub piece: String,
    pub prop: Prop,
    /// Default easing of this track's segments.
    #[serde(default, skip_serializing_if = "is_linear")]
    pub ease: Ease,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keys: Vec<Key>,
    /// Periodic oscillation, instead of keys (the loop always closes if the period divides
    /// the clip duration).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wave: Option<Wave>,
}

fn is_linear(e: &Ease) -> bool {
    *e == Ease::Linear
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Wave {
    /// Amplitude (same unit as the property).
    pub amp: f64,
    /// Period in seconds; default: clip duration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub period: Option<f64>,
    /// Phase shift as a fraction of the period (0..1): offsets neighboring pieces to make a wave.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub phase: f64,
    /// Center value; default: rest (0 for x/y/rot, 1 for scale/opacity).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub center: Option<f64>,
}

/// Keyframe: `[t, v]`, `[t, v, "ease"]` or `{"t", "v", "ease"}`. `v` is a number, a color,
/// an SVG path or a boolean depending on the property. The easing applies to the segment
/// that starts at this key.
#[derive(Clone, Debug, PartialEq)]
pub struct Key {
    pub t: f64,
    pub v: Value,
    pub ease: Option<Ease>,
}

impl Serialize for Key {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self.ease {
            None => (self.t, &self.v).serialize(s),
            Some(e) => (self.t, &self.v, e).serialize(s),
        }
    }
}

impl<'de> Deserialize<'de> for Key {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let v = Value::deserialize(d)?;
        let bad = |why: &str| {
            D::Error::custom(format!(
                "invalid key {v}: {why} (expected [t, v], [t, v, \"ease\"] or {{\"t\", \"v\", \"ease\"}})"
            ))
        };
        let ease_of = |e: Option<&Value>| -> Result<Option<Ease>, D::Error> {
            match e {
                None | Some(Value::Null) => Ok(None),
                Some(e) => serde_json::from_value(e.clone())
                    .map(Some)
                    .map_err(|err| D::Error::custom(format!("invalid easing {e}: {err}"))),
            }
        };
        match &v {
            Value::Array(a) if (2..=3).contains(&a.len()) => Ok(Key {
                t: a[0].as_f64().ok_or_else(|| bad("t must be a number"))?,
                v: a[1].clone(),
                ease: ease_of(a.get(2))?,
            }),
            Value::Object(o) => {
                if let Some(k) = o.keys().find(|k| !["t", "v", "ease"].contains(&k.as_str())) {
                    return Err(bad(&format!("unknown field `{k}`")));
                }
                Ok(Key {
                    t: o.get("t")
                        .and_then(Value::as_f64)
                        .ok_or_else(|| bad("missing t"))?,
                    v: o.get("v").cloned().ok_or_else(|| bad("missing v"))?,
                    ease: ease_of(o.get("ease"))?,
                })
            }
            _ => Err(bad("unrecognized form")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_compact_forms() {
        let text = r##"{
          "canvas": {"width": 64, "height": 64, "background": "#202020"},
          "palette": {"skin": "#f0c090"},
          "layers": [{"name": "backdrop", "children": [
            {"name": "head", "circle": {"c": [32, 30], "r": 12}, "fill": "$skin",
             "stroke": {"color": "#000", "width": 2, "behind": true}, "scale": [1, 1.1]},
            {"name": "shadow", "rect": {"x": 0, "y": 50, "w": 64, "h": 14, "r": 3},
             "fill": {"linear": {"from": [0, 50], "to": [0, 64], "stops": [[0, "#000", 0.5], [1, "#000", 0]]}}}
          ]}],
          "clips": [{"name": "idle", "duration": 1, "loop": true, "tracks": [
            {"piece": "head", "prop": "y", "keys": [[0, 0], [0.5, -2, "in_out"], {"t": 1, "v": 0}]},
            {"piece": "head", "prop": "rot", "wave": {"amp": 5}}
          ]}]
        }"##;
        let scene = Scene::from_json(text).unwrap();
        let again = Scene::from_json(&scene.to_json()).unwrap();
        assert_eq!(scene, again);
        assert_eq!(scene.find("head").unwrap().kind(), "circle");
    }

    #[test]
    fn unknown_fields_are_rejected() {
        let err = Scene::from_json(
            r#"{"canvas": {"width": 8, "height": 8}, "layers": [{"name": "a", "cirle": {}}]}"#,
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("cirle"), "{err}");
    }

    #[test]
    fn frame_times_do_not_duplicate_the_loop_end() {
        let clip = Clip {
            name: "a".into(),
            duration: 1.0,
            looping: true,
            fps: Some(4.0),
            tracks: vec![],
        };
        assert_eq!(clip.frame_times(), vec![0.0, 0.25, 0.5, 0.75]);
        let once = Clip {
            looping: false,
            ..clip
        };
        assert_eq!(once.frame_times().len(), 5);
    }
}
