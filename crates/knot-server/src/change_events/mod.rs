//! Change event hook: streams the UUIDs of changed pages to an external
//! WebSocket receiver (spec:
//! `docs/superpowers/specs/2026-11-22-change-event-hook-design.md`).
//!
//! Off unless `KNOT_CHANGE_EVENT_HOOK_URL` is set. Delivery is at most once.

mod coalesce;
mod conn;

use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::Serialize;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

/// How long [`HookTasks::shutdown`] may take in production: well inside the
/// pod's termination grace, after the room drain has used its share.
pub const SHUTDOWN_GRACE: Duration = Duration::from_secs(3);

/// What happened to a page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeKind {
    Content,
    Created,
    Renamed,
    Moved,
    Archived,
    Restored,
    Purged,
}

/// One text frame on the wire.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WireMessage {
    Hello {
        instance_id: Uuid,
        version: &'static str,
    },
    PageChanged {
        doc_id: Uuid,
        workspace_id: Uuid,
        kind: ChangeKind,
        at: DateTime<Utc>,
    },
}

/// One window's events, tagged with the connection they were flushed for.
///
/// `epoch` is the connection generation the coalescer saw when it checked
/// that the hook is connected (`conn::run` numbers its connections from 1;
/// 0 means disconnected). A session sends only batches of its own epoch, so
/// a batch flushed for a connection that dropped meanwhile is never sent on
/// the next one (spec D8: nothing buffered across a reconnect).
#[derive(Debug)]
pub(super) struct Batch {
    pub epoch: u64,
    pub messages: Vec<WireMessage>,
}

/// A lifecycle change as handlers report it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Lifecycle {
    pub workspace_id: Uuid,
    pub doc_id: Uuid,
    pub kind: ChangeKind,
}

/// Configuration of the hook; `spawn` starts it.
#[derive(Clone)]
pub struct Hook {
    pub(crate) url: String,
    pub(crate) token: Option<String>,
    pub(crate) backoff_min: Duration,
    pub(crate) backoff_max: Duration,
    pub(crate) window: Duration,
    pub(crate) ping_interval: Duration,
    pub(crate) connect_timeout: Duration,
    pub(crate) send_timeout: Duration,
    pub(crate) queue_capacity: usize,
}

/// Hides the bearer token, so no `?hook` in a log line or a failed test
/// assertion shows it.
impl std::fmt::Debug for Hook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hook")
            .field("url", &self.url)
            .field("token", &self.token.as_ref().map(|_| "<redacted>"))
            .field("backoff_min", &self.backoff_min)
            .field("backoff_max", &self.backoff_max)
            .field("window", &self.window)
            .field("ping_interval", &self.ping_interval)
            .field("connect_timeout", &self.connect_timeout)
            .field("send_timeout", &self.send_timeout)
            .field("queue_capacity", &self.queue_capacity)
            .finish()
    }
}

impl Hook {
    /// The hook as configured; `None` (feature off) without a URL.
    pub fn from_config(cfg: &knot_config::Config) -> Option<Self> {
        if cfg.change_event_hook_url.is_empty() {
            return None;
        }
        // Validation normalises the URL (scheme case, whitespace); the
        // connector needs the normalised form.
        let url = match url::Url::parse(&cfg.change_event_hook_url) {
            Ok(url) => url,
            Err(e) => {
                tracing::warn!(error = %e, "change event hook: unusable URL, hook disabled");
                return None;
            }
        };
        Some(Self::new(url.as_str()).token(Some(cfg.change_event_hook_token.clone())))
    }

    pub fn new(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            token: None,
            backoff_min: Duration::from_millis(500),
            backoff_max: Duration::from_secs(30),
            window: Duration::from_secs(1),
            ping_interval: Duration::from_secs(30),
            connect_timeout: Duration::from_secs(10),
            send_timeout: Duration::from_secs(10),
            queue_capacity: 4096,
        }
    }
    pub fn token(mut self, token: Option<String>) -> Self {
        self.token = token.filter(|t| !t.is_empty());
        self
    }
    pub fn backoff(mut self, min: Duration, max: Duration) -> Self {
        self.backoff_min = min;
        self.backoff_max = max.max(min);
        self
    }
    pub fn window(mut self, window: Duration) -> Self {
        self.window = window;
        self
    }
    pub fn ping_interval(mut self, every: Duration) -> Self {
        self.ping_interval = every;
        self
    }
    pub fn connect_timeout(mut self, timeout: Duration) -> Self {
        self.connect_timeout = timeout;
        self
    }
    pub fn send_timeout(mut self, timeout: Duration) -> Self {
        self.send_timeout = timeout;
        self
    }
    pub fn queue_capacity(mut self, capacity: usize) -> Self {
        self.queue_capacity = capacity.max(1);
        self
    }

    /// Start the hook's tasks. They run until [`HookTasks::shutdown`], not
    /// until the process's shutdown token: changes persisted while the
    /// server drains are reported too.
    pub fn spawn(self, docs: Arc<dyn knot_storage::DocStore>) -> (ChangeEvents, HookTasks) {
        let shutdown = CancellationToken::new();
        let instance_id = Uuid::new_v4();
        let (lifecycle_tx, lifecycle_rx) = mpsc::channel(self.queue_capacity);
        let (content_tx, content_rx) = mpsc::channel(self.queue_capacity);
        let (batch_tx, batch_rx) = mpsc::channel::<Batch>(16);
        let connected = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let auth = self.token.as_deref().and_then(|t| {
            tokio_tungstenite::tungstenite::http::HeaderValue::from_str(&format!("Bearer {t}"))
                .map_err(|_| {
                    tracing::error!(
                        "change event hook: token is not a valid header value; sending none"
                    )
                })
                .ok()
        });
        let cfg = conn::ConnConfig {
            url: self.url,
            auth,
            instance_id,
            backoff_min: self.backoff_min,
            backoff_max: self.backoff_max,
            ping_interval: self.ping_interval,
            connect_timeout: self.connect_timeout,
            send_timeout: self.send_timeout,
            tls: conn::tls_config(),
        };
        let coalescer = tokio::spawn(coalesce::run(
            lifecycle_rx,
            content_rx,
            batch_tx,
            connected.clone(),
            docs,
            self.window,
            shutdown.clone(),
        ));
        let connection = tokio::spawn(conn::run(cfg, batch_rx, connected, shutdown.clone()));
        (
            ChangeEvents {
                lifecycle_tx,
                content_tx,
                instance_id,
            },
            HookTasks {
                shutdown,
                tasks: vec![coalescer, connection],
            },
        )
    }
}

/// The hook's running tasks; stop them with [`HookTasks::shutdown`].
#[derive(Debug)]
pub struct HookTasks {
    shutdown: CancellationToken,
    tasks: Vec<tokio::task::JoinHandle<()>>,
}

impl HookTasks {
    /// Report what is still pending and say goodbye: the coalescer flushes
    /// its open window, the connection sends what is queued and closes.
    /// Gives up after `grace`; whatever is not sent by then is lost.
    pub async fn shutdown(self, grace: Duration) {
        self.shutdown.cancel();
        let aborts: Vec<_> = self.tasks.iter().map(|t| t.abort_handle()).collect();
        let joined = futures_util::future::join_all(self.tasks);
        if tokio::time::timeout(grace, joined).await.is_err() {
            tracing::warn!(
                ?grace,
                "change event hook: shutdown took too long; giving up"
            );
            for task in aborts {
                task.abort();
            }
        }
    }
}

/// Handle to a running hook. Cheap to clone; emits never block.
#[derive(Debug, Clone)]
pub struct ChangeEvents {
    lifecycle_tx: mpsc::Sender<Lifecycle>,
    content_tx: mpsc::Sender<Uuid>,
    instance_id: Uuid,
}

impl ChangeEvents {
    pub fn emit(&self, workspace_id: Uuid, doc_id: Uuid, kind: ChangeKind) {
        match self.lifecycle_tx.try_send(Lifecycle {
            workspace_id,
            doc_id,
            kind,
        }) {
            Ok(()) => {}
            Err(mpsc::error::TrySendError::Full(_)) => {
                metrics::counter!("knot_change_event_hook_events_dropped_total", "reason" => "queue_full")
                    .increment(1);
            }
            Err(mpsc::error::TrySendError::Closed(_)) => {}
        }
    }
    pub fn emit_many(&self, workspace_id: Uuid, doc_ids: &[Uuid], kind: ChangeKind) {
        for &doc_id in doc_ids {
            self.emit(workspace_id, doc_id, kind);
        }
    }
    /// Sink for `knot_crdt::Rooms::with_local_change_sink`: queues the
    /// content change, or counts it as dropped when the queue is full.
    pub fn content_sink(&self) -> knot_crdt::LocalChangeSink {
        let content_tx = self.content_tx.clone();
        Arc::new(move |doc_id| match content_tx.try_send(doc_id) {
            Ok(()) => {}
            Err(mpsc::error::TrySendError::Full(_)) => {
                metrics::counter!("knot_change_event_hook_events_dropped_total", "reason" => "queue_full")
                    .increment(1);
            }
            Err(mpsc::error::TrySendError::Closed(_)) => {}
        })
    }
    pub fn instance_id(&self) -> Uuid {
        self.instance_id
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Remembers the key of every counter increment.
    #[derive(Default)]
    pub(super) struct Counters(pub std::sync::Mutex<Vec<String>>);

    impl metrics::Recorder for Counters {
        fn describe_counter(
            &self,
            _: metrics::KeyName,
            _: Option<metrics::Unit>,
            _: metrics::SharedString,
        ) {
        }
        fn describe_gauge(
            &self,
            _: metrics::KeyName,
            _: Option<metrics::Unit>,
            _: metrics::SharedString,
        ) {
        }
        fn describe_histogram(
            &self,
            _: metrics::KeyName,
            _: Option<metrics::Unit>,
            _: metrics::SharedString,
        ) {
        }
        fn register_counter(
            &self,
            key: &metrics::Key,
            _: &metrics::Metadata<'_>,
        ) -> metrics::Counter {
            let labels: Vec<String> = key
                .labels()
                .map(|label| format!("{}={}", label.key(), label.value()))
                .collect();
            self.0
                .lock()
                .unwrap()
                .push(format!("{}{{{}}}", key.name(), labels.join(",")));
            metrics::Counter::noop()
        }
        fn register_gauge(&self, _: &metrics::Key, _: &metrics::Metadata<'_>) -> metrics::Gauge {
            metrics::Gauge::noop()
        }
        fn register_histogram(
            &self,
            _: &metrics::Key,
            _: &metrics::Metadata<'_>,
        ) -> metrics::Histogram {
            metrics::Histogram::noop()
        }
    }

    /// A content change dropped on a full queue is counted, like a
    /// lifecycle one: operators rely on the counter to know a reconcile is
    /// due.
    #[test]
    fn a_content_change_dropped_on_a_full_queue_is_counted() {
        let (lifecycle_tx, _lifecycle_rx) = mpsc::channel(1);
        let (content_tx, _content_rx) = mpsc::channel(1);
        let events = ChangeEvents {
            lifecycle_tx,
            content_tx,
            instance_id: Uuid::nil(),
        };
        let sink = events.content_sink();
        let counters = Counters::default();
        metrics::with_local_recorder(&counters, || {
            sink(Uuid::new_v4());
            sink(Uuid::new_v4());
        });
        assert_eq!(
            *counters.0.lock().unwrap(),
            ["knot_change_event_hook_events_dropped_total{reason=queue_full}"]
        );
    }

    #[test]
    fn debug_does_not_show_the_token() {
        let shown = format!("{:?}", Hook::new("ws://x").token(Some("s3cret".into())));
        assert!(!shown.contains("s3cret"), "{shown}");
        assert!(shown.contains("<redacted>"), "{shown}");
        let shown = format!("{:?}", Hook::new("ws://x"));
        assert!(shown.contains("token: None"), "{shown}");
    }

    #[test]
    fn off_without_url() {
        assert!(Hook::from_config(&knot_config::Config::default()).is_none());
    }

    #[test]
    fn on_with_url_and_empty_token_is_no_token() {
        let cfg = knot_config::Config {
            change_event_hook_url: "ws://localhost:9000".into(),
            ..Default::default()
        };
        let hook = Hook::from_config(&cfg).expect("on");
        assert_eq!(hook.url, "ws://localhost:9000/");
        assert_eq!(hook.token, None);
    }

    #[test]
    fn url_is_normalised_like_validation_does() {
        let cfg = knot_config::Config {
            change_event_hook_url: "  WS://localhost:9000/x ".into(),
            ..Default::default()
        };
        let hook = Hook::from_config(&cfg).expect("on");
        assert_eq!(hook.url, "ws://localhost:9000/x");
    }

    #[test]
    fn wire_format_matches_the_spec() {
        let id = Uuid::nil();
        let at = chrono::DateTime::parse_from_rfc3339("2026-11-22T10:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let v = serde_json::to_value(WireMessage::PageChanged {
            doc_id: id,
            workspace_id: id,
            kind: ChangeKind::Purged,
            at,
        })
        .unwrap();
        assert_eq!(v["type"], "page_changed");
        assert_eq!(v["kind"], "purged");
        assert_eq!(v["at"], "2026-11-22T10:00:00Z");
        let v = serde_json::to_value(WireMessage::Hello {
            instance_id: id,
            version: "1.2.3",
        })
        .unwrap();
        assert_eq!(
            v,
            serde_json::json!({"type": "hello", "instance_id": id, "version": "1.2.3"})
        );
    }
}
