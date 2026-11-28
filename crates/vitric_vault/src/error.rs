use std::path::PathBuf;

use crate::path::VaultPath;

#[derive(Debug, thiserror::Error)]
pub enum VaultError {
    #[error("{0} is not a folder")]
    NotAFolder(PathBuf),
    #[error("invalid vault path {0:?}")]
    InvalidPath(String),
    #[error("invalid name: {0}")]
    InvalidName(&'static str),
    #[error("{0} already exists")]
    AlreadyExists(VaultPath),
    #[error("{0} does not exist")]
    NotFound(VaultPath),
    #[error("{0} is not valid UTF-8 text")]
    NotUtf8(VaultPath),
    #[error("{path} is too large ({size} bytes, the limit is {limit} bytes)")]
    TooLarge {
        path: VaultPath,
        size: u64,
        limit: u64,
    },
    #[error("{}: {source}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("the file watcher failed: {0}")]
    Watch(#[from] notify::Error),
    #[error("{}: bad recovery metadata: {source}", path.display())]
    RecoveryMetadata {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
}

impl VaultError {
    pub(crate) fn io(path: impl Into<PathBuf>) -> impl FnOnce(std::io::Error) -> VaultError {
        let path = path.into();
        move |source| VaultError::Io { path, source }
    }
}
