//! Stateful editor-session bridge API.
//!
//! The Rust side owns the validated geometry, the coverage-constrained view
//! and all view-command clamping. Flutter only forwards gestures, draws the
//! shader and paints the state it receives back.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use un360_core::{
    decode_preview_rgba, export_jpeg_prepared_auto, export_jpeg_with_progress_scratch,
    focal_35mm_equiv_from_hfov, hfov_from_35mm_equiv, Aspect, PanoGeometry, PreviewSource,
    Projection, SourcePoint, View, PREVIEW_MAX_WIDTH,
};
use un360_core::gpu::GpuAdapterInfo;
use crate::api::preview::PreviewTexture;

const DEFAULT_FOCAL_35MM: f64 = 24.0;
const MIN_HFOV_DEG: f64 = 1.0;
const MAX_HFOV_DEG: f64 = 179.99;
const MAX_CYLINDRICAL_HFOV_DEG: f64 = 359.99;
const MAX_STEREOGRAPHIC_HFOV_DEG: f64 = 359.99;

#[derive(Debug, Clone)]
pub struct EditorState {
    pub session_id: u32,
    pub aspect: String,
    pub aspect_ratio: f64,
    pub yaw_deg: f64,
    pub pitch_deg: f64,
    pub horizon_bar_deg: f64,
    pub hfov_deg: f64,
    pub vfov_deg: f64,
    pub focal_35mm: f64,
    pub focal_px: f64,
    pub output_w: u32,
    pub output_h: u32,
    pub can_export: bool,
    pub quat_w: f64,
    pub quat_x: f64,
    pub quat_y: f64,
    pub quat_z: f64,
    pub min_hfov_deg: f64,
    pub max_hfov_deg: f64,
    pub min_focal_35mm: f64,
    pub max_focal_35mm: f64,
    pub default_focal_35mm: f64,
}

#[derive(Debug, Clone)]
pub struct EditorStateResult {
    pub state: Option<EditorState>,
    pub error: Option<String>,
}

impl EditorStateResult {
    fn ok(state: EditorState) -> Self {
        Self { state: Some(state), error: None }
    }

    fn error(message: impl Into<String>) -> Self {
        Self { state: None, error: Some(message.into()) }
    }
}

#[derive(Debug, Clone)]
pub struct EditorOpenResult {
    pub session_id: Option<u32>,
    pub state: Option<EditorState>,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct FootprintPoint {
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone)]
pub struct FootprintResult {
    pub points: Vec<FootprintPoint>,
    pub crop_w: f64,
    pub crop_h: f64,
    pub full_w: f64,
    pub wraps_longitude: bool,
    pub error: Option<String>,
}

struct Session {
    source_path: String,
    geometry: PanoGeometry,
    aspect: Aspect,
    view: View,
    home: View,
    max_hfov_rad: f64,
    min_hfov_rad: f64,
    preview: Option<Arc<PreviewSource>>,
    preview_latest: Arc<AtomicU64>,
}

static NEXT_SESSION_ID: AtomicU32 = AtomicU32::new(1);
static SESSIONS: OnceLock<Mutex<HashMap<u32, Session>>> = OnceLock::new();
static NEXT_EXPORT_ID: AtomicU32 = AtomicU32::new(1);
static EXPORT_JOBS: OnceLock<Mutex<HashMap<u32, ExportJob>>> = OnceLock::new();

fn sessions() -> &'static Mutex<HashMap<u32, Session>> {
    SESSIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn hfov_limits_rad() -> (f64, f64) {
    (
        MIN_HFOV_DEG.to_radians(),
        MAX_HFOV_DEG.to_radians(),
    )
}

fn clamp_hfov(session: &Session, hfov: f64) -> f64 {
    hfov.clamp(session.min_hfov_rad, session.max_hfov_rad)
}

fn with_hfov(view: &View, hfov: f64) -> View {
    View {
        orientation: view.orientation,
        hfov_rad: hfov,
        aspect: view.aspect,
        projection: view.projection,
    }
}

fn view_is_exportable(geometry: &PanoGeometry, view: &View) -> bool {
    geometry.is_fully_covered(view) && geometry.plan_output(view).is_some()
}

/// The fixed top end is only a safety guard: just below 180 degrees for
/// rectilinear, and just below 360 degrees for cylindrical (where the core
/// also enforces a vertical FOV below 180). The actual upper limit comes from
/// the max-detail output plan. Plans may exceed the 100 MP export sanity
/// limit; exports above it are still refused before decode.
fn max_exportable_hfov(geometry: &PanoGeometry, initial: &View) -> f64 {
    let hard_max_deg = match initial.projection {
        Projection::Rectilinear => MAX_HFOV_DEG,
        Projection::Cylindrical => MAX_CYLINDRICAL_HFOV_DEG,
        Projection::Stereographic => MAX_STEREOGRAPHIC_HFOV_DEG,
    };
    geometry.max_output_hfov(
        initial.aspect,
        initial.hfov_rad,
        hard_max_deg.to_radians(),
        initial.projection,
    )
}

/// Find the largest view no wider than the default that still fits the
/// available crop. Zooming in around the crop centre is always safe.
fn initial_fitted_view(
    geometry: &PanoGeometry,
    aspect: Aspect,
    projection: Projection,
) -> Result<View, String> {
    let default_hfov = hfov_from_35mm_equiv(DEFAULT_FOCAL_35MM, aspect)
        .ok_or_else(|| "cannot derive the default field of view".to_string())?;
    let candidate = geometry
        .initial_view_for_coverage(default_hfov, aspect)
        .with_projection(projection);
    if geometry.is_fully_covered(&candidate) && geometry.plan_output(&candidate).is_some() {
        return Ok(candidate);
    }
    let (min_hfov, _) = hfov_limits_rad();
    let narrow = with_hfov(&candidate, min_hfov);
    if !geometry.is_fully_covered(&narrow) {
        return Err("no max-detail view fits inside the available panorama coverage".into());
    }
    let mut low = min_hfov;
    let mut high = default_hfov;
    for _ in 0..40 {
        let middle = 0.5 * (low + high);
        let test = with_hfov(&candidate, middle);
        if geometry.is_fully_covered(&test) {
            low = middle;
        } else {
            high = middle;
        }
    }
    let fitted = with_hfov(&candidate, low);
    if geometry.plan_output(&fitted).is_none() {
        return Err("no max-detail export fits inside the available panorama coverage".into());
    }
    Ok(fitted)
}

fn state_for(session_id: u32, session: &Session) -> EditorState {
    let (yaw, pitch, roll) = session.view.yaw_pitch_roll_rad();
    let plan = session.geometry.plan_output(&session.view);
    let min_hfov = session.min_hfov_rad;
    let max_hfov = session.max_hfov_rad;
    let min_focal = focal_35mm_equiv_from_hfov(max_hfov, session.aspect).unwrap_or(0.0);
    let max_focal = focal_35mm_equiv_from_hfov(min_hfov, session.aspect).unwrap_or(0.0);
    EditorState {
        session_id,
        aspect: session.aspect.label().to_string(),
        aspect_ratio: session.aspect.ratio(),
        yaw_deg: yaw.to_degrees(),
        pitch_deg: pitch.to_degrees(),
        horizon_bar_deg: -roll.to_degrees(),
        hfov_deg: session.view.hfov_rad.to_degrees(),
        vfov_deg: session.view.vertical_fov_rad().to_degrees(),
        focal_35mm: focal_35mm_equiv_from_hfov(session.view.hfov_rad, session.aspect).unwrap_or(0.0),
        focal_px: plan.as_ref().map(|plan| plan.focal_px).unwrap_or(0.0),
        output_w: plan.as_ref().map(|plan| plan.width).unwrap_or(0),
        output_h: plan.as_ref().map(|plan| plan.height).unwrap_or(0),
        can_export: plan.is_some(),
        quat_w: session.view.orientation.w,
        quat_x: session.view.orientation.x,
        quat_y: session.view.orientation.y,
        quat_z: session.view.orientation.z,
        min_hfov_deg: min_hfov.to_degrees(),
        max_hfov_deg: max_hfov.to_degrees(),
        min_focal_35mm: min_focal,
        max_focal_35mm: max_focal,
        default_focal_35mm: DEFAULT_FOCAL_35MM,
    }
}

fn commit_view(session_id: u32, session: &mut Session, target: View) -> EditorState {
    let clamped = session.geometry.clamp_transition(&session.view, &target);
    if view_is_exportable(&session.geometry, &clamped) {
        session.view = clamped;
    }
    state_for(session_id, session)
}

fn parse_aspect_and_projection(spec: &str) -> Result<(Aspect, Projection), String> {
    let (aspect_label, projection_label) = match spec.split_once('|') {
        Some((aspect, projection)) => (aspect, projection),
        None => (spec, "rectilinear"),
    };
    let aspect = Aspect::from_label(aspect_label)
        .ok_or_else(|| format!("unsupported aspect ratio: {aspect_label}"))?;
    let projection = Projection::from_label(projection_label)
        .ok_or_else(|| format!("unsupported projection: {projection_label}"))?;
    Ok((aspect, projection))
}

/// Open an editor session for a GPano JPEG. `aspect` is `16:9`, `4:3` or
/// `1:1`, optionally followed by `|rectilinear`, `|cylindrical` or
/// `|stereographic`. The centre of the available crop is the initial view.
pub fn editor_open(path: String, aspect: String) -> EditorOpenResult {
    let (aspect, projection) = match parse_aspect_and_projection(&aspect) {
        Ok(parsed) => parsed,
        Err(error) => {
            return EditorOpenResult {
                session_id: None,
                state: None,
                error: Some(error),
            }
        }
    };
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) => {
            return EditorOpenResult {
                session_id: None,
                state: None,
                error: Some(format!("cannot read source: {error}")),
            }
        }
    };
    let geometry = match PanoGeometry::from_jpeg(&bytes) {
        Ok(geometry) => geometry,
        Err(error) => {
            return EditorOpenResult {
                session_id: None,
                state: None,
                error: Some(error.to_string()),
            }
        }
    };
    let initial = match initial_fitted_view(&geometry, aspect, projection) {
        Ok(view) => view,
        Err(error) => {
            return EditorOpenResult {
                session_id: None,
                state: None,
                error: Some(error),
            }
        }
    };
    let native_detail_hfov = geometry
        .native_detail_min_hfov(projection, PREVIEW_MAX_WIDTH)
        .unwrap_or(MIN_HFOV_DEG.to_radians())
        .max(MIN_HFOV_DEG.to_radians());
    let min_hfov_rad = initial.hfov_rad.min(native_detail_hfov);
    let max_hfov_rad = max_exportable_hfov(&geometry, &initial);
    let session_id = NEXT_SESSION_ID.fetch_add(1, Ordering::Relaxed);
    let session = Session {
        source_path: path,
        geometry,
        aspect,
        view: initial.clone(),
        home: initial,
        max_hfov_rad,
        min_hfov_rad,
        preview: None,
        preview_latest: Arc::new(AtomicU64::new(0)),
    };
    let state = state_for(session_id, &session);
    if let Ok(mut store) = sessions().lock() {
        store.insert(session_id, session);
        EditorOpenResult {
            session_id: Some(session_id),
            state: Some(state),
            error: None,
        }
    } else {
        EditorOpenResult {
            session_id: None,
            state: None,
            error: Some("editor session storage is unavailable".into()),
        }
    }
}

#[derive(Debug, Clone)]
pub struct PreviewFrameResult {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub error: Option<String>,
    pub mode: Option<String>,
    pub gpu_name: Option<String>,
    pub gpu_backend: Option<String>,
    pub gpu_device_type: Option<String>,
    pub gpu_driver: Option<String>,
    pub gpu_driver_info: Option<String>,
    pub gpu_vendor_id: Option<u32>,
    pub gpu_device_id: Option<u32>,
    pub fallback_reason: Option<String>,
    pub elapsed_ms: u32,
    pub source_width: u32,
    pub source_height: u32,
}

impl PreviewFrameResult {
    fn error(message: impl Into<String>) -> Self {
        Self {
            width: 0,
            height: 0,
            rgba: Vec::new(),
            error: Some(message.into()),
            mode: None,
            gpu_name: None,
            gpu_backend: None,
            gpu_device_type: None,
            gpu_driver: None,
            gpu_driver_info: None,
            gpu_vendor_id: None,
            gpu_device_id: None,
            fallback_reason: None,
            elapsed_ms: 0,
            source_width: 0,
            source_height: 0,
        }
    }
}

/// Decode and attach an immutable preview-resolution source to the session.
/// The returned RGBA pixels are the display proxy used by the minimap and old
/// shader fallback; subsequent preview frames come from the scheduler.
pub fn editor_preview_attach(
    session_id: u32,
    max_edge: u32,
    scratch_dir: String,
) -> PreviewTexture {
    let (source_path, geometry) = match sessions().lock() {
        Ok(store) => match store.get(&session_id) {
            Some(session) => (session.source_path.clone(), session.geometry.clone()),
            None => {
                return PreviewTexture {
                    width: 0,
                    height: 0,
                    rgba: Vec::new(),
                    error: Some("editor session is unavailable".into()),
                }
            }
        },
        Err(_) => {
            return PreviewTexture {
                width: 0,
                height: 0,
                rgba: Vec::new(),
                error: Some("editor session storage is unavailable".into()),
            }
        }
    };
    let bytes = match std::fs::read(&source_path) {
        Ok(bytes) => bytes,
        Err(error) => {
            return PreviewTexture {
                width: 0,
                height: 0,
                rgba: Vec::new(),
                error: Some(format!("cannot read source: {error}")),
            }
        }
    };
    let preview = match decode_preview_rgba(&bytes, geometry.exif_orientation, max_edge) {
        Ok(preview) => preview,
        Err(error) => {
            return PreviewTexture {
                width: 0,
                height: 0,
                rgba: Vec::new(),
                error: Some(error.to_string()),
            }
        }
    };
    let directory = PathBuf::from(scratch_dir);
    if let Err(error) = std::fs::create_dir_all(&directory) {
        return PreviewTexture {
            width: 0,
            height: 0,
            rgba: Vec::new(),
            error: Some(format!("cannot create preview scratch: {error}")),
        };
    }
    let source = match PreviewSource::from_srgb_rgba(
        &geometry,
        preview.width,
        preview.height,
        &preview.rgba,
        &directory,
    ) {
        Ok(source) => Arc::new(source),
        Err(error) => {
            return PreviewTexture {
                width: 0,
                height: 0,
                rgba: Vec::new(),
                error: Some(error.to_string()),
            }
        }
    };
    let attached = match sessions().lock() {
        Ok(mut store) => match store.get_mut(&session_id) {
            Some(session) => {
                session.preview = Some(source);
                session.preview_latest.store(0, Ordering::Relaxed);
                true
            }
            None => false,
        },
        Err(_) => false,
    };
    if !attached {
        return PreviewTexture {
            width: 0,
            height: 0,
            rgba: Vec::new(),
            error: Some("editor session is unavailable".into()),
        };
    }
    PreviewTexture {
        width: preview.width,
        height: preview.height,
        rgba: preview.rgba,
        error: None,
    }
}

/// Render one low-resolution preview frame from the attached immutable source.
/// A newer generation cancels an older in-flight render through the scheduler.
pub fn editor_preview_frame(session_id: u32, generation: u64) -> PreviewFrameResult {
    if generation == 0 {
        return PreviewFrameResult::error("preview generation must be positive");
    }
    let (preview, view, latest) = match sessions().lock() {
        Ok(store) => match store.get(&session_id) {
            Some(session) => {
                let Some(preview) = session.preview.as_ref() else {
                    return PreviewFrameResult::error("preview source is not attached");
                };
                let latest = Arc::clone(&session.preview_latest);
                let previous = latest.load(Ordering::Relaxed);
                if generation <= previous {
                    return PreviewFrameResult::error("preview generation is stale");
                }
                latest.store(generation, Ordering::Relaxed);
                (
                    Arc::clone(preview),
                    session.view.clone(),
                    latest,
                )
            }
            None => return PreviewFrameResult::error("editor session is unavailable"),
        },
        Err(_) => return PreviewFrameResult::error("editor session storage is unavailable"),
    };
    let cancelled = || latest.load(Ordering::Relaxed) != generation;
    match preview.render_frame(&view, &cancelled) {
        Ok(frame) => {
            let gpu = frame.gpu.as_ref();
            PreviewFrameResult {
                width: frame.width,
                height: frame.height,
                rgba: frame.rgba,
                error: None,
                mode: Some(if frame.used_gpu { "gpu" } else { "cpu" }.into()),
                gpu_name: gpu.map(|info| info.name.clone()),
                gpu_backend: gpu.map(|info| info.backend.clone()),
                gpu_device_type: gpu.map(|info| info.device_type.clone()),
                gpu_driver: gpu.map(|info| info.driver.clone()),
                gpu_driver_info: gpu.map(|info| info.driver_info.clone()),
                gpu_vendor_id: gpu.map(|info| info.vendor_id),
                gpu_device_id: gpu.map(|info| info.device_id),
                fallback_reason: frame.fallback_reason,
                elapsed_ms: frame.elapsed_ms,
                source_width: frame.source_width,
                source_height: frame.source_height,
            }
        }
        Err(error) => PreviewFrameResult::error(error.to_string()),
    }
}

fn suggested_output_name(source_path: &str) -> String {
    let stem = Path::new(source_path)
        .file_stem()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or("un360");
    format!("{stem}-un360.jpg")
}

/// Suggested filename for the exported flat image for this session.
#[flutter_rust_bridge::frb(sync)]
pub fn editor_suggested_filename(session_id: u32) -> String {
    let store = match sessions().lock() {
        Ok(store) => store,
        Err(_) => return String::new(),
    };
    store
        .get(&session_id)
        .map(|session| suggested_output_name(&session.source_path))
        .unwrap_or_default()
}

/// Pan by a screen-space drag in pixels. Content follows the finger; positive
/// dx drags the image right, positive dy drags it down.
#[flutter_rust_bridge::frb(sync)]
pub fn editor_pan(
    session_id: u32,
    dx: f64,
    dy: f64,
    viewport_w: f64,
    viewport_h: f64,
) -> EditorStateResult {
    if !dx.is_finite() || !dy.is_finite() || !(viewport_w > 0.0) || !(viewport_h > 0.0) {
        return EditorStateResult::error("pan gesture needs finite deltas and a positive viewport");
    }
    let mut store = match sessions().lock() {
        Ok(store) => store,
        Err(_) => return EditorStateResult::error("editor session storage is unavailable"),
    };
    let Some(session) = store.get_mut(&session_id) else {
        return EditorStateResult::error("editor session is not open");
    };
    let (yaw, pitch, roll) = session.view.yaw_pitch_roll_rad();
    let dyaw = -dx / viewport_w * session.view.hfov_rad;
    let dpitch = dy / viewport_h * session.view.vertical_fov_rad();
    let target = View::from_euler(
        yaw + dyaw,
        pitch + dpitch,
        roll,
        session.view.hfov_rad,
        session.aspect,
    )
    .with_projection(session.view.projection);
    let state = commit_view(session_id, session, target);
    EditorStateResult::ok(state)
}

/// Zoom by a multiplier: greater than 1 zooms in (narrower FOV), less than 1
/// zooms out. Coverage and the FOV limits clamp the resulting view.
#[flutter_rust_bridge::frb(sync)]
pub fn editor_zoom(session_id: u32, factor: f64) -> EditorStateResult {
    if !factor.is_finite() || factor <= 0.0 {
        return EditorStateResult::error("zoom factor must be a positive number");
    }
    let mut store = match sessions().lock() {
        Ok(store) => store,
        Err(_) => return EditorStateResult::error("editor session storage is unavailable"),
    };
    let Some(session) = store.get_mut(&session_id) else {
        return EditorStateResult::error("editor session is not open");
    };
    let hfov = clamp_hfov(session, session.view.hfov_rad / factor);
    let target = with_hfov(&session.view, hfov);
    let state = commit_view(session_id, session, target);
    EditorStateResult::ok(state)
}

/// Set the frame's horizon correction in degrees. The displayed bar value is
/// the negated view roll, matching the GPano pose convention.
#[flutter_rust_bridge::frb(sync)]
pub fn editor_set_horizon(session_id: u32, correction_deg: f64) -> EditorStateResult {
    if !correction_deg.is_finite() {
        return EditorStateResult::error("horizon correction must be finite");
    }
    let mut store = match sessions().lock() {
        Ok(store) => store,
        Err(_) => return EditorStateResult::error("editor session storage is unavailable"),
    };
    let Some(session) = store.get_mut(&session_id) else {
        return EditorStateResult::error("editor session is not open");
    };
    let (yaw, pitch, _) = session.view.yaw_pitch_roll_rad();
    let target = View::from_euler(
        yaw,
        pitch,
        -correction_deg.to_radians(),
        session.view.hfov_rad,
        session.aspect,
    )
    .with_projection(session.view.projection);
    let state = commit_view(session_id, session, target);
    EditorStateResult::ok(state)
}

/// Set the horizontal field of view via a 35 mm-equivalent focal length.
#[flutter_rust_bridge::frb(sync)]
pub fn editor_set_focal(session_id: u32, focal_35mm: f64) -> EditorStateResult {
    if !focal_35mm.is_finite() || focal_35mm <= 0.0 {
        return EditorStateResult::error("focal length must be a positive number");
    }
    let mut store = match sessions().lock() {
        Ok(store) => store,
        Err(_) => return EditorStateResult::error("editor session storage is unavailable"),
    };
    let Some(session) = store.get_mut(&session_id) else {
        return EditorStateResult::error("editor session is not open");
    };
    let Some(hfov) = hfov_from_35mm_equiv(focal_35mm, session.aspect) else {
        return EditorStateResult::error("cannot derive a field of view from that focal length");
    };
    let target = with_hfov(&session.view, clamp_hfov(session, hfov));
    let state = commit_view(session_id, session, target);
    EditorStateResult::ok(state)
}

/// Set all view parameters. The horizon correction is in the same sign
/// convention as the horizon bar. The aspect ratio and projection are fixed
/// for the session. A zero `focal_35mm` keeps the current horizontal FOV;
/// this is used by precise yaw/pitch controls when a wide cylindrical view
/// has no finite 35 mm-equivalent focal.
#[flutter_rust_bridge::frb(sync)]
pub fn editor_set_view(
    session_id: u32,
    yaw_deg: f64,
    pitch_deg: f64,
    horizon_correction_deg: f64,
    focal_35mm: f64,
) -> EditorStateResult {
    if !yaw_deg.is_finite()
        || !pitch_deg.is_finite()
        || !horizon_correction_deg.is_finite()
        || !focal_35mm.is_finite()
        || focal_35mm < 0.0
    {
        return EditorStateResult::error("view values must be finite; focal length must not be negative");
    }
    let mut store = match sessions().lock() {
        Ok(store) => store,
        Err(_) => return EditorStateResult::error("editor session storage is unavailable"),
    };
    let Some(session) = store.get_mut(&session_id) else {
        return EditorStateResult::error("editor session is not open");
    };
    let hfov = if focal_35mm == 0.0 {
        session.view.hfov_rad
    } else {
        let Some(hfov) = hfov_from_35mm_equiv(focal_35mm, session.aspect) else {
            return EditorStateResult::error("cannot derive a field of view from that focal length");
        };
        clamp_hfov(session, hfov)
    };
    let target = View::from_euler(
        yaw_deg.to_radians(),
        pitch_deg.clamp(-90.0, 90.0).to_radians(),
        -horizon_correction_deg.to_radians(),
        hfov,
        session.aspect,
    )
    .with_projection(session.view.projection);
    let state = commit_view(session_id, session, target);
    EditorStateResult::ok(state)
}

/// Return to the session's initial fitted view (coverage centre, default focal
/// fitted to the crop, pose-derived horizon correction).
#[flutter_rust_bridge::frb(sync)]
pub fn editor_reset(session_id: u32) -> EditorStateResult {
    let mut store = match sessions().lock() {
        Ok(store) => store,
        Err(_) => return EditorStateResult::error("editor session storage is unavailable"),
    };
    let Some(session) = store.get_mut(&session_id) else {
        return EditorStateResult::error("editor session is not open");
    };
    session.view = session.home.clone();
    EditorStateResult::ok(state_for(session_id, session))
}

#[flutter_rust_bridge::frb(sync)]
pub fn editor_state(session_id: u32) -> EditorStateResult {
    let store = match sessions().lock() {
        Ok(store) => store,
        Err(_) => return EditorStateResult::error("editor session storage is unavailable"),
    };
    let Some(session) = store.get(&session_id) else {
        return EditorStateResult::error("editor session is not open");
    };
    EditorStateResult::ok(state_for(session_id, session))
}

/// Release a session. Returns true if a session was present.
#[flutter_rust_bridge::frb(sync)]
pub fn editor_close(session_id: u32) -> bool {
    sessions()
        .lock()
        .map(|mut store| store.remove(&session_id).is_some())
        .unwrap_or(false)
}

/// Clockwise outline of the viewport projected onto the source crop, in
/// source pixels. The Flutter minimap draws this over the downscaled source.
#[flutter_rust_bridge::frb(sync)]
pub fn editor_footprint(session_id: u32, samples_per_edge: u32) -> FootprintResult {
    let samples = samples_per_edge.clamp(2, 128);
    let store = match sessions().lock() {
        Ok(store) => store,
        Err(_) => {
            return FootprintResult {
                points: Vec::new(),
                crop_w: 0.0,
                crop_h: 0.0,
                full_w: 0.0,
                wraps_longitude: false,
                error: Some("editor session storage is unavailable".into()),
            }
        }
    };
    let Some(session) = store.get(&session_id) else {
        return FootprintResult {
            points: Vec::new(),
            crop_w: 0.0,
            crop_h: 0.0,
            full_w: 0.0,
            wraps_longitude: false,
            error: Some("editor session is not open".into()),
        };
    };
    let mut points = Vec::with_capacity((samples * 4) as usize);
    let mut push_edge = |from: (f64, f64), to: (f64, f64), points: &mut Vec<FootprintPoint>| -> Result<(), String> {
        for index in 0..samples {
            let t = index as f64 / samples as f64;
            let u = from.0 + (to.0 - from.0) * t;
            let v = from.1 + (to.1 - from.1) * t;
            let direction = session.view.ray_dir(u, v);
            let point: SourcePoint = session
                .geometry
                .source_point_for_direction(direction)
                .ok_or_else(|| "the current view is outside the available coverage".to_string())?;
            points.push(FootprintPoint { x: point.x, y: point.y });
        }
        Ok(())
    };
    let result = (|| -> Result<(), String> {
        push_edge((-1.0, 1.0), (1.0, 1.0), &mut points)?;
        push_edge((1.0, 1.0), (1.0, -1.0), &mut points)?;
        push_edge((1.0, -1.0), (-1.0, -1.0), &mut points)?;
        push_edge((-1.0, -1.0), (-1.0, 1.0), &mut points)?;
        Ok(())
    })();
    if let Err(error) = result {
        return FootprintResult {
            points: Vec::new(),
            crop_w: 0.0,
            crop_h: 0.0,
            full_w: 0.0,
            wraps_longitude: false,
            error: Some(error),
        };
    }
    FootprintResult {
        points,
        crop_w: session.geometry.crop_w,
        crop_h: session.geometry.crop_h,
        full_w: session.geometry.full_w,
        wraps_longitude: session.geometry.wraps_longitude,
        error: None,
    }
}

#[derive(Debug, Clone)]
pub struct ExportStartResult {
    pub job_id: Option<u32>,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ExportStatus {
    pub job_id: u32,
    pub phase: String,
    pub progress: f64,
    pub done: bool,
    pub cancelled: bool,
    pub error: Option<String>,
    pub output_path: Option<String>,
    pub width: u32,
    pub height: u32,
    pub byte_len: u32,
    pub suggested_name: String,
    pub backend: Option<String>,
    pub gpu_name: Option<String>,
    pub gpu_backend: Option<String>,
    pub gpu_device_type: Option<String>,
    pub gpu_driver: Option<String>,
    pub gpu_driver_info: Option<String>,
    pub gpu_vendor_id: Option<u32>,
    pub gpu_device_id: Option<u32>,
    pub fallback_reason: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ExportStatusResult {
    pub status: Option<ExportStatus>,
    pub error: Option<String>,
}

struct ExportJobState {
    phase: String,
    progress: f64,
    done: bool,
    cancelled: bool,
    error: Option<String>,
    output_path: Option<String>,
    width: u32,
    height: u32,
    byte_len: u32,
    suggested_name: String,
    backend: Option<String>,
    gpu_name: Option<String>,
    gpu_backend: Option<String>,
    gpu_device_type: Option<String>,
    gpu_driver: Option<String>,
    gpu_driver_info: Option<String>,
    gpu_vendor_id: Option<u32>,
    gpu_device_id: Option<u32>,
    fallback_reason: Option<String>,
}

fn record_export_backend(
    state: &Arc<Mutex<ExportJobState>>,
    backend: &str,
    gpu: Option<&GpuAdapterInfo>,
    fallback_reason: Option<String>,
) {
    if let Ok(mut current) = state.lock() {
        current.backend = Some(backend.to_string());
        current.gpu_name = gpu.map(|info| info.name.clone());
        current.gpu_backend = gpu.map(|info| info.backend.clone());
        current.gpu_device_type = gpu.map(|info| info.device_type.clone());
        current.gpu_driver = gpu.map(|info| info.driver.clone());
        current.gpu_driver_info = gpu.map(|info| info.driver_info.clone());
        current.gpu_vendor_id = gpu.map(|info| info.vendor_id);
        current.gpu_device_id = gpu.map(|info| info.device_id);
        current.fallback_reason = fallback_reason;
    }
}

struct ExportJob {
    state: Arc<Mutex<ExportJobState>>,
    cancel: Arc<AtomicBool>,
}

fn export_jobs() -> &'static Mutex<HashMap<u32, ExportJob>> {
    EXPORT_JOBS.get_or_init(|| Mutex::new(HashMap::new()))
}

#[flutter_rust_bridge::frb(sync)]
pub fn editor_export_start(session_id: u32, output_path: String) -> ExportStartResult {
    let session = {
        let store = match sessions().lock() {
            Ok(store) => store,
            Err(_) => {
                return ExportStartResult {
                    job_id: None,
                    error: Some("editor session storage is unavailable".into()),
                }
            }
        };
        match store.get(&session_id) {
            Some(session) => (
                session.source_path.clone(),
                session.geometry.clone(),
                session.view.clone(),
            ),
            None => {
                return ExportStartResult {
                    job_id: None,
                    error: Some("editor session is not open".into()),
                }
            }
        }
    };
    let (source_path, geometry, view) = session;
    if output_path.is_empty() {
        return ExportStartResult {
            job_id: None,
            error: Some("an output path is required".into()),
        };
    }
    if Path::new(&output_path) == Path::new(&source_path) {
        return ExportStartResult {
            job_id: None,
            error: Some("refusing to overwrite the source file".into()),
        };
    }
    let Some(plan) = geometry.plan_output(&view) else {
        return ExportStartResult {
            job_id: None,
            error: Some("the current view has no max-detail export".into()),
        };
    };
    let suggested_name = suggested_output_name(&source_path);
    let job_id = NEXT_EXPORT_ID.fetch_add(1, Ordering::Relaxed);
    let state = Arc::new(Mutex::new(ExportJobState {
        phase: "Preparing".into(),
        progress: 0.0,
        done: false,
        cancelled: false,
        error: None,
        output_path: Some(output_path.clone()),
        width: plan.width,
        height: plan.height,
        byte_len: 0,
        suggested_name: suggested_name.clone(),
        backend: None,
        gpu_name: None,
        gpu_backend: None,
        gpu_device_type: None,
        gpu_driver: None,
        gpu_driver_info: None,
        gpu_vendor_id: None,
        gpu_device_id: None,
        fallback_reason: None,
    }));
    let cancel = Arc::new(AtomicBool::new(false));
    if let Ok(mut jobs) = export_jobs().lock() {
        jobs.insert(
            job_id,
            ExportJob {
                state: state.clone(),
                cancel: cancel.clone(),
            },
        );
    } else {
        return ExportStartResult {
            job_id: None,
            error: Some("export job storage is unavailable".into()),
        };
    }

    let job_state = state;
    std::thread::spawn(move || {
        let update = |phase: &str, progress: f64| {
            if let Ok(mut current) = job_state.lock() {
                current.phase = phase.to_string();
                current.progress = progress;
            }
        };

        let result = (|| -> Result<(u32, bool), String> {
            update("Reading source", 0.02);
            let bytes = std::fs::read(&source_path).map_err(|error| {
                format!("cannot read source: {error}")
            })?;
            if cancel.load(Ordering::Relaxed) {
                return Ok((0, true));
            }
            update("Starting render", 0.05);
            let mut progress = |fraction: f32| {
                let fraction = fraction.clamp(0.0, 1.0) as f64;
                let overall = 0.05 + fraction * 0.90;
                if cancel.load(Ordering::Relaxed) {
                    if let Ok(mut current) = job_state.lock() {
                        current.progress = overall;
                    }
                    return;
                }
                let phase = if fraction < 0.15 {
                    "Decoding"
                } else if fraction < 0.25 {
                    "Converting colour"
                } else if fraction < 0.85 {
                    "Rendering"
                } else if fraction < 0.96 {
                    "Encoding"
                } else {
                    "Finalising"
                };
                if let Ok(mut current) = job_state.lock() {
                    current.progress = overall;
                    current.phase = phase.to_string();
                }
            };
            let final_path = PathBuf::from(&output_path);
            if let Some(parent) = final_path.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|error| format!("cannot create output directory: {error}"))?;
            }
            let scratch_dir = final_path.parent().unwrap_or_else(|| Path::new("."));
            let prepared = export_jpeg_prepared_auto(
                &geometry,
                &view,
                &bytes,
                scratch_dir,
                &mut progress,
                &|| cancel.load(Ordering::Relaxed),
            );
            // The prepared-source pipeline is the new default. Keep the
            // established streaming path as a compatibility fallback during
            // migration; cancellation still stops both paths.
            let rendered: Result<Vec<u8>, String> = match prepared {
                Ok((encoded, report)) => {
                    record_export_backend(
                        &job_state,
                        if report.used_gpu { "gpu" } else { "cpu" },
                        report.gpu.as_ref(),
                        report.fallback_reason,
                    );
                    Ok(encoded)
                }
                Err(prepared_error) if cancel.load(Ordering::Relaxed) => {
                    Err(prepared_error.to_string())
                }
                Err(prepared_error) => {
                    update("Fallback render", 0.05);
                    let prepared_reason = prepared_error.to_string();
                    let legacy = export_jpeg_with_progress_scratch(
                        &geometry,
                        &view,
                        &bytes,
                        Some(scratch_dir),
                        &mut progress,
                        &|| cancel.load(Ordering::Relaxed),
                    );
                    match legacy {
                        Ok(encoded) => {
                            record_export_backend(
                                &job_state,
                                "legacy",
                                None,
                                Some(format!("prepared path failed: {prepared_reason}")),
                            );
                            Ok(encoded)
                        }
                        Err(legacy_error) => Err(format!(
                            "{prepared_reason}; fallback: {legacy_error}"
                        )),
                    }
                }
            };
            let encoded = match rendered {
                Ok(encoded) => encoded,
                Err(_) if cancel.load(Ordering::Relaxed) => return Ok((0, true)),
                Err(error) => return Err(error.to_string()),
            };
            if cancel.load(Ordering::Relaxed) {
                return Ok((0, true));
            }
            update("Writing file", 0.97);
            let file_name = final_path
                .file_name()
                .ok_or_else(|| "output path has no filename".to_string())?;
            let temporary_path = final_path.with_file_name(format!(
                ".{}.part",
                file_name.to_string_lossy()
            ));
            std::fs::write(&temporary_path, &encoded).map_err(|error| {
                format!("cannot write output: {error}")
            })?;
            std::fs::rename(&temporary_path, &final_path).map_err(|error| {
                let _ = std::fs::remove_file(&temporary_path);
                format!("cannot finalise output: {error}")
            })?;
            if cancel.load(Ordering::Relaxed) {
                let _ = std::fs::remove_file(&final_path);
                return Ok((0, true));
            }
            Ok((encoded.len() as u32, false))
        })();

        if let Ok(mut current) = job_state.lock() {
            match result {
                Ok((byte_len, true)) => {
                    current.progress = 1.0;
                    current.done = true;
                    current.cancelled = true;
                    current.phase = "Cancelled".into();
                }
                Ok((byte_len, false)) => {
                    current.byte_len = byte_len;
                    current.progress = 1.0;
                    current.done = true;
                    current.phase = "Done".into();
                }
                Err(error) => {
                    current.done = true;
                    current.error = Some(error);
                    current.phase = "Failed".into();
                }
            }
        }
    });

    ExportStartResult {
        job_id: Some(job_id),
        error: None,
    }
}

#[flutter_rust_bridge::frb(sync)]
pub fn editor_export_status(job_id: u32) -> ExportStatusResult {
    let jobs = match export_jobs().lock() {
        Ok(jobs) => jobs,
        Err(_) => {
            return ExportStatusResult {
                status: None,
                error: Some("export job storage is unavailable".into()),
            }
        }
    };
    let Some(job) = jobs.get(&job_id) else {
        return ExportStatusResult {
            status: None,
            error: Some("export job does not exist".into()),
        };
    };
    let state = match job.state.lock() {
        Ok(state) => state,
        Err(_) => {
            return ExportStatusResult {
                status: None,
                error: Some("export job state is unavailable".into()),
            }
        }
    };
    ExportStatusResult {
        status: Some(ExportStatus {
            job_id,
            phase: state.phase.clone(),
            progress: state.progress,
            done: state.done,
            cancelled: state.cancelled,
            error: state.error.clone(),
            output_path: state.output_path.clone(),
            width: state.width,
            height: state.height,
            byte_len: state.byte_len,
            suggested_name: state.suggested_name.clone(),
            backend: state.backend.clone(),
            gpu_name: state.gpu_name.clone(),
            gpu_backend: state.gpu_backend.clone(),
            gpu_device_type: state.gpu_device_type.clone(),
            gpu_driver: state.gpu_driver.clone(),
            gpu_driver_info: state.gpu_driver_info.clone(),
            gpu_vendor_id: state.gpu_vendor_id,
            gpu_device_id: state.gpu_device_id,
            fallback_reason: state.fallback_reason.clone(),
        }),
        error: None,
    }
}

#[flutter_rust_bridge::frb(sync)]
pub fn editor_export_cancel(job_id: u32) -> bool {
    let jobs = match export_jobs().lock() {
        Ok(jobs) => jobs,
        Err(_) => return false,
    };
    let Some(job) = jobs.get(&job_id) else {
        return false;
    };
    job.cancel.store(true, Ordering::Relaxed);
    if let Ok(mut state) = job.state.lock() {
        if !state.done {
            state.phase = "Cancelling".into();
        }
    }
    true
}

#[flutter_rust_bridge::frb(sync)]
pub fn editor_export_cleanup(job_id: u32) -> bool {
    let mut jobs = match export_jobs().lock() {
        Ok(jobs) => jobs,
        Err(_) => return false,
    };
    let can_remove = jobs.get(&job_id).is_some();
    if can_remove {
        jobs.remove(&job_id);
    }
    can_remove
}
