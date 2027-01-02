//! Minimal v0 TIFF reader. The source is expected to be an 8/16-bit RGB
//! single-page TIFF. EXIF orientation is applied to the pixel raster; the
//! returned image is upright. Unsupported layouts fail loudly.

use std::io::BufReader;
use std::path::Path;

use tiff::decoder::{Decoder, DecodingResult, Limits};
use tiff::tags::Tag;
use tiff::ColorType;

use crate::error::{CoreError, Result};
use crate::input::SourceInput;

/// The fixed 8256x6192 RGB16 source needs about 292.5 MiB decoded, above the
/// tiff crate's default 256 MiB ceiling. Keep a bounded ceiling large enough
/// for that source rather than disabling decoder limits entirely.
const MAX_DECODING_BYTES: usize = 512 * 1024 * 1024;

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
    decode_tiff_source(&SourceInput::from(path))
}

/// Decode a TIFF from a path or an already-open descriptor.
pub fn decode_tiff_source(source: &SourceInput) -> Result<DecodedTiff> {
    let file = source.open()?;
    let mut limits = Limits::default();
    limits.decoding_buffer_size = MAX_DECODING_BYTES;
    limits.intermediate_buffer_size = MAX_DECODING_BYTES;
    let mut decoder = Decoder::new(BufReader::new(file))
        .map_err(|e| CoreError::Tiff(e.to_string()))?
        .with_limits(limits);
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
    use crate::colour::srgb_icc_profile;
    use std::fs::File;
    use std::time::{SystemTime, UNIX_EPOCH};
    use tiff::encoder::{colortype::RGB8, Compression, DeflateLevel, TiffEncoder};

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

    fn temp_path(label: &str) -> std::path::PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "gpanor-tiff-{label}-{}-{stamp}",
            std::process::id()
        ))
    }

    fn rgb8_pattern() -> Vec<u8> {
        (0..64 * 48)
            .flat_map(|i| [(i % 251) as u8, ((i * 7) % 253) as u8, ((i * 13) % 255) as u8])
            .collect()
    }

    fn expanded_rgb8(data: &[u8]) -> Vec<u16> {
        data.iter().map(|v| u16::from(*v) * 257).collect()
    }

    fn write_encoded_tiff(path: &Path, compression: Compression, icc: &[u8], data: &[u8]) {
        let file = File::create(path).unwrap();
        let mut encoder = TiffEncoder::new(file)
            .unwrap()
            .with_compression(compression);
        let mut image = encoder.new_image::<RGB8>(64, 48).unwrap();
        image.encoder().write_tag(Tag::IccProfile, icc).unwrap();
        image.rows_per_strip(8).unwrap();
        image.write_data(data).unwrap();
    }

    #[test]
    fn lzw_and_packbits_rgb8_tiffs_decode_with_icc() {
        let icc = srgb_icc_profile().unwrap();
        let data = rgb8_pattern();
        let expected = expanded_rgb8(&data);
        for (label, compression) in [
            ("lzw", Compression::Lzw),
            ("deflate", Compression::Deflate(DeflateLevel::default())),
            ("packbits", Compression::Packbits),
        ] {
            let path = temp_path(label);
            write_encoded_tiff(&path, compression, &icc, &data);
            let decoded = decode_tiff(&path).unwrap();
            assert_eq!((decoded.width, decoded.height), (64, 48));
            assert_eq!(decoded.icc.as_deref(), Some(icc.as_slice()));
            assert_eq!(decoded.rgb16, expected);
            let _ = std::fs::remove_file(&path);
        }
    }

    #[test]
    fn bigtiff_rgb8_decodes_with_icc() {
        let icc = srgb_icc_profile().unwrap();
        let data = rgb8_pattern();
        let path = temp_path("bigtiff");
        {
            let file = File::create(&path).unwrap();
            let mut encoder = TiffEncoder::new_big(file).unwrap();
            let mut image = encoder.new_image::<RGB8>(64, 48).unwrap();
            image.encoder().write_tag(Tag::IccProfile, icc.as_slice()).unwrap();
            image.write_data(&data).unwrap();
        }
        let decoded = decode_tiff(&path).unwrap();
        assert_eq!((decoded.width, decoded.height), (64, 48));
        assert_eq!(decoded.icc.as_deref(), Some(icc.as_slice()));
        assert_eq!(decoded.rgb16, expanded_rgb8(&data));
        let _ = std::fs::remove_file(&path);
    }

    fn add_entry(out: &mut Vec<u8>, tag: u16, typ: u16, count: u32, value: u32) {
        out.extend_from_slice(&tag.to_le_bytes());
        out.extend_from_slice(&typ.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&value.to_le_bytes());
    }

    fn write_tiled_rgb8_tiff(path: &Path, icc: &[u8]) {
        const WIDTH: u32 = 64;
        const HEIGHT: u32 = 48;
        const TILE_W: u32 = 32;
        const TILE_H: u32 = 16;
        let tiles_x = WIDTH / TILE_W;
        let tiles_y = HEIGHT / TILE_H;
        let tiles = tiles_x * tiles_y;
        let tile_len = (TILE_W * TILE_H * 3) as usize;
        let entries = 12u16;
        let ifd_size = 2usize + entries as usize * 12 + 4;
        let bits_offset = 8 + ifd_size;
        let offsets_offset = bits_offset + 6;
        let counts_offset = offsets_offset + tiles as usize * 4;
        let icc_offset = counts_offset + tiles as usize * 4;
        let tile_data_offset = icc_offset + icc.len() + (icc.len() % 2);

        let mut tiles_data = Vec::new();
        for ty in 0..tiles_y {
            for tx in 0..tiles_x {
                for y in 0..TILE_H {
                    for x in 0..TILE_W {
                        let gx = tx * TILE_W + x;
                        let gy = ty * TILE_H + y;
                        tiles_data.extend_from_slice(&[gx as u8, gy as u8, (gx + gy) as u8]);
                    }
                }
            }
        }
        assert_eq!(tiles_data.len(), tiles as usize * tile_len);

        let mut b = Vec::new();
        b.extend_from_slice(b"II");
        b.extend_from_slice(&42u16.to_le_bytes());
        b.extend_from_slice(&8u32.to_le_bytes());
        b.extend_from_slice(&entries.to_le_bytes());
        add_entry(&mut b, 256, 4, 1, WIDTH);
        add_entry(&mut b, 257, 4, 1, HEIGHT);
        add_entry(&mut b, 258, 3, 3, bits_offset as u32);
        add_entry(&mut b, 259, 3, 1, 1);
        add_entry(&mut b, 262, 3, 1, 2);
        add_entry(&mut b, 277, 3, 1, 3);
        add_entry(&mut b, 284, 3, 1, 1);
        add_entry(&mut b, 322, 4, 1, TILE_W);
        add_entry(&mut b, 323, 4, 1, TILE_H);
        add_entry(&mut b, 324, 4, tiles, offsets_offset as u32);
        add_entry(&mut b, 325, 4, tiles, counts_offset as u32);
        add_entry(&mut b, 34675, 7, icc.len() as u32, icc_offset as u32);
        b.extend_from_slice(&0u32.to_le_bytes());
        for _ in 0..3 {
            b.extend_from_slice(&8u16.to_le_bytes());
        }
        for index in 0..tiles as usize {
            let offset = tile_data_offset + index * tile_len;
            b.extend_from_slice(&(offset as u32).to_le_bytes());
        }
        for _ in 0..tiles {
            b.extend_from_slice(&(tile_len as u32).to_le_bytes());
        }
        b.extend_from_slice(icc);
        if icc.len() % 2 == 1 {
            b.push(0);
        }
        assert_eq!(b.len(), tile_data_offset);
        b.extend_from_slice(&tiles_data);
        std::fs::write(path, b).unwrap();
    }

    #[test]
    fn tiled_rgb8_tiff_decodes_in_tile_order() {
        let icc = srgb_icc_profile().unwrap();
        let path = temp_path("tiled");
        write_tiled_rgb8_tiff(&path, &icc);
        let decoded = decode_tiff(&path).unwrap();
        assert_eq!((decoded.width, decoded.height), (64, 48));
        assert_eq!(decoded.icc.as_deref(), Some(icc.as_slice()));
        for y in 0..48usize {
            for x in 0..64usize {
                let index = (y * 64 + x) * 3;
                let expected = [
                    x as u16 * 257,
                    y as u16 * 257,
                    (x + y) as u16 * 257,
                ];
                assert_eq!(&decoded.rgb16[index..index + 3], &expected);
            }
        }
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn truncated_tiff_is_rejected() {
        let icc = srgb_icc_profile().unwrap();
        let data = rgb8_pattern();
        let path = temp_path("truncated");
        write_encoded_tiff(&path, Compression::Uncompressed, &icc, &data);
        let bytes = std::fs::read(&path).unwrap();
        std::fs::write(&path, &bytes[..bytes.len() / 2]).unwrap();
        assert!(decode_tiff(&path).is_err());
        let _ = std::fs::remove_file(&path);
    }
}
