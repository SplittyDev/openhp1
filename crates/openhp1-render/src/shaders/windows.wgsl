
// Windows and the light that falls through them (`renderer/window_light.rs`),
// shared by surfaces and beams.
struct Window {
    // Texture coordinates of a point, projected back along the light.
    u: vec4<f32>,
    v: vec4<f32>,
    // Distance of a point from the glass along the light.
    depth: vec4<f32>,
    bounds: vec4<f32>,
    // `w` is the picture's layer.
    color: vec4<f32>,
    direction: vec4<f32>,
    // Light cast into the room; `w` is how much of it beams show.
    beam: vec4<f32>,
};

struct Windows {
    // The grid's corner; `w` is the size of a cell.
    origin: vec4<f32>,
    // Cells along each axis; `w` is zero without windows.
    size: vec4<f32>,
    windows: array<Window, 255>,
};

const WINDOW_RANGE = 2400.0;
const WINDOW_DEPTH_SIZE = 64.0;
const WINDOW_DEPTH_BIAS = 10.0;
const WINDOW_PICTURE_SIZE = 256.0;
const WINDOW_GLOW = 5.0;
// How fast the light's edges soften with distance from the glass.
const WINDOW_SPREAD = 0.03;

@group(2) @binding(15)
var<uniform> window_grid: Windows;

// Up to four windows per cell, counted from one.
@group(2) @binding(16)
var window_cells: texture_3d<u32>;

@group(2) @binding(17)
var window_pictures: texture_2d_array<f32>;

@group(2) @binding(18)
var window_depths: texture_2d_array<f32>;

@group(2) @binding(19)
var window_sampler: sampler;

// Keeps a sample of a window's picture at `level` inside the window. Pictures
// repeat, so one across the edge would show glass from the opposite side.
fn inside_window(window: Window, uv: vec2<f32>, level: f32) -> vec2<f32> {
    let extent = window.bounds.zw - window.bounds.xy;
    let margin = min(vec2(0.5 * exp2(ceil(level)) / WINDOW_PICTURE_SIZE), extent * 0.5);
    return clamp(uv, window.bounds.xy + margin, window.bounds.zw - margin);
}

// How much of the window a point `depth` from it sees past the walls.
fn window_visibility(window: Window, layer: i32, uv: vec2<f32>, edge: vec2<f32>, depth: f32) -> f32 {
    let extent = window.bounds.zw - window.bounds.xy;
    let center = (uv - window.bounds.xy) / extent * WINDOW_DEPTH_SIZE;
    let radius = max(edge / extent * WINDOW_DEPTH_SIZE * 0.5, vec2(0.5));
    var open = 0.0;
    for (var corner = 0u; corner < 4u; corner++) {
        let side = vec2(f32(corner & 1u), f32(corner >> 1u)) * 2.0 - vec2(1.0);
        open += 0.25 * window_open(layer, center + side * radius, depth);
    }
    return open;
}

fn window_open(layer: i32, texel: vec2<f32>, depth: f32) -> f32 {
    let position = texel - vec2(0.5);
    let base = vec2<i32>(floor(position));
    let fraction = position - floor(position);
    let last = vec2(i32(WINDOW_DEPTH_SIZE) - 1);
    var lit: array<f32, 4>;
    for (var corner = 0; corner < 4; corner++) {
        let at = clamp(base + vec2(corner & 1, corner >> 1u), vec2(0), last);
        let blocked = textureLoad(window_depths, at, layer, 0).r;
        lit[corner] = select(0.0, 1.0, depth <= blocked + WINDOW_DEPTH_BIAS);
    }
    return mix(mix(lit[0], lit[1], fraction.x), mix(lit[2], lit[3], fraction.x), fraction.y);
}
