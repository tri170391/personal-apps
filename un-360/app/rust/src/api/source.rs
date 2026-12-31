use un360_core::PanoGeometry;

/// Geometry needed by the first screen and later by the editor session.
#[derive(Debug, Clone)]
pub struct SourceSummary {
    pub full_w: f64,
    pub full_h: f64,
    pub crop_w: f64,
    pub crop_h: f64,
    pub left: f64,
    pub top: f64,
    pub source_w: u32,
    pub source_h: u32,
    pub wraps_longitude: bool,
    pub exif_orientation: u16,
    pub pose_pitch_deg: Option<f64>,
    pub pose_roll_deg: Option<f64>,
    pub horizon_bar_deg: f64,
    pub is_full_sphere: bool,
    pub warnings: Vec<String>,
}

/// Result wrapper used instead of throwing across the FFI boundary.
#[derive(Debug, Clone)]
pub struct SourceProbeResult {
    pub source: Option<SourceSummary>,
    pub error: Option<String>,
}

impl SourceProbeResult {
    fn error(message: impl Into<String>) -> Self {
        Self {
            source: None,
            error: Some(message.into()),
        }
    }
}

/// Read a JPEG and return its validated GPano geometry. The file is opened
/// read-only; this call never rewrites or moves the source.
pub fn probe_source(path: String) -> SourceProbeResult {
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) => return SourceProbeResult::error(format!("cannot read source: {error}")),
    };
    let geometry = match PanoGeometry::from_jpeg(&bytes) {
        Ok(geometry) => geometry,
        Err(error) => return SourceProbeResult::error(error.to_string()),
    };
    let source = SourceSummary {
        full_w: geometry.full_w,
        full_h: geometry.full_h,
        crop_w: geometry.crop_w,
        crop_h: geometry.crop_h,
        left: geometry.left,
        top: geometry.top,
        source_w: geometry.source_w,
        source_h: geometry.source_h,
        wraps_longitude: geometry.wraps_longitude,
        exif_orientation: geometry.exif_orientation,
        pose_pitch_deg: geometry.pose.pitch_deg,
        pose_roll_deg: geometry.pose.roll_deg,
        horizon_bar_deg: geometry.pose.horizon_bar_deg(),
        is_full_sphere: geometry.covers_full_sphere(),
        warnings: geometry.warnings,
    };
    SourceProbeResult {
        source: Some(source),
        error: None,
    }
}
