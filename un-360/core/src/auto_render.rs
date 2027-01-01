//! Shared GPU-first, CPU-fallback backend selection for prepared-source renders.
//!
//! Preview frames and full exports use different output plans and outputs, but
//! backend capability probing, fallback policy, and diagnostics live here so
//! they cannot drift apart.

use std::sync::{Arc, Mutex};

use crate::gpu::GpuAdapterInfo;
use crate::gpano::PanoGeometry;
use crate::prepared::PreparedSource;
use crate::prepared_export::{create_cpu_backend, ExportTileJob};
use crate::prepared_gpu::{create_gpu_backend, GpuBackendDiagnostics, SharedGpuBackendDiagnostics};
use crate::render::TileBackend;
use crate::view::{OutputPlan, View};

/// Which backend actually rendered a prepared-source job and why.
#[derive(Debug, Clone)]
pub struct RenderBackendReport {
    pub used_gpu: bool,
    pub gpu: Option<GpuAdapterInfo>,
    pub fallback_reason: Option<String>,
}

pub(crate) enum AutoRenderError {
    Cancelled,
    Failed {
        gpu_reason: String,
        cpu_reason: String,
    },
}

/// Render one prepared-source job through the shared fallback policy.
///
/// The caller supplies only the job-specific render closure. GPU setup/worker
/// failure falls through to the parallel CPU scheduler; cancellation is never
/// retried on the CPU.
pub(crate) fn render_auto<R>(
    geometry: &PanoGeometry,
    view: &View,
    plan: OutputPlan,
    source: Arc<PreparedSource>,
    cancelled: &dyn Fn() -> bool,
    render: &mut dyn FnMut(
        Box<dyn TileBackend<ExportTileJob, Vec<u8>>>,
    ) -> Result<R, String>,
) -> Result<(R, RenderBackendReport), AutoRenderError> {
    if cancelled() {
        return Err(AutoRenderError::Cancelled);
    }
    let diagnostics: SharedGpuBackendDiagnostics =
        Arc::new(Mutex::new(GpuBackendDiagnostics::default()));
    let mut gpu_reason = None;
    match create_gpu_backend(
        geometry,
        view,
        plan,
        Arc::clone(&source),
        cancelled,
        Some(Arc::clone(&diagnostics)),
    ) {
        Ok(backend) => match render(backend) {
            Ok(output) => {
                let gpu = diagnostics
                    .lock()
                    .ok()
                    .and_then(|diagnostics| diagnostics.adapter.clone());
                return Ok((
                    output,
                    RenderBackendReport {
                        used_gpu: true,
                        gpu,
                        fallback_reason: None,
                    },
                ));
            }
            Err(error) => {
                if cancelled() {
                    return Err(AutoRenderError::Cancelled);
                }
                gpu_reason = Some(error);
            }
        },
        Err(error) => gpu_reason = Some(error),
    }
    if cancelled() {
        return Err(AutoRenderError::Cancelled);
    }
    let gpu = diagnostics
        .lock()
        .ok()
        .and_then(|diagnostics| diagnostics.adapter.clone());
    let backend = create_cpu_backend(geometry, view, plan, Arc::clone(&source));
    match render(backend) {
        Ok(output) => {
            let reason = gpu_reason.unwrap_or_else(|| "GPU backend unavailable".into());
            Ok((
                output,
                RenderBackendReport {
                    used_gpu: false,
                    gpu,
                    fallback_reason: Some(reason),
                },
            ))
        }
        Err(error) => {
            if cancelled() {
                return Err(AutoRenderError::Cancelled);
            }
            Err(AutoRenderError::Failed {
                gpu_reason: gpu_reason.unwrap_or_else(|| "GPU backend unavailable".into()),
                cpu_reason: error,
            })
        }
    }
}
