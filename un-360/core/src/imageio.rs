//! JPEG decode/encode wrappers and the sRGB linear-light working-space
//! conversion used by the preview and export paths.

use std::fs::{File, OpenOptions};
use std::cell::{Cell, RefCell};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;

use thiserror::Error;

use crate::colour::{
    rgb8_to_linear_srgb, rgb8_to_srgb8, srgb_profile_icc, ColourError, LinearConverter,
};
use crate::gpano::PanoGeometry;
use crate::jpeg::{probe_jpeg, JpegError};
use crate::metadata::{rewrite_jpeg_metadata, MetadataError};
use crate::resample::{
    needed_source_rect, render_ewa_region_with_source_progress, render_ewa_rows_with_source_progress,
    LinearSource, PrefilterLevel, ResampleError,
};
use crate::view::{OutputPlan, View};
use crate::LinearImage;

#[cfg(test)]
use crate::resample::render_ewa_with_source_progress;

/// Upper bound for a decoded source image before any scanline allocation.
pub const MAX_DECODE_PIXELS: u64 = 100_000_000;
/// Upper bound for an output plan before the encoder is started.
pub const MAX_OUTPUT_PIXELS: u64 = 100_000_000;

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
    #[error("source image is too large: {width}x{height} pixels; the supported limit is {max_pixels} pixels")]
    SourceTooLarge {
        width: u32,
        height: u32,
        max_pixels: u64,
    },
    #[error("output image is too large: {width}x{height} pixels; the supported limit is {max_pixels} pixels")]
    OutputTooLarge {
        width: u32,
        height: u32,
        max_pixels: u64,
    },
    #[error("preview maximum edge must be greater than zero")]
    InvalidPreviewMaxEdge,
    #[error("export scratch failed: {0}")]
    Scratch(String),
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
    decode_upright_jpeg_with_progress(bytes, orientation, &mut |_| {}, &|| false)
}

/// Decode an upright JPEG while reporting source-decode progress.
///
/// Progress covers decoding and orientation (0..=1) and is reported in bands
/// of scanlines so long full-resolution decodes can update the export dialog
/// and poll for cancellation.
pub(crate) fn decode_upright_jpeg_with_progress(
    bytes: &[u8],
    orientation: u16,
    progress: &mut dyn FnMut(f32),
    cancelled: &dyn Fn() -> bool,
) -> Result<DecodedImage, ImageError> {
    if cancelled() {
        return Err(ImageError::Cancelled);
    }
    progress(0.0);
    let (width, height, rgb) = decode_jpeg_rgb(
        bytes,
        &mut |fraction| progress(fraction * 0.9),
        cancelled,
    )?;
    if cancelled() {
        return Err(ImageError::Cancelled);
    }
    progress(0.9);
    let image = apply_orientation(DecodedImage { width, height, rgb }, orientation)?;
    if cancelled() {
        return Err(ImageError::Cancelled);
    }
    progress(1.0);
    Ok(image)
}

fn decode_jpeg_rgb(
    bytes: &[u8],
    progress: &mut dyn FnMut(f32),
    cancelled: &dyn Fn() -> bool,
) -> Result<(u32, u32, Vec<u8>), ImageError> {
    let decoded = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut decoder =
            mozjpeg::Decompress::new_mem(bytes).map_err(|e| ImageError::Decode(e.to_string()))?;
        decoder.dct_method(mozjpeg::DctMethod::IntegerSlow);
        let mut started = decoder.rgb().map_err(|e| ImageError::Decode(e.to_string()))?;
        let width = started.width() as u32;
        let height = started.height() as u32;
        validate_decode_dimensions(width, height)?;
        let width_usize = width as usize;
        let height_usize = height as usize;
        let line_width = width_usize * 3;
        let mut rgb = vec![0u8; line_width * height_usize];
        const DECODE_BAND_ROWS: usize = 32;
        let mut row = 0usize;
        while row < height_usize {
            if cancelled() {
                return Err(ImageError::Cancelled);
            }
            let rows = DECODE_BAND_ROWS.min(height_usize - row);
            let start = row * line_width;
            started
                .read_scanlines_into::<u8>(&mut rgb[start..start + rows * line_width])
                .map_err(|e| ImageError::Decode(e.to_string()))?;
            row += rows;
            progress(row as f32 / height_usize as f32);
        }
        started
            .finish()
            .map_err(|e| ImageError::Decode(e.to_string()))?;
        Ok::<_, ImageError>((width, height, rgb))
    }));
    match decoded {
        Ok(Ok((width, height, rgb))) => {
            if rgb.len() != width as usize * height as usize * 3 {
                return Err(ImageError::UnsupportedPixelFormat);
            }
            Ok((width, height, rgb))
        }
        Ok(Err(error)) => Err(error),
        Err(_) => Err(ImageError::Decode("the JPEG decoder aborted".into())),
    }
}

fn decode_scaled_upright_jpeg(
    bytes: &[u8],
    orientation: u16,
    scale_num: u8,
) -> Result<DecodedImage, ImageError> {
    let decoded = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut decoder =
            mozjpeg::Decompress::new_mem(bytes).map_err(|e| ImageError::Decode(e.to_string()))?;
        decoder.dct_method(mozjpeg::DctMethod::IntegerSlow);
        decoder.scale(scale_num);
        let mut started = decoder.rgb().map_err(|e| ImageError::Decode(e.to_string()))?;
        let width = started.width() as u32;
        let height = started.height() as u32;
        let rgb = started
            .read_scanlines::<u8>()
            .map_err(|e| ImageError::Decode(e.to_string()))?;
        started
            .finish()
            .map_err(|e| ImageError::Decode(e.to_string()))?;
        Ok::<_, ImageError>((width, height, rgb))
    }));
    match decoded {
        Ok(Ok((width, height, rgb))) => {
            if rgb.len() != width as usize * height as usize * 3 {
                return Err(ImageError::UnsupportedPixelFormat);
            }
            apply_orientation(
                DecodedImage {
                    width,
                    height,
                    rgb,
                },
                orientation,
            )
        }
        Ok(Err(error)) => Err(error),
        Err(_) => Err(ImageError::Decode("the JPEG decoder aborted".into())),
    }
}

fn validate_decode_dimensions(width: u32, height: u32) -> Result<(), ImageError> {
    if width as u64 * height as u64 > MAX_DECODE_PIXELS {
        return Err(ImageError::SourceTooLarge {
            width,
            height,
            max_pixels: MAX_DECODE_PIXELS,
        });
    }
    Ok(())
}

pub(crate) fn validate_output_dimensions(width: u32, height: u32) -> Result<(), ImageError> {
    if width as u64 * height as u64 > MAX_OUTPUT_PIXELS {
        return Err(ImageError::OutputTooLarge {
            width,
            height,
            max_pixels: MAX_OUTPUT_PIXELS,
        });
    }
    Ok(())
}

static NEXT_SOURCE_TEMP: AtomicU64 = AtomicU64::new(0);

pub(crate) fn prefilter_levels_for(width: usize, height: usize) -> Vec<PrefilterLevel> {
    let mut levels = Vec::new();
    let mut current_width = width;
    let mut current_height = height;
    loop {
        let level_width = current_width.div_ceil(2);
        let level_height = current_height.div_ceil(2);
        if level_width < MIN_PREFILTER_EDGE || level_height < MIN_PREFILTER_EDGE {
            break;
        }
        let scale_x = width as f64 / level_width as f64;
        let scale_y = height as f64 / level_height as f64;
        let max_region_width = if level_width > LINEAR_TILE_EDGE {
            (LINEAR_TILE_EDGE as f64 * scale_x).min(width as f64).ceil()
        } else {
            width as f64
        };
        let one_row_bytes =
            max_region_width * scale_y.ceil() * 3.0 * std::mem::size_of::<f32>() as f64;
        if one_row_bytes > PREFILTER_BAND_BYTES as f64 {
            break;
        }
        levels.push(PrefilterLevel {
            width: level_width,
            height: level_height,
            scale_x,
            scale_y,
        });
        current_width = level_width;
        current_height = level_height;
    }
    levels
}

/// Remove matching scratch files left by a process that died before the guard
/// could drop them. Only matching files older than a day are touched, so an
/// active export in the same directory is never disturbed.
fn cleanup_stale_scratch(scratch_dir: &Path, prefix: &str) {
    let Ok(entries) = std::fs::read_dir(scratch_dir) else {
        return;
    };
    let now = std::time::SystemTime::now();
    let max_age = std::time::Duration::from_secs(24 * 60 * 60);
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if !name.starts_with(prefix) || !name.ends_with(".rgb") {
            continue;
        }
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if !metadata.is_file() {
            continue;
        }
        let Ok(modified) = metadata.modified() else {
            continue;
        };
        if now
            .duration_since(modified)
            .map(|age| age > max_age)
            .unwrap_or(false)
        {
            let _ = std::fs::remove_file(&path);
        }
    }
}

fn cleanup_stale_source_scratch(scratch_dir: &Path) {
    cleanup_stale_scratch(scratch_dir, "un360-source-");
}

fn cleanup_stale_output_scratch(scratch_dir: &Path) {
    cleanup_stale_scratch(scratch_dir, "un360-output-");
}

fn create_temp_rgb_file_with_prefix(
    scratch_dir: &Path,
    prefix: &str,
) -> Result<TempRgbFile, String> {
    for _ in 0..32 {
        let id = NEXT_SOURCE_TEMP.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = scratch_dir.join(format!("{prefix}{}-{id}.rgb", std::process::id()));
        match OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(file) => return Ok(TempRgbFile { file, path }),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(format!("cannot create {prefix}scratch file: {error}"));
            }
        }
    }
    Err(format!("cannot create a unique {prefix}scratch file"))
}

fn create_temp_rgb_file(scratch_dir: &Path) -> Result<TempRgbFile, String> {
    cleanup_stale_source_scratch(scratch_dir);
    create_temp_rgb_file_with_prefix(scratch_dir, "un360-source-")
}

fn create_temp_output_file(scratch_dir: &Path) -> Result<TempRgbFile, String> {
    cleanup_stale_output_scratch(scratch_dir);
    create_temp_rgb_file_with_prefix(scratch_dir, "un360-output-")
}

/// Decode a JPEG into a compact file of 512x512 RGB source tiles in the
/// source's stored orientation. Only tiles intersecting the requested stored
/// rectangle are written; the linear tile cache applies EXIF orientation
/// while reading regions, so all orientations can use the same file format.
fn decode_jpeg_to_tile_file(
    bytes: &[u8],
    scratch_dir: &Path,
    row_range: Option<(usize, usize)>,
    column_range: Option<(usize, usize)>,
) -> Result<SourceScratch, String> {
    let mut temp = create_temp_rgb_file(scratch_dir)?;
    let decoded = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut decoder = mozjpeg::Decompress::new_mem(bytes).map_err(|e| e.to_string())?;
        decoder.dct_method(mozjpeg::DctMethod::IntegerSlow);
        let mut started = decoder.rgb().map_err(|e| e.to_string())?;
        let width = started.width();
        let height = started.height();
        validate_decode_dimensions(width as u32, height as u32).map_err(|e| e.to_string())?;
        let (row_start, row_end) = match row_range {
            Some((start, end)) => {
                if start >= end || end > height {
                    return Err("source scratch row range is outside the image".into());
                }
                (start, end)
            }
            None => (0, height),
        };
        let (column_start, column_end) = match column_range {
            Some((start, end)) => {
                if start >= end || end > width {
                    return Err("source scratch column range is outside the image".into());
                }
                (start, end)
            }
            None => (0, width),
        };
        let tiles_x = width.div_ceil(LINEAR_TILE_EDGE);
        let tiles_y = height.div_ceil(LINEAR_TILE_EDGE);
        let tile_x0 = column_start / LINEAR_TILE_EDGE;
        let tile_x1 = column_end.div_ceil(LINEAR_TILE_EDGE).min(tiles_x);
        let tile_y0 = row_start / LINEAR_TILE_EDGE;
        let tile_y1 = row_end.div_ceil(LINEAR_TILE_EDGE).min(tiles_y);
        if tile_x1 <= tile_x0 || tile_y1 <= tile_y0 {
            return Err("source scratch range selects no source tiles".into());
        }
        let mut tile_slots = vec![None; tiles_x * tiles_y];
        let mut slot_count = 0usize;
        for tile_y in tile_y0..tile_y1 {
            for tile_x in tile_x0..tile_x1 {
                tile_slots[tile_y * tiles_x + tile_x] = Some(slot_count);
                slot_count += 1;
            }
        }
        temp.file
            .set_len((slot_count * SOURCE_TILE_BYTES) as u64)
            .map_err(|e| e.to_string())?;
        let line_width = width * 3;
        const BAND_ROWS: usize = 16;
        let mut band = vec![0u8; BAND_ROWS * line_width];
        let mut band_start = 0usize;
        while band_start < height {
            let rows = BAND_ROWS.min(height - band_start);
            let slice = &mut band[..rows * line_width];
            started
                .read_scanlines_into::<u8>(slice)
                .map_err(|e| e.to_string())?;
            for band_row in 0..rows {
                let stored_y = band_start + band_row;
                let tile_y = stored_y / LINEAR_TILE_EDGE;
                if tile_y < tile_y0 || tile_y >= tile_y1 {
                    continue;
                }
                let local_y = stored_y % LINEAR_TILE_EDGE;
                for tile_x in tile_x0..tile_x1 {
                    let slot = tile_slots[tile_y * tiles_x + tile_x]
                        .expect("selected tile must have a slot");
                    let tile_left = tile_x * LINEAR_TILE_EDGE;
                    let tile_width = (width - tile_left).min(LINEAR_TILE_EDGE);
                    let source_offset = band_row * line_width + tile_left * 3;
                    let destination = slot as u64 * SOURCE_TILE_BYTES as u64
                        + (local_y * LINEAR_TILE_EDGE * 3) as u64;
                    temp.file
                        .seek(SeekFrom::Start(destination))
                        .map_err(|e| e.to_string())?;
                    temp.file
                        .write_all(&slice[source_offset..source_offset + tile_width * 3])
                        .map_err(|e| e.to_string())?;
                }
            }
            band_start += rows;
        }
        started.finish().map_err(|e| e.to_string())?;
        temp.file.flush().map_err(|e| e.to_string())?;
        Ok::<_, String>(SourceScratch {
            file: temp,
            width: width as u32,
            height: height as u32,
            tiles_x,
            tile_slots,
        })
    }));
    match decoded {
        Ok(Ok(scratch)) => Ok(scratch),
        Ok(Err(error)) => Err(error),
        Err(_) => Err("the JPEG decoder aborted".into()),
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

fn upright_image_size(storage_width: usize, storage_height: usize, orientation: u16) -> (usize, usize) {
    if (5..=8).contains(&orientation) {
        (storage_height, storage_width)
    } else {
        (storage_width, storage_height)
    }
}

fn upright_to_storage_pixel(
    orientation: u16,
    upright_width: usize,
    upright_height: usize,
    x: usize,
    y: usize,
) -> (usize, usize) {
    match orientation {
        1 => (x, y),
        2 => (upright_width - 1 - x, y),
        3 => (upright_width - 1 - x, upright_height - 1 - y),
        4 => (x, upright_height - 1 - y),
        5 => (y, x),
        6 => (y, upright_width - 1 - x),
        7 => (upright_height - 1 - y, upright_width - 1 - x),
        8 => (upright_height - 1 - y, x),
        _ => (x, y),
    }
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

const LINEAR_TILE_EDGE: usize = 512;
/// A source scratch tile is stored as one fixed 512x512 RGB block.
const SOURCE_TILE_BYTES: usize = LINEAR_TILE_EDGE * LINEAR_TILE_EDGE * 3;
const LINEAR_TILE_BYTES: usize =
    LINEAR_TILE_EDGE * LINEAR_TILE_EDGE * 3 * std::mem::size_of::<f32>();
const LINEAR_TILE_CACHE_BYTES: usize = 64 * 1024 * 1024;
const PREFILTER_TILE_CACHE_BYTES: usize = 32 * 1024 * 1024;
const MIN_PREFILTER_EDGE: usize = 4;
pub(crate) const PREFILTER_BAND_ROWS: usize = 64;
pub(crate) const PREFILTER_BAND_BYTES: usize = 16 * 1024 * 1024;

pub(crate) fn area_weights(
    start: f64,
    scale: f64,
    region_start: usize,
    region_end: usize,
) -> Vec<(usize, f32)> {
    let end = start + scale;
    let first = start.floor() as i64;
    let last = end.ceil() as i64;
    let mut parts: Vec<(usize, f64)> = Vec::new();
    for cell in first..last {
        let overlap = end.min((cell + 1) as f64) - start.max(cell as f64);
        if overlap <= 0.0 || cell < region_start as i64 || cell >= region_end as i64 {
            continue;
        }
        parts.push((cell as usize - region_start, overlap));
    }
    let total: f64 = parts.iter().map(|(_, weight)| *weight).sum();
    if total <= 0.0 {
        return Vec::new();
    }
    parts
        .into_iter()
        .map(|(index, weight)| (index, (weight / total) as f32))
        .collect()
}

struct TempRgbFile {
    file: File,
    path: PathBuf,
}

/// Stored-orientation RGB8 tile scratch. `tile_slots` maps a stored source
/// tile coordinate to its compact file slot; missing tiles were not written.
struct SourceScratch {
    file: TempRgbFile,
    width: u32,
    height: u32,
    tiles_x: usize,
    tile_slots: Vec<Option<usize>>,
}

impl Drop for TempRgbFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

enum RgbSource {
    Memory(Vec<u8>),
    Tiles(SourceScratch),
}

struct LinearTile {
    used: u64,
    width: usize,
    pixels: Vec<[f32; 3]>,
}

struct PrefilterLevelCache {
    info: PrefilterLevel,
    tiles: Vec<Option<LinearTile>>,
    tiles_x: usize,
}

/// Lazy linear-light source cache. The decoded RGB8 image and one reusable
/// colour transform stay in memory; 512x512 linear tiles are converted on
/// demand under a bounded LRU budget. This avoids holding a second, full
/// f32 source image during export.
struct LinearTileCache {
    source: RgbSource,
    width: usize,
    height: usize,
    storage_width: usize,
    storage_height: usize,
    storage_orientation: u16,
    converter: LinearConverter,
    tiles: Vec<Option<LinearTile>>,
    tiles_x: usize,
    tile_count: usize,
    capacity: usize,
    prefilter_levels: Vec<PrefilterLevelCache>,
    prefilter_tile_count: usize,
    prefilter_capacity: usize,
    clock: u64,
}

impl LinearTileCache {
    fn new(image: DecodedImage, icc: Option<&[u8]>) -> Result<Self, ImageError> {
        let width = image.width as usize;
        let height = image.height as usize;
        if image.rgb.len() != width * height * 3 {
            return Err(ImageError::UnsupportedPixelFormat);
        }
        Self::from_source(RgbSource::Memory(image.rgb), width, height, width, height, 1, icc)
    }

    fn from_tile_file(
        scratch: SourceScratch,
        orientation: u16,
        icc: Option<&[u8]>,
    ) -> Result<Self, ImageError> {
        let orientation = if orientation == 0 { 1 } else { orientation };
        if !(1..=8).contains(&orientation) {
            return Err(ImageError::UnsupportedOrientation(orientation));
        }
        let storage_width = scratch.width as usize;
        let storage_height = scratch.height as usize;
        let (width, height) = upright_image_size(storage_width, storage_height, orientation);
        Self::from_source(
            RgbSource::Tiles(scratch),
            width,
            height,
            storage_width,
            storage_height,
            orientation,
            icc,
        )
    }

    fn from_source(
        source: RgbSource,
        width: usize,
        height: usize,
        storage_width: usize,
        storage_height: usize,
        storage_orientation: u16,
        icc: Option<&[u8]>,
    ) -> Result<Self, ImageError> {
        let converter = LinearConverter::new(icc)?;
        let tiles_x = width.div_ceil(LINEAR_TILE_EDGE);
        let tiles_y = height.div_ceil(LINEAR_TILE_EDGE);
        let prefilter_levels: Vec<PrefilterLevelCache> = prefilter_levels_for(width, height)
            .into_iter()
            .map(|info| {
                let tiles_x = info.width.div_ceil(LINEAR_TILE_EDGE);
                let tiles_y = info.height.div_ceil(LINEAR_TILE_EDGE);
                PrefilterLevelCache {
                    info,
                    tiles: (0..tiles_x * tiles_y).map(|_| None).collect(),
                    tiles_x,
                }
            })
            .collect();
        let prefilter_capacity = if prefilter_levels.is_empty() {
            0
        } else {
            (PREFILTER_TILE_CACHE_BYTES / LINEAR_TILE_BYTES).max(1)
        };
        Ok(Self {
            source,
            width,
            height,
            storage_width,
            storage_height,
            storage_orientation,
            converter,
            tiles: (0..tiles_x * tiles_y).map(|_| None).collect(),
            tiles_x,
            tile_count: 0,
            capacity: (LINEAR_TILE_CACHE_BYTES / LINEAR_TILE_BYTES).max(1),
            prefilter_levels,
            prefilter_tile_count: 0,
            prefilter_capacity,
            clock: 0,
        })
    }

    fn read_storage_region_rgb(
        &mut self,
        x0: usize,
        y0: usize,
        width: usize,
        height: usize,
    ) -> Result<Vec<u8>, String> {
        match &mut self.source {
            RgbSource::Memory(rgb) => {
                let mut tile = Vec::with_capacity(width * height * 3);
                for y in y0..y0 + height {
                    let start = (y * self.storage_width + x0) * 3;
                    tile.extend_from_slice(&rgb[start..start + width * 3]);
                }
                Ok(tile)
            }
            RgbSource::Tiles(scratch) => {
                if width == 0 || height == 0 {
                    return Ok(Vec::new());
                }
                if x0
                    .checked_add(width)
                    .map_or(true, |end| end > self.storage_width)
                    || y0
                        .checked_add(height)
                        .map_or(true, |end| end > self.storage_height)
                {
                    return Err("source scratch region is outside the stored image".into());
                }
                let mut region = vec![0u8; width * height * 3];
                let tile_x0 = x0 / LINEAR_TILE_EDGE;
                let tile_x1 = (x0 + width - 1) / LINEAR_TILE_EDGE;
                let tile_y0 = y0 / LINEAR_TILE_EDGE;
                let tile_y1 = (y0 + height - 1) / LINEAR_TILE_EDGE;
                for tile_y in tile_y0..=tile_y1 {
                    for tile_x in tile_x0..=tile_x1 {
                        let slot = scratch
                            .tile_slots
                            .get(tile_y * scratch.tiles_x + tile_x)
                            .copied()
                            .flatten()
                            .ok_or_else(|| {
                                format!( "source tile ({tile_x}, {tile_y}) was not written" )
                            })?;
                        let tile_left = tile_x * LINEAR_TILE_EDGE;
                        let tile_top = tile_y * LINEAR_TILE_EDGE;
                        let tile_width =
                            (self.storage_width - tile_left).min(LINEAR_TILE_EDGE);
                        let tile_height =
                            (self.storage_height - tile_top).min(LINEAR_TILE_EDGE);
                        let copy_x0 = x0.max(tile_left);
                        let copy_x1 = (x0 + width).min(tile_left + tile_width);
                        let copy_y0 = y0.max(tile_top);
                        let copy_y1 = (y0 + height).min(tile_top + tile_height);
                        for row in copy_y0..copy_y1 {
                            let source_offset = slot as u64 * SOURCE_TILE_BYTES as u64
                                + (((row - tile_top) * LINEAR_TILE_EDGE
                                    + (copy_x0 - tile_left))
                                    * 3) as u64;
                            scratch
                                .file
                                .file
                                .seek(SeekFrom::Start(source_offset))
                                .map_err(|error| error.to_string())?;
                            let destination_row = row - y0;
                            let destination =
                                (destination_row * width + (copy_x0 - x0)) * 3;
                            let bytes = (copy_x1 - copy_x0) * 3;
                            scratch
                                .file
                                .file
                                .read_exact(&mut region[destination..destination + bytes])
                                .map_err(|error| error.to_string())?;
                        }
                    }
                }
                Ok(region)
            }
        }
    }

    fn read_region_rgb(
        &mut self,
        x0: usize,
        y0: usize,
        width: usize,
        height: usize,
    ) -> Result<Vec<u8>, String> {
        if self.storage_orientation == 1 {
            return self.read_storage_region_rgb(x0, y0, width, height);
        }
        let corners = [
            (x0, y0),
            (x0 + width - 1, y0),
            (x0, y0 + height - 1),
            (x0 + width - 1, y0 + height - 1),
        ];
        let mut min_x = usize::MAX;
        let mut min_y = usize::MAX;
        let mut max_x = 0usize;
        let mut max_y = 0usize;
        for (x, y) in corners {
            let (storage_x, storage_y) = upright_to_storage_pixel(
                self.storage_orientation,
                self.width,
                self.height,
                x,
                y,
            );
            min_x = min_x.min(storage_x);
            min_y = min_y.min(storage_y);
            max_x = max_x.max(storage_x);
            max_y = max_y.max(storage_y);
        }
        let storage_width = max_x - min_x + 1;
        let storage_height = max_y - min_y + 1;
        let storage =
            self.read_storage_region_rgb(min_x, min_y, storage_width, storage_height)?;
        let mut upright = Vec::with_capacity(width * height * 3);
        for y in y0..y0 + height {
            for x in x0..x0 + width {
                let (storage_x, storage_y) = upright_to_storage_pixel(
                    self.storage_orientation,
                    self.width,
                    self.height,
                    x,
                    y,
                );
                let index =
                    ((storage_y - min_y) * storage_width + (storage_x - min_x)) * 3;
                upright.extend_from_slice(&storage[index..index + 3]);
            }
        }
        Ok(upright)
    }

    fn load_tile(&mut self, tile_x: usize, tile_y: usize) -> Result<LinearTile, String> {
        let x0 = tile_x * LINEAR_TILE_EDGE;
        let y0 = tile_y * LINEAR_TILE_EDGE;
        if x0 >= self.width || y0 >= self.height {
            return Err(format!("tile ({tile_x}, {tile_y}) outside the image"));
        }
        let tile_width = (self.width - x0).min(LINEAR_TILE_EDGE);
        let tile_height = (self.height - y0).min(LINEAR_TILE_EDGE);
        let rgb = self.read_region_rgb(x0, y0, tile_width, tile_height)?;
        let pixels = self
            .converter
            .convert(&rgb)
            .map_err(|error| error.to_string())?;
        Ok(LinearTile {
            used: 0,
            width: tile_width,
            pixels,
        })
    }

    fn load_prefilter_tile(
        &mut self,
        level: usize,
        tile_x: usize,
        tile_y: usize,
    ) -> Result<LinearTile, String> {
        let info = self
            .prefilter_levels
            .get(level)
            .ok_or_else(|| format!("prefilter level {level} is unavailable"))?
            .info;
        let x0 = tile_x * LINEAR_TILE_EDGE;
        let y0 = tile_y * LINEAR_TILE_EDGE;
        if x0 >= info.width || y0 >= info.height {
            return Err(format!(
                "prefilter level {level} tile ({tile_x}, {tile_y}) outside the image"
            ));
        }
        let tile_width = (info.width - x0).min(LINEAR_TILE_EDGE);
        let tile_height = (info.height - y0).min(LINEAR_TILE_EDGE);
        let source_x0 = (x0 as f64 * info.scale_x).floor() as usize;
        let source_x1 = (((x0 + tile_width) as f64 * info.scale_x).ceil() as usize).min(self.width);
        if source_x1 <= source_x0 {
            return Err(format!(
                "prefilter level {level} tile ({tile_x}, {tile_y}) has no source region"
            ));
        }
        let region_width = source_x1 - source_x0;
        let x_parts: Vec<Vec<(usize, f32)>> = (0..tile_width)
            .map(|x| {
                area_weights(
                    (x0 + x) as f64 * info.scale_x,
                    info.scale_x,
                    source_x0,
                    source_x1,
                )
            })
            .collect();
        let mut pixels = Vec::with_capacity(tile_width * tile_height);
        let source_rows_by_memory = (PREFILTER_BAND_BYTES
            / (region_width.max(1) * 3 * std::mem::size_of::<f32>()))
            .max(1);
        let max_band_rows = ((source_rows_by_memory as f64) / info.scale_y)
            .floor()
            .max(1.0) as usize;
        let mut row_base = 0;
        while row_base < tile_height {
            let band_rows = (tile_height - row_base)
                .min(PREFILTER_BAND_ROWS)
                .min(max_band_rows);
            let source_y0 = ((y0 + row_base) as f64 * info.scale_y).floor() as usize;
            let source_y1 = (((y0 + row_base + band_rows) as f64 * info.scale_y).ceil() as usize)
                .min(self.height);
            if source_y1 <= source_y0 {
                return Err(format!(
                    "prefilter level {level} tile ({tile_x}, {tile_y}) has no source rows"
                ));
            }
            let region_height = source_y1 - source_y0;
            let rgb = self.read_region_rgb(source_x0, source_y0, region_width, region_height)?;
            let linear = self
                .converter
                .convert(&rgb)
                .map_err(|error| error.to_string())?;
            for band_row in 0..band_rows {
                let y_parts = area_weights(
                    (y0 + row_base + band_row) as f64 * info.scale_y,
                    info.scale_y,
                    source_y0,
                    source_y1,
                );
                for x_parts in &x_parts {
                    let mut sum = [0.0_f32; 3];
                    for &(source_y, weight_y) in &y_parts {
                        for &(source_x, weight_x) in x_parts {
                            let pixel = linear[source_y * region_width + source_x];
                            let weight = weight_x * weight_y;
                            sum[0] += pixel[0] * weight;
                            sum[1] += pixel[1] * weight;
                            sum[2] += pixel[2] * weight;
                        }
                    }
                    pixels.push(sum);
                }
            }
            row_base += band_rows;
        }
        Ok(LinearTile {
            used: 0,
            width: tile_width,
            pixels,
        })
    }
}

impl LinearSource for LinearTileCache {
    fn width(&self) -> usize {
        self.width
    }

    fn height(&self) -> usize {
        self.height
    }

    fn prefilter_levels(&self) -> Vec<PrefilterLevel> {
        self.prefilter_levels
            .iter()
            .map(|level| level.info)
            .collect()
    }

    fn sample(&mut self, x: usize, y: usize) -> Result<[f32; 3], String> {
        if x >= self.width || y >= self.height {
            return Err(format!("source sample ({x}, {y}) outside the image"));
        }
        let tile_x = x / LINEAR_TILE_EDGE;
        let tile_y = y / LINEAR_TILE_EDGE;
        let index = tile_y * self.tiles_x + tile_x;
        self.clock = self.clock.wrapping_add(1);
        let now = self.clock;
        let local_x = x - tile_x * LINEAR_TILE_EDGE;
        let local_y = y - tile_y * LINEAR_TILE_EDGE;
        if let Some(tile) = self.tiles[index].as_mut() {
            tile.used = now;
            return Ok(tile.pixels[local_y * tile.width + local_x]);
        }

        let mut tile = self.load_tile(tile_x, tile_y)?;
        tile.used = now;
        let pixel = tile.pixels[local_y * tile.width + local_x];
        if self.tile_count >= self.capacity {
            if let Some((oldest, _)) = self
                .tiles
                .iter()
                .enumerate()
                .filter_map(|(index, tile)| tile.as_ref().map(|tile| (index, tile.used)))
                .min_by_key(|(_, used)| *used)
            {
                self.tiles[oldest] = None;
                self.tile_count -= 1;
            }
        }
        self.tiles[index] = Some(tile);
        self.tile_count += 1;
        Ok(pixel)
    }

    fn sample_prefilter(
        &mut self,
        level: usize,
        x: usize,
        y: usize,
    ) -> Result<[f32; 3], String> {
        let info = self
            .prefilter_levels
            .get(level)
            .ok_or_else(|| format!("prefilter level {level} is unavailable"))?
            .info;
        if x >= info.width || y >= info.height {
            return Err(format!(
                "prefilter level {level} sample ({x}, {y}) outside the image"
            ));
        }
        let tiles_x = self.prefilter_levels[level].tiles_x;
        let tile_x = x / LINEAR_TILE_EDGE;
        let tile_y = y / LINEAR_TILE_EDGE;
        let index = tile_y * tiles_x + tile_x;
        self.clock = self.clock.wrapping_add(1);
        let now = self.clock;
        let local_x = x - tile_x * LINEAR_TILE_EDGE;
        let local_y = y - tile_y * LINEAR_TILE_EDGE;
        if let Some(tile) = self.prefilter_levels[level].tiles[index].as_mut() {
            tile.used = now;
            return Ok(tile.pixels[local_y * tile.width + local_x]);
        }

        let mut tile = self.load_prefilter_tile(level, tile_x, tile_y)?;
        tile.used = now;
        let pixel = tile.pixels[local_y * tile.width + local_x];
        if self.prefilter_tile_count >= self.prefilter_capacity {
            let mut oldest: Option<(usize, usize, u64)> = None;
            for (level_index, cache) in self.prefilter_levels.iter().enumerate() {
                for (tile_index, tile) in cache.tiles.iter().enumerate() {
                    if let Some(tile) = tile {
                        if oldest.map_or(true, |(_, _, used)| tile.used < used) {
                            oldest = Some((level_index, tile_index, tile.used));
                        }
                    }
                }
            }
            if let Some((level_index, tile_index, _)) = oldest {
                self.prefilter_levels[level_index].tiles[tile_index] = None;
                self.prefilter_tile_count -= 1;
            }
        }
        self.prefilter_levels[level].tiles[index] = Some(tile);
        self.prefilter_tile_count += 1;
        Ok(pixel)
    }
}

pub(crate) fn linear_to_srgb8(value: f32) -> u8 {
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
    let mut started = start_jpeg_encoder_v1(width as usize, height as usize)?;
    write_jpeg_scanlines_v1(&mut started, &rgb)?;
    finish_jpeg_encoder_v1(started)
}

pub(crate) fn start_jpeg_encoder_v1(
    width: usize,
    height: usize,
) -> Result<mozjpeg::compress::CompressStarted<Vec<u8>>, ImageError> {
    let width = u16::try_from(width).map_err(|_| ImageError::DimensionTooLarge)?;
    let height = u16::try_from(height).map_err(|_| ImageError::DimensionTooLarge)?;
    let started = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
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
        Ok::<_, String>(started)
    }));
    match started {
        Ok(Ok(started)) => Ok(started),
        Ok(Err(error)) => Err(ImageError::Encode(error)),
        Err(_) => Err(ImageError::Encode("the JPEG encoder aborted".into())),
    }
}

pub(crate) fn write_jpeg_scanlines_v1(
    started: &mut mozjpeg::compress::CompressStarted<Vec<u8>>,
    rgb: &[u8],
) -> Result<(), ImageError> {
    let written = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        started.write_scanlines(rgb).map_err(|e| e.to_string())
    }));
    match written {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) => Err(ImageError::Encode(error)),
        Err(_) => Err(ImageError::Encode("the JPEG encoder aborted".into())),
    }
}

pub(crate) fn finish_jpeg_encoder_v1(
    started: mozjpeg::compress::CompressStarted<Vec<u8>>,
) -> Result<Vec<u8>, ImageError> {
    let finished = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        started.finish().map_err(|e| e.to_string())
    }));
    match finished {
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
/// Decode and source-cache setup are checked before rendering; EWA render
/// checks cancellation before every output row. Source tiles are converted
/// from the cached RGB8 decode on demand, so no full f32 source is retained.
pub fn render_jpeg_pixels_with_progress(
    geometry: &PanoGeometry,
    view: &View,
    source_jpeg: &[u8],
    progress: &mut dyn FnMut(f32),
    cancelled: &dyn Fn() -> bool,
) -> Result<Vec<u8>, ImageError> {
    render_jpeg_pixels_with_progress_context(
        geometry,
        view,
        source_jpeg,
        None,
        progress,
        cancelled,
    )
}

/// Render output in independent 512x512 tiles into a raw RGB8 temp file, then
/// stream that file through the JPEG encoder in row order. Sequential worker
/// execution is used here; the tile partition matches the planned parallel
/// worker layout and preserves byte-identical JPEG output.
fn encode_tiled_output(
    geometry: &PanoGeometry,
    view: &View,
    plan: &OutputPlan,
    mut source: LinearTileCache,
    scratch_dir: &Path,
    progress: &mut dyn FnMut(f32),
    cancelled: &dyn Fn() -> bool,
) -> Result<Vec<u8>, ImageError> {
    let width = plan.width as usize;
    let height = plan.height as usize;
    let mut output = create_temp_output_file(scratch_dir).map_err(ImageError::Scratch)?;
    output
        .file
        .set_len((width as u64) * (height as u64) * 3)
        .map_err(|error| ImageError::Scratch(error.to_string()))?;
    let tiles_x = width.div_ceil(LINEAR_TILE_EDGE);
    let tiles_y = height.div_ceil(LINEAR_TILE_EDGE);
    let tile_count = (tiles_x * tiles_y) as f32;
    let failed = Cell::new(false);
    let write_error: RefCell<Option<String>> = RefCell::new(None);
    let mut rgb_row = Vec::new();
    let mut tile_index = 0usize;
    for tile_y in 0..tiles_y {
        for tile_x in 0..tiles_x {
            if cancelled() {
                return Err(ImageError::Cancelled);
            }
            let x0 = tile_x * LINEAR_TILE_EDGE;
            let x1 = (x0 + LINEAR_TILE_EDGE).min(width);
            let y0 = tile_y * LINEAR_TILE_EDGE;
            let y1 = (y0 + LINEAR_TILE_EDGE).min(height);
            let mut sink = |output_y: usize, row: &[[f32; 3]]| {
                if failed.get() {
                    return;
                }
                rgb_row.clear();
                for pixel in row {
                    rgb_row.push(linear_to_srgb8(pixel[0]));
                    rgb_row.push(linear_to_srgb8(pixel[1]));
                    rgb_row.push(linear_to_srgb8(pixel[2]));
                }
                let offset = ((output_y * width + x0) * 3) as u64;
                let result = output
                    .file
                    .seek(SeekFrom::Start(offset))
                    .and_then(|_| output.file.write_all(&rgb_row));
                if let Err(error) = result {
                    *write_error.borrow_mut() = Some(error.to_string());
                    failed.set(true);
                }
            };
            let cancel_render = || cancelled() || failed.get();
            let render_result = render_ewa_region_with_source_progress(
                geometry,
                view,
                plan,
                &mut source,
                x0,
                x1,
                y0,
                y1,
                &mut sink,
                &mut |fraction| {
                    progress(0.25 + ((tile_index as f32) + fraction) / tile_count * 0.60);
                },
                &cancel_render,
            );
            drop(sink);
            if let Some(error) = write_error.borrow_mut().take() {
                return Err(ImageError::Scratch(error));
            }
            render_result.map_err(|error| match error {
                ResampleError::Cancelled => ImageError::Cancelled,
                other => ImageError::Resample(other),
            })?;
            tile_index += 1;
        }
    }
    output
        .file
        .flush()
        .map_err(|error| ImageError::Scratch(error.to_string()))?;
    if cancelled() {
        return Err(ImageError::Cancelled);
    }
    progress(0.85);
    drop(source);
    let mut encoder = start_jpeg_encoder_v1(width, height)?;
    output
        .file
        .seek(SeekFrom::Start(0))
        .map_err(|error| ImageError::Scratch(error.to_string()))?;
    const ENCODE_ROWS: usize = 8;
    let mut chunk = vec![0u8; ENCODE_ROWS * width * 3];
    let mut encoded_rows = 0usize;
    while encoded_rows < height {
        if cancelled() {
            return Err(ImageError::Cancelled);
        }
        let rows = ENCODE_ROWS.min(height - encoded_rows);
        let bytes = rows * width * 3;
        output
            .file
            .read_exact(&mut chunk[..bytes])
            .map_err(|error| ImageError::Scratch(error.to_string()))?;
        write_jpeg_scanlines_v1(&mut encoder, &chunk[..bytes])?;
        encoded_rows += rows;
        progress(0.85 + (encoded_rows as f32 / height as f32) * 0.09);
    }
    let encoded = finish_jpeg_encoder_v1(encoder)?;
    if cancelled() {
        return Err(ImageError::Cancelled);
    }
    progress(0.95);
    Ok(encoded)
}

fn render_jpeg_pixels_with_progress_context(
    geometry: &PanoGeometry,
    view: &View,
    source_jpeg: &[u8],
    scratch_dir: Option<&Path>,
    progress: &mut dyn FnMut(f32),
    cancelled: &dyn Fn() -> bool,
) -> Result<Vec<u8>, ImageError> {
    if cancelled() {
        return Err(ImageError::Cancelled);
    }
    progress(0.0);
    let plan = geometry
        .plan_output(view)
        .ok_or(ImageError::Resample(ResampleError::NoOutputPlan))?;
    validate_output_dimensions(plan.width, plan.height)?;
    let icc = probe_jpeg(source_jpeg)?.icc_profile;
    let orientation = geometry.exif_orientation;
    let normalized_orientation = if orientation == 0 { 1 } else { orientation };
    let can_stream = (1..=8).contains(&normalized_orientation);
    let prefilter_levels = if can_stream && scratch_dir.is_some() {
        prefilter_levels_for(geometry.source_w as usize, geometry.source_h as usize)
    } else {
        Vec::new()
    };
    let (scratch_rows, scratch_columns) = if can_stream && scratch_dir.is_some() {
        match needed_source_rect(
            geometry,
            view,
            &plan,
            &prefilter_levels,
            LINEAR_TILE_EDGE,
            cancelled,
        ) {
            Ok(Some((min_x, max_x, min_y, max_y))) => {
                let x0 = (min_x / LINEAR_TILE_EDGE) * LINEAR_TILE_EDGE;
                let x1 = (((max_x / LINEAR_TILE_EDGE) + 1) * LINEAR_TILE_EDGE)
                    .min(geometry.source_w as usize);
                let y0 = (min_y / LINEAR_TILE_EDGE) * LINEAR_TILE_EDGE;
                let y1 = (((max_y / LINEAR_TILE_EDGE) + 1) * LINEAR_TILE_EDGE)
                    .min(geometry.source_h as usize);
                let upright_width = geometry.source_w as usize;
                let upright_height = geometry.source_h as usize;
                let corners = [
                    (x0, y0),
                    (x1 - 1, y0),
                    (x0, y1 - 1),
                    (x1 - 1, y1 - 1),
                ];
                let mut left = usize::MAX;
                let mut right = 0usize;
                let mut top = usize::MAX;
                let mut bottom = 0usize;
                for (x, y) in corners {
                    let (storage_x, storage_y) = upright_to_storage_pixel(
                        normalized_orientation,
                        upright_width,
                        upright_height,
                        x,
                        y,
                    );
                    left = left.min(storage_x);
                    right = right.max(storage_x + 1);
                    top = top.min(storage_y);
                    bottom = bottom.max(storage_y + 1);
                }
                (Some((top, bottom)), Some((left, right)))
            }
            Ok(None) => (None, None),
            Err(ResampleError::Cancelled) => return Err(ImageError::Cancelled),
            Err(error) => return Err(ImageError::Resample(error)),
        }
    } else {
        (None, None)
    };
    let mut temp_source: Option<SourceScratch> = None;
    if can_stream {
        if let Some(directory) = scratch_dir {
            match decode_jpeg_to_tile_file(
                source_jpeg,
                directory,
                scratch_rows,
                scratch_columns,
            ) {
                Ok(scratch) => temp_source = Some(scratch),
                Err(_) if cancelled() => return Err(ImageError::Cancelled),
                Err(_) => {
                    // A scratch-file failure falls back to the established
                    // full-image decode so this cache remains an optimisation.
                }
            }
        }
    }
    let (width, height, decoded_source) = if let Some(scratch) = temp_source.as_ref() {
        let (upright_width, upright_height) = upright_image_size(
            scratch.width as usize,
            scratch.height as usize,
            normalized_orientation,
        );
        (upright_width as u32, upright_height as u32, None)
    } else {
        let decoded = decode_upright_jpeg(source_jpeg, orientation)?;
        (decoded.width, decoded.height, Some(decoded))
    };
    if width != geometry.source_w || height != geometry.source_h {
        return Err(ImageError::DimensionMismatch {
            actual_w: width,
            actual_h: height,
            expected_w: geometry.source_w,
            expected_h: geometry.source_h,
        });
    }
    if cancelled() {
        return Err(ImageError::Cancelled);
    }
    progress(0.15);
    let used_tile_scratch = temp_source.is_some();
    let mut source = match (temp_source, decoded_source) {
        (Some(scratch), _) => {
            LinearTileCache::from_tile_file(
                scratch,
                normalized_orientation,
                icc.as_deref(),
            )?
        }
        (None, Some(decoded)) => LinearTileCache::new(decoded, icc.as_deref())?,
        (None, None) => unreachable!(),
    };
    if cancelled() {
        return Err(ImageError::Cancelled);
    }
    progress(0.25);
    if let (Some(directory), true) = (scratch_dir, used_tile_scratch) {
        return encode_tiled_output(
            geometry,
            view,
            &plan,
            source,
            directory,
            progress,
            cancelled,
        );
    }
    let mut encoder = start_jpeg_encoder_v1(plan.width as usize, plan.height as usize)?;
    let failed = Cell::new(false);
    let encoder_error: RefCell<Option<String>> = RefCell::new(None);
    let mut rgb_row = Vec::with_capacity(plan.width as usize * 3);
    let mut sink = |_output_y: usize, row: &[[f32; 3]]| {
        if failed.get() {
            return;
        }
        rgb_row.clear();
        for pixel in row {
            rgb_row.push(linear_to_srgb8(pixel[0]));
            rgb_row.push(linear_to_srgb8(pixel[1]));
            rgb_row.push(linear_to_srgb8(pixel[2]));
        }
        if let Err(error) = write_jpeg_scanlines_v1(&mut encoder, &rgb_row) {
            *encoder_error.borrow_mut() = Some(match error {
                ImageError::Encode(message) => message,
                other => other.to_string(),
            });
            failed.set(true);
        }
    };
    let cancel_render = || cancelled() || failed.get();
    let render_result = render_ewa_rows_with_source_progress(
        geometry,
        view,
        &plan,
        &mut source,
        &mut sink,
        &mut |fraction| progress(0.25 + fraction * 0.60),
        &cancel_render,
    );
    drop(source);
    drop(sink);
    if let Some(error) = encoder_error.into_inner() {
        return Err(ImageError::Encode(error));
    }
    render_result.map_err(|error| match error {
        ResampleError::Cancelled => ImageError::Cancelled,
        other => ImageError::Resample(other),
    })?;
    progress(0.85);
    if cancelled() {
        return Err(ImageError::Cancelled);
    }
    let encoded = finish_jpeg_encoder_v1(encoder)?;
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
    export_jpeg_with_progress_context(
        geometry,
        view,
        source_jpeg,
        None,
        progress,
        cancelled,
    )
}

/// Export with an optional scratch directory for a streamed RGB8 source
/// cache. Scratch files are decoded in stored orientation for all EXIF
/// orientations; the tile cache applies the orientation while reading.
/// Scratch-file failures fall back to the established in-memory decode.
pub fn export_jpeg_with_progress_scratch(
    geometry: &PanoGeometry,
    view: &View,
    source_jpeg: &[u8],
    scratch_dir: Option<&Path>,
    progress: &mut dyn FnMut(f32),
    cancelled: &dyn Fn() -> bool,
) -> Result<Vec<u8>, ImageError> {
    export_jpeg_with_progress_context(
        geometry,
        view,
        source_jpeg,
        scratch_dir,
        progress,
        cancelled,
    )
}

fn export_jpeg_with_progress_context(
    geometry: &PanoGeometry,
    view: &View,
    source_jpeg: &[u8],
    scratch_dir: Option<&Path>,
    progress: &mut dyn FnMut(f32),
    cancelled: &dyn Fn() -> bool,
) -> Result<Vec<u8>, ImageError> {
    let encoded = render_jpeg_pixels_with_progress_context(
        geometry,
        view,
        source_jpeg,
        scratch_dir,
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
    let probe = probe_jpeg(bytes)?;
    validate_decode_dimensions(probe.width, probe.height)?;
    let source_long_edge = probe.width.max(probe.height);
    let scale_num = if source_long_edge <= max_edge {
        8
    } else {
        let needed = (u64::from(max_edge) * 8 + u64::from(source_long_edge) - 1)
            / u64::from(source_long_edge);
        needed.clamp(1, 8) as u8
    };
    let icc = probe.icc_profile;
    let source = decode_scaled_upright_jpeg(bytes, orientation, scale_num)?;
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

    fn box_average(
        image: &LinearImage,
        x0: f64,
        y0: f64,
        scale_x: f64,
        scale_y: f64,
    ) -> [f32; 3] {
        let x1 = x0 + scale_x;
        let y1 = y0 + scale_y;
        let mut sum = [0.0_f64; 3];
        let mut total = 0.0_f64;
        for cell_y in y0.floor() as usize..y1.ceil() as usize {
            let wy = (y1.min((cell_y + 1) as f64) - y0.max(cell_y as f64)).max(0.0);
            if wy <= 0.0 || cell_y >= image.height {
                continue;
            }
            for cell_x in x0.floor() as usize..x1.ceil() as usize {
                let wx = (x1.min((cell_x + 1) as f64) - x0.max(cell_x as f64)).max(0.0);
                if wx <= 0.0 || cell_x >= image.width {
                    continue;
                }
                let pixel = image.pixels[cell_y * image.width + cell_x];
                let weight = wx * wy;
                sum[0] += pixel[0] as f64 * weight;
                sum[1] += pixel[1] as f64 * weight;
                sum[2] += pixel[2] as f64 * weight;
                total += weight;
            }
        }
        if total > 0.0 {
            [(sum[0] / total) as f32, (sum[1] / total) as f32, (sum[2] / total) as f32]
        } else {
            [0.0; 3]
        }
    }

    struct PyramidReferenceSource {
        base: LinearImage,
        levels: Vec<LinearImage>,
        prefilter_calls: usize,
    }

    impl crate::resample::LinearSource for PyramidReferenceSource {
        fn width(&self) -> usize {
            self.base.width
        }

        fn height(&self) -> usize {
            self.base.height
        }

        fn sample(&mut self, x: usize, y: usize) -> Result<[f32; 3], String> {
            Ok(self.base.pixels[y * self.base.width + x])
        }

        fn prefilter_levels(&self) -> Vec<crate::resample::PrefilterLevel> {
            self.levels
                .iter()
                .map(|level| crate::resample::PrefilterLevel {
                    width: level.width,
                    height: level.height,
                    scale_x: self.base.width as f64 / level.width as f64,
                    scale_y: self.base.height as f64 / level.height as f64,
                })
                .collect()
        }

        fn sample_prefilter(
            &mut self,
            level: usize,
            x: usize,
            y: usize,
        ) -> Result<[f32; 3], String> {
            self.prefilter_calls += 1;
            let level = &self.levels[level];
            Ok(level.pixels[y * level.width + x])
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

    fn patch_sof_dimensions(mut jpeg: Vec<u8>, width: u16, height: u16) -> Vec<u8> {
        let mut pos = 2usize;
        while pos + 4 <= jpeg.len() {
            assert_eq!(jpeg[pos], 0xFF, "expected a marker");
            while pos < jpeg.len() && jpeg[pos] == 0xFF {
                pos += 1;
            }
            let marker = jpeg[pos];
            pos += 1;
            if marker == 0xDA || marker == 0xD9 {
                break;
            }
            if marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
                continue;
            }
            let length = u16::from_be_bytes([jpeg[pos], jpeg[pos + 1]]) as usize;
            if marker == 0xC0 || marker == 0xC2 {
                let payload_start = pos + 2;
                jpeg[payload_start + 1..payload_start + 3].copy_from_slice(&height.to_be_bytes());
                jpeg[payload_start + 3..payload_start + 5].copy_from_slice(&width.to_be_bytes());
                return jpeg;
            }
            pos += length;
        }
        panic!("no SOF marker found");
    }

    #[test]
    fn oversized_source_is_rejected_before_scanline_allocation() {
        validate_decode_dimensions(10_000, 10_000).unwrap();
        assert!(matches!(
            validate_decode_dimensions(10_001, 10_000),
            Err(ImageError::SourceTooLarge { max_pixels, .. }) if max_pixels == MAX_DECODE_PIXELS
        ));

        let jpeg = encode_jpeg_v1(&LinearImage::constant(64, 32, [0.2, 0.5, 0.8])).unwrap();
        let huge = patch_sof_dimensions(jpeg, 10_001, 10_000);
        let error = decode_upright_jpeg(&huge, 1).unwrap_err();
        assert!(matches!(error, ImageError::SourceTooLarge { .. }));
    }

    #[test]
    fn oversized_output_plan_is_rejected_before_decode() {
        validate_output_dimensions(10_000, 10_000).unwrap();
        assert!(matches!(
            validate_output_dimensions(10_001, 10_000),
            Err(ImageError::OutputTooLarge { max_pixels, .. }) if max_pixels == MAX_OUTPUT_PIXELS
        ));

        let mut geometry = geometry_for(320, 160);
        geometry.full_w = 110_000.0;
        geometry.full_h = 55_000.0;
        let view = View::from_euler(0.0, 0.0, 0.0, 90.0_f64.to_radians(), Aspect::R16x9);
        let plan = geometry.plan_output(&view).unwrap();
        assert!(
            plan.width as u64 * plan.height as u64 > MAX_OUTPUT_PIXELS,
            "the selected geometry did not produce an oversized plan"
        );

        let jpeg = encode_jpeg_v1(&LinearImage::constant(320, 160, [0.2, 0.5, 0.8])).unwrap();
        let error = render_jpeg_pixels(&geometry, &view, &jpeg).unwrap_err();
        assert!(matches!(error, ImageError::OutputTooLarge { .. }));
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
    fn preview_uses_scaled_decode_and_preserves_orientation() {
        let source = LinearImage::constant(128, 64, [0.2, 0.5, 0.8]);
        let jpeg = encode_jpeg_v1(&source).unwrap();
        let preview = decode_preview_rgba(&jpeg, 6, 32).unwrap();
        assert_eq!((preview.width, preview.height), (16, 32));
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

    #[test]
    fn tiled_export_cancellation_removes_source_and_output_scratch() {
        let geometry = geometry_for(320, 160);
        let view = View::from_euler(0.0, 0.0, 0.0, 90.0_f64.to_radians(), Aspect::R16x9);
        let source = LinearImage::constant(320, 160, [0.2, 0.5, 0.8]);
        let jpeg = encode_jpeg_v1(&source).unwrap();
        let directory = scratch_test_dir("tiled-cancel");
        let stop = AtomicBool::new(false);
        let mut calls = 0;
        let mut progress = |fraction: f32| {
            calls += 1;
            if fraction > 0.3 {
                stop.store(true, Ordering::Relaxed);
            }
        };
        let cancel = || stop.load(Ordering::Relaxed);
        let error = export_jpeg_with_progress_scratch(
            &geometry,
            &view,
            &jpeg,
            Some(&directory),
            &mut progress,
            &cancel,
        )
        .expect_err("tiled export should stop when cancelled");
        assert!(matches!(error, ImageError::Cancelled));
        assert!(calls > 3);
        assert!(stop.load(Ordering::Relaxed));
        assert!(std::fs::read_dir(&directory).unwrap().next().is_none());
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn linear_tile_cache_matches_full_conversion_across_tiles() {
        use crate::resample::LinearSource as _;

        let width = 520usize;
        let height = 520usize;
        let mut rgb = Vec::with_capacity(width * height * 3);
        for y in 0..height {
            for x in 0..width {
                let value = ((x * 17 + y * 29) % 256) as u8;
                rgb.extend_from_slice(&[
                    value,
                    value.wrapping_add(31),
                    value.wrapping_add(73),
                ]);
            }
        }
        let decoded = DecodedImage {
            width: width as u32,
            height: height as u32,
            rgb,
        };
        let icc = srgb_profile_icc().unwrap();
        let full = decoded.to_linear_srgb_managed(Some(&icc)).unwrap();
        let mut cache = LinearTileCache::new(decoded, Some(&icc)).unwrap();
        cache.capacity = 2;
        for y in [0, 1, 255, 511, 512, 519] {
            for x in [0, 1, 255, 511, 512, 519] {
                let actual = cache.sample(x, y).unwrap();
                let expected = full.pixels[y * width + x];
                assert_eq!(actual, expected, "tile cache mismatch at ({x}, {y})");
            }
        }
        assert!(cache.tile_count <= cache.capacity);
    }

    #[test]
    fn tile_source_render_matches_full_linear_reference() {
        let geometry = geometry_for(160, 80);
        let view = View::from_euler(0.0, 0.0, 0.0, 90.0_f64.to_radians(), Aspect::R16x9);
        let mut source = LinearImage::new(160, 80);
        for y in 0..80 {
            for x in 0..160 {
                source.pixels[y * 160 + x] = [
                    x as f32 / 160.0,
                    y as f32 / 80.0,
                    ((x * 3 + y * 5) % 256) as f32 / 255.0,
                ];
            }
        }
        let jpeg = encode_jpeg_v1(&source).unwrap();
        let icc = probe_jpeg(&jpeg).unwrap().icc_profile;
        let decoded = decode_upright_jpeg(&jpeg, 1).unwrap();
        let full = decoded.to_linear_srgb_managed(icc.as_deref()).unwrap();
        let expected = crate::resample::render_ewa(&geometry, &view, &full).unwrap();
        let mut cache = LinearTileCache::new(decoded, icc.as_deref()).unwrap();
        let actual = render_ewa_with_source_progress(
            &geometry,
            &view,
            &mut cache,
            &mut |_| {},
            &|| false,
        )
        .unwrap();
        assert_eq!(expected, actual);
    }

    #[test]
    fn streamed_export_matches_full_render_and_encode_reference() {
        let geometry = geometry_for(160, 80);
        let view = View::from_euler(0.0, 0.0, 0.0, 90.0_f64.to_radians(), Aspect::R16x9);
        let mut source = LinearImage::new(160, 80);
        for y in 0..80 {
            for x in 0..160 {
                source.pixels[y * 160 + x] = [
                    x as f32 / 160.0,
                    y as f32 / 80.0,
                    ((x * 3 + y * 5) % 256) as f32 / 255.0,
                ];
            }
        }
        let jpeg = encode_jpeg_v1(&source).unwrap();
        let icc = probe_jpeg(&jpeg).unwrap().icc_profile;
        let decoded = decode_upright_jpeg(&jpeg, 1).unwrap();
        let full = decoded.to_linear_srgb_managed(icc.as_deref()).unwrap();
        let expected = encode_jpeg_v1(
            &crate::resample::render_ewa(&geometry, &view, &full).unwrap(),
        )
        .unwrap();
        let actual = render_jpeg_pixels(&geometry, &view, &jpeg).unwrap();
        assert_eq!(actual, expected);
    }

    fn scratch_test_dir(label: &str) -> std::path::PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "un360-{label}-{}-{stamp}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn full_source_scratch_contains_all_tiles() {
        let source = LinearImage::constant(600, 540, [0.2, 0.4, 0.6]);
        let jpeg = encode_jpeg_v1(&source).unwrap();
        let directory = scratch_test_dir("tiles-full");
        let scratch = decode_jpeg_to_tile_file(&jpeg, &directory, None, None).unwrap();
        assert_eq!((scratch.width, scratch.height), (600, 540));
        assert_eq!(scratch.tiles_x, 2);
        assert_eq!(
            scratch.tile_slots,
            vec![Some(0), Some(1), Some(2), Some(3)]
        );
        assert_eq!(
            std::fs::metadata(&scratch.file.path).unwrap().len(),
            (4 * SOURCE_TILE_BYTES) as u64
        );
        let path = scratch.file.path.clone();
        drop(scratch);
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn source_scratch_contains_only_needed_tiles() {
        use crate::resample::LinearSource as _;

        let source = LinearImage::constant(600, 540, [0.2, 0.4, 0.6]);
        let jpeg = encode_jpeg_v1(&source).unwrap();
        let expected = decode_upright_jpeg(&jpeg, 1).unwrap().to_linear_srgb();
        let directory = scratch_test_dir("tiles-needed");
        let scratch = decode_jpeg_to_tile_file(
            &jpeg,
            &directory,
            Some((520, 540)),
            Some((520, 600)),
        )
        .unwrap();
        assert_eq!(scratch.tile_slots, vec![None, None, None, Some(0)]);
        assert_eq!(
            std::fs::metadata(&scratch.file.path).unwrap().len(),
            SOURCE_TILE_BYTES as u64
        );
        let mut cache = LinearTileCache::from_tile_file(scratch, 1, None).unwrap();
        let actual = cache.sample(530, 530).unwrap();
        let wanted = expected.pixels[530 * 600 + 530];
        for channel in 0..3 {
            assert!((actual[channel] - wanted[channel]).abs() < 1e-5);
        }
        assert!(cache.sample(0, 0).is_err());
        drop(cache);
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn stale_source_and_output_scratch_is_removed_but_fresh_or_unrelated_files_remain() {
        let directory = scratch_test_dir("sweep");
        let stale = directory.join("un360-source-0-1.rgb");
        let fresh = directory.join("un360-source-0-2.rgb");
        let stale_output = directory.join("un360-output-0-3.rgb");
        let fresh_output = directory.join("un360-output-0-4.rgb");
        let unrelated = directory.join("keep.rgb");
        for path in [&stale, &fresh, &stale_output, &fresh_output, &unrelated] {
            std::fs::write(path, b"x").unwrap();
        }
        let old = std::time::SystemTime::now()
            - std::time::Duration::from_secs(48 * 60 * 60);
        for path in [&stale, &stale_output] {
            OpenOptions::new()
                .write(true)
                .open(path)
                .unwrap()
                .set_modified(old)
                .unwrap();
        }
        cleanup_stale_source_scratch(&directory);
        assert!(!stale.exists());
        assert!(fresh.exists());
        assert!(stale_output.exists());
        assert!(fresh_output.exists());
        assert!(unrelated.exists());
        cleanup_stale_output_scratch(&directory);
        assert!(!stale_output.exists());
        assert!(fresh_output.exists());
        assert!(unrelated.exists());
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn scratch_cache_matches_upright_decode_for_every_orientation() {
        use crate::resample::LinearSource as _;

        let width = 520usize;
        let height = 300usize;
        let mut source = LinearImage::new(width, height);
        for y in 0..height {
            for x in 0..width {
                source.pixels[y * width + x] = [
                    x as f32 / width as f32,
                    y as f32 / height as f32,
                    ((x * 7 + y * 11) % 256) as f32 / 255.0,
                ];
            }
        }
        let jpeg = encode_jpeg_v1(&source).unwrap();
        for orientation in 1..=8 {
            let expected = decode_upright_jpeg(&jpeg, orientation).unwrap();
            let expected_linear = expected.to_linear_srgb();
            let directory = scratch_test_dir(&format!("orientation-{orientation}"));
            let scratch = decode_jpeg_to_tile_file(&jpeg, &directory, None, None).unwrap();
            let mut cache = LinearTileCache::from_tile_file(scratch, orientation, None).unwrap();
            assert_eq!(
                (cache.width, cache.height),
                (expected.width as usize, expected.height as usize),
                "orientation {orientation} produced the wrong cache dimensions"
            );
            for y in 0..cache.height {
                for x in 0..cache.width {
                    let actual = cache.sample(x, y).unwrap();
                    let wanted = expected_linear.pixels[y * cache.width + x];
                    for channel in 0..3 {
                        assert!(
                            (actual[channel] - wanted[channel]).abs() < 1e-5,
                            "orientation {orientation} mismatch at ({x}, {y}) channel {channel}: {actual:?} vs {wanted:?}"
                        );
                    }
                }
            }
            drop(cache);
            let _ = std::fs::remove_dir_all(&directory);
        }
    }

    #[test]
    fn scratch_export_matches_in_memory_and_cleans_up() {
        let geometry = geometry_for(320, 160);
        let view = View::from_euler(0.0, 0.0, 0.0, 90.0_f64.to_radians(), Aspect::R16x9);
        let mut source = LinearImage::new(320, 160);
        for y in 0..160 {
            for x in 0..320 {
                source.pixels[y * 320 + x] = [
                    x as f32 / 320.0,
                    y as f32 / 160.0,
                    ((x * 7 + y * 11) % 256) as f32 / 255.0,
                ];
            }
        }
        let jpeg = encode_jpeg_v1(&source).unwrap();
        let baseline = export_jpeg(&geometry, &view, &jpeg).unwrap();
        let directory = scratch_test_dir("export");
        let scratch = export_jpeg_with_progress_scratch(
            &geometry,
            &view,
            &jpeg,
            Some(&directory),
            &mut |_| {},
            &|| false,
        )
        .unwrap();
        assert_eq!(scratch, baseline);
        assert!(std::fs::read_dir(&directory).unwrap().next().is_none());
        let _ = std::fs::remove_dir_all(&directory);

        // A scratch-file failure must fall back to the established full decode.
        let missing = scratch_test_dir("missing").join("absent");
        let fallback = export_jpeg_with_progress_scratch(
            &geometry,
            &view,
            &jpeg,
            Some(&missing),
            &mut |_| {},
            &|| false,
        )
        .unwrap();
        assert_eq!(fallback, baseline);
        let _ = std::fs::remove_dir_all(missing.parent().unwrap());
    }

    #[test]
    fn cropped_scratch_export_matches_in_memory_for_every_orientation() {
        let geometry = geometry_for(1536, 768);
        let view = View::from_euler(
            0.0,
            20.0_f64.to_radians(),
            0.0,
            30.0_f64.to_radians(),
            Aspect::R16x9,
        );
        let plan = geometry.plan_output(&view).unwrap();
        let levels = prefilter_levels_for(geometry.source_w as usize, geometry.source_h as usize);
        let (min_x, max_x, min_y, max_y) = crate::resample::needed_source_rect(
            &geometry,
            &view,
            &plan,
            &levels,
            LINEAR_TILE_EDGE,
            &|| false,
        )
        .unwrap()
        .unwrap();
        let x_start = (min_x / LINEAR_TILE_EDGE) * LINEAR_TILE_EDGE;
        let x_end =
            (((max_x / LINEAR_TILE_EDGE) + 1) * LINEAR_TILE_EDGE).min(geometry.source_w as usize);
        let y_start = (min_y / LINEAR_TILE_EDGE) * LINEAR_TILE_EDGE;
        let y_end =
            (((max_y / LINEAR_TILE_EDGE) + 1) * LINEAR_TILE_EDGE).min(geometry.source_h as usize);
        assert!(
            x_end - x_start < geometry.source_w as usize,
            "expected a partial scratch x range, got {x_start}..{x_end}"
        );
        assert!(
            y_end - y_start < geometry.source_h as usize,
            "expected a partial scratch y range, got {y_start}..{y_end}"
        );
        let seam_view = View::from_euler(
            std::f64::consts::PI,
            20.0_f64.to_radians(),
            0.0,
            30.0_f64.to_radians(),
            Aspect::R16x9,
        );
        let seam_plan = geometry.plan_output(&seam_view).unwrap();
        let (seam_min_x, seam_max_x, seam_min_y, seam_max_y) =
            crate::resample::needed_source_rect(
                &geometry,
                &seam_view,
                &seam_plan,
                &levels,
                LINEAR_TILE_EDGE,
                &|| false,
            )
            .unwrap()
            .unwrap();
        assert_eq!(
            (seam_min_x, seam_max_x),
            (0, geometry.source_w as usize - 1),
            "a wrapped seam view must keep the full source width"
        );
        assert!(
            seam_max_y - seam_min_y + 1 < geometry.source_h as usize,
            "a wrapped seam view must still crop source rows"
        );
        let make_jpeg = |width: usize, height: usize| {
            let mut source = LinearImage::new(width, height);
            for y in 0..height {
                for x in 0..width {
                    source.pixels[y * width + x] = [
                        x as f32 / width as f32,
                        y as f32 / height as f32,
                        ((x * 7 + y * 11) % 256) as f32 / 255.0,
                    ];
                }
            }
            encode_jpeg_v1(&source).unwrap()
        };
        let landscape = make_jpeg(1536, 768);
        let portrait = make_jpeg(768, 1536);
        for orientation in 1..=8 {
            let jpeg = if orientation <= 4 { &landscape } else { &portrait };
            let mut oriented = geometry.clone();
            oriented.exif_orientation = orientation;
            let baseline = export_jpeg(&oriented, &view, jpeg).unwrap();
            let directory = scratch_test_dir(&format!("cropped-export-{orientation}"));
            let scratch = export_jpeg_with_progress_scratch(
                &oriented,
                &view,
                jpeg,
                Some(&directory),
                &mut |_| {},
                &|| false,
            )
            .unwrap();
            assert_eq!(scratch, baseline, "orientation {orientation} differed");
            assert!(std::fs::read_dir(&directory).unwrap().next().is_none());
            let _ = std::fs::remove_dir_all(&directory);
        }
    }

    #[test]
    fn prefilter_scratch_export_matches_in_memory() {
        let geometry = geometry_for(1536, 768);
        let view = View::from_euler(0.0, 0.0, 0.0, 150.0_f64.to_radians(), Aspect::R16x9);
        let levels = prefilter_levels_for(geometry.source_w as usize, geometry.source_h as usize);
        assert!(!levels.is_empty(), "expected a prefilter pyramid");
        let plan = geometry.plan_output(&view).unwrap();
        assert!(
            crate::resample::needed_source_rect(
                &geometry,
                &view,
                &plan,
                &levels,
                LINEAR_TILE_EDGE,
                &|| false,
            )
            .unwrap()
            .is_some(),
            "prefilter path must have a source rectangle"
        );
        let mut source = LinearImage::new(1536, 768);
        for y in 0..768 {
            for x in 0..1536 {
                source.pixels[y * 1536 + x] = [
                    x as f32 / 1536.0,
                    y as f32 / 768.0,
                    ((x * 7 + y * 11) % 256) as f32 / 255.0,
                ];
            }
        }
        let jpeg = encode_jpeg_v1(&source).unwrap();
        let baseline = export_jpeg(&geometry, &view, &jpeg).unwrap();
        let directory = scratch_test_dir("prefilter-export");
        let scratch = export_jpeg_with_progress_scratch(
            &geometry,
            &view,
            &jpeg,
            Some(&directory),
            &mut |_| {},
            &|| false,
        )
        .unwrap();
        assert_eq!(scratch, baseline);
        assert!(std::fs::read_dir(&directory).unwrap().next().is_none());
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn cropped_scratch_export_matches_for_seam_prefilter_and_roll_views() {
        let geometry = geometry_for(1536, 768);
        let views = [
            View::from_euler(
                std::f64::consts::PI,
                20.0_f64.to_radians(),
                0.0,
                30.0_f64.to_radians(),
                Aspect::R16x9,
            ),
            View::from_euler(0.0, 0.0, 0.0, 150.0_f64.to_radians(), Aspect::R16x9),
            View::from_euler(
                65.0_f64.to_radians(),
                -30.0_f64.to_radians(),
                17.0_f64.to_radians(),
                80.0_f64.to_radians(),
                Aspect::R16x9,
            ),
        ];
        let make_jpeg = |width: usize, height: usize| {
            let mut source = LinearImage::new(width, height);
            for y in 0..height {
                for x in 0..width {
                    source.pixels[y * width + x] = [
                        x as f32 / width as f32,
                        y as f32 / height as f32,
                        ((x * 7 + y * 11) % 256) as f32 / 255.0,
                    ];
                }
            }
            encode_jpeg_v1(&source).unwrap()
        };
        let landscape = make_jpeg(1536, 768);
        let portrait = make_jpeg(768, 1536);
        for (view_index, view) in views.iter().enumerate() {
            for orientation in 1..=8 {
                let jpeg = if orientation <= 4 { &landscape } else { &portrait };
                let mut oriented = geometry.clone();
                oriented.exif_orientation = orientation;
                let baseline = export_jpeg(&oriented, view, jpeg).unwrap();
                let directory =
                    scratch_test_dir(&format!("crop-view-{view_index}-orientation-{orientation}"));
                let scratch = export_jpeg_with_progress_scratch(
                    &oriented,
                    view,
                    jpeg,
                    Some(&directory),
                    &mut |_| {},
                    &|| false,
                )
                .unwrap();
                assert_eq!(
                    scratch, baseline,
                    "view {view_index} orientation {orientation} differed"
                );
                assert!(std::fs::read_dir(&directory).unwrap().next().is_none());
                let _ = std::fs::remove_dir_all(&directory);
            }
        }
    }

    #[test]
    fn prefilter_samples_match_area_average_for_odd_dimensions() {
        use crate::resample::LinearSource as _;

        let width = 129usize;
        let height = 97usize;
        let mut rgb = Vec::with_capacity(width * height * 3);
        for y in 0..height {
            for x in 0..width {
                let value = ((x * 19 + y * 31) % 256) as u8;
                rgb.extend_from_slice(&[
                    value,
                    value.wrapping_add(53),
                    value.wrapping_add(107),
                ]);
            }
        }
        let decoded = DecodedImage {
            width: width as u32,
            height: height as u32,
            rgb,
        };
        let full = decoded.to_linear_srgb();
        let mut cache = LinearTileCache::new(decoded, None).unwrap();
        let levels = cache.prefilter_levels();
        assert_eq!(levels.len(), 5);
        assert_eq!((levels[0].width, levels[0].height), (65, 49));
        assert_eq!((levels[1].width, levels[1].height), (33, 25));
        assert_eq!((levels[2].width, levels[2].height), (17, 13));
        assert_eq!((levels[3].width, levels[3].height), (9, 7));
        assert_eq!((levels[4].width, levels[4].height), (5, 4));
        for (level_index, level) in levels.iter().enumerate() {
            for level_y in 0..level.height {
                for level_x in 0..level.width {
                    let expected = box_average(
                        &full,
                        level_x as f64 * level.scale_x,
                        level_y as f64 * level.scale_y,
                        level.scale_x,
                        level.scale_y,
                    );
                    let actual = cache
                        .sample_prefilter(level_index, level_x, level_y)
                        .unwrap();
                    for channel in 0..3 {
                        assert!(
                            (actual[channel] - expected[channel]).abs() < 1e-5,
                            "prefilter level {level_index} mismatch at ({level_x}, {level_y}) channel {channel}: {actual:?} vs {expected:?}"
                        );
                    }
                }
            }
        }
        assert!(cache.prefilter_tile_count <= cache.prefilter_capacity);
    }

    #[test]
    fn wide_view_uses_prefilter_and_matches_reference_pyramid() {
        let width = 400usize;
        let height = 200usize;
        let mut rgb = Vec::with_capacity(width * height * 3);
        for y in 0..height {
            for x in 0..width {
                let value = ((x * 11 + y * 23) % 256) as u8;
                rgb.extend_from_slice(&[
                    value,
                    value.wrapping_add(41),
                    value.wrapping_add(83),
                ]);
            }
        }
        let decoded = DecodedImage {
            width: width as u32,
            height: height as u32,
            rgb,
        };
        let full = decoded.to_linear_srgb();
        let mut cache = LinearTileCache::new(decoded, None).unwrap();
        let cache_levels = cache.prefilter_levels();
        assert_eq!(cache_levels.len(), 6);
        let mut levels = Vec::new();
        for info in &cache_levels {
            let mut level = LinearImage::new(info.width, info.height);
            for level_y in 0..info.height {
                for level_x in 0..info.width {
                    level.pixels[level_y * info.width + level_x] = box_average(
                        &full,
                        level_x as f64 * info.scale_x,
                        level_y as f64 * info.scale_y,
                        info.scale_x,
                        info.scale_y,
                    );
                }
            }
            levels.push(level);
        }
        let mut reference = PyramidReferenceSource {
            base: full,
            levels,
            prefilter_calls: 0,
        };
        let geometry = geometry_for(width as u32, height as u32);
        let view = View::from_euler(0.0, 0.0, 0.0, 150.0_f64.to_radians(), Aspect::R16x9);
        let plan = crate::view::OutputPlan {
            width: 64,
            height: 36,
            focal_px: 64.0 / (2.0 * (150.0_f64.to_radians() / 2.0).tan()),
            hfov_rad: 150.0_f64.to_radians(),
            vfov_rad: view.vertical_fov_rad(),
            aspect: Aspect::R16x9,
        };
        let mut expected = LinearImage::new(plan.width as usize, plan.height as usize);
        let expected_width = plan.width as usize;
        render_ewa_rows_with_source_progress(
            &geometry,
            &view,
            &plan,
            &mut reference,
            &mut |output_y, row| {
                let start = output_y * expected_width;
                expected.pixels[start..start + expected_width].copy_from_slice(row);
            },
            &mut |_| {},
            &|| false,
        )
        .unwrap();
        assert!(
            reference.prefilter_calls > 0,
            "the selected view did not exceed the prefilter threshold"
        );

        let mut actual = LinearImage::new(plan.width as usize, plan.height as usize);
        render_ewa_rows_with_source_progress(
            &geometry,
            &view,
            &plan,
            &mut cache,
            &mut |output_y, row| {
                let start = output_y * expected_width;
                actual.pixels[start..start + expected_width].copy_from_slice(row);
            },
            &mut |_| {},
            &|| false,
        )
        .unwrap();
        assert!(cache.prefilter_tile_count > 0);
        assert_eq!(actual.width, expected.width);
        assert_eq!(actual.height, expected.height);
        for (actual, expected) in actual.pixels.iter().zip(&expected.pixels) {
            for channel in 0..3 {
                assert!(
                    (actual[channel] - expected[channel]).abs() < 1e-4,
                    "prefilter render mismatch: {actual:?} vs {expected:?}"
                );
            }
        }
    }
}
