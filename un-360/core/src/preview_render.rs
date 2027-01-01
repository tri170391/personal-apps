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
use crate::imageio::{prefilter_levels_for, ImageError};
use crate::prepared::PreparedSource;
use crate::prepared_export::{create_cpu_backend, ExportTileJob, OUTPUT_TILE_EDGE};
use crate::prepared_gpu::PreviewGpuWorker;
use crate::render::{render_tiles, TileBackend};
use crate::resample::{view_uses_prefilter, PrefilterLevel, ResampleError};
use crate::view::{OutputPlan, Projection, View};

pub const PREVIEW_MAX_WIDTH: u32 = 768;

/// Immutable preview-resolution source used by the frame scheduler.
pub struct PreviewSource {
    geometry: PanoGeometry,
    source: Arc<PreparedSource>,
    prefilter_levels: Vec<PrefilterLevel>,
    gpu: Mutex<PreviewGpuCache>,
}

enum PreviewGpuCache {
    Missing,
    Ready(PreviewGpuWorker),
    Unavailable(String),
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
            prefilter_levels: prefilter_levels_for(width as usize, height as usize),
            gpu: Mutex::new(PreviewGpuCache::Missing),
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
        let prefilter_needed = match view_uses_prefilter(
            &self.geometry,
            view,
            &plan,
            &self.prefilter_levels,
            cancelled,
        ) {
            Ok(value) => value,
            Err(ResampleError::Cancelled) => return Err(ImageError::Cancelled),
            Err(error) => return Err(ImageError::Resample(error)),
        };
        let mut used_gpu = false;
        let mut gpu: Option<GpuAdapterInfo> = None;
        let mut fallback_reason: Option<String> = None;
        if prefilter_needed {
            fallback_reason = Some("the view selects a prefilter level".into());
        } else {
            let mut cache = self
                .gpu
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if matches!(&*cache, PreviewGpuCache::Missing) {
                let session = match self.source.open_reader() {
                    Ok(mut reader) => PreviewGpuWorker::new_full_source(
                        Arc::new(self.geometry.clone()),
                        view,
                        plan,
                        &mut reader,
                        PREVIEW_MAX_WIDTH as usize,
                        PREVIEW_MAX_WIDTH as usize,
                    ),
                    Err(error) => Err(error.to_string()),
                };
                *cache = match session {
                    Ok(worker) => PreviewGpuCache::Ready(worker),
                    Err(error) => PreviewGpuCache::Unavailable(error),
                };
            }
            let frame_job = ExportTileJob {
                x0: 0,
                x1: width,
                y0: 0,
                y1: height,
            };
            let mut replace_cache: Option<PreviewGpuCache> = None;
            match &mut *cache {
                PreviewGpuCache::Ready(worker) => {
                    gpu = Some(worker.adapter().clone());
                    worker.set_frame(view, plan);
                    match worker.render_job(&frame_job, &mut |_| {}, cancelled) {
                        Ok(tile) => {
                            if tile.len() == rgb.len() {
                                rgb.copy_from_slice(&tile);
                                used_gpu = true;
                            } else {
                                let error = format!(
                                    "GPU preview tile has {} bytes, expected {}",
                                    tile.len(),
                                    rgb.len()
                                );
                                fallback_reason = Some(error.clone());
                                replace_cache = Some(PreviewGpuCache::Unavailable(error));
                            }
                        }
                        Err(error) => {
                            if cancelled() {
                                return Err(ImageError::Cancelled);
                            }
                            fallback_reason = Some(error.clone());
                            replace_cache = Some(PreviewGpuCache::Unavailable(error));
                        }
                    }
                }
                PreviewGpuCache::Unavailable(reason) => {
                    fallback_reason = Some(reason.clone());
                }
                PreviewGpuCache::Missing => {
                    fallback_reason = Some("the GPU preview worker was not created".into());
                }
            }
            if let Some(next) = replace_cache {
                *cache = next;
            }
        }
        if !used_gpu {
            rgb.fill(0);
            let backend = create_cpu_backend(&self.geometry, view, plan, Arc::clone(&self.source));
            if let Err(error) =
                render_preview_jobs(backend.as_ref(), &jobs, &mut rgb, width, cancelled)
            {
                if cancelled() {
                    return Err(ImageError::Cancelled);
                }
                return Err(ImageError::Scratch(format!(
                    "preview GPU unavailable ({}); CPU fallback failed ({error})",
                    fallback_reason.as_deref().unwrap_or("unknown reason")
                )));
            }
        }
        let fallback_reason = if used_gpu { None } else { fallback_reason };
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
        Projection::Stereographic => {
            width as f64 / (4.0 * (view.hfov_rad / 4.0).tan())
        }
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

    #[test]
    fn preview_source_reuses_gpu_session_when_an_adapter_is_available() {
        if crate::gpu::GpuContext::new().is_err() {
            return;
        }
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
            "un360-preview-gpu-cache-{}-{}",
            std::process::id(),
            NEXT_PREVIEW_TEST.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let source =
            PreviewSource::from_srgb_rgba(&geometry, width, height, &rgba, &directory).unwrap();
        let first_view =
            View::from_euler(0.0, 0.0, 0.0, 60.0_f64.to_radians(), Aspect::R16x9);
        let first = source.render_frame(&first_view, &|| false).unwrap();
        assert!(
            first.used_gpu,
            "preview did not use the GPU: {:?}",
            first.fallback_reason
        );
        assert!(matches!(
            &*source.gpu.lock().unwrap(),
            PreviewGpuCache::Ready(_)
        ));
        let second_view = View::from_euler(
            0.35,
            0.15,
            0.0,
            50.0_f64.to_radians(),
            Aspect::R16x9,
        );
        let second = source.render_frame(&second_view, &|| false).unwrap();
        assert!(
            second.used_gpu,
            "second preview frame did not reuse the GPU session: {:?}",
            second.fallback_reason
        );
        assert!(matches!(
            &*source.gpu.lock().unwrap(),
            PreviewGpuCache::Ready(_)
        ));
        drop(source);
        let _ = std::fs::remove_dir_all(&directory);
    }
}
