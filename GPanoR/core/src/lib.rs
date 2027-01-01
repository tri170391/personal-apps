//! GPanoR portable core — v0 foundations.
//!
//! This crate currently contains the fixed GPano template profile and the
//! equidistant fisheye <-> equirectangular geometry. TIFF decoding, colour
//! management and the render/encode pipeline are added in later slices.

pub mod geometry;
pub mod profile;

pub use geometry::{
    canvas_point_to_lens, final_pixel_to_lens, lens_in_source, lens_to_canvas, lens_to_ray,
    CanvasPoint, LensPoint,
};
pub use profile::{FisheyeProjection, GpanoFields, OutputPano, SourceLens, TemplateProfile};
