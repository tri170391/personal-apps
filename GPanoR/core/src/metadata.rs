//! Read source metadata that is not handled by the TIFF pixel decoder. XMP
//! and IPTC are preserved as raw blocks; their semantic processing happens
//! when the output JPEG metadata is assembled.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use exifkit::container::{blocks_from, xmp_from, BlockKind};

use crate::error::{CoreError, Result};

#[derive(Debug, Clone, Default)]
pub struct SourceMetadata {
    pub xmp: Option<Vec<u8>>,
    pub iptc: Option<Vec<u8>>,
    pub warnings: Vec<String>,
}

/// Read the source XMP packet and IPTC-NAA block without loading the image
/// raster. Malformed metadata is reported as a warning and omitted; failure
/// to open the file itself is an error.
pub fn read_source_metadata(path: &Path) -> Result<SourceMetadata> {
    let mut warnings = Vec::new();
    let file = File::open(path).map_err(|error| CoreError::Path {
        path: path.to_path_buf(),
        message: error.to_string(),
    })?;
    let xmp = match xmp_from(file) {
        Ok(xmp) => xmp,
        Err(error) => {
            warnings.push(format!("source XMP could not be read: {error}"));
            None
        }
    };

    let iptc = match blocks_from(File::open(path).map_err(|error| CoreError::Path {
        path: path.to_path_buf(),
        message: error.to_string(),
    })?) {
        Ok(blocks) => read_iptc_block(path, &blocks, &mut warnings)?,
        Err(error) => {
            warnings.push(format!("source metadata blocks could not be listed: {error}"));
            None
        }
    };
    if let Some(block) = iptc.as_ref() {
        if block.is_empty() {
            warnings.push("source IPTC block is empty; omitted".into());
        }
    }
    let iptc = iptc.filter(|block| !block.is_empty());
    Ok(SourceMetadata { xmp, iptc, warnings })
}

fn read_iptc_block(
    path: &Path,
    blocks: &[exifkit::container::Block],
    warnings: &mut Vec<String>,
) -> Result<Option<Vec<u8>>> {
    let mut candidates = blocks.iter().filter(|block| block.kind == BlockKind::Iptc);
    let Some(block) = candidates.next() else {
        return Ok(None);
    };
    if candidates.next().is_some() {
        warnings.push("source has multiple IPTC blocks; using the first".into());
    }
    let len = usize::try_from(block.range.end.saturating_sub(block.range.start))
        .map_err(|_| CoreError::Metadata("IPTC block is too large".into()))?;
    let mut file = File::open(path).map_err(|error| CoreError::Path {
        path: path.to_path_buf(),
        message: error.to_string(),
    })?;
    file.seek(SeekFrom::Start(block.range.start))
        .map_err(|error| CoreError::Path {
            path: path.to_path_buf(),
            message: error.to_string(),
        })?;
    let mut bytes = vec![0u8; len];
    file.read_exact(&mut bytes).map_err(|error| CoreError::Path {
        path: path.to_path_buf(),
        message: error.to_string(),
    })?;
    Ok(Some(bytes))
}
