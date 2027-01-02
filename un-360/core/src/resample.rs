//! EWA export resampler. The kernel is the ImageMagick-style EWA
//! LanczosSharp: Jinc-windowed Jinc, three lobes, with the Robidoux
//! blur 0.9891028367558475. The J1 approximation below follows
//! ImageMagick's MagickCore/resize.c; see THIRD_PARTY_NOTICES before
//! release.

use std::f64::consts::{FRAC_1_SQRT_2, PI};

use thiserror::Error;

use crate::gpano::PanoGeometry;
use crate::view::{OutputPlan, Projection, View};

/// Blur in ImageMagick terms for the EWA LanczosSharp filter used here.
pub const EWA_LANCZOS_SHARP_BLUR: f64 = 0.989_102_836_755_847_5;
pub const JINC_FIRST_ZERO: f64 = 1.219_669_891_266_504_5;
pub const JINC_THIRD_ZERO: f64 = 3.238_315_484_166_236_2;
/// Effective support radius in kernel (output-pixel) units.
pub const EWA_LANCZOS_SHARP_SUPPORT: f64 = JINC_THIRD_ZERO * EWA_LANCZOS_SHARP_BLUR;

#[derive(Debug, Error, PartialEq)]
pub enum ResampleError {
    #[error("the view has no valid output plan")]
    NoOutputPlan,
    #[error("render cancelled")]
    Cancelled,
    #[error("source dimensions do not match the GPano crop")]
    SourceSizeMismatch,
    #[error("invalid source coordinate mapping: {0}")]
    InvalidMapping(String),
    #[error("source sampling failed: {0}")]
    Source(String),
}

/// Linear-light RGB image. Values are unclamped working-space values.
#[derive(Debug, Clone, PartialEq)]
pub struct LinearImage {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<[f32; 3]>,
}

impl LinearImage {
    pub fn new(width: usize, height: usize) -> Self {
        Self {
            width,
            height,
            pixels: vec![[0.0; 3]; width * height],
        }
    }

    pub fn constant(width: usize, height: usize, value: [f32; 3]) -> Self {
        Self {
            width,
            height,
            pixels: vec![value; width * height],
        }
    }

    #[inline]
    fn get(&self, x: usize, y: usize) -> [f32; 3] {
        self.pixels[y * self.width + x]
    }
}

/// Read-only sampling interface used by the EWA loop. The export path can
/// supply a tile cache instead of a full linear image.
pub(crate) trait LinearSource {
    fn width(&self) -> usize;
    fn height(&self) -> usize;
    fn sample(&mut self, x: usize, y: usize) -> Result<[f32; 3], String>;

    /// Optional prefilter levels, expressed as area averages of the
    /// full-resolution linear source, in increasing coarseness. The reference
    /// LinearImage path has none.
    fn prefilter_levels(&self) -> Vec<PrefilterLevel> {
        Vec::new()
    }

    fn sample_prefilter(
        &mut self,
        level: usize,
        x: usize,
        y: usize,
    ) -> Result<[f32; 3], String> {
        Err(format!("no prefilter level {level} sample at ({x}, {y})"))
    }
}

/// Geometry of a prefilter level in source pixels. A level sample at (x, y)
/// covers source coordinates [x * scale_x, (x + 1) * scale_x) and the
/// equivalent y interval, averaged in linear light.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PrefilterLevel {
    pub width: usize,
    pub height: usize,
    pub scale_x: f64,
    pub scale_y: f64,
}

/// Footprint support above which a prefilter level is used (tentatively 16
/// source pixels in the design).
pub(crate) const PREFILTER_SUPPORT_THRESHOLD: f64 = 16.0;

impl LinearSource for &LinearImage {
    fn width(&self) -> usize {
        self.width
    }

    fn height(&self) -> usize {
        self.height
    }

    fn sample(&mut self, x: usize, y: usize) -> Result<[f32; 3], String> {
        if x >= self.width || y >= self.height {
            return Err(format!("source sample ({x}, {y}) outside the image"));
        }
        Ok(self.get(x, y))
    }
}

/// Jinc(x) = J1(pi x) / x, with the removable singularity at zero.
pub fn jinc(x: f64) -> f64 {
    if x == 0.0 {
        0.5 * PI
    } else {
        bessel_j1(PI * x) / x
    }
}

/// Radial EWA LanczosSharp kernel. The argument is in output-pixel units;
/// values at or beyond the support are zero.
pub fn ewa_lanczos_sharp_weight(radius: f64) -> f64 {
    if !radius.is_finite() || radius < 0.0 || radius >= EWA_LANCZOS_SHARP_SUPPORT {
        return 0.0;
    }
    let x = radius / EWA_LANCZOS_SHARP_BLUR;
    jinc(x) * jinc(x * (JINC_FIRST_ZERO / JINC_THIRD_ZERO))
}

/// Render the view at its center-native (max-detail) output size using EWA.
///
/// Taps outside the source crop are excluded and the remaining weights are
/// renormalised. The current implementation reads a full linear source in
/// memory; tiled export and the prefilter pyramid are follow-up work.
pub fn render_ewa(
    geometry: &PanoGeometry,
    view: &View,
    source: &LinearImage,
) -> Result<LinearImage, ResampleError> {
    render_ewa_with_progress(geometry, view, source, &mut |_| {}, &|| false)
}

/// EWA render with per-row progress in `0..=1` and cooperative cancellation.
/// Progress callbacks run on the caller's thread; cancellation is checked
/// before each output row and before the final result is returned.
pub fn render_ewa_with_progress(
    geometry: &PanoGeometry,
    view: &View,
    source: &LinearImage,
    progress: &mut dyn FnMut(f32),
    cancelled: &dyn Fn() -> bool,
) -> Result<LinearImage, ResampleError> {
    let mut source = source;
    render_ewa_with_source_progress(geometry, view, &mut source, progress, cancelled)
}

/// EWA render over any source implementation. Callers can supply a lazy
/// source tile cache; the public LinearImage wrapper above stays unchanged.
pub(crate) fn render_ewa_with_source_progress<S: LinearSource>(
    geometry: &PanoGeometry,
    view: &View,
    source: &mut S,
    progress: &mut dyn FnMut(f32),
    cancelled: &dyn Fn() -> bool,
) -> Result<LinearImage, ResampleError> {
    let plan = geometry.plan_output(view).ok_or(ResampleError::NoOutputPlan)?;
    let expected_width = geometry.crop_w.round() as usize;
    let expected_height = geometry.crop_h.round() as usize;
    if source.width() != expected_width || source.height() != expected_height {
        return Err(ResampleError::SourceSizeMismatch);
    }
    let mut output = LinearImage::new(plan.width as usize, plan.height as usize);
    let width = plan.width as usize;
    render_ewa_rows_with_source_progress(
        geometry,
        view,
        &plan,
        source,
        &mut |output_y, row| {
            let start = output_y * width;
            output.pixels[start..start + width].copy_from_slice(row);
        },
        progress,
        cancelled,
    )?;
    Ok(output)
}

/// EWA render row by row. The caller supplies a sink that receives each
/// completed linear row; this lets the export path encode JPEG rows without
/// retaining the whole output image. Source dimensions are validated against
/// the GPano crop before any row is produced.
pub(crate) fn render_ewa_rows_with_source_progress<S, F>(
    geometry: &PanoGeometry,
    view: &View,
    plan: &OutputPlan,
    source: &mut S,
    on_row: &mut F,
    progress: &mut dyn FnMut(f32),
    cancelled: &dyn Fn() -> bool,
) -> Result<(), ResampleError>
where
    S: LinearSource,
    F: FnMut(usize, &[[f32; 3]]),
{
    render_ewa_region_with_source_progress(
        geometry,
        view,
        plan,
        source,
        0,
        plan.width as usize,
        0,
        plan.height as usize,
        on_row,
        progress,
        cancelled,
    )
}

/// Render an output rectangle [x0, x1) x [y0, y1) from the source. The sink
/// receives the absolute output row index and that row's segment. This is the
/// tile primitive used by the tiled export path.
pub(crate) fn render_ewa_region_with_source_progress<S, F>(
    geometry: &PanoGeometry,
    view: &View,
    plan: &OutputPlan,
    source: &mut S,
    output_x0: usize,
    output_x1: usize,
    output_y0: usize,
    output_y1: usize,
    on_row: &mut F,
    progress: &mut dyn FnMut(f32),
    cancelled: &dyn Fn() -> bool,
) -> Result<(), ResampleError>
where
    S: LinearSource,
    F: FnMut(usize, &[[f32; 3]]),
{
    if output_x0 >= output_x1
        || output_y0 >= output_y1
        || output_x1 > plan.width as usize
        || output_y1 > plan.height as usize
    {
        return Err(ResampleError::InvalidMapping("output tile outside the plan".into()));
    }
    if cancelled() {
        return Err(ResampleError::Cancelled);
    }
    let expected_width = geometry.crop_w.round() as usize;
    let expected_height = geometry.crop_h.round() as usize;
    let source_width = source.width();
    let source_height = source.height();
    if source_width != expected_width || source_height != expected_height {
        return Err(ResampleError::SourceSizeMismatch);
    }
    let orientation = view.orientation.to_mat3();
    let support = EWA_LANCZOS_SHARP_SUPPORT;
    let prefilter_levels = source.prefilter_levels();
    let mut row = vec![[0.0_f32; 3]; output_x1 - output_x0];

    for output_y in output_y0..output_y1 {
        if cancelled() {
            return Err(ResampleError::Cancelled);
        }
        row.fill([0.0; 3]);
        let y = plan.height as f64 / 2.0 - (output_y as f64 + 0.5);
        for output_x in output_x0..output_x1 {
            let x = (output_x as f64 + 0.5) - plan.width as f64 / 2.0;
            let mapping = map_output_pixel(geometry, plan, orientation, view.projection, x, y)
                .ok_or_else(|| {
                    ResampleError::InvalidMapping(format!("at ({output_x}, {output_y})"))
                })?;
            let mut j00 = mapping.jacobian[0][0];
            let mut j01 = mapping.jacobian[0][1];
            let mut j10 = mapping.jacobian[1][0];
            let mut j11 = mapping.jacobian[1][1];
            let base_det = j00 * j11 - j01 * j10;
            if !base_det.is_finite() || base_det.abs() < 1e-18 {
                return Err(ResampleError::InvalidMapping(format!(
                    "singular Jacobian at ({output_x}, {output_y})"
                )));
            }
            let base_extent_x = support * (j00 * j00 + j01 * j01).sqrt();
            let base_extent_y = support * (j10 * j10 + j11 * j11).sqrt();
            let mut selected_level = None;
            if base_extent_x.max(base_extent_y) > PREFILTER_SUPPORT_THRESHOLD {
                for (index, level) in prefilter_levels.iter().enumerate() {
                    selected_level = Some((index, *level));
                    let level_extent = (base_extent_x / level.scale_x)
                        .max(base_extent_y / level.scale_y);
                    if level_extent <= PREFILTER_SUPPORT_THRESHOLD {
                        break;
                    }
                }
            }
            let use_prefilter = selected_level.is_some();
            let mut point_x = mapping.point.x;
            let mut point_y = mapping.point.y;
            let (active_width, active_height) = if use_prefilter {
                let (_, level) = selected_level.expect("checked above");
                point_x /= level.scale_x;
                point_y /= level.scale_y;
                j00 /= level.scale_x;
                j01 /= level.scale_x;
                j10 /= level.scale_y;
                j11 /= level.scale_y;
                (level.width, level.height)
            } else {
                (source_width, source_height)
            };
            let inverse_det = 1.0 / (j00 * j11 - j01 * j10);
            let extent_x = support * (j00 * j00 + j01 * j01).sqrt();
            let extent_y = support * (j10 * j10 + j11 * j11).sqrt();
            let min_source_x = (point_x - extent_x - 0.5).floor() as i64;
            let max_source_x = (point_x + extent_x - 0.5).ceil() as i64;
            let min_source_y = (point_y - extent_y - 0.5).floor() as i64;
            let max_source_y = (point_y + extent_y - 0.5).ceil() as i64;

            let mut sum = [0.0_f32; 3];
            let mut weight_sum = 0.0_f32;
            for source_y in min_source_y..=max_source_y {
                if source_y < 0 || source_y >= active_height as i64 {
                    continue;
                }
                let e_y = source_y as f64 + 0.5 - point_y;
                for source_x in min_source_x..=max_source_x {
                    if !geometry.wraps_longitude
                        && (source_x < 0 || source_x >= active_width as i64)
                    {
                        continue;
                    }
                    let mut wrapped_x = source_x;
                    if geometry.wraps_longitude {
                        wrapped_x = source_x.rem_euclid(active_width as i64);
                    }
                    let e_x = source_x as f64 + 0.5 - point_x;
                    let u_x = (j11 * e_x - j01 * e_y) * inverse_det;
                    let u_y = (-j10 * e_x + j00 * e_y) * inverse_det;
                    let radius = (u_x * u_x + u_y * u_y).sqrt();
                    if radius >= support {
                        continue;
                    }
                    let weight = ewa_lanczos_sharp_weight(radius) as f32;
                    if weight == 0.0 {
                        continue;
                    }
                    let sample = if use_prefilter {
                        let level = selected_level.expect("checked above").0;
                        source.sample_prefilter(level, wrapped_x as usize, source_y as usize)
                    } else {
                        source.sample(wrapped_x as usize, source_y as usize)
                    }
                    .map_err(ResampleError::Source)?;
                    sum[0] += sample[0] * weight;
                    sum[1] += sample[1] * weight;
                    sum[2] += sample[2] * weight;
                    weight_sum += weight;
                }
            }

            if weight_sum != 0.0 && weight_sum.is_finite() {
                row[output_x - output_x0] = [
                    sum[0] / weight_sum,
                    sum[1] / weight_sum,
                    sum[2] / weight_sum,
                ];
            }
        }
        on_row(output_y as usize, &row);
        progress((output_y - output_y0 + 1) as f32 / (output_y1 - output_y0) as f32);
    }

    if cancelled() {
        return Err(ResampleError::Cancelled);
    }
    Ok(())
}

struct PixelMapping {
    point: crate::view::SourcePoint,
    jacobian: [[f64; 2]; 2],
}

/// Conservative upright source rectangle touched by the EWA samples (including
/// the whole prefilter tile bands when a prefilter level is selected), returned
/// as inclusive `(min_x, max_x, min_y, max_y)`. Returns `None` when a sample
/// cannot be mapped or no source sample is reachable. If wrapped x samples
/// cross the longitude seam, x is conservatively expanded to the full source
/// width while y cropping is still retained.
pub(crate) fn needed_source_rect(
    geometry: &PanoGeometry,
    view: &View,
    plan: &OutputPlan,
    prefilter_levels: &[PrefilterLevel],
    tile_edge: usize,
    cancelled: &dyn Fn() -> bool,
) -> Result<Option<(usize, usize, usize, usize)>, ResampleError> {
    needed_source_rect_for_output(
        geometry,
        view,
        plan,
        prefilter_levels,
        tile_edge,
        0,
        plan.width as usize,
        0,
        plan.height as usize,
        cancelled,
    )
}

/// Needed source rectangle for only the output rectangle `x0..x1` by
/// `y0..y1`. GPU export can upload this smaller region per output tile when
/// the whole view's source rectangle would not fit in a single texture.
#[allow(clippy::too_many_arguments)]
pub(crate) fn needed_source_rect_for_output(
    geometry: &PanoGeometry,
    view: &View,
    plan: &OutputPlan,
    prefilter_levels: &[PrefilterLevel],
    tile_edge: usize,
    output_x0: usize,
    output_x1: usize,
    output_y0: usize,
    output_y1: usize,
    cancelled: &dyn Fn() -> bool,
) -> Result<Option<(usize, usize, usize, usize)>, ResampleError> {
    let source_width = geometry.crop_w.round() as usize;
    let source_height = geometry.crop_h.round() as usize;
    if source_width == 0 || source_height == 0 {
        return Ok(None);
    }
    let orientation = view.orientation.to_mat3();
    let support = EWA_LANCZOS_SHARP_SUPPORT;
    let mut full_width_x = false;
    let mut min_x = usize::MAX;
    let mut min_y = usize::MAX;
    let mut max_x = 0usize;
    let mut max_y = 0usize;
    let output_x0 = output_x0.min(plan.width as usize);
    let output_x1 = output_x1.min(plan.width as usize);
    let output_y0 = output_y0.min(plan.height as usize);
    let output_y1 = output_y1.min(plan.height as usize);
    for output_y in output_y0..output_y1 {
        if cancelled() {
            return Err(ResampleError::Cancelled);
        }
        let y = plan.height as f64 / 2.0 - (output_y as f64 + 0.5);
        for output_x in output_x0..output_x1 {
            let x = (output_x as f64 + 0.5) - plan.width as f64 / 2.0;
            let Some(mapping) = map_output_pixel(
                geometry,
                plan,
                orientation,
                view.projection,
                x,
                y,
            ) else {
                return Ok(None);
            };
            let j00 = mapping.jacobian[0][0];
            let j01 = mapping.jacobian[0][1];
            let j10 = mapping.jacobian[1][0];
            let j11 = mapping.jacobian[1][1];
            let extent_x = support * (j00 * j00 + j01 * j01).sqrt();
            let extent_y = support * (j10 * j10 + j11 * j11).sqrt();
            let mut selected_level = None;
            if extent_x.max(extent_y) > PREFILTER_SUPPORT_THRESHOLD {
                for (index, level) in prefilter_levels.iter().enumerate() {
                    selected_level = Some((index, *level));
                    let level_extent = (extent_x / level.scale_x)
                        .max(extent_y / level.scale_y);
                    if level_extent <= PREFILTER_SUPPORT_THRESHOLD {
                        break;
                    }
                }
            }
            if let Some((_, level)) = selected_level {
                let point_x = mapping.point.x / level.scale_x;
                let point_y = mapping.point.y / level.scale_y;
                let lj00 = j00 / level.scale_x;
                let lj01 = j01 / level.scale_x;
                let lj10 = j10 / level.scale_y;
                let lj11 = j11 / level.scale_y;
                let level_extent_x = support * (lj00 * lj00 + lj01 * lj01).sqrt();
                let level_extent_y = support * (lj10 * lj10 + lj11 * lj11).sqrt();
                let min_level_x = (point_x - level_extent_x - 0.5).floor() as i64;
                let max_level_x = (point_x + level_extent_x - 0.5).ceil() as i64;
                let min_level_y = (point_y - level_extent_y - 0.5).floor() as i64;
                let max_level_y = (point_y + level_extent_y - 0.5).ceil() as i64;
                let x_seam = geometry.wraps_longitude
                    && (min_level_x < 0 || max_level_x >= level.width as i64);
                if x_seam {
                    full_width_x = true;
                } else {
                    if max_level_x < 0 || min_level_x >= level.width as i64 {
                        continue;
                    }
                    let x0 = min_level_x.max(0) as usize;
                    let x1 = max_level_x.min(level.width as i64 - 1) as usize;
                    let tx0 = x0 / tile_edge;
                    let tx1 = x1 / tile_edge;
                    let level_x0 = tx0 * tile_edge;
                    let level_x1 = ((tx1 + 1) * tile_edge).min(level.width);
                    let source_x0 = (level_x0 as f64 * level.scale_x).floor() as usize;
                    let source_x1 =
                        ((level_x1 as f64 * level.scale_x).ceil() as usize).min(source_width);
                    if source_x1 > source_x0 {
                        min_x = min_x.min(source_x0);
                        max_x = max_x.max(source_x1 - 1);
                    }
                }
                if max_level_y < 0 || min_level_y >= level.height as i64 {
                    continue;
                }
                let y0 = min_level_y.max(0) as usize;
                let y1 = max_level_y.min(level.height as i64 - 1) as usize;
                let ty0 = y0 / tile_edge;
                let ty1 = y1 / tile_edge;
                let level_y0 = ty0 * tile_edge;
                let level_y1 = ((ty1 + 1) * tile_edge).min(level.height);
                let source_y0 = (level_y0 as f64 * level.scale_y).floor() as usize;
                let source_y1 =
                    ((level_y1 as f64 * level.scale_y).ceil() as usize).min(source_height);
                if source_y1 > source_y0 {
                    min_y = min_y.min(source_y0);
                    max_y = max_y.max(source_y1 - 1);
                }
            } else {
            let first_x = (mapping.point.x - extent_x - 0.5).floor() as i64;
            let last_x = (mapping.point.x + extent_x - 0.5).ceil() as i64;
            if geometry.wraps_longitude {
                if first_x < 0 || last_x >= source_width as i64 {
                    full_width_x = true;
                } else {
                    min_x = min_x.min(first_x.max(0) as usize);
                    max_x = max_x.max(last_x.min(source_width as i64 - 1) as usize);
                }
            } else {
                if last_x < 0 || first_x >= source_width as i64 {
                    return Ok(None);
                }
                min_x = min_x.min(first_x.max(0) as usize);
                max_x = max_x.max(last_x.min(source_width as i64 - 1) as usize);
            }
            let first = (mapping.point.y - extent_y - 0.5).floor() as i64;
            let last = (mapping.point.y + extent_y - 0.5).ceil() as i64;
            if last < 0 || first >= source_height as i64 {
                return Ok(None);
            }
            min_y = min_y.min(first.max(0) as usize);
            max_y = max_y.max(last.min(source_height as i64 - 1) as usize);
            }
        }
    }
    if full_width_x {
        min_x = 0;
        max_x = source_width - 1;
    }
    if min_x == usize::MAX || min_y == usize::MAX {
        return Ok(None);
    }
    Ok(Some((min_x, max_x, min_y, max_y)))
}

/// Whether the current output plan would select a prefilter level for at
/// least one output pixel.  The GPU backend currently renders the base level
/// only, so callers use this to fall back to the CPU pipeline.
pub(crate) fn view_uses_prefilter(
    geometry: &PanoGeometry,
    view: &View,
    plan: &OutputPlan,
    prefilter_levels: &[PrefilterLevel],
    cancelled: &dyn Fn() -> bool,
) -> Result<bool, ResampleError> {
    if prefilter_levels.is_empty() {
        return Ok(false);
    }
    let orientation = view.orientation.to_mat3();
    let support = EWA_LANCZOS_SHARP_SUPPORT;
    for output_y in 0..plan.height {
        if cancelled() {
            return Err(ResampleError::Cancelled);
        }
        let y = plan.height as f64 / 2.0 - (output_y as f64 + 0.5);
        for output_x in 0..plan.width {
            let x = (output_x as f64 + 0.5) - plan.width as f64 / 2.0;
            let mapping = map_output_pixel(
                geometry,
                plan,
                orientation,
                view.projection,
                x,
                y,
            )
            .ok_or_else(|| {
                ResampleError::InvalidMapping(format!("at ({output_x}, {output_y})"))
            })?;
            let j00 = mapping.jacobian[0][0];
            let j01 = mapping.jacobian[0][1];
            let j10 = mapping.jacobian[1][0];
            let j11 = mapping.jacobian[1][1];
            let extent_x = support * (j00 * j00 + j01 * j01).sqrt();
            let extent_y = support * (j10 * j10 + j11 * j11).sqrt();
            if extent_x.max(extent_y) > PREFILTER_SUPPORT_THRESHOLD {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn map_output_pixel(
    geometry: &PanoGeometry,
    plan: &OutputPlan,
    orientation: [[f64; 3]; 3],
    projection: Projection,
    x: f64,
    y: f64,
) -> Option<PixelMapping> {
    let focal = plan.focal_px;
    let (dx, dy, dz, ddx_dx, ddy_dx, ddz_dx, ddx_dy, ddy_dy, ddz_dy) = match projection {
        Projection::Rectilinear => {
            let wx = orientation[0][0] * x + orientation[0][1] * y + orientation[0][2] * focal;
            let wy = orientation[1][0] * x + orientation[1][1] * y + orientation[1][2] * focal;
            let wz = orientation[2][0] * x + orientation[2][1] * y + orientation[2][2] * focal;
            let length = (wx * wx + wy * wy + wz * wz).sqrt();
            if !length.is_finite() || length == 0.0 {
                return None;
            }
            let dx = wx / length;
            let dy = wy / length;
            let dz = wz / length;
            let dw_dx = [orientation[0][0], orientation[1][0], orientation[2][0]];
            let dw_dy = [orientation[0][1], orientation[1][1], orientation[2][1]];
            let dot_dx = dx * dw_dx[0] + dy * dw_dx[1] + dz * dw_dx[2];
            let dot_dy = dx * dw_dy[0] + dy * dw_dy[1] + dz * dw_dy[2];
            (
                dx,
                dy,
                dz,
                (dw_dx[0] - dx * dot_dx) / length,
                (dw_dx[1] - dy * dot_dx) / length,
                (dw_dx[2] - dz * dot_dx) / length,
                (dw_dy[0] - dx * dot_dy) / length,
                (dw_dy[1] - dy * dot_dy) / length,
                (dw_dy[2] - dz * dot_dy) / length,
            )
        }
        Projection::Cylindrical => {
            let longitude = x / focal;
            let latitude = y / focal;
            let (sin_lon, cos_lon) = longitude.sin_cos();
            let (sin_lat, cos_lat) = latitude.sin_cos();
            let rotate = |v: [f64; 3]| {
                [
                    orientation[0][0] * v[0] + orientation[0][1] * v[1] + orientation[0][2] * v[2],
                    orientation[1][0] * v[0] + orientation[1][1] * v[1] + orientation[1][2] * v[2],
                    orientation[2][0] * v[0] + orientation[2][1] * v[1] + orientation[2][2] * v[2],
                ]
            };
            let d = rotate([sin_lon * cos_lat, sin_lat, cos_lon * cos_lat]);
            let ddx = rotate([
                cos_lon * cos_lat / focal,
                0.0,
                -sin_lon * cos_lat / focal,
            ]);
            let ddy = rotate([
                -sin_lon * sin_lat / focal,
                cos_lat / focal,
                -cos_lon * sin_lat / focal,
            ]);
            (d[0], d[1], d[2], ddx[0], ddx[1], ddx[2], ddy[0], ddy[1], ddy[2])
        }
        Projection::Stereographic => {
            let radius_squared = x * x + y * y;
            let denominator = 4.0 * focal * focal + radius_squared;
            let inverse = 1.0 / denominator;
            let inverse_squared = inverse * inverse;
            let direction = [
                4.0 * focal * x * inverse,
                4.0 * focal * y * inverse,
                (4.0 * focal * focal - radius_squared) * inverse,
            ];
            let derivative_x = [
                4.0 * focal * (4.0 * focal * focal - x * x + y * y) * inverse_squared,
                -8.0 * focal * x * y * inverse_squared,
                -16.0 * focal * focal * x * inverse_squared,
            ];
            let derivative_y = [
                -8.0 * focal * x * y * inverse_squared,
                4.0 * focal * (4.0 * focal * focal + x * x - y * y) * inverse_squared,
                -16.0 * focal * focal * y * inverse_squared,
            ];
            let rotate = |v: [f64; 3]| {
                [
                    orientation[0][0] * v[0] + orientation[0][1] * v[1] + orientation[0][2] * v[2],
                    orientation[1][0] * v[0] + orientation[1][1] * v[1] + orientation[1][2] * v[2],
                    orientation[2][0] * v[0] + orientation[2][1] * v[1] + orientation[2][2] * v[2],
                ]
            };
            let d = rotate(direction);
            let ddx = rotate(derivative_x);
            let ddy = rotate(derivative_y);
            (d[0], d[1], d[2], ddx[0], ddx[1], ddx[2], ddy[0], ddy[1], ddy[2])
        }
    };
    let point = geometry.source_point_for_direction(crate::view::Vec3::new(dx, dy, dz))?;


    let horizontal = dx * dx + dz * dz;
    let vertical = 1.0 - dy * dy;
    if horizontal < 1e-18 || vertical < 1e-18 {
        return None;
    }
    let dlon_dx = (dz * ddx_dx - dx * ddz_dx) / horizontal;
    let dlon_dy = (dz * ddx_dy - dx * ddz_dy) / horizontal;
    let dlat_dx = ddy_dx / vertical.sqrt();
    let dlat_dy = ddy_dy / vertical.sqrt();
    let pixels_per_radian_x = geometry.full_w / (2.0 * PI);
    let pixels_per_radian_y = geometry.full_h / PI;
    let jacobian = [
        [
            pixels_per_radian_x * dlon_dx,
            pixels_per_radian_x * dlon_dy,
        ],
        [
            -pixels_per_radian_y * dlat_dx,
            -pixels_per_radian_y * dlat_dy,
        ],
    ];
    if jacobian
        .iter()
        .flatten()
        .any(|value| !value.is_finite())
    {
        return None;
    }
    Some(PixelMapping { point, jacobian })
}

// --- Bessel J1, following the rational approximations used by ImageMagick. ---

const P_ONE_SMALL: [f64; 9] = [
    0.581199354001606143928050809e21,
    -0.6672106568924916298020941484e20,
    0.2316433580634002297931815435e19,
    -0.3588817569910106050743641413e17,
    0.2908795263834775409737601689e15,
    -0.1322983480332126453125473247e13,
    0.3413234182301700539091292655e10,
    -0.4695753530642995859767162166e7,
    0.270112271089232341485679099e4,
];
const Q_ONE_SMALL: [f64; 9] = [
    0.11623987080032122878585294e22,
    0.1185770712190320999837113348e20,
    0.6092061398917521746105196863e17,
    0.2081661221307607351240184229e15,
    0.5243710262167649715406728642e12,
    0.1013863514358673989967045588e10,
    0.1501793594998585505921097578e7,
    0.1606931573481487801970916749e4,
    1.0e1,
];
const P_ONE_LARGE: [f64; 6] = [
    0.352246649133679798341724373e5,
    0.62758845247161281269005675e5,
    0.313539631109159574238669888e5,
    0.49854832060594338434500455e4,
    0.2111529182853962382105718e3,
    0.12571716929145341558495e1,
];
const Q_ONE_LARGE: [f64; 6] = [
    0.352246649133679798068390431e5,
    0.626943469593560511888833731e5,
    0.312404063819041039923015703e5,
    0.4930396490181088979386097e4,
    0.2030775189134759322293574e3,
    1.0e1,
];
const Q_ZERO_LARGE: [f64; 6] = [
    0.3511751914303552822533318e3,
    0.7210391804904475039280863e3,
    0.4259873011654442389886993e3,
    0.831898957673850827325226e2,
    0.45681716295512267064405e1,
    0.3532840052740123642735e-1,
];
const Q_ZERO_LARGE_DEN: [f64; 6] = [
    0.74917374171809127714519505e4,
    0.154141773392650970499848051e5,
    0.91522317015169922705904727e4,
    0.18111867005523513506724158e4,
    0.1038187585462133728776636e3,
    1.0e1,
];

fn bessel_j1(x: f64) -> f64 {
    if x == 0.0 {
        return 0.0;
    }
    let negative = x < 0.0;
    let x = x.abs();
    let result = if x < 8.0 {
        let mut p = P_ONE_SMALL[8];
        let mut q = Q_ONE_SMALL[8];
        for index in (0..8).rev() {
            p = p * x * x + P_ONE_SMALL[index];
            q = q * x * x + Q_ONE_SMALL[index];
        }
        x * p / q
    } else {
        let inv_x = 8.0 / x;
        let mut p = P_ONE_LARGE[5];
        let mut q = Q_ONE_LARGE[5];
        let mut r = Q_ZERO_LARGE[5];
        let mut s = Q_ZERO_LARGE_DEN[5];
        for index in (0..5).rev() {
            p = p * inv_x * inv_x + P_ONE_LARGE[index];
            q = q * inv_x * inv_x + Q_ONE_LARGE[index];
            r = r * inv_x * inv_x + Q_ZERO_LARGE[index];
            s = s * inv_x * inv_x + Q_ZERO_LARGE_DEN[index];
        }
        let factor = (2.0 / (PI * x)).sqrt();
        factor
            * (p / q * (x.sin() - x.cos()) * FRAC_1_SQRT_2
                - inv_x * r / s * (-(x.sin() + x.cos()) * FRAC_1_SQRT_2))
    };
    if negative {
        -result
    } else {
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpano::{PanoGeometry, Pose, ValidationState};
    use crate::view::{Aspect, Projection};

    fn full_geometry() -> PanoGeometry {
        PanoGeometry {
            full_w: 800.0,
            full_h: 400.0,
            crop_w: 800.0,
            crop_h: 400.0,
            left: 0.0,
            top: 0.0,
            source_w: 800,
            source_h: 400,
            wraps_longitude: true,
            exif_orientation: 1,
            pose: Pose::default(),
            use_panorama_viewer: Some(true),
            warnings: Vec::new(),
            state: ValidationState::Ok,
        }
    }

    fn approx(left: f64, right: f64, tolerance: f64) {
        assert!(
            (left - right).abs() <= tolerance,
            "{left} vs {right} (tolerance {tolerance})"
        );
    }

    #[test]
    fn jinc_has_the_expected_value_at_zero() {
        approx(jinc(0.0), 0.5 * PI, 1e-15);
        approx(jinc(JINC_FIRST_ZERO), 0.0, 1e-6);
    }

    #[test]
    fn kernel_support_is_blurred_third_jinc_zero() {
        approx(EWA_LANCZOS_SHARP_SUPPORT, 3.203_027_031_699_21, 1e-9);
        approx(ewa_lanczos_sharp_weight(0.0), (0.5 * PI) * (0.5 * PI), 1e-12);
        approx(ewa_lanczos_sharp_weight(EWA_LANCZOS_SHARP_SUPPORT), 0.0, 1e-6);
        assert!(ewa_lanczos_sharp_weight(EWA_LANCZOS_SHARP_SUPPORT + 1e-9) == 0.0);
    }

    #[test]
    fn output_pixels_map_through_the_view_orientation_for_all_projections() {
        let geometry = full_geometry();
        for projection in [
            Projection::Rectilinear,
            Projection::Cylindrical,
            Projection::Stereographic,
        ] {
            let view = View::from_euler(
                0.35,
                -0.20,
                0.15,
                100.0_f64.to_radians(),
                Aspect::R16x9,
            )
            .with_projection(projection);
            let plan = geometry.plan_output(&view).expect("output plan");
            let orientation = view.orientation.to_mat3();
            for (pixel_x, pixel_y) in [
                (0usize, 0usize),
                (plan.width as usize / 5, plan.height as usize / 3),
                (
                    plan.width as usize - 1,
                    plan.height as usize - 1,
                ),
            ] {
                let x = (pixel_x as f64 + 0.5) - plan.width as f64 / 2.0;
                let y = plan.height as f64 / 2.0 - (pixel_y as f64 + 0.5);
                let mapping = map_output_pixel(
                    &geometry,
                    &plan,
                    orientation,
                    projection,
                    x,
                    y,
                )
                .expect("mapped pixel");
                let u = ((pixel_x as f64 + 0.5) / plan.width as f64) * 2.0 - 1.0;
                let v = 1.0 - ((pixel_y as f64 + 0.5) / plan.height as f64) * 2.0;
                let expected = geometry
                    .source_point_for_direction(view.ray_dir(u, v))
                    .expect("covered direction");
                approx(mapping.point.x, expected.x, 1e-6);
                approx(mapping.point.y, expected.y, 1e-6);
            }
        }
    }

    #[test]
    fn constant_source_produces_constant_output() {
        let geometry = full_geometry();
        let view = View::from_euler(0.0, 0.0, 0.0, 90.0_f64.to_radians(), Aspect::R16x9);
        let source = LinearImage::constant(800, 400, [0.2, 0.5, 0.7]);
        let output = render_ewa(&geometry, &view, &source).expect("render");
        assert!(output.width > 0 && output.height > 0);
        for pixel in &output.pixels {
            approx(pixel[0] as f64, 0.2, 1e-5);
            approx(pixel[1] as f64, 0.5, 1e-5);
            approx(pixel[2] as f64, 0.7, 1e-5);
        }
    }

    #[test]
    fn cylindrical_constant_source_produces_constant_output() {
        let geometry = full_geometry();
        let view = View::from_euler(0.0, 0.0, 0.0, 90.0_f64.to_radians(), Aspect::R16x9)
            .with_projection(crate::view::Projection::Cylindrical);
        let source = LinearImage::constant(800, 400, [0.2, 0.5, 0.7]);
        let output = render_ewa(&geometry, &view, &source).expect("render");
        assert!(output.width > 0 && output.height > 0);
        for pixel in &output.pixels {
            approx(pixel[0] as f64, 0.2, 1e-5);
            approx(pixel[1] as f64, 0.5, 1e-5);
            approx(pixel[2] as f64, 0.7, 1e-5);
        }
    }


    #[test]
    fn stereographic_constant_source_produces_constant_output() {
        let geometry = full_geometry();
        let view = View::from_euler(0.0, 0.0, 0.0, 120.0_f64.to_radians(), Aspect::R16x9)
            .with_projection(crate::view::Projection::Stereographic);
        let source = LinearImage::constant(800, 400, [0.2, 0.5, 0.7]);
        let output = render_ewa(&geometry, &view, &source).expect("render");
        assert!(output.width > 0 && output.height > 0);
        for pixel in &output.pixels {
            approx(pixel[0] as f64, 0.2, 1e-5);
            approx(pixel[1] as f64, 0.5, 1e-5);
            approx(pixel[2] as f64, 0.7, 1e-5);
        }
    }

    #[test]
    fn source_size_must_match_the_crop() {
        let geometry = full_geometry();
        let view = View::from_euler(0.0, 0.0, 0.0, 90.0_f64.to_radians(), Aspect::R16x9);
        let source = LinearImage::constant(400, 200, [0.0, 0.0, 0.0]);
        assert_eq!(
            render_ewa(&geometry, &view, &source),
            Err(ResampleError::SourceSizeMismatch)
        );
    }
}
