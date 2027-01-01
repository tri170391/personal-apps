//! Low-resolution preview frames rendered by the shared tile scheduler.
//!
//! The preview proxy is an immutable prepared source at preview resolution.
//! Each view change renders an independent frame through the GPU-first
//! scheduler, with the parallel CPU backend as fallback.  Presentation is
//! deliberately left to the caller.

use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::gpu::GpuAdapterInfo;
use crate::gpano::PanoGeometry;
use crate::imageio::ImageError;
use crate::prepared::PreparedSource;
use crate::prepared_export::{create_cpu_backend, ExportTileJob, OUTPUT_TILE_EDGE};
use crate::prepared_gpu::{create_gpu_backend, GpuBackendDiagnostics, SharedGpuBackendDiagnostics};
use crate::render::{render_tiles, TileBackend};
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
    pub used_gpu: bool,
    pub gpu: Option<GpuAdapterInfo>,
    pub fallback_reason: Option<String>,
    pub elapsed_ms: u32,
    pub source_width: u32,
    pub source_height: u32,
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
        let started = Instant::now();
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
        let diagnostics: SharedGpuBackendDiagnostics =
            Arc::new(Mutex::new(GpuBackendDiagnostics::default()));
        let mut fallback_reason = None;
        let mut used_gpu = false;
        let mut rendered = false;
        let gpu = create_gpu_backend(
            &self.geometry,
            view,
            plan,
            Arc::clone(&self.source),
            cancelled,
            Some(Arc::clone(&diagnostics)),
        );
        match gpu {
            Ok(backend) => match render_preview_jobs(
                backend.as_ref(),
                &jobs,
                &mut rgb,
                width,
                cancelled,
            ) {
                Ok(()) => {
                    rendered = true;
                    used_gpu = true;
                }
                Err(error) => {
                    if cancelled() {
                        return Err(ImageError::Cancelled);
                    }
                    fallback_reason = Some(error);
                }
            },
            Err(error) => {
                fallback_reason = Some(error);
            }
        }
        if !rendered {
            let backend = create_cpu_backend(
                &self.geometry,
                view,
                plan,
                Arc::clone(&self.source),
            );
            let cpu = render_preview_jobs(
                backend.as_ref(),
                &jobs,
                &mut rgb,
                width,
                cancelled,
            );
            match cpu {
                Ok(()) => rendered = true,
                Err(error) => {
                    if cancelled() {
                        return Err(ImageError::Cancelled);
                    }
                    let gpu_reason = fallback_reason
                        .clone()
                        .unwrap_or_else(|| "GPU backend unavailable".into());
                    return Err(ImageError::Scratch(format!(
                        "preview GPU unavailable ({gpu_reason}); CPU fallback failed ({error})"
                    )));
                }
            }
        }
        if !rendered {
            return Err(ImageError::Scratch("preview render failed".into()));
        }
        let gpu = diagnostics
            .lock()
            .ok()
            .and_then(|diagnostics| diagnostics.adapter.clone());
        let mut rgba = Vec::with_capacity(width * height * 4);
        for pixel in rgb.chunks_exact(3) {
            rgba.extend_from_slice(pixel);
            rgba.push(255);
        }
        Ok(PreviewFrame {
            width: plan.width,
            height: plan.height,
            rgba,
            used_gpu,
            gpu,
            fallback_reason,
            elapsed_ms: started.elapsed().as_millis().min(u32::MAX as u128) as u32,
            source_width: self.geometry.source_w,
            source_height: self.geometry.source_h,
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
) -> Result<(), String> {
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
    .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpano::{Pose, ValidationState};
    use crate::view::Aspect;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_PREVIEW_TEST: AtomicU64 = AtomicU64::new(1);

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

    #[test]
    fn preview_source_renders_rgba_frame_through_scheduler() {
        let width = 128u32;
        let height = 64u32;
        let mut rgba = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height {
            for x in 0..width {
                rgba.push((x * 2) as u8);
                rgba.push((y * 4) as u8);
                rgba.push(96);
                rgba.push(255);
            }
        }
        let geometry = geometry_for(width, height);
        let directory = std::env::temp_dir().join(format!(
            "un360-preview-scheduler-{}-{}",
            std::process::id(),
            NEXT_PREVIEW_TEST.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let source = PreviewSource::from_srgb_rgba(&geometry, width, height, &rgba, &directory).unwrap();
        let view = View::from_euler(0.0, 0.0, 0.0, 60.0_f64.to_radians(), Aspect::R16x9);
        let frame = source.render_frame(&view, &|| false).unwrap();
        assert_eq!((frame.width, frame.height), (768, 432));
        assert_eq!(frame.rgba.len(), 768 * 432 * 4);
        assert_eq!((frame.source_width, frame.source_height), (width, height));
        if frame.used_gpu {
            assert!(frame.gpu.is_some());
            assert!(frame.fallback_reason.is_none());
        } else {
            assert!(frame.fallback_reason.is_some());
        }
        assert!(frame.rgba.chunks_exact(4).all(|pixel| pixel[3] == 255));
        assert!(frame.rgba.chunks_exact(4).any(|pixel| pixel[0] != 0 || pixel[1] != 0));
        drop(source);
        assert!(std::fs::read_dir(&directory).unwrap().next().is_none());
        let _ = std::fs::remove_dir_all(&directory);
    }
}
