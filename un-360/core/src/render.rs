//! Scalable tile-job scheduler for the render architecture v2.
//!
//! The scheduler is deliberately independent of the source format and of
//! whether a backend runs on the CPU or the GPU.  A backend creates workers;
//! each worker renders independent jobs.  The scheduler owns the job queue,
//! progress bookkeeping, cancellation polling and tile delivery, so preview
//! and export do not grow separate execution loops.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use thiserror::Error;

/// Failure while scheduling tiles.
#[derive(Debug, Error)]
pub enum RenderScheduleError {
    #[error("render backend failed: {0}")]
    Backend(String),
    #[error("render worker failed: {0}")]
    Worker(String),
    #[error("render output sink failed: {0}")]
    Sink(String),
    #[error("render cancelled")]
    Cancelled,
}

/// One independent render job, supplied by the render backend.
pub trait TileWorker<J, T>: Send {
    /// Render one complete job.  Progress is reported in `0..=1` while the
    /// job is in flight; cancellation should be checked cooperatively.
    fn render(
        &mut self,
        job: &J,
        progress: &mut dyn FnMut(f32),
        cancelled: &dyn Fn() -> bool,
    ) -> Result<T, String>;
}

/// A backend that can create independent tile workers.
pub trait TileBackend<J, T>: Send + Sync {
    /// Number of workers to use for this batch.  The scheduler clamps this to
    /// at least one and at most the number of jobs.
    fn worker_count(&self) -> usize;

    /// Create a worker.  CPU backends usually open a private source reader;
    /// GPU backends may create a command queue or return a device-backed
    /// worker.  Creation runs on the worker thread.
    fn create_worker(&self) -> Result<Box<dyn TileWorker<J, T>>, String>;
}

enum WorkerMessage<T> {
    Progress { job: usize, fraction: f32 },
    Tile { job: usize, tile: T },
    BackendFailed { error: String },
    Failed { job: usize, error: String },
}

/// Render every job in `jobs` and deliver completed tiles to `on_tile`.
///
/// Progress is aggregated across all jobs and monotonically forwarded to the
/// caller.  Cancellation is polled on the scheduler thread; workers receive a
/// shared stop flag and must check it cooperatively.  Output is delivered in
/// completion order, not job order; sinks that require row order must place
/// tiles by their job metadata (for example a raw output file).
pub fn render_tiles<J, T, B>(
    backend: &B,
    jobs: &[J],
    progress: &mut dyn FnMut(f32),
    on_tile: &mut dyn FnMut(&J, T) -> Result<(), String>,
    cancelled: &dyn Fn() -> bool,
) -> Result<(), RenderScheduleError>
where
    J: Sync,
    T: Send,
    B: TileBackend<J, T> + ?Sized,
{
    if cancelled() {
        return Err(RenderScheduleError::Cancelled);
    }
    if jobs.is_empty() {
        progress(1.0);
        return Ok(());
    }

    let worker_count = backend.worker_count().clamp(1, jobs.len());
    let next_job = AtomicUsize::new(0);
    let stop = AtomicBool::new(false);
    let (sender, receiver) = mpsc::sync_channel::<WorkerMessage<T>>(worker_count * 64 + 64);
    let job_count = jobs.len();
    let mut fractions = vec![0.0_f32; job_count];
    let mut last_progress = 0.0_f32;
    let mut result: Result<(), RenderScheduleError> = Ok(());

    thread::scope(|scope| {
        for _ in 0..worker_count {
            let sender = sender.clone();
            let next_job = &next_job;
            let stop = &stop;
            scope.spawn(move || {
                let mut worker = match backend.create_worker() {
                    Ok(worker) => worker,
                    Err(error) => {
                        let _ = sender.send(WorkerMessage::BackendFailed { error });
                        stop.store(true, Ordering::Relaxed);
                        return;
                    }
                };
                loop {
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                    let job_index = next_job.fetch_add(1, Ordering::Relaxed);
                    if job_index >= job_count {
                        break;
                    }
                    let cancellation = || stop.load(Ordering::Relaxed);
                    let outcome = {
                        let mut report_progress = |fraction: f32| {
                            let _ = sender.send(WorkerMessage::Progress {
                                job: job_index,
                                fraction,
                            });
                        };
                        worker.render(&jobs[job_index], &mut report_progress, &cancellation)
                    };
                    match outcome {
                        Ok(tile) => {
                            if sender
                                .send(WorkerMessage::Tile {
                                    job: job_index,
                                    tile,
                                })
                                .is_err()
                            {
                                break;
                            }
                        }
                        Err(error) => {
                            if !stop.load(Ordering::Relaxed) {
                                let _ = sender.send(WorkerMessage::Failed {
                                    job: job_index,
                                    error,
                                });
                                stop.store(true, Ordering::Relaxed);
                            }
                            break;
                        }
                    }
                }
            });
        }
        drop(sender);

        let mut report_progress = |fractions: &[f32]| {
            let total: f32 = fractions.iter().copied().sum();
            let overall = (total / job_count as f32).clamp(0.0, 1.0);
            if overall > last_progress {
                last_progress = overall;
                progress(overall);
            }
        };

        loop {
            if cancelled() {
                stop.store(true, Ordering::Relaxed);
            }
            match receiver.recv_timeout(Duration::from_millis(25)) {
                Ok(WorkerMessage::Progress { job, fraction }) => {
                    if result.is_ok() {
                        let fraction = fraction.clamp(0.0, 1.0);
                        if fraction > fractions[job] {
                            fractions[job] = fraction;
                            report_progress(&fractions);
                        }
                    }
                }
                Ok(WorkerMessage::Tile { job, tile }) => {
                    if result.is_ok() {
                        if let Err(error) = on_tile(&jobs[job], tile) {
                            result = Err(RenderScheduleError::Sink(error));
                            stop.store(true, Ordering::Relaxed);
                        } else {
                            fractions[job] = 1.0;
                            report_progress(&fractions);
                        }
                    }
                }
                Ok(WorkerMessage::Failed { job, error }) => {
                    stop.store(true, Ordering::Relaxed);
                    if result.is_ok() {
                        result = Err(RenderScheduleError::Worker(format!(
                            "job {job}: {error}"
                        )));
                    }
                }
                Ok(WorkerMessage::BackendFailed { error }) => {
                    stop.store(true, Ordering::Relaxed);
                    if result.is_ok() {
                        result = Err(RenderScheduleError::Backend(error));
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
    });

    if cancelled() {
        return Err(RenderScheduleError::Cancelled);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    struct CountingBackend {
        workers: usize,
        fail_create: bool,
        fail_job: Option<usize>,
    }

    struct CountingWorker {
        fail_on: Option<usize>,
    }

    impl TileWorker<usize, usize> for CountingWorker {
        fn render(
            &mut self,
            job: &usize,
            progress: &mut dyn FnMut(f32),
            cancelled: &dyn Fn() -> bool,
        ) -> Result<usize, String> {
            if self.fail_on == Some(*job) {
                return Err("deliberate worker failure".into());
            }
            for step in 1..=4 {
                if cancelled() {
                    return Err("cancelled".into());
                }
                progress(step as f32 / 4.0);
            }
            Ok(*job * 10)
        }
    }

    impl TileBackend<usize, usize> for CountingBackend {
        fn worker_count(&self) -> usize {
            self.workers
        }

        fn create_worker(&self) -> Result<Box<dyn TileWorker<usize, usize>>, String> {
            if self.fail_create {
                return Err("cannot create worker".into());
            }
            Ok(Box::new(CountingWorker {
                fail_on: self.fail_job,
            }))
        }
    }

    #[test]
    fn renders_every_job_and_reports_complete_progress() {
        let backend = CountingBackend {
            workers: 3,
            fail_create: false,
            fail_job: None,
        };
        let jobs: Vec<usize> = (0..12).collect();
        let mut outputs = vec![None; jobs.len()];
        let mut progress_values = Vec::new();
        let result = render_tiles(
            &backend,
            &jobs,
            &mut |fraction| progress_values.push(fraction),
            &mut |job, tile| {
                outputs[*job] = Some(tile);
                Ok(())
            },
            &|| false,
        );
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(outputs, (0..12).map(|job| Some(job * 10)).collect::<Vec<_>>());
        assert_eq!(progress_values.last().copied(), Some(1.0));
        assert!(progress_values.windows(2).all(|pair| pair[0] <= pair[1]));
    }

    #[test]
    fn sink_failure_stops_the_batch() {
        let backend = CountingBackend {
            workers: 2,
            fail_create: false,
            fail_job: None,
        };
        let jobs: Vec<usize> = (0..20).collect();
        let mut seen = 0usize;
        let result = render_tiles(
            &backend,
            &jobs,
            &mut |_| {},
            &mut |_, _| {
                seen += 1;
                Err("disk full".into())
            },
            &|| false,
        );
        assert!(matches!(result, Err(RenderScheduleError::Sink(_))));
        assert_eq!(seen, 1);
    }

    #[test]
    fn worker_creation_failure_is_reported() {
        let backend = CountingBackend {
            workers: 2,
            fail_create: true,
            fail_job: None,
        };
        let result = render_tiles(
            &backend,
            &[1usize, 2, 3],
            &mut |_| {},
            &mut |_, _| Ok(()),
            &|| false,
        );
        assert!(matches!(result, Err(RenderScheduleError::Backend(_))));
    }

    #[test]
    fn worker_failure_is_reported() {
        let backend = CountingBackend {
            workers: 2,
            fail_create: false,
            fail_job: Some(3),
        };
        let jobs: Vec<usize> = (0..8).collect();
        let result = render_tiles(
            &backend,
            &jobs,
            &mut |_| {},
            &mut |_, _| Ok(()),
            &|| false,
        );
        assert!(matches!(result, Err(RenderScheduleError::Worker(_))));
    }

    struct SlowBackend;

    struct SlowWorker;

    impl TileWorker<usize, usize> for SlowWorker {
        fn render(
            &mut self,
            job: &usize,
            progress: &mut dyn FnMut(f32),
            cancelled: &dyn Fn() -> bool,
        ) -> Result<usize, String> {
            for step in 1..=200 {
                if cancelled() {
                    return Err("cancelled".into());
                }
                progress(step as f32 / 200.0);
                thread::sleep(Duration::from_micros(50));
            }
            Ok(*job)
        }
    }

    impl TileBackend<usize, usize> for SlowBackend {
        fn worker_count(&self) -> usize {
            2
        }

        fn create_worker(&self) -> Result<Box<dyn TileWorker<usize, usize>>, String> {
            Ok(Box::new(SlowWorker))
        }
    }

    #[test]
    fn progress_callback_can_cancel_the_batch() {
        let cancel = Arc::new(AtomicBool::new(false));
        let progress_cancel = Arc::clone(&cancel);
        let jobs: Vec<usize> = (0..20).collect();
        let result = render_tiles(
            &SlowBackend,
            &jobs,
            &mut |fraction| {
                if fraction > 0.05 {
                    progress_cancel.store(true, Ordering::Relaxed);
                }
            },
            &mut |_, _| Ok(()),
            &|| cancel.load(Ordering::Relaxed),
        );
        assert!(matches!(result, Err(RenderScheduleError::Cancelled)));
        assert!(cancel.load(Ordering::Relaxed));
    }
}
