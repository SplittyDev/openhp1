//! Decoding and playback support for package-backed HP1 audio.

use std::sync::Arc;

use openhp1_package::Package;
use thiserror::Error;

#[cfg(feature = "playback")]
mod playback;
mod xa;

pub use xa::decode_xa;

#[cfg(feature = "playback")]
pub use playback::{AudioPlayer, SoundFlags};

pub type Result<T> = std::result::Result<T, Error>;

/// First package version whose `Sound` exports use HP2's layout.
///
/// HP2's `USound::Serialize` reads a flags word and a duration after the
/// format name, then the sample count when the archive version is above 76,
/// the bit depth and channel count above 77, and the sample rate above 78. It
/// no longer reads the looping word HP1's Engine reads from version 70 on.
const SOUND_HEADER_VERSION: u16 = 77;

/// HP2 `Sound` flag: a second lazy byte array follows the sample data.
const SOUND_HAS_SECONDARY_DATA: u32 = 0x80;

/// The sample description HP2-era `Sound` exports store before their data.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SoundHeader {
    pub flags: u32,
    /// Length in seconds.
    pub duration: f32,
    pub samples: Option<u32>,
    pub bits: Option<u32>,
    pub channels: Option<u32>,
    pub rate: Option<u32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AudioClip {
    format: Arc<str>,
    data: Arc<[u8]>,
    looping: bool,
    header: Option<SoundHeader>,
    /// The lazy byte array HP2 stores after the sample data when flags bit
    /// 0x80 is set. Its meaning has not been traced; it is kept unchanged.
    secondary_data: Option<Arc<[u8]>>,
}

impl AudioClip {
    pub fn decode(package: &Package, export_index: usize) -> Result<Self> {
        let summary = package.summary();
        let export = summary.exports.get(export_index).ok_or_else(|| {
            openhp1_package::Error::InvalidExportIndex {
                package: Arc::clone(&summary.source),
                index: export_index,
                export_count: summary.exports.len(),
            }
        })?;
        let class = summary.class_name(export).unwrap_or("<unknown>");
        let lazy_offset_version = if class.eq_ignore_ascii_case("Sound") {
            63
        } else if class.eq_ignore_ascii_case("Music") {
            62
        } else {
            return Err(Error::UnsupportedClass {
                package: Arc::clone(&summary.source),
                export: export_index,
                class: class.to_owned(),
            });
        };

        let mut reader = package.export_reader(export_index)?;
        while reader.next_property()?.is_some() {}
        let version = summary.header.version;
        let is_sound = class.eq_ignore_ascii_case("Sound");
        let format = reader.read_name_index("audio format")?;
        let header = (is_sound && version >= SOUND_HEADER_VERSION)
            .then(|| -> Result<SoundHeader> {
                Ok(SoundHeader {
                    flags: reader.read_u32()?,
                    duration: f32::from_bits(reader.read_u32()?),
                    samples: (version > 76).then(|| reader.read_u32()).transpose()?,
                    bits: (version > 77).then(|| reader.read_u32()).transpose()?,
                    channels: (version > 77).then(|| reader.read_u32()).transpose()?,
                    rate: (version > 78).then(|| reader.read_u32()).transpose()?,
                })
            })
            .transpose()?;
        let read_lazy_bytes = |reader: &mut openhp1_package::ObjectReader<'_>| {
            if version >= lazy_offset_version {
                reader.read_u32()?;
            }
            let size = usize::try_from(reader.read_compact_index()?).map_err(|_| {
                Error::NegativeDataSize {
                    package: Arc::clone(&summary.source),
                    export: export_index,
                }
            })?;
            Ok::<_, Error>(Arc::<[u8]>::from(reader.read_bytes(size)?))
        };
        let data = read_lazy_bytes(&mut reader)?;
        let secondary_data = header
            .filter(|header| header.flags & SOUND_HAS_SECONDARY_DATA != 0)
            .map(|_| read_lazy_bytes(&mut reader))
            .transpose()?;
        let looping =
            is_sound && (70..SOUND_HEADER_VERSION).contains(&version) && reader.read_u32()? != 0;
        Ok(Self {
            format: Arc::from(summary.name(format)),
            data,
            looping,
            header,
            secondary_data,
        })
    }

    pub fn format(&self) -> &str {
        &self.format
    }

    pub fn data(&self) -> &[u8] {
        &self.data
    }

    pub fn looping(&self) -> bool {
        self.looping
    }

    /// The sample description of an HP2-era `Sound`, if the export has one.
    pub fn header(&self) -> Option<&SoundHeader> {
        self.header.as_ref()
    }

    pub fn secondary_data(&self) -> Option<&[u8]> {
        self.secondary_data.as_deref()
    }

    #[cfg(feature = "playback")]
    pub fn duration(&self) -> Result<std::time::Duration> {
        playback::duration(self)
    }
}

#[derive(Debug, Error)]
pub enum Error {
    #[error(transparent)]
    Package(#[from] openhp1_package::Error),

    #[error("`{package}` export {export} is {class}, expected Sound or Music")]
    UnsupportedClass {
        package: Arc<str>,
        export: usize,
        class: String,
    },

    #[error("`{package}` audio export {export} has a negative data size")]
    NegativeDataSize { package: Arc<str>, export: usize },

    #[cfg(feature = "playback")]
    #[error("audio playback failed: {0}")]
    Playback(String),
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use openhp1_package::{PACKAGE_MAGIC, Package};

    use super::*;

    #[test]
    fn decodes_sound_format_and_embedded_data() {
        let data = b"RIFFtest";
        let mut payload = vec![0, 4];
        payload.extend(compact_index(data.len() as i32));
        payload.extend(data);
        let package = package(&["None", "Core", "Class", "Sound", "wav"], 61, payload);

        let clip = AudioClip::decode(&package, 0).unwrap();

        assert_eq!(clip.format(), "wav");
        assert_eq!(clip.data(), data);
        assert!(!clip.looping());
    }

    #[test]
    fn decodes_hp1_sound_looping_flag() {
        let data = b"RIFFtest";
        let mut payload = vec![0, 4];
        payload.extend(0_u32.to_le_bytes());
        payload.extend(compact_index(data.len() as i32));
        payload.extend(data);
        payload.extend(1_u32.to_le_bytes());
        let package = package(&["None", "Core", "Class", "Sound", "wav"], 76, payload);

        assert!(AudioClip::decode(&package, 0).unwrap().looping());
    }

    #[test]
    fn decodes_version_79_sound_header_and_secondary_data() {
        let data = [1, 2, 3, 4, 5];
        let envelope = [9, 8, 7];
        let mut payload = vec![0, 4];
        payload.extend(0x184_u32.to_le_bytes());
        payload.extend(0.5_f32.to_le_bytes());
        for value in [11_025_u32, 16, 1, 22_050] {
            payload.extend(value.to_le_bytes());
        }
        payload.extend(0_u32.to_le_bytes());
        payload.extend(compact_index(data.len() as i32));
        payload.extend(data);
        payload.extend(0_u32.to_le_bytes());
        payload.extend(compact_index(envelope.len() as i32));
        payload.extend(envelope);
        let package = package(&["None", "Core", "Class", "Sound", "XA"], 79, payload);

        let clip = AudioClip::decode(&package, 0).unwrap();

        assert_eq!(clip.format(), "XA");
        assert_eq!(clip.data(), data);
        assert_eq!(clip.secondary_data(), Some(&envelope[..]));
        assert!(!clip.looping());
        assert_eq!(
            clip.header(),
            Some(&SoundHeader {
                flags: 0x184,
                duration: 0.5,
                samples: Some(11_025),
                bits: Some(16),
                channels: Some(1),
                rate: Some(22_050),
            })
        );
    }

    #[test]
    fn version_79_sound_without_flag_0x80_has_no_secondary_data() {
        let data = b"RIFFtest";
        let mut payload = vec![0, 4];
        payload.extend(0_u32.to_le_bytes());
        payload.extend(0.25_f32.to_le_bytes());
        payload.extend([0; 16]);
        payload.extend(0_u32.to_le_bytes());
        payload.extend(compact_index(data.len() as i32));
        payload.extend(data);
        let package = package(&["None", "Core", "Class", "Sound", "wav"], 79, payload);

        let clip = AudioClip::decode(&package, 0).unwrap();

        assert_eq!(clip.data(), data);
        assert_eq!(clip.secondary_data(), None);
    }

    fn package(names: &[&str], version: u16, payload: Vec<u8>) -> Package {
        let mut name_table = Vec::new();
        for name in names {
            if version >= 64 {
                name_table.extend(compact_index((name.len() + 1) as i32));
            }
            name_table.extend(name.as_bytes());
            name_table.push(0);
            name_table.extend(0_u32.to_le_bytes());
        }

        let mut import_table = vec![1, 2];
        import_table.extend(0_i32.to_le_bytes());
        import_table.extend(compact_index(3));

        let header_size = if version < 68 { 44 } else { 56 };
        let name_offset = header_size;
        let import_offset = name_offset + name_table.len();
        let export_offset = import_offset + import_table.len();
        let mut export = vec![0x81, 0];
        export.extend(0_i32.to_le_bytes());
        export.extend(compact_index(3));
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
        for value in [names.len(), name_offset, 1, export_offset, 1, import_offset] {
            bytes.extend((value as i32).to_le_bytes());
        }
        if version < 68 {
            bytes.extend(0_i32.to_le_bytes());
            bytes.extend(0_i32.to_le_bytes());
        } else {
            bytes.extend([0; 16]);
            bytes.extend(0_i32.to_le_bytes());
        }
        bytes.extend(name_table);
        bytes.extend(import_table);
        bytes.extend(export);
        bytes.extend(payload);
        Package::parse("test", Arc::from(bytes)).unwrap()
    }

    fn compact_index(value: i32) -> Vec<u8> {
        let mut value = value as u32;
        let mut bytes = vec![value as u8 & 0x3f];
        value >>= 6;
        if value != 0 {
            bytes[0] |= 0x40;
        }
        while value != 0 {
            let mut byte = value as u8 & 0x7f;
            value >>= 7;
            if value != 0 {
                byte |= 0x80;
            }
            bytes.push(byte);
        }
        bytes
    }
}
