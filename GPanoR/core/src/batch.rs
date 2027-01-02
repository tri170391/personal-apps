//! Batch job orchestration, naming, skip/overwrite rules and manifest output.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::{CoreError, Result};
use crate::input::SourceInput;
use crate::pipeline::{atomic_write, process_tiff_source_with_progress, ProcessOptions};
use crate::profile::TemplateProfile;
use crate::render::RenderBackend;

pub const DEFAULT_MANIFEST_NAME: &str = "gpanor-manifest.json";

#[derive(Debug, Clone)]
pub struct BatchOptions {
    pub output_dir: PathBuf,
    pub manifest_path: Option<PathBuf>,
    /// Skip files whose output already exists. On by default for restartability.
    pub skip_existing: bool,
    /// Replace an existing output atomically. Mutually exclusive with skip_existing.
    pub overwrite: bool,
    /// Remap backend preference; Auto tries the GPU and falls back to CPU.
    pub backend: RenderBackend,
    /// Maximum files processed at once. One preserves the sequential runner.
    pub parallelism: usize,
}

impl BatchOptions {
    pub fn new(output_dir: impl AsRef<Path>) -> Self {
        Self {
            output_dir: output_dir.as_ref().to_path_buf(),
            manifest_path: None,
            skip_existing: true,
            overwrite: false,
            backend: RenderBackend::Auto,
            parallelism: 1,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BatchStatus {
    Success,
    SkippedExisting,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchFileEntry {
    pub input: String,
    pub output: String,
    pub status: BatchStatus,
    pub error: Option<String>,
    pub input_sha256: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub backend: Option<String>,
    pub fallback_reason: Option<String>,
    pub output_bytes: Option<usize>,
    pub duration_ms: u64,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchSummary {
    pub total: usize,
    pub succeeded: usize,
    pub skipped_existing: usize,
    pub failed: usize,
    pub cancelled: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchManifest {
    pub schema: u32,
    pub profile: String,
    pub started_at_unix_ms: u64,
    pub duration_ms: u64,
    pub cancelled: bool,
    pub summary: BatchSummary,
    pub files: Vec<BatchFileEntry>,
}

#[derive(Debug, Clone)]
pub struct BatchOutcome {
    pub manifest_path: PathBuf,
    pub manifest: BatchManifest,
}

#[derive(Debug, Clone)]
pub enum BatchEvent {
    Started {
        index: usize,
        total: usize,
        input: PathBuf,
        output: PathBuf,
    },
    Progress {
        index: usize,
        total: usize,
        fraction: f32,
    },
    Finished {
        index: usize,
        total: usize,
        entry: BatchFileEntry,
    },
}

/// Derive the output JPEG name from the input basename, matching current GPano
/// Android's sanitisation (`[^A-Za-z0-9._-]` -> `_`) except that an empty stem
/// falls back to `image`.
pub fn output_name_for(input: &Path) -> String {
    let display = input
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let base = match display.rfind('.') {
        Some(index) => &display[..index],
        None => display.as_str(),
    };
    let mut safe = String::with_capacity(base.len() + 4);
    for ch in base.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-') {
            safe.push(ch);
        } else {
            safe.push('_');
        }
    }
    if safe.is_empty() {
        safe.push_str("image");
    }
    safe.push_str(".jpg");
    safe
}

/// Stream a SHA-256 of the input file.
pub fn sha256_file(path: &Path) -> Result<String> {
    sha256_source(&SourceInput::from(path))
}

/// Stream a SHA-256 from a path or an already-open descriptor.
pub fn sha256_source(source: &SourceInput) -> Result<String> {
    let mut file = source.open()?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 1 << 20];
    loop {
        let read = file.read(&mut buffer).map_err(|e| CoreError::Path {
            path: source.label().to_path_buf(),
            message: e.to_string(),
        })?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(to_hex(&hasher.finalize()))
}

fn to_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(char::from(HEX[(byte >> 4) as usize]));
        out.push(char::from(HEX[(byte & 0x0f) as usize]));
    }
    out
}

fn unix_ms_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn blank_entry(input: &Path, output: &Path) -> BatchFileEntry {
    BatchFileEntry {
        input: input.to_string_lossy().into_owned(),
        output: output.to_string_lossy().into_owned(),
        status: BatchStatus::Failed,
        error: None,
        input_sha256: None,
        width: None,
        height: None,
        backend: None,
        fallback_reason: None,
        output_bytes: None,
        duration_ms: 0,
        warnings: Vec::new(),
    }
}

/// Process a batch with the configured file-level parallelism. Files are
/// independent and a failure does not stop later files. Cancellation stops
/// scheduling new files, aborts an in-flight CPU EWA render where possible and
/// leaves no partial output. A watcher thread polls the cancellation predicate
/// so the public callback remains a plain `Fn` + `Sync` predicate.
pub fn process_batch(
    inputs: &[PathBuf],
    profile: &TemplateProfile,
    options: &BatchOptions,
    on_event: &mut dyn FnMut(BatchEvent),
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<BatchOutcome> {
    let sources: Vec<SourceInput> = inputs.iter().cloned().map(SourceInput::from).collect();
    process_batch_sources(&sources, profile, options, on_event, cancelled)
}

/// Process a batch from paths or already-open descriptors.
pub fn process_batch_sources(
    inputs: &[SourceInput],
    profile: &TemplateProfile,
    options: &BatchOptions,
    on_event: &mut dyn FnMut(BatchEvent),
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<BatchOutcome> {
    if options.parallelism == 0 {
        return Err(CoreError::InvalidInput(
            "parallelism must be at least 1".into(),
        ));
    }
    if options.skip_existing && options.overwrite {
        return Err(CoreError::InvalidInput(
            "skip_existing and overwrite are mutually exclusive".into(),
        ));
    }
    fs::create_dir_all(&options.output_dir).map_err(|e| CoreError::Path {
        path: options.output_dir.clone(),
        message: e.to_string(),
    })?;
    let manifest_path = options
        .manifest_path
        .clone()
        .unwrap_or_else(|| options.output_dir.join(DEFAULT_MANIFEST_NAME));
    if let Some(parent) = manifest_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| CoreError::Path {
                path: parent.to_path_buf(),
                message: e.to_string(),
            })?;
        }
    }

    let batch_started = Instant::now();
    let started_at_unix_ms = unix_ms_now();
    let names: Vec<String> = inputs.iter().map(|source| output_name_for(source.label())).collect();
    let outputs: Vec<PathBuf> = names
        .iter()
        .map(|name| options.output_dir.join(name))
        .collect();
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for name in &names {
        *counts.entry(name.as_str()).or_insert(0) += 1;
    }

    let total = inputs.len();
    let stop = AtomicBool::new(false);
    let done = AtomicBool::new(false);
    if total > 0 && cancelled() {
        stop.store(true, Ordering::SeqCst);
    }
    let entries = std::thread::scope(|scope| {
        let watcher = scope.spawn(|| {
            while !done.load(Ordering::Relaxed) {
                if cancelled() {
                    stop.store(true, Ordering::SeqCst);
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        let entries = if options.parallelism <= 1 {
            run_batch_sequential(
                inputs,
                &outputs,
                &names,
                &counts,
                profile,
                options,
                total,
                on_event,
                cancelled,
                &stop,
            )
        } else {
            run_batch_parallel(
                inputs,
                &outputs,
                &names,
                &counts,
                profile,
                options,
                total,
                on_event,
                &stop,
            )
        };
        done.store(true, Ordering::Relaxed);
        watcher.join().expect("cancellation watcher panicked");
        entries
    });

    let was_cancelled = entries
        .iter()
        .any(|entry| entry.status == BatchStatus::Cancelled);
    let summary = summarize(&entries);
    let manifest = BatchManifest {
        schema: 1,
        profile: profile.name.to_string(),
        started_at_unix_ms,
        duration_ms: batch_started.elapsed().as_millis() as u64,
        cancelled: was_cancelled,
        summary,
        files: entries,
    };
    let bytes = serde_json::to_vec_pretty(&manifest)
        .map_err(|error| CoreError::Manifest(error.to_string()))?;
    atomic_write(&manifest_path, &bytes)?;
    Ok(BatchOutcome {
        manifest_path,
        manifest,
    })
}

#[derive(Debug)]
enum BatchMessage {
    Started(usize),
    Progress(usize, f32),
    Finished(usize, BatchFileEntry),
}

#[allow(clippy::too_many_arguments)]
fn process_batch_entry(
    index: usize,
    inputs: &[SourceInput],
    outputs: &[PathBuf],
    names: &[String],
    counts: &HashMap<&str, usize>,
    profile: &TemplateProfile,
    options: &BatchOptions,
    stop: &AtomicBool,
    on_progress: &mut dyn FnMut(f32),
) -> BatchFileEntry {
    let started = Instant::now();
    let mut entry = blank_entry(inputs[index].label(), &outputs[index]);
    if stop.load(Ordering::Relaxed) {
        entry.status = BatchStatus::Cancelled;
        entry.error = Some("batch cancelled before this file started".into());
        entry.duration_ms = started.elapsed().as_millis() as u64;
        return entry;
    }

    if counts.get(names[index].as_str()).copied().unwrap_or(0) > 1 {
        entry.error = Some(format!(
            "duplicate output name {} within this batch",
            names[index]
        ));
    } else if outputs[index].exists() && !options.skip_existing && !options.overwrite {
        entry.error = Some(format!(
            "output already exists and neither skip_existing nor overwrite is set: {}",
            outputs[index].display()
        ));
    } else {
        match sha256_source(&inputs[index]) {
            Err(error) => entry.error = Some(error.to_string()),
            Ok(hash) => {
                entry.input_sha256 = Some(hash);
                if outputs[index].exists() && options.skip_existing {
                    entry.status = BatchStatus::SkippedExisting;
                } else {
                    let process_options = ProcessOptions {
                        overwrite: options.overwrite,
                        backend: options.backend,
                        ..ProcessOptions::default()
                    };
                    let progress_cell = RefCell::new(on_progress);
                    let progress = |fraction: f32| {
                        let mut borrowed = progress_cell.borrow_mut();
                        (*borrowed)(fraction);
                    };
                    match process_tiff_source_with_progress(
                        &inputs[index],
                        &outputs[index],
                        profile,
                        process_options,
                        Some(stop),
                        Some(&progress),
                    ) {
                        Ok(report) => {
                            entry.status = BatchStatus::Success;
                            entry.width = Some(report.width);
                            entry.height = Some(report.height);
                            entry.backend = Some(report.backend.to_string());
                            entry.fallback_reason = report.fallback_reason;
                            entry.output_bytes = Some(report.bytes);
                            entry.warnings = report.warnings;
                        }
                        Err(CoreError::Cancelled) => {
                            entry.status = BatchStatus::Cancelled;
                            entry.error =
                                Some("batch cancelled while this file was being processed".into());
                        }
                        Err(error) => entry.error = Some(error.to_string()),
                    }
                }
            }
        }
    }
    entry.duration_ms = started.elapsed().as_millis() as u64;
    entry
}

#[allow(clippy::too_many_arguments)]
fn run_batch_sequential(
    inputs: &[SourceInput],
    outputs: &[PathBuf],
    names: &[String],
    counts: &HashMap<&str, usize>,
    profile: &TemplateProfile,
    options: &BatchOptions,
    total: usize,
    on_event: &mut dyn FnMut(BatchEvent),
    cancelled: &(dyn Fn() -> bool + Sync),
    stop: &AtomicBool,
) -> Vec<BatchFileEntry> {
    let mut entries: Vec<Option<BatchFileEntry>> = vec![None; total];
    for index in 0..total {
        if stop.load(Ordering::Relaxed) || cancelled() {
            stop.store(true, Ordering::SeqCst);
            mark_remaining_cancelled(
                inputs,
                outputs,
                &mut entries,
                index,
                total,
                on_event,
                "batch cancelled before this file started",
            );
            break;
        }
        on_event(BatchEvent::Started {
            index,
            total,
            input: inputs[index].label().to_path_buf(),
            output: outputs[index].clone(),
        });
        let entry = {
            let mut on_file_progress = |fraction: f32| {
                on_event(BatchEvent::Progress {
                    index,
                    total,
                    fraction: fraction.clamp(0.0, 1.0),
                });
            };
            process_batch_entry(
                index,
                inputs,
                outputs,
                names,
                counts,
                profile,
                options,
                stop,
                &mut on_file_progress,
            )
        };
        on_event(BatchEvent::Finished {
            index,
            total,
            entry: entry.clone(),
        });
        entries[index] = Some(entry);
    }
    entries
        .into_iter()
        .map(|entry| entry.expect("sequential batch entry missing"))
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn run_batch_parallel(
    inputs: &[SourceInput],
    outputs: &[PathBuf],
    names: &[String],
    counts: &HashMap<&str, usize>,
    profile: &TemplateProfile,
    options: &BatchOptions,
    total: usize,
    on_event: &mut dyn FnMut(BatchEvent),
    stop: &AtomicBool,
) -> Vec<BatchFileEntry> {
    let mut entries: Vec<Option<BatchFileEntry>> = vec![None; total];
    if total == 0 {
        return Vec::new();
    }
    let workers = options.parallelism.min(total).max(1);
    let next = AtomicUsize::new(0);
    let next = &next;
    let (sender, receiver) = mpsc::channel::<BatchMessage>();
    std::thread::scope(|scope| {
        for _ in 0..workers {
            let sender = sender.clone();
            scope.spawn(move || loop {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                let index = next.fetch_add(1, Ordering::SeqCst);
                if index >= total {
                    break;
                }
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                if sender.send(BatchMessage::Started(index)).is_err() {
                    break;
                }
                let entry = {
                    let mut on_file_progress = |fraction: f32| {
                        let _ = sender.send(BatchMessage::Progress(
                            index,
                            fraction.clamp(0.0, 1.0),
                        ));
                    };
                    process_batch_entry(
                        index,
                        inputs,
                        outputs,
                        names,
                        counts,
                        profile,
                        options,
                        stop,
                        &mut on_file_progress,
                    )
                };
                if sender
                    .send(BatchMessage::Finished(index, entry))
                    .is_err()
                {
                    break;
                }
            });
        }
        drop(sender);
        loop {
            match receiver.recv() {
                Ok(BatchMessage::Started(index)) => on_event(BatchEvent::Started {
                    index,
                    total,
                    input: inputs[index].label().to_path_buf(),
                    output: outputs[index].clone(),
                }),
                Ok(BatchMessage::Progress(index, fraction)) => {
                    on_event(BatchEvent::Progress {
                        index,
                        total,
                        fraction,
                    })
                }
                Ok(BatchMessage::Finished(index, entry)) => {
                    on_event(BatchEvent::Finished {
                        index,
                        total,
                        entry: entry.clone(),
                    });
                    entries[index] = Some(entry);
                }
                Err(_) => break,
            }
        }
    });

    let stopped = stop.load(Ordering::Relaxed);
    for (index, slot) in entries.iter_mut().enumerate() {
        if slot.is_some() {
            continue;
        }
        let mut entry = blank_entry(inputs[index].label(), &outputs[index]);
        if stopped {
            entry.status = BatchStatus::Cancelled;
            entry.error = Some("batch cancelled before this file started".into());
        } else {
            entry.error = Some("batch worker produced no result".into());
        }
        on_event(BatchEvent::Finished {
            index,
            total,
            entry: entry.clone(),
        });
        *slot = Some(entry);
    }
    entries
        .into_iter()
        .map(|entry| entry.expect("parallel batch entry missing"))
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn mark_remaining_cancelled(
    inputs: &[SourceInput],
    outputs: &[PathBuf],
    entries: &mut [Option<BatchFileEntry>],
    start: usize,
    total: usize,
    on_event: &mut dyn FnMut(BatchEvent),
    reason: &str,
) {
    for index in start..total {
        if entries[index].is_some() {
            continue;
        }
        let mut entry = blank_entry(inputs[index].label(), &outputs[index]);
        entry.status = BatchStatus::Cancelled;
        entry.error = Some(reason.to_string());
        on_event(BatchEvent::Finished {
            index,
            total,
            entry: entry.clone(),
        });
        entries[index] = Some(entry);
    }
}

fn summarize(entries: &[BatchFileEntry]) -> BatchSummary {
    let mut summary = BatchSummary {
        total: entries.len(),
        succeeded: 0,
        skipped_existing: 0,
        failed: 0,
        cancelled: 0,
    };
    for entry in entries {
        match entry.status {
            BatchStatus::Success => summary.succeeded += 1,
            BatchStatus::SkippedExisting => summary.skipped_existing += 1,
            BatchStatus::Failed => summary.failed += 1,
            BatchStatus::Cancelled => summary.cancelled += 1,
        }
    }
    summary
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::colour::srgb_icc_profile;
    use crate::profile::{FisheyeProjection, OutputPano, SourceLens};

    fn cpu_options(output_dir: &Path) -> BatchOptions {
        let mut options = BatchOptions::new(output_dir);
        options.backend = RenderBackend::Cpu;
        options
    }

    fn small_profile() -> TemplateProfile {
        TemplateProfile {
            name: "test-small",
            source: SourceLens {
                width: 64,
                height: 48,
                hfov_deg: 167.358_275_161_193,
                center_x: 32.0,
                center_y: 24.0,
                projection: FisheyeProjection::Equidistant,
            },
            output: OutputPano {
                canvas_width: 128,
                canvas_height: 75,
                hfov_deg: 215.0,
                crop_left: 16,
                crop_right: 112,
                crop_top: 0,
                crop_bottom: 75,
            },
        }
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "gpanor-batch-{tag}-{}-{stamp}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn add_entry(out: &mut Vec<u8>, tag: u16, typ: u16, count: u32, value: u32) {
        out.extend_from_slice(&tag.to_le_bytes());
        out.extend_from_slice(&typ.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&value.to_le_bytes());
    }

    fn write_tiff(path: &Path, icc: &[u8]) {
        let (width, height) = (64u32, 48u32);
        let entries = 11u16;
        let ifd_size = 2usize + entries as usize * 12 + 4;
        let bits_offset = 8 + ifd_size;
        let icc_offset = bits_offset + 6;
        let image_offset = icc_offset + icc.len() + (icc.len() % 2);
        let image_len = width as usize * height as usize * 3;
        let mut b = Vec::new();
        b.extend_from_slice(b"II");
        b.extend_from_slice(&42u16.to_le_bytes());
        b.extend_from_slice(&8u32.to_le_bytes());
        b.extend_from_slice(&entries.to_le_bytes());
        add_entry(&mut b, 256, 4, 1, width);
        add_entry(&mut b, 257, 4, 1, height);
        add_entry(&mut b, 258, 3, 3, bits_offset as u32);
        add_entry(&mut b, 259, 3, 1, 1);
        add_entry(&mut b, 262, 3, 1, 2);
        add_entry(&mut b, 273, 4, 1, image_offset as u32);
        add_entry(&mut b, 277, 3, 1, 3);
        add_entry(&mut b, 278, 4, 1, height);
        add_entry(&mut b, 279, 4, 1, image_len as u32);
        add_entry(&mut b, 284, 3, 1, 1);
        add_entry(&mut b, 34675, 7, icc.len() as u32, icc_offset as u32);
        b.extend_from_slice(&0u32.to_le_bytes());
        for _ in 0..3 {
            b.extend_from_slice(&8u16.to_le_bytes());
        }
        b.extend_from_slice(icc);
        if icc.len() % 2 == 1 {
            b.push(0);
        }
        assert_eq!(b.len(), image_offset);
        for _ in 0..width as usize * height as usize {
            b.extend_from_slice(&[10, 128, 240]);
        }
        fs::write(path, b).unwrap();
    }

    #[test]
    fn output_names_follow_gpano_sanitisation() {
        assert_eq!(output_name_for(Path::new("/x/scan 01.tif")), "scan_01.jpg");
        assert_eq!(output_name_for(Path::new("a.b.tif")), "a.b.jpg");
        assert_eq!(output_name_for(Path::new("plain")), "plain.jpg");
        assert_eq!(output_name_for(Path::new("caf\u{e9}.tif")), "caf_.jpg");
    }

    #[test]
    fn batch_processes_files_and_writes_manifest() {
        let dir = temp_dir("success");
        let inputs_dir = dir.join("inputs");
        let output_dir = dir.join("outputs");
        fs::create_dir_all(&inputs_dir).unwrap();
        let icc = srgb_icc_profile().unwrap();
        let a = inputs_dir.join("alpha.tif");
        let b = inputs_dir.join("beta.tif");
        write_tiff(&a, &icc);
        write_tiff(&b, &icc);
        let mut events = Vec::new();
        let outcome = process_batch(
            &[a, b],
            &small_profile(),
            &cpu_options(&output_dir),
            &mut |event| events.push(event),
            &|| false,
        )
        .unwrap();
        assert_eq!(outcome.manifest.schema, 1);
        assert_eq!(outcome.manifest.summary.succeeded, 2);
        assert_eq!(outcome.manifest.files.len(), 2);
        assert_eq!(outcome.manifest.files[0].input_sha256.as_ref().unwrap().len(), 64);
        assert_eq!(outcome.manifest.files[0].backend.as_deref(), Some("cpu-ewa"));
        assert!(output_dir.join("alpha.jpg").is_file());
        assert!(output_dir.join("beta.jpg").is_file());
        assert!(outcome.manifest_path.is_file());
        let lifecycle_events = events
            .iter()
            .filter(|event| {
                matches!(
                    event,
                    BatchEvent::Started { .. } | BatchEvent::Finished { .. }
                )
            })
            .count();
        assert_eq!(lifecycle_events, 4);
        let progress_events: Vec<f32> = events
            .iter()
            .filter_map(|event| match event {
                BatchEvent::Progress { fraction, .. } => Some(*fraction),
                _ => None,
            })
            .collect();
        assert!(!progress_events.is_empty());
        assert!(progress_events.last().copied().unwrap_or(0.0) >= 0.999);

        let second = process_batch(
            &[inputs_dir.join("alpha.tif"), inputs_dir.join("beta.tif")],
            &small_profile(),
            &cpu_options(&output_dir),
            &mut |_| {},
            &|| false,
        )
        .unwrap();
        assert_eq!(second.manifest.summary.skipped_existing, 2);
        assert!(second
            .manifest
            .files
            .iter()
            .all(|entry| entry.status == BatchStatus::SkippedExisting));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn batch_emits_monotonic_per_file_progress() {
        let dir = temp_dir("progress");
        let icc = srgb_icc_profile().unwrap();
        let input = dir.join("scan.tif");
        write_tiff(&input, &icc);
        let output_dir = dir.join("outputs");
        let mut fractions = Vec::new();
        let outcome = process_batch(
            &[input],
            &small_profile(),
            &cpu_options(&output_dir),
            &mut |event| {
                if let BatchEvent::Progress { fraction, .. } = event {
                    fractions.push(fraction);
                }
            },
            &|| false,
        )
        .unwrap();
        assert_eq!(outcome.manifest.summary.succeeded, 1);
        assert!(!fractions.is_empty());
        assert!(fractions.windows(2).all(|pair| pair[0] <= pair[1]));
        assert!(fractions.last().copied().unwrap_or(0.0) >= 0.999);
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn batch_reads_a_symlink_to_an_open_descriptor() {
        use std::fs::File;
        use std::os::unix::fs::symlink;
        use std::os::unix::io::AsRawFd;

        let dir = temp_dir("procfd");
        let icc = srgb_icc_profile().unwrap();
        let source = dir.join("source.tif");
        write_tiff(&source, &icc);
        let opened = File::open(&source).unwrap();
        let link = dir.join("linked.tif");
        symlink(format!("/proc/self/fd/{}", opened.as_raw_fd()), &link).unwrap();
        let output_dir = dir.join("outputs");
        let outcome = process_batch(
            &[link],
            &small_profile(),
            &cpu_options(&output_dir),
            &mut |_| {},
            &|| false,
        )
        .unwrap();
        assert_eq!(outcome.manifest.summary.succeeded, 1);
        assert!(output_dir.join("linked.jpg").is_file());
        drop(opened);
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn batch_reads_an_open_descriptor_without_a_readable_path() {
        use std::fs::File;
        use std::os::unix::io::AsRawFd;

        let dir = temp_dir("fdinput");
        let icc = srgb_icc_profile().unwrap();
        let source = dir.join("source.tif");
        write_tiff(&source, &icc);
        let opened = File::open(&source).unwrap();
        let label = dir.join("not-present").join("fdscan.tif");
        let inputs = [SourceInput::from_fd(opened.as_raw_fd(), label.clone())];
        let output_dir = dir.join("outputs");
        let outcome = process_batch_sources(
            &inputs,
            &small_profile(),
            &cpu_options(&output_dir),
            &mut |_| {},
            &|| false,
        )
        .unwrap();
        assert_eq!(outcome.manifest.summary.succeeded, 1);
        assert_eq!(outcome.manifest.files[0].status, BatchStatus::Success);
        assert_eq!(outcome.manifest.files[0].input_sha256.as_ref().unwrap().len(), 64);
        assert!(output_dir.join("fdscan.jpg").is_file());
        drop(opened);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn duplicate_output_names_fail_without_writing() {
        let dir = temp_dir("duplicate");
        let icc = srgb_icc_profile().unwrap();
        let a = dir.join("a");
        let b = dir.join("b");
        fs::create_dir_all(&a).unwrap();
        fs::create_dir_all(&b).unwrap();
        let ia = a.join("same.tif");
        let ib = b.join("same.tif");
        write_tiff(&ia, &icc);
        write_tiff(&ib, &icc);
        let output_dir = dir.join("outputs");
        let outcome = process_batch(
            &[ia, ib],
            &small_profile(),
            &cpu_options(&output_dir),
            &mut |_| {},
            &|| false,
        )
        .unwrap();
        assert_eq!(outcome.manifest.summary.failed, 2);
        assert!(outcome
            .manifest
            .files
            .iter()
            .all(|entry| entry.status == BatchStatus::Failed));
        assert!(!output_dir.join("same.jpg").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cancellation_marks_remaining_files_without_starting_them() {
        let dir = temp_dir("cancel");
        let inputs_dir = dir.join("inputs");
        let output_dir = dir.join("outputs");
        fs::create_dir_all(&inputs_dir).unwrap();
        let icc = srgb_icc_profile().unwrap();
        let a = inputs_dir.join("alpha.tif");
        let b = inputs_dir.join("beta.tif");
        write_tiff(&a, &icc);
        write_tiff(&b, &icc);
        let cancel = AtomicBool::new(false);
        let mut on_event = |event: BatchEvent| {
            if let BatchEvent::Finished { index, .. } = event {
                if index == 0 {
                    cancel.store(true, Ordering::SeqCst);
                }
            }
        };
        let outcome = process_batch(
            &[a, b],
            &small_profile(),
            &cpu_options(&output_dir),
            &mut on_event,
            &|| cancel.load(Ordering::SeqCst),
        )
        .unwrap();
        assert_eq!(outcome.manifest.summary.succeeded, 1);
        assert_eq!(outcome.manifest.summary.cancelled, 1);
        assert!(outcome.manifest.cancelled);
        assert!(output_dir.join("alpha.jpg").is_file());
        assert!(!output_dir.join("beta.jpg").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parallel_batch_keeps_manifest_order_and_emits_all_events() {
        let dir = temp_dir("parallel");
        let inputs_dir = dir.join("inputs");
        let output_dir = dir.join("outputs");
        fs::create_dir_all(&inputs_dir).unwrap();
        let icc = srgb_icc_profile().unwrap();
        let names = ["one", "two", "three", "four"];
        let inputs: Vec<PathBuf> = names
            .iter()
            .map(|name| {
                let path = inputs_dir.join(format!("{name}.tif"));
                write_tiff(&path, &icc);
                path
            })
            .collect();
        let mut options = cpu_options(&output_dir);
        options.parallelism = 2;
        let mut events = Vec::new();
        let outcome = process_batch(
            &inputs,
            &small_profile(),
            &options,
            &mut |event| events.push(event),
            &|| false,
        )
        .unwrap();
        assert_eq!(outcome.manifest.summary.succeeded, 4);
        assert_eq!(outcome.manifest.files.len(), 4);
        for (index, name) in names.iter().enumerate() {
            let entry = &outcome.manifest.files[index];
            assert!(entry.input.ends_with(&format!("{name}.tif")));
            assert_eq!(Path::new(&entry.output), output_dir.join(format!("{name}.jpg")));
            assert_eq!(entry.status, BatchStatus::Success);
        }
        let lifecycle_events = events
            .iter()
            .filter(|event| {
                matches!(
                    event,
                    BatchEvent::Started { .. } | BatchEvent::Finished { .. }
                )
            })
            .count();
        assert_eq!(lifecycle_events, 8);
        let mut started = vec![0usize; 4];
        let mut finished = vec![0usize; 4];
        for event in &events {
            match event {
                BatchEvent::Started { index, .. } => started[*index] += 1,
                BatchEvent::Finished { index, .. } => finished[*index] += 1,
                BatchEvent::Progress { .. } => {}
            }
        }
        assert_eq!(started, vec![1, 1, 1, 1]);
        assert_eq!(finished, vec![1, 1, 1, 1]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cancellation_predicate_before_start_marks_every_file_cancelled() {
        let dir = temp_dir("precancel");
        let inputs_dir = dir.join("inputs");
        let output_dir = dir.join("outputs");
        fs::create_dir_all(&inputs_dir).unwrap();
        let icc = srgb_icc_profile().unwrap();
        let a = inputs_dir.join("alpha.tif");
        let b = inputs_dir.join("beta.tif");
        write_tiff(&a, &icc);
        write_tiff(&b, &icc);
        let mut events = Vec::new();
        let outcome = process_batch(
            &[a, b],
            &small_profile(),
            &cpu_options(&output_dir),
            &mut |event| events.push(event),
            &|| true,
        )
        .unwrap();
        assert_eq!(outcome.manifest.summary.cancelled, 2);
        assert_eq!(outcome.manifest.summary.succeeded, 0);
        assert!(!output_dir.join("alpha.jpg").exists());
        assert!(!output_dir.join("beta.jpg").exists());
        assert_eq!(events.len(), 2);
        let _ = fs::remove_dir_all(&dir);
    }
}
