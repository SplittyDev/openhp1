use openhp1_package::{ObjectReference, Package};

use crate::{
    Error, Result,
    decode::{nonnegative, require_class},
};

/// Serialized size of one `FFontCharacter`: four little-endian `INT`s.
const CHARACTER_SIZE: usize = 16;

/// The last package version whose `UFont` derives from `UTexture` and stores a
/// single page in its own texture data. HP1 and HP2 ship newer fonts.
const LAST_TEXTURE_FONT_VERSION: u16 = 63;

/// One glyph rectangle on its page texture, in texels.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub struct FontCharacter {
    pub start_u: i32,
    pub start_v: i32,
    pub u_size: i32,
    pub v_size: i32,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FontPage {
    pub texture: ObjectReference,
    pub characters: Vec<FontCharacter>,
}

/// A UE1 `Font`: pages of glyph rectangles on textures.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Font {
    pub pages: Vec<FontPage>,
    pub characters_per_page: u32,
    /// Bytes after `CharactersPerPage`, kept undecoded. HP2's version-79
    /// fonts end with five zero bytes, and its zero-page localized fonts with
    /// a Windows font name and point size (see `docs/texture-format.md`).
    pub unparsed_tail: Vec<u8>,
}

impl Font {
    /// Decodes a `Font` export: tagged properties, then
    /// `TArray<FFontPage> Pages` (each a texture reference and a
    /// `TArray<FFontCharacter>`) and `INT CharactersPerPage`.
    pub fn decode(package: &Package, export_index: usize) -> Result<Self> {
        require_class(package, export_index, "Font")?;
        let version = package.summary().header.version;
        if version <= LAST_TEXTURE_FONT_VERSION {
            return Err(Error::UnsupportedFontVersion { version });
        }
        let mut reader = package.export_reader(export_index)?;
        while reader.next_property()?.is_some() {}

        let offset = reader.absolute_position();
        let page_count = nonnegative(reader.read_compact_index()?, offset, "font pages")?;
        // Each page holds at least a one-byte texture index and a one-byte count.
        if page_count > reader.remaining() / 2 {
            return Err(Error::InvalidFontCount {
                field: "font pages",
                count: page_count,
                offset,
            });
        }
        let mut pages = Vec::with_capacity(page_count);
        for _ in 0..page_count {
            let texture = reader.read_object_reference()?;
            let offset = reader.absolute_position();
            let count = nonnegative(reader.read_compact_index()?, offset, "font characters")?;
            if count > reader.remaining() / CHARACTER_SIZE {
                return Err(Error::InvalidFontCount {
                    field: "font characters",
                    count,
                    offset,
                });
            }
            let mut characters = Vec::with_capacity(count);
            for _ in 0..count {
                characters.push(FontCharacter {
                    start_u: reader.read_i32()?,
                    start_v: reader.read_i32()?,
                    u_size: reader.read_i32()?,
                    v_size: reader.read_i32()?,
                });
            }
            pages.push(FontPage {
                texture,
                characters,
            });
        }
        let characters_per_page = reader.read_u32()?;
        let unparsed_tail = reader.read_bytes(reader.remaining())?.to_vec();
        Ok(Self {
            pages,
            characters_per_page,
            unparsed_tail,
        })
    }

    /// The page and glyph for a character code: page `code / CharactersPerPage`,
    /// glyph `code % CharactersPerPage`. Codes past the font have no glyph.
    pub fn character(&self, code: u32) -> Option<(&FontPage, FontCharacter)> {
        let per_page = self.characters_per_page.max(1);
        let page = self.pages.get(usize::try_from(code / per_page).ok()?)?;
        let character = *page
            .characters
            .get(usize::try_from(code % per_page).ok()?)?;
        Some((page, character))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use openhp1_package::{ObjectReference, PACKAGE_MAGIC, Package};

    use super::{Font, FontCharacter};
    use crate::Error;

    fn compact_index(value: i32) -> Vec<u8> {
        let mut magnitude = value.unsigned_abs();
        let mut first = (magnitude & 0x3f) as u8;
        if value < 0 {
            first |= 0x80;
        }
        magnitude >>= 6;
        if magnitude != 0 {
            first |= 0x40;
        }
        let mut bytes = vec![first];
        while magnitude != 0 {
            let mut byte = (magnitude & 0x7f) as u8;
            magnitude >>= 7;
            if magnitude != 0 {
                byte |= 0x80;
            }
            bytes.push(byte);
        }
        bytes
    }

    /// A package with one `Font` export and a texture import.
    fn synthetic_font(version: u16, payload: Vec<u8>) -> Package {
        let names = ["None", "Core", "Class", "Font", "Ink", "Engine", "Texture"];
        let mut name_table = Vec::new();
        for name in names {
            if version >= 64 {
                name_table.extend(compact_index(name.len() as i32 + 1));
            }
            name_table.extend(name.as_bytes());
            name_table.push(0);
            name_table.extend(0_u32.to_le_bytes());
        }
        // Import 1: Core.Class Font; import 2: Engine.Texture Ink.
        let mut import_table = vec![1, 2];
        import_table.extend(0_i32.to_le_bytes());
        import_table.push(3);
        import_table.extend([5, 6]);
        import_table.extend(0_i32.to_le_bytes());
        import_table.push(4);

        const HEADER_SIZE: usize = 48;
        let name_offset = HEADER_SIZE;
        let import_offset = name_offset + name_table.len();
        let export_offset = import_offset + import_table.len();
        let mut export = compact_index(-1);
        export.push(0);
        export.extend(0_i32.to_le_bytes());
        export.push(4);
        export.extend(0_u32.to_le_bytes());
        export.extend(compact_index(payload.len() as i32));
        let mut payload_offset = export_offset + export.len() + 1;
        loop {
            let encoded = compact_index(payload_offset as i32);
            let next = export_offset + export.len() + encoded.len();
            if next == payload_offset {
                export.extend(encoded);
                break;
            }
            payload_offset = next;
        }

        let mut bytes = Vec::new();
        bytes.extend(PACKAGE_MAGIC.to_le_bytes());
        bytes.extend(version.to_le_bytes());
        bytes.extend(0_u16.to_le_bytes());
        bytes.extend(0_u32.to_le_bytes());
        for value in [
            names.len(),
            name_offset,
            1,
            export_offset,
            2,
            import_offset,
            0,
            0,
            0,
        ] {
            bytes.extend((value as i32).to_le_bytes());
        }
        bytes.extend(name_table);
        bytes.extend(import_table);
        bytes.extend(export);
        assert_eq!(bytes.len(), payload_offset);
        bytes.extend(payload);
        Package::parse("synthetic font", Arc::from(bytes)).unwrap()
    }

    fn font_payload() -> Vec<u8> {
        // No properties, one page on import 2 with two glyphs, two per page.
        let mut payload = vec![0, 1];
        payload.extend(compact_index(-2));
        payload.push(2);
        for value in [0, 0, 8, 12, 8, 0, 6, 12] {
            payload.extend((value as i32).to_le_bytes());
        }
        payload.extend(2_u32.to_le_bytes());
        payload.extend([0; 5]);
        payload
    }

    #[test]
    fn decodes_pages_glyphs_and_characters_per_page() {
        let font = Font::decode(&synthetic_font(64, font_payload()), 0).unwrap();
        assert_eq!(font.characters_per_page, 2);
        assert_eq!(font.unparsed_tail, [0; 5]);
        assert_eq!(font.pages.len(), 1);
        assert_eq!(font.pages[0].texture, ObjectReference::Import(1));
        let (_, glyph) = font.character(1).unwrap();
        assert_eq!(
            glyph,
            FontCharacter {
                start_u: 8,
                start_v: 0,
                u_size: 6,
                v_size: 12,
            }
        );
        assert!(font.character(2).is_none());
    }

    #[test]
    fn rejects_glyph_counts_past_the_export() {
        let mut payload = vec![0, 1];
        payload.extend(compact_index(-2));
        payload.extend(compact_index(1000));
        let error = Font::decode(&synthetic_font(64, payload), 0).unwrap_err();
        assert!(matches!(error, Error::InvalidFontCount { count: 1000, .. }));
    }

    #[test]
    fn texture_fonts_are_reported_unsupported() {
        let error = Font::decode(&synthetic_font(61, font_payload()), 0).unwrap_err();
        assert!(matches!(
            error,
            Error::UnsupportedFontVersion { version: 61 }
        ));
    }
}
