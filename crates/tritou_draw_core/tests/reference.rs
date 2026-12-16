//! Reference renders: small images compared pixel by pixel with a tolerance.
//! Regenerate them after an intended change: `T2D_REGEN=1 cargo test --test reference`.

use std::path::PathBuf;

use tritou_draw_core::Scene;
use tritou_draw_core::render::{self, FrameOptions, Image};

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/reference")
}

fn decode(bytes: &[u8]) -> Image {
    let mut r = png::Decoder::new(std::io::Cursor::new(bytes))
        .read_info()
        .unwrap();
    let mut buf = vec![0; r.output_buffer_size().unwrap()];
    let info = r.next_frame(&mut buf).unwrap();
    assert_eq!(info.color_type, png::ColorType::Rgba);
    buf.truncate(info.buffer_size());
    Image {
        width: info.width,
        height: info.height,
        data: buf,
    }
}

fn compare(name: &str, img: &Image) {
    let path = dir().join(format!("{name}.png"));
    if std::env::var("T2D_REGEN").is_ok() || !path.exists() {
        std::fs::create_dir_all(dir()).unwrap();
        std::fs::write(&path, img.to_png()).unwrap();
        return;
    }
    let reference = decode(&std::fs::read(&path).unwrap());
    assert_eq!(
        (reference.width, reference.height),
        (img.width, img.height),
        "{name}: size"
    );
    let mut total = 0u64;
    let mut worst = 0u8;
    for (a, b) in reference.data.iter().zip(&img.data) {
        let d = a.abs_diff(*b);
        total += d as u64;
        worst = worst.max(d);
    }
    let mean = total as f64 / img.data.len() as f64;
    assert!(
        mean < 0.5 && worst < 64,
        "{name}: mean difference {mean:.3}, max {worst} (T2D_REGEN=1 to regenerate if intended)"
    );
}

const SHAPES: &str = r##"{"canvas": {"width": 64, "height": 64, "background": "#20242c"},
  "palette": {"a": "#e8603c"},
  "layers": [{"name": "l", "children": [
    {"name": "r", "rect": {"x": 4, "y": 4, "w": 26, "h": 18, "r": 5}, "fill": {"linear": {"from": [4, 0], "to": [30, 0], "stops": [[0, "#3c8ce8"], [1, "#1a3a70"]]}},
     "stroke": {"color": "#000", "width": 2, "behind": true}},
    {"name": "c", "circle": {"c": [46, 14], "r": 10}, "fill": {"radial": {"c": [46, 14], "r": 10, "focal": [43, 11], "stops": [[0, "#fff"], [1, "$a"]]}}},
    {"name": "e", "ellipse": {"c": [16, 42], "r": [12, 7]}, "fill": "#7bb83f", "rot": 30},
    {"name": "p", "polygon": [[36, 30], [60, 40], [40, 60]], "fill": "#e2b85c", "stroke": {"color": "#fff", "width": 1.5, "join": "miter"}},
    {"name": "q", "path": "M4 60 C14 50 24 62 34 54", "fill": "none", "stroke": {"color": "#ff2bd6", "width": 2, "dash": [3, 2]}},
    {"name": "shadow", "rect": {"x": 36, "y": 40, "w": 30, "h": 30}, "fill": "#00000080", "clip": "p"},
    {"name": "blurred", "circle": {"c": [46, 14], "r": 4}, "fill": "#fff", "blur": 2, "opacity": 0.8}]}]}"##;

const ANIMATED: &str = r##"{"canvas": {"width": 48, "height": 48},
  "symbols": {"blade": {"name": "blade", "rect": {"x": 0, "y": -3, "w": 16, "h": 6, "r": 3}, "fill": "#34d6d6", "pivot": [0, 0]}},
  "layers": [{"name": "rotor", "pivot": [24, 24], "children": [
    {"name": "p1", "use": "blade", "pos": [24, 24]},
    {"name": "p2", "use": "blade", "pos": [24, 24], "rot": 120},
    {"name": "p3", "use": "blade", "pos": [24, 24], "rot": 240},
    {"name": "hub", "circle": {"c": [24, 24], "r": 4}, "fill": "#e2b85c"}]}],
  "clips": [{"name": "spin", "duration": 1, "loop": true, "tracks": [
    {"piece": "rotor", "prop": "rot", "keys": [[0, 0], [1, 120]]},
    {"piece": "hub", "prop": "fill", "keys": [[0, "#e2b85c"], [0.5, "#ff4a1c"], [1, "#e2b85c"]]}]}]}"##;

#[test]
fn reference_shapes() {
    let s = Scene::from_json(SHAPES).unwrap();
    tritou_draw_core::validate::validate(&s).unwrap();
    compare(
        "shapes",
        &render::render_frame(&s, None, 0.0, &FrameOptions::default()).unwrap(),
    );
}

#[test]
fn reference_animation_frames() {
    let s = Scene::from_json(ANIMATED).unwrap();
    for t in [0.0, 0.25, 0.5] {
        let img = render::render_frame(
            &s,
            Some("spin"),
            t,
            &FrameOptions {
                scale: 2.0,
                ..Default::default()
            },
        )
        .unwrap();
        compare(&format!("rotor_{}", (t * 100.0) as u32), &img);
    }
    // The loop closes: t=1 gives the same image as t=0 (120° rotation of a 3-blade rotor).
    let a = render::render_frame(&s, Some("spin"), 0.0, &FrameOptions::default()).unwrap();
    let b = render::render_frame(&s, Some("spin"), 0.999_999, &FrameOptions::default()).unwrap();
    let diff: u64 = a
        .data
        .iter()
        .zip(&b.data)
        .map(|(x, y)| x.abs_diff(*y) as u64)
        .sum();
    assert!((diff as f64 / a.data.len() as f64) < 0.5);
}

#[test]
fn transparent_pixels_are_not_premultiplied() {
    let s = Scene::from_json(r##"{"canvas": {"width": 8, "height": 8}, "layers": [{"name": "a", "rect": {"x": 0, "y": 0, "w": 8, "h": 8}, "fill": "#ff8000", "opacity": 0.5}]}"##).unwrap();
    let img = render::render_frame(&s, None, 0.0, &FrameOptions::default()).unwrap();
    let px = img.get(4, 4);
    assert!(
        px[0] >= 250 && (126..=130).contains(&px[1]) && (126..=130).contains(&px[3]),
        "{px:?}"
    );
}
