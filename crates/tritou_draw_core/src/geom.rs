//! Small 2D affine algebra (SVG convention: x to the right, y down, angles in degrees,
//! positive clockwise on screen).

use serde::Serialize;

/// Affine matrix `[a b c d e f]`, like the SVG attribute `matrix(a,b,c,d,e,f)`:
/// x' = a·x + c·y + e, y' = b·x + d·y + f.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Affine(pub [f64; 6]);

impl Default for Affine {
    fn default() -> Self {
        Affine::IDENTITY
    }
}

impl Affine {
    pub const IDENTITY: Affine = Affine([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);

    pub fn translate(x: f64, y: f64) -> Affine {
        Affine([1.0, 0.0, 0.0, 1.0, x, y])
    }

    pub fn rotate_deg(deg: f64) -> Affine {
        let (s, c) = deg.to_radians().sin_cos();
        Affine([c, s, -s, c, 0.0, 0.0])
    }

    pub fn scale(sx: f64, sy: f64) -> Affine {
        Affine([sx, 0.0, 0.0, sy, 0.0, 0.0])
    }

    /// `self * other`: applies `other` first, then `self`.
    pub fn then_apply(&self, other: &Affine) -> Affine {
        let [a1, b1, c1, d1, e1, f1] = self.0;
        let [a2, b2, c2, d2, e2, f2] = other.0;
        Affine([
            a1 * a2 + c1 * b2,
            b1 * a2 + d1 * b2,
            a1 * c2 + c1 * d2,
            b1 * c2 + d1 * d2,
            a1 * e2 + c1 * f2 + e1,
            b1 * e2 + d1 * f2 + f1,
        ])
    }

    pub fn apply(&self, p: [f64; 2]) -> [f64; 2] {
        let [a, b, c, d, e, f] = self.0;
        [a * p[0] + c * p[1] + e, b * p[0] + d * p[1] + f]
    }

    /// Applies only the linear part (for vectors).
    pub fn apply_vec(&self, v: [f64; 2]) -> [f64; 2] {
        let [a, b, c, d, _, _] = self.0;
        [a * v[0] + c * v[1], b * v[0] + d * v[1]]
    }

    pub fn determinant(&self) -> f64 {
        self.0[0] * self.0[3] - self.0[1] * self.0[2]
    }

    pub fn invert(&self) -> Option<Affine> {
        let det = self.determinant();
        if det.abs() < 1e-12 {
            return None;
        }
        let [a, b, c, d, e, f] = self.0;
        let ia = d / det;
        let ib = -b / det;
        let ic = -c / det;
        let id = a / det;
        Some(Affine([
            ia,
            ib,
            ic,
            id,
            -(ia * e + ic * f),
            -(ib * e + id * f),
        ]))
    }

    /// Mean scale factor (for stroke width in bounds).
    pub fn mean_scale(&self) -> f64 {
        self.determinant().abs().sqrt()
    }

    pub fn is_identity(&self) -> bool {
        self.0
            .iter()
            .zip(Affine::IDENTITY.0.iter())
            .all(|(a, b)| (a - b).abs() < 1e-9)
    }

    /// Decomposes the linear part into a rotation (degrees) then a scale `[sx, sy]`, and also
    /// returns the residual shear (0 if the matrix is a pure rotation-scale).
    pub fn decompose(&self) -> (f64, [f64; 2], f64) {
        let [a, b, c, d, _, _] = self.0;
        let sx = (a * a + b * b).sqrt();
        let rot = b.atan2(a);
        let det = a * d - b * c;
        let sy = if sx.abs() < 1e-12 { 0.0 } else { det / sx };
        // Expected y column for a pure rotation-scale: (-sin, cos) * sy.
        let (s, co) = rot.sin_cos();
        let shear = ((c + s * sy).powi(2) + (d - co * sy).powi(2)).sqrt();
        (rot.to_degrees(), [sx, sy], shear)
    }

    pub fn to_svg(&self) -> String {
        let v: Vec<String> = self.0.iter().map(|x| fmt_num(*x)).collect();
        format!("matrix({})", v.join(" "))
    }
}

/// Axis-aligned rectangle.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Rect {
    pub min: [f64; 2],
    pub max: [f64; 2],
}

impl Rect {
    pub fn from_points(points: impl IntoIterator<Item = [f64; 2]>) -> Option<Rect> {
        let mut it = points.into_iter();
        let first = it.next()?;
        let mut r = Rect {
            min: first,
            max: first,
        };
        for p in it {
            r.include(p);
        }
        Some(r)
    }

    pub fn include(&mut self, p: [f64; 2]) {
        self.min[0] = self.min[0].min(p[0]);
        self.min[1] = self.min[1].min(p[1]);
        self.max[0] = self.max[0].max(p[0]);
        self.max[1] = self.max[1].max(p[1]);
    }

    pub fn union(a: Option<Rect>, b: Option<Rect>) -> Option<Rect> {
        match (a, b) {
            (Some(mut a), Some(b)) => {
                a.include(b.min);
                a.include(b.max);
                Some(a)
            }
            (a, None) => a,
            (None, b) => b,
        }
    }

    pub fn width(&self) -> f64 {
        self.max[0] - self.min[0]
    }

    pub fn height(&self) -> f64 {
        self.max[1] - self.min[1]
    }

    pub fn center(&self) -> [f64; 2] {
        [
            (self.min[0] + self.max[0]) / 2.0,
            (self.min[1] + self.max[1]) / 2.0,
        ]
    }

    pub fn inflate(&self, d: f64) -> Rect {
        Rect {
            min: [self.min[0] - d, self.min[1] - d],
            max: [self.max[0] + d, self.max[1] + d],
        }
    }

    pub fn corners(&self) -> [[f64; 2]; 4] {
        [
            self.min,
            [self.max[0], self.min[1]],
            self.max,
            [self.min[0], self.max[1]],
        ]
    }

    /// Bounding box of this rectangle once transformed.
    pub fn transformed(&self, m: &Affine) -> Rect {
        Rect::from_points(self.corners().map(|p| m.apply(p))).expect("4 corners")
    }

    pub fn rounded(&self) -> Rect {
        let r = |v: f64| (v * 100.0).round() / 100.0;
        Rect {
            min: [r(self.min[0]), r(self.min[1])],
            max: [r(self.max[0]), r(self.max[1])],
        }
    }
}

/// Short number for the SVG and the messages (no `-0`, at most 4 decimals).
pub fn fmt_num(x: f64) -> String {
    let r = (x * 10000.0).round() / 10000.0;
    if r == 0.0 {
        return "0".into();
    }
    let s = format!("{r:.4}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    s.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compose_and_invert() {
        let m = Affine::translate(10.0, 5.0)
            .then_apply(&Affine::rotate_deg(30.0))
            .then_apply(&Affine::scale(2.0, 3.0));
        let inv = m.invert().unwrap();
        let p = inv.apply(m.apply([3.0, -4.0]));
        assert!((p[0] - 3.0).abs() < 1e-9 && (p[1] + 4.0).abs() < 1e-9);
        let (rot, s, shear) = m.decompose();
        assert!((rot - 30.0).abs() < 1e-9, "{rot}");
        assert!(
            (s[0] - 2.0).abs() < 1e-9 && (s[1] - 3.0).abs() < 1e-9,
            "{s:?}"
        );
        assert!(shear < 1e-9);
    }

    #[test]
    fn rotation_is_clockwise_on_screen() {
        // y down: rotating (1,0) by 90° gives (0,1), which points down.
        let p = Affine::rotate_deg(90.0).apply([1.0, 0.0]);
        assert!(p[0].abs() < 1e-9 && (p[1] - 1.0).abs() < 1e-9);
    }

    #[test]
    fn numbers_are_short() {
        assert_eq!(fmt_num(1.0), "1");
        assert_eq!(fmt_num(-0.00001), "0");
        assert_eq!(fmt_num(2.5), "2.5");
        assert_eq!(fmt_num(1.0 / 3.0), "0.3333");
    }
}
