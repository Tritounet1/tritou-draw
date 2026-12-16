//! Colors: `#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`, a few names (`black`, `white`,
//! `none`…) and `$name` palette references.

use std::collections::BTreeMap;

/// Non-premultiplied sRGB color, components in 0..1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rgba {
    pub r: f64,
    pub g: f64,
    pub b: f64,
    pub a: f64,
}

impl Rgba {
    pub const TRANSPARENT: Rgba = Rgba {
        r: 0.0,
        g: 0.0,
        b: 0.0,
        a: 0.0,
    };

    pub fn lerp(&self, o: &Rgba, t: f64) -> Rgba {
        let l = |a: f64, b: f64| a + (b - a) * t;
        Rgba {
            r: l(self.r, o.r),
            g: l(self.g, o.g),
            b: l(self.b, o.b),
            a: l(self.a, o.a),
        }
    }

    /// `#rrggbb` (alpha is written separately in the SVG).
    pub fn hex_rgb(&self) -> String {
        let c = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        format!("#{:02x}{:02x}{:02x}", c(self.r), c(self.g), c(self.b))
    }

    /// `#rrggbb`, or `#rrggbbaa` if alpha is not 1.
    pub fn hex(&self) -> String {
        let a = (self.a.clamp(0.0, 1.0) * 255.0).round() as u8;
        if a == 255 {
            self.hex_rgb()
        } else {
            format!("{}{:02x}", self.hex_rgb(), a)
        }
    }

    pub fn to_u8(&self) -> [u8; 4] {
        let c = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        [c(self.r), c(self.g), c(self.b), c(self.a)]
    }
}

const NAMED: &[(&str, &str)] = &[
    ("black", "#000000"),
    ("white", "#ffffff"),
    ("red", "#ff0000"),
    ("green", "#008000"),
    ("blue", "#0000ff"),
    ("yellow", "#ffff00"),
    ("gray", "#808080"),
    ("grey", "#808080"),
    ("orange", "#ffa500"),
    ("purple", "#800080"),
];

/// Reads a literal color (no palette).
pub fn parse_literal(s: &str) -> Result<Rgba, String> {
    let s = s.trim();
    if s.eq_ignore_ascii_case("none") || s.eq_ignore_ascii_case("transparent") {
        return Ok(Rgba::TRANSPARENT);
    }
    if let Some((_, hex)) = NAMED.iter().find(|(n, _)| n.eq_ignore_ascii_case(s)) {
        return parse_literal(hex);
    }
    let hex = s.strip_prefix('#').ok_or_else(|| {
        format!(
            "unrecognized color `{s}` (expected #rrggbb, #rrggbbaa, #rgb, a basic name or $palette)"
        )
    })?;
    let digit = |c: u8| -> Result<f64, String> {
        (c as char)
            .to_digit(16)
            .map(|d| d as f64)
            .ok_or_else(|| format!("color `{s}`: invalid hexadecimal digit"))
    };
    let b = hex.as_bytes();
    let (r, g, bl, a) = match b.len() {
        3 | 4 => {
            let v: Result<Vec<f64>, String> = b
                .iter()
                .map(|c| digit(*c).map(|d| d * 17.0 / 255.0))
                .collect();
            let v = v?;
            (v[0], v[1], v[2], if v.len() == 4 { v[3] } else { 1.0 })
        }
        6 | 8 => {
            let pair = |i: usize| -> Result<f64, String> {
                Ok((digit(b[i])? * 16.0 + digit(b[i + 1])?) / 255.0)
            };
            (
                pair(0)?,
                pair(2)?,
                pair(4)?,
                if b.len() == 8 { pair(6)? } else { 1.0 },
            )
        }
        _ => {
            return Err(format!("color `{s}`: invalid length (3, 4, 6 or 8 digits)"));
        }
    };
    Ok(Rgba { r, g, b: bl, a })
}

/// Reads a color, resolving `$name` in the palette.
pub fn parse(s: &str, palette: &BTreeMap<String, String>) -> Result<Rgba, String> {
    if let Some(name) = s.trim().strip_prefix('$') {
        let value = palette.get(name).ok_or_else(|| {
            let names: Vec<&str> = palette.keys().map(String::as_str).collect();
            format!(
                "unknown palette color `${name}`. Palette: {}",
                crate::error::list_names(names)
            )
        })?;
        if value.trim().starts_with('$') {
            return Err(format!(
                "palette entry `{name}` refers to another entry; give a literal color"
            ));
        }
        return parse_literal(value);
    }
    parse_literal(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_forms() {
        let p = BTreeMap::from([("skin".to_string(), "#f0c090".to_string())]);
        assert_eq!(parse("#fff", &p).unwrap().hex(), "#ffffff");
        assert_eq!(parse("#ff000080", &p).unwrap().hex(), "#ff000080");
        assert_eq!(parse("$skin", &p).unwrap().hex(), "#f0c090");
        assert_eq!(parse("none", &p).unwrap().a, 0.0);
        assert!(parse("$unknown", &p).unwrap_err().contains("skin"));
        assert!(parse("crimson", &p).is_err());
    }
}
