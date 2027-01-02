//! CPU renderer (v0 bootstrap).
//!
//! The CPU reference is an elliptical-weighted-average (EWA) LanczosSharp
//! renderer in linear light. The bilinear path remains as a fast bootstrap/test
//! sampler; the GPU-default backend will reuse the EWA sampling design.

use std::f64::consts::PI;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use crate::colour::{linear_to_srgb8_dithered, LinearImage};
use crate::error::{CoreError, Result};
use crate::geometry::{canvas_point_to_lens, final_pixel_to_lens, lens_in_source};
use crate::profile::TemplateProfile;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RenderBackend {
    /// Try the GPU and fall back to the CPU reference with a recorded reason.
    #[default]
    Auto,
    /// Force the CPU EWA reference.
    Cpu,
    /// Require the GPU backend; fail rather than fall back.
    Gpu,
}

/// Blur applied to the Jinc-windowed Jinc kernel (ImageMagick/Robidoux EWA
/// LanczosSharp design; the Bessel function is computed independently below).
pub const EWA_LANCZOS_SHARP_BLUR: f64 = 0.989_102_836_755_847_5;
pub const JINC_FIRST_ZERO: f64 = 1.219_669_891_266_504_5;
pub const JINC_THIRD_ZERO: f64 = 3.238_315_484_166_236_2;
/// Effective support radius in output-pixel units.
pub const EWA_LANCZOS_SHARP_SUPPORT: f64 = JINC_THIRD_ZERO * EWA_LANCZOS_SHARP_BLUR;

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
                        linear_to_srgb8_dithered(c[0], x, y),
                        linear_to_srgb8_dithered(c[1], x, y),
                        linear_to_srgb8_dithered(c[2], x, y),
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

/// EWA reference render. A pixel centre outside the source is black; inside
/// pixels use only in-source taps and renormalise their weights.
pub fn render_cpu_ewa(profile: &TemplateProfile, source: &LinearImage) -> Result<Rgb8Image> {
    render_cpu_ewa_with_cancel(profile, source, None)
}

/// EWA reference render with an optional in-flight cancellation flag.
pub fn render_cpu_ewa_with_cancel(
    profile: &TemplateProfile,
    source: &LinearImage,
    cancel: Option<&AtomicBool>,
) -> Result<Rgb8Image> {
    render_cpu_ewa_with_progress(profile, source, cancel, None)
}

/// Full-size CPU renders use available cores for independent output rows.
const CPU_EWA_PARALLEL_MIN_PIXELS: u64 = 1_000_000;

fn available_cpu_threads() -> usize {
    std::thread::available_parallelism()
        .map(|count| count.get())
        .unwrap_or(1)
}

/// EWA reference render with optional cancellation and 0..1 progress callbacks.
pub fn render_cpu_ewa_with_progress(
    profile: &TemplateProfile,
    source: &LinearImage,
    cancel: Option<&AtomicBool>,
    progress: Option<&dyn Fn(f32)>,
) -> Result<Rgb8Image> {
    let pixels = u64::from(profile.cropped_width()) * u64::from(profile.cropped_height());
    let threads = if pixels >= CPU_EWA_PARALLEL_MIN_PIXELS {
        available_cpu_threads()
    } else {
        1
    };
    render_cpu_ewa_with_progress_threads(profile, source, cancel, progress, threads)
}

/// Internal entry allowing tests to force a thread count.
fn render_cpu_ewa_with_progress_threads(
    profile: &TemplateProfile,
    source: &LinearImage,
    cancel: Option<&AtomicBool>,
    progress: Option<&dyn Fn(f32)>,
    threads: usize,
) -> Result<Rgb8Image> {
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
    if out_w == 0 || out_h == 0 {
        if let Some(callback) = progress {
            callback(1.0);
        }
        return Ok(Rgb8Image {
            width: out_w,
            height: out_h,
            pixels: Vec::new(),
        });
    }
    let out_w_usize = out_w as usize;
    let mut pixels = vec![[0u8; 3]; out_w_usize * out_h as usize];
    let threads = threads.max(1).min(out_h as usize);
    if threads <= 1 {
        let progress_stride = (out_h / 100).max(1);
        for (y, row) in pixels.chunks_mut(out_w_usize).enumerate() {
            let y = y as u32;
            if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
                return Err(CoreError::Cancelled);
            }
            render_cpu_ewa_row(profile, source, y, row);
            if y % progress_stride == 0 {
                if let Some(callback) = progress {
                    callback(((y + 1) as f32 / out_h as f32).clamp(0.0, 1.0));
                }
            }
        }
        if let Some(callback) = progress {
            callback(1.0);
        }
        return Ok(Rgb8Image {
            width: out_w,
            height: out_h,
            pixels,
        });
    }

    let band_rows = (out_h as usize).div_ceil(threads);
    let chunk_len = out_w_usize * band_rows;
    let rows_done = AtomicUsize::new(0);
    let rows_done = &rows_done;
    let (done_tx, done_rx) = mpsc::channel::<()>();
    let mut worker_count = 0usize;
    std::thread::scope(|scope| {
        for (band_index, band) in pixels.chunks_mut(chunk_len).enumerate() {
            let start_y = (band_index * band_rows) as u32;
            if start_y >= out_h {
                break;
            }
            let done_tx = done_tx.clone();
            worker_count += 1;
            scope.spawn(move || {
                for (offset, row) in band.chunks_mut(out_w_usize).enumerate() {
                    let y = start_y + offset as u32;
                    if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
                        break;
                    }
                    render_cpu_ewa_row(profile, source, y, row);
                    rows_done.fetch_add(1, Ordering::Relaxed);
                }
                let _ = done_tx.send(());
            });
        }
        drop(done_tx);
        let progress_stride = (out_h as usize / 100).max(1);
        let mut last_reported = 0usize;
        let mut finished = 0usize;
        while finished < worker_count {
            match done_rx.recv_timeout(Duration::from_millis(100)) {
                Ok(()) => finished += 1,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
            let done = rows_done.load(Ordering::Relaxed);
            if done >= last_reported + progress_stride {
                if let Some(callback) = progress {
                    callback((done as f32 / out_h as f32).clamp(0.0, 1.0));
                }
                last_reported = done;
            }
        }
    });
    if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
        return Err(CoreError::Cancelled);
    }
    if let Some(callback) = progress {
        callback(1.0);
    }
    Ok(Rgb8Image {
        width: out_w,
        height: out_h,
        pixels,
    })
}

fn render_cpu_ewa_row(profile: &TemplateProfile, source: &LinearImage, y: u32, row: &mut [[u8; 3]]) {
    for (x, pixel) in row.iter_mut().enumerate() {
        let x = x as u32;
        let rgb = match final_pixel_to_lens(profile, x, y) {
            Some(centre) if lens_in_source(profile, &centre) => {
                let gx = f64::from(profile.output.crop_left) + f64::from(x) + 0.5;
                let gy = f64::from(profile.output.crop_top) + f64::from(y) + 0.5;
                let sampled = jacobian_at(profile, gx, gy)
                    .and_then(|j| sample_ewa(source, centre.u, centre.v, j))
                    .unwrap_or_else(|| sample_bilinear(source, centre.u, centre.v));
                [
                    linear_to_srgb8_dithered(sampled[0], x, y),
                    linear_to_srgb8_dithered(sampled[1], x, y),
                    linear_to_srgb8_dithered(sampled[2], x, y),
                ]
            }
            _ => [0, 0, 0],
        };
        *pixel = rgb;
    }
}

pub(crate) fn jacobian_at(
    profile: &TemplateProfile,
    gx: f64,
    gy: f64,
) -> Option<[[f64; 2]; 2]> {
    const EPS: f64 = 1e-3;
    let pxp = canvas_point_to_lens(profile, gx + EPS, gy)?;
    let pxm = canvas_point_to_lens(profile, gx - EPS, gy)?;
    let pyp = canvas_point_to_lens(profile, gx, gy + EPS)?;
    let pym = canvas_point_to_lens(profile, gx, gy - EPS)?;
    let inv = 1.0 / (2.0 * EPS);
    Some([
        [(pxp.u - pxm.u) * inv, (pyp.u - pym.u) * inv],
        [(pxp.v - pxm.v) * inv, (pyp.v - pym.v) * inv],
    ])
}

fn sample_ewa(
    source: &LinearImage,
    point_u: f64,
    point_v: f64,
    jacobian: [[f64; 2]; 2],
) -> Option<[f32; 3]> {
    let [[j00, j01], [j10, j11]] = jacobian;
    let det = j00 * j11 - j01 * j10;
    if !det.is_finite() || det.abs() < 1e-18 {
        return None;
    }
    let support = EWA_LANCZOS_SHARP_SUPPORT;
    let extent_x = support * (j00 * j00 + j01 * j01).sqrt();
    let extent_y = support * (j10 * j10 + j11 * j11).sqrt();
    let min_x = (point_u - extent_x - 0.5).floor() as i64;
    let max_x = (point_u + extent_x - 0.5).ceil() as i64;
    let min_y = (point_v - extent_y - 0.5).floor() as i64;
    let max_y = (point_v + extent_y - 0.5).ceil() as i64;
    let x0 = min_x.max(0);
    let x1 = max_x.min(i64::from(source.width) - 1);
    let y0 = min_y.max(0);
    let y1 = max_y.min(i64::from(source.height) - 1);
    if x0 > x1 || y0 > y1 {
        return None;
    }
    let inverse_det = 1.0 / det;
    let source_width = source.width as usize;
    let mut sum = [0.0f64; 3];
    let mut weight_sum = 0.0f64;
    for source_y in y0..=y1 {
        let ey = source_y as f64 + 0.5 - point_v;
        for source_x in x0..=x1 {
            let ex = source_x as f64 + 0.5 - point_u;
            let ux = (j11 * ex - j01 * ey) * inverse_det;
            let uy = (-j10 * ex + j00 * ey) * inverse_det;
            let radius = (ux * ux + uy * uy).sqrt();
            if radius >= support {
                continue;
            }
            let weight = ewa_lanczos_sharp_weight(radius);
            if weight == 0.0 {
                continue;
            }
            let p = source.pixels[source_y as usize * source_width + source_x as usize];
            sum[0] += f64::from(p[0]) * weight;
            sum[1] += f64::from(p[1]) * weight;
            sum[2] += f64::from(p[2]) * weight;
            weight_sum += weight;
        }
    }
    if !weight_sum.is_finite() || weight_sum <= 0.0 {
        return None;
    }
    Some([
        (sum[0] / weight_sum) as f32,
        (sum[1] / weight_sum) as f32,
        (sum[2] / weight_sum) as f32,
    ])
}

/// Jinc(x) = J1(pi*x)/x with its removable singularity filled in.
pub fn jinc(x: f64) -> f64 {
    if x == 0.0 {
        0.5 * PI
    } else {
        bessel_j1(PI * x) / x
    }
}

/// Radial EWA LanczosSharp weight for a radius in output-pixel units.
pub fn ewa_lanczos_sharp_weight(radius: f64) -> f64 {
    if !radius.is_finite() || radius < 0.0 || radius >= EWA_LANCZOS_SHARP_SUPPORT {
        return 0.0;
    }
    let x = radius / EWA_LANCZOS_SHARP_BLUR;
    jinc(x) * jinc(x * (JINC_FIRST_ZERO / JINC_THIRD_ZERO))
}

fn bessel_j1(x: f64) -> f64 {
    let y = x * 0.5;
    let y2 = y * y;
    let mut term = y;
    let mut sum = y;
    for k in 1..80 {
        term *= -y2 / (k as f64 * (k as f64 + 1.0));
        sum += term;
        if term.abs() <= 1e-18 * sum.abs().max(1.0) {
            break;
        }
    }
    sum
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
        assert_eq!(
            centre,
            [
                linear_to_srgb8_dithered(0.25, 48, 37),
                linear_to_srgb8_dithered(0.5, 48, 37),
                255,
            ]
        );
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

    #[test]
    fn bessel_j1_matches_known_values() {
        assert!(bessel_j1(0.0).abs() < 1e-15);
        assert!((bessel_j1(1.0) - 0.440_050_585_744_933_55).abs() < 1e-12);
        assert!((bessel_j1(2.0) - 0.576_724_807_756_873_4).abs() < 1e-12);
    }

    #[test]
    fn ewa_kernel_endpoints() {
        let at_zero = ewa_lanczos_sharp_weight(0.0);
        assert!((at_zero - (0.5 * PI) * (0.5 * PI)).abs() < 1e-12);
        assert_eq!(ewa_lanczos_sharp_weight(EWA_LANCZOS_SHARP_SUPPORT), 0.0);
        assert_eq!(ewa_lanczos_sharp_weight(-1.0), 0.0);
    }

    #[test]
    fn ewa_render_covers_centre_and_blacks_missing_corners() {
        let profile = small_profile();
        let src = constant(64, 48, [0.25, 0.5, 1.0]);
        let out = render_cpu_ewa(&profile, &src).unwrap();
        assert_eq!((out.width, out.height), (96, 75));
        let centre = out.pixels[(75 / 2) as usize * out.width as usize + 48];
        assert_eq!(
            centre,
            [
                linear_to_srgb8_dithered(0.25, 48, 37),
                linear_to_srgb8_dithered(0.5, 48, 37),
                255,
            ]
        );
        assert_eq!(out.pixels[0], [0, 0, 0]);
    }

    #[test]
    fn parallel_cpu_ewa_matches_single_thread() {
        let profile = small_profile();
        let source = constant(64, 48, [0.25, 0.5, 1.0]);
        let single = render_cpu_ewa_with_progress_threads(&profile, &source, None, None, 1).unwrap();
        let multi = render_cpu_ewa_with_progress_threads(&profile, &source, None, None, 4).unwrap();
        assert_eq!(single.pixels, multi.pixels);
    }

    #[test]
    fn cancellation_flag_stops_parallel_ewa_render() {
        let profile = small_profile();
        let source = constant(64, 48, [0.25, 0.5, 1.0]);
        let cancel = AtomicBool::new(true);
        assert!(matches!(
            render_cpu_ewa_with_progress_threads(&profile, &source, Some(&cancel), None, 4),
            Err(CoreError::Cancelled)
        ));
    }

    #[test]
    fn cancellation_flag_stops_ewa_render() {
        let profile = small_profile();
        let source = constant(64, 48, [0.25, 0.5, 1.0]);
        let cancel = AtomicBool::new(true);
        assert!(matches!(
            render_cpu_ewa_with_cancel(&profile, &source, Some(&cancel)),
            Err(CoreError::Cancelled)
        ));
    }
}
