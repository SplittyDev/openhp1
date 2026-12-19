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
    // LightPhase * 256.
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
    @location(7) environment_map: f32,
    @location(8) lighting_coordinates: vec2<f32>,
    @location(9) lighting_index: u32,
    @location(10) uv_effect_scale: vec2<f32>,
    @location(11) node_plane_normal: vec3<f32>,
    @location(12) macro_texture_coordinates: vec2<f32>,
    @location(13) detail_texture_coordinates: vec2<f32>,
    @location(14) attachment_flags: vec2<u32>,
    @location(15) coplanar_yield: f32,
) -> VertexOutput {
    var output: VertexOutput;
    output.clip_position = camera.view_projection * vec4(position, 1.0);
    // A moving-brush polygon on a same-facing world surface comes after that
    // surface in Render.dll's coplanar chain, which its span buffer draws in
    // order, so the world surface wins where both cover a pixel.
    if coplanar_yield > 0.5 {
        output.clip_position.z += COPLANAR_YIELD_DEPTH * output.clip_position.w;
    }
    output.environment_color = vec4(-1.0);
    if environment_map > 0.5 {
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
    output.lighting_index = lighting_index;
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
        let light = apply_realtime_light_display(input, vec4(0.5, 0.5, 0.5, 1.0));
        return vec4(color.rgb * light.rgb * 2.0, color.a);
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
    return apply_realtime_light_display(input, vec4(0.5, 0.5, 0.5, 1.0));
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
    return vec4(srgb_to_linear(display_color.rgb), display_color.a);
}

fn apply_realtime_light_display(input: VertexOutput, color: vec4<f32>) -> vec4<f32> {
    clip_to_portal(input);
    if input.environment_color.r >= 0.0 {
        return vec4(
            color.rgb * input.environment_color.rgb,
            color.a * input.environment_color.a,
        );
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
