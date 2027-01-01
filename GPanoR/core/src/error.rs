use std::path::PathBuf;

/// Errors surfaced by the portable GPanoR core.
#[derive(Debug, thiserror::Error)]
pub enum CoreError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("TIFF decode error: {0}")]
    Tiff(String),
    #[error("colour error: {0}")]
    Colour(String),
    #[error("JPEG encode error: {0}")]
    Jpeg(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("manifest error: {0}")]
    Manifest(String),
    #[error("metadata error: {0}")]
    Metadata(String),
    #[error("GPU error: {0}")]
    Gpu(String),
    #[error("cancelled")]
    Cancelled,
    #[error("source dimensions {width}x{height} do not match the profile ({expected_width}x{expected_height})")]
    DimensionMismatch {
        width: u32,
        height: u32,
        expected_width: u32,
        expected_height: u32,
    },
    #[error("cannot read {path}: {message}")]
    Path { path: PathBuf, message: String },
}

pub type Result<T> = std::result::Result<T, CoreError>;
