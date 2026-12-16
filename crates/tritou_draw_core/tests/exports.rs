//! Exports: sheet metadata, readable GIF and APNG, embedded scene that can be reopened.

use tritou_draw_core::{Scene, export};

const SCENE: &str = r##"{"canvas": {"width": 32, "height": 24, "background": "#102030"},
  "palette": {"c": "#e8603c"},
  "layers": [{"name": "ball", "circle": {"c": [16, 12], "r": 5}, "fill": "$c"}],
  "clips": [
    {"name": "bounce", "duration": 0.5, "loop": true, "fps": 8, "tracks": [{"piece": "ball", "prop": "y", "keys": [[0, 0], [0.25, -5, "out"], [0.5, 0]]}]},
    {"name": "fall", "duration": 0.25, "fps": 8, "tracks": [{"piece": "ball", "prop": "opacity", "keys": [[0, 1], [0.25, 0]]}]}]}"##;

fn scene() -> Scene {
    Scene::from_json(SCENE).unwrap()
}

#[test]
fn spritesheet_layout_and_metadata() {
    let (png, meta) = export::spritesheet(&scene(), &[], 2.0, None, "s.png").unwrap();
    assert_eq!(meta["frame_width"], 64);
    assert_eq!(meta["frame_height"], 48);
    let clips = meta["clips"].as_array().unwrap();
    assert_eq!(
        clips[0]["frames"].as_array().unwrap().len(),
        4,
        "loop: 0.5 s × 8 fps, without duplicating the end"
    );
    assert_eq!(
        clips[1]["frames"].as_array().unwrap().len(),
        3,
        "no loop: the last pose is included"
    );
    assert_eq!(clips[1]["frames"][0]["y"], 48, "one row per clip");
    assert_eq!(meta["width"], 4 * 64);
    assert_eq!(meta["height"], 2 * 48);
    // The scene is embedded and reads back identically.
    let back = Scene::from_json(&export::embedded_scene(&png).unwrap()).unwrap();
    assert_eq!(back, scene());
}

#[test]
fn svg_embeds_the_scene() {
    let svg = export::svg(&scene(), None, 0.0).unwrap();
    assert!(svg.starts_with("<svg") && !svg.contains("<circle") && svg.contains("id=\"ball\""));
    let back = Scene::from_json(&export::embedded_scene(svg.as_bytes()).unwrap()).unwrap();
    assert_eq!(back, scene());
}

#[test]
fn gif_and_apng_are_readable() {
    let gif = export::gif(&scene(), Some("bounce"), 1.0, None).unwrap();
    let mut opts = gif::DecodeOptions::new();
    opts.set_color_output(gif::ColorOutput::RGBA);
    let mut d = opts.read_info(std::io::Cursor::new(&gif)).unwrap();
    let mut frames = 0;
    let mut total_delay = 0;
    while let Some(f) = d.read_next_frame().unwrap() {
        frames += 1;
        total_delay += f.delay as u32;
    }
    assert_eq!(frames, 4);
    assert!(
        (48..=52).contains(&total_delay),
        "total duration {total_delay} cs"
    );

    let apng = export::apng(&scene(), Some("bounce"), 1.0).unwrap();
    let r = png::Decoder::new(std::io::Cursor::new(&apng))
        .read_info()
        .unwrap();
    let ctl = r.info().animation_control().expect("acTL");
    assert_eq!(ctl.num_frames, 4);
    assert_eq!(ctl.num_plays, 0);
}

#[test]
fn palette_override_recolors() {
    let mut over = std::collections::BTreeMap::new();
    over.insert("c".to_string(), "#00ff00".to_string());
    let s = export::with_palette(&scene(), &over);
    let img = tritou_draw_core::render::render_frame(&s, None, 0.0, &Default::default()).unwrap();
    assert_eq!(img.get(16, 12), [0, 255, 0, 255]);
}

/// A piece can have any name without affecting the internal identifiers of the SVG.
#[test]
fn piece_names_never_collide_with_internal_ids() {
    let build = |names: [&str; 5]| {
        let mut text = r##"{"canvas": {"width": 64, "height": 64, "background": "#102030"},
          "symbols": {"eye": {"name": "eye", "circle": {"c": [0, 0], "r": 4},
            "fill": {"radial": {"c": [0, 0], "r": 4, "stops": [[0, "#fff"], [1, "#208040"]]}}}},
          "layers": [
            {"name": "N0", "rect": {"x": 4, "y": 4, "w": 56, "h": 56},
             "fill": {"radial": {"c": [32, 32], "r": 40, "stops": [[0, "#f00"], [1, "#00f"]]}},
             "stroke": {"color": {"linear": {"from": [0, 0], "to": [64, 0], "stops": [[0, "#ff0"], [1, "#0ff"]]}}, "width": 3}},
            {"name": "N1", "circle": {"c": [20, 20], "r": 8}, "fill": "#0f0", "blur": 1.5},
            {"name": "N2", "circle": {"c": [44, 20], "r": 9}, "fill": "#fff"},
            {"name": "N3", "rect": {"x": 40, "y": 10, "w": 20, "h": 20}, "fill": "#f0f", "clip": "N2"},
            {"name": "N4", "use": "eye", "pos": [30, 46]},
            {"name": "other", "use": "eye", "pos": [44, 46]}]}"##
            .to_string();
        for (i, n) in names.iter().enumerate() {
            text = text.replace(&format!("\"N{i}\""), &format!("\"{n}\""));
        }
        let s = Scene::from_json(&text).unwrap();
        tritou_draw_core::validate::validate(&s).unwrap();
        s
    };
    let pixels = |s: &Scene| {
        let img =
            tritou_draw_core::render::render_frame(s, None, 0.0, &Default::default()).unwrap();
        (0..64 * 64)
            .map(|i| img.get(i % 64, i / 64))
            .collect::<Vec<_>>()
    };
    let expected = pixels(&build(["a", "b", "c", "d", "e"]));
    // Every possible number for each family: gradients, blurs, clipping, background.
    for prefix in ["rg", "lg", "fl", "cp"] {
        for first in 1..=6 {
            let names: Vec<String> = (first..first + 4).map(|i| format!("{prefix}{i}")).collect();
            let s = build([&names[0], &names[1], &names[2], &names[3], "_background"]);
            assert!(
                pixels(&s) == expected,
                "render changed by the names {names:?}"
            );
            let svg = export::svg(&s, None, 0.0).unwrap();
            let mut ids: Vec<&str> = svg
                .split(" id=\"")
                .skip(1)
                .map(|p| p.split('"').next().unwrap())
                .collect();
            let n = ids.len();
            ids.sort();
            ids.dedup();
            assert_eq!(
                ids.len(),
                n,
                "duplicate identifiers with {names:?}: {ids:?}"
            );
        }
    }
}
