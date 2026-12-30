
// Soft beams of window light in the air (`renderer/window_beams.rs`). Follows
// `windows.wgsl`.
struct BeamCamera {
    view_projection: mat4x4<f32>,
    inverse_view_projection: mat4x4<f32>,
    position: vec4<f32>,
    forward: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> beam_camera: BeamCamera;

@group(0) @binding(1)
var scene_depth: texture_depth_2d;

@group(0) @binding(2)
var beam_light: texture_2d<f32>;

// Samples across the part of a view ray inside one beam.
const BEAM_SAMPLES = 10;
// Light the air scatters towards the eye per unit of distance.
const BEAM_DENSITY = 0.000036;
// The least blur of the picture in the air, in world units.
const BEAM_SOFTNESS = 3.0;
// Where beams overlap, their light levels off towards this.
const BEAM_LIMIT = 1.0;
// Rays mix a picture's colours towards grey; this deepens them again.
const BEAM_SATURATION = 1.1;
// Openings smaller than this, in world units, make weaker beams.
const BEAM_OPENING = 64.0;
// How deeply an opening of that size stands out from what surrounds it.
const BEAM_OPENING_SHARE = 0.6;
// How much deeper than the light it takes an object's shadow in a beam looks.
const BEAM_SHADOW_DEPTH = 1.0;
// How fast that shadow's edges soften with distance behind the object.
const BEAM_SHADOW_SPREAD = 0.03;

// The width of the shafts a beam can break up into, in world units.
const SHAFT_WIDTH = 28.0;
// What `shaft_at` is on average.
const SHAFT_MEAN = 0.28;
// How much brighter than an even beam a shaft can be.
const SHAFT_LIMIT = 10.0;

struct BeamVertex {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) window: u32,
    @location(1) @interpolate(flat) reach: f32,
    @location(2) @interpolate(flat) shafts: f32,
};

@vertex
fn vertex_beam(
    @builtin(vertex_index) vertex_index: u32,
    @location(0) corner_reach: vec4<f32>,
    @location(1) across_window: vec4<f32>,
    @location(2) along: vec4<f32>,
    @location(3) direction: vec4<f32>,
) -> BeamVertex {
    // Two triangles per side, seen from outside a right-handed box.
    const CORNERS = array<u32, 36>(
        0u, 2u, 1u, 1u, 2u, 3u, 4u, 5u, 6u, 5u, 7u, 6u,
        0u, 1u, 4u, 1u, 5u, 4u, 2u, 6u, 3u, 3u, 6u, 7u,
        0u, 4u, 2u, 2u, 4u, 6u, 1u, 3u, 5u, 3u, 7u, 5u,
    );
    let corner = CORNERS[vertex_index];
    let side = vec3(f32(corner & 1u), f32((corner >> 1u) & 1u), f32(corner >> 2u));
    // Room for the soft edges.
    let margin = BEAM_SOFTNESS + corner_reach.w * WINDOW_SPREAD * side.z;
    let outward = side.xy * 2.0 - vec2(1.0);
    let point = corner_reach.xyz
        + across_window.xyz * side.x + normalize(across_window.xyz) * outward.x * margin
        + along.xyz * side.y + normalize(along.xyz) * outward.y * margin
        + direction.xyz * corner_reach.w * side.z;
    var output: BeamVertex;
    output.position = beam_camera.view_projection * vec4(point, 1.0);
    output.window = u32(across_window.w);
    output.reach = corner_reach.w;
    output.shafts = along.w;
    return output;
}

fn depth_at(pixel: vec2<i32>) -> f32 {
    let last = vec2<i32>(textureDimensions(scene_depth)) - vec2(1);
    return textureLoad(scene_depth, clamp(pixel, vec2(0), last), 0);
}

fn world_at(pixel: vec2<i32>) -> vec3<f32> {
    let uv = (vec2<f32>(pixel) + vec2(0.5)) / vec2<f32>(textureDimensions(scene_depth));
    let clip = vec4(uv * vec2(2.0, -2.0) + vec2(-1.0, 1.0), depth_at(pixel), 1.0);
    let world = beam_camera.inverse_view_projection * clip;
    return world.xyz / world.w;
}

// Narrows `span` to where `start + slope * t` lies within the limits.
fn clip_span(span: vec2<f32>, start: f32, slope: f32, low: f32, high: f32) -> vec2<f32> {
    if abs(slope) < 0.0000001 {
        return select(vec2(1.0, 0.0), span, start >= low && start <= high);
    }
    let first = (low - start) / slope;
    let second = (high - start) / slope;
    return vec2(max(span.x, min(first, second)), min(span.y, max(first, second)));
}

@fragment
fn fragment_beam(input: BeamVertex) -> @location(0) vec4<f32> {
    let half_pixel = vec2<i32>(input.position.xy);
    let eye = beam_camera.position.xyz;
    let ray = world_at(half_pixel * 2) - eye;
    let ray_length = length(ray);
    let toward = ray / max(ray_length, 0.0001);
    let window = window_grid.windows[input.window];
    let start = vec4(eye, 1.0);
    let uv_start = vec2(dot(window.u, start), dot(window.v, start));
    let uv_slope = vec2(dot(window.u.xyz, toward), dot(window.v.xyz, toward));
    let depth_start = dot(window.depth, start);
    let depth_slope = dot(window.depth.xyz, toward);
    let scale = vec2(length(window.u.xyz), length(window.v.xyz));
    let widest = scale * (BEAM_SOFTNESS + input.reach * WINDOW_SPREAD);
    var span = vec2(0.0, ray_length);
    span = clip_span(span, depth_start, depth_slope, 0.0, input.reach);
    span = clip_span(span, uv_start.x, uv_slope.x, window.bounds.x - widest.x, window.bounds.z + widest.x);
    span = clip_span(span, uv_start.y, uv_slope.y, window.bounds.y - widest.y, window.bounds.w + widest.y);
    if span.y <= span.x {
        discard;
    }
    let step_length = (span.y - span.x) / f32(BEAM_SAMPLES);
    let offset = dither(half_pixel);
    let opening = log2(max(scale.x, scale.y) * BEAM_OPENING * WINDOW_PICTURE_SIZE);
    let mean = brightness(textureSampleLevel(window_pictures, window_sampler, uv_start, i32(window.color.w), 8.0).rgb);
    var light = vec3(0.0);
    // The same light without objects in its way.
    var clear = 0.0;
    // And what of that falls in the beam's shafts.
    var shafts = 0.0;
    for (var index = 0; index < BEAM_SAMPLES; index++) {
        let along = span.x + (f32(index) + offset) * step_length;
        let uv = uv_start + uv_slope * along;
        let depth = depth_start + depth_slope * along;
        let edge = scale * (BEAM_SOFTNESS + depth * WINDOW_SPREAD);
        let inside = smoothstep(window.bounds.xy - edge, window.bounds.xy + edge, uv)
            * (vec2(1.0) - smoothstep(window.bounds.zw - edge, window.bounds.zw + edge, uv));
        let weight = inside.x * inside.y;
        if weight <= 0.0 {
            continue;
        }
        let texel = (uv - window.bounds.xy) / (window.bounds.zw - window.bounds.xy) * WINDOW_DEPTH_SIZE;
        let level = max(log2(max(edge.x, edge.y) * WINDOW_PICTURE_SIZE), 0.0);
        let picture = textureSampleLevel(window_pictures, window_sampler, uv, i32(window.color.w), level).rgb;
        // Bright panes make shafts; the dim light between them would be fog.
        let contrast = min(brightness(picture) / max(mean, 0.001), 2.5);
        // Little glass near a bright pane means that the opening is small.
        let near = brightness(textureSampleLevel(
            window_pictures,
            window_sampler,
            uv,
            i32(window.color.w),
            max(opening, level),
        ).rgb);
        let size = min(near / max(brightness(picture) * BEAM_OPENING_SHARE, 0.0001), 1.0);
        let left = 1.0 - depth / input.reach;
        // Beams leave the glass itself clear and fade out towards where they
        // land.
        let fade = smoothstep(0.0, 60.0, depth) * smoothstep(0.0, 0.35, left) * (0.4 + 0.6 * left);
        let lit = picture * (weight * window_open(i32(input.window), texel, depth) * fade * contrast * size * size);
        clear += brightness(lit);
        if input.shafts > 0.0 {
            let place = (uv - window.bounds.xy) / scale;
            let seed = f32(input.window) * 2.0;
            shafts += brightness(lit) * shaft_at(place.x, seed) * shaft_at(place.y, seed + 1.0);
        }
        if clear > 0.0 {
            // Each sample looks elsewhere in a growing disc; the resolve pass
            // averages them.
            let behind = max(depth - window.blockers_low.z * WINDOW_RANGE, 0.0);
            let turn = (f32(index) + offset) * 2.4 + offset * 40.0;
            let radius = sqrt(fract(f32(index) * 0.618 + offset)) * (1.0 + behind * BEAM_SHADOW_SPREAD);
            let aside = vec2(cos(turn), sin(turn)) * radius * scale;
            light += lit * window_unshadowed(window, uv + aside, depth);
        }
    }
    light *= pow(brightness(light) / max(clear, 0.000001), BEAM_SHADOW_DEPTH);
    if input.shafts > 0.0 {
        // View rays that cross many shafts see nearly the even beam, so that
        // shafts add little haze. Those along distinct shafts are brighter,
        // and those between them darker.
        let share = shafts / max(clear, 0.000001) / (SHAFT_MEAN * SHAFT_MEAN);
        light *= min(share * share, SHAFT_LIMIT);
    }
    // Dust scatters light mostly onwards, so beams show best against it.
    let onward = -dot(toward, window.direction.xyz);
    let g = 0.4;
    let phase = (1.0 - g * g) / pow(1.0 + g * g - 2.0 * g * onward, 1.5);
    return vec4(light * window.beam.rgb * (window.beam.w * step_length * BEAM_DENSITY * phase), 0.0);
}

// How much of the shafts' light falls `place` units along one side of a window.
fn shaft_at(place: f32, seed: f32) -> f32 {
    let cell = floor(place / SHAFT_WIDTH);
    let random = fract(sin(vec2(cell, cell + 0.5) * 12.9898 + seed * 78.233) * 43758.547);
    let apart = (place / SHAFT_WIDTH - cell - 0.35 - 0.3 * random.x) / 0.35;
    let inside = max(1.0 - apart * apart, 0.0);
    return inside * inside * (0.5 + 0.5 * random.y);
}

fn brightness(color: vec3<f32>) -> f32 {
    return dot(color, vec3(1.0 / 3.0));
}

// One of sixteen offsets, each once in every four by four pixels.
fn dither(pixel: vec2<i32>) -> f32 {
    const ORDER = array<f32, 16>(
        0.0, 8.0, 2.0, 10.0,
        12.0, 4.0, 14.0, 6.0,
        3.0, 11.0, 1.0, 9.0,
        15.0, 7.0, 13.0, 5.0,
    );
    return (ORDER[(pixel.y & 3) * 4 + (pixel.x & 3)] + 0.5) / 16.0;
}

fn distance_at(pixel: vec2<i32>) -> f32 {
    return dot(world_at(pixel) - beam_camera.position.xyz, beam_camera.forward.xyz);
}

@vertex
fn vertex_screen(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    return vec4(f32(index & 1u) * 4.0 - 1.0, f32(index >> 1u) * 4.0 - 1.0, 0.0, 1.0);
}

// Brings the beams to full size. Averaging four by four samples removes the
// dither; samples from other depths stay out, which keeps outlines sharp.
@fragment
fn fragment_resolve(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let pixel = vec2<i32>(position.xy);
    let here = distance_at(pixel);
    let last = vec2<i32>(textureDimensions(beam_light)) - vec2(1);
    let first = (pixel - vec2(3)) >> vec2(1u);
    var total = vec4(0.0);
    for (var y = 0; y < 4; y++) {
        for (var x = 0; x < 4; x++) {
            let source = clamp(first + vec2(x, y), vec2(0), last);
            let apart = abs(distance_at(source * 2) - here) / max(here, 1.0);
            let weight = max(1.0 - apart * 12.0, 0.0001);
            total += vec4(textureLoad(beam_light, source, 0).rgb, 1.0) * weight;
        }
    }
    var light = total.rgb / total.a;
    light = max(mix(vec3(brightness(light)), light, BEAM_SATURATION), vec3(0.0));
    let brightest = max(max(light.r, light.g), light.b);
    return vec4(light / (1.0 + brightest / BEAM_LIMIT), 0.0);
}
