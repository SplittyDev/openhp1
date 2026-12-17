use openhp1_runtime::ScriptedTextureDraw;
use openhp1_texture::{Color, MipLevel, ScriptedTile, draw_masked_color_tile};

use super::*;

/// A `ScriptedTexture` the scene draws: the `PostLoad` image `Tick` copies
/// back before each `RenderTexture` event, its palette, and the scene
/// textures (with their masking) that show it.
pub(super) struct AnimatedScriptedTexture {
    pub(super) id: SceneObjectId,
    pub(super) source: MipLevel,
    pub(super) palette: Palette,
    pub(super) subscribers: Vec<(usize, bool)>,
}

pub(super) fn register_scripted_texture(
    animations: &mut TextureAnimations,
    decoded: &DecodedTexture,
    texture: usize,
    masked: bool,
) -> Result<()> {
    if decoded.texture.scripted.is_none() {
        return Ok(());
    }
    if let Some(existing) = animations
        .scripted
        .iter_mut()
        .find(|scripted| scripted.id == decoded.id)
    {
        existing.subscribers.push((texture, masked));
        return Ok(());
    }
    animations.scripted.push(AnimatedScriptedTexture {
        id: decoded.id.clone(),
        source: decoded
            .texture
            .mips
            .first()
            .context("scripted texture has no mip levels")?
            .clone(),
        palette: decoded.palette.clone(),
        subscribers: vec![(texture, masked)],
    });
    Ok(())
}

impl LoadedScene {
    /// The `ScriptedTexture`s the scene draws, whose `RenderTexture` events
    /// the runtime runs each frame.
    pub fn scripted_textures(&self) -> Vec<RuntimeObject> {
        self.water_animations
            .scripted
            .iter()
            .map(|scripted| RuntimeObject {
                package: Arc::from(scripted.id.package.as_str()),
                export_index: scripted.id.export_index,
            })
            .collect()
    }

    /// Finishes one `UScriptedTexture::Tick` (HP2 `Engine.dll`
    /// `0x10426780`): restores the texture's source image, draws the glyphs
    /// its `RenderTexture` event produced, and returns the scene textures to
    /// upload.
    pub fn draw_scripted_texture(
        &mut self,
        texture: &RuntimeObject,
        draws: &[ScriptedTextureDraw],
    ) -> Result<Vec<usize>> {
        let Some(index) = self.water_animations.scripted.iter().position(|scripted| {
            scripted.id.package == texture.package.as_ref()
                && scripted.id.export_index == texture.export_index
        }) else {
            return Ok(Vec::new());
        };
        let mut image = self.water_animations.scripted[index].source.clone();
        for draw in draws {
            let page = self.scripted_glyph_page(&draw.page)?;
            let Some(page) = page.as_deref() else {
                continue;
            };
            let scripted = &self.water_animations.scripted[index];
            let color = scripted.palette.best_match(
                Color {
                    red: draw.color[0],
                    green: draw.color[1],
                    blue: draw.color[2],
                    alpha: draw.color[3],
                },
                0,
            );
            draw_masked_color_tile(
                &mut image,
                page,
                ScriptedTile {
                    x: draw.x,
                    y: draw.y,
                    xl: draw.xl,
                    yl: draw.yl,
                    u: draw.u,
                    v: draw.v,
                    ul: draw.ul,
                    vl: draw.vl,
                },
                color,
            );
        }
        let scripted = &self.water_animations.scripted[index];
        let mut changed = Vec::with_capacity(scripted.subscribers.len());
        for &(texture, masked) in &scripted.subscribers {
            let rgba = image.rgba(&scripted.palette, masked)?;
            if let Some(target) = self.render.textures.get_mut(texture)
                && target.rgba != rgba
            {
                target.rgba = rgba;
                changed.push(texture);
            }
        }
        Ok(changed)
    }

    /// The first mip of a font page texture the scripted text natives draw
    /// glyphs from, or `None` when it cannot be decoded.
    fn scripted_glyph_page(&mut self, page: &RuntimeObject) -> Result<Option<Arc<MipLevel>>> {
        let id = SceneObjectId {
            package: page.package.to_string(),
            export_index: page.export_index,
        };
        if let Some(page) = self.water_animations.scripted_pages.get(&id) {
            return Ok(page.clone());
        }
        let package = self
            .actor_render
            .packages
            .load_path(Path::new(page.package.as_ref()))?;
        let decoded = match Texture::decode(&package, page.export_index) {
            Ok(texture) => texture.mips.into_iter().next().map(Arc::new),
            Err(error) => {
                warn!(%error, "could not decode a scripted texture font page");
                None
            }
        };
        self.water_animations
            .scripted_pages
            .insert(id, decoded.clone());
        Ok(decoded)
    }
}
