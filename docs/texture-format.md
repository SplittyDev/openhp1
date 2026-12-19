# HP1 palette, texture, and font exports

HP1's ordinary UE1 textures use 8-bit palette indices. A `Texture` export
refers to a separate `Palette` object and stores one byte per texel at each
mipmap level.

## Tagged properties

UObjects begin with a list of tagged properties terminated by the engine name
`None`. A tag contains:

1. a compact name-table index;
2. an info byte containing a property-type nibble, size code, and array flag;
3. an optional extended payload size;
4. a struct-name index for struct properties;
5. an optional compact array index;
6. the property payload.

Boolean properties are exceptional: their value occupies the tag's array bit
and they have no payload bytes.

Texture properties observed in HP1 include `Palette`, `USize`, `VSize`,
`UClamp`, `VClamp`, `UBits`, `VBits`, `MipZero`, `MaxColor`, and
`InternalTime`. The decoder reads the references and dimensions it needs and
skips the remaining tagged values by their declared sizes.

## Palette

After its tagged properties, a `Palette` export stores:

1. a compact color count, normally 256;
2. that many four-byte colors in red, green, blue, alpha byte order.

The stored alpha byte is normally not the surface transparency. Masked UE1
surfaces conventionally make palette index zero transparent; ordinary surfaces
render every palette entry as opaque.

## Texture mipmaps

After its tagged properties, a `Texture` stores an 8-bit mip count followed by
each mip:

| Field | Encoding |
| --- | --- |
| Lazy data end | absolute `u32` package offset |
| Palette-index count | compact index |
| Palette indices | one byte per texel |
| Width | `u32` |
| Height | `u32` |
| Width bits | `u8` |
| Height bits | `u8` |

The lazy-array end equals the absolute stream position immediately after the
palette indices. OpenHP1 validates this instead of treating it as padding.
For the uncompressed P8 textures decoded so far, the index count equals
`width * height`.

## Optional DDS replacements

OpenHP1 recognizes the replacement layout used by the ESRGAN Upscale Pack and
the UE1 DirectX 11 renderer: `Textures/<package>/<group>/<object>.dds` beneath
the configured original game root. Lookup is case-insensitive. A valid DXT1 or
DXT5 replacement takes precedence for world, actor, attachment, and UI
textures; otherwise OpenHP1 uses the texture stored in the Unreal package.

Replacement mip levels are decompressed to the renderer's backend-neutral RGBA
images, including DXT1 one-bit transparency. Missing, unsupported, truncated,
or malformed files only produce a warning and do not prevent the packaged
texture from loading. A generic animated texture uses replacements only when
every frame has a replacement of the same dimensions. Runtime-generated Wet,
Fire, and Ice textures continue to use their original simulation output. UI
replacements retain the packaged texture's logical dimensions for layout while
uploading and sampling the full DDS resolution. World UV normalization, sprite
sizing, and texture attachments likewise retain the packaged logical dimensions,
so replacement resolution does not change the authored scale or repetition.

## WetTexture source scaling

`WetTexture` renders its water refraction over the paletted image named by
`SourceTexture`. The shipped `Fire.dll` creates a target-sized
`LocalSourceBitmap` when the wet texture is at least as large as its source in
both dimensions. Each source texel is expanded by the power-of-two size ratio;
for example, `HP_Water.Water.water2` expands its 128x128 `TBwater1` source to
256x256. If either source dimension is larger than the wet texture, the engine
discards the source instead. An accepted source also supplies the wet texture's
palette.

OpenHP1 performs the same nearest-neighbor expansion on palette indices before
starting the water simulation. Resizing RGBA output instead would bypass the
palette-index refraction performed by the original engine.

## WaveTexture and the shared water core

`UWaveTexture` is not a renamed `WetTexture`. Both inherit the native
`UWaterTexture` simulation: two half-resolution byte fields, a 1,536-byte
water table, parity-switched kernels, eight-byte drop records, and Fire's
process-global RNG. Wave maps the resulting gradients through its own exact
1,024-byte lighting table into base-mip palette indices; Wet applies a distinct
source-refraction output.

OpenHP1's Wet textures still use a full-resolution float water model and a
fixed 30 Hz accumulator, which are approximations; exact Wet output is tracked
as `BASE-009C`. Wave uses the native byte simulation (`openhp1-texture`'s
`wave` module). The optimized retail kernels at
[`Ghidra_Fire.c:12658`](../res/Ghidra_Fire.c#L12658) have corrupted decompiler
aliases, so their equations come from the shipped x86 code instead.

The native core, from HP2 `Fire.dll`, works like this:

- **Field.** `UWaterTexture::PostLoad` (`0x10508af0`) allocates
  `USize * VSize / 2` bytes filled with `0x80`. Each of its `VSize / 2` rows
  holds two `USize / 2`-cell fields side by side, A then B.
- **Water table.** The constructor (`0x105088a0`) fills the 1,536-byte table at
  `+0xcf0` with `clamp(i / 2 - 256 + (i < 768), 0, 255)`.
- **Kernel calls.** `CalculateWater` (`0x105059f0`) increments the byte at
  `+0x12f0` and calls `0x1050ee60` with mip 0's data, the field, the tables at
  `+0x8ec` and `+0xcf0`, and the size. That function runs the kernel at
  `0x10516dd0` for an odd counter and `0x10516560` for an even one.
- **Kernel code.** Both kernels are hand-written code in `.data`. Their
  operands are zero placeholders that setup routines (`0x10516a78`,
  `0x10516200`) patch with the buffer addresses on the first call, so a plain
  disassembly does not show them.
- **Field update.** The odd kernel rewrites each B cell `(r, c)` from the A
  cells `(r, c)`, `(r, c+1)`, `(r+1, c)` and `(r+1, c+1)`. The even kernel
  rewrites each A cell from the B cells at `c-1` and `r-1`. Both wrap at the
  edges. The new value is `table[0x200 + sum of the four - 2 * old]`.
- **Output.** Every texel of mip 0 is written in 2x2 blocks from the field the
  step reads. With `G(r, c)` the horizontal difference `S(r, c+1) - S(r, c-1)`
  and `V(r, c) = (G(r, c) + G(r+1, c)) >> 1`, the four texels of a block take
  the `+0x8ec` table at `0x200 + 2G`, `G + G` of the neighbouring cell,
  `2V` and `V + V`. Odd steps shift the block half a cell, as B sits between
  the A cells.

These rules were checked by running the shipped kernel bytes, with the patched
operands, in a small x86 interpreter on synthetic fields. The field and every
texel matched over four steps at several sizes. The Wave unit tests keep hashes
from those runs. The interpreter and its generator scripts are not part of the
repository.

- **Wave tick.** `UWaveTexture::ConstantTimeTick` (`0x10509470`) runs
  `WaterRedrawDrops` and then `CalculateWater` when both sizes exceed 7.
  `UTexture::Tick` (HP2 `Engine.dll` `0x10430120`) calls it with the same
  `MinFrameRate`/`MaxFrameRate` cadence as Fire.
- **Lighting table.** `UWaveTexture::PostLoad` builds the 1,024-entry table
  at `+0x8ec` with `SetWaveLight` (`0x10509510`). It is `BumpMapLight`
  (`+0x12f8`), `BumpMapAngle` (`+0x12f9`), `PhongRange` (`+0x12fa`) and
  `PhongSize` (`+0x12fb`) applied to the `WaveAmp` (`+0xd9`) slope. This
  formula comes from reading the x87 code, not from running it. The native
  code keeps x87 extended precision and OpenHP1 uses `f64`. `WaterDE2`'s
  table is the same in single precision.
- **Defaults.** `Fire.u` serializes no class defaults for `FractalTexture`,
  `WaterTexture` or `WaveTexture`, so an absent Wave property is zero.
- **Priming.** Every procedural `ConstantTimeTick` (Fire, Wet, Wave, Ice)
  steps only while `UClient::NoFractalAnim` (`Client+0x54`) is false.
  While it is true, `UFractalTexture::Prime` (`0x105077d0`, the same in HP1)
  runs at least 48 `ConstantTimeTick` calls with the flag cleared, then sets
  the flag to 1. Otherwise it defers to `UTexture::Prime` (HP2 `Engine.dll` `0x10430370`),
  which runs one `ConstantTimeTick` per remaining `PrimeCount` with no
  minimum. Neither game's shipped INI sets `NoFractalAnim`, so Fire and Wave
  prime exactly their authored `PrimeCount`. Wave does so before its first
  cadence step.
- **Random movers.** `DROP_RandomMover` (4, `0x1050658a`) writes `0xb9` into
  field A and `0x47` into field B at its cell. It then moves X and Y by
  `(second & 3) - (first & 3)` of two random draws each, masked by
  `UMask >> 1` and `VMask >> 1`. A unit test keeps the result of running the
  shipped routine.

The only shipped Wave export is `Detail.WaterDE2`: 256x256, 18 random-mover
drops, `WaveAmp` 35, `BumpMapLight` 46, `BumpMapAngle` 13, `PhongRange` 158
and `PhongSize` 2. The Wave port handles only random-mover drops and refuses
others. `WaterDE2` is the `DetailTexture` of twelve `Liquids` textures. No HP1
map or class imports them, but `Adv7SlythComRoom`'s fountain stream in HP2 is
`Liquids.liquid6`.

Drops are drawn by `UWaterTexture::WaterRedrawDrops` (HP2 `Fire.dll`
`0x10506440`), which picks each drop's case through the byte table at
`0x10506ec4` and the jump table at `0x10506e68`. Fire and water textures share
the process-wide random table at `0x10518460` (index at `0x10518660`), which
`FireRng` models. `DROP_FixedRandomSpot` (5, `0x1050669d`) draws twice from it
and writes the low bytes into the drop's cell in the native current and
previous fields. The one-field model sets the cell's pressure from the first
byte, as it does for `DROP_FixedDepth`'s depth byte, and the second draw only
advances the table. HP2's `SlytherinCR.Floors.Fountain_SL` uses it. A wet
texture with a drop type that is not modeled fails to load and draws the
renderer's magenta placeholder.

## ScriptedTexture

HP2's house-points plaques in `Entryhall_hub` are `ScriptedTexture` exports
from `HP_Scripted.Ceremony` (`Grifpnt`, `SlythPnt`, `HuffPnt`, `RavePnt`). An
export stores only tagged properties (`SourceTexture`, `Palette`, `USize`,
`VSize`, ...) and no mips; `UTexture::Init` allocates the declared size.

`UScriptedTexture::PostLoad` (HP2 `Engine.dll` `0x10426570`) builds a
`USize` x `VSize` image from `SourceTexture`'s first mip: destination texel
`(x, y)` reads source texel `(x >> dU, y >> dV)`, where `dU` and `dV` are the
destination's `UBits`/`VBits` minus the source's, and it replaces the
texture's own `Palette` with the source's. `UScriptedTexture::Tick`
(`0x10426780`) copies that image over the texture and then calls
`NotifyActor.RenderTexture(self)`, so script draws on a fresh copy every tick.
`UTexture::Update` (`0x1042f9d0`) ticks a texture only when it is locked for
drawing at a new time.

The script natives draw in palette indices. `DrawColoredText` (native 474,
`0x10427a90`) resolves `FontColor` once with `UPalette::BestMatch`
(`0x10432730`: the nearest index by `4*dR^2 + 8*dG^2 + dB^2`, skipping a
candidate whose `dG^2` reaches an eighth of the best distance so far) and
draws each glyph through `DrawTile` (`0x10426950`) with `bMasked` and
`bUseColor`: every non-zero font texel writes that index. `DrawTile` steps
source texels in 2^19 fixed point, wraps them by the source's power-of-two
size, and clamps the destination span to `[0, size - 1)`, so the last row and
column are never written. `TextSize` (native 476, `0x10427fb0`) sums glyph
widths and takes the tallest glyph height.

OpenHP1 decodes `ScriptedTexture`, builds the `PostLoad` image with the
source palette, and ports `BestMatch` and the masked-colour `DrawTile` branch;
[`runtime.md`](runtime.md#scripted-textures) describes the event and the text
natives. The other `DrawTile` branches, `DrawText` (native 472), the script
`DrawTile` (473), and `ReplaceTexture` (475) are not ported. Both text natives
first look a character up in the font's remap map when it has entries (font
`+0x4c`); OpenHP1 does not decode that map, and every HP2 bitmap font ends in
zero bytes after `CharactersPerPage`.

## Macro and detail attachments

Regular texture exports may carry independent `MacroTexture` and
`DetailTexture` object references. OpenHP1 preserves both through the shared
BSP material path. Attachment palettes are expanded without the base
surface's masked-index-zero rule because the shipped D3D attachment calls pass
zero poly flags to `SetTexture`; this also means the auxiliary draws do not
alpha-test against the base image. Their normalized coordinates remove the BSP
pan already present in the mesh coordinates, then apply the attachment's own
dimensions and `DrawScale`, matching `FTextureInfo`. Macro and detail always
sample smoothly even when the base texture authors `bNoSmooth`. Macro adds the
native half-texel center offset; detail does not. The base texture's current
generic-animation frame owns the two attachment references, while only the
non-null raw root `FBspSurf.Texture`'s authored `bPortal` contributes to stable
portal classification and detail suppression; a raw-null surface does not
inherit portal state from `LevelInfo.DefaultTexture`. When `AnimCurrent` changes, OpenHP1
switches the material attachment identities and UV normalization for the newly
bound dimensions without changing portal state. The selected attachment object
is locked directly, so its own `AnimNext` chain is not followed.

The shipped corpus has no reachable owner of either attachment: the 24
non-null detail properties are confined to otherwise-unused texture exports,
and no non-null macro property exists. Synthetic checks therefore protect the
decode, UV, pass-order, saturation, and detail-band equations.

## Fonts

`Font` exports (package versions 64 and later; older versions stored a font as
a texture and are rejected) serialize tagged properties, then
`TArray<FFontPage> Pages` and `INT CharactersPerPage`. Each page is a texture
object reference followed by a compact-counted `TArray<FFontCharacter>`, four
little-endian `INT`s each: `StartU`, `StartV`, `USize`, `VSize` in texels of
the page texture. Character code `c` uses page `c / CharactersPerPage` and
glyph `c % CharactersPerPage`.

Every font in both installs decodes with `pages × CharactersPerPage` equal to
its glyph count: 256-glyph fonts use one page of 256, two of 128, or eight of
32, and HP1's Polish `HPFonts.utx` fonts sixteen pages of 32.

Bytes after `CharactersPerPage` are kept undecoded in `Font::unparsed_tail`:

- HP1's fonts end there, except the five `HPFonts.utx` fonts, which carry
  1094 more bytes.
- HP2's version-79 bitmap fonts end with five zero bytes.
- HP2's zero-page localized fonts (`AsianFont*`, `JapFont*`, `ThaiFont*`,
  `SystemFont*`) end with four zero bytes, a Windows font name string
  (`Gulim`, `PMingLiU`, `Tahoma`, `system`), and what looks like a point size
  `INT` (14, 18, 20). These name a TrueType font rather than glyph pages.

`cargo run -p openhp1-texture --example font_scan -- <packages>` decodes every
font in the given packages and reports its shape and tail length.
