use std::{fmt, str::FromStr};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum RendererMode {
    #[default]
    Classic,
    Modern,
}

impl FromStr for RendererMode {
    type Err = RendererSettingError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.to_ascii_lowercase().as_str() {
            "classic" => Ok(Self::Classic),
            "modern" => Ok(Self::Modern),
            _ => Err(RendererSettingError::new(
                "renderer",
                value,
                "classic, modern",
            )),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ToneMapper {
    AgX,
    #[default]
    Reinhard,
    Aces,
}

impl FromStr for ToneMapper {
    type Err = RendererSettingError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.to_ascii_lowercase().as_str() {
            "agx" => Ok(Self::AgX),
            "reinhard" | "classic" => Ok(Self::Reinhard),
            "aces" => Ok(Self::Aces),
            _ => Err(RendererSettingError::new(
                "tone mapper",
                value,
                "agx, reinhard, aces",
            )),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum AmbientOcclusion {
    Off,
    Ssao,
    #[default]
    XeGtao,
}

impl FromStr for AmbientOcclusion {
    type Err = RendererSettingError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.to_ascii_lowercase().as_str() {
            "off" => Ok(Self::Off),
            "ssao" => Ok(Self::Ssao),
            "xegtao" | "gtao" => Ok(Self::XeGtao),
            _ => Err(RendererSettingError::new(
                "ambient occlusion",
                value,
                "off, ssao, xegtao",
            )),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Antialiasing {
    Off,
    Fxaa,
    #[default]
    Smaa,
}

impl Antialiasing {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Fxaa => "FXAA",
            Self::Smaa => "SMAA",
        }
    }
}

impl FromStr for Antialiasing {
    type Err = RendererSettingError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.to_ascii_lowercase().as_str() {
            "off" => Ok(Self::Off),
            "fxaa" => Ok(Self::Fxaa),
            "smaa" => Ok(Self::Smaa),
            _ => Err(RendererSettingError::new(
                "anti-aliasing",
                value,
                "off, fxaa, smaa",
            )),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DisplaySettings {
    pub brightness: f32,
    pub contrast: f32,
}

impl Default for DisplaySettings {
    fn default() -> Self {
        Self::for_mode(RendererMode::Classic)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VolumetricTuning {
    pub debug_view: VolumetricDebugView,
    pub haze_size: f32,
    pub haze_density: f32,
    pub haze_opacity: f32,
    pub haze_speed: f32,
}

#[repr(u32)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum VolumetricDebugView {
    #[default]
    Composite,
    Scattering,
    LocalVisibility,
}

impl VolumetricDebugView {
    pub const ALL: [Self; 3] = [Self::Composite, Self::Scattering, Self::LocalVisibility];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Composite => "Composite",
            Self::Scattering => "Scattering only",
            Self::LocalVisibility => "Local-light visibility",
        }
    }

    pub(crate) const fn shader_id(self) -> u32 {
        self as u32
    }
}

impl Default for VolumetricTuning {
    fn default() -> Self {
        Self {
            debug_view: VolumetricDebugView::Composite,
            haze_size: 75.0,
            haze_density: 1.0,
            haze_opacity: 1.0,
            haze_speed: 25.0,
        }
    }
}

impl DisplaySettings {
    pub const fn for_mode(mode: RendererMode) -> Self {
        match mode {
            RendererMode::Classic => Self {
                brightness: 0.5,
                contrast: 1.0,
            },
            RendererMode::Modern => Self::for_tone_mapper(ToneMapper::Reinhard),
        }
    }

    pub const fn for_tone_mapper(tone_mapper: ToneMapper) -> Self {
        match tone_mapper {
            ToneMapper::AgX => Self {
                brightness: 0.6,
                contrast: 0.9,
            },
            ToneMapper::Reinhard => Self {
                brightness: 0.66,
                contrast: 1.05,
            },
            ToneMapper::Aces => Self {
                brightness: 0.64,
                contrast: 0.75,
            },
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RendererSettings {
    pub mode: RendererMode,
    /// Enables the original three-band `UTexture::DetailTexture` pass.
    pub detail_textures: bool,
    /// Enables the high-resolution PC CRT presentation effect in Classic mode.
    pub crt_effect: bool,
    pub tone_mapper: ToneMapper,
    pub ambient_occlusion: AmbientOcclusion,
    pub antialiasing: Antialiasing,
    /// Shows the fog that levels place around some lights.
    pub volumetric_lighting: bool,
    /// Lights actors per pixel instead of per vertex.
    pub actor_pixel_lighting: bool,
    /// Lets actors cast shadows from the lights around them.
    pub actor_shadows: bool,
    /// Adds the diffuse light surfaces reflect onto each other and actors.
    pub global_illumination: bool,
    /// Makes windows glow and cast their coloured light into the room.
    pub window_light: bool,
    /// Shows soft beams of window light in the air. Needs `window_light`.
    pub godrays: bool,
    /// Lets dust drift through the light of windows and lamps. Needs
    /// `window_light`.
    pub dust: bool,
    /// Shows a soft halo around flames and lamps.
    pub lamp_glow: bool,
    /// Lets magical sparkles light their surroundings in their own colour. The
    /// scene gathers this light, so whoever drives it applies the setting.
    pub spell_light: bool,
}

impl Default for RendererSettings {
    fn default() -> Self {
        Self {
            mode: RendererMode::Classic,
            detail_textures: false,
            crt_effect: false,
            tone_mapper: ToneMapper::default(),
            ambient_occlusion: AmbientOcclusion::default(),
            antialiasing: Antialiasing::Smaa,
            volumetric_lighting: true,
            actor_pixel_lighting: true,
            actor_shadows: true,
            global_illumination: true,
            window_light: true,
            godrays: true,
            dust: true,
            lamp_glow: true,
            spell_light: true,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RendererSettingError {
    setting: &'static str,
    value: String,
    expected: &'static str,
}

impl RendererSettingError {
    fn new(setting: &'static str, value: &str, expected: &'static str) -> Self {
        Self {
            setting,
            value: value.to_owned(),
            expected,
        }
    }
}

impl fmt::Display for RendererSettingError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "unsupported {} {:?}; expected one of {}",
            self.setting, self.value, self.expected
        )
    }
}

impl std::error::Error for RendererSettingError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_renderer_choices() {
        assert_eq!(ToneMapper::default(), ToneMapper::Reinhard);
        assert_eq!(AmbientOcclusion::default(), AmbientOcclusion::XeGtao);
        assert_eq!(
            RendererSettings::default().tone_mapper,
            ToneMapper::Reinhard
        );
        assert_eq!(
            RendererSettings::default().ambient_occlusion,
            AmbientOcclusion::XeGtao
        );
        assert!(RendererSettings::default().volumetric_lighting);
        assert!(RendererSettings::default().actor_pixel_lighting);
        assert!(RendererSettings::default().actor_shadows);
        assert!(RendererSettings::default().global_illumination);
        assert!(RendererSettings::default().window_light);
        assert!(RendererSettings::default().godrays);
        assert!(RendererSettings::default().dust);
        assert!(RendererSettings::default().lamp_glow);
        assert!(RendererSettings::default().spell_light);
        assert!(!RendererSettings::default().detail_textures);
        assert!(!RendererSettings::default().crt_effect);
        assert_eq!(
            VolumetricTuning::default(),
            VolumetricTuning {
                debug_view: VolumetricDebugView::Composite,
                haze_size: 75.0,
                haze_density: 1.0,
                haze_opacity: 1.0,
                haze_speed: 25.0,
            }
        );
        assert_eq!(
            VolumetricDebugView::ALL.map(VolumetricDebugView::shader_id),
            [0, 1, 2]
        );
        assert_eq!("modern".parse(), Ok(RendererMode::Modern));
        assert_eq!("cLaSsIc".parse(), Ok(RendererMode::Classic));
        assert_eq!("agx".parse(), Ok(ToneMapper::AgX));
        assert_eq!("ReInHaRd".parse(), Ok(ToneMapper::Reinhard));
        assert_eq!("classic".parse(), Ok(ToneMapper::Reinhard));
        assert_eq!("aces".parse(), Ok(ToneMapper::Aces));
        assert_eq!("off".parse(), Ok(AmbientOcclusion::Off));
        assert_eq!("sSaO".parse(), Ok(AmbientOcclusion::Ssao));
        assert_eq!("XeGTAO".parse(), Ok(AmbientOcclusion::XeGtao));
        assert_eq!("gtao".parse(), Ok(AmbientOcclusion::XeGtao));
        assert_eq!(Antialiasing::default(), Antialiasing::Smaa);
        assert_eq!("off".parse(), Ok(Antialiasing::Off));
        assert_eq!("FxAa".parse(), Ok(Antialiasing::Fxaa));
        assert_eq!("SMAA".parse(), Ok(Antialiasing::Smaa));
        assert_eq!(Antialiasing::Smaa.label(), "SMAA");
        assert!("taa".parse::<Antialiasing>().is_err());
        assert!("filmic".parse::<ToneMapper>().is_err());
    }

    #[test]
    fn keeps_independent_display_defaults_for_each_pipeline_and_tone_mapper() {
        assert_eq!(
            DisplaySettings::for_mode(RendererMode::Classic),
            DisplaySettings {
                brightness: 0.5,
                contrast: 1.0,
            }
        );
        assert_eq!(
            DisplaySettings::for_mode(RendererMode::Classic),
            DisplaySettings::default()
        );
        assert_eq!(
            DisplaySettings::for_mode(RendererMode::Modern),
            DisplaySettings {
                brightness: 0.66,
                contrast: 1.05,
            }
        );
        assert_eq!(
            DisplaySettings::for_tone_mapper(ToneMapper::AgX),
            DisplaySettings {
                brightness: 0.6,
                contrast: 0.9,
            }
        );
        assert_eq!(
            DisplaySettings::for_tone_mapper(ToneMapper::Aces),
            DisplaySettings {
                brightness: 0.64,
                contrast: 0.75,
            }
        );
    }
}
