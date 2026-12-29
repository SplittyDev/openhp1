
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
                let through = textureSampleLevel(
                    window_pictures,
                    window_sampler,
                    inside_window(window, uv, level),
                    i32(window.color.w),
                    level,
                ).a;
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
            * window_soft_shadow(window, uv, scale, depth)
            * (inside.x * inside.y * facing * left);
    }
    return light;
}

// The shadow of actors, softer farther from the glass.
fn window_soft_shadow(window: Window, uv: vec2<f32>, scale: vec2<f32>, depth: f32) -> f32 {
    if window.direction.w == 0.0 {
        return 1.0;
    }
    let step = scale * (1.0 + depth * 0.004);
    var open = 0.0;
    for (var corner = 0u; corner < 4u; corner++) {
        let side = vec2(f32(corner & 1u), f32(corner >> 1u)) * 2.0 - vec2(1.0);
        open += 0.25 * window_unshadowed(window, uv + side * step * 0.6, depth);
    }
    return open;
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
                inside_window(window, uv + vec2(f32(x), f32(y)) * edge * 0.5, level),
                i32(window.color.w),
                level,
            ).rgb;
        }
    }
    return total;
}
