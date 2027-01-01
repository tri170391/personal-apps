//! Minimal v0 TIFF reader. The source is expected to be an 8/16-bit RGB
//! single-page TIFF. EXIF orientation is applied to the pixel raster; the
//! returned image is upright. Unsupported layouts fail loudly.

use std::fs::File;
use std::io::BufReader;
use std::path::Path;

use tiff::decoder::{Decoder, DecodingResult};
use tiff::tags::Tag;
use tiff::ColorType;

use crate::error::{CoreError, Result};

/// Decoded RGB16 source image (values in the embedded source profile's encoding)
/// together with the embedded ICC profile.
#[derive(Debug, Clone)]
pub struct DecodedTiff {
    pub width: u32,
    pub height: u32,
    /// Interleaved RGB, three u16 samples per pixel.
    pub rgb16: Vec<u16>,
    pub icc: Option<Vec<u8>>,
}

pub fn decode_tiff(path: &Path) -> Result<DecodedTiff> {
    let file = File::open(path).map_err(|e| CoreError::Path {
        path: path.to_path_buf(),
        message: e.to_string(),
    })?;
    let mut decoder = Decoder::new(BufReader::new(file)).map_err(|e| CoreError::Tiff(e.to_string()))?;
    let (width, height) = decoder.dimensions().map_err(|e| CoreError::Tiff(e.to_string()))?;
    let color = decoder.colortype().map_err(|e| CoreError::Tiff(e.to_string()))?;
    let depth = match color {
        ColorType::RGB(bits) => bits,
        other => {
            return Err(CoreError::InvalidInput(format!(
                "unsupported TIFF colour type {other:?}; v0 accepts 8/16-bit RGB only"
            )))
        }
    };

    let icc = match decoder.find_tag(Tag::IccProfile).map_err(|e| CoreError::Tiff(e.to_string()))? {
        Some(_) => Some(
            decoder
                .get_tag_u8_vec(Tag::IccProfile)
                .map_err(|e| CoreError::Tiff(e.to_string()))?,
        ),
        None => None,
    };

    let orientation = decoder
        .find_tag_unsigned::<u32>(Tag::Orientation)
        .map_err(|e| CoreError::Tiff(e.to_string()))?
        .unwrap_or(1);

    let mut result = if depth == 8 {
        DecodingResult::U8(Vec::new())
    } else {
        DecodingResult::U16(Vec::new())
    };
    decoder
        .read_image_to_buffer(&mut result)
        .map_err(|e| CoreError::Tiff(e.to_string()))?;

    let rgb16 = match (depth, result) {
        (8, DecodingResult::U8(data)) => data.into_iter().map(u16::from).map(|v| v * 257).collect(),
        (16, DecodingResult::U16(data)) => data,
        _ => return Err(CoreError::InvalidInput("TIFF sample format does not match RGB bit depth".into())),
    };

    let expected = width as usize * height as usize * 3;
    if rgb16.len() != expected {
        return Err(CoreError::InvalidInput(format!(
            "TIFF produced {} RGB samples, expected {expected}",
            rgb16.len()
        )));
    }

    let (width, height, rgb16) = apply_orientation(width, height, &rgb16, orientation)?;
    Ok(DecodedTiff { width, height, rgb16, icc })
}

fn apply_orientation(
    width: u32,
    height: u32,
    src: &[u16],
    orientation: u32,
) -> Result<(u32, u32, Vec<u16>)> {
    if orientation == 1 {
        return Ok((width, height, src.to_vec()));
    }
    if !(2..=8).contains(&orientation) {
        return Err(CoreError::InvalidInput(format!(
            "unsupported EXIF orientation {orientation}"
        )));
    }
    let swap = orientation >= 5;
    let dst_width = if swap { height } else { width };
    let dst_height = if swap { width } else { height };
    let mut dst = vec![0u16; src.len()];
    let (sw, sh) = (width as usize, height as usize);
    for dy in 0..dst_height as usize {
        for dx in 0..dst_width as usize {
            let (sx, sy) = match orientation {
                2 => (sw - 1 - dx, dy),
                3 => (sw - 1 - dx, sh - 1 - dy),
                4 => (dx, sh - 1 - dy),
                5 => (dy, dx),
                6 => (dy, sh - 1 - dx),
                7 => (sw - 1 - dy, sh - 1 - dx),
                8 => (sw - 1 - dy, dx),
                _ => unreachable!(),
            };
            let si = (sy * sw + sx) * 3;
            let di = (dy * dst_width as usize + dx) * 3;
            dst[di..di + 3].copy_from_slice(&src[si..si + 3]);
        }
    }
    Ok((dst_width, dst_height, dst))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(w: u32, h: u32) -> Vec<u16> {
        (0..w * h).flat_map(|i| [i as u16, i as u16 + 1000, i as u16 + 2000]).collect()
    }

    #[test]
    fn orientation_6_rotates_the_raster() {
        let src = sample(2, 2);
        let (w, h, out) = apply_orientation(2, 2, &src, 6).unwrap();
        assert_eq!((w, h), (2, 2));
        // dest(0,0) = source(0,1); dest(1,0) = source(0,0).
        let px = |x: usize, y: usize| out[(y * 2 + x) * 3];
        assert_eq!(px(0, 0), 2);
        assert_eq!(px(1, 0), 0);
    }

    #[test]
    fn orientation_8_on_a_non_square_image_swaps_axes() {
        let src = sample(3, 2);
        let (w, h, out) = apply_orientation(3, 2, &src, 8).unwrap();
        assert_eq!((w, h), (2, 3));
        // dest(0,0) = source(W-1, 0) = source(2,0); dest(0,2) = source(0,0).
        let px = |x: usize, y: usize| out[(y * 2 + x) * 3];
        assert_eq!(px(0, 0), 2);
        assert_eq!(px(0, 2), 0);
        assert_eq!(px(1, 2), 3);
    }

    #[test]
    fn orientation_7_on_a_non_square_image_is_in_bounds() {
        let src = sample(3, 2);
        let (w, h, out) = apply_orientation(3, 2, &src, 7).unwrap();
        assert_eq!((w, h), (2, 3));
        // dest(0,0) = source(W-1, H-1) = source(2,1).
        let px = |x: usize, y: usize| out[(y * 2 + x) * 3];
        assert_eq!(px(0, 0), 5);
    }
}
