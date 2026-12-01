use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use tokio::sync::{mpsc, Semaphore};
use tokio::task::JoinHandle;

use crate::config::AppConfig;
use crate::domain::{Download, DownloadId, DownloadState};
use crate::engine::downloader::{
    run_download_with_options, DownloadControl, DownloadEvent, MultiConnectionOptions,
};
use crate::engine::http_client::build_http_client;
use crate::engine::retry::RetryPolicy;

struct TaskHandle {
    control: DownloadControl,
    _join_handle: JoinHandle<()>,
}

/// Schedules and bounds concurrent HTTP downloads using a Tokio semaphore.
pub struct DownloadScheduler {
    semaphore: Mutex<Arc<Semaphore>>,
    max_concurrent: AtomicUsize,
    active_tasks: Arc<Mutex<HashMap<DownloadId, TaskHandle>>>,
    client: Mutex<reqwest::Client>,
    retry_policy: Mutex<RetryPolicy>,
    multi_options: Mutex<MultiConnectionOptions>,
    event_tx: mpsc::Sender<DownloadEvent>,
}

impl DownloadScheduler {
    /// Creates a new `DownloadScheduler` with at least 1 concurrent download permit.
    pub fn new(
        max_concurrent_downloads: usize,
        client: reqwest::Client,
        retry_policy: RetryPolicy,
        event_tx: mpsc::Sender<DownloadEvent>,
    ) -> Self {
        let limit = max_concurrent_downloads.max(1);
        Self {
            semaphore: Mutex::new(Arc::new(Semaphore::new(limit))),
            max_concurrent: AtomicUsize::new(limit),
            active_tasks: Arc::new(Mutex::new(HashMap::new())),
            client: Mutex::new(client),
            retry_policy: Mutex::new(retry_policy),
            multi_options: Mutex::new(MultiConnectionOptions::default()),
            event_tx,
        }
    }

    /// Updates scheduler settings live for subsequently enqueued downloads.
    pub fn update_settings(&self, config: &AppConfig) {
        if config.max_concurrent_downloads.max(1) != self.max_concurrent() {
            self.update_max_concurrent(config.max_concurrent_downloads);
        }
        *self.retry_policy.lock().unwrap_or_else(|p| p.into_inner()) =
            RetryPolicy::new(config.max_retries, config.retry_backoff_ms);
        *self.multi_options.lock().unwrap_or_else(|p| p.into_inner()) = MultiConnectionOptions {
            enabled: config.multi_connection_enabled,
            connections: config.connections_per_download,
        };
        if let Ok(new_client) = build_http_client(config.connect_timeout_secs) {
            *self.client.lock().unwrap_or_else(|p| p.into_inner()) = new_client;
        }
    }

    /// Enqueues a download for execution. Returns `false` if a task with the same ID is already active.
    pub fn enqueue(&self, download: Download) -> bool {
        let id = download.id.clone();
        let mut tasks = self
            .active_tasks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        if tasks.contains_key(&id) {
            return false;
        }

        let control = DownloadControl::new();
        let sem = self
            .semaphore
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();

        let client = self
            .client
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        let retry_policy = *self
            .retry_policy
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let multi_options = *self
            .multi_options
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let event_tx = self.event_tx.clone();
        let active_tasks_ref = Arc::clone(&self.active_tasks);
        let task_control = control.clone();
        let task_id = id.clone();

        let join_handle = tokio::spawn(async move {
            let permit = tokio::select! {
                biased;
                _ = task_control.cancel_token.cancelled() => {
                    let state = if task_control.is_paused() {
                        DownloadState::Paused
                    } else {
                        let _ = tokio::fs::remove_file(download.part_file_path()).await;
                        DownloadState::Cancelled
                    };
                    let _ = event_tx
                        .send(DownloadEvent::StateChanged {
                            id: task_id.clone(),
                            state,
                            error: None,
                        })
                        .await;
                    remove_task(&active_tasks_ref, &task_id);
                    return;
                }
                res = sem.acquire_owned() => {
                    match res {
                        Ok(p) => p,
                        Err(_) => {
                            remove_task(&active_tasks_ref, &task_id);
                            return;
                        }
                    }
                }
            };

            run_download_with_options(
                download,
                client,
                retry_policy,
                multi_options,
                task_control,
                event_tx,
            )
            .await;
            drop(permit);
            remove_task(&active_tasks_ref, &task_id);
        });

        tasks.insert(
            id,
            TaskHandle {
                control,
                _join_handle: join_handle,
            },
        );
        true
    }

    /// Requests a graceful pause for an active or queued download.
    pub fn pause(&self, id: &DownloadId) -> bool {
        let tasks = self
            .active_tasks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(handle) = tasks.get(id) {
            handle.control.request_pause();
            true
        } else {
            false
        }
    }

    /// Requests cancellation for an active or queued download.
    pub fn cancel(&self, id: &DownloadId) -> bool {
        let tasks = self
            .active_tasks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(handle) = tasks.get(id) {
            handle.control.request_cancel();
            true
        } else {
            false
        }
    }

    /// Updates the maximum concurrent downloads limit for subsequently enqueued tasks.
    pub fn update_max_concurrent(&self, new_max: usize) {
        let limit = new_max.max(1);
        self.max_concurrent.store(limit, Ordering::SeqCst);
        let mut sem_guard = self
            .semaphore
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *sem_guard = Arc::new(Semaphore::new(limit));
    }

    /// Returns the configured maximum concurrent downloads.
    pub fn max_concurrent(&self) -> usize {
        self.max_concurrent.load(Ordering::SeqCst)
    }

    /// Returns the number of currently tracked tasks (queued for permit or running).
    pub fn active_count(&self) -> usize {
        self.active_tasks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len()
    }

    /// Returns `true` if `id` is currently tracked by the scheduler.
    pub fn is_active(&self, id: &DownloadId) -> bool {
        self.active_tasks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .contains_key(id)
    }
}

fn remove_task(active_tasks: &Arc<Mutex<HashMap<DownloadId, TaskHandle>>>, id: &DownloadId) {
    let mut tasks = active_tasks
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    tasks.remove(id);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::http_client::build_http_client;
    use chrono::Utc;
    use std::path::Path;
    use tempfile::tempdir;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn make_download(url_str: &str, dir: &Path, name: &str) -> Download {
        let now = Utc::now();
        Download {
            id: DownloadId::new(),
            url: url::Url::parse(url_str).unwrap(),
            file_name: name.to_string(),
            file_name_custom: false,
            destination: dir.to_path_buf(),
            total_bytes: None,
            downloaded_bytes: 0,
            state: DownloadState::Queued,
            etag: None,
            last_modified: None,
            error_message: None,
            created_at: now,
            updated_at: now,
        }
    }

    #[tokio::test]
    async fn scheduler_enqueues_and_completes_download() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        tokio::spawn(async move {
            if let Ok((mut socket, _)) = listener.accept().await {
                let mut buf = [0u8; 1024];
                let _ = socket.read(&mut buf).await;
                let resp = "HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello";
                let _ = socket.write_all(resp.as_bytes()).await;
            }
        });

        let dir = tempdir().unwrap();
        let dl = make_download(&format!("http://{addr}/hello.txt"), dir.path(), "hello.txt");
        let id = dl.id.clone();

        let (tx, mut rx) = mpsc::channel(32);
        let scheduler =
            DownloadScheduler::new(2, build_http_client(5).unwrap(), RetryPolicy::default(), tx);

        assert!(scheduler.enqueue(dl.clone()));
        assert!(!scheduler.enqueue(dl.clone())); // duplicate enqueue rejected

        let mut completed = false;
        while let Some(ev) = rx.recv().await {
            if let DownloadEvent::StateChanged {
                id: ev_id,
                state: DownloadState::Completed,
                ..
            } = ev
            {
                assert_eq!(ev_id, id);
                completed = true;
                break;
            }
        }
        assert!(completed);
        assert_eq!(tokio::fs::read(dl.file_path()).await.unwrap(), b"hello");

        // Give spawned task a moment to clean up active_tasks map.
        tokio::task::yield_now().await;
    }

    #[tokio::test]
    async fn scheduler_update_max_concurrent_clamps_minimum_to_one() {
        let (tx, _rx) = mpsc::channel(8);
        let scheduler =
            DownloadScheduler::new(0, build_http_client(5).unwrap(), RetryPolicy::default(), tx);
        assert_eq!(scheduler.max_concurrent(), 1);

        scheduler.update_max_concurrent(5);
        assert_eq!(scheduler.max_concurrent(), 5);

        scheduler.update_max_concurrent(0);
        assert_eq!(scheduler.max_concurrent(), 1);
    }

    #[tokio::test]
    async fn scheduler_pause_and_cancel_unknown_returns_false() {
        let (tx, _rx) = mpsc::channel(8);
        let scheduler =
            DownloadScheduler::new(2, build_http_client(5).unwrap(), RetryPolicy::default(), tx);
        let unknown = DownloadId::new();
        assert!(!scheduler.pause(&unknown));
        assert!(!scheduler.cancel(&unknown));
    }
}
