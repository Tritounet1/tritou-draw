//! Easing and sampling of animation tracks.

use std::collections::BTreeMap;
use std::f64::consts::PI;

use serde_json::Value;

use crate::color::{self, Rgba};
use crate::path::{self, PathData};
use crate::scene::{Clip, Ease, Key, Prop, Track, ValueKind};

/// Applies an easing curve to `x` in [0, 1].
pub fn ease(e: Ease, x: f64) -> f64 {
    let x = x.clamp(0.0, 1.0);
    const C1: f64 = 1.70158;
    const C2: f64 = C1 * 1.525;
    const C3: f64 = C1 + 1.0;
    match e {
        Ease::Linear => x,
        Ease::Step => {
            if x >= 1.0 {
                1.0
            } else {
                0.0
            }
        }
        Ease::In => x * x * x,
        Ease::Out => 1.0 - (1.0 - x).powi(3),
        Ease::InOut => {
            if x < 0.5 {
                4.0 * x * x * x
            } else {
                1.0 - (-2.0 * x + 2.0).powi(3) / 2.0
            }
        }
        Ease::QuadIn => x * x,
        Ease::QuadOut => 1.0 - (1.0 - x) * (1.0 - x),
        Ease::QuadInOut => {
            if x < 0.5 {
                2.0 * x * x
            } else {
                1.0 - (-2.0 * x + 2.0).powi(2) / 2.0
            }
        }
        Ease::SineIn => 1.0 - (x * PI / 2.0).cos(),
        Ease::SineOut => (x * PI / 2.0).sin(),
        Ease::SineInOut | Ease::Smooth => -((PI * x).cos() - 1.0) / 2.0,
        Ease::BackIn => C3 * x * x * x - C1 * x * x,
        Ease::BackOut => 1.0 + C3 * (x - 1.0).powi(3) + C1 * (x - 1.0).powi(2),
        Ease::BackInOut => {
            if x < 0.5 {
                ((2.0 * x).powi(2) * ((C2 + 1.0) * 2.0 * x - C2)) / 2.0
            } else {
                ((2.0 * x - 2.0).powi(2) * ((C2 + 1.0) * (x * 2.0 - 2.0) + C2) + 2.0) / 2.0
            }
        }
        Ease::ElasticOut => {
            if x == 0.0 || x == 1.0 {
                x
            } else {
                2f64.powf(-10.0 * x) * ((x * 10.0 - 0.75) * (2.0 * PI / 3.0)).sin() + 1.0
            }
        }
        Ease::BounceOut => {
            let (n1, d1) = (7.5625, 2.75);
            if x < 1.0 / d1 {
                n1 * x * x
            } else if x < 2.0 / d1 {
                let x = x - 1.5 / d1;
                n1 * x * x + 0.75
            } else if x < 2.5 / d1 {
                let x = x - 2.25 / d1;
                n1 * x * x + 0.9375
            } else {
                let x = x - 2.625 / d1;
                n1 * x * x + 0.984375
            }
        }
    }
}

/// Sampled value of a track.
#[derive(Clone, Debug, PartialEq)]
pub enum Sampled {
    Num(f64),
    Color(Rgba),
    Path(PathData),
    Bool(bool),
}

impl Sampled {
    pub fn as_num(&self) -> Option<f64> {
        match self {
            Sampled::Num(v) => Some(*v),
            _ => None,
        }
    }

    /// Distance between two values (to detect a loop that does not close).
    pub fn distance(&self, o: &Sampled) -> f64 {
        match (self, o) {
            (Sampled::Num(a), Sampled::Num(b)) => (a - b).abs(),
            (Sampled::Color(a), Sampled::Color(b)) => {
                ((a.r - b.r).abs() + (a.g - b.g).abs() + (a.b - b.b).abs() + (a.a - b.a).abs())
                    * 255.0
            }
            (Sampled::Bool(a), Sampled::Bool(b)) => {
                if a == b {
                    0.0
                } else {
                    1.0
                }
            }
            (Sampled::Path(a), Sampled::Path(b)) => {
                if a.compatible(b).is_err() {
                    return f64::INFINITY;
                }
                let da = a.to_svg();
                let db = b.to_svg();
                if da == db { 0.0 } else { 1.0 }
            }
            _ => f64::INFINITY,
        }
    }
}

/// Reads a key's value according to the type the property expects.
pub fn key_value(
    prop: Prop,
    v: &Value,
    palette: &BTreeMap<String, String>,
) -> Result<Sampled, String> {
    let p = prop.name();
    match prop.kind() {
        ValueKind::Number => v
            .as_f64()
            .filter(|x| x.is_finite())
            .map(Sampled::Num)
            .ok_or_else(|| format!("property {p} expects a number, got {v}")),
        ValueKind::Color => {
            let s = v
                .as_str()
                .ok_or_else(|| format!("property {p} expects a color (string), got {v}"))?;
            color::parse(s, palette).map(Sampled::Color)
        }
        ValueKind::Path => {
            let s = v
                .as_str()
                .ok_or_else(|| format!("property {p} expects an SVG path (string), got {v}"))?;
            path::parse(s).map(Sampled::Path)
        }
        ValueKind::Bool => v
            .as_bool()
            .map(Sampled::Bool)
            .ok_or_else(|| format!("property {p} expects true or false, got {v}")),
    }
}

fn lerp(a: &Sampled, b: &Sampled, x: f64) -> Sampled {
    match (a, b) {
        (Sampled::Num(a), Sampled::Num(b)) => Sampled::Num(a + (b - a) * x),
        (Sampled::Color(a), Sampled::Color(b)) => Sampled::Color(a.lerp(b, x)),
        (Sampled::Path(a), Sampled::Path(b)) if a.compatible(b).is_ok() => {
            Sampled::Path(a.lerp(b, x))
        }
        (Sampled::Bool(a), Sampled::Bool(b)) => Sampled::Bool(if x >= 1.0 { *b } else { *a }),
        _ => {
            if x >= 1.0 {
                b.clone()
            } else {
                a.clone()
            }
        }
    }
}

/// Local time of a clip: wrapped into [0, duration] for a loop, clamped otherwise.
pub fn clip_time(clip: &Clip, t: f64) -> f64 {
    if clip.duration <= 0.0 {
        return 0.0;
    }
    if clip.looping && t > clip.duration {
        t.rem_euclid(clip.duration)
    } else {
        t.clamp(0.0, clip.duration)
    }
}

/// Value of a track at time `t` (already mapped into the clip).
pub fn sample(
    track: &Track,
    clip: &Clip,
    t: f64,
    palette: &BTreeMap<String, String>,
) -> Result<Sampled, String> {
    if let Some(w) = &track.wave {
        let period = w.period.unwrap_or(clip.duration).max(1e-6);
        let center = w.center.or(track.prop.rest()).unwrap_or(0.0);
        let v = center + w.amp * (2.0 * PI * (t / period + w.phase)).sin();
        return Ok(Sampled::Num(v));
    }
    let keys: &[Key] = &track.keys;
    let first = keys.first().ok_or("track with neither keys nor wave")?;
    if keys.len() == 1 || t <= first.t {
        return key_value(track.prop, &first.v, palette);
    }
    for pair in keys.windows(2) {
        let (k0, k1) = (&pair[0], &pair[1]);
        if t <= k1.t {
            let span = k1.t - k0.t;
            let x = if span <= 0.0 { 1.0 } else { (t - k0.t) / span };
            let e = k0.ease.unwrap_or(track.ease);
            let a = key_value(track.prop, &k0.v, palette)?;
            let b = key_value(track.prop, &k1.v, palette)?;
            return Ok(lerp(&a, &b, ease(e, x)));
        }
    }
    key_value(track.prop, &keys[keys.len() - 1].v, palette)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn track(keys: Value) -> Track {
        serde_json::from_value(json!({ "piece": "a", "prop": "rot", "keys": keys })).unwrap()
    }

    fn clip() -> Clip {
        Clip {
            name: "c".into(),
            duration: 1.0,
            looping: true,
            fps: None,
            tracks: vec![],
        }
    }

    #[test]
    fn easings_hit_their_ends() {
        use Ease::*;
        for e in [
            Linear, Smooth, In, Out, InOut, QuadIn, QuadOut, QuadInOut, SineIn, SineOut, SineInOut,
            BackIn, BackOut, BackInOut, ElasticOut, BounceOut,
        ] {
            assert!(ease(e, 0.0).abs() < 1e-9, "{e:?}");
            assert!((ease(e, 1.0) - 1.0).abs() < 1e-9, "{e:?}");
        }
        assert_eq!(ease(Step, 0.99), 0.0);
    }

    #[test]
    fn keys_interpolate_and_hold() {
        let p = BTreeMap::new();
        let t = track(json!([[0, 0], [0.5, 10], [1, 0]]));
        assert_eq!(sample(&t, &clip(), 0.25, &p).unwrap(), Sampled::Num(5.0));
        assert_eq!(sample(&t, &clip(), 0.5, &p).unwrap(), Sampled::Num(10.0));
        let t = track(json!([[0.2, 3]]));
        assert_eq!(sample(&t, &clip(), 0.9, &p).unwrap(), Sampled::Num(3.0));
        let t = track(json!([[0, 0, "step"], [1, 10]]));
        assert_eq!(sample(&t, &clip(), 0.7, &p).unwrap(), Sampled::Num(0.0));
    }

    #[test]
    fn waves_close_their_loop() {
        let p = BTreeMap::new();
        let t: Track = serde_json::from_value(
            json!({ "piece": "a", "prop": "rot", "wave": { "amp": 5, "period": 0.5 } }),
        )
        .unwrap();
        let a = sample(&t, &clip(), 0.0, &p).unwrap();
        let b = sample(&t, &clip(), 1.0, &p).unwrap();
        assert!(a.distance(&b) < 1e-9);
        let q = sample(&t, &clip(), 0.125, &p).unwrap().as_num().unwrap();
        assert!((q - 5.0).abs() < 1e-9);
    }
}
