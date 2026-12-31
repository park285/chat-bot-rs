use std::assert_matches;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{Notify, mpsc};
use tokio::time::{Instant, timeout};

use super::{QUEUE_FULL, QueueFullNotices, Released, Transport, Windows, bodies, meta, replies};

#[derive(Debug, PartialEq, Eq)]
enum Event {
    Started,
    Applied(Released),
    Replied,
    Released(Released),
}

#[derive(Default)]
struct Gates {
    apply: Notify,
    reply: Notify,
    release: Notify,
}

#[derive(Clone)]
struct DelayedWindow {
    gates: Arc<Gates>,
    events: mpsc::UnboundedSender<Event>,
    granted: bool,
}

impl Windows for DelayedWindow {
    type Error = std::io::Error;

    async fn reserve(&self, key: &str, token: &str, ttl: Duration) -> Result<bool, Self::Error> {
        assert_eq!(ttl, Duration::from_mins(1));
        self.events.send(Event::Started).expect("started");
        self.gates.apply.notified().await;
        if self.granted {
            self.events
                .send(Event::Applied(Released {
                    key: key.to_owned(),
                    token: token.to_owned(),
                }))
                .expect("applied");
        }
        self.gates.reply.notified().await;
        self.events.send(Event::Replied).expect("replied");
        Ok(self.granted)
    }

    async fn release(&self, key: &str, token: &str) -> Result<(), Self::Error> {
        self.events
            .send(Event::Released(Released {
                key: key.to_owned(),
                token: token.to_owned(),
            }))
            .expect("released");
        self.gates.release.notified().await;
        Ok(())
    }
}

#[tokio::test(start_paused = true)]
async fn a_successful_notice_keeps_its_window_and_a_refusal_neither_sends_nor_releases() {
    for granted in [true, false] {
        let gates = Arc::new(Gates::default());
        gates.apply.notify_one();
        gates.reply.notify_one();
        let (events, mut rx) = mpsc::unbounded_channel();
        let notices = QueueFullNotices::new(DelayedWindow {
            gates,
            events,
            granted,
        });
        let replies = replies(Transport::default());
        notices.notify(&replies, &meta(), QUEUE_FULL).await;
        drop(notices);
        assert_eq!(bodies(&replies).len(), usize::from(granted));
        assert_eq!(rx.recv().await, Some(Event::Started));
        if granted {
            assert_matches!(rx.recv().await, Some(Event::Applied(_)));
        }
        assert_eq!(rx.recv().await, Some(Event::Replied));
        assert_eq!(rx.recv().await, None);
    }
}

#[tokio::test(start_paused = true)]
async fn cancellation_before_or_after_set_waits_for_reply_then_releases_only_its_token() {
    for before_apply in [true, false] {
        timeout(Duration::from_secs(2), cancel_reserve(before_apply))
            .await
            .expect("reservation and cleanup must complete");
    }
}

async fn while_reserving(
    notify: impl Future<Output = ()>,
    events: &mut mpsc::UnboundedReceiver<Event>,
) -> Event {
    tokio::select! {
        () = notify => panic!("notice completed before the SET reply"),
        event = events.recv() => event.expect("reservation event"),
    }
}

async fn cancel_reserve(before_apply: bool) {
    let gates = Arc::new(Gates::default());
    let (events, mut rx) = mpsc::unbounded_channel();
    let notices = QueueFullNotices::new(DelayedWindow {
        gates: Arc::clone(&gates),
        events,
        granted: true,
    });
    let replies = replies(Transport::default());
    let context = meta();
    let mut notify = Box::pin(notices.notify(&replies, &context, QUEUE_FULL));
    assert_eq!(while_reserving(&mut notify, &mut rx).await, Event::Started);
    let applied = if before_apply {
        drop(notify);
        gates.apply.notify_one();
        rx.recv().await.expect("SET after cancellation")
    } else {
        gates.apply.notify_one();
        let applied = while_reserving(&mut notify, &mut rx).await;
        drop(notify);
        applied
    };
    let Event::Applied(owner) = applied else {
        panic!("expected SET before release, got {applied:?}");
    };
    assert_eq!(
        owner.key,
        "chatbot:queue-full-notice:{505}:bot.errors.command_queue_full"
    );
    assert_eq!(owner.token.len(), 32);
    drain_canceled_reservation(notices, &gates, rx, owner).await;
    assert_eq!(bodies(&replies), Vec::<String>::new());
}

async fn drain_canceled_reservation(
    notices: QueueFullNotices<DelayedWindow>,
    gates: &Gates,
    mut rx: mpsc::UnboundedReceiver<Event>,
    owner: Released,
) {
    let soon = || Instant::now() + Duration::from_millis(10);
    notices
        .close(soon())
        .await
        .expect_err("SET reply outstanding");
    gates.reply.notify_one();
    assert_eq!(rx.recv().await, Some(Event::Replied));
    assert_eq!(rx.recv().await, Some(Event::Released(owner)));
    notices
        .close(soon())
        .await
        .expect_err("DELIFEQ outstanding");
    gates.release.notify_one();
    notices.close(soon()).await.expect("cleanup finished");
    drop(notices);
    assert_eq!(rx.recv().await, None);
}
