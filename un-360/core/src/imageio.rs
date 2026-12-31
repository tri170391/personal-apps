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
use crate::resample::{render_ewa_with_source_progress, LinearSource, ResampleError};
use crate::resample::render_ewa_rows_with_source_progress;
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

static NEXT_SOURCE_TEMP: AtomicU64 = AtomicU64::new(0);

fn create_temp_rgb_file(scratch_dir: &Path) -> Result<TempRgbFile, String> {
    for _ in 0..32 {
        let id = NEXT_SOURCE_TEMP.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = scratch_dir.join(format!("un360-source-{}-{id}.rgb", std::process::id()));
        match OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(file) => return Ok(TempRgbFile { file, path }),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(format!("cannot create source scratch file: {error}"));
            }
        }
    }
    Err("cannot create a unique source scratch file".into())
}

/// Decode an Orientation-1 JPEG row-band by row-band into a scratch RGB8
/// file. Other orientations keep the full-image fallback for now.
fn decode_upright_jpeg_to_temp_file(
    bytes: &[u8],
    scratch_dir: &Path,
) -> Result<(TempRgbFile, u32, u32), String> {
    let mut temp = create_temp_rgb_file(scratch_dir)?;
    let decoded = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut decoder = mozjpeg::Decompress::new_mem(bytes).map_err(|e| e.to_string())?;
        decoder.dct_method(mozjpeg::DctMethod::IntegerSlow);
        let mut started = decoder.rgb().map_err(|e| e.to_string())?;
        let width = started.width();
        let height = started.height();
        let line_width = width * 3;
        const BAND_ROWS: usize = 16;
        let mut band = vec![0u8; BAND_ROWS * line_width];
        let mut remaining = height;
        while remaining > 0 {
            let rows = BAND_ROWS.min(remaining);
            let slice = &mut band[..rows * line_width];
            started
                .read_scanlines_into::<u8>(slice)
                .map_err(|e| e.to_string())?;
            temp.file.write_all(slice).map_err(|e| e.to_string())?;
            remaining -= rows;
        }
        started.finish().map_err(|e| e.to_string())?;
        temp.file.flush().map_err(|e| e.to_string())?;
        Ok::<_, String>((width as u32, height as u32))
    }));
    match decoded {
        Ok(Ok((width, height))) => Ok((temp, width, height)),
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
const LINEAR_TILE_BYTES: usize =
    LINEAR_TILE_EDGE * LINEAR_TILE_EDGE * 3 * std::mem::size_of::<f32>();
const LINEAR_TILE_CACHE_BYTES: usize = 64 * 1024 * 1024;
const PREFILTER_TILE_CACHE_BYTES: usize = 32 * 1024 * 1024;
const MIN_PREFILTER_EDGE: usize = 4;

fn area_weights(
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

impl Drop for TempRgbFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

enum RgbSource {
    Memory(Vec<u8>),
    File(TempRgbFile),
}

struct LinearTile {
    used: u64,
    width: usize,
    pixels: Vec<[f32; 3]>,
}

/// Lazy linear-light source cache. The decoded RGB8 image and one reusable
/// colour transform stay in memory; 512x512 linear tiles are converted on
/// demand under a bounded LRU budget. This avoids holding a second, full
/// f32 source image during export.
struct LinearTileCache {
    source: RgbSource,
    width: usize,
    height: usize,
    converter: LinearConverter,
    tiles: Vec<Option<LinearTile>>,
    tiles_x: usize,
    tile_count: usize,
    capacity: usize,
    prefilter_width: usize,
    prefilter_height: usize,
    prefilter_scale_x: f64,
    prefilter_scale_y: f64,
    prefilter_tiles: Vec<Option<LinearTile>>,
    prefilter_tiles_x: usize,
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
        Self::from_source(RgbSource::Memory(image.rgb), width, height, icc)
    }

    fn from_file(
        file: TempRgbFile,
        width: usize,
        height: usize,
        icc: Option<&[u8]>,
    ) -> Result<Self, ImageError> {
        Self::from_source(RgbSource::File(file), width, height, icc)
    }

    fn from_source(
        source: RgbSource,
        width: usize,
        height: usize,
        icc: Option<&[u8]>,
    ) -> Result<Self, ImageError> {
        let converter = LinearConverter::new(icc)?;
        let tiles_x = width.div_ceil(LINEAR_TILE_EDGE);
        let tiles_y = height.div_ceil(LINEAR_TILE_EDGE);
        let prefilter_enabled = width >= MIN_PREFILTER_EDGE && height >= MIN_PREFILTER_EDGE;
        let (prefilter_width, prefilter_height, prefilter_scale_x, prefilter_scale_y) =
            if prefilter_enabled {
                let level_width = width.div_ceil(2);
                let level_height = height.div_ceil(2);
                (
                    level_width,
                    level_height,
                    width as f64 / level_width as f64,
                    height as f64 / level_height as f64,
                )
            } else {
                (0, 0, 1.0, 1.0)
            };
        let prefilter_tiles_x = prefilter_width.div_ceil(LINEAR_TILE_EDGE);
        let prefilter_tiles_y = prefilter_height.div_ceil(LINEAR_TILE_EDGE);
        Ok(Self {
            source,
            width,
            height,
            converter,
            tiles: (0..tiles_x * tiles_y).map(|_| None).collect(),
            tiles_x,
            tile_count: 0,
            capacity: (LINEAR_TILE_CACHE_BYTES / LINEAR_TILE_BYTES).max(1),
            prefilter_width,
            prefilter_height,
            prefilter_scale_x,
            prefilter_scale_y,
            prefilter_tiles: (0..prefilter_tiles_x * prefilter_tiles_y)
                .map(|_| None)
                .collect(),
            prefilter_tiles_x,
            prefilter_tile_count: 0,
            prefilter_capacity: if prefilter_enabled {
                (PREFILTER_TILE_CACHE_BYTES / LINEAR_TILE_BYTES).max(1)
            } else {
                0
            },
            clock: 0,
        })
    }

    fn read_region_rgb(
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
                    let start = (y * self.width + x0) * 3;
                    tile.extend_from_slice(&rgb[start..start + width * 3]);
                }
                Ok(tile)
            }
            RgbSource::File(temp) => {
                let mut tile = vec![0u8; width * height * 3];
                for row in 0..height {
                    let offset = ((y0 + row) * self.width + x0) * 3;
                    temp.file
                        .seek(SeekFrom::Start(offset as u64))
                        .map_err(|error| error.to_string())?;
                    let start = row * width * 3;
                    temp.file
                        .read_exact(&mut tile[start..start + width * 3])
                        .map_err(|error| error.to_string())?;
                }
                Ok(tile)
            }
        }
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
        tile_x: usize,
        tile_y: usize,
    ) -> Result<LinearTile, String> {
        if self.prefilter_width == 0 {
            return Err("the prefilter level is unavailable".into());
        }
        let x0 = tile_x * LINEAR_TILE_EDGE;
        let y0 = tile_y * LINEAR_TILE_EDGE;
        if x0 >= self.prefilter_width || y0 >= self.prefilter_height {
            return Err(format!("prefilter tile ({tile_x}, {tile_y}) outside the image"));
        }
        let tile_width = (self.prefilter_width - x0).min(LINEAR_TILE_EDGE);
        let tile_height = (self.prefilter_height - y0).min(LINEAR_TILE_EDGE);
        let source_x0 = (x0 as f64 * self.prefilter_scale_x).floor() as usize;
        let source_x1 = (((x0 + tile_width) as f64 * self.prefilter_scale_x).ceil() as usize)
            .min(self.width);
        let source_y0 = (y0 as f64 * self.prefilter_scale_y).floor() as usize;
        let source_y1 = (((y0 + tile_height) as f64 * self.prefilter_scale_y).ceil() as usize)
            .min(self.height);
        if source_x1 <= source_x0 || source_y1 <= source_y0 {
            return Err(format!("prefilter tile ({tile_x}, {tile_y}) has no source region"));
        }
        let region_width = source_x1 - source_x0;
        let region_height = source_y1 - source_y0;
        let rgb = self.read_region_rgb(source_x0, source_y0, region_width, region_height)?;
        let linear = self
            .converter
            .convert(&rgb)
            .map_err(|error| error.to_string())?;
        let x_parts: Vec<Vec<(usize, f32)>> = (0..tile_width)
            .map(|x| {
                area_weights(
                    (x0 + x) as f64 * self.prefilter_scale_x,
                    self.prefilter_scale_x,
                    source_x0,
                    source_x1,
                )
            })
            .collect();
        let y_parts: Vec<Vec<(usize, f32)>> = (0..tile_height)
            .map(|y| {
                area_weights(
                    (y0 + y) as f64 * self.prefilter_scale_y,
                    self.prefilter_scale_y,
                    source_y0,
                    source_y1,
                )
            })
            .collect();
        let mut pixels = Vec::with_capacity(tile_width * tile_height);
        for y_parts in &y_parts {
            for x_parts in &x_parts {
                let mut sum = [0.0_f32; 3];
                for &(source_y, weight_y) in y_parts {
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

    fn prefilter_level(&self) -> Option<crate::resample::PrefilterLevel> {
        if self.prefilter_width == 0 {
            return None;
        }
        Some(crate::resample::PrefilterLevel {
            width: self.prefilter_width,
            height: self.prefilter_height,
            scale_x: self.prefilter_scale_x,
            scale_y: self.prefilter_scale_y,
        })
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

    fn sample_prefilter(&mut self, x: usize, y: usize) -> Result<[f32; 3], String> {
        if x >= self.prefilter_width || y >= self.prefilter_height {
            return Err(format!("prefilter sample ({x}, {y}) outside the image"));
        }
        let tile_x = x / LINEAR_TILE_EDGE;
        let tile_y = y / LINEAR_TILE_EDGE;
        let index = tile_y * self.prefilter_tiles_x + tile_x;
        self.clock = self.clock.wrapping_add(1);
        let now = self.clock;
        let local_x = x - tile_x * LINEAR_TILE_EDGE;
        let local_y = y - tile_y * LINEAR_TILE_EDGE;
        if let Some(tile) = self.prefilter_tiles[index].as_mut() {
            tile.used = now;
            return Ok(tile.pixels[local_y * tile.width + local_x]);
        }

        let mut tile = self.load_prefilter_tile(tile_x, tile_y)?;
        tile.used = now;
        let pixel = tile.pixels[local_y * tile.width + local_x];
        if self.prefilter_tile_count >= self.prefilter_capacity {
            if let Some((oldest, _)) = self
                .prefilter_tiles
                .iter()
                .enumerate()
                .filter_map(|(index, tile)| tile.as_ref().map(|tile| (index, tile.used)))
                .min_by_key(|(_, used)| *used)
            {
                self.prefilter_tiles[oldest] = None;
                self.prefilter_tile_count -= 1;
            }
        }
        self.prefilter_tiles[index] = Some(tile);
        self.prefilter_tile_count += 1;
        Ok(pixel)
    }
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
    let mut started = start_jpeg_encoder_v1(width as usize, height as usize)?;
    write_jpeg_scanlines_v1(&mut started, &rgb)?;
    finish_jpeg_encoder_v1(started)
}

fn start_jpeg_encoder_v1(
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

fn write_jpeg_scanlines_v1(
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

fn finish_jpeg_encoder_v1(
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
    let icc = probe_jpeg(source_jpeg)?.icc_profile;
    let orientation = geometry.exif_orientation;
    let mut temp_source: Option<(TempRgbFile, u32, u32)> = None;
    if (orientation == 0 || orientation == 1) {
        if let Some(directory) = scratch_dir {
            match decode_upright_jpeg_to_temp_file(source_jpeg, directory) {
                Ok((temp, width, height)) => temp_source = Some((temp, width, height)),
                Err(_) if cancelled() => return Err(ImageError::Cancelled),
                Err(_) => {
                    // A scratch-file failure falls back to the established
                    // full-image decode so this cache remains an optimisation.
                }
            }
        }
    }
    let (width, height, decoded_source) = if let Some((_, width, height)) = temp_source.as_ref() {
        (*width, *height, None)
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
    let mut source = match (temp_source, decoded_source) {
        (Some((temp, width, height)), _) => {
            LinearTileCache::from_file(temp, width as usize, height as usize, icc.as_deref())?
        }
        (None, Some(decoded)) => LinearTileCache::new(decoded, icc.as_deref())?,
        (None, None) => unreachable!(),
    };
    if cancelled() {
        return Err(ImageError::Cancelled);
    }
    progress(0.25);
    let plan = geometry
        .plan_output(view)
        .ok_or(ImageError::Resample(ResampleError::NoOutputPlan))?;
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
/// cache. When `scratch_dir` is `None` (or the source needs an orientation
/// transform other than 1), the established in-memory decode path is used.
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
        level: LinearImage,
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

        fn prefilter_level(&self) -> Option<crate::resample::PrefilterLevel> {
            Some(crate::resample::PrefilterLevel {
                width: self.level.width,
                height: self.level.height,
                scale_x: self.base.width as f64 / self.level.width as f64,
                scale_y: self.base.height as f64 / self.level.height as f64,
            })
        }

        fn sample_prefilter(&mut self, x: usize, y: usize) -> Result<[f32; 3], String> {
            self.prefilter_calls += 1;
            Ok(self.level.pixels[y * self.level.width + x])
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
    fn streaming_decode_writes_the_same_pixels_to_scratch() {
        let source = LinearImage::constant(320, 160, [0.2, 0.4, 0.6]);
        let jpeg = encode_jpeg_v1(&source).unwrap();
        let expected = decode_upright_jpeg(&jpeg, 1).unwrap();
        let directory = scratch_test_dir("stream");
        let (temp, width, height) = decode_upright_jpeg_to_temp_file(&jpeg, &directory).unwrap();
        assert_eq!((width, height), (expected.width, expected.height));
        assert_eq!(std::fs::read(&temp.path).unwrap(), expected.rgb);
        let path = temp.path.clone();
        drop(temp);
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(&directory);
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
        let level = cache.prefilter_level().unwrap();
        assert_eq!(level.width, width.div_ceil(2));
        assert_eq!(level.height, height.div_ceil(2));
        for level_y in 0..level.height {
            for level_x in 0..level.width {
                let expected = box_average(
                    &full,
                    level_x as f64 * level.scale_x,
                    level_y as f64 * level.scale_y,
                    level.scale_x,
                    level.scale_y,
                );
                let actual = cache.sample_prefilter(level_x, level_y).unwrap();
                for channel in 0..3 {
                    assert!(
                        (actual[channel] - expected[channel]).abs() < 1e-5,
                        "prefilter mismatch at ({level_x}, {level_y}) channel {channel}: {actual:?} vs {expected:?}"
                    );
                }
            }
        }
        assert!(cache.prefilter_tile_count <= cache.prefilter_capacity);
    }

    #[test]
    fn wide_view_uses_prefilter_and_matches_two_level_reference() {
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
        let mut level = LinearImage::new(width / 2, height / 2);
        for level_y in 0..level.height {
            for level_x in 0..level.width {
                level.pixels[level_y * level.width + level_x] = box_average(
                    &full,
                    level_x as f64 * 2.0,
                    level_y as f64 * 2.0,
                    2.0,
                    2.0,
                );
            }
        }
        let mut reference = PyramidReferenceSource {
            base: full,
            level,
            prefilter_calls: 0,
        };
        let geometry = geometry_for(width as u32, height as u32);
        let view = View::from_euler(0.0, 0.0, 0.0, 150.0_f64.to_radians(), Aspect::R16x9);
        let expected = render_ewa_with_source_progress(
            &geometry,
            &view,
            &mut reference,
            &mut |_| {},
            &|| false,
        )
        .unwrap();
        assert!(
            reference.prefilter_calls > 0,
            "the selected view did not exceed the prefilter threshold"
        );

        let mut cache = LinearTileCache::new(decoded, None).unwrap();
        let actual = render_ewa_with_source_progress(
            &geometry,
            &view,
            &mut cache,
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
