//! Input sources for the pipeline.
//!
//! A source is either a filesystem path or an already-open descriptor supplied by the
//! Android shell. Descriptor sources exist because Android's scoped storage can deny
//! reopening a SAF document through `/proc/self/fd/N`, even while the app owns the
//! descriptor. The core duplicates the descriptor for each read and seeks to the start.

use std::fs::File;
use std::io::{Seek, SeekFrom};
use std::path::{Path, PathBuf};

#[cfg(unix)]
use std::os::fd::BorrowedFd;

use crate::error::{CoreError, Result};

/// One batch input: a path, or an Android-owned file descriptor plus a label path.
#[derive(Debug, Clone)]
pub enum SourceInput {
    Path(PathBuf),
    /// `fd` must stay open for every read of this source. `label` supplies the
    /// output basename and error context; it need not exist on disk.
    Fd { fd: i32, label: PathBuf },
}

impl SourceInput {
    pub fn from_path(path: impl Into<PathBuf>) -> Self {
        Self::Path(path.into())
    }

    /// Use an existing file descriptor. The caller retains ownership and must keep
    /// it open for the lifetime of the source.
    pub fn from_fd(fd: i32, label: impl Into<PathBuf>) -> Self {
        Self::Fd { fd, label: label.into() }
    }

    /// Stable path used for the output basename, manifest and error messages.
    pub fn label(&self) -> &Path {
        match self {
            Self::Path(path) => path,
            Self::Fd { label, .. } => label,
        }
    }

    /// Duplicate the descriptor and seek it to the start. Every call returns a fresh
    /// reader so the pipeline and metadata readers do not share a file offset.
    pub fn open(&self) -> Result<File> {
        match self {
            Self::Path(path) => File::open(path).map_err(|error| CoreError::Path {
                path: path.clone(),
                message: error.to_string(),
            }),
            Self::Fd { fd, label } => {
                open_descriptor(*fd, label)
            }
        }
    }
}

impl From<PathBuf> for SourceInput {
    fn from(path: PathBuf) -> Self {
        Self::Path(path)
    }
}

impl From<&Path> for SourceInput {
    fn from(path: &Path) -> Self {
        Self::Path(path.to_path_buf())
    }
}

#[cfg(unix)]
fn open_descriptor(fd: i32, label: &Path) -> Result<File> {
    // SAFETY: the Android caller keeps the descriptor open for the batch lifetime.
    let borrowed = unsafe { BorrowedFd::borrow_raw(fd) };
    let owned = borrowed.try_clone_to_owned().map_err(|error| CoreError::Path {
        path: label.to_path_buf(),
        message: format!("could not duplicate input descriptor: {error}"),
    })?;
    let mut file = File::from(owned);
    file.seek(SeekFrom::Start(0)).map_err(|error| CoreError::Path {
        path: label.to_path_buf(),
        message: format!("could not seek input descriptor: {error}"),
    })?;
    Ok(file)
}

#[cfg(not(unix))]
fn open_descriptor(_fd: i32, label: &Path) -> Result<File> {
    Err(CoreError::Path {
        path: label.to_path_buf(),
        message: "file-descriptor input is only supported on Unix".into(),
    })
}
