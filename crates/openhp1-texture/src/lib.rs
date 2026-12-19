//! Decoders for the paletted UE1 textures and fonts used by the HP games.

mod decode;
mod error;
mod fire;
mod font;
mod palette;
mod scripted;
mod texture;
mod wave;

pub use error::{Error, Result};
pub use fire::{FireAnimation, FireRng, FireSpark, FireTexture};
pub use font::{Font, FontCharacter, FontPage};
pub use palette::{Color, Palette};
pub use scripted::{ScriptedTexture, ScriptedTile, draw_masked_color_tile};
pub use texture::{
    IceAnimation, IcePanningStyle, IceTexture, IceTimeMethod, MipLevel, Texture,
    TextureRenderFlags, WaterAnimation, WaterDrop, WetTexture, texture_poly_flags,
};
pub use wave::{WaveAnimation, WaveTexture};

/// Identifies authored window texture paths without deciding whether they may
/// emit light in a particular renderer.
pub fn is_window_texture_name(name: &str) -> bool {
    let mut segments = name.split('.');
    let _package = segments.next();
    let Some(object) = segments.next_back() else {
        return false;
    };
    object.to_ascii_lowercase().contains("window")
        || segments.any(|segment| {
            ["window", "windows", "window frame", "window frames"]
                .iter()
                .any(|group| segment.eq_ignore_ascii_case(group))
        })
}

pub fn window_mask_filename(name: &str) -> String {
    let stem = name.chars().map(|character| match character {
        'a'..='z' | 'A'..='Z' | '0'..='9' | '.' | '-' | '_' => character,
        _ => '_',
    });
    stem.chain(".png".chars()).collect()
}

#[cfg(test)]
mod tests {
    use super::{is_window_texture_name, window_mask_filename};

    #[test]
    fn identifies_window_groups_and_object_names() {
        assert!(is_window_texture_name("HP_K.Window Frames.Win14_T1"));
        assert!(is_window_texture_name("HP_Outside.windows.Exteriorwindow"));
        assert!(is_window_texture_name("HP_C.Detail.gryffindorwindow"));
        assert!(!is_window_texture_name("HPBase.FXPackage.Spells.WIN_A"));
        assert!(!is_window_texture_name(
            "Hub2_Greenhouse.Wall.Greenhousewall"
        ));
    }

    #[test]
    fn window_mask_filenames_replace_unsafe_characters() {
        assert_eq!(
            window_mask_filename("HP_K.Window Frames.Win14_T1"),
            "HP_K.Window_Frames.Win14_T1.png"
        );
    }
}
