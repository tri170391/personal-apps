//! End-to-end CPU pipeline for one TIFF. This is the first working slice: fixed
//! template geometry, ICC-managed sRGB, no exposure/tone, GPano JPEG output.

use std::fs;
use std::path::{Path, PathBuf};

use crate::colour::{linearize_source, srgb_icc_profile};
use crate::error::{CoreError, Result};
use crate::jpeg::encode_jpeg_gpano;
use crate::profile::TemplateProfile;
use crate::render::render_cpu_bilinear;
use crate::tiff_source::decode_tiff;
use crate::xmp::gpano_xmp;

/// Processing options for the CPU bootstrap path.
#[derive(Debug, Clone, Copy)]
pub struct ProcessOptions {
    pub quality: f32,
    pub overwrite: bool,
}

impl Default for ProcessOptions {
    fn default() -> Self {
        Self {
            quality: 95.0,
            overwrite: false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ProcessReport {
    pub output: PathBuf,
    pub width: u32,
    pub height: u32,
    pub backend: &'static str,
    pub bytes: usize,
}

/// Decode one TIFF and write the GPano JPEG atomically. The core currently
/// requires an embedded ICC profile; untagged input is an error, not sRGB.
pub fn process_tiff(
    input: &Path,
    output: &Path,
    profile: &TemplateProfile,
    options: ProcessOptions,
) -> Result<ProcessReport> {
    if output.exists() && !options.overwrite {
        return Err(CoreError::InvalidInput(format!(
            "output already exists (overwrite disabled): {}",
            output.display()
        )));
    }
    let decoded = decode_tiff(input)?;
    if decoded.width != profile.source.width || decoded.height != profile.source.height {
        return Err(CoreError::DimensionMismatch {
            width: decoded.width,
            height: decoded.height,
            expected_width: profile.source.width,
            expected_height: profile.source.height,
        });
    }
    let icc = decoded.icc.ok_or_else(|| {
        CoreError::InvalidInput("TIFF has no embedded ICC profile; v0 requires one".into())
    })?;
    let linear = linearize_source(decoded.width, decoded.height, &decoded.rgb16, &icc)?;
    let rendered = render_cpu_bilinear(profile, &linear)?;
    let xmp = gpano_xmp(&profile.gpano_fields());
    let srgb_icc = srgb_icc_profile()?;
    let jpeg = encode_jpeg_gpano(&rendered, &srgb_icc, &xmp, options.quality)?;
    atomic_write(output, &jpeg)?;
    Ok(ProcessReport {
        output: output.to_path_buf(),
        width: rendered.width,
        height: rendered.height,
        backend: "cpu-bilinear",
        bytes: jpeg.len(),
    })
}

fn atomic_write(output: &Path, bytes: &[u8]) -> Result<()> {
    let name = output
        .file_name()
        .ok_or_else(|| CoreError::InvalidInput("output path has no file name".into()))?
        .to_string_lossy();
    let tmp = output.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
    fs::write(&tmp, bytes).map_err(|e| CoreError::Path {
        path: tmp.clone(),
        message: e.to_string(),
    })?;
    if let Err(e) = fs::rename(&tmp, output) {
        let _ = fs::remove_file(&tmp);
        return Err(CoreError::Path {
            path: output.to_path_buf(),
            message: e.to_string(),
        });
    }
    Ok(())
}
