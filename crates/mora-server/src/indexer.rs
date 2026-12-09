//! Resumable background Vision indexer with an "index follows your eyes" priority lane.
//!
//! Up to [`MAX_CONCURRENCY`] workers share the priority + main queues, so SMB decode and
//! GPU inference overlap. The wanted state (`running`, `concurrency`) is persisted so a
//! restarted `mora serve` resumes indexing on its own.

use std::collections::{HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mora_core::MoraDb;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::Notify;

use crate::media::{self, Gpu};

const RECENT_FAILURES: usize = 20;
pub const MAX_CONCURRENCY: usize = 8;
pub const DEFAULT_CONCURRENCY: usize = 3;
/// `cloud_settings` key holding `{ running, concurrency }`.
pub const AUTOSTART_KEY: &str = "vision_indexer_autostart";

#[derive(Debug, Clone, Serialize)]
pub struct FailedItem {
    pub asset_id: String,
    pub error: String,
    pub at: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct VisionIndexState {
    pub running: bool,
    pub paused: bool,
    pub total: usize,
    pub completed: usize,
    pub failed: usize,
    pub last_error: Option<String>,
    pub elapsed_ms: u128,
    pub current_asset_id: Option<String>,
    pub priority_queue: usize,
    pub recent_failures: Vec<FailedItem>,
    pub concurrency: usize,
    pub rate_per_sec: f64,
    pub eta_secs: Option<u64>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Autostart {
    pub running: bool,
    pub concurrency: usize,
}

pub struct VisionIndexer {
    state: Mutex<VisionIndexState>,
    priority: Mutex<VecDeque<String>>,
    main: Mutex<VecDeque<String>>,
    paused: AtomicBool,
    concurrency: AtomicUsize,
    wake: Notify,
}

impl Default for VisionIndexer {
    fn default() -> Self {
        Self {
            state: Mutex::default(),
            priority: Mutex::default(),
            main: Mutex::default(),
            paused: AtomicBool::new(false),
            concurrency: AtomicUsize::new(DEFAULT_CONCURRENCY),
            wake: Notify::new(),
        }
    }
}

pub fn clamp_concurrency(n: usize) -> usize {
    n.clamp(1, MAX_CONCURRENCY)
}

impl VisionIndexer {
    pub fn status(&self) -> VisionIndexState {
        let mut s = self.state.lock().unwrap().clone();
        s.paused = self.paused.load(Ordering::Relaxed);
        s.priority_queue = self.priority.lock().unwrap().len();
        s.concurrency = self.concurrency();
        let secs = s.elapsed_ms as f64 / 1000.0;
        let done = s.completed + s.failed;
        s.rate_per_sec = if secs > 0.0 { done as f64 / secs } else { 0.0 };
        s.eta_secs = (s.running && s.rate_per_sec > 0.0)
            .then(|| (s.total.saturating_sub(done) as f64 / s.rate_per_sec).ceil() as u64);
        s
    }

    pub fn concurrency(&self) -> usize {
        self.concurrency.load(Ordering::Relaxed)
    }

    /// Takes effect immediately, also for a running pass.
    pub fn set_concurrency(&self, n: usize) {
        self.concurrency
            .store(clamp_concurrency(n), Ordering::Relaxed);
        self.wake.notify_waiters();
    }

    pub fn pause(&self) {
        self.paused.store(true, Ordering::Relaxed);
    }

    pub fn resume(&self) {
        self.paused.store(false, Ordering::Relaxed);
        self.wake.notify_waiters();
    }

    /// Remember whether indexing should run after a restart.
    pub fn persist(&self, db: &MoraDb, running: bool) {
        let v = json!(Autostart {
            running,
            concurrency: self.concurrency()
        });
        let _ = db.put_setting(AUTOSTART_KEY, &v);
    }

    /// On `mora serve` start: resume a pass that was running when the server stopped.
    pub fn autostart(self: &Arc<Self>, gpu: &Gpu) {
        let Ok(Some(v)) = gpu.db.get_setting(AUTOSTART_KEY) else {
            return;
        };
        let Ok(a) = serde_json::from_value::<Autostart>(v) else {
            return;
        };
        self.set_concurrency(a.concurrency);
        if a.running {
            tracing::info!(
                "resuming Vision indexing (concurrency {})",
                self.concurrency()
            );
            self.start(gpu, false);
        }
    }

    /// Push asset ids to the front of the queue and make sure the indexer runs.
    pub fn prioritize(self: &Arc<Self>, gpu: &Gpu, ids: Vec<String>) -> usize {
        let n = ids.len();
        {
            let mut q = self.priority.lock().unwrap();
            for id in ids.into_iter().rev() {
                q.push_front(id);
            }
        }
        self.start(gpu, false);
        self.wake.notify_waiters();
        n
    }

    /// Start indexing every unindexed stack cover (no-op while running).
    pub fn start(self: &Arc<Self>, gpu: &Gpu, force: bool) {
        let targets: Vec<String> = match gpu.db.vision_targets(force) {
            Ok(t) => t.into_iter().map(|(id, _, _)| id).collect(),
            Err(e) => {
                self.state.lock().unwrap().last_error = Some(e.to_string());
                return;
            }
        };
        {
            let mut s = self.state.lock().unwrap();
            if s.running {
                return;
            }
            let pending = self.priority.lock().unwrap().len();
            if targets.is_empty() && pending == 0 {
                if !gpu.read_only {
                    self.persist(&gpu.db, false);
                }
                return;
            }
            let recent_failures = std::mem::take(&mut s.recent_failures);
            *s = VisionIndexState {
                running: true,
                total: targets.len(),
                recent_failures,
                ..Default::default()
            };
        }
        if !gpu.read_only {
            self.persist(&gpu.db, true);
        }
        *self.main.lock().unwrap() = targets.into();
        let this = self.clone();
        let gpu = gpu.clone();
        tokio::spawn(async move { this.run(gpu, force).await });
    }

    fn queues_empty(&self) -> bool {
        self.priority.lock().unwrap().is_empty() && self.main.lock().unwrap().is_empty()
    }

    fn next_item(&self) -> Option<(String, bool)> {
        let next = self.priority.lock().unwrap().pop_front();
        next.map(|id| (id, true))
            .or_else(|| self.main.lock().unwrap().pop_front().map(|id| (id, false)))
    }

    async fn run(self: Arc<Self>, gpu: Gpu, force: bool) {
        let t0 = Instant::now();
        let in_main: HashSet<String> = self.main.lock().unwrap().iter().cloned().collect();
        let shared = Arc::new((in_main, Mutex::new(HashSet::<String>::new())));
        let mut workers = tokio::task::JoinSet::new();
        for idx in 0..MAX_CONCURRENCY {
            let (this, gpu, shared) = (self.clone(), gpu.clone(), shared.clone());
            workers.spawn(async move { this.worker(idx, gpu, force, t0, shared).await });
        }
        while workers.join_next().await.is_some() {}
        let restart = {
            let mut s = self.state.lock().unwrap();
            s.running = false;
            s.current_asset_id = None;
            s.elapsed_ms = t0.elapsed().as_millis();
            !self.priority.lock().unwrap().is_empty()
        };
        if restart {
            // Items prioritized while the last worker was finishing.
            self.start(&gpu, false);
        } else if !gpu.read_only {
            self.persist(&gpu.db, false);
        }
    }

    async fn worker(
        &self,
        idx: usize,
        gpu: Gpu,
        force: bool,
        t0: Instant,
        shared: Arc<(HashSet<String>, Mutex<HashSet<String>>)>,
    ) {
        let (in_main, done) = (&shared.0, &shared.1);
        loop {
            if self.paused.load(Ordering::Relaxed) || idx >= self.concurrency() {
                if self.queues_empty() {
                    break;
                }
                let _ = tokio::time::timeout(Duration::from_secs(2), self.wake.notified()).await;
                continue;
            }
            let Some((id, prioritized)) = self.next_item() else {
                break;
            };
            if !done.lock().unwrap().insert(id.clone()) {
                continue;
            }
            let asset = match gpu.db.get_asset(&id) {
                Ok(a) if a.trashed_at.is_none() && (force || a.vision_indexed_at.is_none()) => a,
                _ => continue,
            };
            {
                let mut s = self.state.lock().unwrap();
                s.current_asset_id = Some(id.clone());
                if prioritized && !in_main.contains(&id) {
                    s.total += 1;
                }
            }
            let result = media::analyze_asset_with_gpu(&gpu, &asset).await;
            let mut s = self.state.lock().unwrap();
            match result {
                Ok(_) => s.completed += 1,
                Err(err) => {
                    s.failed += 1;
                    s.last_error = Some(err.to_string());
                    s.recent_failures.push(FailedItem {
                        asset_id: id,
                        error: err.to_string(),
                        at: chrono::Utc::now().to_rfc3339(),
                    });
                    let extra = s.recent_failures.len().saturating_sub(RECENT_FAILURES);
                    s.recent_failures.drain(..extra);
                }
            }
            s.elapsed_ms = t0.elapsed().as_millis();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concurrency_is_clamped_and_pause_resume_toggle() {
        let ix = VisionIndexer::default();
        assert_eq!(ix.status().concurrency, DEFAULT_CONCURRENCY);
        ix.set_concurrency(0);
        assert_eq!(ix.concurrency(), 1);
        ix.set_concurrency(99);
        assert_eq!(ix.concurrency(), MAX_CONCURRENCY);
        ix.pause();
        assert!(ix.status().paused);
        ix.resume();
        assert!(!ix.status().paused);
        let s = ix.status();
        assert!(!s.running && s.eta_secs.is_none() && s.rate_per_sec == 0.0);
    }
}
