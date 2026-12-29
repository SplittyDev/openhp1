//! Typed decoding and triangulation of the UE1 map structures used by HP1.

mod actor;
mod bsp;
mod decode;
mod error;
mod level;
mod lighting;
mod mesh;
mod model;
mod moving_brush;
mod polys;
mod sky;

pub use actor::{Actor, ActorProperties};
pub use bsp::{
    BspNode, BspSurface, BspVertex, ConvexLeaf, LightMap, PolyFlags, PrimitiveBounds, Zone,
};
pub use error::{Error, Result};
pub use level::{Level, ReachSpec, world_model_export};
pub use lighting::{
    ActorLightCache, ActorLightKey, ActorLightSlot, ActorLightingFrame, ActorVertexLighting,
    AuthoredLight, AuthoredLightmap, BrushLightmap, DYNAMIC_LIGHT_VISIBILITY, DynamicActorLight,
    DynamicLightmapSurface, LightActor, LightAnimation, LightRandoms, LightVisibility,
    LightmapImage, LitActor, MoverLightSource, SurfaceFrame, VertexLighting, bsp_leaf_at,
    bsp_sphere_leaves, bsp_zone_at, bsp_zone_at_checked, default_light_falloff, effect_is_animated,
    hsb_to_rgb, hsv_color, hue_saturation_color, light_color, light_inner_falloff_scale,
    light_is_animated, light_world_radius, lightmap_ambient_color, non_incidence_falloff,
    uses_default_light_falloff,
};
pub use mesh::TriangleMesh;
pub use model::Model;
pub use moving_brush::{BrushFragment, filter_brush_polygon};
pub use polys::{BrushPolygon, BrushPolys};
pub use sky::{Rotator, SkyZone};
