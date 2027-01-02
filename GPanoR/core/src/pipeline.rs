//! End-to-end pipeline for one TIFF: fixed template geometry, ICC-managed
//! sRGB, no exposure/tone, GPU-default/CPU-fallback remap, GPano JPEG output.

use std::cell::Cell;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::colour::{build_source_colour_lut, linearize_source, srgb_icc_profile};
use crate::error::{CoreError, Result};
use crate::input::SourceInput;
use crate::gpu::{render_gpu_ewa_with_progress, GPU_BACKEND_NAME};
use crate::jpeg::{encode_jpeg_with_metadata, JpegMetadata};
use crate::metadata::{encode_exif_for_output, read_source_metadata_source, SourceMetadata};
use crate::profile::TemplateProfile;
use crate::render::{render_cpu_ewa_with_progress, RenderBackend};
use crate::tiff_source::decode_tiff_source;
use crate::xmp::output_xmp;

/// Processing options for the CPU bootstrap path.
#[derive(Debug, Clone, Copy)]
pub struct ProcessOptions {
    pub quality: f32,
    pub overwrite: bool,
    pub backend: RenderBackend,
}

impl Default for ProcessOptions {
    fn default() -> Self {
        Self {
            quality: 95.0,
            overwrite: false,
            backend: RenderBackend::Auto,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ProcessReport {
    pub output: PathBuf,
    pub width: u32,
    pub height: u32,
    pub backend: &'static str,
    pub fallback_reason: Option<String>,
    pub bytes: usize,
    pub warnings: Vec<String>,
}

/// Decode one TIFF and write the GPano JPEG atomically. The core currently
/// requires an embedded ICC profile; untagged input is an error, not sRGB.
pub fn process_tiff(
    input: &Path,
    output: &Path,
    profile: &TemplateProfile,
    options: ProcessOptions,
) -> Result<ProcessReport> {
    process_tiff_with_cancel(input, output, profile, options, None)
}

/// Process one TIFF with an optional in-flight cancellation flag. Cancellation
/// is checked between major phases and inside the CPU EWA row loop; the GPU
/// dispatch itself is not preemptible.
pub fn process_tiff_with_cancel(
    input: &Path,
    output: &Path,
    profile: &TemplateProfile,
    options: ProcessOptions,
    cancel: Option<&AtomicBool>,
) -> Result<ProcessReport> {
    process_tiff_with_progress(input, output, profile, options, cancel, None)
}

/// Process one TIFF with cancellation and clamped, monotonic 0..1 progress callbacks.
pub fn process_tiff_with_progress(
    input: &Path,
    output: &Path,
    profile: &TemplateProfile,
    options: ProcessOptions,
    cancel: Option<&AtomicBool>,
    progress: Option<&dyn Fn(f32)>,
) -> Result<ProcessReport> {
    process_tiff_source_with_progress(&SourceInput::from(input), output, profile, options, cancel, progress)
}

/// Process one TIFF from a path or an already-open descriptor.
pub fn process_tiff_source_with_progress(
    input: &SourceInput,
    output: &Path,
    profile: &TemplateProfile,
    options: ProcessOptions,
    cancel: Option<&AtomicBool>,
    progress: Option<&dyn Fn(f32)>,
) -> Result<ProcessReport> {
    let cancelled = || cancel.is_some_and(|flag| flag.load(Ordering::Relaxed));
    let last_progress = Cell::new(0.0f32);
    let report = |fraction: f32| {
        if let Some(callback) = progress {
            let clamped = fraction.clamp(0.0, 1.0);
            if clamped > last_progress.get() + 0.001 {
                last_progress.set(clamped);
                callback(clamped);
            }
        }
    };
    report(0.0);
    if cancelled() {
        return Err(CoreError::Cancelled);
    }
    if output.exists() && !options.overwrite {
        return Err(CoreError::InvalidInput(format!(
            "output already exists (overwrite disabled): {}",
            output.display()
        )));
    }
    let decoded = decode_tiff_source(input)?;
    report(0.16);
    if cancelled() {
        return Err(CoreError::Cancelled);
    }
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
    let SourceMetadata {
        xmp,
        iptc,
        exif,
        warnings: mut warnings,
    } = read_source_metadata_source(input)?;
    report(0.20);
    if cancelled() {
        return Err(CoreError::Cancelled);
    }
    let (rendered, backend, fallback_reason) = match options.backend {
        RenderBackend::Cpu => {
            let linear = linearize_source(decoded.width, decoded.height, &decoded.rgb16, &icc)?;
            report(0.28);
            if cancelled() {
                return Err(CoreError::Cancelled);
            }
            let render_report = |fraction: f32| report(0.28 + 0.57 * fraction);
            let rendered = render_cpu_ewa_with_progress(
                profile,
                &linear,
                cancel,
                Some(&render_report),
            )?;
            report(0.85);
            (rendered, "cpu-ewa", None)
        }
        RenderBackend::Gpu => {
            let lut = build_source_colour_lut(&icc)?;
            report(0.26);
            if cancelled() {
                return Err(CoreError::Cancelled);
            }
            let render_report = |fraction: f32| report(0.26 + 0.59 * fraction);
            let rendered = render_gpu_ewa_with_progress(
                profile,
                &decoded.rgb16,
                &lut,
                Some(&render_report),
            )
            .map_err(|error| CoreError::Gpu(error.to_string()))?;
            report(0.85);
            (rendered, GPU_BACKEND_NAME, None)
        }
        RenderBackend::Auto => {
            let lut = build_source_colour_lut(&icc)?;
            report(0.26);
            if cancelled() {
                return Err(CoreError::Cancelled);
            }
            let gpu_report = |fraction: f32| report(0.26 + 0.59 * fraction);
            match render_gpu_ewa_with_progress(
                profile,
                &decoded.rgb16,
                &lut,
                Some(&gpu_report),
            ) {
                Ok(rendered) => {
                    if cancelled() {
                        return Err(CoreError::Cancelled);
                    }
                    report(0.85);
                    (rendered, GPU_BACKEND_NAME, None)
                }
                Err(error) => {
                    let linear =
                        linearize_source(decoded.width, decoded.height, &decoded.rgb16, &icc)?;
                    report(0.28);
                    if cancelled() {
                        return Err(CoreError::Cancelled);
                    }
                    let cpu_report = |fraction: f32| report(0.28 + 0.57 * fraction);
                    let rendered =
                        render_cpu_ewa_with_progress(profile, &linear, cancel, Some(&cpu_report))?;
                    report(0.85);
                    (rendered, "cpu-ewa", Some(error.to_string()))
                }
            }
        }
    };
    report(0.86);
    if cancelled() {
        return Err(CoreError::Cancelled);
    }
    let xmp = output_xmp(xmp.as_deref(), &profile.gpano_fields());
    warnings.extend(xmp.warnings);
    let exif = exif.and_then(|exif| {
        encode_exif_for_output(
            exif,
            profile.cropped_width(),
            profile.cropped_height(),
            &mut warnings,
        )
    });
    let srgb_icc = srgb_icc_profile()?;
    report(0.90);
    let jpeg = encode_jpeg_with_metadata(
        &rendered,
        &srgb_icc,
        &xmp.packet,
        JpegMetadata {
            exif: exif.as_deref(),
            iptc: iptc.as_deref(),
        },
        options.quality,
    )?;
    report(0.99);
    if cancelled() {
        return Err(CoreError::Cancelled);
    }
    atomic_write(output, &jpeg)?;
    report(1.0);
    Ok(ProcessReport {
        output: output.to_path_buf(),
        width: rendered.width,
        height: rendered.height,
        backend,
        fallback_reason,
        bytes: jpeg.len(),
        warnings,
    })
}

pub(crate) fn atomic_write(output: &Path, bytes: &[u8]) -> Result<()> {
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

    fn write_tiff_with_metadata(
        path: &Path,
        icc: &[u8],
        xmp: &[u8],
        iptc: &[u8],
    ) -> std::io::Result<()> {
        const WIDTH: u32 = 64;
        const HEIGHT: u32 = 48;
        let image_len = (WIDTH * HEIGHT * 3) as usize;
        let mut entries: Vec<(u16, u16, Vec<u8>)> = vec![
            (256, 4, WIDTH.to_le_bytes().to_vec()),
            (257, 4, HEIGHT.to_le_bytes().to_vec()),
            (258, 3, vec![8, 0, 8, 0, 8, 0]),
            (259, 3, 1u16.to_le_bytes().to_vec()),
            (262, 3, 2u16.to_le_bytes().to_vec()),
            (270, 2, b"source description\0".to_vec()),
            (271, 2, b"Fujifilm\0".to_vec()),
            (272, 2, b"GFX 50S\0".to_vec()),
            (273, 4, 0u32.to_le_bytes().to_vec()),
            (274, 3, 3u16.to_le_bytes().to_vec()),
            (277, 3, 3u16.to_le_bytes().to_vec()),
            (278, 4, HEIGHT.to_le_bytes().to_vec()),
            (279, 4, (image_len as u32).to_le_bytes().to_vec()),
            (284, 3, 1u16.to_le_bytes().to_vec()),
            (700, 1, xmp.to_vec()),
            (33723, 7, iptc.to_vec()),
            (34675, 7, icc.to_vec()),
        ];
        let entry_count = entries.len();
        let ifd_size = 2 + entry_count * 12 + 4;
        let mut next = (8 + ifd_size) as u32;
        let mut offsets: Vec<Option<u32>> = vec![None; entry_count];
        for (index, (_, _, data)) in entries.iter().enumerate() {
            if data.len() > 4 {
                if next % 2 == 1 {
                    next += 1;
                }
                offsets[index] = Some(next);
                next += data.len() as u32;
            }
        }
        if next % 2 == 1 {
            next += 1;
        }
        let image_offset = next;
        for (tag, _, data) in &mut entries {
            if *tag == 273 {
                *data = image_offset.to_le_bytes().to_vec();
            }
        }

        let mut b = Vec::new();
        b.extend_from_slice(b"II");
        b.extend_from_slice(&42u16.to_le_bytes());
        b.extend_from_slice(&8u32.to_le_bytes());
        b.extend_from_slice(&(entry_count as u16).to_le_bytes());
        for (index, (tag, typ, data)) in entries.iter().enumerate() {
            let count = match *typ {
                3 => data.len() / 2,
                4 => data.len() / 4,
                _ => data.len(),
            };
            b.extend_from_slice(&tag.to_le_bytes());
            b.extend_from_slice(&typ.to_le_bytes());
            b.extend_from_slice(&(count as u32).to_le_bytes());
            if let Some(offset) = offsets[index] {
                b.extend_from_slice(&offset.to_le_bytes());
            } else {
                let mut inline = [0u8; 4];
                inline[..data.len()].copy_from_slice(data);
                b.extend_from_slice(&inline);
            }
        }
        b.extend_from_slice(&0u32.to_le_bytes());
        let mut position = b.len() as u32;
        for (index, (_, _, data)) in entries.iter().enumerate() {
            if offsets[index].is_some() {
                if position % 2 == 1 {
                    b.push(0);
                    position += 1;
                }
                assert_eq!(position, offsets[index].unwrap());
                b.extend_from_slice(data);
                position += data.len() as u32;
            }
        }
        if position % 2 == 1 {
            b.push(0);
            position += 1;
        }
        assert_eq!(position, image_offset);
        for _ in 0..(WIDTH * HEIGHT) {
            b.extend_from_slice(&[10, 128, 240]);
        }
        fs::write(path, b)
    }

    /// Same synthetic TIFF as `write_tiff`, but with RGB16 samples. The RGB16
    /// values are exactly 257 times the RGB8 values, so the two pipelines must
    /// produce identical JPEG bytes.
    fn write_tiff_16(path: &Path, width: u32, height: u32, icc: &[u8]) -> std::io::Result<()> {
        let entries = 11u16;
        let ifd_size = 2usize + entries as usize * 12 + 4;
        let bits_offset = 8 + ifd_size;
        let icc_offset = bits_offset + 6;
        let image_offset = icc_offset + icc.len() + (icc.len() % 2);
        let image_len = width as usize * height as usize * 3 * 2;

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
            b.extend_from_slice(&16u16.to_le_bytes());
        }
        b.extend_from_slice(icc);
        if icc.len() % 2 == 1 {
            b.push(0);
        }
        assert_eq!(b.len(), image_offset);
        for _ in 0..width as usize * height as usize {
            for value in [10u16, 128, 240] {
                b.extend_from_slice(&(value * 257).to_le_bytes());
            }
        }
        fs::write(path, b)
    }

    fn contains(haystack: &[u8], needle: &[u8]) -> bool {
        haystack.windows(needle.len()).any(|window| window == needle)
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
            ProcessOptions {
                backend: RenderBackend::Cpu,
                ..ProcessOptions::default()
            },
        )
        .unwrap();
        assert_eq!((report.width, report.height), (96, 75));
        assert_eq!(report.backend, "cpu-ewa");
        let bytes = fs::read(&output).unwrap();
        assert_eq!(&bytes[..2], &[0xFF, 0xD8]);
        let xmp_prefix = b"http://ns.adobe.com/xap/1.0/";
        assert!(bytes.windows(xmp_prefix.len()).any(|w| w == xmp_prefix));
        let field = b"GPano:ProjectionType=";
        assert!(bytes.windows(field.len()).any(|w| w == field));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rgb16_tiff_matches_rgb8_pipeline_output() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("gpanor-rgb16-{}-{stamp}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let icc = srgb_icc_profile().unwrap();
        let input8 = dir.join("input8.tif");
        let input16 = dir.join("input16.tif");
        let output8 = dir.join("output8.jpg");
        let output16 = dir.join("output16.jpg");
        write_tiff(&input8, 64, 48, &icc).unwrap();
        write_tiff_16(&input16, 64, 48, &icc).unwrap();
        let options = ProcessOptions {
            backend: RenderBackend::Cpu,
            ..ProcessOptions::default()
        };
        let report8 = process_tiff(&input8, &output8, &small_profile(), options).unwrap();
        let report16 = process_tiff(&input16, &output16, &small_profile(), options).unwrap();
        assert_eq!((report8.width, report8.height), (96, 75));
        assert_eq!((report16.width, report16.height), (96, 75));
        assert_eq!(fs::read(&output8).unwrap(), fs::read(&output16).unwrap());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn transfers_source_xmp_and_iptc_and_replaces_stale_gpano() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "gpanor-metadata-{}-{stamp}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        let input = dir.join("input.tif");
        let output = dir.join("output.jpg");
        let icc = srgb_icc_profile().unwrap();
        let source_xmp = concat!(
            "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">",
            "<rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">",
            "<rdf:Description rdf:about=\"\" ",
            "xmlns:GPano=\"http://ns.google.com/photos/1.0/panorama/\" ",
            "xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\" ",
            "xmlns:dc=\"http://purl.org/dc/elements/1.1/\" ",
            "GPano:ProjectionType=\"stale\" xmp:CreatorTool=\"SourceTool\" ",
            "dc:format=\"image/tiff\"/>",
            "</rdf:RDF></x:xmpmeta>"
        );
        let iptc = b"\x1c\x02\x05\x00\x05Title";
        write_tiff_with_metadata(&input, &icc, source_xmp.as_bytes(), iptc).unwrap();

        let report = process_tiff(
            &input,
            &output,
            &small_profile(),
            ProcessOptions {
                backend: RenderBackend::Cpu,
                ..ProcessOptions::default()
            },
        )
        .unwrap();
        assert!(report.warnings.is_empty(), "{:?}", report.warnings);
        let bytes = fs::read(&output).unwrap();
        assert!(contains(&bytes, b"Photoshop 3.0\0"));
        assert!(contains(&bytes, iptc));
        let xmp_bytes = exifkit::container::xmp(&bytes).unwrap().unwrap();
        let xmp_text = std::str::from_utf8(&xmp_bytes).unwrap();
        let meta = xmpkit::XmpMeta::parse(xmp_text).unwrap();
        assert_eq!(
            meta.get_property(crate::xmp::GPANO_NAMESPACE, "ProjectionType")
                .unwrap().as_str(),
            Some("equirectangular")
        );
        assert_eq!(
            meta.get_property(xmpkit::ns::XMP, "CreatorTool")
                .unwrap().as_str(),
            Some("SourceTool")
        );
        assert_eq!(
            meta.get_property(xmpkit::ns::DC, "format")
                .unwrap().as_str(),
            Some("image/jpeg")
        );
        assert!(!xmp_text.contains("stale"));
        let output_exif = exifkit::ExifReader::new().read(&bytes).unwrap().0;
        assert_eq!(
            output_exif.get(exifkit::tag::MAKE).unwrap().as_deref(),
            Some("Fujifilm")
        );
        assert_eq!(
            output_exif.get(exifkit::tag::MODEL).unwrap().as_deref(),
            Some("GFX 50S")
        );
        assert_eq!(
            output_exif
                .get(exifkit::tag::IMAGE_DESCRIPTION)
                .unwrap()
                .as_deref(),
            Some("source description")
        );
        assert_eq!(
            output_exif.get(exifkit::tag::ORIENTATION).unwrap(),
            Some(exifkit::tag::Orientation::Normal)
        );
        assert_eq!(
            output_exif.get(exifkit::tag::COLOR_SPACE).unwrap(),
            Some(exifkit::tag::ColorSpace::Srgb)
        );
        assert_eq!(
            output_exif.get(exifkit::tag::Y_CB_CR_POSITIONING).unwrap(),
            Some(exifkit::tag::YCbCrPositioning::Centered)
        );
        assert_eq!(
            output_exif.get(exifkit::tag::COMPONENTS_CONFIGURATION).unwrap(),
            Some(exifkit::value::ComponentsConfiguration([
                exifkit::tag::ColorComponent::Y,
                exifkit::tag::ColorComponent::Cb,
                exifkit::tag::ColorComponent::Cr,
                exifkit::tag::ColorComponent::Absent,
            ]))
        );
        assert_eq!(
            output_exif.get(exifkit::tag::FLASHPIX_VERSION).unwrap(),
            Some(*b"0100")
        );
        assert_eq!(
            output_exif
                .get(exifkit::tag::PIXEL_X_DIMENSION)
                .unwrap(),
            Some(96)
        );
        assert_eq!(
            output_exif
                .get(exifkit::tag::PIXEL_Y_DIMENSION)
                .unwrap(),
            Some(75)
        );
        assert!(output_exif
            .entry(exifkit::tag::Tag::IMAGE_WIDTH)
            .is_none());
        assert!(output_exif
            .entry(exifkit::tag::Tag::STRIP_OFFSETS)
            .is_none());
        let _ = fs::remove_dir_all(&dir);
    }
}
