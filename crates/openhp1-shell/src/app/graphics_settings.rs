use std::io;

use openhp1_package::GameSettings;
use openhp1_render::{
    AmbientOcclusion, DisplaySettings, RendererMode, RendererSettings, ToneMapper,
};
use openhp1_runtime::ConsoleCommands;
use openhp1_scene::LoadedScene;

const WINDOWS_CLIENT_SECTION: &str = "WinDrv.WindowsClient";
const MAX_RENDER_PIXELS: u64 = 3840 * 2160;

/// INI and section names, which are prefixed with the game's product name, such
/// as `[OpenHP1.Renderer]` in `OpenHP1.ini`.
struct Names {
    config: &'static str,
    renderer: String,
    classic: String,
    modern: String,
    legacy: String,
}

impl Names {
    fn of(settings: &GameSettings) -> Self {
        let config = settings.config_name();
        Self {
            config,
            renderer: format!("{config}.Renderer"),
            classic: format!("{config}.Renderer.Classic"),
            modern: format!("{config}.Renderer.Modern"),
            legacy: format!("{config}.Graphics"),
        }
    }
}

pub const DEFAULT_RESOLUTION: [u32; 2] = [1024, 768];
pub const DEFAULT_WINDOW_SIZE: [u32; 2] = [1280, 800];

pub const RESOLUTION_PRESETS: [([u32; 2], &str); 12] = [
    ([512, 384], "512x384 (Classic)"),
    ([640, 480], "640x480 (Classic)"),
    ([800, 600], "800x600 (Classic)"),
    ([1024, 768], "1024x768 (Classic)"),
    ([1280, 960], "1280x960 (Enhanced 4:3)"),
    ([1600, 1200], "1600x1200 (Enhanced 4:3)"),
    ([1920, 1440], "1920x1440 (Enhanced 4:3)"),
    ([2560, 1920], "2560x1920 (Enhanced 4:3)"),
    ([1280, 720], "1280x720 (Widescreen)"),
    ([1920, 1080], "1920x1080 (Widescreen)"),
    ([2560, 1440], "2560x1440 (Widescreen)"),
    ([3840, 2160], "3840x2160 (Widescreen)"),
];

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ColorDepth {
    #[default]
    TrueColor,
    Rgb565,
}

impl ColorDepth {
    pub const fn label(self) -> &'static str {
        match self {
            Self::TrueColor => "32 Bit",
            Self::Rgb565 => "16 Bit (Emulated)",
        }
    }
}

/// How large the HUD that script draws on the viewport `Canvas` appears.
///
/// Retail HP2 draws parts of its HUD at native pixel size whatever the
/// resolution: the cutscene fast-forward hourglass (`CutSceneManager.DrawText`
/// draws `textureFFIcons` with `DrawIcon(..., 1.0)`) and all text, whose
/// bitmap fonts `HPConsole.SetupLanguage` picks by language alone. A scale
/// above one runs the Canvas pass at the render resolution divided by it and
/// enlarges what script drew, as if the game ran at that lower resolution.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum HudScale {
    /// Draw at this many render pixels per Canvas pixel, from 1 to 4.
    Factor(f32),
    /// Draw as at retail's default 640x480: the Canvas is 480 pixels tall.
    Auto,
}

impl HudScale {
    pub const RETAIL: Self = Self::Factor(1.0);
    const MAX: f32 = 4.0;
    /// Retail's default `FullscreenViewportY` and `WindowedViewportY`.
    const AUTO_HEIGHT: f32 = 480.0;

    /// The Canvas size for a `size` render target: the target divided by the
    /// scale, which never drops below one.
    pub fn canvas_size(self, size: [u32; 2]) -> [u32; 2] {
        let scale = match self {
            Self::Factor(factor) => factor,
            Self::Auto => size[1] as f32 / Self::AUTO_HEIGHT,
        }
        .clamp(1.0, Self::MAX);
        size.map(|value| ((value as f32 / scale).round() as u32).max(1))
    }

    fn parse(value: &str) -> Option<Self> {
        if value.eq_ignore_ascii_case("auto") {
            return Some(Self::Auto);
        }
        value
            .trim_end_matches(['x', 'X'])
            .parse::<f32>()
            .ok()
            .filter(|factor| factor.is_finite())
            .map(|factor| Self::Factor(factor.clamp(1.0, Self::MAX)))
    }

    pub fn label(self) -> String {
        match self {
            Self::Auto => "Auto".to_owned(),
            Self::RETAIL => "Retail".to_owned(),
            Self::Factor(factor) => format!("{factor}x"),
        }
    }

    fn config_value(self) -> String {
        match self {
            Self::Auto => "Auto".to_owned(),
            Self::Factor(factor) => factor.to_string(),
        }
    }
}

impl Default for HudScale {
    fn default() -> Self {
        Self::RETAIL
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GraphicsSettings {
    pub resolution: [u32; 2],
    pub hud_scale: HudScale,
    window_size: [u32; 2],
    pub renderer: RendererSettings,
    pub color_depth: ColorDepth,
    pub screen_flashes: bool,
    pub classic_display: DisplaySettings,
    modern_agx_display: DisplaySettings,
    modern_reinhard_display: DisplaySettings,
    modern_aces_display: DisplaySettings,
}

impl Default for GraphicsSettings {
    fn default() -> Self {
        Self {
            resolution: DEFAULT_RESOLUTION,
            hud_scale: HudScale::default(),
            window_size: DEFAULT_WINDOW_SIZE,
            renderer: RendererSettings::default(),
            color_depth: ColorDepth::default(),
            screen_flashes: true,
            classic_display: DisplaySettings::for_mode(RendererMode::Classic),
            modern_agx_display: DisplaySettings::for_tone_mapper(ToneMapper::AgX),
            modern_reinhard_display: DisplaySettings::for_tone_mapper(ToneMapper::Reinhard),
            modern_aces_display: DisplaySettings::for_tone_mapper(ToneMapper::Aces),
        }
    }
}

impl GraphicsSettings {
    pub fn load(console: &ConsoleCommands, renderer_override: Option<RendererSettings>) -> Self {
        let names = Names::of(&console.settings());
        let defaults = Self::default();
        let mut renderer = defaults.renderer;
        renderer.mode = config(console, &names.renderer, "Renderer", "Renderer")
            .and_then(|value| value.parse().ok())
            .unwrap_or(renderer.mode);
        renderer.detail_textures =
            config(console, &names.renderer, "DetailTextures", "DetailTextures")
                .and_then(|value| parse_bool(&value))
                .unwrap_or(renderer.detail_textures);
        renderer.crt_effect = config(console, &names.classic, "CRTEffect", "CRTEffect")
            .and_then(|value| parse_bool(&value))
            .unwrap_or(renderer.crt_effect);
        renderer.tone_mapper = config(console, &names.modern, "ToneMapper", "ToneMapper")
            .and_then(|value| value.parse().ok())
            .unwrap_or(renderer.tone_mapper);
        renderer.ambient_occlusion = config(
            console,
            &names.modern,
            "AmbientOcclusion",
            "AmbientOcclusion",
        )
        .and_then(|value| value.parse().ok())
        .unwrap_or(renderer.ambient_occlusion);
        renderer.antialiasing = config(console, &names.modern, "AntiAliasing", "AntiAliasing")
            .and_then(|value| value.parse().ok())
            .unwrap_or(renderer.antialiasing);
        renderer.volumetric_lighting = config(
            console,
            &names.modern,
            "VolumetricLighting",
            "VolumetricLighting",
        )
        .and_then(|value| parse_bool(&value))
        .unwrap_or(renderer.volumetric_lighting);
        renderer.actor_pixel_lighting = config(
            console,
            &names.modern,
            "ActorPixelLighting",
            "ActorPixelLighting",
        )
        .and_then(|value| parse_bool(&value))
        .unwrap_or(renderer.actor_pixel_lighting);
        renderer.actor_shadows = config(console, &names.modern, "ActorShadows", "ActorShadows")
            .and_then(|value| parse_bool(&value))
            .unwrap_or(renderer.actor_shadows);
        renderer.global_illumination = config(
            console,
            &names.modern,
            "GlobalIllumination",
            "GlobalIllumination",
        )
        .and_then(|value| parse_bool(&value))
        .unwrap_or(renderer.global_illumination);
        renderer.window_light = config(console, &names.modern, "WindowLight", "WindowLight")
            .and_then(|value| parse_bool(&value))
            .unwrap_or(renderer.window_light);
        renderer.godrays = config(console, &names.modern, "Godrays", "Godrays")
            .and_then(|value| parse_bool(&value))
            .unwrap_or(renderer.godrays);
        renderer.dust = config(console, &names.modern, "Dust", "Dust")
            .and_then(|value| parse_bool(&value))
            .unwrap_or(renderer.dust);
        renderer.lamp_glow = config(console, &names.modern, "LampGlow", "LampGlow")
            .and_then(|value| parse_bool(&value))
            .unwrap_or(renderer.lamp_glow);
        renderer.spell_light = config(console, &names.modern, "SpellLight", "SpellLight")
            .and_then(|value| parse_bool(&value))
            .unwrap_or(renderer.spell_light);
        if let Some(override_settings) = renderer_override {
            renderer = override_settings;
        }

        let width = config(console, &names.renderer, "ResolutionX", "ResolutionX")
            .and_then(|value| dimension(&value));
        let height = config(console, &names.renderer, "ResolutionY", "ResolutionY")
            .and_then(|value| dimension(&value));
        let window_width = config(console, &names.renderer, "WindowSizeX", "WindowSizeX")
            .and_then(|value| dimension(&value));
        let window_height = config(console, &names.renderer, "WindowSizeY", "WindowSizeY")
            .and_then(|value| dimension(&value));
        let classic = DisplaySettings::for_mode(RendererMode::Classic);
        Self {
            resolution: resolution(width, height).unwrap_or(defaults.resolution),
            hud_scale: console
                .config_value(names.config, &names.renderer, "HudScale")
                .as_deref()
                .and_then(HudScale::parse)
                .unwrap_or(defaults.hud_scale),
            window_size: resolution(window_width, window_height).unwrap_or(defaults.window_size),
            renderer,
            color_depth: config(console, &names.classic, "ColorMode", "ColorDepth")
                .as_deref()
                .and_then(color_depth)
                .unwrap_or(defaults.color_depth),
            screen_flashes: console
                .config_value(names.config, WINDOWS_CLIENT_SECTION, "ScreenFlashes")
                .and_then(|value| parse_bool(&value))
                .unwrap_or(defaults.screen_flashes),
            classic_display: DisplaySettings {
                brightness: setting(
                    console,
                    &names.classic,
                    "Brightness",
                    "ClassicBrightness",
                    classic.brightness,
                    0.2,
                    1.0,
                ),
                ..classic
            },
            modern_agx_display: modern_display(console, renderer.tone_mapper, ToneMapper::AgX),
            modern_reinhard_display: modern_display(
                console,
                renderer.tone_mapper,
                ToneMapper::Reinhard,
            ),
            modern_aces_display: modern_display(console, renderer.tone_mapper, ToneMapper::Aces),
        }
    }

    pub fn modern_display(&self) -> DisplaySettings {
        match self.renderer.tone_mapper {
            ToneMapper::AgX => self.modern_agx_display,
            ToneMapper::Reinhard => self.modern_reinhard_display,
            ToneMapper::Aces => self.modern_aces_display,
        }
    }

    pub fn modern_display_mut(&mut self) -> &mut DisplaySettings {
        match self.renderer.tone_mapper {
            ToneMapper::AgX => &mut self.modern_agx_display,
            ToneMapper::Reinhard => &mut self.modern_reinhard_display,
            ToneMapper::Aces => &mut self.modern_aces_display,
        }
    }

    pub fn display(self) -> DisplaySettings {
        match self.renderer.mode {
            RendererMode::Classic => self.classic_display,
            RendererMode::Modern => self.modern_display(),
        }
    }

    pub fn visible_flash(self, flash: [f32; 4]) -> [f32; 4] {
        if self.screen_flashes {
            flash
        } else {
            [0.0, 0.0, 0.0, 1.0]
        }
    }

    pub fn save(self, console: &ConsoleCommands) -> io::Result<()> {
        let names = Names::of(&console.settings());
        console.save_config_values(
            names.config,
            &names.renderer,
            &[
                ("ResolutionX", self.resolution[0].to_string()),
                ("ResolutionY", self.resolution[1].to_string()),
                ("WindowSizeX", self.window_size[0].to_string()),
                ("WindowSizeY", self.window_size[1].to_string()),
                ("Renderer", renderer_name(self.renderer.mode).to_owned()),
                ("DetailTextures", self.renderer.detail_textures.to_string()),
                ("HudScale", self.hud_scale.config_value()),
            ],
        )?;
        console.save_config_values(
            names.config,
            &names.classic,
            &[
                ("Brightness", self.classic_display.brightness.to_string()),
                ("ColorMode", color_depth_name(self.color_depth).to_owned()),
                ("CRTEffect", self.renderer.crt_effect.to_string()),
            ],
        )?;
        console.save_config_value(
            names.config,
            WINDOWS_CLIENT_SECTION,
            "ScreenFlashes",
            self.screen_flashes.to_string(),
        )?;
        console.save_config_values(
            names.config,
            &names.modern,
            &[
                (
                    "ToneMapper",
                    tone_mapper_name(self.renderer.tone_mapper).to_owned(),
                ),
                (
                    "ReinhardBrightness",
                    self.modern_reinhard_display.brightness.to_string(),
                ),
                (
                    "ReinhardContrast",
                    self.modern_reinhard_display.contrast.to_string(),
                ),
                (
                    "ACESBrightness",
                    self.modern_aces_display.brightness.to_string(),
                ),
                (
                    "ACESContrast",
                    self.modern_aces_display.contrast.to_string(),
                ),
                (
                    "AgXBrightness",
                    self.modern_agx_display.brightness.to_string(),
                ),
                ("AgXContrast", self.modern_agx_display.contrast.to_string()),
                (
                    "AmbientOcclusion",
                    ambient_occlusion_name(self.renderer.ambient_occlusion).to_owned(),
                ),
                (
                    "AntiAliasing",
                    self.renderer.antialiasing.label().to_owned(),
                ),
                (
                    "VolumetricLighting",
                    self.renderer.volumetric_lighting.to_string(),
                ),
                (
                    "ActorPixelLighting",
                    self.renderer.actor_pixel_lighting.to_string(),
                ),
                ("ActorShadows", self.renderer.actor_shadows.to_string()),
                (
                    "GlobalIllumination",
                    self.renderer.global_illumination.to_string(),
                ),
                ("WindowLight", self.renderer.window_light.to_string()),
                ("Godrays", self.renderer.godrays.to_string()),
                ("Dust", self.renderer.dust.to_string()),
                ("LampGlow", self.renderer.lamp_glow.to_string()),
                ("SpellLight", self.renderer.spell_light.to_string()),
            ],
        )?;
        console.remove_config_section(names.config, &names.legacy)
    }
}

pub fn window_size(scene: &LoadedScene) -> [u32; 2] {
    let names = Names::of(scene.settings());
    let width = scene
        .config_value_in(names.config, &names.renderer, "WindowSizeX")
        .and_then(|value| dimension(&value));
    let height = scene
        .config_value_in(names.config, &names.renderer, "WindowSizeY")
        .and_then(|value| dimension(&value));
    resolution(width, height).unwrap_or(DEFAULT_WINDOW_SIZE)
}

pub const fn renderer_name(mode: RendererMode) -> &'static str {
    match mode {
        RendererMode::Classic => "Classic",
        RendererMode::Modern => "Modern",
    }
}

pub const fn tone_mapper_name(tone_mapper: ToneMapper) -> &'static str {
    match tone_mapper {
        ToneMapper::AgX => "AgX",
        ToneMapper::Reinhard => "Reinhard",
        ToneMapper::Aces => "ACES",
    }
}

fn ambient_occlusion_name(ambient_occlusion: AmbientOcclusion) -> &'static str {
    match ambient_occlusion {
        AmbientOcclusion::Off => "Off",
        AmbientOcclusion::Ssao => "SSAO",
        AmbientOcclusion::XeGtao => "XeGTAO",
    }
}

fn color_depth_name(color_depth: ColorDepth) -> &'static str {
    match color_depth {
        ColorDepth::TrueColor => "32Bit",
        ColorDepth::Rgb565 => "RGB565",
    }
}

fn color_depth(value: &str) -> Option<ColorDepth> {
    if ["32", "32bit", "truecolor", "rgba8888"]
        .iter()
        .any(|candidate| value.eq_ignore_ascii_case(candidate))
    {
        Some(ColorDepth::TrueColor)
    } else if ["16", "16bit", "rgb565"]
        .iter()
        .any(|candidate| value.eq_ignore_ascii_case(candidate))
    {
        Some(ColorDepth::Rgb565)
    } else {
        None
    }
}

fn config(console: &ConsoleCommands, section: &str, key: &str, legacy_key: &str) -> Option<String> {
    let names = Names::of(&console.settings());
    console
        .config_value(names.config, section, key)
        .or_else(|| console.config_value(names.config, &names.legacy, legacy_key))
}

fn dimension(value: &str) -> Option<u32> {
    value
        .parse()
        .ok()
        .filter(|value| (320..=8192).contains(value))
}

fn resolution(width: Option<u32>, height: Option<u32>) -> Option<[u32; 2]> {
    width
        .zip(height)
        .filter(|(width, height)| u64::from(*width) * u64::from(*height) <= MAX_RENDER_PIXELS)
        .map(|(width, height)| [width, height])
}

fn setting(
    console: &ConsoleCommands,
    section: &str,
    key: &str,
    legacy_key: &str,
    default: f32,
    min: f32,
    max: f32,
) -> f32 {
    setting_value(config(console, section, key, legacy_key), default, min, max)
}

fn modern_display(
    console: &ConsoleCommands,
    selected: ToneMapper,
    tone_mapper: ToneMapper,
) -> DisplaySettings {
    let names = Names::of(&console.settings());
    let defaults = DisplaySettings::for_tone_mapper(tone_mapper);
    let value = |suffix, legacy_key| {
        console
            .config_value(
                names.config,
                &names.modern,
                &format!("{}{suffix}", tone_mapper_name(tone_mapper)),
            )
            .or_else(|| {
                (selected == tone_mapper)
                    .then(|| config(console, &names.modern, suffix, legacy_key))
                    .flatten()
            })
    };
    DisplaySettings {
        brightness: setting_value(
            value("Brightness", "ModernBrightness"),
            defaults.brightness,
            0.2,
            1.0,
        ),
        contrast: setting_value(
            value("Contrast", "ModernContrast"),
            defaults.contrast,
            0.5,
            2.0,
        ),
    }
}

fn setting_value(value: Option<String>, default: f32, min: f32, max: f32) -> f32 {
    value
        .and_then(|value| value.parse::<f32>().ok())
        .filter(|value| value.is_finite())
        .map_or(default, |value| value.clamp(min, max))
}

pub fn parse_bool(value: &str) -> Option<bool> {
    match value.to_ascii_lowercase().as_str() {
        "true" | "1" | "on" => Some(true),
        "false" | "0" | "off" => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use openhp1_render::Antialiasing;

    use super::*;

    #[test]
    fn section_names_follow_the_game_profile() {
        use openhp1_package::GameProfile;

        let hp1 = Names::of(&GameSettings::new(GameProfile::HP1, "/settings"));
        assert_eq!(hp1.config, "OpenHP1");
        assert_eq!(hp1.renderer, "OpenHP1.Renderer");
        assert_eq!(hp1.classic, "OpenHP1.Renderer.Classic");
        assert_eq!(hp1.modern, "OpenHP1.Renderer.Modern");
        assert_eq!(hp1.legacy, "OpenHP1.Graphics");

        let hp2 = Names::of(&GameSettings::new(GameProfile::HP2, "/settings"));
        assert_eq!(hp2.config, "OpenHP2");
        assert_eq!(hp2.renderer, "OpenHP2.Renderer");
    }

    #[test]
    fn defaults_match_the_classic_game_presentation() {
        assert_eq!(
            GraphicsSettings::default(),
            GraphicsSettings {
                resolution: [1024, 768],
                hud_scale: HudScale::Factor(1.0),
                window_size: [1280, 800],
                renderer: RendererSettings::default(),
                color_depth: ColorDepth::TrueColor,
                screen_flashes: true,
                classic_display: DisplaySettings {
                    brightness: 0.5,
                    contrast: 1.0,
                },
                modern_agx_display: DisplaySettings::for_tone_mapper(ToneMapper::AgX),
                modern_reinhard_display: DisplaySettings::for_tone_mapper(ToneMapper::Reinhard),
                modern_aces_display: DisplaySettings::for_tone_mapper(ToneMapper::Aces),
            }
        );
    }

    #[test]
    fn tone_mappers_keep_independent_display_values() {
        let mut settings = GraphicsSettings::default();
        settings.renderer.mode = RendererMode::Modern;
        settings.modern_display_mut().brightness = 0.42;

        settings.renderer.tone_mapper = ToneMapper::AgX;
        assert_eq!(
            settings.display(),
            DisplaySettings::for_tone_mapper(ToneMapper::AgX)
        );
        settings.renderer.tone_mapper = ToneMapper::Reinhard;
        assert_eq!(settings.display().brightness, 0.42);
    }

    #[test]
    fn color_modes_accept_readable_and_legacy_spellings() {
        assert_eq!(color_depth("32Bit"), Some(ColorDepth::TrueColor));
        assert_eq!(color_depth("TRUECOLOR"), Some(ColorDepth::TrueColor));
        assert_eq!(color_depth("rGb565"), Some(ColorDepth::Rgb565));
        assert_eq!(color_depth("unknown"), None);
    }

    #[test]
    fn disabled_screen_flashes_supply_draw_time_identity() {
        let runtime_state = [0.25, 0.5, 0.75, 0.125];
        let mut settings = GraphicsSettings::default();
        settings.screen_flashes = false;

        assert_eq!(settings.visible_flash(runtime_state), [0.0, 0.0, 0.0, 1.0]);
        assert_eq!(runtime_state, [0.25, 0.5, 0.75, 0.125]);
    }

    #[test]
    fn writes_canonical_modern_effect_names() {
        assert_eq!(ambient_occlusion_name(AmbientOcclusion::XeGtao), "XeGTAO");
        assert_eq!(Antialiasing::Smaa.label(), "SMAA");
    }

    #[test]
    fn dimensions_reject_invalid_or_unsafe_render_targets() {
        assert_eq!(dimension("1920"), Some(1920));
        assert_eq!(dimension("0"), None);
        assert_eq!(dimension("16384"), None);
        assert_eq!(dimension("wide"), None);
        assert_eq!(resolution(Some(3840), Some(2160)), Some([3840, 2160]));
        assert_eq!(resolution(Some(8192), Some(8192)), None);
    }

    #[test]
    fn hud_scale_divides_the_canvas_and_keeps_retail_by_default() {
        assert_eq!(HudScale::parse("AUTO"), Some(HudScale::Auto));
        assert_eq!(HudScale::parse("2"), Some(HudScale::Factor(2.0)));
        assert_eq!(HudScale::parse("1.5x"), Some(HudScale::Factor(1.5)));
        assert_eq!(HudScale::parse("0.5"), Some(HudScale::Factor(1.0)));
        assert_eq!(HudScale::parse("9"), Some(HudScale::Factor(4.0)));
        assert_eq!(HudScale::parse("big"), None);
        assert_eq!(HudScale::parse("NaN"), None);

        assert_eq!(HudScale::RETAIL.canvas_size([1920, 1080]), [1920, 1080]);
        assert_eq!(HudScale::Factor(2.0).canvas_size([1920, 1080]), [960, 540]);
        assert_eq!(HudScale::Auto.canvas_size([1920, 1080]), [853, 480]);
        assert_eq!(HudScale::Auto.canvas_size([640, 480]), [640, 480]);
        assert_eq!(HudScale::Auto.canvas_size([512, 384]), [512, 384]);
        assert_eq!(
            HudScale::parse(&HudScale::Auto.config_value()),
            Some(HudScale::Auto)
        );
        assert_eq!(
            HudScale::parse(&HudScale::Factor(2.5).config_value()),
            Some(HudScale::Factor(2.5))
        );
    }

    #[test]
    fn presets_are_unique_and_have_expected_aspects() {
        let mut sizes = RESOLUTION_PRESETS.map(|(size, _)| size);
        sizes.sort_unstable();
        assert!(sizes.windows(2).all(|pair| pair[0] != pair[1]));
        assert!(RESOLUTION_PRESETS.iter().all(|([width, height], label)| {
            (width * 3 == height * 4 || width * 9 == height * 16) && label.contains('x')
        }));
    }
}
