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
use crate::imageio::{decode_upright_jpeg, ImageError};
use crate::jpeg::probe_jpeg;

/// Edge length of one source tile.
pub const SOURCE_TILE_EDGE: usize = 512;
const SOURCE_TILE_PIXELS: usize = SOURCE_TILE_EDGE * SOURCE_TILE_EDGE;
const SOURCE_TILE_CHANNELS: usize = 3;
const SOURCE_TILE_FLOATS: usize = SOURCE_TILE_PIXELS * SOURCE_TILE_CHANNELS;
const SOURCE_TILE_BYTES: usize = SOURCE_TILE_FLOATS * std::mem::size_of::<f32>();
const SOURCE_BYTES_PER_PIXEL: usize = SOURCE_TILE_CHANNELS * std::mem::size_of::<f32>();

static NEXT_PREPARED: AtomicU64 = AtomicU64::new(1);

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
        let probe = probe_jpeg(source_jpeg)?;
        let orientation = if geometry.exif_orientation == 0 {
            1
        } else {
            geometry.exif_orientation
        };
        let decoded = decode_upright_jpeg(source_jpeg, orientation)?;
        if decoded.width != geometry.source_w || decoded.height != geometry.source_h {
            return Err(ImageError::DimensionMismatch {
                actual_w: decoded.width,
                actual_h: decoded.height,
                expected_w: geometry.source_w,
                expected_h: geometry.source_h,
            });
        }
        let converter = LinearConverter::new(probe.icc_profile.as_deref())?;
        let width = decoded.width as usize;
        let height = decoded.height as usize;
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

        for tile_y in 0..tiles_y {
            for tile_x in 0..tiles_x {
                let x0 = tile_x * SOURCE_TILE_EDGE;
                let y0 = tile_y * SOURCE_TILE_EDGE;
                let tile_w = (width - x0).min(SOURCE_TILE_EDGE);
                let tile_h = (height - y0).min(SOURCE_TILE_EDGE);
                let mut source_rgb = Vec::with_capacity(tile_w * tile_h * 3);
                for row in 0..tile_h {
                    let start = ((y0 + row) * width + x0) * 3;
                    source_rgb.extend_from_slice(&decoded.rgb[start..start + tile_w * 3]);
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
            }
        }
        file.flush()
            .map_err(|error| ImageError::Scratch(error.to_string()))?;
        guard.armed = false;
        Ok(Arc::new(Self {
            path,
            width: decoded.width,
            height: decoded.height,
            tiles_x: tiles_x as u32,
            tiles_y: tiles_y as u32,
        }))
    }

    /// Open an independent read-only tile reader.
    pub fn open_reader(self: &Arc<Self>) -> Result<PreparedTileReader, ImageError> {
        let file = File::open(&self.path).map_err(|error| ImageError::Scratch(error.to_string()))?;
        Ok(PreparedTileReader {
            source: Arc::clone(self),
            file,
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
    use crate::gpano::{Pose, ValidationState};
    use crate::jpeg::probe_jpeg;
    use crate::resample::LinearImage;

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
}
