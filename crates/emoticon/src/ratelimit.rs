use std::collections::{HashMap, VecDeque};
use std::num::NonZeroUsize;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use chatbot_platform::plaintext::fold_eq_ascii;

pub const DEFAULT_RATE_LIMIT: NonZeroUsize = NonZeroUsize::new(2).expect("two is non-zero");
pub const DEFAULT_RATE_WINDOW: Duration = Duration::from_secs(60);
const MAX_TRACKED_SUBJECTS: usize = 4096;
const FREED_PER_SWEEP: usize = MAX_TRACKED_SUBJECTS / 8;

#[derive(Default)]
struct History {
    subjects: HashMap<String, VecDeque<Instant>>,
    sweep_at: Option<Instant>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Admission {
    Allowed,
    Limited { retry_after: Duration },
}

pub struct RateLimiter {
    limit: NonZeroUsize,
    window: Duration,
    history: Mutex<History>,
}

impl Default for RateLimiter {
    fn default() -> Self {
        Self::new(DEFAULT_RATE_LIMIT, DEFAULT_RATE_WINDOW)
    }
}

impl RateLimiter {
    pub fn new(limit: NonZeroUsize, window: Duration) -> Self {
        Self {
            limit,
            window: if window.is_zero() {
                DEFAULT_RATE_WINDOW
            } else {
                window
            },
            history: Mutex::new(History::default()),
        }
    }

    pub const fn limit(&self) -> usize {
        self.limit.get()
    }

    pub fn admit(&self, room: &str, user: &str, now: Instant) -> Admission {
        let subject = subject(room, user);
        let mut history = self.history.lock().unwrap_or_else(PoisonError::into_inner);
        if !history.subjects.contains_key(&subject)
            && history.subjects.len() >= MAX_TRACKED_SUBJECTS
            && let Some(retry_after) = self.make_room(&mut history, now)
        {
            return Admission::Limited { retry_after };
        }
        let window = self.window;
        let entries = history.subjects.entry(subject).or_default();
        while entries
            .front()
            .is_some_and(|sent| now.saturating_duration_since(*sent) >= window)
        {
            entries.pop_front();
        }
        match entries.front() {
            Some(oldest) if entries.len() >= self.limit.get() => Admission::Limited {
                retry_after: (*oldest + window).saturating_duration_since(now),
            },
            _ => {
                entries.push_back(now);
                Admission::Allowed
            }
        }
    }

    pub fn release(&self, room: &str, user: &str, admitted_at: Instant) {
        let subject = subject(room, user);
        let mut history = self.history.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(entries) = history.subjects.get_mut(&subject) else {
            return;
        };
        if let Some(index) = entries.iter().rposition(|sent| *sent == admitted_at) {
            entries.remove(index);
        }
        if entries.is_empty() {
            history.subjects.remove(&subject);
        }
    }

    fn make_room(&self, history: &mut History, now: Instant) -> Option<Duration> {
        if let Some(sweep_at) = history.sweep_at
            && now < sweep_at
        {
            return Some(sweep_at - now);
        }
        let window = self.window;
        history.subjects.retain(|_, entries| {
            entries
                .back()
                .is_some_and(|latest| now.saturating_duration_since(*latest) < window)
        });
        if history.subjects.len() < MAX_TRACKED_SUBJECTS {
            history.sweep_at = None;
            return None;
        }
        let mut expiries: Vec<Instant> = history
            .subjects
            .values()
            .filter_map(VecDeque::back)
            .map(|latest| *latest + window)
            .collect();
        let (_, sweep_at, _) = expiries.select_nth_unstable(FREED_PER_SWEEP - 1);
        let sweep_at = *sweep_at;
        history.sweep_at = Some(sweep_at);
        Some(sweep_at.saturating_duration_since(now))
    }

    #[cfg(test)]
    pub fn tracked(&self) -> usize {
        self.history
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .subjects
            .len()
    }
}

fn subject(room: &str, user: &str) -> String {
    let user = user.trim();
    if user.is_empty() || fold_eq_ascii(user, "unknown") {
        format!("r:{}", room.trim())
    } else {
        format!("u:{user}")
    }
}
