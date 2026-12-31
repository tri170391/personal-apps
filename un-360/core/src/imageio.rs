//! JPEG decode/encode wrappers and the sRGB linear-light working-space
//! conversion used by the preview and export paths.

use thiserror::Error;

use crate::colour::{rgb8_to_linear_srgb, rgb8_to_srgb8, srgb_profile_icc, ColourError};
use crate::gpano::PanoGeometry;
use crate::jpeg::{probe_jpeg, JpegError};
use crate::metadata::{rewrite_jpeg_metadata, MetadataError};
use crate::resample::{render_ewa_with_progress, ResampleError};
use crate::view::View;
use crate::LinearImage;

#[derive(Debug, Error)]
pub enum ImageError {
    #[error("JPEG decode failed: {0}")]
    Decode(String),
    #[error("JPEG encode failed: {0}")]
    Encode(String),
    #[error("unsupported decoded pixel format")]
    UnsupportedPixelFormat,
    #[error("unsupported EXIF orientation {0}")]
    UnsupportedOrientation(u16),
    #[error("decoded image is {actual_w}x{actual_h}, expected {expected_w}x{expected_h}")]
    DimensionMismatch {
        actual_w: u32,
        actual_h: u32,
        expected_w: u32,
        expected_h: u32,
    },
    #[error("image dimension exceeds the JPEG encoder limit")]
    DimensionTooLarge,
    #[error("preview maximum edge must be greater than zero")]
    InvalidPreviewMaxEdge,
    #[error("export cancelled")]
    Cancelled,
    #[error(transparent)]
    Resample(#[from] ResampleError),
    #[error(transparent)]
    Jpeg(#[from] JpegError),
    #[error(transparent)]
    Colour(#[from] ColourError),
    #[error(transparent)]
    Metadata(#[from] MetadataError),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedImage {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
}

/// Decode an 8-bit JPEG and apply EXIF Orientation so the result is upright.
pub fn decode_upright_jpeg(bytes: &[u8], orientation: u16) -> Result<DecodedImage, ImageError> {
    let (width, height, rgb) = decode_jpeg_rgb(bytes)?;
    apply_orientation(DecodedImage { width, height, rgb }, orientation)
}

fn decode_jpeg_rgb(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), ImageError> {
    let decoded = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut decoder = mozjpeg::Decompress::new_mem(bytes).map_err(|e| e.to_string())?;
        decoder.dct_method(mozjpeg::DctMethod::IntegerSlow);
        let mut started = decoder.rgb().map_err(|e| e.to_string())?;
        let width = started.width() as u32;
        let height = started.height() as u32;
        let rgb = started
            .read_scanlines::<u8>()
            .map_err(|e| e.to_string())?;
        started.finish().map_err(|e| e.to_string())?;
        Ok::<_, String>((width, height, rgb))
    }));
    match decoded {
        Ok(Ok((width, height, rgb))) => {
            if rgb.len() != width as usize * height as usize * 3 {
                return Err(ImageError::UnsupportedPixelFormat);
            }
            Ok((width, height, rgb))
        }
        Ok(Err(error)) => Err(ImageError::Decode(error)),
        Err(_) => Err(ImageError::Decode("the JPEG decoder aborted".into())),
    }
}

fn apply_orientation(mut image: DecodedImage, orientation: u16) -> Result<DecodedImage, ImageError> {
    let orientation = if orientation == 0 { 1 } else { orientation };
    if orientation == 1 {
        return Ok(image);
    }
    if !(2..=8).contains(&orientation) {
        return Err(ImageError::UnsupportedOrientation(orientation));
    }
    let source_width = image.width as usize;
    let source_height = image.height as usize;
    let transpose = orientation >= 5;
    let out_width = if transpose { source_height } else { source_width };
    let out_height = if transpose { source_width } else { source_height };
    let mut oriented = vec![0u8; image.rgb.len()];
    for y in 0..source_height {
        for x in 0..source_width {
            let (new_x, new_y) = match orientation {
                2 => (source_width - 1 - x, y),
                3 => (source_width - 1 - x, source_height - 1 - y),
                4 => (x, source_height - 1 - y),
                5 => (y, x),
                6 => (source_height - 1 - y, x),
                7 => (source_height - 1 - y, source_width - 1 - x),
                8 => (y, source_width - 1 - x),
                _ => unreachable!(),
            };
            let source = (y * source_width + x) * 3;
            let target = (new_y * out_width + new_x) * 3;
            oriented[target..target + 3].copy_from_slice(&image.rgb[source..source + 3]);
        }
    }
    image.width = out_width as u32;
    image.height = out_height as u32;
    image.rgb = oriented;
    Ok(image)
}

impl DecodedImage {
    /// Convert 8-bit sRGB pixels to linear-light float32.
    pub fn to_linear_srgb(&self) -> LinearImage {
        let lut = srgb_lut();
        let mut image = LinearImage::new(self.width as usize, self.height as usize);
        for (index, rgb) in self.rgb.chunks_exact(3).enumerate() {
            image.pixels[index] = [
                lut[rgb[0] as usize],
                lut[rgb[1] as usize],
                lut[rgb[2] as usize],
            ];
        }
        image
    }

    /// Colour-managed conversion from the source's RGB encoding to linear
    /// sRGB. A missing ICC profile is the documented sRGB fallback; a present
    /// but unusable profile is an error, not a silent fallback.
    pub fn to_linear_srgb_managed(
        &self,
        icc: Option<&[u8]>,
    ) -> Result<LinearImage, ImageError> {
        if icc.is_none() {
            return Ok(self.to_linear_srgb());
        }
        let mut image = LinearImage::new(self.width as usize, self.height as usize);
        image.pixels = rgb8_to_linear_srgb(&self.rgb, icc)?;
        Ok(image)
    }

    /// Colour-managed sRGB8 copy for display and metadata-unaware preview
    /// paths. Export must still use the linear working-space path.
    fn to_srgb8_managed(&self, icc: Option<&[u8]>) -> Result<DecodedImage, ImageError> {
        let rgb = rgb8_to_srgb8(&self.rgb, icc)?;
        Ok(DecodedImage {
            width: self.width,
            height: self.height,
            rgb,
        })
    }
}

fn srgb_lut() -> [f32; 256] {
    let mut lut = [0.0_f32; 256];
    for (index, entry) in lut.iter_mut().enumerate() {
        let value = index as f64 / 255.0;
        let linear = if value <= 0.040_45 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        };
        *entry = linear as f32;
    }
    lut
}

fn linear_to_srgb8(value: f32) -> u8 {
    let value = value.clamp(0.0, 1.0) as f64;
    let encoded = if value <= 0.003_130_8 {
        12.92 * value
    } else {
        1.055 * value.powf(1.0 / 2.4) - 0.055
    };
    (encoded * 255.0).round().clamp(0.0, 255.0) as u8
}

/// Encode linear sRGB pixels as JPEG quality 95, 4:4:4, optimised Huffman.
pub fn encode_jpeg_v1(image: &LinearImage) -> Result<Vec<u8>, ImageError> {
    let width = u16::try_from(image.width).map_err(|_| ImageError::DimensionTooLarge)?;
    let height = u16::try_from(image.height).map_err(|_| ImageError::DimensionTooLarge)?;
    let mut rgb = Vec::with_capacity(image.width * image.height * 3);
    for pixel in &image.pixels {
        rgb.push(linear_to_srgb8(pixel[0]));
        rgb.push(linear_to_srgb8(pixel[1]));
        rgb.push(linear_to_srgb8(pixel[2]));
    }
    let encoded = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut encoder = mozjpeg::Compress::new(mozjpeg::ColorSpace::JCS_RGB);
        encoder.set_size(width as usize, height as usize);
        encoder.set_quality(95.0);
        encoder.set_chroma_sampling_pixel_sizes((1, 1), (1, 1));
        encoder.set_optimize_coding(true);
        let output_profile = srgb_profile_icc().map_err(|error| error.to_string())?;
        let mut started = encoder.start_compress(Vec::new()).map_err(|e| e.to_string())?;
        // mozjpeg 0.10.13 writes zero-based ICC chunk indices, but the ICC
        // APP2 convention and our probe use one-based indices. Write the
        // chunks explicitly rather than using its helper.
        const ICC_PREFIX: &[u8; 12] = b"ICC_PROFILE\0";
        const MAX_ICC_CHUNK_DATA: usize = 65_533 - 14;
        let chunks: Vec<&[u8]> = output_profile.chunks(MAX_ICC_CHUNK_DATA).collect();
        if chunks.len() > 255 {
            return Err("ICC profile requires more than 255 JPEG chunks".to_string());
        }
        for (index, chunk) in chunks.iter().enumerate() {
            let mut payload = Vec::with_capacity(14 + chunk.len());
            payload.extend_from_slice(ICC_PREFIX);
            payload.push(index as u8 + 1);
            payload.push(chunks.len() as u8);
            payload.extend_from_slice(chunk);
            started.write_marker(mozjpeg::Marker::APP(2), &payload);
        }
        started.write_scanlines(&rgb).map_err(|e| e.to_string())?;
        started.finish().map_err(|e| e.to_string())
    }));
    match encoded {
        Ok(Ok(output)) => Ok(output),
        Ok(Err(error)) => Err(ImageError::Encode(error)),
        Err(_) => Err(ImageError::Encode("the JPEG encoder aborted".into())),
    }
}

/// Decode, EWA-resample and encode the projected view. This pixel pipeline
/// does not yet rewrite metadata; the GPano-stripping wrapper is a separate
/// export step.
pub fn render_jpeg_pixels(
    geometry: &PanoGeometry,
    view: &View,
    source_jpeg: &[u8],
) -> Result<Vec<u8>, ImageError> {
    render_jpeg_pixels_with_progress(geometry, view, source_jpeg, &mut |_| {}, &|| false)
}

/// Pixel pipeline with progress (`0..=1`) and cooperative cancellation.
/// Decode and colour conversion are checked between phases; EWA render
/// checks cancellation before every output row.
pub fn render_jpeg_pixels_with_progress(
    geometry: &PanoGeometry,
    view: &View,
    source_jpeg: &[u8],
    progress: &mut dyn FnMut(f32),
    cancelled: &dyn Fn() -> bool,
) -> Result<Vec<u8>, ImageError> {
    if cancelled() {
        return Err(ImageError::Cancelled);
    }
    progress(0.0);
    let icc = probe_jpeg(source_jpeg)?.icc_profile;
    let decoded = decode_upright_jpeg(source_jpeg, geometry.exif_orientation)?;
    if decoded.width != geometry.source_w || decoded.height != geometry.source_h {
        return Err(ImageError::DimensionMismatch {
            actual_w: decoded.width,
            actual_h: decoded.height,
            expected_w: geometry.source_w,
            expected_h: geometry.source_h,
        });
    }
    if cancelled() {
        return Err(ImageError::Cancelled);
    }
    progress(0.15);
    let linear = decoded.to_linear_srgb_managed(icc.as_deref())?;
    if cancelled() {
        return Err(ImageError::Cancelled);
    }
    progress(0.25);
    let output = render_ewa_with_progress(
        geometry,
        view,
        &linear,
        &mut |fraction| progress(0.25 + fraction * 0.60),
        cancelled,
    )
    .map_err(|error| match error {
        ResampleError::Cancelled => ImageError::Cancelled,
        other => ImageError::Resample(other),
    })?;
    progress(0.85);
    if cancelled() {
        return Err(ImageError::Cancelled);
    }
    let encoded = encode_jpeg_v1(&output)?;
    if cancelled() {
        return Err(ImageError::Cancelled);
    }
    progress(0.95);
    Ok(encoded)
}

/// Full export: colour-managed full-resolution render, sRGB JPEG encode,
/// then source metadata carried over minus GPano and normalised Orientation.
pub fn export_jpeg(
    geometry: &PanoGeometry,
    view: &View,
    source_jpeg: &[u8],
) -> Result<Vec<u8>, ImageError> {
    export_jpeg_with_progress(geometry, view, source_jpeg, &mut |_| {}, &|| false)
}

/// Full export with progress (`0..=1`) and cooperative cancellation. The
/// pixel pipeline maps to `0..=0.95`; metadata rewrite completes the scale.
pub fn export_jpeg_with_progress(
    geometry: &PanoGeometry,
    view: &View,
    source_jpeg: &[u8],
    progress: &mut dyn FnMut(f32),
    cancelled: &dyn Fn() -> bool,
) -> Result<Vec<u8>, ImageError> {
    let encoded = render_jpeg_pixels_with_progress(
        geometry,
        view,
        source_jpeg,
        &mut |fraction| progress(fraction * 0.95),
        cancelled,
    )?;
    if cancelled() {
        return Err(ImageError::Cancelled);
    }
    progress(0.96);
    let rewritten = rewrite_jpeg_metadata(source_jpeg, &encoded)?;
    if cancelled() {
        return Err(ImageError::Cancelled);
    }
    progress(1.0);
    Ok(rewritten)
}

/// Downscaled, upright sRGB preview in RGBA8 form for the GPU preview path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Decode a JPEG for preview and box-downsample it so its longest edge is at
/// most `max_edge`. This never upscales and never replaces the full-resolution
/// export decode. Preview colour is sRGB8 because the preview texture only
/// drives composition on screen; the export path converts to linear light.
pub fn decode_preview_rgba(
    bytes: &[u8],
    orientation: u16,
    max_edge: u32,
) -> Result<PreviewImage, ImageError> {
    if max_edge == 0 {
        return Err(ImageError::InvalidPreviewMaxEdge);
    }
    let icc = probe_jpeg(bytes)?.icc_profile;
    let source = decode_upright_jpeg(bytes, orientation)?;
    let source = source.to_srgb8_managed(icc.as_deref())?;
    let source_w = source.width as usize;
    let source_h = source.height as usize;
    let long_edge = source_w.max(source_h);
    let (out_w, out_h) = if long_edge as u32 <= max_edge {
        (source_w, source_h)
    } else {
        let scale = max_edge as f64 / long_edge as f64;
        (
            ((source_w as f64 * scale).round() as usize).max(1),
            ((source_h as f64 * scale).round() as usize).max(1),
        )
    };
    let mut rgba = vec![0u8; out_w * out_h * 4];
    let scale_x = source_w as f64 / out_w as f64;
    let scale_y = source_h as f64 / out_h as f64;
    for target_y in 0..out_h {
        let y0 = target_y as f64 * scale_y;
        let y1 = (target_y + 1) as f64 * scale_y;
        let source_y0 = y0.floor() as usize;
        let source_y1 = (y1.ceil() as usize).min(source_h);
        for target_x in 0..out_w {
            let x0 = target_x as f64 * scale_x;
            let x1 = (target_x + 1) as f64 * scale_x;
            let source_x0 = x0.floor() as usize;
            let source_x1 = (x1.ceil() as usize).min(source_w);
            let mut sum = [0.0_f64; 3];
            let mut weight_sum = 0.0_f64;
            for sy in source_y0..source_y1 {
                let wy = (y1.min((sy + 1) as f64) - y0.max(sy as f64)).max(0.0);
                if wy <= 0.0 {
                    continue;
                }
                for sx in source_x0..source_x1 {
                    let wx = (x1.min((sx + 1) as f64) - x0.max(sx as f64)).max(0.0);
                    if wx <= 0.0 {
                        continue;
                    }
                    let weight = wx * wy;
                    let index = (sy * source_w + sx) * 3;
                    sum[0] += source.rgb[index] as f64 * weight;
                    sum[1] += source.rgb[index + 1] as f64 * weight;
                    sum[2] += source.rgb[index + 2] as f64 * weight;
                    weight_sum += weight;
                }
            }
            let target = (target_y * out_w + target_x) * 4;
            if weight_sum > 0.0 {
                rgba[target] = (sum[0] / weight_sum).round().clamp(0.0, 255.0) as u8;
                rgba[target + 1] = (sum[1] / weight_sum).round().clamp(0.0, 255.0) as u8;
                rgba[target + 2] = (sum[2] / weight_sum).round().clamp(0.0, 255.0) as u8;
            }
            rgba[target + 3] = 255;
        }
    }
    Ok(PreviewImage {
        width: out_w as u32,
        height: out_h as u32,
        rgba,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use crate::gpano::{PanoGeometry, Pose, ValidationState};
    use crate::view::Aspect;

    fn source_pixel(image: &DecodedImage, x: usize, y: usize) -> [u8; 3] {
        let index = (y * image.width as usize + x) * 3;
        [image.rgb[index], image.rgb[index + 1], image.rgb[index + 2]]
    }

    fn geometry_for(width: u32, height: u32) -> PanoGeometry {
        PanoGeometry {
            full_w: width as f64,
            full_h: height as f64,
            crop_w: width as f64,
            crop_h: height as f64,
            left: 0.0,
            top: 0.0,
            source_w: width,
            source_h: height,
            wraps_longitude: true,
            exif_orientation: 1,
            pose: Pose::default(),
            use_panorama_viewer: Some(true),
            warnings: Vec::new(),
            state: ValidationState::Ok,
        }
    }

    #[test]
    fn orientation_six_rotates_clockwise() {
        let rgb = vec![
            1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18,
        ];
        let image = DecodedImage {
            width: 2,
            height: 3,
            rgb,
        };
        let rotated = apply_orientation(image, 6).unwrap();
        assert_eq!((rotated.width, rotated.height), (3, 2));
        assert_eq!(source_pixel(&rotated, 2, 0), [1, 2, 3]);
        assert_eq!(source_pixel(&rotated, 2, 1), [4, 5, 6]);
        assert_eq!(source_pixel(&rotated, 0, 0), [13, 14, 15]);
    }

    #[test]
    fn orientation_two_mirrors_horizontally() {
        let image = DecodedImage {
            width: 2,
            height: 1,
            rgb: vec![1, 2, 3, 4, 5, 6],
        };
        let mirrored = apply_orientation(image, 2).unwrap();
        assert_eq!(source_pixel(&mirrored, 0, 0), [4, 5, 6]);
        assert_eq!(source_pixel(&mirrored, 1, 0), [1, 2, 3]);
    }

    #[test]
    fn jpeg_round_trip_preserves_constant_srgb() {
        let linear = LinearImage::constant(64, 32, [0.2, 0.5, 0.8]);
        let jpeg = encode_jpeg_v1(&linear).unwrap();
        let decoded = decode_upright_jpeg(&jpeg, 1).unwrap();
        assert_eq!((decoded.width, decoded.height), (64, 32));
        for pixel in decoded.to_linear_srgb().pixels {
            assert!((pixel[0] - 0.2).abs() < 0.02);
            assert!((pixel[1] - 0.5).abs() < 0.02);
            assert!((pixel[2] - 0.8).abs() < 0.02);
        }
    }

    #[test]
    fn full_pixel_pipeline_runs_end_to_end() {
        let geometry = geometry_for(320, 160);
        let view = View::from_euler(0.0, 0.0, 0.0, 90.0_f64.to_radians(), Aspect::R16x9);
        let plan = geometry.plan_output(&view).expect("plan");
        let source = LinearImage::constant(320, 160, [0.2, 0.5, 0.8]);
        let jpeg = encode_jpeg_v1(&source).unwrap();
        let output = render_jpeg_pixels(&geometry, &view, &jpeg).unwrap();
        let decoded = decode_upright_jpeg(&output, 1).unwrap();
        assert_eq!((decoded.width, decoded.height), (plan.width, plan.height));
    }

    #[test]
    fn preview_downsample_caps_the_long_edge_and_keeps_alpha() {
        let source = LinearImage::constant(64, 32, [0.2, 0.5, 0.8]);
        let jpeg = encode_jpeg_v1(&source).unwrap();
        let preview = decode_preview_rgba(&jpeg, 1, 32).unwrap();
        assert_eq!((preview.width, preview.height), (32, 16));
        assert_eq!(preview.rgba.len(), 32 * 16 * 4);
        for pixel in preview.rgba.chunks_exact(4) {
            assert_eq!(pixel[3], 255);
            assert!((pixel[0] as i32 - 117).abs() < 12);
            assert!((pixel[1] as i32 - 188).abs() < 12);
            assert!((pixel[2] as i32 - 231).abs() < 12);
        }
    }

    #[test]
    fn preview_never_upscales() {
        let source = LinearImage::constant(64, 32, [0.2, 0.5, 0.8]);
        let jpeg = encode_jpeg_v1(&source).unwrap();
        let preview = decode_preview_rgba(&jpeg, 1, 4096).unwrap();
        assert_eq!((preview.width, preview.height), (64, 32));
    }

    #[test]
    fn cancellation_stops_before_decode() {
        let geometry = geometry_for(320, 160);
        let view = View::from_euler(0.0, 0.0, 0.0, 90.0_f64.to_radians(), Aspect::R16x9);
        let source = LinearImage::constant(320, 160, [0.2, 0.5, 0.8]);
        let jpeg = encode_jpeg_v1(&source).unwrap();
        let mut calls = 0;
        let mut progress = |_| {
            calls += 1;
        };
        let error = render_jpeg_pixels_with_progress(
            &geometry,
            &view,
            &jpeg,
            &mut progress,
            &|| true,
        )
        .expect_err("render should be cancelled");
        assert!(matches!(error, ImageError::Cancelled));
        assert_eq!(calls, 0);
    }

    #[test]
    fn render_progress_can_cancel_mid_render() {
        let geometry = geometry_for(320, 160);
        let view = View::from_euler(0.0, 0.0, 0.0, 90.0_f64.to_radians(), Aspect::R16x9);
        let source = LinearImage::constant(320, 160, [0.2, 0.5, 0.8]);
        let jpeg = encode_jpeg_v1(&source).unwrap();
        let stop = AtomicBool::new(false);
        let mut calls = 0;
        let mut progress = |fraction: f32| {
            calls += 1;
            if fraction > 0.4 {
                stop.store(true, Ordering::Relaxed);
            }
        };
        let cancel = || stop.load(Ordering::Relaxed);
        let error = render_jpeg_pixels_with_progress(
            &geometry,
            &view,
            &jpeg,
            &mut progress,
            &cancel,
        )
        .expect_err("mid-render cancellation should stop the export");
        assert!(matches!(error, ImageError::Cancelled));
        assert!(calls > 3);
        assert!(stop.load(Ordering::Relaxed));
    }
}
