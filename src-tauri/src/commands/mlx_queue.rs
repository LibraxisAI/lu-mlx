//! One GPU lane for Create and the Local API. Position 1 owns the engines.
//! Dropping a waiting future (including a disconnected HTTP request) withdraws
//! its ticket. Once admitted, the worker owns the ticket through child teardown.
use super::{CmdResult, IMAGE_CANCELLED};
use serde_json::{json, Value};
use std::sync::{Arc, LazyLock, Mutex, Weak};
use std::time::Duration;
use tauri::{Emitter, Manager};
use tokio::sync::watch;

const MAX_JOBS: usize = 8;
const WAIT_LIMIT: Duration = Duration::from_secs(30 * 60);
pub(crate) const FULL: &str = "The image queue is full. Try again after an image finishes.";
pub(crate) const TIMEOUT: &str = "The image queue is still busy after 30 minutes. Please retry.";
pub(crate) static IMAGES: LazyLock<Arc<Queue>> = LazyLock::new(Default::default);

struct Entry {
    run: Option<String>,
    ticket: Weak<Ticket>,
    position: watch::Sender<usize>,
}

#[derive(Default)]
pub(crate) struct Queue(Mutex<Vec<Entry>>);

pub(crate) struct Ticket {
    queue: Arc<Queue>,
    position: watch::Receiver<usize>,
}

impl Ticket {
    pub(super) fn check(&self) -> Result<(), String> {
        if *self.position.borrow() == 1 {
            Ok(())
        } else {
            Err(IMAGE_CANCELLED.into())
        }
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        let mut jobs = self.queue.jobs();
        if let Some(index) = jobs
            .iter()
            .position(|j| std::ptr::eq(j.ticket.as_ptr(), self))
        {
            jobs.remove(index);
            for (i, job) in jobs.iter().enumerate().skip(index) {
                job.position.send_if_modified(|position| {
                    if *position == 0 {
                        return false;
                    }
                    *position = i + 1;
                    true
                });
            }
        }
    }
}

impl Queue {
    fn jobs(&self) -> std::sync::MutexGuard<'_, Vec<Entry>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn position(&self, run: &str) -> Option<usize> {
        self.jobs()
            .iter()
            .position(|j| j.run.as_deref() == Some(run))
            .map(|i| i + 1)
    }

    // Keep an active ticket alive across the engine's unscoped /cancel so
    // even a late reply cannot reach the next job. No mutex during I/O.
    pub(super) fn cancel(&self, run: Option<&str>) -> Option<(Arc<Ticket>, bool)> {
        let jobs = self.jobs();
        let index = jobs
            .iter()
            .position(|j| run.is_none() || j.run.as_deref() == run)?;
        let job = &jobs[index];
        let ticket = job.ticket.upgrade()?;
        job.position.send_replace(0);
        Some((ticket, index == 0))
    }

    pub(crate) async fn acquire(
        self: &Arc<Self>,
        run: Option<&str>,
        mut queued: impl FnMut(usize),
    ) -> Result<Arc<Ticket>, String> {
        let (ticket, mut rx) = {
            let mut jobs = self.jobs();
            if jobs.len() >= MAX_JOBS {
                return Err(FULL.into());
            }
            if run.is_some() && jobs.iter().any(|j| j.run.as_deref() == run) {
                return Err("Duplicate image run identifier.".into());
            }
            let (tx, rx) = watch::channel(jobs.len() + 1);
            let ticket = Arc::new(Ticket {
                queue: self.clone(),
                position: rx.clone(),
            });
            jobs.push(Entry {
                run: run.map(str::to_owned),
                ticket: Arc::downgrade(&ticket),
                position: tx,
            });
            (ticket, rx)
        };
        tokio::time::timeout(WAIT_LIMIT, async {
            loop {
                let position = *rx.borrow_and_update();
                match position {
                    0 => return Err(IMAGE_CANCELLED.to_string()),
                    1 => return Ok(ticket),
                    n => queued(n),
                }
                rx.changed()
                    .await
                    .map_err(|_| IMAGE_CANCELLED.to_string())?;
            }
        })
        .await
        .map_err(|_| TIMEOUT.to_string())?
    }
}

pub(crate) enum Operation {
    Generate,
    Upscale,
    Enhance,
}

pub(crate) async fn submit(app: tauri::AppHandle, args: Value, op: Operation) -> CmdResult {
    let run = args.get("run").and_then(Value::as_str);
    let ticket = IMAGES
        .acquire(run, |position| {
            let _ = app.emit(
                "mlx-image-progress",
                json!({"run":run,"phase":"queued","position":position}),
            );
        })
        .await?;
    // The caller can disappear while spawn_blocking is waiting on Python.
    // Detach only admitted work, never a waiter.
    tokio::spawn(async move {
        ticket.check()?;
        let state = app.state::<crate::state::AppState>();
        match op {
            Operation::Generate => {
                super::ensure_diffusers_sidecar(&app, &args).await?;
                ticket.check()?;
                super::mlx_generate(state.inner(), &args, &ticket).await
            }
            Operation::Upscale => super::mlx_upscale(state.inner(), &args, &ticket).await,
            Operation::Enhance => super::mlx_enhance_prompt(state.inner(), &args, &ticket).await,
        }
    })
    .await
    .map_err(|e| format!("Image worker failed: {e}"))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn image_then_edit_then_image_are_fifo() {
        let queue = Arc::new(Queue::default());
        let image = queue.acquire(None, |_| panic!()).await.unwrap();
        let mut edit = Box::pin(queue.acquire(Some("edit"), |p| assert_eq!(p, 2)));
        let mut third = Box::pin(queue.acquire(Some("third"), |_| {}));
        assert!(futures_util::poll!(&mut edit).is_pending());
        assert!(futures_util::poll!(&mut third).is_pending());
        assert_eq!(queue.position("third"), Some(3));
        drop(image);
        assert!(futures_util::poll!(&mut third).is_pending());
        let second = edit.await.unwrap();
        assert_eq!(queue.position("third"), Some(2));
        drop(second);
        third.await.unwrap().check().unwrap();
        assert!(queue.jobs().is_empty());
    }

    #[tokio::test]
    async fn cancelled_waiter_never_runs_and_active_stop_fences_the_next_job() {
        let queue = Arc::new(Queue::default());
        let active = queue.acquire(Some("first"), |_| {}).await.unwrap();
        let mut edit = Box::pin(queue.acquire(Some("edit"), |_| {}));
        assert!(futures_util::poll!(&mut edit).is_pending());
        assert!(!queue.cancel(Some("edit")).unwrap().1);
        assert_eq!(
            edit.await.err().expect("cancelled edit ran"),
            IMAGE_CANCELLED
        );
        assert!(queue.position("edit").is_none());
        active.check().unwrap();
        let mut next = Box::pin(queue.acquire(None, |_| {}));
        assert!(futures_util::poll!(&mut next).is_pending());
        let (stop, running) = queue.cancel(Some("first")).unwrap();
        assert!(running && active.check().is_err());
        drop(active);
        assert!(futures_util::poll!(&mut next).is_pending());
        drop(stop);
        next.await.unwrap().check().unwrap();
    }

    #[tokio::test]
    async fn promotion_cannot_revive_a_cancelled_waiter() {
        let queue = Arc::new(Queue::default());
        let active = queue.acquire(None, |_| {}).await.unwrap();
        let mut edit = Box::pin(queue.acquire(Some("edit"), |_| {}));
        let mut next = Box::pin(queue.acquire(Some("next"), |_| {}));
        assert!(futures_util::poll!(&mut edit).is_pending());
        assert!(futures_util::poll!(&mut next).is_pending());
        drop(queue.cancel(Some("edit")).unwrap());
        drop(active);
        assert_eq!(
            edit.await.err().expect("cancelled edit ran"),
            IMAGE_CANCELLED
        );
        next.await.unwrap().check().unwrap();
    }

    #[tokio::test]
    async fn depth_is_bounded_and_disconnect_withdraws_waiters() {
        let queue = Arc::new(Queue::default());
        let _active = queue.acquire(None, |_| {}).await.unwrap();
        let mut waiting = Vec::new();
        for _ in 1..MAX_JOBS {
            let mut future = Box::pin(queue.acquire(None, |_| {}));
            assert!(futures_util::poll!(&mut future).is_pending());
            waiting.push(future);
        }
        assert_eq!(queue.acquire(None, |_| {}).await.err().unwrap(), FULL);
        drop(waiting);
        assert_eq!(queue.jobs().len(), 1);
    }
}
