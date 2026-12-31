//! Headless core for Un-360.
//!
//! The core owns GPano validation, rectilinear geometry, coverage, native
//! output planning, and (in later modules) decoding and EWA export. It has
//! no UI dependencies and can be compiled for Android arm64.

pub mod gpano;
pub mod jpeg;
pub mod view;

pub use gpano::{GeometryError, PanoGeometry, Pose, SourceError, ValidationState};
pub use jpeg::{probe_jpeg, JpegError, JpegProbe};
pub use view::{
    focal_35mm_equiv_from_hfov, hfov_from_35mm_equiv, Aspect, OutputPlan, Quat, SourcePoint,
    Vec3, View, FULL_FRAME_DIAGONAL_MM,
};
