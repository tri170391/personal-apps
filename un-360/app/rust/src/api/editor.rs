//! Stateful editor-session bridge API.
//!
//! The Rust side owns the validated geometry, the coverage-constrained view
//! and all view-command clamping. Flutter only forwards gestures, draws the
//! shader and paints the state it receives back.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};

use un360_core::{
    focal_35mm_equiv_from_hfov, hfov_from_35mm_equiv, Aspect, PanoGeometry, SourcePoint, View,
};

const DEFAULT_FOCAL_35MM: f64 = 24.0;
const MIN_HFOV_DEG: f64 = 1.0;
const MAX_HFOV_DEG: f64 = 150.0;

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
    geometry: PanoGeometry,
    aspect: Aspect,
    view: View,
    home: View,
}

static NEXT_SESSION_ID: AtomicU32 = AtomicU32::new(1);
static SESSIONS: OnceLock<Mutex<HashMap<u32, Session>>> = OnceLock::new();

fn sessions() -> &'static Mutex<HashMap<u32, Session>> {
    SESSIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn hfov_limits_rad() -> (f64, f64) {
    (
        MIN_HFOV_DEG.to_radians(),
        MAX_HFOV_DEG.to_radians(),
    )
}

fn clamp_hfov(hfov: f64) -> f64 {
    let (min, max) = hfov_limits_rad();
    hfov.clamp(min, max)
}

fn with_hfov(view: &View, hfov: f64) -> View {
    View {
        orientation: view.orientation,
        hfov_rad: hfov,
        aspect: view.aspect,
    }
}

fn view_is_exportable(geometry: &PanoGeometry, view: &View) -> bool {
    geometry.is_fully_covered(view) && geometry.plan_output(view).is_some()
}

/// Find the largest view no wider than the default that still fits the
/// available crop. Zooming in around the crop centre is always safe.
fn initial_fitted_view(geometry: &PanoGeometry, aspect: Aspect) -> Result<View, String> {
    let default_hfov = hfov_from_35mm_equiv(DEFAULT_FOCAL_35MM, aspect)
        .ok_or_else(|| "cannot derive the default field of view".to_string())?;
    let candidate = geometry.initial_view_for_coverage(default_hfov, aspect);
    if geometry.is_fully_covered(&candidate) && geometry.plan_output(&candidate).is_some() {
        return Ok(candidate);
    }
    let (min_hfov, _) = hfov_limits_rad();
    let narrow = with_hfov(&candidate, min_hfov);
    if !geometry.is_fully_covered(&narrow) {
        return Err("no native-resolution view fits inside the available panorama coverage".into());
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
        return Err("no native-resolution export fits inside the available panorama coverage".into());
    }
    Ok(fitted)
}

fn state_for(session_id: u32, session: &Session) -> EditorState {
    let (yaw, pitch, roll) = session.view.yaw_pitch_roll_rad();
    let plan = session.geometry.plan_output(&session.view);
    let (min_hfov, max_hfov) = hfov_limits_rad();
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

/// Open an editor session for a GPano JPEG. `aspect` is one of `16:9`, `4:3`
/// or `1:1`. The centre of the available crop is the initial view.
pub fn editor_open(path: String, aspect: String) -> EditorOpenResult {
    let aspect = match Aspect::from_label(&aspect) {
        Some(aspect) => aspect,
        None => {
            return EditorOpenResult {
                session_id: None,
                state: None,
                error: Some(format!("unsupported aspect ratio: {aspect}")),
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
    let initial = match initial_fitted_view(&geometry, aspect) {
        Ok(view) => view,
        Err(error) => {
            return EditorOpenResult {
                session_id: None,
                state: None,
                error: Some(error),
            }
        }
    };
    let session_id = NEXT_SESSION_ID.fetch_add(1, Ordering::Relaxed);
    let session = Session {
        geometry,
        aspect,
        view: initial.clone(),
        home: initial,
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
    );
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
    let hfov = clamp_hfov(session.view.hfov_rad / factor);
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
    );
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
    let target = with_hfov(&session.view, clamp_hfov(hfov));
    let state = commit_view(session_id, session, target);
    EditorStateResult::ok(state)
}

/// Set all view parameters. The horizon correction is in the same sign
/// convention as the horizon bar. The aspect ratio is fixed for the session.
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
        || focal_35mm <= 0.0
    {
        return EditorStateResult::error("view values must be finite; focal length must be positive");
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
    let target = View::from_euler(
        yaw_deg.to_radians(),
        pitch_deg.clamp(-90.0, 90.0).to_radians(),
        -horizon_correction_deg.to_radians(),
        clamp_hfov(hfov),
        session.aspect,
    );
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
