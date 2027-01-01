//! Low-resolution preview frames rendered by the shared tile scheduler.
//!
//! The preview proxy is an immutable prepared source at preview resolution.
//! Each view change renders an independent frame through the GPU-first
//! scheduler, with the parallel CPU backend as fallback.  Presentation is
//! deliberately left to the caller.

use std::sync::Arc;

use crate::gpano::PanoGeometry;
use crate::imageio::ImageError;
use crate::prepared::PreparedSource;
use crate::prepared_export::{create_cpu_backend, ExportTileJob, OUTPUT_TILE_EDGE};
use crate::prepared_gpu::create_gpu_backend;
use crate::render::{render_tiles, RenderScheduleError, TileBackend};
use crate::resample::ResampleError;
use crate::view::{OutputPlan, Projection, View};

const PREVIEW_MAX_WIDTH: u32 = 768;

/// Immutable preview-resolution source used by the frame scheduler.
pub struct PreviewSource {
    geometry: PanoGeometry,
    source: Arc<PreparedSource>,
}

/// One rendered preview frame in RGBA8 sRGB order.
#[derive(Debug, Clone)]
pub struct PreviewFrame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl PreviewSource {
    /// Build the immutable preview proxy from upright sRGB RGBA8 pixels.
    pub fn from_srgb_rgba(
        geometry: &PanoGeometry,
        width: u32,
        height: u32,
        rgba: &[u8],
        scratch_dir: &std::path::Path,
    ) -> Result<Self, ImageError> {
        if width == 0 || height == 0 {
            return Err(ImageError::InvalidPreviewMaxEdge);
        }
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or_else(|| ImageError::Scratch("preview RGBA size overflow".into()))?;
        if rgba.len() != expected {
            return Err(ImageError::Scratch(format!(
                "preview RGBA buffer is {} bytes, expected {expected}",
                rgba.len()
            )));
        }
        if geometry.source_w == 0 || geometry.source_h == 0 {
            return Err(ImageError::Scratch(
                "the source geometry has no pixel dimensions".into(),
            ));
        }
        let scale_x = width as f64 / geometry.source_w as f64;
        let scale_y = height as f64 / geometry.source_h as f64;
        let mut preview_geometry = geometry.clone();
        preview_geometry.full_w = geometry.full_w * scale_x;
        preview_geometry.full_h = geometry.full_h * scale_y;
        preview_geometry.crop_w = geometry.crop_w * scale_x;
        preview_geometry.crop_h = geometry.crop_h * scale_y;
        preview_geometry.left = geometry.left * scale_x;
        preview_geometry.top = geometry.top * scale_y;
        preview_geometry.source_w = width;
        preview_geometry.source_h = height;
        let mut rgb = Vec::with_capacity((width as usize) * (height as usize) * 3);
        for pixel in rgba.chunks_exact(4) {
            rgb.extend_from_slice(&pixel[0..3]);
        }
        let source = PreparedSource::from_srgb_rgb(&preview_geometry, &rgb, scratch_dir)?;
        Ok(Self {
            geometry: preview_geometry,
            source,
        })
    }

    /// Render the current view as a low-resolution RGBA frame.
    pub fn render_frame(
        &self,
        view: &View,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<PreviewFrame, ImageError> {
        if cancelled() {
            return Err(ImageError::Cancelled);
        }
        let plan = preview_plan(view)?;
        let width = plan.width as usize;
        let height = plan.height as usize;
        let tiles_x = width.div_ceil(OUTPUT_TILE_EDGE);
        let tiles_y = height.div_ceil(OUTPUT_TILE_EDGE);
        let mut jobs = Vec::with_capacity(tiles_x * tiles_y);
        for tile_y in 0..tiles_y {
            for tile_x in 0..tiles_x {
                let x0 = tile_x * OUTPUT_TILE_EDGE;
                let y0 = tile_y * OUTPUT_TILE_EDGE;
                jobs.push(ExportTileJob {
                    x0,
                    x1: (x0 + OUTPUT_TILE_EDGE).min(width),
                    y0,
                    y1: (y0 + OUTPUT_TILE_EDGE).min(height),
                });
            }
        }
        let mut rgb = vec![0u8; width * height * 3];
        let gpu = create_gpu_backend(
            &self.geometry,
            view,
            plan,
            Arc::clone(&self.source),
            cancelled,
        );
        let mut rendered = false;
        if let Ok(backend) = gpu {
            rendered = render_preview_jobs(
                backend.as_ref(),
                &jobs,
                &mut rgb,
                width,
                cancelled,
            );
            if cancelled() {
                return Err(ImageError::Cancelled);
            }
        }
        if !rendered {
            let backend = create_cpu_backend(
                &self.geometry,
                view,
                plan,
                Arc::clone(&self.source),
            );
            rendered = render_preview_jobs(
                backend.as_ref(),
                &jobs,
                &mut rgb,
                width,
                cancelled,
            );
            if cancelled() {
                return Err(ImageError::Cancelled);
            }
        }
        if !rendered {
            return Err(ImageError::Scratch("preview render failed".into()));
        }
        let mut rgba = Vec::with_capacity(width * height * 4);
        for pixel in rgb.chunks_exact(3) {
            rgba.extend_from_slice(pixel);
            rgba.push(255);
        }
        Ok(PreviewFrame {
            width: plan.width,
            height: plan.height,
            rgba,
        })
    }
}

fn preview_plan(view: &View) -> Result<OutputPlan, ImageError> {
    let numerator = view.aspect.numerator();
    let denominator = view.aspect.denominator();
    let width = PREVIEW_MAX_WIDTH - (PREVIEW_MAX_WIDTH % numerator);
    let height = (width / numerator) * denominator;
    if width == 0 || height == 0 {
        return Err(ImageError::Resample(ResampleError::NoOutputPlan));
    }
    let focal_px = match view.projection {
        Projection::Rectilinear => {
            width as f64 / (2.0 * (view.hfov_rad / 2.0).tan())
        }
        Projection::Cylindrical => width as f64 / view.hfov_rad,
    };
    if !focal_px.is_finite() || focal_px <= 0.0 {
        return Err(ImageError::Resample(ResampleError::NoOutputPlan));
    }
    Ok(OutputPlan {
        width,
        height,
        focal_px,
        hfov_rad: view.hfov_rad,
        vfov_rad: view.vertical_fov_rad(),
        aspect: view.aspect,
    })
}

fn render_preview_jobs(
    backend: &dyn TileBackend<ExportTileJob, Vec<u8>>,
    jobs: &[ExportTileJob],
    rgb: &mut [u8],
    width: usize,
    cancelled: &dyn Fn() -> bool,
) -> bool {
    render_tiles(
        backend,
        jobs,
        &mut |_| {},
        &mut |job, tile| {
            let row_len = (job.x1 - job.x0) * 3;
            let tile_height = job.y1 - job.y0;
            for row in 0..tile_height {
                let destination = ((job.y0 + row) * width + job.x0) * 3;
                let source = row * row_len;
                rgb[destination..destination + row_len]
                    .copy_from_slice(&tile[source..source + row_len]);
            }
            Ok(())
        },
        cancelled,
    )
    .is_ok()
}
