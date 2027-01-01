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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::colour::srgb_icc_profile;
    use crate::profile::{FisheyeProjection, OutputPano, SourceLens};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn small_profile() -> TemplateProfile {
        TemplateProfile {
            name: "test-small",
            source: SourceLens {
                width: 64,
                height: 48,
                hfov_deg: 167.358_275_161_193,
                center_x: 32.0,
                center_y: 24.0,
                projection: FisheyeProjection::Equidistant,
            },
            output: OutputPano {
                canvas_width: 128,
                canvas_height: 75,
                hfov_deg: 215.0,
                crop_left: 16,
                crop_right: 112,
                crop_top: 0,
                crop_bottom: 75,
            },
        }
    }

    fn add_entry(out: &mut Vec<u8>, tag: u16, typ: u16, count: u32, value: u32) {
        out.extend_from_slice(&tag.to_le_bytes());
        out.extend_from_slice(&typ.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&value.to_le_bytes());
    }

    /// Write a tiny uncompressed RGB8 TIFF with one ICC tag, enough to exercise
    /// the v0 reader and the whole CPU pipeline without a fixture.
    fn write_tiff(path: &Path, width: u32, height: u32, icc: &[u8]) -> std::io::Result<()> {
        let entries = 11u16;
        let ifd_size = 2usize + entries as usize * 12 + 4;
        let bits_offset = 8 + ifd_size;
        let icc_offset = bits_offset + 6;
        let image_offset = icc_offset + icc.len() + (icc.len() % 2);
        let image_len = width as usize * height as usize * 3;

        let mut b = Vec::new();
        b.extend_from_slice(b"II");
        b.extend_from_slice(&42u16.to_le_bytes());
        b.extend_from_slice(&8u32.to_le_bytes());
        b.extend_from_slice(&entries.to_le_bytes());
        add_entry(&mut b, 256, 4, 1, width);
        add_entry(&mut b, 257, 4, 1, height);
        add_entry(&mut b, 258, 3, 3, bits_offset as u32);
        add_entry(&mut b, 259, 3, 1, 1);
        add_entry(&mut b, 262, 3, 1, 2);
        add_entry(&mut b, 273, 4, 1, image_offset as u32);
        add_entry(&mut b, 277, 3, 1, 3);
        add_entry(&mut b, 278, 4, 1, height);
        add_entry(&mut b, 279, 4, 1, image_len as u32);
        add_entry(&mut b, 284, 3, 1, 1);
        add_entry(&mut b, 34675, 7, icc.len() as u32, icc_offset as u32);
        b.extend_from_slice(&0u32.to_le_bytes());
        for _ in 0..3 {
            b.extend_from_slice(&8u16.to_le_bytes());
        }
        b.extend_from_slice(icc);
        if icc.len() % 2 == 1 {
            b.push(0);
        }
        assert_eq!(b.len(), image_offset);
        for _ in 0..width as usize * height as usize {
            b.extend_from_slice(&[10, 128, 240]);
        }
        fs::write(path, b)
    }

    #[test]
    fn tiff_to_gpano_jpeg_end_to_end() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("gpanor-e2e-{}-{stamp}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let input = dir.join("input.tif");
        let output = dir.join("output.jpg");
        let icc = srgb_icc_profile().unwrap();
        write_tiff(&input, 64, 48, &icc).unwrap();

        let report = process_tiff(
            &input,
            &output,
            &small_profile(),
            ProcessOptions::default(),
        )
        .unwrap();
        assert_eq!((report.width, report.height), (96, 75));
        assert_eq!(report.backend, "cpu-bilinear");
        let bytes = fs::read(&output).unwrap();
        assert_eq!(&bytes[..2], &[0xFF, 0xD8]);
        let xmp_prefix = b"http://ns.adobe.com/xap/1.0/";
        assert!(bytes.windows(xmp_prefix.len()).any(|w| w == xmp_prefix));
        let field = b"GPano:ProjectionType=";
        assert!(bytes.windows(field.len()).any(|w| w == field));
        let _ = fs::remove_dir_all(&dir);
    }
}
