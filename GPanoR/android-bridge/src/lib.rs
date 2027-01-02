//! JNI bridge between the GPanoR Android shell and the portable Rust core.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use gpanor_core::{
    process_batch_sources, BatchEvent, BatchOptions, BatchStatus, RenderBackend, SourceInput,
    TemplateProfile,
};
use jni::objects::{JIntArray, JObject, JObjectArray, JString};
use jni::sys::{jboolean, jint, jstring};
use jni::JNIEnv;
use serde_json::json;

static CANCEL: AtomicBool = AtomicBool::new(false);

#[derive(Default)]
struct Progress {
    total: usize,
    processed: usize,
    succeeded: usize,
    failed: usize,
    skipped: usize,
    cancelled: usize,
    current: String,
    current_index: Option<usize>,
    file_fraction: f32,
    finished: bool,
}

fn progress() -> &'static Mutex<Progress> {
    static PROGRESS: OnceLock<Mutex<Progress>> = OnceLock::new();
    PROGRESS.get_or_init(|| Mutex::new(Progress::default()))
}

fn progress_json() -> String {
    let state = progress().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    json!({
        "total": state.total,
        "processed": state.processed,
        "succeeded": state.succeeded,
        "failed": state.failed,
        "skipped": state.skipped,
        "cancelled": state.cancelled,
        "current": state.current,
        "fileFraction": state.file_fraction,
        "fileActive": state.current_index.is_some(),
        "finished": state.finished,
    })
    .to_string()
}

fn read_string(env: &mut JNIEnv, value: &JString) -> Result<String, String> {
    env.get_string(value)
        .map(|s| s.to_string_lossy().into_owned())
        .map_err(|e| format!("could not read JNI string: {e}"))
}

fn read_inputs(env: &mut JNIEnv, inputs: &JObjectArray) -> Result<Vec<String>, String> {
    let count = env
        .get_array_length(inputs)
        .map_err(|e| format!("could not read input count: {e}"))?;
    let mut values = Vec::with_capacity(count.max(0) as usize);
    for index in 0..count {
        let element = env
            .get_object_array_element(inputs, index)
            .map_err(|e| format!("could not read input {index}: {e}"))?;
        let string = JString::from(element);
        values.push(read_string(env, &string)?);
    }
    Ok(values)
}

fn read_fds(env: &mut JNIEnv, fds: &JIntArray) -> Result<Vec<i32>, String> {
    let count = env
        .get_array_length(fds)
        .map_err(|e| format!("could not read input descriptor count: {e}"))?;
    let mut values = vec![0i32; count.max(0) as usize];
    env.get_int_array_region(fds, 0, &mut values)
        .map_err(|e| format!("could not read input descriptors: {e}"))?;
    Ok(values)
}

fn backend_for(name: &str) -> RenderBackend {
    match name.to_ascii_lowercase().as_str() {
        "cpu" => RenderBackend::Cpu,
        "gpu" => RenderBackend::Gpu,
        _ => RenderBackend::Auto,
    }
}

fn run_batch_inner(
    env: &mut JNIEnv,
    inputs: &JObjectArray,
    input_fds: &JIntArray,
    output_dir: &JString,
    manifest_path: &JString,
    skip_existing: bool,
    overwrite: bool,
    jobs: i32,
    backend: &JString,
) -> Result<String, String> {
    let input_names = read_inputs(env, inputs)?;
    let input_fds = read_fds(env, input_fds)?;
    if input_fds.len() != input_names.len() {
        return Err("input descriptor count does not match input count".into());
    }
    let output_dir = PathBuf::from(read_string(env, output_dir)?);
    let manifest_path = PathBuf::from(read_string(env, manifest_path)?);
    let backend = backend_for(&read_string(env, backend)?);
    let inputs: Vec<SourceInput> = input_names
        .into_iter()
        .zip(input_fds)
        .map(|(name, fd)| {
            let label = PathBuf::from(name);
            if fd >= 0 {
                SourceInput::from_fd(fd, label)
            } else {
                SourceInput::from_path(label)
            }
        })
        .collect();

    CANCEL.store(false, Ordering::SeqCst);
    {
        let mut state = progress().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        *state = Progress {
            total: inputs.len(),
            ..Progress::default()
        };
    }

    let profile = TemplateProfile::template_v0();
    let options = BatchOptions {
        output_dir,
        manifest_path: Some(manifest_path),
        skip_existing,
        overwrite,
        backend,
        parallelism: jobs.max(1) as usize,
    };
    let mut on_event = |event: BatchEvent| {
        let mut state = progress().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        match event {
            BatchEvent::Started {
                index,
                total,
                input,
                ..
            } => {
                state.total = total;
                state.current_index = Some(index);
                state.file_fraction = 0.0;
                state.current = input
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
            }
            BatchEvent::Progress {
                index, fraction, ..
            } => {
                if state.current_index == Some(index) {
                    state.file_fraction = fraction.clamp(0.0, 1.0);
                }
            }
            BatchEvent::Finished { index, entry, .. } => {
                state.processed += 1;
                if state.current_index == Some(index) {
                    state.current_index = None;
                    state.file_fraction = 1.0;
                }
                match entry.status {
                    BatchStatus::Success => state.succeeded += 1,
                    BatchStatus::SkippedExisting => state.skipped += 1,
                    BatchStatus::Failed => state.failed += 1,
                    BatchStatus::Cancelled => state.cancelled += 1,
                }
            }
        }
    };
    let cancelled = || CANCEL.load(Ordering::SeqCst);
    let result = process_batch_sources(&inputs, &profile, &options, &mut on_event, &cancelled);
    {
        let mut state = progress().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        state.finished = true;
    }
    match result {
        Ok(outcome) => serde_json::to_string(&outcome.manifest)
            .map_err(|e| format!("could not serialise the batch manifest: {e}")),
        Err(error) => Err(error.to_string()),
    }
}

#[no_mangle]
#[allow(non_snake_case)]
pub extern "system" fn Java_com_aio_gpanor_core_NativeCore_runBatch(
    mut env: JNIEnv,
    _this: JObject,
    inputs: JObjectArray,
    input_fds: JIntArray,
    output_dir: JString,
    manifest_path: JString,
    skip_existing: jboolean,
    overwrite: jboolean,
    jobs: jint,
    backend: JString,
) -> jstring {
    let result = run_batch_inner(
        &mut env,
        &inputs,
        &input_fds,
        &output_dir,
        &manifest_path,
        skip_existing != 0,
        overwrite != 0,
        jobs,
        &backend,
    );
    match result {
        Ok(json) => match env.new_string(json) {
            Ok(value) => value.into_raw(),
            Err(error) => {
                let _ = env.throw_new(
                    "java/lang/RuntimeException",
                    format!("could not return the batch manifest: {error}"),
                );
                std::ptr::null_mut()
            }
        },
        Err(message) => {
            let _ = env.throw_new("java/lang/RuntimeException", message);
            std::ptr::null_mut()
        }
    }
}

#[no_mangle]
#[allow(non_snake_case)]
pub extern "system" fn Java_com_aio_gpanor_core_NativeCore_pollProgress(
    mut env: JNIEnv,
    _this: JObject,
) -> jstring {
    env.new_string(progress_json())
        .map(|value| value.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[no_mangle]
#[allow(non_snake_case)]
pub extern "system" fn Java_com_aio_gpanor_core_NativeCore_cancel(
    _env: JNIEnv,
    _this: JObject,
) {
    CANCEL.store(true, Ordering::SeqCst);
}

#[no_mangle]
#[allow(non_snake_case)]
pub extern "system" fn Java_com_aio_gpanor_core_NativeCore_resetProgress(
    _env: JNIEnv,
    _this: JObject,
) {
    *progress().lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Progress::default();
}

#[no_mangle]
#[allow(non_snake_case)]
pub extern "system" fn Java_com_aio_gpanor_core_NativeCore_profileJson(
    mut env: JNIEnv,
    _this: JObject,
) -> jstring {
    let profile = TemplateProfile::template_v0();
    let gpano = profile.gpano_fields();
    let value = json!({
        "name": profile.name,
        "sourceWidth": profile.source.width,
        "sourceHeight": profile.source.height,
        "sourceHfovDeg": profile.source.hfov_deg,
        "sourceFocalPx": profile.source_focal_px(),
        "canvasWidth": profile.output.canvas_width,
        "canvasHeight": profile.output.canvas_height,
        "outputWidth": profile.cropped_width(),
        "outputHeight": profile.cropped_height(),
        "outputHfovDeg": profile.output.hfov_deg,
        "gpano": {
            "ProjectionType": gpano.projection_type,
            "UsePanoramaViewer": gpano.use_panorama_viewer,
            "FullPanoWidthPixels": gpano.full_pano_width_pixels,
            "FullPanoHeightPixels": gpano.full_pano_height_pixels,
            "CroppedAreaImageWidthPixels": gpano.cropped_area_image_width_pixels,
            "CroppedAreaImageHeightPixels": gpano.cropped_area_image_height_pixels,
            "CroppedAreaLeftPixels": gpano.cropped_area_left_pixels,
            "CroppedAreaTopPixels": gpano.cropped_area_top_pixels,
        },
    })
    .to_string();
    env.new_string(value)
        .map(|out| out.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[no_mangle]
#[allow(non_snake_case)]
pub extern "system" fn Java_com_aio_gpanor_core_NativeCore_version(
    mut env: JNIEnv,
    _this: JObject,
) -> jstring {
    env.new_string(env!("CARGO_PKG_VERSION"))
        .map(|value| value.into_raw())
        .unwrap_or(std::ptr::null_mut())
}
