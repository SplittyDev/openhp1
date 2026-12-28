//! Builds small synthetic cabinets for tests.

use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU32, Ordering},
};

use flate2::{Compression, write::DeflateEncoder};

use crate::cabinet::{FILE_SIZE, FLAG_COMPRESSED, GROUP_LIST_COUNT, GROUP_LISTS, SIGNATURE};

const DESCRIPTOR: usize = 0x200;
const TABLE: usize = 0x800;

#[derive(Default)]
pub(crate) struct TestCabinet {
    groups: Vec<[String; 3]>,
    pub(crate) files: Vec<TestFile>,
}

pub(crate) struct TestFile {
    group: usize,
    directory: String,
    name: String,
    pub(crate) flags: u16,
    pub(crate) size: u64,
    pub(crate) stored: Vec<u8>,
    pub(crate) previous: Option<u32>,
}

impl TestCabinet {
    pub(crate) fn group(&mut self, name: &str, destination: &str, language: &str) {
        self.groups
            .push([name, destination, language].map(str::to_owned));
    }

    /// Adds a stored file to the last group.
    pub(crate) fn file(&mut self, directory: &str, name: &str, data: &[u8]) {
        self.files.push(TestFile {
            group: self.groups.len() - 1,
            directory: directory.to_owned(),
            name: name.to_owned(),
            flags: 0,
            size: data.len() as u64,
            stored: data.to_vec(),
            previous: None,
        });
    }

    /// Adds a file whose `chunks` are compressed one by one.
    pub(crate) fn compressed(&mut self, directory: &str, name: &str, chunks: &[&[u8]]) {
        self.file(directory, name, &chunks.concat());
        let file = self.files.last_mut().unwrap();
        file.flags = FLAG_COMPRESSED;
        file.stored.clear();
        for chunk in chunks {
            let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
            encoder.write_all(chunk).unwrap();
            let data = encoder.finish().unwrap();
            file.stored.extend((data.len() as u16).to_le_bytes());
            file.stored.extend(data);
        }
    }

    /// The header and the single volume.
    pub(crate) fn build(&self) -> (Vec<u8>, Vec<u8>) {
        let mut header = vec![0; TABLE];
        let mut volume = vec![0; 0x100];
        put(&mut header, 0, &SIGNATURE.to_le_bytes());
        put(&mut header, 4, &0x0100_600c_u32.to_le_bytes());
        put(&mut header, 0xc, &(DESCRIPTOR as u32).to_le_bytes());
        put(&mut volume, 0, &SIGNATURE.to_le_bytes());

        let count = self.files.len();
        let entries = count * 4;
        let u32s = |header: &mut Vec<u8>, offset, value: usize| {
            put(header, offset, &(value as u32).to_le_bytes());
        };
        u32s(&mut header, DESCRIPTOR + 0xc, TABLE - DESCRIPTOR);
        u32s(&mut header, DESCRIPTOR + 0x1c, count);
        u32s(&mut header, DESCRIPTOR + 0x28, count);
        u32s(&mut header, DESCRIPTOR + 0x2c, entries);
        header.resize(TABLE + entries + count * FILE_SIZE as usize, 0);

        for (index, file) in self.files.iter().enumerate() {
            let directory = string(&mut header, &file.directory) - TABLE;
            u32s(&mut header, TABLE + index * 4, directory);
            let name = string(&mut header, &file.name) - TABLE;
            let entry = TABLE + entries + index * FILE_SIZE as usize;
            put(&mut header, entry, &file.flags.to_le_bytes());
            put(&mut header, entry + 2, &file.size.to_le_bytes());
            put(
                &mut header,
                entry + 0xa,
                &(file.stored.len() as u64).to_le_bytes(),
            );
            put(
                &mut header,
                entry + 0x12,
                &(volume.len() as u64).to_le_bytes(),
            );
            u32s(&mut header, entry + 0x3a, name);
            put(&mut header, entry + 0x3e, &(index as u16).to_le_bytes());
            if let Some(previous) = file.previous {
                put(&mut header, entry + 0x4c, &previous.to_le_bytes());
                header[entry + 0x54] = 1;
            }
            put(&mut header, entry + 0x55, &1_u16.to_le_bytes());
            volume.extend(&file.stored);
        }

        for (index, group) in self.groups.iter().enumerate() {
            let [name, destination, language] = group
                .each_ref()
                .map(|text| string(&mut header, text) - DESCRIPTOR);
            let mut members = (0..count).filter(|file| self.files[*file].group == index);
            let first = members.next().unwrap();
            let last = members.next_back().unwrap_or(first);
            let record = header.len();
            header.resize(record + 0x3e, 0);
            u32s(&mut header, record, name);
            u32s(&mut header, record + 0x16, first);
            u32s(&mut header, record + 0x1a, last);
            u32s(&mut header, record + 0x26, language);
            u32s(&mut header, record + 0x3a, destination);
            // Prepend to one of the lists, so that they hold several nodes.
            let list =
                DESCRIPTOR + GROUP_LISTS as usize + index % 2 * (GROUP_LIST_COUNT as usize - 1) * 4;
            let next = header[list..list + 4].to_vec();
            let node = header.len();
            header.resize(node + 12, 0);
            u32s(&mut header, node + 4, record - DESCRIPTOR);
            put(&mut header, node + 8, &next);
            u32s(&mut header, list, node - DESCRIPTOR);
        }
        (header, volume)
    }

    pub(crate) fn write(&self, directory: &Path) {
        let (header, volume) = self.build();
        fs::write(directory.join("data1.hdr"), header).unwrap();
        fs::write(directory.join("data1.cab"), volume).unwrap();
    }
}

fn put(data: &mut [u8], offset: usize, bytes: &[u8]) {
    data[offset..offset + bytes.len()].copy_from_slice(bytes);
}

fn string(header: &mut Vec<u8>, text: &str) -> usize {
    let offset = header.len();
    header.extend(text.bytes());
    header.push(0);
    offset
}

/// A new folder that is deleted when dropped.
pub(crate) struct TestDir(PathBuf);

impl TestDir {
    pub(crate) fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "openhp1-installer-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
