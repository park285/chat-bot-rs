use iris_client::webhook::SignatureVersionDiagnostics;

use super::render;
use crate::observability::process::{
    clk_tck, clock_ticks_per_second, collect, cpu_seconds, resident_bytes,
};
use crate::observability::{Metrics, Moment, Scrape};

fn auxv(entries: &[(usize, usize)]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(entries.len() * size_of::<usize>() * 2);
    for (key, value) in entries {
        bytes.extend_from_slice(&key.to_ne_bytes());
        bytes.extend_from_slice(&value.to_ne_bytes());
    }
    bytes
}

#[test]
fn resident_memory_reads_vmrss_in_kibibytes() {
    let status = "Name:\tchat-bot\nVmPeak:\t  9000 kB\nVmRSS:\t   1536 kB\nThreads:\t4\n";
    assert_eq!(resident_bytes(status), Some(1536 * 1024));
    assert_eq!(resident_bytes("VmRSS:\t12 MB\n"), None);
    assert_eq!(resident_bytes("VmRSS:\n"), None);
    assert_eq!(resident_bytes("VmHWM:\t1 kB\n"), None);
    assert_eq!(resident_bytes(&format!("VmRSS:\t{} kB\n", u64::MAX)), None);
}

#[test]
fn clock_ticks_parser_reads_at_clktck_before_terminator() {
    assert_eq!(
        clock_ticks_per_second(&auxv(&[(6, 4096), (17, 250), (0, 0)])),
        Some(250.0)
    );
    assert_eq!(
        clock_ticks_per_second(&auxv(&[(17, 1000), (0, 0)])),
        Some(1000.0)
    );
    assert_eq!(
        clock_ticks_per_second(&auxv(&[(6, 4096), (0, 0), (17, 250)])),
        None
    );
    assert_eq!(clock_ticks_per_second(&auxv(&[(17, 0), (0, 0)])), None);
    assert_eq!(clock_ticks_per_second(&[17, 0, 0]), None);
    let live = clk_tck();
    assert!(live.is_finite() && live > 0.0, "{live}");
}

#[test]
fn cpu_seconds_sum_user_and_system_ticks_after_the_command_name() {
    let stat = "4242 (chat bot) (x)) S 1 2 3 4 5 6 7 8 9 10 250 150 0 0 20 0 4 0 77";
    assert_eq!(cpu_seconds(stat, 100.0), Some(4.0));
    let ticks = |user: u64| format!("1 (a) S 1 2 3 4 5 6 7 8 9 10 {user} 0");
    assert_eq!(
        cpu_seconds(&ticks(401), 100.0)
            .map(crate::numeric::format_g)
            .as_deref(),
        Some("4.01")
    );
    assert_eq!(
        cpu_seconds(&ticks(7), 100.0)
            .map(crate::numeric::format_g)
            .as_deref(),
        Some("0.07")
    );
    assert_eq!(
        cpu_seconds(&ticks(1 << 53), 100.0)
            .map(crate::numeric::format_g)
            .as_deref(),
        Some("9.007199254740992e+13")
    );
    assert_eq!(cpu_seconds("4242 chat S 1 2", 100.0), None);
    assert_eq!(
        cpu_seconds("4242 (a) S 1 2 3 4 5 6 7 8 9 10 x 1", 100.0),
        None
    );
    assert_eq!(
        cpu_seconds(
            &format!("1 (a) S 1 2 3 4 5 6 7 8 9 10 {} 1", u64::MAX),
            100.0
        ),
        None
    );
}

#[test]
fn cpu_seconds_scales_with_clock_ticks_and_rejects_invalid_rates() {
    let stat = "4242 (chat bot) (x)) S 1 2 3 4 5 6 7 8 9 10 250 150 0 0 20 0 4 0 77";
    assert_eq!(cpu_seconds(stat, 250.0), Some(1.6));
    assert_eq!(cpu_seconds(stat, 1000.0), Some(0.4));
    for invalid in [0.0, -100.0, f64::NAN, f64::INFINITY] {
        assert_eq!(cpu_seconds(stat, invalid), None);
    }
}

#[test]
fn live_process_reports_resident_memory_and_cpu_time() {
    let text = render(&Metrics::default());
    let value = |name: &str| {
        text.lines()
            .find_map(|line| line.strip_prefix(name))
            .and_then(|rest| rest.trim().parse::<f64>().ok())
    };
    assert!(
        value("process_resident_memory_bytes ").is_some_and(|rss| rss > 0.0),
        "{text}"
    );
    assert!(
        value("process_cpu_seconds_total ").is_some_and(|cpu| cpu >= 0.0),
        "{text}"
    );
    assert!(text.ends_with('\n'));
}

#[tokio::test]
async fn async_render_collects_process_metrics_off_the_async_thread() {
    let snapshot = collect().await;
    assert!(
        snapshot.resident_bytes.is_some_and(|rss| rss > 0),
        "{snapshot:?}"
    );
    assert!(
        snapshot.cpu_seconds.is_some_and(|cpu| cpu >= 0.0),
        "{snapshot:?}"
    );
    let metrics = Metrics::default();
    let scrape = Scrape {
        signatures: SignatureVersionDiagnostics::default(),
        inbox: None,
        workers: None,
        at: Moment::now(),
    };
    let text = String::from_utf8(metrics.render_async(&scrape).await).expect("UTF-8");
    assert!(text.contains("process_resident_memory_bytes "), "{text}");
    assert!(text.contains("process_cpu_seconds_total "), "{text}");
    assert!(text.ends_with('\n'));
}
