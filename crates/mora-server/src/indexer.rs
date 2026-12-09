//! Resumable background Vision indexer with an "index follows your eyes" priority lane.

use std::collections::{HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use tokio::sync::Notify;

use crate::media::{self, Gpu};

const RECENT_FAILURES: usize = 20;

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
}

#[derive(Default)]
pub struct VisionIndexer {
    state: Mutex<VisionIndexState>,
    priority: Mutex<VecDeque<String>>,
    paused: AtomicBool,
    wake: Notify,
}

impl VisionIndexer {
    pub fn status(&self) -> VisionIndexState {
        let mut s = self.state.lock().unwrap().clone();
        s.paused = self.paused.load(Ordering::Relaxed);
        s.priority_queue = self.priority.lock().unwrap().len();
        s
    }

    pub fn pause(&self) {
        self.paused.store(true, Ordering::Relaxed);
    }

    pub fn resume(&self) {
        self.paused.store(false, Ordering::Relaxed);
        self.wake.notify_waiters();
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
        let this = self.clone();
        let gpu = gpu.clone();
        tokio::spawn(async move { this.run(gpu, targets.into(), force).await });
    }

    async fn run(self: Arc<Self>, gpu: Gpu, mut main: VecDeque<String>, force: bool) {
        let t0 = Instant::now();
        let mut done: HashSet<String> = HashSet::new();
        let in_main: HashSet<String> = main.iter().cloned().collect();
        loop {
            while self.paused.load(Ordering::Relaxed) {
                let _ = tokio::time::timeout(Duration::from_secs(2), self.wake.notified()).await;
            }
            let next = self
                .priority
                .lock()
                .unwrap()
                .pop_front()
                .map(|id| (id, true));
            let Some((id, prioritized)) = next.or_else(|| main.pop_front().map(|id| (id, false)))
            else {
                break;
            };
            if !done.insert(id.clone()) {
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
        let mut s = self.state.lock().unwrap();
        s.running = false;
        s.current_asset_id = None;
        s.elapsed_ms = t0.elapsed().as_millis();
    }
}
