// Depth of the actors that block a light, for one face of its cube map.
struct Face {
    view_projection: mat4x4<f32>,
};

@group(0) @binding(0)
var<uniform> face: Face;

@group(1) @binding(0)
var color_texture: texture_2d<f32>;

@group(1) @binding(1)
var color_sampler: sampler;

struct ShadowOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) texture_coordinates: vec2<f32>,
};

@vertex
fn vertex_shadow(
    @location(0) position: vec3<f32>,
    @location(1) texture_coordinates: vec2<f32>,
) -> ShadowOutput {
    var output: ShadowOutput;
    output.position = face.view_projection * vec4(position, 1.0);
    output.texture_coordinates = texture_coordinates;
    return output;
}

@fragment
fn fragment_shadow_masked(input: ShadowOutput) {
    if textureSample(color_texture, color_sampler, input.texture_coordinates).a < 0.5 {
        discard;
    }
}
