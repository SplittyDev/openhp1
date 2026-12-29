struct VolumetricSettings {
    view_projection: mat4x4<f32>,
    inverse_view_projection: mat4x4<f32>,
    camera_position: vec4<f32>,
    camera_forward: vec4<f32>,
    projection: vec4<f32>,
    haze: vec4<f32>,
};

@group(0) @binding(0)
var scene_depth: texture_depth_2d;

@group(0) @binding(1)
var<uniform> settings: VolumetricSettings;

@group(0) @binding(2)
var point_shadows: texture_depth_cube_array;

@group(0) @binding(3)
var point_shadow_sampler: sampler_comparison;

struct VolumeOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) position_radius: vec4<f32>,
    @location(1) @interpolate(flat) color_fog: vec4<f32>,
    @location(2) @interpolate(flat) profile: vec4<f32>,
};

@vertex
fn vertex_volume(
    @builtin(vertex_index) vertex_index: u32,
    @location(0) position_radius: vec4<f32>,
    @location(1) color_fog: vec4<f32>,
    @location(2) profile: vec4<f32>,
) -> VolumeOutput {
    const CORNERS = array<vec2<f32>, 6>(
        vec2(0.0, 0.0),
        vec2(1.0, 0.0),
        vec2(0.0, 1.0),
        vec2(0.0, 1.0),
        vec2(1.0, 0.0),
        vec2(1.0, 1.0),
    );
    let radius = position_radius.w;
    let camera_offset = position_radius.xyz - settings.camera_position.xyz;
    let camera_distance = dot(camera_offset, settings.camera_forward.xyz);
    var low = vec2(3.0);
    var high = vec2(3.0);
    if camera_distance + radius > settings.projection.z {
        if camera_distance <= radius {
            low = vec2(-1.0);
            high = vec2(1.0);
        } else {
            let clip = settings.view_projection * vec4(position_radius.xyz, 1.0);
            // The slopes of the lines from the camera that touch the sphere.
            let side = clip.xy * settings.projection.xy;
            let depth_squared = camera_distance * camera_distance;
            let radius_squared = radius * radius;
            let tangent = radius * sqrt(side * side + vec2(depth_squared - radius_squared));
            let scale = settings.projection.xy * (depth_squared - radius_squared);
            low = clamp((side * camera_distance - tangent) / scale, vec2(-1.0), vec2(1.0));
            high = clamp((side * camera_distance + tangent) / scale, vec2(-1.0), vec2(1.0));
        }
    }
    var output: VolumeOutput;
    output.position = vec4(mix(low, high, CORNERS[vertex_index]), 0.0, 1.0);
    output.position_radius = position_radius;
    output.color_fog = color_fog;
    output.profile = profile;
    return output;
}

fn point_visibility(position: vec3<f32>, center: vec3<f32>, far_plane: f32, shadow_index: i32) -> f32 {
    let offset = position - center;
    let distance = max(max(abs(offset.x), abs(offset.y)), abs(offset.z));
    if distance <= 1.0 {
        return 1.0;
    }
    let reference = far_plane / (far_plane - 1.0)
        - far_plane / ((far_plane - 1.0) * distance);
    return textureSampleCompareLevel(
        point_shadows,
        point_shadow_sampler,
        offset,
        shadow_index,
        reference - 0.002,
    );
}

fn point_phase(incoming: vec3<f32>, outgoing: vec3<f32>) -> f32 {
    return volumetric_henyey_greenstein(dot(incoming, outgoing), 0.25) * 5.0;
}

const LOCAL_LIGHT_CORE_RADIUS_SQUARED = 0.0225;

@fragment
fn fragment_volume(input: VolumeOutput) -> @location(0) vec4<f32> {
    let dimensions = vec2<i32>(textureDimensions(scene_depth));
    let pixel = clamp(vec2<i32>(input.position.xy), vec2(0), dimensions - vec2(1));
    let depth = textureLoad(scene_depth, pixel, 0);
    let uv = (vec2<f32>(pixel) + vec2(0.5)) / vec2<f32>(dimensions);
    let clip = vec4(uv * vec2(2.0, -2.0) + vec2(-1.0, 1.0), depth, 1.0);
    let world_h = settings.inverse_view_projection * clip;
    let world = world_h.xyz / world_h.w;
    let ray = world - settings.camera_position.xyz;
    let ray_length = length(ray);
    if ray_length <= 0.0001 {
        discard;
    }
    let ray_direction = ray / ray_length;
    let radius = input.position_radius.w;
    let normalized_depth = ray_length / radius;
    let ray_origin = (settings.camera_position.xyz - input.position_radius.xyz) / radius;
    let b = dot(ray_direction, ray_origin);
    let c = dot(ray_origin, ray_origin) - 1.0;
    let discriminant = b * b - c;
    if discriminant < 0.0 {
        discard;
    }
    let half_chord = sqrt(discriminant);
    var start = -b - half_chord;
    var end = -b + half_chord;
    if end < 0.0 || start > normalized_depth {
        discard;
    }
    start = max(start, 0.0);
    end = min(end, normalized_depth);

    var density = 0.0;
    var visibility_sum = 0.0;
    if input.profile.y > 0.5 {
        const STEP_COUNT = 32;
        let step_length = (end - start) / f32(STEP_COUNT);
        let world_step_length = step_length * radius;
        let shadow_index = i32(input.profile.y - 1.0);
        var path_transmittance = 1.0;
        for (var index = 0; index < STEP_COUNT; index += 1) {
            let distance = start + (f32(index) + 0.5) * step_length;
            let normalized_position = ray_origin + ray_direction * distance;
            let world_position = input.position_radius.xyz + normalized_position * radius;
            let radius_squared = dot(normalized_position, normalized_position);
            let edge_fade = max(1.0 - radius_squared, 0.0);
            let local_density = edge_fade * edge_fade
                / (radius_squared + LOCAL_LIGHT_CORE_RADIUS_SQUARED);
            let visibility = point_visibility(
                world_position,
                input.position_radius.xyz,
                input.profile.z,
                shadow_index,
            );
            visibility_sum += visibility;
            let incoming = normalize(world_position - input.position_radius.xyz);
            let haze = volumetric_dust(world_position, settings.projection.w, settings.haze);
            let extinction = 0.00025 * settings.haze.y * haze;
            density += path_transmittance
                * local_density
                * point_phase(incoming, -ray_direction)
                * visibility
                * step_length
                * settings.haze.y
                * haze;
            path_transmittance *= volumetric_segment_transmittance(
                extinction,
                world_step_length,
            );
        }
    } else {
        let integral_start = -(c * start + b * start * start + start * start * start / 3.0);
        let integral_end = -(c * end + b * end * end + end * end * end / 3.0);
        density = max((integral_end - integral_start) * 0.75, 0.0);
    }
    if u32(settings.camera_position.w + 0.5) == 2u {
        let visibility = visibility_sum / 32.0;
        return vec4(1.0 - visibility, visibility, 0.0, 0.0);
    }
    if input.profile.y <= 0.5 {
        // The haze along the whole ray, by how dense the sphere is there. A
        // single sample would slide through the haze as the camera moves.
        const HAZE_STEPS = 12;
        var haze = 0.0;
        var total = 0.0;
        for (var index = 0; index < HAZE_STEPS; index += 1) {
            let distance = mix(start, end, (f32(index) + 0.5) / f32(HAZE_STEPS));
            let position = ray_origin + ray_direction * distance;
            let weight = max(1.0 - dot(position, position), 0.0001);
            let world_position = input.position_radius.xyz + position * radius;
            haze += weight * volumetric_dust(world_position, settings.projection.w, settings.haze);
            total += weight;
        }
        // The fog covers what lies behind it, so overlapping fog thickens
        // without getting brighter than its own colour.
        let cover = 1.0 - exp(-density * settings.haze.y * haze / total * input.profile.x);
        return vec4(input.color_fog.rgb, input.color_fog.a) * cover;
    }
    return vec4(
        input.color_fog.rgb * density,
        min(density * input.color_fog.a, 1.0),
    );
}
