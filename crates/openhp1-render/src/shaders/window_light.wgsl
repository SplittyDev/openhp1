
// Windows and the light that falls through them (`renderer/window_light.rs`).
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
    // Light cast into the room.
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

// Light from windows onto this pixel, or out of it where it is glass, as
// linear light that scales a linear surface colour.
fn window_light(input: VertexOutput) -> vec3<f32> {
    let world = input.lighting_index != 0xffffffffu;
    if window_grid.size.w == 0.0 || input.environment_color.r >= 0.0
        || (!world && (input.flags & VERTEX_INDIRECT_LIGHT) == 0u) {
        return vec3(0.0);
    }
    let cell = vec3<i32>(floor((input.world_position - window_grid.origin.xyz) / window_grid.origin.w));
    if any(cell < vec3(0)) || any(cell >= vec3<i32>(window_grid.size.xyz)) {
        return vec3(0.0);
    }
    let near = textureLoad(window_cells, cell, 0);
    if near.x == 0u {
        return vec3(0.0);
    }
    let normal = input.world_normal * inverseSqrt(max(dot(input.world_normal, input.world_normal), 0.00000001))
        * min(input.normal_length, 1.0);
    let point = vec4(input.world_position, 1.0);
    // Detail finer than a pixel would shimmer.
    let pixel = distance(camera.camera_position.xyz, input.world_position) * 0.0012;
    var light = vec3(0.0);
    for (var slot = 0u; slot < 4u; slot++) {
        if near[slot] == 0u {
            break;
        }
        let index = near[slot] - 1u;
        let window = window_grid.windows[index];
        let depth = dot(window.depth, point);
        let uv = vec2(dot(window.u, point), dot(window.v, point));
        let scale = vec2(length(window.u.xyz), length(window.v.xyz));
        if world && abs(depth) < 1.5 && dot(normal, normalize(window.depth.xyz)) > 0.95 {
            if all(uv >= window.bounds.xy - scale) && all(uv <= window.bounds.zw + scale) {
                let level = log2(max(pixel * max(scale.x, scale.y) * WINDOW_PICTURE_SIZE, 1.0));
                let through = textureSampleLevel(window_pictures, window_sampler, uv, i32(window.color.w), level).a;
                light += window.color.rgb * through * WINDOW_GLOW;
            }
            continue;
        }
        let facing = -dot(normal, window.direction.xyz);
        if facing <= 0.0 || depth <= 1.0 || depth >= WINDOW_RANGE {
            continue;
        }
        let softness = max(1.5 + depth * WINDOW_SPREAD, pixel);
        let edge = scale * softness;
        let inside = smoothstep(window.bounds.xy - edge, window.bounds.xy + edge, uv)
            * (vec2(1.0) - smoothstep(window.bounds.zw - edge, window.bounds.zw + edge, uv));
        if inside.x * inside.y <= 0.0 {
            continue;
        }
        let reach = depth / WINDOW_RANGE;
        let left = 1.0 - reach * reach * reach * reach;
        light += window.beam.rgb * window_picture(window, uv, edge)
            * window_visibility(window, i32(index), uv, edge, depth)
            * (inside.x * inside.y * facing * left);
    }
    return light;
}

// The window's picture blurred over `edge`. Several samples of a finer copy
// hide the squares a single coarse one would show.
fn window_picture(window: Window, uv: vec2<f32>, edge: vec2<f32>) -> vec3<f32> {
    let level = max(log2(max(edge.x, edge.y) * WINDOW_PICTURE_SIZE) - 0.5, 0.0);
    var total = vec3(0.0);
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let weight = f32((2 - abs(x)) * (2 - abs(y))) / 16.0;
            total += weight * textureSampleLevel(
                window_pictures,
                window_sampler,
                uv + vec2(f32(x), f32(y)) * edge * 0.5,
                i32(window.color.w),
                level,
            ).rgb;
        }
    }
    return total;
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
