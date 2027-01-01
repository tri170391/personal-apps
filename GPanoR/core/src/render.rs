//! CPU renderer (v0 bootstrap).
//!
//! This first CPU path uses bilinear filtering in linear light. It exists to
//! prove the fixed geometry, colour pipeline and JPEG/GPano output end to end.
//! The high-quality EWA reference and the GPU-default backend replace/extend
//! this path in the next slices.

use crate::colour::{linear_to_srgb8, LinearImage};
use crate::error::{CoreError, Result};
use crate::geometry::{final_pixel_to_lens, lens_in_source};
use crate::profile::TemplateProfile;

/// Interleaved 8-bit sRGB output pixels.
#[derive(Debug, Clone)]
pub struct Rgb8Image {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<[u8; 3]>,
}

/// Bilinear CPU render of the final cropped output. Missing source coverage is
/// black, matching the template's no-synthesis policy.
pub fn render_cpu_bilinear(profile: &TemplateProfile, source: &LinearImage) -> Result<Rgb8Image> {
    if source.width != profile.source.width || source.height != profile.source.height {
        return Err(CoreError::DimensionMismatch {
            width: source.width,
            height: source.height,
            expected_width: profile.source.width,
            expected_height: profile.source.height,
        });
    }
    let out_w = profile.cropped_width();
    let out_h = profile.cropped_height();
    let mut pixels = Vec::with_capacity(out_w as usize * out_h as usize);
    for y in 0..out_h {
        for x in 0..out_w {
            let rgb = match final_pixel_to_lens(profile, x, y) {
                Some(p) if lens_in_source(profile, &p) => {
                    let c = sample_bilinear(source, p.u, p.v);
                    [
                        linear_to_srgb8(c[0]),
                        linear_to_srgb8(c[1]),
                        linear_to_srgb8(c[2]),
                    ]
                }
                _ => [0, 0, 0],
            };
            pixels.push(rgb);
        }
    }
    Ok(Rgb8Image {
        width: out_w,
        height: out_h,
        pixels,
    })
}

fn sample_bilinear(source: &LinearImage, u: f64, v: f64) -> [f32; 3] {
    let x = u - 0.5;
    let y = v - 0.5;
    let x0 = x.floor();
    let y0 = y.floor();
    let fx = (x - x0) as f32;
    let fy = (y - y0) as f32;
    let max_x = source.width as i64 - 1;
    let max_y = source.height as i64 - 1;
    let ix0 = (x0 as i64).clamp(0, max_x) as usize;
    let iy0 = (y0 as i64).clamp(0, max_y) as usize;
    let ix1 = (x0 as i64 + 1).clamp(0, max_x) as usize;
    let iy1 = (y0 as i64 + 1).clamp(0, max_y) as usize;
    let w = source.width as usize;
    let p00 = source.pixels[iy0 * w + ix0];
    let p10 = source.pixels[iy0 * w + ix1];
    let p01 = source.pixels[iy1 * w + ix0];
    let p11 = source.pixels[iy1 * w + ix1];
    let mut out = [0.0f32; 3];
    for c in 0..3 {
        let top = p00[c] * (1.0 - fx) + p10[c] * fx;
        let bottom = p01[c] * (1.0 - fx) + p11[c] * fx;
        out[c] = top * (1.0 - fy) + bottom * fy;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::{FisheyeProjection, OutputPano, SourceLens};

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

    fn constant(width: u32, height: u32, rgb: [f32; 3]) -> LinearImage {
        LinearImage {
            width,
            height,
            pixels: vec![rgb; width as usize * height as usize],
        }
    }

    #[test]
    fn render_covers_centre_and_blacks_missing_corners() {
        let profile = small_profile();
        let src = constant(64, 48, [0.25, 0.5, 1.0]);
        let out = render_cpu_bilinear(&profile, &src).unwrap();
        assert_eq!((out.width, out.height), (96, 75));
        let centre = out.pixels[(75 / 2) as usize * out.width as usize + 48];
        assert_eq!(centre, [linear_to_srgb8(0.25), linear_to_srgb8(0.5), 255]);
        assert_eq!(out.pixels[0], [0, 0, 0]);
    }

    #[test]
    fn dimension_mismatch_is_rejected() {
        let profile = small_profile();
        let src = constant(63, 48, [0.0; 3]);
        assert!(matches!(
            render_cpu_bilinear(&profile, &src),
            Err(CoreError::DimensionMismatch { .. })
        ));
    }
}
