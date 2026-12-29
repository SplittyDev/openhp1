// How far each lamp's light gets (`renderer/lamp_reach.rs`).

@group(0) @binding(2)
var lamp_reach: texture_2d<f32>;

const LAMP_TILE = 16.0;
const LAMP_TILES_ACROSS = 64;

// How far the light of the lamp with this tile gets in a direction.
fn lamp_distance(tile: i32, direction: vec3<f32>) -> f32 {
    let texel = min(octahedral(direction) * LAMP_TILE, vec2(LAMP_TILE - 1.0));
    let corner = vec2(tile % LAMP_TILES_ACROSS, tile / LAMP_TILES_ACROSS) * i32(LAMP_TILE);
    return textureLoad(lamp_reach, corner + vec2<i32>(texel), 0).r;
}

// A direction's point in the unit square of an octahedral map.
fn octahedral(direction: vec3<f32>) -> vec2<f32> {
    let point = direction.xy / (abs(direction.x) + abs(direction.y) + abs(direction.z));
    let folded = (vec2(1.0) - abs(point.yx)) * select(vec2(-1.0), vec2(1.0), point >= vec2(0.0));
    return select(folded, point, direction.z >= 0.0) * 0.5 + vec2(0.5);
}
