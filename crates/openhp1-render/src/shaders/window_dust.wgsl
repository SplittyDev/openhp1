
// Dust that drifts through the air (`renderer/window_dust.rs`). Follows
// `windows.wgsl`.
struct Lamp {
    // `w` is how far the lamp reaches.
    position: vec4<f32>,
    // `w` is the lamp's tile in `lamp_reach`, or below zero without one.
    color: vec4<f32>,
};

struct Dust {
    view_projection: mat4x4<f32>,
    // `w` is the time in seconds.
    camera: vec4<f32>,
    // Clip-space size of a unit at distance one, the height of a pixel there,
    // and the number of lamps.
    view: vec4<f32>,
    lamps: array<Lamp, 32>,
};

@group(0) @binding(0)
var<uniform> dust: Dust;

@group(0) @binding(1)
var scene_depth: texture_depth_2d;

// How far each lamp's light gets in every direction.
@group(0) @binding(2)
var lamp_reach: texture_2d<f32>;

// Motes fill a box around the camera and wrap around its sides.
const DUST_BOX = 900.0;
const DUST_BRIGHTNESS = 0.8;
const DUST_LIMIT = 0.7;
const LAMP_TILE = 16.0;
const LAMP_TILES_ACROSS = 64;

struct DustVertex {
    @builtin(position) position: vec4<f32>,
    @location(0) corner: vec2<f32>,
    @location(1) @interpolate(flat) light: vec3<f32>,
};

@vertex
fn vertex_dust(
    @builtin(vertex_index) vertex_index: u32,
    @builtin(instance_index) mote: u32,
) -> DustVertex {
    var output: DustVertex;
    // Outside the view, so unlit motes draw nothing.
    output.position = vec4(2.0, 2.0, 2.0, 1.0);
    let place = random3(mote * 2u);
    let nature = random3(mote * 2u + 1u);
    let time = dust.camera.w;
    // A slow common draught, and each mote's own wandering.
    var drift = vec3(1.6, -1.1, 0.9) * (0.4 + nature.x) * time;
    drift += sin(time * (0.09 + 0.16 * nature.yzx) + nature * 40.0) * 14.0;
    drift += sin(time * (0.35 + 0.4 * nature.zxy) + place * 40.0) * 2.5;
    let camera = dust.camera.xyz;
    let offset = (fract(place + (drift - camera) / DUST_BOX) - vec3(0.5)) * DUST_BOX;
    let distance = length(offset);
    let clip = dust.view_projection * vec4(camera + offset, 1.0);
    let fade = smoothstep(20.0, 80.0, distance) * (1.0 - smoothstep(0.32, 0.5, distance / DUST_BOX));
    if fade <= 0.0 || clip.w <= 0.0 || any(abs(clip.xy) > vec2(clip.w * 1.05)) {
        return output;
    }
    let point = camera + offset;
    let light = window_air_light(point) + lamp_light(point);
    // Motes turn slowly and catch the light; a few are much brighter.
    let glint = 0.55 + 0.45 * sin(time * (0.5 + 1.2 * nature.y) + nature.z * 40.0);
    let strength = fade * glint * (0.25 + 1.75 * nature.z * nature.z * nature.z);
    let radius = 0.22 + 0.3 * nature.y;
    // A mote smaller than a pixel would flicker. It stays a pixel wide and
    // gets dimmer instead.
    let least = dust.view.z * clip.w * 1.2;
    let shown = max(radius, least);
    let thin = radius / shown;
    output.light = light * (strength * DUST_BRIGHTNESS * mix(thin, thin * thin, 0.5));
    // Keeps motes close to a lamp from turning into hard white dots.
    let peak = max(max(output.light.r, output.light.g), output.light.b);
    output.light /= 1.0 + peak / DUST_LIMIT;
    if max(max(output.light.r, output.light.g), output.light.b) < 0.004 {
        return output;
    }
    // One triangle around the mote's disc.
    let corners = array<vec2<f32>, 3>(vec2(-1.7320508, -1.0), vec2(1.7320508, -1.0), vec2(0.0, 2.0));
    output.corner = corners[vertex_index];
    output.position = clip + vec4(output.corner * shown * 2.0 * dust.view.xy, 0.0, 0.0);
    return output;
}

@fragment
fn fragment_dust(input: DustVertex) -> @location(0) vec4<f32> {
    let edge = 1.0 - dot(input.corner, input.corner);
    if edge <= 0.0 || textureLoad(scene_depth, vec2<i32>(input.position.xy), 0) < input.position.z {
        discard;
    }
    return vec4(input.light * edge * edge * edge, 0.0);
}

// Light of the windows that shine on a point in the air.
fn window_air_light(position: vec3<f32>) -> vec3<f32> {
    let cell = vec3<i32>(floor((position - window_grid.origin.xyz) / window_grid.origin.w));
    if any(cell < vec3(0)) || any(cell >= vec3<i32>(window_grid.size.xyz)) {
        return vec3(0.0);
    }
    let near = textureLoad(window_cells, cell, 0);
    let point = vec4(position, 1.0);
    var light = vec3(0.0);
    for (var slot = 0u; slot < 4u; slot++) {
        if near[slot] == 0u {
            break;
        }
        let index = near[slot] - 1u;
        let window = window_grid.windows[index];
        let depth = dot(window.depth, point);
        if depth <= 0.0 || depth >= WINDOW_RANGE {
            continue;
        }
        let uv = vec2(dot(window.u, point), dot(window.v, point));
        let edge = vec2(length(window.u.xyz), length(window.v.xyz)) * (3.0 + depth * WINDOW_SPREAD);
        let inside = smoothstep(window.bounds.xy - edge, window.bounds.xy + edge, uv)
            * (vec2(1.0) - smoothstep(window.bounds.zw - edge, window.bounds.zw + edge, uv));
        let texel = (uv - window.bounds.xy) / (window.bounds.zw - window.bounds.xy) * WINDOW_DEPTH_SIZE;
        let level = max(log2(max(edge.x, edge.y) * WINDOW_PICTURE_SIZE), 0.0);
        let reach = depth / WINDOW_RANGE;
        light += window.beam.rgb
            * textureSampleLevel(window_pictures, window_sampler, uv, i32(window.color.w), level).rgb
            * (inside.x * inside.y * window_open(i32(index), texel, depth) * (1.0 - reach * reach));
    }
    return light;
}

// Light of the lamps around a point, strongest close to them.
fn lamp_light(position: vec3<f32>) -> vec3<f32> {
    var light = vec3(0.0);
    for (var index = 0u; index < u32(dust.view.w); index++) {
        let lamp = dust.lamps[index];
        let offset = position - lamp.position.xyz;
        let distance = length(offset);
        if distance >= lamp.position.w {
            continue;
        }
        if lamp.color.w >= 0.0 {
            let tile = i32(lamp.color.w);
            let texel = min(octahedral(offset / max(distance, 0.001)) * LAMP_TILE, vec2(LAMP_TILE - 1.0));
            let corner = vec2(tile % LAMP_TILES_ACROSS, tile / LAMP_TILES_ACROSS) * i32(LAMP_TILE);
            if distance > textureLoad(lamp_reach, corner + vec2<i32>(texel), 0).r + 6.0 {
                continue;
            }
        }
        let left = 1.0 - distance / lamp.position.w;
        let close = distance / 70.0;
        light += lamp.color.rgb * (left * left * (0.05 + 1.6 / (1.0 + close * close)));
    }
    return light;
}

// A direction's point in the unit square of an octahedral map.
fn octahedral(direction: vec3<f32>) -> vec2<f32> {
    let point = direction.xy / (abs(direction.x) + abs(direction.y) + abs(direction.z));
    let folded = (vec2(1.0) - abs(point.yx)) * select(vec2(-1.0), vec2(1.0), point >= vec2(0.0));
    return select(folded, point, direction.z >= 0.0) * 0.5 + vec2(0.5);
}

// Three numbers from zero to one that stay with `seed` (PCG3D).
fn random3(seed: u32) -> vec3<f32> {
    var value = vec3(seed, seed ^ 0x9e3779b9u, seed + 0x7f4a7c15u) * 1664525u + vec3(1013904223u);
    value.x += value.y * value.z;
    value.y += value.z * value.x;
    value.z += value.x * value.y;
    value ^= value >> vec3(16u);
    value.x += value.y * value.z;
    value.y += value.z * value.x;
    value.z += value.x * value.y;
    return vec3<f32>(value >> vec3(8u)) / 16777216.0;
}
