# tritou-draw

An animated 2D vector illustration tool built for AI agents, written in Rust: it draws **portraits, cards and icons**
from a readable JSON scene, animates them with **keyframed clips**, then exports PNG, SVG, sprite sheets, GIF and APNG.

It is the 2D sibling of [tritou-anim](https://github.com/Tritounet1/tritou-anim), which animates GLB models.

```
JSON scene (.t2d.json)  ──▶  tritou-draw  ──▶  PNG · SVG · sprite sheet + JSON · frames · GIF · APNG
                          CLI · MCP · library
```

<img src="examples/foot_soldier/foot_soldier_idle.gif" width="256" alt="Animated portrait of a foot soldier"> <img src="examples/flame_icon/flame_burn.gif" width="256" alt="Animated flame icon">

## Status: v0.1

| Done | Not yet |
|---|---|
| Shapes: rectangle, circle, ellipse, polygon, polyline, full SVG paths | Text (no embedded fonts) |
| Palette, linear and radial gradients, strokes, clipping, Gaussian blur | Greyscale masks, blend modes |
| Hierarchical pieces with pivots, reusable symbols | Editing a piece inside a symbol by its path |
| Clips: keyframes with easing, or periodic waves; path morphing | Morphing of `polygon` (only `path` today) |
| **Preview**: one image, or a labelled contact sheet of a clip | Onion skin in previews |
| **Check**: overflows, odd pivots, loops that do not close | |
| Exports: PNG, SVG, sprite sheet + JSON, frames, GIF, APNG | Direct Godot `.tres` SpriteFrames export |
| PNG and SVG exports embed the scene: they can be reopened and edited | |

## Installation

```sh
cargo install --git https://github.com/Tritounet1/tritou-draw --locked tritou_draw
# or, from a clone:
cargo install --path crates/tritou_draw
```

The binary is called `tritou-draw`. Only Rust is needed, no system library.

## CLI

```sh
tritou-draw new scene.t2d.json --width 256 --height 256
tritou-draw edit scene.t2d.json --ops ops.json                  # batch of operations, see below
tritou-draw inspect scene.t2d.json                              # tree of pieces, pivots, bounds (--json, --clip, --time)
tritou-draw check scene.t2d.json                                # exit code 1 on error (--json, --clip)
tritou-draw render scene.t2d.json -o image.png --scale 2        # one image (--clip, --time, --pivots, --bounds)
tritou-draw preview scene.t2d.json -o sheet.png --clip idle     # contact sheet (--frames, --times 0,0.5, --size)
tritou-draw export scene.t2d.json -f spritesheet --columns 8    # png, svg, spritesheet, frames, gif, apng
tritou-draw mcp                                                 # MCP server on stdio
```

Without `-o`, exports go next to the scene: `name.png`, `name.svg`, `name_sheet.png` + `name_sheet.json`,
`name_<clip>.gif`, `name_<clip>.apng.png`, `name_<clip>_frames/`.

`export --palette name=#rrggbb` (repeatable) replaces palette colors, to make color variants of one scene.

## Examples

* [`examples/foot_soldier`](examples/foot_soldier/foot_soldier.t2d.json): portrait of a foot soldier, clip `idle`
  (flowing cape, breathing, blinking), with its sprite sheet;
* [`examples/flame_icon`](examples/flame_icon/flame.t2d.json): flame icon, clip `burn` (morphed paths, pulsing glow,
  rising embers made from a symbol).

```sh
tritou-draw preview examples/foot_soldier/foot_soldier.t2d.json -o idle.png --clip idle --frames 8
tritou-draw export examples/foot_soldier/foot_soldier.t2d.json -f png --scale 2 --palette cape=#7a2a9a -o purple.png
tritou-draw export examples/flame_icon/flame.t2d.json -f gif --scale 2 -o flame.gif
```

## MCP

```sh
claude mcp add tritou-draw -- /path/to/tritou-draw mcp
```

| Tool | Purpose |
|---|---|
| `scene_new` | Creates an empty scene (path, size, background, palette) and saves it |
| `scene_open` | Opens a `.t2d.json`, or an exported PNG / SVG (embedded scene) |
| `scene_save` | Saves, or "saves as" with `path` |
| `scene_get` | JSON source of the scene, a piece, a clip or a symbol |
| `scene_set` | Replaces the whole scene (validated) and returns a preview |
| `scene_edit` | Several operations at once, all or nothing |
| `scene_inspect` | Tree of pieces: type, bounds and pivot in canvas coordinates, tracks |
| `set_pivot` | Places a pivot by anchor or canvas point without moving the piece |
| `parent` | Attaches a piece to another one, or makes it a layer, without moving it |
| `clip` | Creates or replaces a clip and returns the check warnings for it |
| `remove_clip` | Deletes a clip |
| `preview` | Image of the rest pose, of one instant, or contact sheet of a clip |
| `check` | Validation errors and quality warnings |
| `export` | Same formats as the CLI |
| `undo` | Reverts the last change (up to 50) |

The server sends its instructions to the model on initialization (conventions, order of work). Every change is saved
to the scene file at once. Order of work: draw, look at the preview, set pivots and hierarchy **before** animating,
create the clip, preview and check it, then export.

## Scene format

```json
{
  "version": 1,
  "canvas": { "width": 256, "height": 256, "background": "#20242c" },
  "palette": { "skin": "#f2c49b" },
  "symbols": { "eye": { "name": "eye", "circle": { "c": [0, 0], "r": 4 }, "fill": "#1a1620" } },
  "layers": [
    { "name": "head", "pivot": [128, 168], "children": [
      { "name": "face", "circle": { "c": [128, 128], "r": 40 }, "fill": "$skin",
        "stroke": { "color": "#1a1620", "width": 4, "behind": true } },
      { "name": "eye_l", "use": "eye", "pos": [114, 122] },
      { "name": "eye_r", "use": "eye", "pos": [142, 122] }
    ] }
  ],
  "clips": [
    { "name": "idle", "duration": 2, "loop": true, "fps": 12, "tracks": [
      { "piece": "head", "prop": "rot", "wave": { "amp": 3, "period": 2 } },
      { "piece": "head", "prop": "y", "keys": [[0, 0], [1, -3, "smooth"], [2, 0, "smooth"]] }
    ] }
  ]
}
```

Canvas pixels, origin at the top left, **y down**, `rot` in degrees, **positive = clockwise**. Drawing order is list
order: the first item is at the back, and children are drawn after their parent.

### Pieces

| Field | Purpose |
|---|---|
| `name` | Unique name (no `/` or `~`) |
| **at most one shape** | `rect {x, y, w, h, r?}`, `circle {c, r}`, `ellipse {c, r: [rx, ry]}`, `polygon [[x, y]…]`, `polyline [[x, y]…]`, `path "M… C… Z"`, `use "symbol"`. Without a shape, the piece is a **group** |
| `fill` | `"#rrggbb"`, `"#rrggbbaa"`, `"$palette"`, `"none"`, `{"linear": {from, to, stops}}` or `{"radial": {c, r, focal?, stops}}`; a stop is `[position, color]` or `[position, color, opacity]` |
| `stroke` | A color, or `{color, width, join, cap, dash, opacity, behind}`. `behind: true` draws it under the fill, like a cartoon outline |
| `pos`, `pivot`, `rot`, `scale` | Local transform. `scale` is a number or `[sx, sy]` (`[-1, 1]` mirrors). The default pivot is the center of the piece |
| `opacity`, `visible` | Group opacity (0 to 1); hidden piece (it can still clip others) |
| `clip` | Name of another piece whose shape clips this one and its children |
| `blur` | Gaussian blur, standard deviation in pixels |
| `children`, `note` | Child pieces; free comment |

The style of a **shape** applies only to itself; the style of a **group** is inherited by its children. A shape
without `fill` is black. The children of a symbol instance are named `<instance>/<child>` and can be animated.

### Clips

A track animates one property of a piece, with `keys` (`[t, v]` or `[t, v, "ease"]`, the easing applies to the segment
that **starts** at the key) or with `wave: {amp, period?, phase?, center?}`.

| `prop` | Effect |
|---|---|
| `x`, `y`, `rot` | added to the rest value |
| `scale`, `sx`, `sy`, `opacity` | multiply the rest value |
| `fill`, `stroke_color`, `stroke_width`, `visible` | replace the value |
| `path` | morphing: same sequence of commands, only the numbers change |

Easings: `linear`, `step`, `smooth`, `in`, `out`, `in_out`, `quad_in|out|in_out`, `sine_in|out|in_out`,
`back_in|out|in_out`, `elastic_out`, `bounce_out`.

A looping clip must end the way it starts (full turns count as closed), otherwise `check` warns. A wave whose period
divides the duration always closes.

## Operations

`edit --ops` and `scene_edit` take the same operations: a list, or `{"ops": [...]}`. A batch is all or nothing.

```json
[
  { "op": "palette", "set": { "leaf": "#4f9a3a" } },
  { "op": "add", "piece": { "name": "leaf", "ellipse": { "c": [128, 90], "r": [14, 30] }, "fill": "$leaf" } },
  { "op": "set", "name": "leaf", "props": { "opacity": 0.9 } },
  { "op": "set_pivot", "name": "leaf", "anchor": "bottom" },
  { "op": "clip", "name": "sway", "duration": 2, "loop": true, "tracks": [
    { "piece": "leaf", "prop": "rot", "wave": { "amp": 8 } }
  ] }
]
```

Others: `remove`, `rename`, `move`, `canvas`, `symbol`, `clip_props`, `remove_clip`, `track`, `remove_track`.

## In Godot

The sprite sheet comes with a JSON file that gives each clip's `name`, `fps`, `loop` and `frames` (`x`, `y`, `w`, `h`,
`duration`). To load it in an `AnimatedSprite2D` (Godot 4):

```gdscript
static func load_sprite_frames(json_path: String) -> SpriteFrames:
	var meta: Dictionary = JSON.parse_string(FileAccess.get_file_as_string(json_path))
	var sheet: Texture2D = load(json_path.get_base_dir().path_join(meta["image"]))
	var frames := SpriteFrames.new()
	frames.remove_animation("default")
	for clip in meta["clips"]:
		var clip_name: String = clip["name"]
		frames.add_animation(clip_name)
		frames.set_animation_speed(clip_name, clip["fps"])
		frames.set_animation_loop(clip_name, clip["loop"])
		for f in clip["frames"]:
			var atlas := AtlasTexture.new()
			atlas.atlas = sheet
			atlas.region = Rect2(f["x"], f["y"], f["w"], f["h"])
			frames.add_frame(clip_name, atlas)
	return frames
```

## Development

```sh
cargo test          # core, MCP end to end, reference renders, exports
cargo clippy --all-targets
T2D_REGEN=1 cargo test --test reference   # regenerates the reference images after an intended change
```

`crates/tritou_draw_core` holds the scene model, rendering and exports, without file access; `crates/tritou_draw` is
the CLI and the MCP server. PNG images are rendered from the SVG output (with resvg), so both always match.

## License

[MIT](LICENSE).
