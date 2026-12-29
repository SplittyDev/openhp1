
// Soft halos around flames and lamps (`renderer/lamp_glow.rs`). Follows
// `lamp_reach.wgsl`.
struct GlowCamera {
    view_projection: mat4x4<f32>,
    inverse_view_projection: mat4x4<f32>,
    position: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> glow_camera: GlowCamera;

@group(0) @binding(1)
var scene_depth: texture_depth_2d;

// The glow close to the flame, as a part of the radius, and its strength
// compared with the wide glow.
const CORE_SIZE = 0.3;
const CORE_STRENGTH = 1.2;

struct GlowVertex {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) center: vec4<f32>,
    @location(1) @interpolate(flat) flame: vec4<f32>,
    @location(2) @interpolate(flat) color: vec3<f32>,
};

@vertex
fn vertex_glow(
    @builtin(vertex_index) vertex_index: u32,
    // `w` is the radius.
    @location(0) center: vec4<f32>,
    // `w` is the flame's tile in `lamp_reach`.
    @location(1) flame: vec4<f32>,
    @location(2) color: vec4<f32>,
) -> GlowVertex {
    let corner = vec2(f32(vertex_index & 1u), f32(vertex_index >> 1u)) * 2.0 - vec2(1.0);
    let offset = center.xyz - glow_camera.position.xyz;
    let distance = length(offset);
    var output: GlowVertex;
    output.center = center;
    output.flame = flame;
    output.color = color.rgb;
    if distance < center.w * 1.1 {
        // From inside, the glow can be anywhere on the screen.
        output.position = vec4(corner, 0.5, 1.0);
        return output;
    }
    // A square across the view that covers the whole sphere.
    let toward = offset / distance;
    let right = normalize(cross(toward, select(vec3(0.0, 1.0, 0.0), vec3(1.0, 0.0, 0.0), abs(toward.y) > 0.9)));
    let up = cross(right, toward);
    let half_size = center.w * distance / sqrt(distance * distance - center.w * center.w);
    let point = center.xyz + (right * corner.x + up * corner.y) * half_size;
    output.position = glow_camera.view_projection * vec4(point, 1.0);
    return output;
}

// Light along a line through a ball that thins out smoothly towards its edge.
// `closest` is the line's distance from the centre and `span` the part of the
// line to add up, from its closest point. All are in units of the radius.
fn ball_light(closest_squared: f32, span: vec2<f32>) -> f32 {
    let half_squared = 1.0 - closest_squared;
    if half_squared <= 0.0 {
        return 0.0;
    }
    let half = sqrt(half_squared);
    let ends = clamp(span, vec2(-half), vec2(half));
    // The integral of (1 - r²)².
    let cubed = ends * ends * ends;
    let sums = half_squared * half_squared * ends
        - (2.0 / 3.0) * half_squared * cubed
        + 0.2 * cubed * ends * ends;
    return sums.y - sums.x;
}

@fragment
fn fragment_glow(input: GlowVertex) -> @location(0) vec4<f32> {
    let pixel = vec2<i32>(input.position.xy);
    let uv = input.position.xy / vec2<f32>(textureDimensions(scene_depth));
    let clip = vec4(uv * vec2(2.0, -2.0) + vec2(-1.0, 1.0), textureLoad(scene_depth, pixel, 0), 1.0);
    let world = glow_camera.inverse_view_projection * clip;
    let ray = world.xyz / world.w - glow_camera.position.xyz;
    let ray_length = length(ray);
    let toward = ray / max(ray_length, 0.0001);
    let offset = input.center.xyz - glow_camera.position.xyz;
    let along = dot(offset, toward);
    let radius = input.center.w;
    let closest_squared = max(dot(offset, offset) - along * along, 0.0) / (radius * radius);
    let span = vec2(-along, ray_length - along) / radius;
    let light = ball_light(closest_squared, span)
        + CORE_STRENGTH * ball_light(closest_squared / (CORE_SIZE * CORE_SIZE), span / CORE_SIZE);
    if light <= 0.0 {
        discard;
    }
    // The glow does not come through walls into the next room.
    let nearest = glow_camera.position.xyz + toward * clamp(along, 0.0, ray_length) - input.flame.xyz;
    let distance = length(nearest);
    let reach = lamp_distance(i32(input.flame.w), nearest / max(distance, 0.001)) * 1.15 + 6.0;
    return vec4(input.color * light * (1.0 - smoothstep(reach, reach + 10.0, distance)), 0.0);
}
