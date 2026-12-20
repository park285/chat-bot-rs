mod attempts;
mod emoticon;
mod exposition;
mod golden;
mod process;
mod signals;
mod valkey;

use iris_client::webhook::SignatureVersionDiagnostics;

use super::{Metrics, Moment, Scrape};

fn render_at(metrics: &Metrics, at: Moment) -> String {
    let scrape = Scrape {
        signatures: SignatureVersionDiagnostics::default(),
        inbox: None,
        workers: None,
        at,
    };
    String::from_utf8(metrics.render(&scrape)).expect("exposition is UTF-8")
}

fn render(metrics: &Metrics) -> String {
    render_at(metrics, Moment::now())
}

fn has_line(text: &str, line: &str) -> bool {
    text.lines().any(|candidate| candidate == line)
}

fn assert_lines(text: &str, lines: &[&str]) {
    for line in lines {
        assert!(has_line(text, line), "missing {line:?} in:\n{text}");
    }
}
