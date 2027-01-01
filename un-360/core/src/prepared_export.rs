//! Prepared-source CPU export backend wired through the scalable scheduler.
//!
//! This is the first render backend for architecture v2: workers read
//! immutable prepared tiles, render independent output tiles with the existing
//! EWA reference kernel, and stream RGB8 tiles to a raw output file.  The
//! final JPEG encode and metadata rewrite remain on the CPU.

use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use crate::auto_render::{render_auto, AutoRenderError, RenderBackendReport};
use crate::gpano::PanoGeometry;
use crate::imageio::{
    finish_jpeg_encoder_v1, linear_to_srgb8, start_jpeg_encoder_v1, validate_output_dimensions,
    write_jpeg_scanlines_v1, ImageError,
};
use crate::metadata::rewrite_jpeg_metadata;
use crate::prepared::{PreparedSource, PreparedTileReader};
use crate::render::{render_tiles, RenderScheduleError, TileBackend, TileWorker};
use crate::resample::{render_ewa_region_with_source_progress, ResampleError};
use crate::view::{OutputPlan, View};

pub(crate) const OUTPUT_TILE_EDGE: usize = 512;
const DEFAULT_EXPORT_WORKERS: usize = 4;
static NEXT_OUTPUT: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Copy)]
pub(crate) struct ExportTileJob {
    pub(crate) x0: usize,
    pub(crate) x1: usize,
    pub(crate) y0: usize,
    pub(crate) y1: usize,
}

struct ExportWorker {
    geometry: Arc<PanoGeometry>,
    view: Arc<View>,
    plan: OutputPlan,
    reader: PreparedTileReader,
}

impl TileWorker<ExportTileJob, Vec<u8>> for ExportWorker {
    fn render(
        &mut self,
        job: &ExportTileJob,
        progress: &mut dyn FnMut(f32),
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<u8>, String> {
        let tile_width = job.x1 - job.x0;
        let tile_height = job.y1 - job.y0;
        let mut rgb = Vec::with_capacity(tile_width * tile_height * 3);
        let mut sink = |_output_y: usize, row: &[[f32; 3]]| {
            for pixel in row {
                rgb.push(linear_to_srgb8(pixel[0]));
                rgb.push(linear_to_srgb8(pixel[1]));
                rgb.push(linear_to_srgb8(pixel[2]));
            }
        };
        let result = render_ewa_region_with_source_progress(
            &self.geometry,
            &self.view,
            &self.plan,
            &mut self.reader,
            job.x0,
            job.x1,
            job.y0,
            job.y1,
            &mut sink,
            progress,
            cancelled,
        );
        drop(sink);
        match result {
            Ok(()) => Ok(rgb),
            Err(ResampleError::Cancelled) => Err("cancelled".into()),
            Err(error) => Err(error.to_string()),
        }
    }
}

struct PreparedExportBackend {
    geometry: Arc<PanoGeometry>,
    view: Arc<View>,
    plan: OutputPlan,
    source: Arc<PreparedSource>,
    workers: usize,
}

impl TileBackend<ExportTileJob, Vec<u8>> for PreparedExportBackend {
    fn worker_count(&self) -> usize {
        self.workers
    }

    fn create_worker(&self) -> Result<Box<dyn TileWorker<ExportTileJob, Vec<u8>>>, String> {
        let reader = self.source.open_reader().map_err(|error| error.to_string())?;
        Ok(Box::new(ExportWorker {
            geometry: Arc::clone(&self.geometry),
            view: Arc::clone(&self.view),
            plan: self.plan,
            reader,
        }))
    }
}

struct TempOutputFile {
    file: File,
    path: PathBuf,
}

impl Drop for TempOutputFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn create_output_file(scratch_dir: &Path, width: usize, height: usize) -> Result<TempOutputFile, ImageError> {
    for _ in 0..32 {
        let id = NEXT_OUTPUT.fetch_add(1, Ordering::Relaxed);
        let path = scratch_dir.join(format!("un360-output-{}-{id}.rgb", std::process::id()));
        match OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(file) => {
                let expected = (width as u64) * (height as u64) * 3;
                file.set_len(expected)
                    .map_err(|error| ImageError::Scratch(error.to_string()))?;
                return Ok(TempOutputFile { file, path });
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(ImageError::Scratch(error.to_string())),
        }
    }
    Err(ImageError::Scratch(
        "could not create a unique output tile file".into(),
    ))
}

fn worker_count() -> usize {
    std::thread::available_parallelism()
        .map(|count| count.get())
        .unwrap_or(1)
        .clamp(1, DEFAULT_EXPORT_WORKERS)
}

pub(crate) fn create_cpu_backend(
    geometry: &PanoGeometry,
    view: &View,
    plan: OutputPlan,
    source: Arc<PreparedSource>,
) -> Box<dyn TileBackend<ExportTileJob, Vec<u8>>> {
    Box::new(PreparedExportBackend {
        geometry: Arc::new(geometry.clone()),
        view: Arc::new(view.clone()),
        plan,
        source,
        workers: worker_count(),
    })
}

/// Export through the new prepared-source scheduler.  The output bytes match
/// the existing CPU pipeline's contract: sRGB8 raw tiles, quality-95 JPEG,
/// metadata rewrite, and exact cancellation/cleanup behavior.
pub fn export_jpeg_prepared(
    geometry: &PanoGeometry,
    view: &View,
    source_jpeg: &[u8],
    scratch_dir: &Path,
    progress: &mut dyn FnMut(f32),
    cancelled: &dyn Fn() -> bool,
) -> Result<Vec<u8>, ImageError> {
    if cancelled() {
        return Err(ImageError::Cancelled);
    }
    progress(0.0);
    let plan = geometry
        .plan_output(view)
        .ok_or(ImageError::Resample(ResampleError::NoOutputPlan))?;
    validate_output_dimensions(plan.width, plan.height)?;
    let prepared = PreparedSource::from_jpeg_with_progress(
        geometry,
        source_jpeg,
        scratch_dir,
        &mut |fraction| progress(fraction * 0.25),
        cancelled,
    )?;
    if cancelled() {
        return Err(ImageError::Cancelled);
    }
    progress(0.25);
    let backend = Box::new(PreparedExportBackend {
        geometry: Arc::new(geometry.clone()),
        view: Arc::new(view.clone()),
        plan,
        source: Arc::clone(&prepared),
        workers: worker_count(),
    });
    render_prepared_output(plan, backend, scratch_dir, source_jpeg, progress, cancelled)
}

fn render_prepared_output(
    plan: OutputPlan,
    backend: Box<dyn TileBackend<ExportTileJob, Vec<u8>>>,
    scratch_dir: &Path,
    source_jpeg: &[u8],
    progress: &mut dyn FnMut(f32),
    cancelled: &dyn Fn() -> bool,
) -> Result<Vec<u8>, ImageError> {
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

    let mut output = create_output_file(scratch_dir, width, height)?;
    let render_result = render_tiles(
        backend.as_ref(),
        &jobs,
        &mut |fraction| progress(0.25 + fraction * 0.60),
        &mut |job, rgb| {
            let tile_width = job.x1 - job.x0;
            let tile_height = job.y1 - job.y0;
            let row_bytes = tile_width * 3;
            for row in 0..tile_height {
                let offset = (((job.y0 + row) * width) + job.x0) as u64 * 3;
                let source = row * row_bytes;
                output
                    .file
                    .seek(SeekFrom::Start(offset))
                    .and_then(|_| output.file.write_all(&rgb[source..source + row_bytes]))
                    .map_err(|error| error.to_string())?;
            }
            Ok(())
        },
        cancelled,
    );
    match render_result {
        Ok(()) => {}
        Err(RenderScheduleError::Cancelled) => return Err(ImageError::Cancelled),
        Err(error) => return Err(ImageError::Scratch(error.to_string())),
    }
    if cancelled() {
        return Err(ImageError::Cancelled);
    }
    drop(backend);
    progress(0.85);
    output
        .file
        .flush()
        .map_err(|error| ImageError::Scratch(error.to_string()))?;
    output
        .file
        .seek(SeekFrom::Start(0))
        .map_err(|error| ImageError::Scratch(error.to_string()))?;
    let mut encoder = start_jpeg_encoder_v1(width, height)?;
    const ENCODE_ROWS: usize = 8;
    let mut chunk = vec![0u8; ENCODE_ROWS * width * 3];
    let mut encoded_rows = 0usize;
    while encoded_rows < height {
        if cancelled() {
            return Err(ImageError::Cancelled);
        }
        let rows = ENCODE_ROWS.min(height - encoded_rows);
        let bytes = rows * width * 3;
        output
            .file
            .read_exact(&mut chunk[..bytes])
            .map_err(|error| ImageError::Scratch(error.to_string()))?;
        write_jpeg_scanlines_v1(&mut encoder, &chunk[..bytes])?;
        encoded_rows += rows;
        progress(0.85 + (encoded_rows as f32 / height as f32) * 0.09);
    }
    let encoded = finish_jpeg_encoder_v1(encoder)?;
    if cancelled() {
        return Err(ImageError::Cancelled);
    }
    progress(0.95);
    let rewritten = rewrite_jpeg_metadata(source_jpeg, &encoded)?;
    progress(1.0);
    Ok(rewritten)
}

/// Export using the GPU EWA backend when it can handle the view, with the
/// prepared-source CPU backend as fallback.  The JPEG encode and metadata
/// rewrite always stay on the CPU.
pub fn export_jpeg_prepared_auto(
    geometry: &PanoGeometry,
    view: &View,
    source_jpeg: &[u8],
    scratch_dir: &Path,
    progress: &mut dyn FnMut(f32),
    cancelled: &dyn Fn() -> bool,
) -> Result<(Vec<u8>, RenderBackendReport), ImageError> {
    if cancelled() {
        return Err(ImageError::Cancelled);
    }
    progress(0.0);
    let plan = geometry
        .plan_output(view)
        .ok_or(ImageError::Resample(ResampleError::NoOutputPlan))?;
    validate_output_dimensions(plan.width, plan.height)?;
    let prepared = PreparedSource::from_jpeg_with_progress(
        geometry,
        source_jpeg,
        scratch_dir,
        &mut |fraction| progress(fraction * 0.25),
        cancelled,
    )?;
    if cancelled() {
        return Err(ImageError::Cancelled);
    }
    progress(0.25);
    let outcome = render_auto(
        geometry,
        view,
        plan,
        prepared,
        cancelled,
        &mut |backend| {
            render_prepared_output(plan, backend, scratch_dir, source_jpeg, progress, cancelled)
                .map_err(|error| error.to_string())
        },
    );
    match outcome {
        Ok((encoded, report)) => Ok((encoded, report)),
        Err(AutoRenderError::Cancelled) => Err(ImageError::Cancelled),
        Err(AutoRenderError::Failed {
            gpu_reason,
            cpu_reason,
        }) => Err(ImageError::Scratch(format!(
            "export GPU unavailable ({gpu_reason}); CPU fallback failed ({cpu_reason})"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpano::{Pose, ValidationState};
    use crate::imageio::{encode_jpeg_v1, export_jpeg_with_progress_scratch};
    use crate::resample::LinearImage;
    use crate::view::{Aspect, Projection};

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

    fn temp_dir(label: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "un360-prepared-export-{}-{}-{label}",
            std::process::id(),
            NEXT_OUTPUT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn prepared_export_matches_legacy_export_bytes_and_cleans_scratch() {
        let width = 320usize;
        let height = 160usize;
        let mut image = LinearImage::new(width, height);
        for y in 0..height {
            for x in 0..width {
                image.pixels[y * width + x] = [
                    (x as f32 + 1.0) / width as f32,
                    (y as f32 + 1.0) / height as f32,
                    0.375,
                ];
            }
        }
        let jpeg = encode_jpeg_v1(&image).unwrap();
        let geometry = geometry_for(width as u32, height as u32);
        let view = View::from_euler(0.0, 0.0, 0.0, 50.0_f64.to_radians(), Aspect::R16x9);
        let legacy_dir = temp_dir("legacy");
        let prepared_dir = temp_dir("prepared");
        let legacy = export_jpeg_with_progress_scratch(
            &geometry,
            &view,
            &jpeg,
            Some(&legacy_dir),
            &mut |_| {},
            &|| false,
        )
        .unwrap();
        let prepared = export_jpeg_prepared(
            &geometry,
            &view,
            &jpeg,
            &prepared_dir,
            &mut |_| {},
            &|| false,
        )
        .unwrap();
        assert_eq!(legacy, prepared);
        assert!(std::fs::read_dir(&legacy_dir).unwrap().next().is_none());
        assert!(std::fs::read_dir(&prepared_dir).unwrap().next().is_none());
        let _ = std::fs::remove_dir_all(&legacy_dir);
        let _ = std::fs::remove_dir_all(&prepared_dir);
    }

    #[test]
    fn prepared_export_matches_legacy_across_output_tile_columns() {
        let width = 1100usize;
        let height = 600usize;
        let mut image = LinearImage::new(width, height);
        for y in 0..height {
            for x in 0..width {
                image.pixels[y * width + x] = [
                    (x as f32 + 1.0) / width as f32,
                    (y as f32 + 1.0) / height as f32,
                    ((x + y) % 23) as f32 / 23.0,
                ];
            }
        }
        let jpeg = encode_jpeg_v1(&image).unwrap();
        let geometry = geometry_for(width as u32, height as u32);
        let view = View::from_euler(
            0.0,
            0.0,
            0.0,
            std::f64::consts::PI,
            Aspect::R16x9,
        )
        .with_projection(Projection::Cylindrical);
        let plan = geometry.plan_output(&view).unwrap();
        assert!(
            plan.width > 512,
            "fixture must span more than one output tile column"
        );
        let legacy_dir = temp_dir("legacy-wide");
        let prepared_dir = temp_dir("prepared-wide");
        let legacy = export_jpeg_with_progress_scratch(
            &geometry,
            &view,
            &jpeg,
            Some(&legacy_dir),
            &mut |_| {},
            &|| false,
        )
        .unwrap();
        let prepared = export_jpeg_prepared(
            &geometry,
            &view,
            &jpeg,
            &prepared_dir,
            &mut |_| {},
            &|| false,
        )
        .unwrap();
        assert_eq!(legacy, prepared);
        assert!(std::fs::read_dir(&legacy_dir).unwrap().next().is_none());
        assert!(std::fs::read_dir(&prepared_dir).unwrap().next().is_none());
        let _ = std::fs::remove_dir_all(&legacy_dir);
        let _ = std::fs::remove_dir_all(&prepared_dir);
    }
}
