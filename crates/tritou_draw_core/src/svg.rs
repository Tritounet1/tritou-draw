//! Writes an evaluated scene as SVG. The same SVG is used for the static export and for PNG
//! rendering (via resvg), which guarantees that both are identical.

use std::fmt::Write;

use crate::eval::{Frame, Node, RPaint, RStroke};
use crate::geom::fmt_num;
use crate::scene::{Cap, Join};

/// Helper overlays for previews.
#[derive(Clone, Debug, Default)]
pub struct Overlay {
    pub pivots: bool,
    /// Restricts the displayed pivots to these pieces (empty = all).
    pub pivot_only: Vec<String>,
    pub bounds: bool,
    pub highlight: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct SvgOptions {
    /// Scene JSON to embed in `<metadata>` (to reopen the SVG).
    pub embed_scene: Option<String>,
    pub overlay: Overlay,
}

pub(crate) const META_TAG: &str = "tritou-draw-scene";

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

struct Writer {
    defs: String,
    body: String,
    next_id: usize,
}

impl Writer {
    /// Internal identifier (gradient, blur, clipping). The leading `~` is forbidden in piece
    /// names, which produce `name` and `name~`: without it, a piece named `rg1` replaced the
    /// gradient `rg1`, and the shape painted with it disappeared.
    fn id(&mut self, prefix: &str) -> String {
        self.next_id += 1;
        format!("~{prefix}{}", self.next_id)
    }

    fn paint(&mut self, p: &RPaint, attr: &str) -> String {
        match p {
            RPaint::None => format!(" {attr}=\"none\""),
            RPaint::Color(c) => {
                let mut s = format!(" {attr}=\"{}\"", c.hex_rgb());
                if c.a < 1.0 {
                    let _ = write!(s, " {attr}-opacity=\"{}\"", fmt_num(c.a));
                }
                s
            }
            RPaint::Linear { from, to, stops } => {
                let id = self.id("lg");
                let _ = write!(
                    self.defs,
                    "<linearGradient id=\"{id}\" gradientUnits=\"userSpaceOnUse\" x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\">{}</linearGradient>",
                    fmt_num(from[0]),
                    fmt_num(from[1]),
                    fmt_num(to[0]),
                    fmt_num(to[1]),
                    stops_svg(stops)
                );
                format!(" {attr}=\"url(#{id})\"")
            }
            RPaint::Radial { c, r, focal, stops } => {
                let id = self.id("rg");
                let f = focal.unwrap_or(*c);
                let _ = write!(
                    self.defs,
                    "<radialGradient id=\"{id}\" gradientUnits=\"userSpaceOnUse\" cx=\"{}\" cy=\"{}\" r=\"{}\" fx=\"{}\" fy=\"{}\">{}</radialGradient>",
                    fmt_num(c[0]),
                    fmt_num(c[1]),
                    fmt_num(*r),
                    fmt_num(f[0]),
                    fmt_num(f[1]),
                    stops_svg(stops)
                );
                format!(" {attr}=\"url(#{id})\"")
            }
        }
    }

    fn stroke(&mut self, s: &RStroke) -> String {
        let mut out = self.paint(&s.paint, "stroke");
        if s.paint == RPaint::None {
            return out;
        }
        let _ = write!(out, " stroke-width=\"{}\"", fmt_num(s.width));
        let join = match s.join {
            Join::Miter => "miter",
            Join::Round => "round",
            Join::Bevel => "bevel",
        };
        let cap = match s.cap {
            Cap::Butt => "butt",
            Cap::Round => "round",
            Cap::Square => "square",
        };
        let _ = write!(out, " stroke-linejoin=\"{join}\" stroke-linecap=\"{cap}\"");
        if !s.dash.is_empty() {
            let d: Vec<String> = s.dash.iter().map(|v| fmt_num(*v)).collect();
            let _ = write!(out, " stroke-dasharray=\"{}\"", d.join(" "));
        }
        if s.opacity < 1.0 {
            let _ = write!(out, " stroke-opacity=\"{}\"", fmt_num(s.opacity));
        }
        out.push_str(if s.behind {
            " paint-order=\"stroke\""
        } else {
            " paint-order=\"normal\""
        });
        out
    }

    fn node(&mut self, n: &Node, frame: &Frame) {
        if !n.visible || n.opacity <= 0.0 {
            return;
        }
        let mut attrs = format!(" id=\"{}\"", esc(&n.name));
        if !n.local.is_identity() {
            let _ = write!(attrs, " transform=\"{}\"", n.local.to_svg());
        }
        if n.opacity < 1.0 {
            let _ = write!(attrs, " opacity=\"{}\"", fmt_num(n.opacity));
        }
        // Style: on the shape itself if the piece has one (children do not get it), otherwise on
        // the group (children inherit it).
        let mut style = String::new();
        if let Some(f) = &n.fill {
            style.push_str(&self.paint(f, "fill"));
        }
        if let Some(s) = &n.stroke {
            style.push_str(&self.stroke(s));
        }
        if n.shape.is_none() {
            attrs.push_str(&style);
        }
        if let Some(b) = n.blur
            && b > 0.0
        {
            let id = self.id("fl");
            let _ = write!(
                self.defs,
                "<filter id=\"{id}\" x=\"-50%\" y=\"-50%\" width=\"200%\" height=\"200%\"><feGaussianBlur stdDeviation=\"{}\"/></filter>",
                fmt_num(b)
            );
            let _ = write!(attrs, " filter=\"url(#{id})\"");
        }
        if let Some(clip_name) = &n.clip
            && let Some(target) = frame.find(clip_name)
            && let Some(shape) = &target.shape
            && let Some(inv) = n.world.invert()
        {
            // The clipPath is expressed in the frame of the clipped element (its own transform
            // included): map the shape of the clipping piece into it.
            let m = inv.then_apply(&target.world);
            let id = self.id("cp");
            let _ = write!(
                self.defs,
                "<clipPath id=\"{id}\" clipPathUnits=\"userSpaceOnUse\"><path transform=\"{}\" d=\"{}\"/></clipPath>",
                m.to_svg(),
                shape.to_svg()
            );
            let _ = write!(attrs, " clip-path=\"url(#{id})\"");
        }
        let _ = write!(self.body, "<g{attrs}>");
        if let Some(shape) = &n.shape {
            let _ = write!(
                self.body,
                "<path id=\"{}~\"{style} d=\"{}\"/>",
                esc(&n.name),
                shape.to_svg()
            );
        }
        for c in &n.children {
            self.node(c, frame);
        }
        self.body.push_str("</g>");
    }
}

fn stops_svg(stops: &[(f64, crate::color::Rgba)]) -> String {
    let mut s = String::new();
    for (at, c) in stops {
        let _ = write!(
            s,
            "<stop offset=\"{}\" stop-color=\"{}\"",
            fmt_num(*at),
            c.hex_rgb()
        );
        if c.a < 1.0 {
            let _ = write!(s, " stop-opacity=\"{}\"", fmt_num(c.a));
        }
        s.push_str("/>");
    }
    s
}

fn overlay_svg(frame: &Frame, o: &Overlay) -> String {
    let mut s = String::new();
    let unit = (frame.width.max(frame.height) as f64 / 128.0).max(1.0);
    frame.walk(&mut |n, _| {
        if !n.visible {
            return;
        }
        let hi = o.highlight.contains(&n.name);
        if (o.bounds || hi)
            && let Some(b) = n.bounds()
        {
            let color = if hi { "#ff2bd6" } else { "#00e5ff" };
            let _ = write!(
                s,
                "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" fill=\"none\" stroke=\"{color}\" stroke-width=\"{}\" stroke-dasharray=\"{} {}\"/>",
                fmt_num(b.min[0]), fmt_num(b.min[1]), fmt_num(b.width()), fmt_num(b.height()),
                fmt_num(unit * if hi { 1.0 } else { 0.5 }), fmt_num(unit * 2.0), fmt_num(unit)
            );
        }
        let wanted = o.pivots && (o.pivot_only.is_empty() || o.pivot_only.contains(&n.name));
        if wanted || hi {
            let p = n.world_pivot();
            let r = unit * 2.5;
            let color = if n.pivot_auto { "#ffd400" } else { "#ff3b30" };
            let _ = write!(
                s,
                "<g stroke=\"#000\" stroke-width=\"{w2}\"><path d=\"M{} {} H{} M{} {} V{}\"/></g><g stroke=\"{color}\" stroke-width=\"{w}\"><path d=\"M{} {} H{} M{} {} V{}\"/></g><circle cx=\"{}\" cy=\"{}\" r=\"{}\" fill=\"{color}\" stroke=\"#000\" stroke-width=\"{w}\"/>",
                fmt_num(p[0] - r), fmt_num(p[1]), fmt_num(p[0] + r), fmt_num(p[0]), fmt_num(p[1] - r), fmt_num(p[1] + r),
                fmt_num(p[0] - r), fmt_num(p[1]), fmt_num(p[0] + r), fmt_num(p[0]), fmt_num(p[1] - r), fmt_num(p[1] + r),
                fmt_num(p[0]), fmt_num(p[1]), fmt_num(unit * 0.8),
                w = fmt_num(unit * 0.5), w2 = fmt_num(unit * 1.2)
            );
        }
    });
    s
}

/// Complete SVG of an evaluated scene.
pub fn to_svg(frame: &Frame, opts: &SvgOptions) -> String {
    let mut w = Writer {
        defs: String::new(),
        body: String::new(),
        next_id: 0,
    };
    if let Some(bg) = &frame.background {
        let paint = w.paint(&RPaint::Color(*bg), "fill");
        let _ = write!(
            w.body,
            "<rect id=\"~background\" width=\"{}\" height=\"{}\"{paint}/>",
            frame.width, frame.height
        );
    }
    for r in &frame.roots {
        w.node(r, frame);
    }
    let overlay = &opts.overlay;
    if overlay.pivots || overlay.bounds || !overlay.highlight.is_empty() {
        w.body.push_str(&overlay_svg(frame, overlay));
    }
    let mut out = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{0}\" height=\"{1}\" viewBox=\"0 0 {0} {1}\">\n",
        frame.width, frame.height
    );
    if let Some(scene) = &opts.embed_scene {
        // The JSON is XML-escaped: no CDATA to protect.
        let _ = writeln!(out, "<metadata id=\"{META_TAG}\">{}</metadata>", esc(scene));
    }
    if !w.defs.is_empty() {
        let _ = writeln!(out, "<defs>{}</defs>", w.defs);
    }
    out.push_str(&w.body);
    out.push_str("\n</svg>\n");
    out
}

/// Extracts the scene JSON embedded in an SVG produced by the tool.
pub fn extract_scene(svg: &str) -> Option<String> {
    let start_tag = format!("<metadata id=\"{META_TAG}\">");
    let start = svg.find(&start_tag)? + start_tag.len();
    let end = start + svg[start..].find("</metadata>")?;
    Some(
        svg[start..end]
            .replace("&quot;", "\"")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&amp;", "&"),
    )
}
