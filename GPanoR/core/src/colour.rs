//! ICC-managed source colour -> linear-light sRGB working image.

use std::sync::OnceLock;

use lcms2::{Flags, Intent, PixelFormat, Profile, Transform};

use crate::error::{CoreError, Result};

const RELATIVE_INTENT: Intent = Intent::RelativeColorimetric;
const SOURCE_LUT_GRID: usize = 33;

/// Interleaved linear-light sRGB float pixels.
#[derive(Debug, Clone)]
pub struct LinearImage {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<[f32; 3]>,
}

/// A source-encoded RGB -> linear-sRGB 3D lookup table suitable for GPU upload.
/// The table is ordered B-major, then G, then R, matching the shader's indexing.
#[derive(Debug, Clone)]
pub struct SourceColourLut {
    pub grid: usize,
    pub values: Vec<[f32; 3]>,
}

/// Build a deterministic sRGB ICC profile for the JPEG output.
pub fn srgb_icc_profile() -> Result<Vec<u8>> {
    let mut icc = Profile::new_srgb()
        .icc()
        .map_err(|e| CoreError::Colour(format!("could not serialise sRGB profile: {e}")))?;
    // LittleCMS stamps newly generated profiles with the current time. Pin it
    // so the same source produces the same bytes (and tests can compare runs).
    const FIXED_CREATION_TIME: [u8; 12] = [
        0x07, 0xEA, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    ];
    if icc.len() >= 36 {
        icc[24..36].copy_from_slice(&FIXED_CREATION_TIME);
    }
    Ok(icc)
}

/// Apply the source ICC profile and return linear-light sRGB. No exposure or
/// tone adjustment is applied; this is the only colour transform in the core.
pub fn linearize_source(
    width: u32,
    height: u32,
    rgb16: &[u16],
    source_icc: &[u8],
) -> Result<LinearImage> {
    if rgb16.len() != width as usize * height as usize * 3 {
        return Err(CoreError::Colour("RGB buffer size does not match dimensions".into()));
    }
    let transform = source_transform(source_icc)?;

    let src: Vec<[u16; 3]> = rgb16
        .chunks_exact(3)
        .map(|c| [c[0], c[1], c[2]])
        .collect();
    let mut srgb16 = vec![[0u16; 3]; src.len()];
    transform.transform_pixels(&src, &mut srgb16);

    let lut = srgb16_lut();
    let pixels = srgb16
        .into_iter()
        .map(|p| [lut[p[0] as usize], lut[p[1] as usize], lut[p[2] as usize]])
        .collect();
    Ok(LinearImage {
        width,
        height,
        pixels,
    })
}

/// Build the GPU-side source-encoded RGB -> linear-sRGB lookup table using the
/// same ICC transform and black-point compensation as `linearize_source`.
pub fn build_source_colour_lut(source_icc: &[u8]) -> Result<SourceColourLut> {
    let transform = source_transform(source_icc)?;
    let grid = SOURCE_LUT_GRID;
    let mut rgb16: Vec<[u16; 3]> = Vec::with_capacity(grid * grid * grid);
    for b in 0..grid {
        let blue = grid_value(b, grid);
        for g in 0..grid {
            let green = grid_value(g, grid);
            for r in 0..grid {
                rgb16.push([grid_value(r, grid), green, blue]);
            }
        }
    }
    let mut srgb16 = vec![[0u16; 3]; rgb16.len()];
    transform.transform_pixels(&rgb16, &mut srgb16);
    let srgb = srgb16_lut();
    let values = srgb16
        .into_iter()
        .map(|p| [srgb[p[0] as usize], srgb[p[1] as usize], srgb[p[2] as usize]])
        .collect();
    Ok(SourceColourLut { grid, values })
}

fn grid_value(index: usize, grid: usize) -> u16 {
    ((index as f64 * 65535.0 / (grid - 1) as f64).round()) as u16
}

fn source_transform(source_icc: &[u8]) -> Result<Transform<[u16; 3], [u16; 3]>> {
    let source = Profile::new_icc(source_icc)
        .map_err(|e| CoreError::Colour(format!("invalid embedded ICC profile: {e}")))?;
    let srgb = Profile::new_srgb();
    Transform::new_flags(
        &source,
        PixelFormat::RGB_16,
        &srgb,
        PixelFormat::RGB_16,
        RELATIVE_INTENT,
        Flags::BLACKPOINT_COMPENSATION,
    )
    .map_err(|e| CoreError::Colour(format!("ICC transform failed: {e}")))
}

fn srgb16_lut() -> &'static [f32; 65536] {
    static LUT: OnceLock<[f32; 65536]> = OnceLock::new();
    LUT.get_or_init(|| {
        let mut table = [0.0f32; 65536];
        for (i, value) in table.iter_mut().enumerate() {
            *value = srgb_to_linear(i as f64 / 65535.0) as f32;
        }
        table
    })
}

fn srgb_to_linear(value: f64) -> f64 {
    if value <= 0.040_45 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

/// Convert a linear-light channel to 8-bit sRGB by rounding.
pub fn linear_to_srgb8(value: f32) -> u8 {
    let v = f64::from(value.clamp(0.0, 1.0));
    let encoded = if v <= 0.003_130_8 {
        12.92 * v
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    };
    (encoded * 255.0 + 0.5).clamp(0.0, 255.0) as u8
}

const BAYER8: [[u8; 8]; 8] = [
    [0, 32, 8, 40, 2, 34, 10, 42],
    [48, 16, 56, 24, 50, 18, 58, 26],
    [12, 44, 4, 36, 14, 46, 6, 38],
    [60, 28, 52, 20, 62, 30, 54, 22],
    [3, 35, 11, 43, 1, 33, 9, 41],
    [51, 19, 59, 27, 49, 17, 57, 25],
    [15, 47, 7, 39, 13, 45, 5, 37],
    [63, 31, 55, 23, 61, 29, 53, 21],
];

/// Convert a linear-light channel to 8-bit sRGB with deterministic 8x8 ordered
/// dithering at the final pixel position. Endpoints stay fixed; the threshold
/// is offset by half a step so the 64 levels are centred and unbiased.
pub fn linear_to_srgb8_dithered(value: f32, x: u32, y: u32) -> u8 {
    let v = f64::from(value.clamp(0.0, 1.0));
    let encoded = if v <= 0.003_130_8 {
        12.92 * v
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    };
    let threshold =
        (f64::from(BAYER8[(y & 7) as usize][(x & 7) as usize]) + 0.5) / 64.0;
    (encoded * 255.0 + threshold).floor().clamp(0.0, 255.0) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_srgb_profile_is_stable() {
        let a = srgb_icc_profile().unwrap();
        let b = srgb_icc_profile().unwrap();
        assert!(!a.is_empty());
        assert_eq!(a, b);
    }

    #[test]
    fn identity_srgb_profile_linearizes_known_values() {
        let icc = srgb_icc_profile().unwrap();
        let image = linearize_source(1, 1, &[0, 32768, 65535], &icc).unwrap();
        // LittleCMS black-point compensation can leave a few 16-bit LSBs.
        // Below 1e-4 linear the residual is under a third of an 8-bit sRGB code.
        assert!(image.pixels[0][0] < 1e-4);
        assert!((image.pixels[0][1] - 0.215_86).abs() < 0.01);
        assert!((image.pixels[0][2] - 1.0).abs() < 1e-5);
    }

    #[test]
    fn source_colour_lut_has_expected_grid_shape() {
        let icc = srgb_icc_profile().unwrap();
        let lut = build_source_colour_lut(&icc).unwrap();
        assert_eq!(lut.grid, SOURCE_LUT_GRID);
        assert_eq!(lut.values.len(), SOURCE_LUT_GRID.pow(3));
        // B-major, G, R-minor ordering: the last entry is white.
        assert!((lut.values[0][0]).abs() < 1e-6);
        assert!((lut.values.last().unwrap()[2] - 1.0).abs() < 1e-4);
    }

    #[test]
    fn srgb_round_trip_endpoints() {
        assert_eq!(linear_to_srgb8(0.0), 0);
        assert_eq!(linear_to_srgb8(1.0), 255);
        assert_eq!(linear_to_srgb8_dithered(0.0, 0, 0), 0);
        assert_eq!(linear_to_srgb8_dithered(1.0, 7, 7), 255);
    }

    #[test]
    fn ordered_dither_spans_neighbouring_codes() {
        let mut low = 255u8;
        let mut high = 0u8;
        for y in 0..8 {
            for x in 0..8 {
                let value = linear_to_srgb8_dithered(0.5, x, y);
                low = low.min(value);
                high = high.max(value);
            }
        }
        assert!(high - low <= 1, "dither spread {low}..={high}");
        assert!(high > low, "the chosen value should span two codes");
    }
}
