//! SVG paths: parsing (full `d` syntax, arcs included), bounding box and interpolation
//! between two paths with the same structure (morphing).

use svgtypes::{SimplePathSegment as S, SimplifyingPathParser};

use crate::geom::{Rect, fmt_num};

/// Normalized path: absolute M, L, C, Q, Z segments (arcs become curves).
#[derive(Clone, Debug, PartialEq)]
pub struct PathData(pub Vec<S>);

pub fn parse(d: &str) -> Result<PathData, String> {
    if !d.trim_start().starts_with(['M', 'm']) {
        return Err(format!("SVG path `{}`: a path must start with M", short(d)));
    }
    let mut segs = Vec::new();
    for seg in SimplifyingPathParser::from(d) {
        segs.push(seg.map_err(|e| format!("invalid SVG path `{}`: {e}", short(d)))?);
    }
    if segs.is_empty() {
        return Err(format!("empty SVG path `{}`", short(d)));
    }
    if !matches!(segs[0], S::MoveTo { .. }) {
        return Err("a path must start with M".into());
    }
    Ok(PathData(segs))
}

fn short(d: &str) -> String {
    if d.len() > 60 {
        format!(
            "{}…",
            &d[..d.char_indices().nth(60).map(|(i, _)| i).unwrap_or(d.len())]
        )
    } else {
        d.to_string()
    }
}

impl PathData {
    /// Tight bounding box (via tiny-skia).
    pub fn bounds(&self) -> Option<Rect> {
        let p = self.to_skia()?;
        let b = p.compute_tight_bounds()?;
        Some(Rect {
            min: [b.left() as f64, b.top() as f64],
            max: [b.right() as f64, b.bottom() as f64],
        })
    }

    pub fn to_skia(&self) -> Option<resvg::tiny_skia::Path> {
        let mut pb = resvg::tiny_skia::PathBuilder::new();
        for s in &self.0 {
            match *s {
                S::MoveTo { x, y } => pb.move_to(x as f32, y as f32),
                S::LineTo { x, y } => pb.line_to(x as f32, y as f32),
                S::CurveTo {
                    x1,
                    y1,
                    x2,
                    y2,
                    x,
                    y,
                } => pb.cubic_to(
                    x1 as f32, y1 as f32, x2 as f32, y2 as f32, x as f32, y as f32,
                ),
                S::Quadratic { x1, y1, x, y } => {
                    pb.quad_to(x1 as f32, y1 as f32, x as f32, y as f32)
                }
                S::ClosePath => pb.close(),
            }
        }
        pb.finish()
    }

    fn signature(&self) -> String {
        self.0
            .iter()
            .map(|s| match s {
                S::MoveTo { .. } => 'M',
                S::LineTo { .. } => 'L',
                S::CurveTo { .. } => 'C',
                S::Quadratic { .. } => 'Q',
                S::ClosePath => 'Z',
            })
            .collect()
    }

    pub fn compatible(&self, o: &PathData) -> Result<(), String> {
        let (a, b) = (self.signature(), o.signature());
        if a == b {
            Ok(())
        } else {
            Err(format!(
                "different structures ({a} vs {b}): to morph, keep the same commands in the same order and change only the numbers"
            ))
        }
    }

    pub fn lerp(&self, o: &PathData, t: f64) -> PathData {
        let l = |a: f64, b: f64| a + (b - a) * t;
        PathData(
            self.0
                .iter()
                .zip(o.0.iter())
                .map(|(a, b)| match (*a, *b) {
                    (S::MoveTo { x, y }, S::MoveTo { x: x2, y: y2 }) => S::MoveTo {
                        x: l(x, x2),
                        y: l(y, y2),
                    },
                    (S::LineTo { x, y }, S::LineTo { x: x2, y: y2 }) => S::LineTo {
                        x: l(x, x2),
                        y: l(y, y2),
                    },
                    (
                        S::CurveTo {
                            x1,
                            y1,
                            x2,
                            y2,
                            x,
                            y,
                        },
                        S::CurveTo {
                            x1: a1,
                            y1: b1,
                            x2: a2,
                            y2: b2,
                            x: a,
                            y: b,
                        },
                    ) => S::CurveTo {
                        x1: l(x1, a1),
                        y1: l(y1, b1),
                        x2: l(x2, a2),
                        y2: l(y2, b2),
                        x: l(x, a),
                        y: l(y, b),
                    },
                    (
                        S::Quadratic { x1, y1, x, y },
                        S::Quadratic {
                            x1: a1,
                            y1: b1,
                            x: a,
                            y: b,
                        },
                    ) => S::Quadratic {
                        x1: l(x1, a1),
                        y1: l(y1, b1),
                        x: l(x, a),
                        y: l(y, b),
                    },
                    (a, _) => a,
                })
                .collect(),
        )
    }

    pub fn to_svg(&self) -> String {
        let n = |v: f64| fmt_num(v);
        let parts: Vec<String> = self
            .0
            .iter()
            .map(|s| match *s {
                S::MoveTo { x, y } => format!("M{} {}", n(x), n(y)),
                S::LineTo { x, y } => format!("L{} {}", n(x), n(y)),
                S::CurveTo {
                    x1,
                    y1,
                    x2,
                    y2,
                    x,
                    y,
                } => {
                    format!("C{} {} {} {} {} {}", n(x1), n(y1), n(x2), n(y2), n(x), n(y))
                }
                S::Quadratic { x1, y1, x, y } => format!("Q{} {} {} {}", n(x1), n(y1), n(x), n(y)),
                S::ClosePath => "Z".into(),
            })
            .collect();
        parts.join(" ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_bounds_and_morph() {
        let a = parse("M0 0 L10 0 Q10 10 0 10 Z").unwrap();
        let b = parse("m0 0 l20 0 q0 20 -20 20 z").unwrap();
        a.compatible(&b).unwrap();
        let m = a.lerp(&b, 0.5);
        assert_eq!(m.to_svg(), "M0 0 L15 0 Q15 15 0 15 Z");
        let r = a.bounds().unwrap();
        assert!((r.max[0] - 10.0).abs() < 1e-3);
        let c = parse("M0 0 L1 1").unwrap();
        assert!(a.compatible(&c).is_err());
        assert!(parse("L 1 2").is_err());
        assert!(parse("M 1 2 X").is_err());
    }

    #[test]
    fn arcs_are_supported() {
        let a = parse("M0 0 A5 5 0 0 1 10 0").unwrap();
        let r = a.bounds().unwrap();
        assert!(r.width() > 9.0);
    }
}
