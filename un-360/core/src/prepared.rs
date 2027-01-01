//! Immutable prepared source for render architecture v2.
//!
//! The source is decoded once, oriented, colour-managed to linear sRGB and
//! written as fixed linear-light tiles.  Render workers only read this file;
//! there is no shared mutable source cache.  This first implementation builds
//! the full source; later revisions can build only the needed tile region.

use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use crate::colour::LinearConverter;
use crate::gpano::PanoGeometry;
use crate::imageio::{
    area_weights, decode_upright_jpeg_with_progress, prefilter_levels_for, ImageError,
    PREFILTER_BAND_BYTES, PREFILTER_BAND_ROWS,
};
use crate::jpeg::probe_jpeg;
use crate::resample::{LinearSource, PrefilterLevel};

/// Edge length of one source tile.
pub const SOURCE_TILE_EDGE: usize = 512;
const SOURCE_TILE_PIXELS: usize = SOURCE_TILE_EDGE * SOURCE_TILE_EDGE;
const SOURCE_TILE_CHANNELS: usize = 3;
const SOURCE_TILE_FLOATS: usize = SOURCE_TILE_PIXELS * SOURCE_TILE_CHANNELS;
const SOURCE_TILE_BYTES: usize = SOURCE_TILE_FLOATS * std::mem::size_of::<f32>();
const SOURCE_BYTES_PER_PIXEL: usize = SOURCE_TILE_CHANNELS * std::mem::size_of::<f32>();

static NEXT_PREPARED: AtomicU64 = AtomicU64::new(1);
const READER_BASE_CACHE_TILES: usize = 6;
const READER_PREFILTER_CACHE_TILES: usize = 4;

/// An immutable, tiled linear-light source backed by a temporary file.
///
/// Readers open their own file handle.  Holding a reader keeps the temp file
/// alive; dropping the last owner removes it.
pub struct PreparedSource {
    path: PathBuf,
    pub width: u32,
    pub height: u32,
    pub tiles_x: u32,
    pub tiles_y: u32,
}

impl Drop for PreparedSource {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// A read-only tile reader over a prepared source.  Each worker owns one;
/// independent readers never share a mutable cache or file offset.
pub struct PreparedTileReader {
    source: Arc<PreparedSource>,
    file: File,
    base_cache: Vec<Option<CachedTile>>,
    base_clock: u64,
    prefilter_levels: Vec<PrefilterLevel>,
    prefilter_caches: Vec<PrefilterCache>,
    prefilter_clock: u64,
}

struct CachedTile {
    width: usize,
    pixels: Vec<[f32; 3]>,
    used: u64,
}

struct PrefilterCache {
    tiles: Vec<Option<CachedTile>>,
    tiles_x: usize,
}

impl PreparedSource {
    /// Decode, orient, colour-manage and tile a JPEG into a prepared source.
    ///
    /// This build decodes the whole source once.  The render architecture only
    /// reads the immutable result afterwards; bounded-region preparation is a
    /// later optimization.
    pub fn from_jpeg(
        geometry: &PanoGeometry,
        source_jpeg: &[u8],
        scratch_dir: &std::path::Path,
    ) -> Result<Arc<Self>, ImageError> {
        Self::from_jpeg_with_progress(
            geometry,
            source_jpeg,
            scratch_dir,
            &mut |_| {},
            &|| false,
        )
    }

    /// Decode, orient, colour-manage and tile a JPEG, reporting preparation
    /// progress (0..=1) and polling cancellation while decoding and tiling.
    pub(crate) fn from_jpeg_with_progress(
        geometry: &PanoGeometry,
        source_jpeg: &[u8],
        scratch_dir: &std::path::Path,
        progress: &mut dyn FnMut(f32),
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Arc<Self>, ImageError> {
        if cancelled() {
            return Err(ImageError::Cancelled);
        }
        progress(0.0);
        let probe = probe_jpeg(source_jpeg)?;
        let orientation = if geometry.exif_orientation == 0 {
            1
        } else {
            geometry.exif_orientation
        };
        let decoded = decode_upright_jpeg_with_progress(
            source_jpeg,
            orientation,
            &mut |fraction| progress(fraction * 0.75),
            cancelled,
        )?;
        if cancelled() {
            return Err(ImageError::Cancelled);
        }
        if decoded.width != geometry.source_w || decoded.height != geometry.source_h {
            return Err(ImageError::DimensionMismatch {
                actual_w: decoded.width,
                actual_h: decoded.height,
                expected_w: geometry.source_w,
                expected_h: geometry.source_h,
            });
        }
        let converter = LinearConverter::new(probe.icc_profile.as_deref())?;
        Self::from_rgb8_with_converter(
            geometry,
            &decoded.rgb,
            scratch_dir,
            converter,
            &mut |fraction| progress(0.75 + fraction * 0.25),
            cancelled,
        )
    }

    /// Build a prepared source from an upright, already colour-managed sRGB
    /// RGB8 image.  Preview proxies use this to share the immutable tile store
    /// and scheduler with export without JPEG round-tripping the proxy.
    pub fn from_srgb_rgb(
        geometry: &PanoGeometry,
        rgb: &[u8],
        scratch_dir: &std::path::Path,
    ) -> Result<Arc<Self>, ImageError> {
        let width = geometry.source_w as usize;
        let height = geometry.source_h as usize;
        let expected = width
            .checked_mul(height)
            .and_then(|pixels| pixels.checked_mul(3))
            .ok_or_else(|| ImageError::Scratch("preview image size overflow".into()))?;
        if rgb.len() != expected {
            return Err(ImageError::Scratch(format!(
                "preview RGB buffer is {} bytes, expected {expected}",
                rgb.len()
            )));
        }
        let converter = LinearConverter::new(None)?;
        Self::from_rgb8_with_converter(
            geometry,
            rgb,
            scratch_dir,
            converter,
            &mut |_| {},
            &|| false,
        )
    }

    fn from_rgb8_with_converter(
        geometry: &PanoGeometry,
        rgb8: &[u8],
        scratch_dir: &std::path::Path,
        converter: LinearConverter,
        progress: &mut dyn FnMut(f32),
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Arc<Self>, ImageError> {
        let width = geometry.source_w as usize;
        let height = geometry.source_h as usize;
        let tiles_x = width.div_ceil(SOURCE_TILE_EDGE);
        let tiles_y = height.div_ceil(SOURCE_TILE_EDGE);
        let path = prepared_temp_path(scratch_dir)?;
        let mut guard = PreparedPathGuard {
            path: path.clone(),
            armed: true,
        };
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .map_err(|error| ImageError::Scratch(error.to_string()))?;
        let expected_len = (tiles_x as u64) * (tiles_y as u64) * (SOURCE_TILE_BYTES as u64);
        file.set_len(expected_len)
            .map_err(|error| ImageError::Scratch(error.to_string()))?;

        if cancelled() {
            return Err(ImageError::Cancelled);
        }
        let total_tiles = tiles_x * tiles_y;
        for tile_y in 0..tiles_y {
            for tile_x in 0..tiles_x {
                if cancelled() {
                    return Err(ImageError::Cancelled);
                }
                let x0 = tile_x * SOURCE_TILE_EDGE;
                let y0 = tile_y * SOURCE_TILE_EDGE;
                let tile_w = (width - x0).min(SOURCE_TILE_EDGE);
                let tile_h = (height - y0).min(SOURCE_TILE_EDGE);
                let mut source_rgb = Vec::with_capacity(tile_w * tile_h * 3);
                for row in 0..tile_h {
                    let start = ((y0 + row) * width + x0) * 3;
                    source_rgb.extend_from_slice(&rgb8[start..start + tile_w * 3]);
                }
                let linear = converter.convert(&source_rgb)?;
                let mut bytes = vec![0u8; SOURCE_TILE_BYTES];
                for (index, pixel) in linear.iter().enumerate() {
                    let x = index % tile_w;
                    let y = index / tile_w;
                    let offset = (y * SOURCE_TILE_EDGE + x) * SOURCE_BYTES_PER_PIXEL;
                    for channel in 0..3 {
                        bytes[offset + channel * 4..offset + channel * 4 + 4]
                            .copy_from_slice(&pixel[channel].to_le_bytes());
                    }
                }
                let offset = ((tile_y * tiles_x + tile_x) as u64) * (SOURCE_TILE_BYTES as u64);
                file.seek(SeekFrom::Start(offset))
                    .map_err(|error| ImageError::Scratch(error.to_string()))?;
                file.write_all(&bytes)
                    .map_err(|error| ImageError::Scratch(error.to_string()))?;
                progress(
                    ((tile_y * tiles_x + tile_x + 1) as f32 / total_tiles.max(1) as f32)
                        .min(1.0),
                );
            }
        }
        if cancelled() {
            return Err(ImageError::Cancelled);
        }
        progress(1.0);
        file.flush()
            .map_err(|error| ImageError::Scratch(error.to_string()))?;
        guard.armed = false;
        Ok(Arc::new(Self {
            path,
            width: width as u32,
            height: height as u32,
            tiles_x: tiles_x as u32,
            tiles_y: tiles_y as u32,
        }))
    }

    /// Open an independent read-only tile reader.
    pub fn open_reader(self: &Arc<Self>) -> Result<PreparedTileReader, ImageError> {
        let file = File::open(&self.path).map_err(|error| ImageError::Scratch(error.to_string()))?;
        let prefilter_levels = prefilter_levels_for(self.width as usize, self.height as usize);
        let prefilter_caches = prefilter_levels
            .iter()
            .map(|level| {
                let tiles_x = level.width.div_ceil(SOURCE_TILE_EDGE);
                let tiles_y = level.height.div_ceil(SOURCE_TILE_EDGE);
                PrefilterCache {
                    tiles: (0..tiles_x * tiles_y).map(|_| None).collect(),
                    tiles_x,
                }
            })
            .collect();
        Ok(PreparedTileReader {
            source: Arc::clone(self),
            file,
            base_cache: (0..self.tiles_x as usize * self.tiles_y as usize)
                .map(|_| None)
                .collect(),
            base_clock: 0,
            prefilter_levels,
            prefilter_caches,
            prefilter_clock: 0,
        })
    }

    pub fn tile_offset(&self, tile_x: u32, tile_y: u32) -> Option<u64> {
        if tile_x >= self.tiles_x || tile_y >= self.tiles_y {
            return None;
        }
        let index = tile_y as u64 * self.tiles_x as u64 + tile_x as u64;
        Some(index * SOURCE_TILE_BYTES as u64)
    }
}

impl PreparedTileReader {
    fn evict_base(&mut self) {
        if self.base_cache.iter().filter(|tile| tile.is_some()).count()
            < READER_BASE_CACHE_TILES
        {
            return;
        }
        if let Some((index, _)) = self
            .base_cache
            .iter()
            .enumerate()
            .filter_map(|(index, tile)| tile.as_ref().map(|tile| (index, tile.used)))
            .min_by_key(|(_, used)| *used)
        {
            self.base_cache[index] = None;
        }
    }

    fn read_base_pixel(&mut self, x: usize, y: usize) -> Result<[f32; 3], String> {
        let tile_x = x / SOURCE_TILE_EDGE;
        let tile_y = y / SOURCE_TILE_EDGE;
        let index = tile_y * self.source.tiles_x as usize + tile_x;
        let now = self.base_clock.wrapping_add(1);
        self.base_clock = now;
        let local_x = x - tile_x * SOURCE_TILE_EDGE;
        let local_y = y - tile_y * SOURCE_TILE_EDGE;
        if let Some(tile) = self.base_cache[index].as_mut() {
            tile.used = now;
            return Ok(tile.pixels[local_y * tile.width + local_x]);
        }
        let pixels = self
            .read_tile(tile_x as u32, tile_y as u32)
            .map_err(|error| error.to_string())?;
        self.evict_base();
        self.base_cache[index] = Some(CachedTile {
            width: SOURCE_TILE_EDGE,
            pixels,
            used: now,
        });
        Ok(self.base_cache[index]
            .as_ref()
            .expect("base tile was just inserted")
            .pixels[local_y * SOURCE_TILE_EDGE + local_x])
    }

    fn evict_prefilter(&mut self) {
        let count: usize = self
            .prefilter_caches
            .iter()
            .map(|cache| cache.tiles.iter().filter(|tile| tile.is_some()).count())
            .sum();
        if count < READER_PREFILTER_CACHE_TILES {
            return;
        }
        let mut oldest: Option<(usize, usize, u64)> = None;
        for (level_index, cache) in self.prefilter_caches.iter().enumerate() {
            for (tile_index, tile) in cache.tiles.iter().enumerate() {
                if let Some(tile) = tile {
                    if oldest.map_or(true, |(_, _, used)| tile.used < used) {
                        oldest = Some((level_index, tile_index, tile.used));
                    }
                }
            }
        }
        if let Some((level_index, tile_index, _)) = oldest {
            self.prefilter_caches[level_index].tiles[tile_index] = None;
        }
    }

    fn read_prefilter_pixel(
        &mut self,
        level: usize,
        x: usize,
        y: usize,
    ) -> Result<[f32; 3], String> {
        let info = *self
            .prefilter_levels
            .get(level)
            .ok_or_else(|| format!("prefilter level {level} is unavailable"))?;
        if x >= info.width || y >= info.height {
            return Err(format!(
                "prefilter level {level} sample ({x}, {y}) outside the image"
            ));
        }
        let tiles_x = self.prefilter_caches[level].tiles_x;
        let tile_x = x / SOURCE_TILE_EDGE;
        let tile_y = y / SOURCE_TILE_EDGE;
        let index = tile_y * tiles_x + tile_x;
        let now = self.prefilter_clock.wrapping_add(1);
        self.prefilter_clock = now;
        let local_x = x - tile_x * SOURCE_TILE_EDGE;
        let local_y = y - tile_y * SOURCE_TILE_EDGE;
        if let Some(tile) = self.prefilter_caches[level].tiles[index].as_mut() {
            tile.used = now;
            return Ok(tile.pixels[local_y * tile.width + local_x]);
        }
        let mut tile = self.load_prefilter_tile(level, tile_x, tile_y)?;
        tile.used = now;
        self.evict_prefilter();
        self.prefilter_caches[level].tiles[index] = Some(tile);
        let cached = self.prefilter_caches[level].tiles[index]
            .as_ref()
            .expect("prefilter tile was just inserted");
        Ok(cached.pixels[local_y * cached.width + local_x])
    }

    fn load_prefilter_tile(
        &mut self,
        level: usize,
        tile_x: usize,
        tile_y: usize,
    ) -> Result<CachedTile, String> {
        let info = *self
            .prefilter_levels
            .get(level)
            .ok_or_else(|| format!("prefilter level {level} is unavailable"))?;
        let source_width = self.source.width as usize;
        let source_height = self.source.height as usize;
        let x0 = tile_x * SOURCE_TILE_EDGE;
        let y0 = tile_y * SOURCE_TILE_EDGE;
        if x0 >= info.width || y0 >= info.height {
            return Err(format!(
                "prefilter level {level} tile ({tile_x}, {tile_y}) outside the image"
            ));
        }
        let tile_width = (info.width - x0).min(SOURCE_TILE_EDGE);
        let tile_height = (info.height - y0).min(SOURCE_TILE_EDGE);
        let source_x0 = (x0 as f64 * info.scale_x).floor() as usize;
        let source_x1 = (((x0 + tile_width) as f64 * info.scale_x).ceil() as usize)
            .min(source_width);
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
            let source_y1 = (((y0 + row_base + band_rows) as f64 * info.scale_y).ceil()
                as usize)
                .min(source_height);
            if source_y1 <= source_y0 {
                return Err(format!(
                    "prefilter level {level} tile ({tile_x}, {tile_y}) has no source rows"
                ));
            }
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
                            let pixel =
                                self.read_base_pixel(source_x0 + source_x, source_y0 + source_y)?;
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
        Ok(CachedTile {
            width: tile_width,
            pixels,
            used: 0,
        })
    }

    /// Read one fixed-size tile.  Pixels beyond the source edge are zero.
    pub fn read_tile(&mut self, tile_x: u32, tile_y: u32) -> Result<Vec<[f32; 3]>, ImageError> {
        let offset = self.source.tile_offset(tile_x, tile_y).ok_or_else(|| {
            ImageError::Scratch(format!(
                "prepared source tile ({tile_x}, {tile_y}) is outside the image"
            ))
        })?;
        let mut bytes = vec![0u8; SOURCE_TILE_BYTES];
        self.file
            .seek(SeekFrom::Start(offset))
            .map_err(|error| ImageError::Scratch(error.to_string()))?;
        self.file
            .read_exact(&mut bytes)
            .map_err(|error| ImageError::Scratch(error.to_string()))?;
        let mut pixels = Vec::with_capacity(SOURCE_TILE_PIXELS);
        for chunk in bytes.chunks_exact(SOURCE_BYTES_PER_PIXEL) {
            let mut pixel = [0.0_f32; 3];
            for (channel, value) in pixel.iter_mut().enumerate() {
                let start = channel * 4;
                *value = f32::from_le_bytes(
                    chunk[start..start + 4].try_into().expect("four bytes"),
                );
            }
            pixels.push(pixel);
        }
        Ok(pixels)
    }
}

impl LinearSource for PreparedTileReader {
    fn width(&self) -> usize {
        self.source.width as usize
    }

    fn height(&self) -> usize {
        self.source.height as usize
    }

    fn prefilter_levels(&self) -> Vec<PrefilterLevel> {
        self.prefilter_levels.clone()
    }

    fn sample(&mut self, x: usize, y: usize) -> Result<[f32; 3], String> {
        if x >= self.source.width as usize || y >= self.source.height as usize {
            return Err(format!("source sample ({x}, {y}) outside the image"));
        }
        self.read_base_pixel(x, y)
    }

    fn sample_prefilter(
        &mut self,
        level: usize,
        x: usize,
        y: usize,
    ) -> Result<[f32; 3], String> {
        self.read_prefilter_pixel(level, x, y)
    }
}

fn prepared_temp_path(scratch_dir: &std::path::Path) -> Result<PathBuf, ImageError> {
    for _ in 0..32 {
        let id = NEXT_PREPARED.fetch_add(1, Ordering::Relaxed);
        let path = scratch_dir.join(format!("un360-prepared-{}-{id}.linear", std::process::id()));
        match OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(_) => return Ok(path),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(ImageError::Scratch(error.to_string())),
        }
    }
    Err(ImageError::Scratch(
        "could not create a unique prepared source file".into(),
    ))
}

struct PreparedPathGuard {
    path: PathBuf,
    armed: bool,
}

impl Drop for PreparedPathGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::colour::LinearConverter;
    use crate::imageio::encode_jpeg_v1;
    use crate::imageio::decode_upright_jpeg;
    use crate::imageio::ImageError;
    use crate::gpano::{Pose, ValidationState};
    use crate::jpeg::probe_jpeg;
    use crate::resample::LinearImage;
    use crate::resample::{render_ewa, render_ewa_with_source_progress};
    use crate::view::{Aspect, View};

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

    fn test_directory(label: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "un360-prepared-test-{}-{}-{label}",
            std::process::id(),
            NEXT_PREPARED.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn prepared_source_round_trips_linear_tiles_and_cleans_up() {
        let width = 37usize;
        let height = 19usize;
        let mut image = LinearImage::new(width, height);
        for y in 0..height {
            for x in 0..width {
                image.pixels[y * width + x] = [x as f32 / width as f32, 0.25, 0.5];
            }
        }
        let jpeg = encode_jpeg_v1(&image).unwrap();
        let geometry = geometry_for(width as u32, height as u32);
        let directory = test_directory("roundtrip");
        let source = PreparedSource::from_jpeg(&geometry, &jpeg, &directory).unwrap();
        assert_eq!((source.width, source.height), (width as u32, height as u32));
        assert_eq!((source.tiles_x, source.tiles_y), (1, 1));
        let mut reader = source.open_reader().unwrap();
        let tile = reader.read_tile(0, 0).unwrap();
        assert_eq!(tile.len(), SOURCE_TILE_PIXELS);
        let probe = probe_jpeg(&jpeg).unwrap();
        let decoded = decode_upright_jpeg(&jpeg, 1).unwrap();
        let reference = LinearConverter::new(probe.icc_profile.as_deref())
            .unwrap()
            .convert(&decoded.rgb)
            .unwrap();
        for y in 0..height {
            for x in 0..width {
                let actual = tile[y * SOURCE_TILE_EDGE + x];
                let expected = reference[y * width + x];
                for channel in 0..3 {
                    assert!((actual[channel] - expected[channel]).abs() < 1.0e-6);
                }
            }
        }
        assert_eq!(tile[width], [0.0; 3]);
        drop(reader);
        drop(source);
        assert!(std::fs::read_dir(&directory).unwrap().next().is_none());
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn prepared_source_reports_progress_and_observes_cancellation() {
        let width = 320usize;
        let height = 160usize;
        let mut image = LinearImage::new(width, height);
        for y in 0..height {
            for x in 0..width {
                image.pixels[y * width + x] = [
                    (x as f32 + 1.0) / width as f32,
                    (y as f32 + 1.0) / height as f32,
                    0.25,
                ];
            }
        }
        let jpeg = encode_jpeg_v1(&image).unwrap();
        let geometry = geometry_for(width as u32, height as u32);
        let directory = test_directory("progress");
        let mut fractions = Vec::new();
        let source = PreparedSource::from_jpeg_with_progress(
            &geometry,
            &jpeg,
            &directory,
            &mut |fraction| fractions.push(fraction),
            &|| false,
        )
        .unwrap();
        assert!(!fractions.is_empty());
        assert!(fractions.iter().all(|&fraction| (0.0..=1.0).contains(&fraction)));
        assert!(fractions
            .windows(2)
            .all(|pair| pair[1] >= pair[0]));
        assert_eq!(fractions.last().copied(), Some(1.0));
        assert!(fractions.iter().any(|&fraction| fraction > 0.0 && fraction < 1.0));
        drop(source);
        let _ = std::fs::remove_dir_all(&directory);

        let cancelled = PreparedSource::from_jpeg_with_progress(
            &geometry,
            &jpeg,
            &directory,
            &mut |_| {},
            &|| true,
        );
        assert!(matches!(cancelled, Err(ImageError::Cancelled)));
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn prepared_reader_feeds_ewa_and_matches_full_linear_reference() {
        let width = 320usize;
        let height = 160usize;
        let mut image = LinearImage::new(width, height);
        for y in 0..height {
            for x in 0..width {
                image.pixels[y * width + x] = [
                    (x as f32 + 1.0) / width as f32,
                    (y as f32 + 1.0) / height as f32,
                    0.125,
                ];
            }
        }
        let jpeg = encode_jpeg_v1(&image).unwrap();
        let geometry = geometry_for(width as u32, height as u32);
        let directory = test_directory("ewa");
        let source = PreparedSource::from_jpeg(&geometry, &jpeg, &directory).unwrap();
        let probe = probe_jpeg(&jpeg).unwrap();
        let decoded = decode_upright_jpeg(&jpeg, 1).unwrap();
        let pixels = LinearConverter::new(probe.icc_profile.as_deref())
            .unwrap()
            .convert(&decoded.rgb)
            .unwrap();
        let reference = LinearImage {
            width,
            height,
            pixels,
        };
        let view = View::from_euler(
            0.0,
            0.0,
            0.0,
            50.0_f64.to_radians(),
            Aspect::R16x9,
        );
        let expected = render_ewa(&geometry, &view, &reference).unwrap();
        let mut reader = source.open_reader().unwrap();
        let actual = render_ewa_with_source_progress(
            &geometry,
            &view,
            &mut reader,
            &mut |_| {},
            &|| false,
        )
        .unwrap();
        assert_eq!(expected, actual);
        drop(reader);
        drop(source);
        let _ = std::fs::remove_dir_all(&directory);
    }
}
