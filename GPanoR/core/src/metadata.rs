//! Read source metadata that is not handled by the TIFF pixel decoder. XMP
//! and IPTC are preserved as raw blocks; Exif is filtered and rewritten for the
//! output raster. Semantic processing happens when the output JPEG metadata is
//! assembled.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use exifkit::container::{blocks_from, xmp_from, BlockKind};
use exifkit::tag::{
    self, Category, ColorComponent, ColorSpace, Orientation, Tag, YCbCrPositioning,
};
use exifkit::{Exif, ExifReader, ExifWriter};
use exifkit::value::ComponentsConfiguration;

use crate::error::{CoreError, Result};

#[derive(Debug, Clone, Default)]
pub struct SourceMetadata {
    pub xmp: Option<Vec<u8>>,
    pub iptc: Option<Vec<u8>>,
    pub exif: Option<Exif>,
    pub warnings: Vec<String>,
}

/// Read the source XMP packet, IPTC-NAA block and Exif without loading the
/// image raster. Malformed metadata is reported as a warning and omitted;
/// failure to open the file itself is an error.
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
    let exif = match ExifReader::new().read_from(File::open(path).map_err(|error| {
        CoreError::Path {
            path: path.to_path_buf(),
            message: error.to_string(),
        }
    })?) {
        Ok((exif, _diagnostics)) => Some(exif),
        Err(error) => {
            warnings.push(format!("source EXIF could not be read: {error}"));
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
    Ok(SourceMetadata {
        xmp,
        iptc,
        exif,
        warnings,
    })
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

/// Prepare the source Exif for the output JPEG. TIFF storage tags, embedded
/// metadata blocks (handled separately) and old previews are removed; the
/// orientation, pixel dimensions and colour space are set for the cropped sRGB
/// output. If the model cannot be encoded as-is, a retry drops the MakerNote.
pub fn encode_exif_for_output(
    mut exif: Exif,
    width: u32,
    height: u32,
    warnings: &mut Vec<String>,
) -> Option<Vec<u8>> {
    const MAX_EXIF_BLOCK_BYTES: usize = 65_533 - 6;
    let _ = exif.remove_previews();
    exif.retain(|_, entry| {
        !matches!(
            entry.tag().category(),
            Some(Category::Layout) | Some(Category::Embedded)
        )
    });
    let data_references: Vec<Tag> = exif
        .entries()
        .map(|(_, entry)| entry.tag())
        .filter(|tag| tag.is_data_reference())
        .collect();
    for tag in data_references {
        exif.remove(tag);
    }
    exif.remove(Tag::INTER_COLOR_PROFILE);
    if let Err(error) = exif.set(tag::ORIENTATION, Orientation::Normal) {
        warnings.push(format!("source EXIF orientation could not be updated: {error}"));
        return None;
    }
    if let Err(error) = exif.set(tag::PIXEL_X_DIMENSION, width) {
        warnings.push(format!("source EXIF width could not be updated: {error}"));
        return None;
    }
    if let Err(error) = exif.set(tag::PIXEL_Y_DIMENSION, height) {
        warnings.push(format!("source EXIF height could not be updated: {error}"));
        return None;
    }
    if let Err(error) = exif.set(tag::COLOR_SPACE, ColorSpace::Srgb) {
        warnings.push(format!("source EXIF colour space could not be updated: {error}"));
        return None;
    }
    if let Err(error) = exif.set(tag::Y_CB_CR_POSITIONING, YCbCrPositioning::Centered) {
        warnings.push(format!("JPEG EXIF YCbCrPositioning could not be set: {error}"));
    }
    if let Err(error) = exif.set(
        tag::COMPONENTS_CONFIGURATION,
        ComponentsConfiguration([
            ColorComponent::Y,
            ColorComponent::Cb,
            ColorComponent::Cr,
            ColorComponent::Absent,
        ]),
    ) {
        warnings.push(format!("JPEG EXIF ComponentsConfiguration could not be set: {error}"));
    }
    if let Err(error) = exif.set(tag::FLASHPIX_VERSION, *b"0100") {
        warnings.push(format!("JPEG EXIF FlashpixVersion could not be set: {error}"));
    }
    exif.remove_unwritable();

    let fits = |bytes: &[u8]| bytes.len() <= MAX_EXIF_BLOCK_BYTES;
    match ExifWriter::new().encode(&exif) {
        Ok(bytes) if fits(&bytes) => Some(bytes),
        Ok(_) => {
            warnings.push("source EXIF exceeds one JPEG APP1 segment; EXIF omitted".into());
            None
        }
        Err(first_error) => {
            let removed_maker_note = exif.remove(Tag::MAKER_NOTE).is_some();
            exif.remove_unwritable();
            if !removed_maker_note {
                warnings.push(format!(
                    "source EXIF could not be encoded ({first_error}); EXIF omitted"
                ));
                return None;
            }
            warnings.push(format!(
                "source EXIF could not be encoded with its MakerNote ({first_error}); MakerNote omitted"
            ));
            match ExifWriter::new().encode(&exif) {
                Ok(bytes) if fits(&bytes) => Some(bytes),
                Ok(_) => {
                    warnings.push(
                        "source EXIF exceeds one JPEG APP1 segment after dropping MakerNote; EXIF omitted"
                            .into(),
                    );
                    None
                }
                Err(error) => {
                    warnings.push(format!(
                        "source EXIF could not be encoded after dropping MakerNote ({error}); EXIF omitted"
                    ));
                    None
                }
            }
        }
    }
}
