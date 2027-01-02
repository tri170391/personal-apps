//! GPanoR portable core — v0 foundations.
//!
//! The crate contains the fixed GPano template profile, equidistant fisheye
//! geometry, a CPU EWA reference, a GPU-default wgpu remap and the
//! TIFF -> sRGB -> GPano JPEG pipeline.

pub mod colour;
pub mod batch;
pub mod error;
pub mod geometry;
pub mod gpu;
pub mod input;
pub mod jpeg;
pub mod metadata;
pub mod pipeline;
pub mod profile;
pub mod render;
pub mod tiff_source;
pub mod xmp;

pub use error::{CoreError, Result};
pub use batch::{
    output_name_for, process_batch, process_batch_sources, sha256_file, BatchEvent, BatchFileEntry,
    BatchManifest, BatchOptions, BatchOutcome, BatchStatus, BatchSummary,
};
pub use input::SourceInput;
pub use geometry::{
    canvas_point_to_lens, final_pixel_to_lens, lens_in_source, lens_to_canvas, lens_to_ray,
    CanvasPoint, LensPoint,
};
pub use colour::{build_source_colour_lut, SourceColourLut};
pub use gpu::{render_gpu_ewa, GpuError};
pub use jpeg::{encode_jpeg_with_metadata, JpegMetadata};
pub use pipeline::{
    process_tiff, process_tiff_source_with_progress, process_tiff_with_cancel,
    process_tiff_with_progress, ProcessOptions, ProcessReport,
};
pub use profile::{FisheyeProjection, GpanoFields, OutputPano, SourceLens, TemplateProfile};
pub use render::RenderBackend;
pub use xmp::{output_xmp, XmpBuild};
