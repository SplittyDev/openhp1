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

Original game packages remain read-only and are never copied into public tests.

The game audio adapter consumes `PlaySound` runtime actions. Background music
follows the original `PlayerPawn.Song`, `SongSection`, and `Transition`
properties; the host only turns those authored state changes into playback.
Sound volume, pitch, radius, actor attachment, spatialization, and actor/slot
replacement follow the values supplied by the original runtime. Global music
and sound volume come from the audio subsystem selected by the original
`Default.ini`. Transition fading is not implemented yet.
Actor-channel replacement and `StopSound` stop the prior voice immediately,
matching Galaxy rather than overlapping it with Kira's default fade.
Actor sounds enter Kira after the configured Galaxy `Latency` delay. Replaced
voices that never survive that output-buffer interval therefore remain silent,
as they do with the original DirectSound path.
