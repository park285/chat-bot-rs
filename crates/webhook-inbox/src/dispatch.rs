use std::time::Duration;

use tokio::sync::watch;
use tokio::time::Instant;

#[derive(Clone, Copy, Default)]
struct Window {
    until: Option<Instant>,
    generation: u64,
}

impl Window {
    fn fresh(self, now: Instant) -> bool {
        self.until.is_some_and(|end| now <= end)
    }
}

pub struct DispatchGate {
    window: watch::Sender<Window>,
    #[cfg(test)]
    pub(super) checked: tokio::sync::Notify,
}

impl Default for DispatchGate {
    fn default() -> Self {
        Self {
            window: watch::Sender::new(Window::default()),
            #[cfg(test)]
            checked: tokio::sync::Notify::new(),
        }
    }
}

impl DispatchGate {
    pub fn is_ready(&self) -> bool {
        self.ready_generation().is_some()
    }

    pub(super) fn ready_generation(&self) -> Option<u64> {
        #[cfg(test)]
        self.checked.notify_one();
        let window = self.window.borrow();
        window.fresh(Instant::now()).then_some(window.generation)
    }

    pub fn update(&self, until: Option<Instant>) -> bool {
        let mut opened = false;
        self.window.send_modify(|window| {
            let now = Instant::now();
            let was_ready = window.fresh(now);
            window.until = until;
            opened = !was_ready && window.fresh(now);
            if opened {
                window.generation = window.generation.wrapping_add(1);
            }
        });
        opened
    }

    #[cfg(test)]
    pub(super) fn waiters(&self) -> usize {
        self.window.receiver_count()
    }

    pub(super) async fn closed(&self, generation: u64) {
        let mut changes = self.window.subscribe();
        let mut window = *changes.borrow_and_update();
        while let Some(end) = window.until {
            if window.generation != generation || Instant::now() > end {
                return;
            }
            tokio::select! {
                _ = changes.changed() => {}
                () = tokio::time::sleep_until(end + Duration::from_nanos(1)) => {}
            }
            window = *changes.borrow_and_update();
        }
    }
}
