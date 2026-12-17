use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::time::{Instant, sleep};
use tokio_util::sync::CancellationToken;

use crate::observability::{Metrics, Moment, Scrape};
use crate::valkey::{InfoSource, SAMPLE_INTERVAL, SAMPLE_TIMEOUT, run_sampler};

const INFO: &str = "# Memory\nused_memory:1\nused_memory_rss:2\nmaxmemory:3\nmaxmemory_policy:noeviction\n# Stats\nevicted_keys:4\n# Persistence\naof_enabled:0\n# Errorstats\n";

enum Reply {
    Info(&'static str),
    Fail,
    Hang,
}

struct Fake {
    calls: AtomicUsize,
    replies: Mutex<VecDeque<Reply>>,
}

impl Fake {
    fn new(replies: impl IntoIterator<Item = Reply>) -> Arc<Self> {
        Arc::new(Self {
            calls: AtomicUsize::new(0),
            replies: Mutex::new(replies.into_iter().collect()),
        })
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl InfoSource for Fake {
    type Error = std::io::Error;

    fn endpoint(&self) -> &'static str {
        "127.0.0.1:6379"
    }

    async fn info(&self) -> Result<String, std::io::Error> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let reply = self
            .replies
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop_front()
            .unwrap_or(Reply::Hang);
        match reply {
            Reply::Info(info) => Ok(info.to_owned()),
            Reply::Fail => Err(std::io::Error::from(std::io::ErrorKind::ConnectionReset)),
            Reply::Hang => std::future::pending().await,
        }
    }
}

fn success(metrics: &Metrics) -> Option<String> {
    let scrape = Scrape {
        signatures: iris_client::webhook::SignatureVersionDiagnostics::default(),
        inbox: None,
        workers: None,
        at: Moment::now(),
    };
    let text = String::from_utf8(metrics.render(&scrape)).expect("UTF-8");
    let value = |name: &str| {
        text.lines()
            .find_map(|line| line.strip_prefix(name))
            .map(str::to_owned)
    };
    let last = value("chat_bot_valkey_observation_last_success_timestamp_seconds ")?;
    value("chat_bot_valkey_observation_success ").map(|status| format!("{status}/{}", last != "0"))
}

fn start(
    source: &Arc<Fake>,
    metrics: &Arc<Metrics>,
) -> (CancellationToken, tokio::task::JoinHandle<()>) {
    let cancel = CancellationToken::new();
    let task = tokio::spawn({
        let (source, metrics, cancel) = (Arc::clone(source), Arc::clone(metrics), cancel.clone());
        async move { run_sampler(&*source, &metrics, &cancel).await }
    });
    (cancel, task)
}

async fn settle() {
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
}

#[tokio::test(start_paused = true)]
async fn samples_immediately_then_on_the_interval() {
    let source = Fake::new([Reply::Info(INFO), Reply::Fail, Reply::Info(INFO)]);
    let metrics = Arc::new(Metrics::default());
    let (cancel, task) = start(&source, &metrics);
    settle().await;
    assert_eq!(source.calls(), 1);
    assert_eq!(success(&metrics).as_deref(), Some("1/true"));
    sleep(Duration::from_millis(14_999)).await;
    settle().await;
    assert_eq!(source.calls(), 1);
    sleep(Duration::from_millis(1)).await;
    settle().await;
    assert_eq!(source.calls(), 2);
    assert_eq!(success(&metrics).as_deref(), Some("0/true"));
    sleep(SAMPLE_INTERVAL).await;
    settle().await;
    assert_eq!(success(&metrics).as_deref(), Some("1/true"));
    cancel.cancel();
    task.await.expect("sampler joins");
    assert_eq!(success(&metrics).as_deref(), Some("0/true"));
}

#[tokio::test(start_paused = true)]
async fn hanging_sample_times_out_and_marks_unavailable() {
    let source = Fake::new([Reply::Info(INFO)]);
    let metrics = Arc::new(Metrics::default());
    let (cancel, task) = start(&source, &metrics);
    settle().await;
    sleep(SAMPLE_INTERVAL).await;
    settle().await;
    assert_eq!(source.calls(), 2);
    assert_eq!(success(&metrics).as_deref(), Some("1/true"));
    sleep(SAMPLE_TIMEOUT).await;
    settle().await;
    assert_eq!(success(&metrics).as_deref(), Some("0/true"));
    cancel.cancel();
    task.await.expect("sampler joins");
}

#[tokio::test(start_paused = true)]
async fn cancellation_interrupts_a_hanging_sample_promptly() {
    let source = Fake::new([Reply::Hang]);
    let metrics = Arc::new(Metrics::default());
    let (cancel, task) = start(&source, &metrics);
    settle().await;
    let started = Instant::now();
    cancel.cancel();
    task.await.expect("sampler joins");
    assert_eq!(started.elapsed(), Duration::ZERO);
    assert_eq!(source.calls(), 1);
    assert_eq!(success(&metrics).as_deref(), Some("0/false"));
}

#[tokio::test(start_paused = true)]
async fn malformed_info_marks_unavailable() {
    let source = Fake::new([Reply::Info("# Memory\nused_memory:x\n")]);
    let metrics = Arc::new(Metrics::default());
    let (cancel, task) = start(&source, &metrics);
    settle().await;
    assert_eq!(success(&metrics).as_deref(), Some("0/false"));
    cancel.cancel();
    task.await.expect("sampler joins");
}
