use std::sync::Barrier;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use crate::windows::{Reservation, Windows};

const MINUTE: Duration = Duration::from_mins(1);

fn held(windows: &Windows, room: &str, subject: &str) -> bool {
    windows
        .reserve(room, subject, MINUTE)
        .map(Reservation::keep)
        .is_none()
}

#[tokio::test(start_paused = true)]
async fn a_kept_window_blocks_only_its_own_room_and_subject_until_it_expires() {
    let windows = Windows::default();
    assert!(!held(&windows, "room", "user"));
    assert!(held(&windows, "room", "user"));
    assert!(!held(&windows, "room", "other-user"));
    assert!(!held(&windows, "other-room", "user"));
    tokio::time::advance(MINUTE.saturating_sub(Duration::from_millis(1))).await;
    assert!(held(&windows, "room", "user"));
    tokio::time::advance(Duration::from_millis(1)).await;
    assert!(!held(&windows, "room", "user"));
}

#[tokio::test(start_paused = true)]
async fn a_dropped_reservation_frees_only_its_own_window() {
    let windows = Windows::default();
    drop(windows.reserve("room", "user", MINUTE));
    let stale = windows
        .reserve("room", "user", MINUTE)
        .expect("the dropped reservation must free the window");
    tokio::time::advance(MINUTE).await;
    assert!(!held(&windows, "room", "user"));
    drop(stale);
    assert!(held(&windows, "room", "user"));
}

#[test]
fn concurrent_reservations_grant_exactly_one_window() {
    const CALLERS: usize = 16;
    let windows = Windows::default();
    let start = Barrier::new(CALLERS);
    let granted = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..CALLERS {
            scope.spawn(|| {
                start.wait();
                if !held(&windows, "room", "user") {
                    granted.fetch_add(1, Ordering::SeqCst);
                }
            });
        }
    });
    assert_eq!(granted.into_inner(), 1);
}
