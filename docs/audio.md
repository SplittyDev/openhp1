# Audio

`openhp1-audio` owns typed decoding and playback of package-backed `Sound` and
`Music` exports. The package crate remains responsible only for the shared
container and bounds-checked object reader; runtime actions carry decoded audio
without exposing package offsets to the game loop.

Kira owns device output, decoding, mixing, playback-rate changes, and the
spatial audio backend. Game and runtime code retain the original game's audio
policy rather than duplicating it in the renderer.

Both export classes serialize tagged properties followed by a format name, a
lazy-array offset in newer packages, a compact data size, and the embedded
audio bytes. HP1 `Sound` exports contain WAV or MPEG data tagged `mp2`; all 91
locally scanned `Music` packages contain MPEG Layer II data. The English
`AllDialog` package uses Layer II, while the Dutch retail `AllDialog.dut_uax`
mixes Layer II clips with MPEG-1 Layer I clips (header `0xFFFF20C0`: 64 kbps,
44.1 kHz, mono) under the same `mp2` format name, so playback enables both
Kira's `mp1` and `mp2` decoders. The retail disc stores each language's
`Default.ini`, localization files, `AllDialog.*_uax`, and `MenuArt.*_utx` in
numbered `0`/`1`/`2` folders (English, French, Dutch) that the installer copies
into the installed `System`, `Sounds`, and `Textures` directories.
Version 70 and newer `Sound` exports append the native looping flag. Looping
samples repeat their full embedded stream and remain live until `StopSound`.

### HP2 `Sound` exports

HP2's `USound::Serialize` (in its `Engine.dll`) reads, after the tagged
properties and format name: a `u32` flags word and an `f32` duration in
seconds; the sample count when the archive version is above 76; the bit depth
and channel count above 77; the sample rate above 78; then the lazy sample
data. When flags bit 0x80 is set, a second lazy byte array follows. It does not
read HP1's looping word, so `openhp1-audio` reads that word only for versions
70 through 76 and the new header from version 77 on. The second array is kept
uninterpreted (`AudioClip::secondary_data`). Its length is about 50 bytes per
second of audio, which suggests a lip-sync envelope, but that has not been
traced.

All 8,258 `Sound` exports in HP2's 128 packages decode to their exact
serialized size. 663 are RIFF WAV (`wav`, header sample fields zero) and 7,595
are `XA`: mono, 16-bit, 22,050 Hz (9 clips at 44,100 Hz).

`XA` is an ADPCM codec decoded by HP2's `Core.dll`. Each 15-byte frame holds 28
samples. The first byte's high nibble selects a predictor pair from
`(0, 0)`, `(240, 0)`, `(460, -208)`, `(392, -220)`, and its low nibble plus 8
is the shift. Each following byte gives two samples, high nibble first:

```text
sample = clamp16((((nibble << 28) as i32 >> shift) + c1 * latest + c2 * previous) >> 8)
```

History starts at zero for each sound and carries across frames, and output
is cut to the header's sample count. Every shipped XA clip's data length is
exactly `ceil(samples / 28) * 15`, and every clip decodes to its full sample
count. Playback builds Kira frames from `openhp1_audio::decode_xa` at the
header's rate.

Original game packages remain read-only and are never copied into public tests.

The game audio adapter consumes `PlaySound` runtime actions. Sound volume,
pitch, radius, actor attachment, spatialization, and actor/slot replacement
follow the values supplied by the original runtime.

HP2's `Actor.PlaySound` adds `optional bool Disable3D, optional bool Loop`
after HP1's five optional parameters. `AActor::execPlaySound` (HP2
`Engine.dll` `0x104192b0`) forwards both through `CheckHearSound` to
`APawn::ClientHearSound` (`0x104156a0`), which turns them into audio flags:
`Loop` sets `0x2` and `Disable3D` sets `0x10`. `UALAudioSubsystem::PlaySound`
sets `AL_LOOPING` from `0x2` unless the sound streams, and for `0x10` places
the source at the origin with `AL_SOURCE_RELATIVE`, so the sound plays at its
volume without distance attenuation or panning. The shell follows both.
`ClientHearSound` also sets `0x10` for actors owned by the view target; the
shell does not yet model that.

## Audio subsystems

`[Engine.Engine] AudioDevice` in the original `Default.ini` names the audio
subsystem, and the shell follows that subsystem's behavior. When the key is
missing it falls back to `Galaxy.GalaxyAudioSubsystem`.

| | Galaxy (HP1) | ALAudio (HP2) |
| --- | --- | --- |
| `MusicVolume`, `SoundVolume` | bytes, divided by 255; fallbacks 160 and 200 | floats clamped to 0..1 |
| Output latency | `Latency` milliseconds, fallback 40 | none |
| Background music | follows `PlayerPawn.Song` | `PlayMusic` natives only |

Under Galaxy, background music follows the original `PlayerPawn.Song`,
`SongSection`, and `Transition` properties; the host only turns those authored
state changes into playback. Transition fading is not implemented yet.

HP2's `ALAudio.dll` registers `MusicVolume` and `SoundVolume` as
`UFloatProperty` config properties and clamps both to 0..1 in
`PostEditChange`. Its `Update` never reads the view actor's `Song` or
`Transition`; music starts only through the `PlayMusic` natives. Under
ALAudio the shell therefore never polls `PlayerPawn.Song`, which HP2 declares
as a string.

## HP2 music

HP2 ships its music as loose Ogg Vorbis files in `Music/` and plays them only
through three `final` natives on `Actor`. `Engine.dll` forwards each to the
audio subsystem, and returns 0 from `PlayMusic` when there is no audio device.
HP2's `ALAudio.dll` implements them as follows:

- `PlayMusic(Song, FadeInTime)` returns 0 when `Song` is empty or `none`.
  Otherwise it opens `..\music\<Song>` relative to `System/`, appending `.ogg`
  unless the name already ends in it, as a transient `Sound` with format
  `ogg` and flags `0xc`. It plays that sound with no actor, volume
  `MusicVolume`, radius 1000, pitch 1, and flags `0x1c`, then returns the
  index of the source holding it plus one. When the file cannot be opened,
  `RegisterSound` fails, no source takes the sound, and the result is 0.
- `StopMusic(SongHandle, FadeOutTime)` ignores an out-of-range handle. With a
  positive fade time it starts a fade-out; otherwise it stops the source.
- `StopAllMusic(FadeOutTime)` calls `StopMusic` for every source carrying the
  music flag `0x8`.

Music sources loop: `RegisterSound` creates the stream with `FFileStream` type
2 when the sound's flag `0x8` is set, and `Core.dll`'s Ogg reader seeks back
to the start at end of file for type 2. A music source's gain is
`MusicVolume` times its fade factor. `Update` measures the wall-clock time
since its previous call, clamped to 0.0001..1 seconds. A fade advances only
while that delta is below one second. Fading in starts silent, scales the gain
by `elapsed / FadeInTime`, and ends at full gain; it happens only when
`FadeInTime` is positive. Fading out scales it by
`1 - elapsed / FadeOutTime` and stops the source when the fade completes.
`SetViewport` stops every source, so music does not survive a level change.

OpenHP1 resolves the file through `PackageStore::music_path`, which matches
the `Music` directory and file name case-insensitively and accepts only a
file directly inside that directory. The runtime returns 0 for the same
cases as ALAudio. Otherwise it returns a handle from its own counter rather
than an ALAudio source index; shipped scripts only test the handle against 0
and pass it back to `StopMusic`. The shell streams each handle through Kira
with ALAudio's fade state machine. The shell drops its audio player on level
change, which stops music as `SetViewport` does. One `MusicTrigger` in
`Grandstaircase_hub.unr` names `SM_SCL_StealthSneak_01_E.ogg`. HP2 ships
`SM_SCL_StealthSneak_01E.ogg` but no file with that name, so the trigger gets
handle 0 in both engines.

While the level is paused, ALAudio's `Update` calls `PauseSounds`, which
pauses every playing source, music included. The shell does not pause sounds
or music yet, so fades keep advancing while a menu pauses the game.
Actor-channel replacement and `StopSound` stop the prior voice immediately,
matching Galaxy rather than overlapping it with Kira's default fade.
Actor sounds enter Kira after the configured Galaxy `Latency` delay. Replaced
voices that never survive that output-buffer interval therefore remain silent,
as they do with the original DirectSound path.
