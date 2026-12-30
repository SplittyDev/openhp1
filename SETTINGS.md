# OpenHP1 settings

OpenHP1 stores its user-editable settings in `OpenHP1.ini`. The file is created
automatically the first time you launch the game, so you do not need to create
it yourself.

## File location

| Operating system | Default location |
| --- | --- |
| Windows | `%APPDATA%\OpenHP1\OpenHP1.ini` |
| macOS | `~/Library/Application Support/OpenHP1/OpenHP1.ini` |
| Linux and other Unix systems | `$XDG_CONFIG_HOME/openhp1/OpenHP1.ini`, or `~/.config/openhp1/OpenHP1.ini` when `XDG_CONFIG_HOME` is not set |

If `OPENHP1_SETTINGS_DIR` is set, OpenHP1 uses that directory instead. This is
mainly useful for portable installations and troubleshooting.

The experimental OpenHP2 executables keep their settings separately, in
`OpenHP2.ini` inside an `OpenHP2` folder (`openhp2` on Linux) at the same
locations, overridden by `OPENHP2_SETTINGS_DIR`. Its sections use the
`OpenHP2.` prefix instead of `OpenHP1.`, with the same keys. Choose the
installed game or the game disc under **Options** in `openhp2-launcher`; on
Windows, an installed game is also looked up automatically. That page also edits the `[OpenHP2.Renderer]`,
`[OpenHP2.Renderer.Classic]`, `[OpenHP2.Renderer.Modern]`, and
`[WinDrv.WindowsClient]` values described below, and writes them when you
select **OK**.

Close OpenHP1 before editing the file. Your changes are read the next time the
game starts. Section names, key names, and named values are not case-sensitive,
so `XeGTAO`, `xegtao`, and `XeGtAo` all mean the same thing.

## Default file

A newly generated file looks like this:

```ini
[OpenHP1.GameData]
Root=/path/to/Harry Potter TM
Language=eng

[OpenHP1.Gameplay]
SkipIntro=false
JumpSkipsCutscenes=false
AutoLearnSpells=false
InstantPickupWizardCards=false

[OpenHP1.Renderer]
ResolutionX=1024
ResolutionY=768
WindowSizeX=1280
WindowSizeY=800
Renderer=Classic
DetailTextures=false
HudScale=1

[WinDrv.WindowsClient]
ScreenFlashes=true

[OpenHP1.Renderer.Classic]
Brightness=0.5
ColorMode=32Bit
CRTEffect=false

[OpenHP1.Renderer.Modern]
ToneMapper=Reinhard
ReinhardBrightness=0.66
ReinhardContrast=1.05
ACESBrightness=0.64
ACESContrast=0.75
AgXBrightness=0.6
AgXContrast=0.9
AmbientOcclusion=XeGTAO
AntiAliasing=SMAA
VolumetricLighting=true
ActorPixelLighting=true
ActorShadows=true
GlobalIllumination=true
WindowLight=true
Godrays=true
Dust=true
LampGlow=true
SpellLight=true
```

## `[OpenHP1.GameData]`

| Key | Default | Accepted values | What it does |
| --- | --- | --- | --- |
| `Root` | Automatically detected when possible | An absolute directory path | Selects the original game folder containing `Maps` and `System`. |
| `Language` | The first language shipped with the selected game files | A language code offered by the launcher, such as `eng`, `fre`, or `ger` | Selects the original game's localized text, speech, and textures. |

The launcher discovers languages from the selected game files and validates both
values before writing them. When `Root` is absent, OpenHP1 checks for a local
`res` directory and the standard Windows installation directory. If the saved
root is no longer valid, OpenHP1 tries those locations again and remembers the
first valid replacement. It reports the saved-root error only when auto-detection
also fails.

OpenHP2 has no local directory. On Windows it looks up the folder that the
original installer recorded in the registry. When `openhp2-launcher` imports the
game from its disc, it unpacks the game into a `Game` folder next to
`OpenHP2.ini` and sets `Root` to it. This takes about 700 MB; importing again
replaces that folder, but never one that an import did not create.

## `[OpenHP1.Gameplay]`

These optional tweaks are disabled by default, preserving the authored game
flow.

| Key | Default | Accepted values | What it does |
| --- | --- | --- | --- |
| `SkipIntro` | `false` | `true`, `false` | Starts a new game directly in `Lev_Tut1` instead of playing the opening storybook sequence. |
| `JumpSkipsCutscenes` | `false` | `true`, `false` | Makes any jump input fast-forward the active cutscene through its shipped `CutSkip` path until the cutscene and final camera transition finish. |
| `AutoLearnSpells` | `false` | `true`, `false` | Completes triggered spell-learning sequences immediately, learns the spell, and awards the sum of all four authored round scores. |
| `InstantPickupWizardCards` | `false` | `true`, `false` | Collects wizard cards immediately on touch without playing Harry's card-pickup animation or the card's rising effect. |

These settings also accept `1`, `on`, `0`, and `off`.

## `[OpenHP1.Renderer]`

These settings choose the game resolution, initial window size, and render
pipeline.

| Key | Default | Accepted values | What it does |
| --- | --- | --- | --- |
| `ResolutionX` | `1024` | `320` to `8192` | Sets the width of the internally rendered game image. |
| `ResolutionY` | `768` | `320` to `8192` | Sets the height of the internally rendered game image. |
| `WindowSizeX` | `1280` | `320` to `8192` | Sets the width of the window when OpenHP1 starts. The window remains resizable. |
| `WindowSizeY` | `800` | `320` to `8192` | Sets the height of the window when OpenHP1 starts. The window remains resizable. |
| `Renderer` | `Classic` | `Classic`, `Modern` | Chooses the original-style or enhanced render pipeline. |
| `DetailTextures` | `false` | `true`, `false` | Enables the original three-band close-range detail-texture overlay in both renderers. Macro textures remain enabled independently. |
| `HudScale` | `1` | `Auto`, or a number from `1` to `4` (a trailing `x` is allowed) | Enlarges an in-game HUD that game script draws, which OpenHP2 uses. The original draws subtitles and the cutscene hourglass at a fixed pixel size, so they shrink as the resolution grows. A scale draws the HUD as if the game ran at `ResolutionX` and `ResolutionY` divided by it; `Auto` draws it as at the original's default 640x480. Numbers outside the range are moved to the nearest limit. OpenHP1 draws its own HUD and ignores this key. |

Both values in a width and height pair must be valid. OpenHP1 limits each pair
to no more total pixels than 3840x2160. If a pair is incomplete, invalid, or too
large, OpenHP1 uses its default instead.

`ResolutionX` and `ResolutionY` control the game image, not the physical window.
This lets you keep the original 1024x768 presentation inside a larger window.

## `[WinDrv.WindowsClient]`

| Key | Default | Accepted values | What it does |
| --- | --- | --- | --- |
| `ScreenFlashes` | `true` | `true`, `false` | Shows authored viewport flashes and fades. When false, their runtime timing continues but the rendered image is unchanged. |

`ScreenFlashes` also accepts `1`, `on`, `0`, and `off`.

## `[OpenHP1.Renderer.Classic]`

These settings apply when `Renderer=Classic`.

| Key | Default | Accepted values | What it does |
| --- | --- | --- | --- |
| `Brightness` | `0.5` | `0.2` to `1.0` | Adjusts the image from darker to brighter. Values outside this range are moved to the nearest limit. |
| `ColorMode` | `32Bit` | `32Bit`, `RGB565` | Uses full colour or emulates the original 16-bit RGB565 output. |
| `CRTEffect` | `false` | `true`, `false` | Enables a sharp late-1990s/early-2000s PC CRT presentation with fine scanlines, a subtle aperture grille, mild curvature and vignette, and highlight halation. |

For compatibility, `ColorMode` also accepts `32`, `TrueColor`, and `RGBA8888`
as names for `32Bit`, and `16` or `16Bit` as names for `RGB565`. OpenHP1 writes
the preferred `32Bit` or `RGB565` spelling back to the file.

`CRTEffect` also accepts `1`, `on`, `0`, and `off`. It is disabled by default
and has no effect when the Modern renderer is selected.

## `[OpenHP1.Renderer.Modern]`

These settings apply when `Renderer=Modern`.

| Key | Default | Accepted values | What it does |
| --- | --- | --- | --- |
| `ToneMapper` | `Reinhard` | `AgX`, `Reinhard`, `ACES` | Chooses how the Modern renderer turns its brighter image into colours your display can show. |
| `ReinhardBrightness` | `0.66` | `0.2` to `1.0` | Sets brightness when using Reinhard. Values outside this range are moved to the nearest limit. |
| `ReinhardContrast` | `1.05` | `0.5` to `2.0` | Sets contrast when using Reinhard. Values outside this range are moved to the nearest limit. |
| `ACESBrightness` | `0.64` | `0.2` to `1.0` | Sets brightness when using ACES. Values outside this range are moved to the nearest limit. |
| `ACESContrast` | `0.75` | `0.5` to `2.0` | Sets contrast when using ACES. Values outside this range are moved to the nearest limit. |
| `AgXBrightness` | `0.6` | `0.2` to `1.0` | Sets brightness when using AgX. Values outside this range are moved to the nearest limit. |
| `AgXContrast` | `0.9` | `0.5` to `2.0` | Sets contrast when using AgX. Values outside this range are moved to the nearest limit. |
| `AmbientOcclusion` | `XeGTAO` | `Off`, `SSAO`, `XeGTAO` | Chooses the Modern renderer's screen-space contact-shadow method, or disables it. |
| `AntiAliasing` | `SMAA` | `Off`, `FXAA`, `SMAA` | Chooses the Modern renderer's edge-smoothing method, or disables it. |
| `VolumetricLighting` | `true` | `true`, `false` | Shows the fog that a few levels place around their lights. For light in the air around windows and lamps, see `Godrays`, `Dust` and `LampGlow`. |
| `ActorPixelLighting` | `true` | `true`, `false` | Lights characters and objects smoothly at every pixel. When false, light is calculated only at the corners of their polygons, as in the original. |
| `ActorShadows` | `true` | `true`, `false` | Lets characters and objects cast soft shadows from the lights around them onto the world. With `WindowLight` on, they also block the light of windows, which breaks up the beams of `Godrays`. |
| `GlobalIllumination` | `true` | `true`, `false` | Adds the light that walls, floors and ceilings reflect, so shaded corners pick up the colour of lit surfaces nearby. Loading a level takes a little longer, by well under a second on a recent computer. |
| `WindowLight` | `true` | `true`, `false` | Makes windows glow and cast their coloured light onto walls, floors and characters. With `GlobalIllumination` on, that light also bounces around the room. Windows seen from outside and the glass of greenhouses stay as they are. |
| `Godrays` | `true` | `true`, `false` | Shows soft beams of light in the air in front of windows. In HP2 they replace the game's own light rays at those windows. Needs `WindowLight`. |
| `Dust` | `true` | `true`, `false` | Lets fine dust drift through rooms with windows and catch the light of windows and lamps. Needs `WindowLight`, but not `Godrays`. |
| `LampGlow` | `true` | `true`, `false` | Shows a soft halo in the air around candles, torches and lamps, in the colour of each. Has almost no effect in HP2, whose levels mark very few lights as visible. |
| `SpellLight` | `true` | `true`, `false` | Lets the sparkles of spells light walls, floors and characters in their own colour, with a short flash where a spell ends. When false, nearly every spell gives the same blue light, as in the original. |

`VolumetricLighting`, `ActorPixelLighting`, `ActorShadows`,
`GlobalIllumination`, `WindowLight`, `Godrays`, `Dust`, `LampGlow` and
`SpellLight` also accept `1`, `on`, `0`, and `off`.
`ToneMapper=Classic` is accepted as an older name for `Reinhard`, and
`AmbientOcclusion=GTAO` is accepted as a shorter name for `XeGTAO`. Older shared
`Brightness` and `Contrast` values are used for the selected tone mapper when
its named values are not present.

## Recovering from a bad setting

If OpenHP1 cannot understand a setting, it uses the default for that setting.
To restore every default, close the game and rename or delete `OpenHP1.ini`.
OpenHP1 will generate a fresh copy the next time it starts.
