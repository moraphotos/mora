//! Background cache prewarming: 480px stack-cover thumbnails (newest first) and
//! H.264 video proxies (smallest first), as two independent concurrent pipelines.
//!
//! Workers yield to interactive browsing: while any `/thumb`, `/stream` or
//! `/darkroom/pipeline` request is in flight they wait before taking the next item.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mora_core::{Asset, MoraError, Result};
use serde::{Deserialize, Serialize};
use tokio::sync::Notify;

use crate::media::{self, Gpu};

const YIELD_SLEEP: Duration = Duration::from_millis(150);

/// Counts in-flight interactive requests; held for the duration of a handler.
pub struct InteractiveGuard(Arc<AtomicUsize>);

impl InteractiveGuard {
    pub fn new(counter: &Arc<AtomicUsize>) -> Self {
        counter.fetch_add(1, Ordering::Relaxed);
        Self(counter.clone())
    }
}

impl Drop for InteractiveGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct PrewarmPipelineState {
    pub running: bool,
    pub paused: bool,
    pub total: usize,
    pub completed: usize,
    pub skipped: usize,
    pub failed: usize,
    pub concurrency: usize,
    pub rate_per_sec: f64,
    pub eta_secs: Option<u64>,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PrewarmStatus {
    pub thumbs: PrewarmPipelineState,
    pub videos: PrewarmPipelineState,
}

#[derive(Debug, Default, Deserialize)]
pub struct ThumbsRequest {
    #[serde(default)]
    pub vault_id: Option<String>,
    #[serde(default)]
    pub size: Option<u32>,
    #[serde(default)]
    pub concurrency: Option<usize>,
    #[serde(default)]
    pub force: bool,
}

#[derive(Debug, Default, Deserialize)]
pub struct VideosRequest {
    #[serde(default)]
    pub vault_id: Option<String>,
    #[serde(default)]
    pub concurrency: Option<usize>,
    #[serde(default)]
    pub force: bool,
}

enum Outcome {
    Done,
    Skipped,
    Failed(String),
}

/// One background pipeline: shared queue, `max` workers of which `concurrency` are active.
pub struct Pipeline {
    max: usize,
    state: Mutex<PrewarmPipelineState>,
    queue: Mutex<VecDeque<Asset>>,
    started: Mutex<Option<Instant>>,
    paused: AtomicBool,
    cancel: AtomicBool,
    concurrency: AtomicUsize,
    wake: Notify,
}

impl Pipeline {
    fn new(max: usize, default_concurrency: usize) -> Self {
        Self {
            max,
            state: Mutex::default(),
            queue: Mutex::default(),
            started: Mutex::default(),
            paused: AtomicBool::new(false),
            cancel: AtomicBool::new(false),
            concurrency: AtomicUsize::new(default_concurrency),
            wake: Notify::new(),
        }
    }

    pub fn status(&self) -> PrewarmPipelineState {
        let mut s = self.state.lock().unwrap().clone();
        s.paused = self.paused.load(Ordering::Relaxed);
        s.concurrency = self.concurrency.load(Ordering::Relaxed);
        let secs = self
            .started
            .lock()
            .unwrap()
            .map(|t| t.elapsed().as_secs_f64())
            .unwrap_or(0.0);
        let worked = s.completed + s.failed;
        s.rate_per_sec = if secs > 0.0 {
            worked as f64 / secs
        } else {
            0.0
        };
        let left = s.total.saturating_sub(worked + s.skipped);
        s.eta_secs = (s.running && s.rate_per_sec > 0.0)
            .then(|| (left as f64 / s.rate_per_sec).ceil() as u64);
        s
    }

    fn set_concurrency(&self, n: usize) {
        self.concurrency
            .store(n.clamp(1, self.max), Ordering::Relaxed);
        self.wake.notify_waiters();
    }

    pub fn pause(&self) {
        self.paused.store(true, Ordering::Relaxed);
    }

    pub fn resume(&self) {
        self.paused.store(false, Ordering::Relaxed);
        self.wake.notify_waiters();
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.queue.lock().unwrap().clear();
        self.wake.notify_waiters();
    }

    /// Queue `items` (`cached` ones are counted as skipped) and spawn workers.
    /// While a pass is running only the concurrency changes.
    fn start<F, Fut>(
        self: &Arc<Self>,
        items: Vec<Asset>,
        skipped: usize,
        interactive: Arc<AtomicUsize>,
        work: F,
    ) where
        F: Fn(Asset) -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = Outcome> + Send + 'static,
    {
        {
            let mut s = self.state.lock().unwrap();
            if s.running {
                return;
            }
            *s = PrewarmPipelineState {
                running: !items.is_empty(),
                total: items.len() + skipped,
                skipped,
                ..Default::default()
            };
            *self.started.lock().unwrap() = Some(Instant::now());
            if items.is_empty() {
                return;
            }
        }
        self.cancel.store(false, Ordering::Relaxed);
        self.paused.store(false, Ordering::Relaxed);
        *self.queue.lock().unwrap() = items.into();
        let work = Arc::new(work);
        let this = self.clone();
        tokio::spawn(async move {
            let mut workers = tokio::task::JoinSet::new();
            for idx in 0..this.max {
                let (p, work, interactive) = (this.clone(), work.clone(), interactive.clone());
                workers.spawn(async move { p.worker(idx, interactive, work).await });
            }
            while workers.join_next().await.is_some() {}
            this.state.lock().unwrap().running = false;
        });
    }

    async fn worker<F, Fut>(&self, idx: usize, interactive: Arc<AtomicUsize>, work: Arc<F>)
    where
        F: Fn(Asset) -> Fut,
        Fut: std::future::Future<Output = Outcome>,
    {
        loop {
            if self.cancel.load(Ordering::Relaxed) || self.queue.lock().unwrap().is_empty() {
                break;
            }
            if self.paused.load(Ordering::Relaxed)
                || idx >= self.concurrency.load(Ordering::Relaxed)
            {
                let _ = tokio::time::timeout(Duration::from_secs(1), self.wake.notified()).await;
                continue;
            }
            // Interactive yield: never compete with someone browsing.
            if interactive.load(Ordering::Relaxed) > 0 {
                tokio::time::sleep(YIELD_SLEEP).await;
                continue;
            }
            let Some(asset) = self.queue.lock().unwrap().pop_front() else {
                break;
            };
            let outcome = work(asset).await;
            let mut s = self.state.lock().unwrap();
            match outcome {
                Outcome::Done => s.completed += 1,
                Outcome::Skipped => s.skipped += 1,
                Outcome::Failed(e) => {
                    s.failed += 1;
                    s.last_error = Some(e);
                }
            }
        }
    }
}

/// Held in `AppState`.
pub struct PrewarmManager {
    pub thumbs: Arc<Pipeline>,
    pub videos: Arc<Pipeline>,
    interactive: Arc<AtomicUsize>,
}

impl PrewarmManager {
    pub fn new(interactive: Arc<AtomicUsize>) -> Self {
        Self {
            thumbs: Arc::new(Pipeline::new(24, 8)),
            videos: Arc::new(Pipeline::new(4, 2)),
            interactive,
        }
    }

    pub fn status(&self) -> PrewarmStatus {
        PrewarmStatus {
            thumbs: self.thumbs.status(),
            videos: self.videos.status(),
        }
    }

    pub fn pause(&self) -> PrewarmStatus {
        self.thumbs.pause();
        self.videos.pause();
        self.status()
    }

    pub fn resume(&self) -> PrewarmStatus {
        self.thumbs.resume();
        self.videos.resume();
        self.status()
    }

    pub fn cancel(&self) -> PrewarmStatus {
        self.thumbs.cancel();
        self.videos.cancel();
        self.status()
    }

    fn check_writable(gpu: &Gpu) -> Result<()> {
        if gpu.read_only {
            return Err(MoraError::Forbidden("read-only demo cannot prewarm".into()));
        }
        Ok(())
    }

    /// Stack-cover thumbnails, newest first (GPU node when online, local fast path otherwise).
    pub fn start_thumbs(&self, gpu: &Gpu, req: ThumbsRequest) -> Result<PrewarmPipelineState> {
        Self::check_writable(gpu)?;
        self.thumbs.set_concurrency(req.concurrency.unwrap_or(8));
        if self.thumbs.status().running {
            return Ok(self.thumbs.status());
        }
        let size = req.size.unwrap_or(480).clamp(128, 2400);
        // Already newest first.
        let mut covers = gpu.db.list_timeline_assets(
            req.vault_id.as_deref(),
            false,
            false,
            false,
            false,
            true,
        )?;
        let cached = |a: &Asset| {
            a.stack_role != "recipe"
                && gpu
                    .cache_dir
                    .join("thumbs")
                    .join(format!("{}_{size}.webp", a.id))
                    .exists()
        };
        let total = covers.len();
        if !req.force {
            covers.retain(|a| !cached(a));
        }
        let skipped = total - covers.len();
        let (gpu, force) = (gpu.clone(), req.force);
        self.thumbs
            .start(covers, skipped, self.interactive.clone(), move |asset| {
                let gpu = gpu.clone();
                async move {
                    match media::get_or_render_thumbnail(&gpu, &asset, size, force).await {
                        Ok(o) if o.cache_status == "HIT" => Outcome::Skipped,
                        Ok(_) => Outcome::Done,
                        Err(e) => Outcome::Failed(format!("{}: {e}", asset.id)),
                    }
                }
            });
        Ok(self.thumbs.status())
    }

    /// Web proxies for every active video, smallest file first.
    pub fn start_videos(&self, gpu: &Gpu, req: VideosRequest) -> Result<PrewarmPipelineState> {
        Self::check_writable(gpu)?;
        self.videos.set_concurrency(req.concurrency.unwrap_or(2));
        if self.videos.status().running {
            return Ok(self.videos.status());
        }
        let mut videos: Vec<Asset> = gpu
            .db
            .list_timeline_assets(req.vault_id.as_deref(), false, false, false, false, false)?
            .into_iter()
            .filter(|a| a.media_type == "video" && a.stack_role != "recipe")
            .collect();
        videos.sort_by_key(|a| a.file_size);
        let total = videos.len();
        let cache_dir = gpu.cache_dir.clone();
        let cached = |a: &Asset| {
            std::fs::metadata(media::cached_video_proxy_path(&cache_dir, &a.id))
                .is_ok_and(|m| m.len() > 1024)
        };
        if !req.force {
            videos.retain(|a| !cached(a));
        }
        let skipped = total - videos.len();
        let (gpu, force) = (gpu.clone(), req.force);
        self.videos
            .start(videos, skipped, self.interactive.clone(), move |asset| {
                let gpu = gpu.clone();
                async move {
                    if force {
                        let _ = tokio::fs::remove_file(media::cached_video_proxy_path(
                            &gpu.cache_dir,
                            &asset.id,
                        ))
                        .await;
                    }
                    match media::get_or_transcode_video_proxy(&gpu, &asset).await {
                        Ok(_) => Outcome::Done,
                        Err(e) => Outcome::Failed(format!("{}: {e}", asset.id)),
                    }
                }
            });
        Ok(self.videos.status())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interactive_guard_counts() {
        let c = Arc::new(AtomicUsize::new(0));
        {
            let _a = InteractiveGuard::new(&c);
            let _b = InteractiveGuard::new(&c);
            assert_eq!(c.load(Ordering::Relaxed), 2);
        }
        assert_eq!(c.load(Ordering::Relaxed), 0);
    }

    fn assets(prefix: &str, n: usize) -> Vec<Asset> {
        let db = mora_core::MoraDb::open_in_memory().unwrap();
        let u = db.create_user("t@example.com", "T").unwrap();
        let v = db
            .create_vault("V", mora_core::VaultKind::Shared, &u.id, None, false)
            .unwrap();
        (0..n)
            .map(|i| {
                db.insert_asset(
                    &v.id,
                    &u.id,
                    &format!("{prefix}{i}.jpg"),
                    "image/jpeg",
                    None,
                    None,
                    None,
                    None,
                )
                .unwrap()
            })
            .collect()
    }

    #[tokio::test]
    async fn pipeline_concurrency_pause_resume_cancel_and_yield() {
        let interactive = Arc::new(AtomicUsize::new(0));
        let p = Arc::new(Pipeline::new(4, 2));
        let in_flight = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let items = assets("a", 12);
        let (f, pk) = (in_flight.clone(), peak.clone());
        // Hold an interactive request: nothing may start.
        let guard = InteractiveGuard::new(&interactive);
        p.start(items, 3, interactive.clone(), move |_a| {
            let (f, pk) = (f.clone(), pk.clone());
            async move {
                let now = f.fetch_add(1, Ordering::SeqCst) + 1;
                pk.fetch_max(now, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(30)).await;
                f.fetch_sub(1, Ordering::SeqCst);
                Outcome::Done
            }
        });
        tokio::time::sleep(Duration::from_millis(200)).await;
        let s = p.status();
        assert!(s.running);
        assert_eq!((s.total, s.skipped, s.completed), (15, 3, 0));
        drop(guard);

        p.pause();
        tokio::time::sleep(Duration::from_millis(100)).await;
        let paused_at = p.status().completed;
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert_eq!(
            p.status().completed,
            paused_at,
            "paused pipeline must not progress"
        );
        assert!(p.status().paused);
        p.resume();

        for _ in 0..100 {
            if !p.status().running {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let s = p.status();
        assert!(!s.running);
        assert_eq!(s.completed, 12);
        assert!(
            peak.load(Ordering::SeqCst) <= 2,
            "concurrency limit respected"
        );

        // Cancel drains the queue.
        let slow = assets("b", 50);
        p.start(slow, 0, interactive, |_a| async {
            tokio::time::sleep(Duration::from_millis(20)).await;
            Outcome::Done
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        p.cancel();
        tokio::time::sleep(Duration::from_millis(100)).await;
        let s = p.status();
        assert!(!s.running);
        assert!(s.completed < 50);
    }
}
