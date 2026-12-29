struct Camera {
    view_projection: mat4x4<f32>,
    world_to_view: mat4x4<f32>,
    camera_position: vec4<f32>,
    auto_uv: vec4<f32>,
    clip_plane: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> camera: Camera;

@group(1) @binding(0)
var color_texture: texture_2d<f32>;

@group(1) @binding(1)
var color_sampler: sampler;

@group(1) @binding(2)
var lightmap_texture: texture_2d<f32>;

@group(1) @binding(3)
var lightmap_sampler: sampler;

@group(1) @binding(4)
var macro_texture: texture_2d<f32>;

@group(1) @binding(5)
var macro_sampler: sampler;

@group(1) @binding(6)
var detail_texture: texture_2d<f32>;

@group(1) @binding(7)
var detail_sampler: sampler;

override texture_lod_bias: f32 = -0.5;
// Normalized depth a coplanar-chain polygon is pushed back by: eight steps of
// a 32-bit float depth near the far plane, enough to lose every tie to the
// world surface it shares a plane with.
const COPLANAR_YIELD_DEPTH: f32 = 4.76837158203125e-7;

fn sample_color(uv: vec2<f32>) -> vec4<f32> {
    return textureSampleBias(color_texture, color_sampler, uv, texture_lod_bias);
}

struct RealtimeLightmap {
    ambient: vec4<f32>,
    light_range: vec4<u32>,
};

struct RealtimeLight {
    position_radius: vec4<f32>,
    direction_outer: vec4<f32>,
    color: vec4<f32>,
    visibility: vec4<f32>,
    effect: vec4<u32>,
    // `x` is the wave time term of LE_SlowWave, LE_FastWave and
    // LE_Interference: trunc(TimeSeconds * 2^20 / LightPeriod) plus
    // LightPhase * 256. `y` is the light's shadow identity.
    animation: vec4<i32>,
};

@group(2) @binding(0)
var<storage, read> realtime_lightmaps: array<RealtimeLightmap>;

@group(2) @binding(1)
var<storage, read> realtime_lights: array<RealtimeLight>;

@group(2) @binding(2)
var visibility_texture: texture_2d<f32>;

@group(2) @binding(3)
var visibility_sampler: sampler;

// This frame's dynamic lights. A slot with `effect.z == 0` is unused, and
// `effect.w` is the light's bSpecialLit.
@group(2) @binding(4)
var<storage, read> dynamic_lights: array<RealtimeLight>;

// The light manager's random tables this frame: 256 fresh values, then 256
// that drift toward them (Render.dll `0x10b1d020`).
@group(2) @binding(5)
var<storage, read> light_randoms: array<f32>;

// An actor's lights as the light manager gathered them (`GpuActor` and
// `GpuActorLight`).
struct ActorLighting {
    ambient: vec4<f32>,
    eye: vec4<f32>,
    params: vec4<f32>,
};

struct ActorLight {
    position_radius: vec4<f32>,
    color: vec4<f32>,
    direction: vec4<f32>,
    flags: vec4<u32>,
};

const ACTOR_LIGHTS = 8u;

@group(2) @binding(6)
var<storage, read> actor_lightings: array<ActorLighting>;

@group(2) @binding(7)
var<storage, read> actor_lights: array<ActorLight>;

// The lights whose actor shadows are in the cube array.
struct ActorShadowSlot {
    radius: f32,
    strength: f32,
    light: u32,
    padding: u32,
};

const ACTOR_SHADOW_SLOTS = 8u;
const ACTOR_SHADOW_NEAR = 1.0;
// World units a receiver may lie behind an actor surface and stay lit.
const ACTOR_SHADOW_BIAS = 1.5;
// Texels between the filter's samples.
const ACTOR_SHADOW_SOFTNESS = 1.5;

@group(2) @binding(8)
var<uniform> actor_shadow_slots: array<ActorShadowSlot, ACTOR_SHADOW_SLOTS>;

@group(2) @binding(9)
var actor_shadow_maps: texture_depth_cube_array;

@group(2) @binding(10)
var actor_shadow_sampler: sampler_comparison;

// Light probes and what they receive (`renderer/global_illumination.rs`).
struct ProbeGrid {
    // `w` is the distance between probes.
    origin: vec4<f32>,
    // `w` is the longest distance the distance maps hold.
    size: vec4<f32>,
    // The strength, and the distance atlas's size in tiles.
    params: vec4<f32>,
};

const NO_PROBE = 0xffffffffu;
// Inner texels, and all texels, along each side of a distance map.
const PROBE_DISTANCE_TEXELS = 6.0;
const PROBE_DISTANCE_TILE = 8.0;

@group(2) @binding(11)
var<uniform> probe_grid: ProbeGrid;

// Light along +X, -X, +Y, -Y, +Z and -Z.
@group(2) @binding(12)
var<storage, read> probes: array<array<vec4<f32>, 6>>;

@group(2) @binding(13)
var probe_cells: texture_3d<u32>;

@group(2) @binding(14)
var probe_distances: texture_2d<f32>;

const VERTEX_ENVIRONMENT_MAP = 1u;
const VERTEX_COPLANAR_YIELD = 2u;
const VERTEX_INDIRECT_LIGHT = 4u;

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) texture_coordinates: vec2<f32>,
    @location(1) lightmap_coordinates: vec2<f32>,
    @location(2) has_lightmap: f32,
    @location(3) vertex_color: vec4<f32>,
    @location(4) world_position: vec3<f32>,
    @location(5) world_normal: vec3<f32>,
    @location(6) @interpolate(flat) lighting_index: u32,
    @location(7) lighting_coordinates: vec2<f32>,
    @location(8) environment_color: vec4<f32>,
    @location(9) macro_texture_coordinates: vec2<f32>,
    @location(10) detail_texture_coordinates: vec2<f32>,
    @location(11) @interpolate(flat) attachment_flags: vec2<u32>,
    @location(12) eye_z: f32,
    @location(13) @interpolate(flat) actor_lighting: u32,
    @location(14) normal_length: f32,
    @location(15) @interpolate(flat) flags: u32,
};

@vertex
fn vertex_main(
    @location(0) position: vec3<f32>,
    @location(1) texture_coordinates: vec2<f32>,
    @location(2) texture_pan_speeds: vec4<f32>,
    @location(3) lightmap_coordinates: vec2<f32>,
    @location(4) has_lightmap: f32,
    @location(5) vertex_color: vec4<f32>,
    @location(6) normal: vec3<f32>,
    @location(7) flags: u32,
    @location(8) lighting_coordinates: vec2<f32>,
    @location(9) lighting_index: u32,
    @location(10) uv_effect_scale: vec2<f32>,
    @location(11) node_plane_normal: vec3<f32>,
    @location(12) macro_texture_coordinates: vec2<f32>,
    @location(13) detail_texture_coordinates: vec2<f32>,
    @location(14) attachment_flags: vec2<u32>,
    @location(15) actor_lighting: u32,
) -> VertexOutput {
    var output: VertexOutput;
    output.clip_position = camera.view_projection * vec4(position, 1.0);
    // A moving-brush polygon on a same-facing world surface comes after that
    // surface in Render.dll's coplanar chain, which its span buffer draws in
    // order, so the world surface wins where both cover a pixel.
    if (flags & VERTEX_COPLANAR_YIELD) != 0u {
        output.clip_position.z += COPLANAR_YIELD_DEPTH * output.clip_position.w;
    }
    output.environment_color = vec4(-1.0);
    if (flags & VERTEX_ENVIRONMENT_MAP) != 0u {
        let incident_offset = position - camera.camera_position.xyz;
        let incident = incident_offset * inverseSqrt(max(dot(incident_offset, incident_offset), 0.00000001));
        let world_normal = normal * inverseSqrt(max(dot(normal, normal), 0.00000001));
        let reflection = reflect(incident, world_normal);
        let world_to_view = mat3x3<f32>(
            camera.world_to_view[0].xyz,
            camera.world_to_view[1].xyz,
            camera.world_to_view[2].xyz,
        );
        let view_reflection = world_to_view * reflection;
        output.texture_coordinates = (view_reflection.xy + vec2(1.0))
            * 0.5 * uv_effect_scale.x;
        let environment_light = pow(max(view_reflection.z, 0.0), 0.25);
        output.environment_color = vec4(vec3(environment_light), 0.0);
    } else {
        let texture_pan_speed = select(
            texture_pan_speeds.xy,
            texture_pan_speeds.zw,
            dot(camera.camera_position.xyz - position, node_plane_normal) > 0.0,
        );
        output.texture_coordinates = texture_coordinates + texture_pan_speed * camera.auto_uv.x;
        if any(uv_effect_scale != vec2(0.0)) {
            let time = camera.auto_uv.x / 64.0;
            let small_wavy_offset = vec2(
                8.0 * sin(time) + 4.0 * cos(2.3 * time),
                8.0 * cos(time) + 4.0 * sin(2.3 * time),
            );
            output.texture_coordinates = output.texture_coordinates
                + uv_effect_scale * small_wavy_offset;
        }
    }
    output.lightmap_coordinates = lightmap_coordinates;
    output.has_lightmap = has_lightmap;
    output.vertex_color = vertex_color;
    output.world_position = position;
    output.world_normal = normal;
    output.normal_length = length(normal);
    output.lighting_index = lighting_index;
    output.actor_lighting = actor_lighting;
    output.flags = flags;
    output.lighting_coordinates = lighting_coordinates;
    output.macro_texture_coordinates = macro_texture_coordinates;
    output.detail_texture_coordinates = detail_texture_coordinates;
    output.attachment_flags = attachment_flags;
    output.eye_z = -(camera.world_to_view * vec4(position, 1.0)).z;
    return output;
}

@fragment
fn fragment_main(input: VertexOutput) -> @location(0) vec4<f32> {
    let color = apply_classic_light(input, sample_color(input.texture_coordinates));
    return preserve_environment_coverage(input, color);
}

@fragment
fn fragment_masked(input: VertexOutput) -> @location(0) vec4<f32> {
    let texture_color = sample_color(input.texture_coordinates);
    let color = apply_classic_light(input, texture_color);
    if masked_alpha(input, texture_color.a, color.a) < 0.5 {
        discard;
    }
    return preserve_environment_coverage(input, color);
}

@fragment
fn fragment_unlit(input: VertexOutput) -> @location(0) vec4<f32> {
    let color = apply_vertex_light(input, sample_color(input.texture_coordinates));
    return preserve_environment_coverage(input, color);
}

@fragment
fn fragment_unlit_masked(input: VertexOutput) -> @location(0) vec4<f32> {
    let texture_color = sample_color(input.texture_coordinates);
    let color = apply_vertex_light(input, texture_color);
    if masked_alpha(input, texture_color.a, color.a) < 0.5 {
        discard;
    }
    return preserve_environment_coverage(input, color);
}

@fragment
fn fragment_blended(input: VertexOutput) -> @location(0) vec4<f32> {
    let color = apply_classic_light(input, sample_color(input.texture_coordinates));
    return apply_opacity(input, color);
}

@fragment
fn fragment_blended_masked(input: VertexOutput) -> @location(0) vec4<f32> {
    let texture_color = sample_color(input.texture_coordinates);
    let color = apply_opacity(input, apply_classic_light(input, texture_color));
    if masked_alpha(input, texture_color.a, color.a) < 0.5 {
        discard;
    }
    return color;
}

@fragment
fn fragment_inverse_alpha(input: VertexOutput) -> @location(0) vec4<f32> {
    return inverse_alpha(input, apply_classic_light(input, sample_color(input.texture_coordinates)));
}

@fragment
fn fragment_inverse_alpha_masked(input: VertexOutput) -> @location(0) vec4<f32> {
    let texture_color = sample_color(input.texture_coordinates);
    if texture_color.a < 0.5 {
        discard;
    }
    return inverse_alpha(input, apply_classic_light(input, texture_color));
}

@fragment
fn fragment_unlit_inverse_alpha(input: VertexOutput) -> @location(0) vec4<f32> {
    return inverse_alpha(input, apply_vertex_light(input, sample_color(input.texture_coordinates)));
}

@fragment
fn fragment_unlit_inverse_alpha_masked(input: VertexOutput) -> @location(0) vec4<f32> {
    let texture_color = sample_color(input.texture_coordinates);
    if texture_color.a < 0.5 {
        discard;
    }
    return inverse_alpha(input, apply_vertex_light(input, texture_color));
}

@fragment
fn fragment_unlit_blended(input: VertexOutput) -> @location(0) vec4<f32> {
    let color = apply_vertex_light(input, sample_color(input.texture_coordinates));
    return apply_opacity(input, color);
}

@fragment
fn fragment_unlit_blended_masked(input: VertexOutput) -> @location(0) vec4<f32> {
    let texture_color = sample_color(input.texture_coordinates);
    let color = apply_opacity(input, apply_vertex_light(input, texture_color));
    if masked_alpha(input, texture_color.a, color.a) < 0.5 {
        discard;
    }
    return color;
}

@fragment
fn fragment_backdrop(input: VertexOutput) -> @location(0) vec4<f32> {
    let dimensions = vec2<f32>(textureDimensions(color_texture));
    let color = sample_color(input.clip_position.xy / dimensions);
    // The modern composite uses alpha to keep sky pixels out of ambient occlusion.
    return vec4(color.rgb, 0.0);
}

@fragment
fn fragment_mirror(input: VertexOutput) -> @location(0) vec4<f32> {
    let dimensions = vec2<f32>(textureDimensions(color_texture));
    let color = sample_color(input.clip_position.xy / dimensions);
    if any(input.attachment_flags != vec2(0u)) {
        return apply_classic_light(input, color);
    }
    return color;
}

@fragment
fn fragment_modern_mirror(input: VertexOutput) -> @location(0) vec4<f32> {
    let dimensions = vec2<f32>(textureDimensions(color_texture));
    let color = sample_color(input.clip_position.xy / dimensions);
    if input.attachment_flags.x != 0u {
        clip_to_portal(input);
        return color;
    }
    if input.attachment_flags.y != 0u {
        let light = apply_realtime_light_display(input, vec4(0.5, 0.5, 0.5, 1.0)).rgb
            + added_light(input) * 0.5;
        return vec4(color.rgb * light * 2.0, color.a);
    }
    return color;
}

@fragment
fn fragment_modern(input: VertexOutput) -> @location(0) vec4<f32> {
    let color = apply_modern_light(input, sample_color(input.texture_coordinates));
    return preserve_environment_coverage(input, color);
}

@fragment
fn fragment_modern_masked(input: VertexOutput) -> @location(0) vec4<f32> {
    let texture_color = sample_color(input.texture_coordinates);
    let color = apply_modern_light(input, texture_color);
    if masked_alpha(input, texture_color.a, color.a) < 0.5 {
        discard;
    }
    return preserve_environment_coverage(input, color);
}

@fragment
fn fragment_modern_unlit(input: VertexOutput) -> @location(0) vec4<f32> {
    let color = apply_modern_vertex_light(input, sample_color(input.texture_coordinates));
    return preserve_environment_coverage(input, color);
}

@fragment
fn fragment_modern_unlit_masked(input: VertexOutput) -> @location(0) vec4<f32> {
    let texture_color = sample_color(input.texture_coordinates);
    let color = apply_modern_vertex_light(input, texture_color);
    if masked_alpha(input, texture_color.a, color.a) < 0.5 {
        discard;
    }
    return preserve_environment_coverage(input, color);
}

@fragment
fn fragment_modern_blended(input: VertexOutput) -> @location(0) vec4<f32> {
    let color = apply_modern_light(input, sample_color(input.texture_coordinates));
    // UE1 clamps the lit source before blending; the modern target does not.
    return clamp(apply_opacity(input, color), vec4(0.0), vec4(1.0));
}

@fragment
fn fragment_modern_blended_masked(input: VertexOutput) -> @location(0) vec4<f32> {
    let texture_color = sample_color(input.texture_coordinates);
    let color = clamp(
        apply_opacity(input, apply_modern_light(input, texture_color)),
        vec4(0.0),
        vec4(1.0),
    );
    if masked_alpha(input, texture_color.a, color.a) < 0.5 {
        discard;
    }
    return color;
}

@fragment
fn fragment_modern_inverse_alpha(input: VertexOutput) -> @location(0) vec4<f32> {
    let color = apply_modern_light(input, sample_color(input.texture_coordinates));
    return clamp(inverse_alpha(input, color), vec4(0.0), vec4(1.0));
}

@fragment
fn fragment_modern_inverse_alpha_masked(input: VertexOutput) -> @location(0) vec4<f32> {
    let texture_color = sample_color(input.texture_coordinates);
    if texture_color.a < 0.5 {
        discard;
    }
    let color = apply_modern_light(input, texture_color);
    return clamp(inverse_alpha(input, color), vec4(0.0), vec4(1.0));
}

@fragment
fn fragment_modern_unlit_inverse_alpha(input: VertexOutput) -> @location(0) vec4<f32> {
    let color = apply_modern_vertex_light(input, sample_color(input.texture_coordinates));
    return clamp(inverse_alpha(input, color), vec4(0.0), vec4(1.0));
}

@fragment
fn fragment_modern_unlit_inverse_alpha_masked(input: VertexOutput) -> @location(0) vec4<f32> {
    let texture_color = sample_color(input.texture_coordinates);
    if texture_color.a < 0.5 {
        discard;
    }
    let color = apply_modern_vertex_light(input, texture_color);
    return clamp(inverse_alpha(input, color), vec4(0.0), vec4(1.0));
}

@fragment
fn fragment_modern_unlit_blended(input: VertexOutput) -> @location(0) vec4<f32> {
    let color = apply_modern_vertex_light(input, sample_color(input.texture_coordinates));
    return clamp(apply_opacity(input, color), vec4(0.0), vec4(1.0));
}

@fragment
fn fragment_modern_unlit_blended_masked(input: VertexOutput) -> @location(0) vec4<f32> {
    let texture_color = sample_color(input.texture_coordinates);
    let color = clamp(
        apply_opacity(input, apply_modern_vertex_light(input, texture_color)),
        vec4(0.0),
        vec4(1.0),
    );
    if masked_alpha(input, texture_color.a, color.a) < 0.5 {
        discard;
    }
    return color;
}

@fragment
fn fragment_backdrop_modern(input: VertexOutput) -> @location(0) vec4<f32> {
    let dimensions = vec2<f32>(textureDimensions(color_texture));
    let color = sample_color(input.clip_position.xy / dimensions);
    return vec4(color.rgb, 0.0);
}

@fragment
fn fragment_macro(input: VertexOutput) -> @location(0) vec4<f32> {
    clip_to_portal(input);
    return sample_macro(input);
}

fn sample_macro(input: VertexOutput) -> vec4<f32> {
    let dimensions = vec2<f32>(textureDimensions(macro_texture));
    return textureSampleBias(
        macro_texture,
        macro_sampler,
        input.macro_texture_coordinates / dimensions,
        texture_lod_bias,
    );
}

@fragment
fn fragment_modern_macro(input: VertexOutput) -> @location(0) vec4<f32> {
    clip_to_portal(input);
    return sample_macro(input);
}

@fragment
fn fragment_attachment_light(input: VertexOutput) -> @location(0) vec4<f32> {
    clip_to_portal(input);
    let light = textureSample(
        lightmap_texture,
        lightmap_sampler,
        input.lightmap_coordinates,
    ).rgb;
    let vertex_light = select(
        input.vertex_color.rgb * 0.5,
        input.environment_color.rgb * 0.5,
        input.environment_color.r >= 0.0,
    );
    return vec4(mix(vertex_light, light, input.has_lightmap), 1.0);
}

@fragment
fn fragment_modern_attachment_light(input: VertexOutput) -> @location(0) vec4<f32> {
    clip_to_portal(input);
    // The modulating blend doubles this and scales the linear base colour.
    let light = apply_realtime_light_display(input, vec4(0.5, 0.5, 0.5, 1.0));
    return vec4(light.rgb + added_light(input) * 0.5, light.a);
}

fn detail_source(input: VertexOutput, threshold: f32, uv_scale: f32) -> vec4<f32> {
    clip_to_portal(input);
    if input.eye_z <= 0.0 || input.eye_z >= threshold {
        discard;
    }
    let detail_color = textureSampleBias(
        detail_texture,
        detail_sampler,
        input.detail_texture_coordinates * uv_scale
            / vec2<f32>(textureDimensions(detail_texture)),
        texture_lod_bias,
    );
    let alpha_byte = clamp(round_ties_even((threshold / input.eye_z - 1.0) * 100.0), 0.0, 255.0);
    let alpha = alpha_byte / 255.0;
    let source = alpha * detail_color.rgb + (1.0 - alpha) * (128.0 / 255.0);
    return vec4(source, 1.0);
}

fn round_ties_even(value: f32) -> f32 {
    let lower = floor(value);
    let fraction = value - lower;
    if fraction > 0.5 || (fraction == 0.5 && u32(lower) % 2u == 1u) {
        return lower + 1.0;
    }
    return lower;
}

@fragment
fn fragment_detail_0(input: VertexOutput) -> @location(0) vec4<f32> {
    return detail_source(input, 380.0, 1.0);
}

@fragment
fn fragment_detail_1(input: VertexOutput) -> @location(0) vec4<f32> {
    return detail_source(input, 380.0 * 0.23679848, 4.223);
}

@fragment
fn fragment_detail_2(input: VertexOutput) -> @location(0) vec4<f32> {
    return detail_source(input, 380.0 * 0.23679848 * 0.23679848, 4.223 * 4.223);
}

fn apply_classic_light(input: VertexOutput, base: vec4<f32>) -> vec4<f32> {
    if input.attachment_flags.x != 0u {
        clip_to_portal(input);
        return base;
    }
    return apply_lightmap(input, base);
}

fn apply_modern_light(input: VertexOutput, base: vec4<f32>) -> vec4<f32> {
    if input.attachment_flags.x != 0u {
        clip_to_portal(input);
        return vec4(srgb_to_linear(base.rgb), base.a);
    }
    return apply_realtime_light(input, base);
}

fn apply_lightmap(input: VertexOutput, color: vec4<f32>) -> vec4<f32> {
    clip_to_portal(input);
    let light = textureSample(
        lightmap_texture,
        lightmap_sampler,
        input.lightmap_coordinates,
    ).rgb * 2.0;
    let vertex_light = select(
        input.vertex_color.rgb,
        input.environment_color.rgb,
        input.environment_color.r >= 0.0,
    );
    let alpha = select(
        color.a,
        color.a * input.environment_color.a,
        input.environment_color.r >= 0.0,
    );
    return vec4(color.rgb * mix(vertex_light, light, input.has_lightmap), alpha);
}

fn apply_vertex_light(input: VertexOutput, color: vec4<f32>) -> vec4<f32> {
    clip_to_portal(input);
    let alpha = select(
        color.a,
        color.a * input.environment_color.a,
        input.environment_color.r >= 0.0,
    );
    return vec4(color.rgb * input.vertex_color.rgb, alpha);
}

fn apply_modern_vertex_light(input: VertexOutput, color: vec4<f32>) -> vec4<f32> {
    clip_to_portal(input);
    let alpha = select(
        color.a,
        color.a * input.environment_color.a,
        input.environment_color.r >= 0.0,
    );
    return vec4(srgb_to_linear(color.rgb * input.vertex_color.rgb), alpha);
}

fn apply_realtime_light(input: VertexOutput, color: vec4<f32>) -> vec4<f32> {
    let display_color = apply_realtime_light_display(input, color);
    let reflected = srgb_to_linear(color.rgb) * added_light(input);
    return vec4(srgb_to_linear(display_color.rgb) + reflected, display_color.a);
}

fn apply_realtime_light_display(input: VertexOutput, color: vec4<f32>) -> vec4<f32> {
    clip_to_portal(input);
    if input.environment_color.r >= 0.0 {
        return vec4(
            color.rgb * input.environment_color.rgb,
            color.a * input.environment_color.a,
        );
    }
    if input.lighting_index == 0xffffffffu && input.actor_lighting != 0xffffffffu {
        return vec4(color.rgb * actor_light(input), color.a);
    }
    if input.lighting_index == 0xffffffffu {
        return apply_vertex_light(input, color);
    }
    let lightmap = realtime_lightmaps[input.lighting_index];
    var illumination = lightmap.ambient.rgb;
    let normal = normalize(input.world_normal);
    // The waver effects index the random tables by texel.
    let lightmap_size = vec2(lightmap.light_range.w & 0xffffu, lightmap.light_range.w >> 16u);
    let texel = vec2<u32>(clamp(
        floor(input.lighting_coordinates * vec2<f32>(lightmap_size)),
        vec2(0.0),
        vec2<f32>(max(lightmap_size, vec2(1u)) - vec2(1u)),
    ));
    let texel_index = texel.y * lightmap_size.x + texel.x;
    let end = lightmap.light_range.x + lightmap.light_range.y;
    for (var index = lightmap.light_range.x; index < end; index++) {
        illumination = add_realtime_light(
            illumination,
            realtime_lights[index],
            input.world_position,
            normal,
            input.lighting_coordinates,
            texel_index,
        );
    }
    // Render.dll links each frame's dynamic lights to every light-mapped
    // surface of the same bSpecialLit class within their radius.
    for (var index = 0u; index < arrayLength(&dynamic_lights); index++) {
        let light = dynamic_lights[index];
        if light.effect.z == 0u || light.effect.w != lightmap.light_range.z {
            continue;
        }
        illumination = add_realtime_light(
            illumination,
            light,
            input.world_position,
            normal,
            input.lighting_coordinates,
            texel_index,
        );
    }
    return vec4(color.rgb * illumination * 2.0, color.a);
}

fn add_realtime_light(
    illumination: vec3<f32>,
    light: RealtimeLight,
    world_position: vec3<f32>,
    normal: vec3<f32>,
    lighting_coordinates: vec2<f32>,
    texel_index: u32,
) -> vec3<f32> {
    let offset = light.position_radius.xyz - world_position;
    let distance_squared = dot(offset, offset);
    let radius_squared = light.position_radius.w * light.position_radius.w;
    let visibility_uv = lighting_coordinates * light.visibility.xy + light.visibility.zw;
    var strength = 0.0;
    switch light.effect.x {
        // LE_NonIncidence: Render.dll's smooth falloff scaled by the
        // inner radius and clamped, with no incidence term.
        case 13u: {
            if distance_squared < radius_squared {
                let visibility = light_visibility(light, visibility_uv);
                let normalized = sqrt(distance_squared) / light.position_radius.w;
                let falloff = 1.0 + 2.0 * normalized * normalized * normalized - 3.0 * normalized * normalized;
                strength = visibility * min(falloff * light.color.w, 1.0);
            }
        }
        case 14u: {
            let distance = sqrt(distance_squared);
            let normalized = distance / light.position_radius.w;
            if normalized >= 0.8 && normalized < 1.0 {
                let visibility = light_visibility(light, visibility_uv);
                strength = visibility * (1.0 - 10.0 * abs(normalized - 0.9));
            }
        }
        case 17u: {
            let planar = offset.x * offset.x + offset.z * offset.z;
            if planar < radius_squared {
                let visibility = light_visibility(light, visibility_uv);
                strength = visibility * (1.0 - planar / radius_squared);
            }
        }
        case 8u, 12u: {
            if distance_squared < radius_squared && light.direction_outer.w < 1.0 && distance_squared > 0.0 {
                let distance = sqrt(distance_squared);
                let normalized_distance = distance_squared / radius_squared;
                let cosine = dot(offset / distance, light.direction_outer.xyz);
                let spot = max(1.0 - min((1.0 - cosine) / (1.0 - light.direction_outer.w), 1.0), 0.0);
                let visibility = light_visibility(light, visibility_uv);
                strength = visibility
                    * ue1_distance_falloff(normalized_distance)
                    * abs(dot(offset / distance, normal))
                    * spot * spot;
            }
        }
        // LE_SlowWave and LE_FastWave (HP1 `0x10b04360`, `0x10b04700`).
        case 5u, 6u: {
            if distance_squared < radius_squared {
                let visibility = light_visibility(light, visibility_uv);
                let distance = sqrt(distance_squared);
                let normalized = distance / light.position_radius.w;
                let falloff = 1.0 + 2.0 * normalized * normalized * normalized - 3.0 * normalized * normalized;
                let scale = select(512.0, 1024.0, light.effect.x == 5u);
                let angle = i32(round(distance * scale)) - light.animation.x;
                strength = visibility * min(falloff * light.color.w, 1.0)
                    * (sin_table(angle) * 0.3 + 0.7);
            }
        }
        // LE_Interference (HP1 `0x10b05330`), from the light to the texel in
        // Unreal axes: render x and z are Unreal's horizontal axes, render y
        // is Unreal z.
        case 16u: {
            if distance_squared < radius_squared {
                let visibility = light_visibility(light, visibility_uv);
                let normalized = sqrt(distance_squared) / light.position_radius.w;
                let falloff = 1.0 + 2.0 * normalized * normalized * normalized - 3.0 * normalized * normalized;
                let away = -offset;
                let angle = atan2(length(away.xz), away.y) * 11.0
                    + f32(light.animation.x) * 9.58738e-5;
                let units = i32(round(angle * 65536.0 * 0.15915494));
                strength = visibility * min(falloff * light.color.w, 1.0)
                    * (sin_table(units + 0x4000) + 1.0) * 0.5;
            }
        }
        case 4u: {}
        // Render.dll's default spatial light function.
        case 0u, 1u, 2u, 3u, 7u, 11u, 15u, 19u: {
            if distance_squared < radius_squared && distance_squared > 0.0 {
                let distance = sqrt(distance_squared);
                let visibility = light_visibility(light, visibility_uv);
                let normalized = distance / light.position_radius.w;
                let falloff = 1.0 + 2.0 * normalized * normalized * normalized - 3.0 * normalized * normalized;
                strength = visibility
                    * min(falloff * abs(dot(offset / distance, normal)) * light.color.w, 1.0);
            }
        }
        default: {
            if distance_squared < radius_squared && distance_squared > 0.0 {
                let distance = sqrt(distance_squared);
                let visibility = light_visibility(light, visibility_uv);
                strength = visibility
                    * ue1_distance_falloff(distance_squared / radius_squared)
                    * abs(dot(offset / distance, normal));
            }
        }
    }
    if strength > 0.0 {
        strength *= actor_shadow(u32(light.animation.y), light.position_radius.xyz, world_position);
    }
    // LE_TorchWaver, LE_FireWaver and LE_WateryShimmer scale each texel by
    // a random factor (HP1 `0x10b03430`).
    let random = texel_index & 0xffu;
    switch light.effect.x {
        case 1u: { strength *= light_randoms[random] * 0.05 + 0.95; }
        case 2u: { strength *= light_randoms[random] * 0.2 + 0.8; }
        case 3u: { strength *= light_randoms[256u + random] * 0.4 + 0.6; }
        default: {}
    }
    let contribution = min(light.color.rgb * strength, vec3(1.0));
    if light.effect.y != 0u {
        return max(illumination - contribution, vec3(0.0));
    }
    return illumination + contribution;
}

// `FLightManager::LightAndFog` (HP1 `0x10b02b10`) evaluated per pixel instead
// of per vertex; `ActorVertexLighting::color` is the vertex version.
fn actor_light(input: VertexOutput) -> vec3<f32> {
    let lighting = actor_lightings[input.actor_lighting];
    let position = input.world_position;
    // Opposite faces of a two-sided mesh cancel at their shared vertices, and
    // the light manager shades with the near-zero normal that leaves. Undo
    // only the shortening that interpolation adds.
    let normal = input.world_normal * inverseSqrt(max(dot(input.world_normal, input.world_normal), 0.00000001))
        * min(input.normal_length, 1.0);
    let view = position - lighting.eye.xyz;
    let view_squared = max(dot(view, view), 0.0001);
    let first = input.actor_lighting * ACTOR_LIGHTS;
    var color = lighting.ambient.rgb;
    for (var index = first; index < first + u32(lighting.params.z); index++) {
        let light = actor_lights[index];
        let offset = light.position_radius.xyz - position;
        let distance_squared = max(dot(offset, offset), 0.0001);
        let distance = sqrt(distance_squared);
        var toward = offset;
        var incidence = dot(offset, normal) / distance;
        if light.direction.w == 2.0 {
            toward = normal * distance;
            incidence = 1.0;
        } else if light.direction.w == 1.0 {
            toward = light.direction.xyz * distance;
            incidence = dot(normal, light.direction.xyz);
        }
        if lighting.params.y != 0.0 {
            incidence = (incidence + 1.0) * (incidence + 1.0) - 1.5;
        }
        incidence = max(incidence * lighting.ambient.w, 0.0);
        if lighting.eye.w > 0.0 {
            let reflected = toward - normal * (2.0 * dot(toward, normal));
            let along = max(dot(reflected, view), 0.0);
            let highlight = along / (distance_squared * view_squared) * along - lighting.params.x;
            incidence += lighting.eye.w * max(highlight, 0.0);
        }
        if incidence > 0.0 {
            let falloff = min((light.position_radius.w - distance) * light.color.w, 1.0);
            color += light.color.rgb * (falloff * incidence);
            if light.flags.x != 0u {
                color = max(color, vec3(0.0));
            }
        }
    }
    // The original's unsigned compare turns a negative total into one.
    return select(min(color, vec3(1.0)), vec3(1.0), color < vec3(0.0));
}

// Light that Modern adds to the original's.
fn added_light(input: VertexOutput) -> vec3<f32> {
    return indirect_light(input) + window_light(input);
}

// Light the static world reflects onto this pixel, as linear light that
// scales a linear surface colour.
fn indirect_light(input: VertexOutput) -> vec3<f32> {
    let strength = probe_grid.params.x;
    let world = input.lighting_index != 0xffffffffu;
    if strength == 0.0 || input.environment_color.r >= 0.0
        || (!world && (input.flags & VERTEX_INDIRECT_LIGHT) == 0u) {
        return vec3(0.0);
    }
    // A two-sided mesh's cancelled normals face nowhere in particular.
    let normal = input.world_normal * inverseSqrt(max(dot(input.world_normal, input.world_normal), 0.00000001))
        * min(input.normal_length, 1.0);
    let spacing = probe_grid.origin.w;
    let toward_eye = normalize(camera.camera_position.xyz - input.world_position);
    // Start off the surface, so a wall does not hide its own probes.
    let position = input.world_position + (normal * 0.2 + toward_eye * 0.1) * spacing;
    let cell_position = (position - probe_grid.origin.xyz) / spacing;
    let last = vec3<i32>(probe_grid.size.xyz) - vec3(1);
    let base = vec3<i32>(floor(cell_position));
    let fraction = cell_position - floor(cell_position);
    var light = vec3(0.0);
    var total = 0.0;
    for (var corner = 0u; corner < 8u; corner++) {
        let offset = vec3<i32>(vec3(corner, corner >> 1u, corner >> 2u) & vec3(1u));
        let cell = base + offset;
        if any(cell < vec3(0)) || any(cell > last) {
            continue;
        }
        let probe = textureLoad(probe_cells, cell, 0).r;
        if probe == NO_PROBE {
            continue;
        }
        let blend = mix(vec3(1.0) - fraction, fraction, vec3<f32>(offset));
        var weight = max(blend.x * blend.y * blend.z, 0.0001);
        let probe_position = probe_grid.origin.xyz + vec3<f32>(cell) * spacing;
        // Prefer probes in front of the surface.
        let facing = dot(normalize(probe_position - input.world_position), normal) * 0.5 + 0.5;
        weight *= facing * facing + 0.05;
        weight *= probe_visibility(probe, position - probe_position);
        light += probe_light(probe, normal) * weight;
        total += weight;
    }
    if total <= 0.0 {
        return vec3(0.0);
    }
    // Reflected light fills shadows. Where a room is bright already, it levels
    // off so that they stay dark enough to give the room its depth.
    light = light / total * strength;
    return light / (1.0 + dot(light, vec3(1.0 / 3.0)) / probe_grid.params.w);
}

// The chance that nothing stands between a probe and a point `offset` from
// it, by Chebyshev's inequality on the distances its rays found.
fn probe_visibility(probe: u32, offset: vec3<f32>) -> f32 {
    let range = probe_grid.size.w;
    let distance = length(offset);
    let tiles = probe_grid.params.yz;
    let tile = vec2(f32(probe % u32(tiles.x)), f32(probe / u32(tiles.x)));
    let uv = (tile * PROBE_DISTANCE_TILE + vec2(1.0) + octahedral(offset / max(distance, 0.001)) * PROBE_DISTANCE_TEXELS)
        / (tiles * PROBE_DISTANCE_TILE);
    let moments = textureSampleLevel(probe_distances, visibility_sampler, uv, 0.0).rg * range;
    if distance <= moments.x {
        return 1.0;
    }
    let variance = max(moments.y * moments.y, 4.0);
    let beyond = distance - moments.x;
    let chance = variance / (variance + beyond * beyond);
    return max(chance * chance * chance, 0.0001);
}

// A direction's point in the unit square of an octahedral map.
fn octahedral(direction: vec3<f32>) -> vec2<f32> {
    let point = direction.xy / (abs(direction.x) + abs(direction.y) + abs(direction.z));
    let folded = (vec2(1.0) - abs(point.yx)) * select(vec2(-1.0), vec2(1.0), point >= vec2(0.0));
    return select(folded, point, direction.z >= 0.0) * 0.5 + vec2(0.5);
}

fn probe_light(probe: u32, normal: vec3<f32>) -> vec3<f32> {
    let squared = normal * normal;
    let side = select(vec3(0u), vec3(1u), normal < vec3(0.0));
    let facing = probes[probe][side.x].rgb * squared.x
        + probes[probe][2u + side.y].rgb * squared.y
        + probes[probe][4u + side.z].rgb * squared.z;
    let length_squared = squared.x + squared.y + squared.z;
    if length_squared > 0.99 {
        return facing;
    }
    var average = vec3(0.0);
    for (var index = 0u; index < 6u; index++) {
        average += probes[probe][index].rgb / 6.0;
    }
    return facing + average * (1.0 - length_squared);
}

// How much of a light's reach to `position` actors leave open.
fn actor_shadow(identity: u32, light_position: vec3<f32>, position: vec3<f32>) -> f32 {
    if identity == 0u {
        return 1.0;
    }
    for (var slot = 0u; slot < ACTOR_SHADOW_SLOTS; slot++) {
        let shadow = actor_shadow_slots[slot];
        if shadow.light == identity {
            return 1.0 - shadow.strength * actor_shadow_coverage(slot, shadow.radius, position - light_position);
        }
    }
    return 1.0;
}

fn actor_shadow_coverage(slot: u32, radius: f32, offset: vec3<f32>) -> f32 {
    // Cube faces store perspective depth along their own axis.
    let axis = abs(offset);
    let depth = max(axis.x, max(axis.y, axis.z)) - ACTOR_SHADOW_BIAS;
    if depth <= ACTOR_SHADOW_NEAR || depth >= radius {
        return 0.0;
    }
    let reference = radius / (radius - ACTOR_SHADOW_NEAR) * (1.0 - ACTOR_SHADOW_NEAR / depth);
    let direction = normalize(offset);
    let helper = select(vec3(0.0, 1.0, 0.0), vec3(1.0, 0.0, 0.0), abs(direction.y) > 0.9);
    let right = normalize(cross(helper, direction));
    let up = cross(direction, right);
    let spacing = ACTOR_SHADOW_SOFTNESS * 2.0 / f32(textureDimensions(actor_shadow_maps).x);
    var open = 0.0;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let sample_direction = direction + (right * f32(x) + up * f32(y)) * spacing;
            // A tent filter: 1, 2 and 4 sixteenths by distance from the middle.
            let weight = f32((2 - abs(x)) * (2 - abs(y))) / 16.0;
            open += weight * textureSampleCompareLevel(
                actor_shadow_maps,
                actor_shadow_sampler,
                sample_direction,
                slot,
                reference,
            );
        }
    }
    return 1.0 - open;
}

// `GMath.SinTab`: 16384 samples of a 65536-unit turn.
fn sin_table(angle: i32) -> f32 {
    let index = (angle >> 2u) & 0x3fff;
    return sin(f32(index) * (6.2831853 / 16384.0));
}

// A dynamic light has no shadow mask: Render.dll fills its shadow buffer
// with 0x7f (HP1 `0x10b02970`, HP2 `0x10b02990`), against 255 for a fully lit
// static texel, which is 127 / 127.5 on the authored 0..2 visibility scale.
fn light_visibility(light: RealtimeLight, uv: vec2<f32>) -> f32 {
    if light.visibility.x < 0.0 {
        return 127.0 / 127.5;
    }
    return textureSample(visibility_texture, visibility_sampler, uv).r * 2.0;
}

fn ue1_distance_falloff(distance_squared: f32) -> f32 {
    let value = sqrt(distance_squared + 0.0001);
    return min((1.0 + 2.0 * value * value * value - 3.0 * value * value) / value, 1.0);
}

fn srgb_to_linear(color: vec3<f32>) -> vec3<f32> {
    let low = color / 12.92;
    let high = pow((color + vec3(0.055)) / 1.055, vec3(2.4));
    return select(high, low, color <= vec3(0.04045));
}

fn apply_opacity(input: VertexOutput, color: vec4<f32>) -> vec4<f32> {
    // HP1's mesh path multiplies vertex RGBA by Opacity before alpha blending.
    // Environment/Unlit subsequently overwrite RGB and alpha, so opacity no
    // longer scales the source color in that path.
    if input.environment_color.r >= 0.0 {
        return color;
    }
    return color * input.vertex_color.a;
}

fn preserve_environment_coverage(input: VertexOutput, color: vec4<f32>) -> vec4<f32> {
    // Retail consumes the environment vertex alpha as zero, but its backbuffer
    // alpha is otherwise unused. Modern uses target alpha to distinguish
    // geometry from the backdrop, so opaque environment meshes retain coverage.
    return select(color, vec4(color.rgb, 1.0), input.environment_color.r >= 0.0);
}

fn inverse_alpha(input: VertexOutput, color: vec4<f32>) -> vec4<f32> {
    // HP2 D3DDrv modulates texture alpha by the diffuse alpha that Render.dll
    // supplies per Lumos surface; the blend then keeps that fraction of the
    // destination. RGB is not premultiplied.
    return vec4(color.rgb, color.a * input.vertex_color.a);
}

fn masked_alpha(input: VertexOutput, texture_alpha: f32, final_alpha: f32) -> f32 {
    // The fixed alpha test sees environment diffuse alpha after texture-stage
    // modulation. Ordinary masked materials retain their texture-alpha test.
    return select(texture_alpha, final_alpha, input.environment_color.r >= 0.0);
}

fn clip_to_portal(input: VertexOutput) {
    if dot(vec4(input.world_position, 1.0), camera.clip_plane) < 0.0 {
        discard;
    }
}
