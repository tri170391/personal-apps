//! GPanoR portable core — v0 foundations.
//!
//! The crate contains the fixed GPano template profile, equidistant fisheye
//! geometry and a first CPU TIFF -> sRGB -> GPano JPEG pipeline. The GPU
//! backend and metadata transfer are added in later slices.

pub mod colour;
pub mod batch;
pub mod error;
pub mod geometry;
pub mod jpeg;
pub mod metadata;
pub mod pipeline;
pub mod profile;
pub mod render;
pub mod tiff_source;
pub mod xmp;

pub use error::{CoreError, Result};
pub use batch::{
    output_name_for, process_batch, sha256_file, BatchEvent, BatchFileEntry, BatchManifest,
    BatchOptions, BatchOutcome, BatchStatus, BatchSummary,
};
pub use geometry::{
    canvas_point_to_lens, final_pixel_to_lens, lens_in_source, lens_to_canvas, lens_to_ray,
    CanvasPoint, LensPoint,
};
pub use jpeg::{encode_jpeg_with_metadata, JpegMetadata};
pub use pipeline::{process_tiff, ProcessOptions, ProcessReport};
pub use profile::{FisheyeProjection, GpanoFields, OutputPano, SourceLens, TemplateProfile};
pub use xmp::{output_xmp, XmpBuild};
