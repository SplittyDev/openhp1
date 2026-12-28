//! Read-only InstallShield 6 cabinets: a `data1.hdr` index and numbered
//! `data<n>.cab` volumes. See `docs/installshield-cabinet.md`.

use std::{
    fs::{self, File},
    io::{BufReader, Read, Seek, SeekFrom, Write},
    ops::Range,
    path::{Path, PathBuf},
};

use flate2::{Decompress, FlushDecompress, Status};

use crate::{Error, Result};

pub(crate) const SIGNATURE: u32 = 0x2863_5349;
pub(crate) const HEADER_NAME: &str = "data1.hdr";
/// Header files are around 100 KiB; anything near this is not one.
const MAX_HEADER_SIZE: u64 = 16 * 1024 * 1024;
const MAX_STRING: usize = 260;

pub(crate) const GROUP_LISTS: u64 = 0x3e;
pub(crate) const GROUP_LIST_COUNT: u64 = 71;
pub(crate) const FILE_SIZE: u64 = 0x57;

pub(crate) const FLAG_SPLIT: u16 = 1;
pub(crate) const FLAG_OBFUSCATED: u16 = 2;
pub(crate) const FLAG_COMPRESSED: u16 = 4;
pub(crate) const FLAG_INVALID: u16 = 8;
pub(crate) const LINK_PREVIOUS: u8 = 1;

/// Largest block that one compressed chunk expands to.
const CHUNK_SIZE: usize = 64 * 1024;

/// The index of one cabinet set.
#[derive(Debug)]
pub struct Cabinet {
    directory: PathBuf,
    header: PathBuf,
    groups: Vec<FileGroup>,
    files: Vec<CabinetFile>,
}

/// Files that the installer puts in one place.
#[derive(Clone, Debug)]
pub struct FileGroup {
    pub name: String,
    /// Install folder, such as `<TARGETDIR>\System`.
    pub destination: String,
    /// Windows language ID in hexadecimal, such as `0009` for English, or
    /// none when the group belongs to every language.
    pub language: Option<String>,
    pub files: Range<usize>,
}

#[derive(Clone, Debug)]
pub struct CabinetFile {
    /// Folder below the group's destination; often empty.
    pub directory: String,
    pub name: String,
    pub size: u64,
    /// Offset of this entry in the header, for diagnostics.
    entry_offset: u64,
    flags: u16,
    stored_size: u64,
    data_offset: u64,
    volume: u16,
    link_previous: Option<usize>,
}

impl CabinetFile {
    /// Placeholder entries keep empty groups non-empty and hold no file.
    pub fn is_present(&self) -> bool {
        self.flags & FLAG_INVALID == 0 && !self.name.is_empty() && self.data_offset != 0
    }
}

impl Cabinet {
    /// Reads the index in `directory`, or none when it has no `data1.hdr`.
    pub fn open(directory: &Path) -> Result<Option<Self>> {
        let Some(path) = find_child(directory, HEADER_NAME)? else {
            return Ok(None);
        };
        let size = fs::metadata(&path).map_err(Error::io(&path))?.len();
        if size > MAX_HEADER_SIZE {
            return Err(Error::Unsupported {
                path,
                offset: 0,
                reason: format!("the header is {size} bytes long"),
            });
        }
        let data = fs::read(&path).map_err(Error::io(&path))?;
        let (groups, files) = Header { path: &path, data }.parse()?;
        Ok(Some(Self {
            directory: directory.to_path_buf(),
            header: path,
            groups,
            files,
        }))
    }

    pub fn directory(&self) -> &Path {
        &self.directory
    }

    pub fn groups(&self) -> &[FileGroup] {
        &self.groups
    }

    pub fn files(&self) -> &[CabinetFile] {
        &self.files
    }

    /// Writes the contents of file `index` to `output`, calling `written`
    /// with the size of each block; its error stops the extraction.
    pub fn extract(
        &self,
        index: usize,
        output: &mut impl Write,
        output_path: &Path,
        mut written: impl FnMut(u64) -> Result<()>,
    ) -> Result<()> {
        let file = self.data_entry(index)?;
        let unsupported = |reason: &str| Error::Unsupported {
            path: self.header.clone(),
            offset: file.entry_offset,
            reason: format!("`{}` {reason}", file.name),
        };
        if file.flags & FLAG_SPLIT != 0 {
            return Err(unsupported("is split between volumes"));
        }
        if file.flags & FLAG_OBFUSCATED != 0 {
            return Err(unsupported("is obfuscated"));
        }
        if file.size == 0 {
            return Ok(());
        }

        let name = format!("data{}.cab", file.volume);
        let path = find_child(&self.directory, &name)?.ok_or_else(|| Error::MissingFile {
            directory: self.directory.clone(),
            name,
        })?;
        let mut volume = BufReader::new(File::open(&path).map_err(Error::io(&path))?);
        let mut signature = [0; 4];
        volume
            .read_exact(&mut signature)
            .map_err(Error::io(&path))?;
        if u32::from_le_bytes(signature) != SIGNATURE {
            return Err(Error::Malformed {
                path,
                offset: 0,
                reason: "it is not an InstallShield cabinet".to_owned(),
            });
        }
        volume
            .seek(SeekFrom::Start(file.data_offset))
            .map_err(Error::io(&path))?;

        let malformed = |offset: u64, reason: &str| Error::Malformed {
            path: path.clone(),
            offset,
            reason: format!("`{}` {reason}", file.name),
        };
        let compressed = file.flags & FLAG_COMPRESSED != 0;
        let mut stored_left = if compressed {
            file.stored_size
        } else {
            file.size
        };
        let mut size_left = file.size;
        let mut offset = file.data_offset;
        let mut input = Vec::new();
        let mut block = vec![0; CHUNK_SIZE];
        while stored_left > 0 {
            let block = if compressed {
                let mut length = [0; 2];
                volume.read_exact(&mut length).map_err(Error::io(&path))?;
                let length = u16::from_le_bytes(length);
                let chunk = 2 + u64::from(length);
                if length == 0 || chunk > stored_left {
                    return Err(malformed(offset, "has an invalid chunk length"));
                }
                input.resize(usize::from(length), 0);
                volume.read_exact(&mut input).map_err(Error::io(&path))?;
                // Chunks can end one byte short of a complete deflate stream.
                input.push(0);
                let mut inflate = Decompress::new(false);
                let status = inflate.decompress(&input, &mut block, FlushDecompress::Finish);
                if !matches!(status, Ok(Status::StreamEnd)) {
                    return Err(malformed(offset, "has invalid compressed data"));
                }
                stored_left -= chunk;
                offset += chunk;
                &block[..inflate.total_out() as usize]
            } else {
                let length = stored_left.min(CHUNK_SIZE as u64);
                let block = &mut block[..length as usize];
                volume.read_exact(block).map_err(Error::io(&path))?;
                stored_left -= length;
                offset += length;
                &*block
            };
            size_left = size_left
                .checked_sub(block.len() as u64)
                .ok_or_else(|| malformed(offset, "is longer than its recorded size"))?;
            output.write_all(block).map_err(Error::io(output_path))?;
            written(block.len() as u64)?;
        }
        if size_left != 0 {
            return Err(malformed(offset, "is shorter than its recorded size"));
        }
        Ok(())
    }

    /// The entry that holds the data of file `index`: identical files are
    /// stored once and link back to the first of them.
    fn data_entry(&self, index: usize) -> Result<&CabinetFile> {
        let mut file = &self.files[index];
        for _ in 0..self.files.len() {
            let Some(previous) = file.link_previous else {
                return Ok(file);
            };
            file = self
                .files
                .get(previous)
                .filter(|file| file.is_present())
                .ok_or_else(|| self.bad_link(file))?;
        }
        Err(self.bad_link(file))
    }

    fn bad_link(&self, file: &CabinetFile) -> Error {
        Error::Malformed {
            path: self.header.clone(),
            offset: file.entry_offset,
            reason: format!("`{}` links to no stored file", file.name),
        }
    }
}

/// Finds a child of `directory` by its case-insensitive name.
pub(crate) fn find_child(directory: &Path, name: &str) -> Result<Option<PathBuf>> {
    for entry in fs::read_dir(directory).map_err(Error::io(directory))? {
        let entry = entry.map_err(Error::io(directory))?;
        if entry
            .file_name()
            .to_str()
            .is_some_and(|actual| actual.eq_ignore_ascii_case(name))
        {
            return Ok(Some(entry.path()));
        }
    }
    Ok(None)
}

struct Header<'a> {
    path: &'a Path,
    data: Vec<u8>,
}

impl Header<'_> {
    fn parse(&self) -> Result<(Vec<FileGroup>, Vec<CabinetFile>)> {
        if self.u32(0)? != SIGNATURE {
            return Err(self.malformed(0, "it is not an InstallShield cabinet header"));
        }
        let version = self.u32(4)?;
        if version >> 24 != 1 || (version >> 12) & 0xf != 6 {
            return Err(Error::Unsupported {
                path: self.path.to_path_buf(),
                offset: 4,
                reason: format!("cabinet version {version:#010x} is not InstallShield 6"),
            });
        }
        // Group records are relative to the descriptor, file records and
        // their strings to the file table.
        let descriptor = u64::from(self.u32(0xc)?);
        let table = descriptor + u64::from(self.u32(descriptor + 0xc)?);
        let directory_count = u64::from(self.u32(descriptor + 0x1c)?);
        let file_count = u64::from(self.u32(descriptor + 0x28)?);
        let entries = table + u64::from(self.u32(descriptor + 0x2c)?);
        self.bytes(table, directory_count * 4)?;
        self.bytes(entries, file_count * FILE_SIZE)?;

        let directories = (0..directory_count)
            .map(|index| self.string(table + u64::from(self.u32(table + index * 4)?)))
            .collect::<Result<Vec<_>>>()?;
        let files = (0..file_count)
            .map(|index| self.file(entries + index * FILE_SIZE, table, &directories))
            .collect::<Result<Vec<_>>>()?;

        let mut groups = Vec::new();
        for list in 0..GROUP_LIST_COUNT {
            let mut node = self.u32(descriptor + GROUP_LISTS + list * 4)?;
            while node != 0 {
                let offset = descriptor + u64::from(node);
                // Each node takes 12 bytes, so a longer list is a cycle.
                if groups.len() >= self.data.len() / 12 {
                    return Err(self.malformed(offset, "the file group list does not end"));
                }
                let record = descriptor + u64::from(self.u32(offset + 4)?);
                groups.push(self.group(record, descriptor, files.len())?);
                node = self.u32(offset + 8)?;
            }
        }
        Ok((groups, files))
    }

    fn group(&self, offset: u64, descriptor: u64, file_count: usize) -> Result<FileGroup> {
        let string = |field: u64| match self.u32(offset + field)? {
            0 => Ok(String::new()),
            value => self.string(descriptor + u64::from(value)),
        };
        let first = self.u32(offset + 0x16)? as usize;
        let last = self.u32(offset + 0x1a)? as usize;
        if first > last || last >= file_count {
            return Err(self.malformed(offset + 0x16, "a file group has an invalid file range"));
        }
        Ok(FileGroup {
            name: string(0)?,
            destination: string(0x3a)?,
            language: Some(string(0x26)?).filter(|language| !language.is_empty()),
            files: first..last + 1,
        })
    }

    fn file(&self, offset: u64, table: u64, directories: &[String]) -> Result<CabinetFile> {
        let flags = self.u16(offset)?;
        let name = self.u32(offset + 0x3a)?;
        let mut file = CabinetFile {
            directory: String::new(),
            name: String::new(),
            size: self.u64(offset + 2)?,
            entry_offset: offset,
            flags,
            stored_size: self.u64(offset + 0xa)?,
            data_offset: self.u64(offset + 0x12)?,
            volume: self.u16(offset + 0x55)?,
            link_previous: None,
        };
        // Unused entries can contain anything.
        if flags & FLAG_INVALID != 0 || name == 0 || file.data_offset == 0 {
            return Ok(file);
        }
        file.name = self.string(table + u64::from(name))?;
        file.directory = directories
            .get(usize::from(self.u16(offset + 0x3e)?))
            .ok_or_else(|| self.malformed(offset + 0x3e, "a file names an unknown folder"))?
            .clone();
        if self.bytes(offset + 0x54, 1)?[0] & LINK_PREVIOUS != 0 {
            file.link_previous = Some(self.u32(offset + 0x4c)? as usize);
        }
        Ok(file)
    }

    fn malformed(&self, offset: u64, reason: &str) -> Error {
        Error::Malformed {
            path: self.path.to_path_buf(),
            offset,
            reason: reason.to_owned(),
        }
    }

    fn bytes(&self, offset: u64, length: u64) -> Result<&[u8]> {
        offset
            .checked_add(length)
            .filter(|end| *end <= self.data.len() as u64)
            .map(|end| &self.data[offset as usize..end as usize])
            .ok_or_else(|| self.malformed(offset, "the header ends too early"))
    }

    fn array<const N: usize>(&self, offset: u64) -> Result<[u8; N]> {
        let mut bytes = [0; N];
        bytes.copy_from_slice(self.bytes(offset, N as u64)?);
        Ok(bytes)
    }

    fn u16(&self, offset: u64) -> Result<u16> {
        self.array(offset).map(u16::from_le_bytes)
    }

    fn u32(&self, offset: u64) -> Result<u32> {
        self.array(offset).map(u32::from_le_bytes)
    }

    fn u64(&self, offset: u64) -> Result<u64> {
        self.array(offset).map(u64::from_le_bytes)
    }

    /// A NUL-terminated string, one byte per character.
    fn string(&self, offset: u64) -> Result<String> {
        self.bytes(offset, 1)?;
        let rest = &self.data[offset as usize..];
        rest.iter()
            .take(MAX_STRING)
            .position(|byte| *byte == 0)
            .map(|length| rest[..length].iter().copied().map(char::from).collect())
            .ok_or_else(|| self.malformed(offset, "a name does not end"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_cabinet::{TestCabinet, TestDir};

    fn cabinet() -> TestCabinet {
        let mut cabinet = TestCabinet::default();
        cabinet.group("Files", r"<TARGETDIR>\System", "0009");
        cabinet.file("Sub", "a.txt", b"stored");
        cabinet.compressed("", "b.txt", &[b"first ", b"second"]);
        cabinet.file("", "c.txt", b"");
        cabinet
    }

    fn open(cabinet: &TestCabinet) -> (TestDir, Cabinet) {
        let directory = TestDir::new();
        cabinet.write(directory.path());
        let cabinet = Cabinet::open(directory.path()).unwrap().unwrap();
        (directory, cabinet)
    }

    fn extract(cabinet: &Cabinet, index: usize) -> Result<Vec<u8>> {
        let mut output = Vec::new();
        cabinet.extract(index, &mut output, Path::new("output"), |_| Ok(()))?;
        Ok(output)
    }

    #[test]
    fn reads_groups_and_stored_and_compressed_files() {
        let (_directory, cabinet) = open(&cabinet());
        let group = &cabinet.groups()[0];
        assert_eq!(group.name, "Files");
        assert_eq!(group.destination, r"<TARGETDIR>\System");
        assert_eq!(group.language.as_deref(), Some("0009"));
        assert_eq!(group.files, 0..3);
        assert_eq!(cabinet.files()[0].directory, "Sub");
        assert_eq!(cabinet.files()[1].name, "b.txt");
        assert_eq!(extract(&cabinet, 0).unwrap(), b"stored");
        assert_eq!(extract(&cabinet, 1).unwrap(), b"first second");
        assert_eq!(extract(&cabinet, 2).unwrap(), b"");
    }

    #[test]
    fn follows_links_to_identical_files_and_rejects_cycles() {
        let mut linked = cabinet();
        linked.files[2].previous = Some(1);
        let (_directory, cabinet) = open(&linked);
        assert_eq!(extract(&cabinet, 2).unwrap(), b"first second");

        linked.files[1].previous = Some(2);
        let (_directory, cabinet) = open(&linked);
        assert!(matches!(extract(&cabinet, 2), Err(Error::Malformed { .. })));
    }

    #[test]
    fn reports_damaged_and_unsupported_files() {
        let check = |change: fn(&mut TestCabinet)| {
            let mut damaged = cabinet();
            change(&mut damaged);
            let (_directory, cabinet) = open(&damaged);
            extract(&cabinet, 1).unwrap_err()
        };
        let malformed = [
            check(|cabinet| cabinet.files[1].size += 1),
            check(|cabinet| cabinet.files[1].size -= 1),
            check(|cabinet| cabinet.files[1].stored[0] = 0),
            check(|cabinet| cabinet.files[1].stored[0] = 0xff),
            check(|cabinet| cabinet.files[1].stored[2] = 0xff),
        ];
        for error in malformed {
            assert!(matches!(error, Error::Malformed { .. }), "{error}");
        }
        for error in [
            check(|cabinet| cabinet.files[1].flags |= FLAG_SPLIT),
            check(|cabinet| cabinet.files[1].flags |= FLAG_OBFUSCATED),
        ] {
            assert!(matches!(error, Error::Unsupported { .. }), "{error}");
        }

        let (directory, cabinet) = open(&cabinet());
        fs::remove_file(directory.path().join("data1.cab")).unwrap();
        assert!(matches!(
            extract(&cabinet, 0),
            Err(Error::MissingFile { .. })
        ));
    }

    #[test]
    fn damaged_headers_are_errors_and_never_panics() {
        let (header, _) = cabinet().build();
        let path = Path::new("data1.hdr");
        let parse = |data: Vec<u8>| Header { path, data }.parse();
        assert!(parse(header.clone()).is_ok());
        for length in 0..header.len() {
            let _ = parse(header[..length].to_vec());
        }
        assert!(parse(header[..header.len() / 2].to_vec()).is_err());
        for offset in 0..header.len() {
            let mut damaged = header.clone();
            damaged[offset] = 0xff;
            let _ = parse(damaged);
        }

        let mut other_version = header;
        other_version[5] = 0x50;
        assert!(matches!(
            parse(other_version),
            Err(Error::Unsupported { offset: 4, .. })
        ));
    }
}
