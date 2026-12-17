use chatbot_platform::errorchain::Chain;

use super::super::{CommentPicker, Report, Reporter, StationTemp};
use super::{client, http_response, respond_once};

const LAST_UPDATE: &str = "2026-03-19 04:00:00";

fn station(name: &str, temp: f64, last_update: &str) -> StationTemp {
    StationTemp {
        name: name.to_owned(),
        temp,
        last_update: last_update.to_owned(),
    }
}

fn four_stations() -> Report {
    Report {
        stations: vec![
            station("선유", 9.6, LAST_UPDATE),
            station("안양천", 10.8, LAST_UPDATE),
            station("중랑천", 10.7, LAST_UPDATE),
            station("탄천", 11.6, LAST_UPDATE),
        ],
    }
}

#[test]
fn formats_the_report() {
    let single = Report {
        stations: vec![station("탄천", 14.9, "20260319 19:00")],
    };
    assert_eq!(
        [
            four_stations().format(Some("심장이 멈추기 딱 좋은 온도입니다")),
            single.format(Some("뛰어들기 딱 좋은 온도입니다")),
            single.format(Some("")),
            Report::default().format(None),
        ],
        [
            "[한강 수온]\n선유 9.6°C / 안양천 10.8°C\n중랑천 10.7°C / 탄천 11.6°C\n(04:00 기준)\n\n\"심장이 멈추기 딱 좋은 온도입니다\"",
            "[한강 수온]\n탄천 14.9°C\n(19:00 기준)\n\n\"뛰어들기 딱 좋은 온도입니다\"",
            "[한강 수온]\n탄천 14.9°C\n(19:00 기준)",
            "[한강 수온]\n",
        ]
    );
}

#[test]
fn time_label_takes_five_bytes_of_the_last_field() {
    let label = |last_update: &str| {
        Report {
            stations: vec![station("탄천", -0.04, last_update)],
        }
        .format(None)
    };
    assert_eq!(
        ["2026 오전4시", "  ", "12:3", "a b 01:02:03"].map(label),
        [
            "[한강 수온]\n탄천 -0.0°C\n(오\u{fffd}\u{fffd} 기준)",
            "[한강 수온]\n탄천 -0.0°C",
            "[한강 수온]\n탄천 -0.0°C",
            "[한강 수온]\n탄천 -0.0°C\n(01:02 기준)",
        ]
    );
}

#[test]
fn averages_station_temperatures() {
    assert!(Report::default().average_temp().abs() < f64::EPSILON);
    assert!((four_stations().average_temp() - 10.675).abs() < 1e-9);
}

#[tokio::test]
async fn reporter_formats_fetched_report_and_wraps_errors() {
    let comments = CommentPicker::from_yaml("common:\n  - \"심장이 멈추기 딱 좋은 온도입니다\"\n")
        .unwrap_or_else(|error| panic!("{error}"));
    let ok = respond_once("/", http_response("200 OK", super::PRIMARY.as_bytes())).await;
    let report = Reporter::new(client(&ok.url), Some(comments))
        .report()
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(
        report,
        "[한강 수온]\n선유 9.6°C / 노량진 10.1°C\n안양천 10.8°C / 미상 8.1°C\n(04:00 기준)\n\n\"심장이 멈추기 딱 좋은 온도입니다\""
    );
    let failing = respond_once("/", http_response("503 Service Unavailable", b"")).await;
    let error = Reporter::new(client(&failing.url), None)
        .report()
        .await
        .err()
        .map_or_default(|error| Chain(&error).to_string());
    assert_eq!(
        error,
        "fetch hangang report: fetch hangang temperature: unexpected status 503 Service Unavailable"
    );
}
