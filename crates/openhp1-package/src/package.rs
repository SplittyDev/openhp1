use std::{
    fs::File,
    io::{self, Read},
    path::Path,
    sync::{Arc, OnceLock},
};

use crate::{
    error::{Error, Result},
    object::ObjectReader,
    summary::{ObjectReference, PackageSummary},
    tables::read_summary,
};

pub struct Package {
    summary: PackageSummary,
    bytes: Arc<[u8]>,
    /// The exports directly inside each export, by the outer's index.
    children: OnceLock<Box<[Vec<u32>]>>,
}

/// Reads a file without the second copy that collecting it in a `Vec` needs;
/// some packages are nearly 100 MB.
fn read_shared(path: &Path) -> io::Result<Arc<[u8]>> {
    let mut file = File::open(path)?;
    let length = usize::try_from(file.metadata()?.len()).map_err(io::Error::other)?;
    let mut bytes: Arc<[u8]> = std::iter::repeat_n(0, length).collect();
    if let Some(bytes) = Arc::get_mut(&mut bytes) {
        file.read_exact(bytes)?;
    }
    Ok(bytes)
}

impl Package {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let bytes = read_shared(path).map_err(|source| Error::Io {
            path: path.display().to_string(),
            source,
        })?;
        Self::parse(path.display().to_string(), bytes)
    }

    pub fn parse(source: impl Into<Arc<str>>, bytes: Arc<[u8]>) -> Result<Self> {
        let summary = read_summary(&bytes, source.into())?;
        Ok(Self {
            summary,
            bytes,
            children: OnceLock::new(),
        })
    }

    pub fn summary(&self) -> &PackageSummary {
        &self.summary
    }

    /// The exports whose outer is export `outer`, in table order. Finding a
    /// class's function, state or property this way avoids a scan of the whole
    /// export table, which exceeds 10,000 entries in the games' code packages.
    pub fn children(&self, outer: usize) -> impl Iterator<Item = usize> + '_ {
        let children = self.children.get_or_init(|| {
            let mut children = vec![Vec::new(); self.summary.exports.len()];
            for (index, export) in self.summary.exports.iter().enumerate() {
                if let ObjectReference::Export(outer) = export.outer
                    && let Some(children) = children.get_mut(outer)
                    && let Ok(index) = u32::try_from(index)
                {
                    children.push(index);
                }
            }
            children.into_boxed_slice()
        });
        children
            .get(outer)
            .into_iter()
            .flatten()
            .map(|&index| index as usize)
    }

    pub fn export_data(&self, index: usize) -> Option<&[u8]> {
        let export = self.summary.exports.get(index)?;
        let offset = export.serial_offset?;
        self.bytes.get(offset..offset + export.serial_size)
    }

    pub fn export_reader(&self, index: usize) -> Result<ObjectReader<'_>> {
        let export = self
            .summary
            .exports
            .get(index)
            .ok_or_else(|| Error::InvalidExportIndex {
                package: Arc::clone(&self.summary.source),
                index,
                export_count: self.summary.exports.len(),
            })?;
        let offset = export.serial_offset.ok_or_else(|| Error::ExportHasNoData {
            package: Arc::clone(&self.summary.source),
            index,
        })?;
        Ok(ObjectReader::new(
            &self.bytes[offset..offset + export.serial_size],
            &self.summary,
            offset,
        ))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, OnceLock};

    use super::Package;
    use crate::{Export, HeaderHistory, ObjectReference, PackageHeader, PackageSummary};

    #[test]
    fn children_are_the_direct_exports_in_table_order() {
        let export = |outer| Export {
            class: ObjectReference::None,
            super_class: ObjectReference::None,
            outer,
            object_name: 0,
            object_flags: 0,
            serial_size: 0,
            serial_offset: None,
        };
        let package = Package {
            summary: PackageSummary {
                source: Arc::from("test"),
                header: PackageHeader {
                    version: 79,
                    licensee_version: 0,
                    package_flags: 0,
                    name_count: 0,
                    name_offset: 0,
                    export_count: 6,
                    export_offset: 0,
                    import_count: 0,
                    import_offset: 0,
                    history: HeaderHistory::Heritage {
                        count: 0,
                        offset: 0,
                    },
                },
                names: vec![],
                imports: vec![],
                exports: vec![
                    export(ObjectReference::Export(3)),
                    export(ObjectReference::Export(0)),
                    export(ObjectReference::Import(3)),
                    export(ObjectReference::None),
                    export(ObjectReference::Export(3)),
                    // An outer past the table belongs to nothing.
                    export(ObjectReference::Export(99)),
                ],
            },
            bytes: Arc::from([]),
            children: OnceLock::new(),
        };
        let children = |outer| package.children(outer).collect::<Vec<_>>();
        assert_eq!(children(3), [0, 4]);
        assert_eq!(children(0), [1]);
        assert!(children(1).is_empty());
        assert!(children(99).is_empty());
    }
}
