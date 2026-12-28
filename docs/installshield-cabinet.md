# InstallShield 6 cabinets

HP2's disc keeps the game in an InstallShield 6 cabinet, which
`openhp1-installer` reads so that the launcher can import the game without
running the Windows installer. The decoder supports only what HP2's disc uses.
The base layout follows [unshield](https://github.com/twogood/unshield) (MIT)
and unretro's format notes. The destination and language fields are not
described there; they were read from the headers of the HP1 and HP2 discs, which
agree.

A set is one header, `data1.hdr`, and numbered volumes, `data<n>.cab`. All
values are little-endian, and strings are NUL-terminated.

## Header

| Offset | Size | Meaning |
| --- | --- | --- |
| `0x00` | 4 | Signature `ISc(` (`0x28635349`); volumes start with it too |
| `0x04` | 4 | Version, `0x0100600c` on both discs. The top byte is 1 and bits 12 to 15 hold the major version, 6 |
| `0x0c` | 4 | Offset of the descriptor, **D** |

| Offset from D | Size | Meaning |
| --- | --- | --- |
| `0x0c` | 4 | Offset of the file table, **T**, from D |
| `0x1c` | 4 | Folder count |
| `0x28` | 4 | File count |
| `0x2c` | 4 | Offset of the file entries from T |
| `0x3e` | 71 × 4 | Heads of the file group lists, from D; zero is empty |

T starts with one name offset, from T, for each folder. A file group list node
holds a name offset, a record offset, and the next node, all from D.

## File groups

| Offset | Size | Meaning |
| --- | --- | --- |
| `0x00` | 4 | Name, from D |
| `0x16` | 4 | First file index |
| `0x1a` | 4 | Last file index, inclusive |
| `0x26` | 4 | Windows language ID as a hexadecimal string, from D, such as `0009`; empty for every language |
| `0x3a` | 4 | Install folder, from D, such as `<TARGETDIR>\System` |

Groups outside `<TARGETDIR>` belong to the installer itself.

## Files

Entries are `0x57` bytes.

| Offset | Size | Meaning |
| --- | --- | --- |
| `0x00` | 2 | Flags: 1 split between volumes, 2 obfuscated, 4 compressed, 8 unused entry |
| `0x02` | 8 | Size |
| `0x0a` | 8 | Stored size |
| `0x12` | 8 | Data offset in the volume |
| `0x3a` | 4 | Name, from T |
| `0x3e` | 2 | Folder index |
| `0x4c` | 4 | Previous identical file, valid when bit 0 of `0x54` is set |
| `0x54` | 1 | Link flags |
| `0x55` | 2 | Volume number |

Identical files are stored once; the others link back to the first one. A
compressed file is a sequence of chunks, each a 2-byte length and a raw deflate
stream of at most 64 KiB of output.

HP2's disc has no split or obfuscated files, so these are reported as
unsupported.

## Checking against a disc

```sh
cargo run -p openhp1-installer --example unpack_disc -- <disc> <new folder> hgame.u
OPENHP2_TEST_DISC=<disc> cargo nextest run -p openhp1-launcher-shell --run-ignored ignored-only
```

The first command's output was compared with `unshield`'s for the disc described
in [`hp2-compatibility.md`](hp2-compatibility.md): every file is identical.
`unshield` 1.6.2 fails to extract one empty file, `Dummy.txt`.
