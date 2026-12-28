use std::path::{Path, PathBuf};

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("`{}`: {source}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("`{}` is damaged at byte {offset:#x}: {reason}", path.display())]
    Malformed {
        path: PathBuf,
        offset: u64,
        reason: String,
    },
    #[error("`{}` is not supported at byte {offset:#x}: {reason}", path.display())]
    Unsupported {
        path: PathBuf,
        offset: u64,
        reason: String,
    },
    #[error(
        "`{name}` is missing from `{}`; if the game came on several discs, copy their setup \
         folders into one folder first",
        directory.display()
    )]
    MissingFile { directory: PathBuf, name: String },
    #[error("the installer in `{}` does not contain the game", directory.display())]
    NoGame { directory: PathBuf },
    #[error(
        "`{}` already exists and was not created by an import; move it away first",
        path.display()
    )]
    Occupied { path: PathBuf },
    #[error("the import was cancelled")]
    Cancelled,
}

impl Error {
    pub(crate) fn io(path: &Path) -> impl FnOnce(std::io::Error) -> Self {
        let path = path.to_path_buf();
        move |source| Self::Io { path, source }
    }
}
