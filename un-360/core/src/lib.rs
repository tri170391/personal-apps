//! Headless core for Un-360.
//!
//! The core owns GPano validation, rectilinear and cylindrical geometry, coverage, output
//! planning, and (in later modules) decoding and EWA export. It has
//! no UI dependencies and can be compiled for Android arm64.

pub mod gpano;
pub mod gpu;
mod auto_render;
pub mod colour;
pub mod imageio;
pub mod jpeg;
pub mod metadata;
pub mod prepared;
pub mod prepared_export;
pub mod prepared_gpu;
pub mod preview_render;
pub mod render;
pub mod resample;
pub mod view;
mod xml_guard;

pub use gpano::{GeometryError, PanoGeometry, Pose, SourceError, ValidationState};
pub use colour::{
    rgb8_to_linear_srgb, rgb8_to_srgb8, srgb_profile_icc, ColourError,
};
pub use jpeg::{probe_jpeg, JpegError, JpegProbe};
pub use imageio::{
    decode_preview_rgba, decode_upright_jpeg, encode_jpeg_v1, export_jpeg,
    export_jpeg_with_progress, export_jpeg_with_progress_scratch, render_jpeg_pixels,
    render_jpeg_pixels_with_progress, DecodedImage, ImageError, PreviewImage,
};
pub use prepared_export::{export_jpeg_prepared, export_jpeg_prepared_auto};
pub use auto_render::RenderBackendReport;
pub use preview_render::{PreviewFrame, PreviewSource, PREVIEW_MAX_WIDTH};
pub use resample::{
    ewa_lanczos_sharp_weight, jinc, render_ewa, render_ewa_with_progress, EWA_LANCZOS_SHARP_BLUR,
    EWA_LANCZOS_SHARP_SUPPORT, JINC_FIRST_ZERO, JINC_THIRD_ZERO, LinearImage,
    ResampleError,
};
pub use view::{
    focal_35mm_equiv_from_hfov, hfov_from_35mm_equiv, Aspect, OutputPlan, Projection, Quat, SourcePoint,
    Vec3, View, FULL_FRAME_DIAGONAL_MM,
};
