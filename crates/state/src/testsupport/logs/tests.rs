use std::thread;

use super::Logs;

fn emit() {
    tracing::info!("callsite_first_hit_on_another_thread");
}

#[test]
fn a_callsite_first_hit_on_an_uncaptured_thread_is_still_captured() {
    let (logs, _guard) = Logs::capture();
    thread::spawn(emit).join().expect("uncaptured thread");
    emit();
    assert_eq!(logs.count("callsite_first_hit_on_another_thread"), 1);
}
