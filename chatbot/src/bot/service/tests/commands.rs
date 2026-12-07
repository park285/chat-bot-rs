use std::future::{Future, ready};

use crate::bot::irisreply::client_request_id;
use crate::bot::persona::PersonaId;
use crate::bot::service::commands::convert::{convert, convert_tip};
use crate::bot::service::commands::hangang::{HangangReport, hangang};
use crate::bot::service::commands::help::help_client_request_id;
use crate::bot::service::commands::persona::{choice_list, display_name};
use crate::bot::service::commands::stock::{admit_stock, format_candidates, stock_context};
use crate::bot::stock::Resolution;
use crate::inbox::Outcome;
use crate::integrations::tossinvest::Market;
use crate::tests::support::logs::Logs;

use super::{Transport, bodies, counter, meta, replies, sent};

#[tokio::test]
async fn convert_sends_markdown_and_usage_counts_as_usage_reply() {
    let replies = replies(Transport::default());
    assert!(convert(&replies, &meta(), "$x^2$").await);
    assert!(convert_tip(&replies, &meta()).await);
    let sent = sent(&replies);
    assert_eq!(sent.len(), 2);
    assert_eq!(
        Some(sent[0].request_id.as_str()),
        client_request_id(&meta(), "markdown", 0).as_deref()
    );
    assert_eq!(
        counter(replies.metrics(), "chat_bot_bot_usage_replies_total"),
        1
    );
}

struct Report(Result<&'static str, &'static str>);

impl HangangReport for Report {
    type Error = std::io::Error;

    fn report(&self) -> impl Future<Output = Result<String, std::io::Error>> + Send {
        ready(self.0.map(str::to_owned).map_err(std::io::Error::other))
    }
}

#[tokio::test]
async fn hangang_reports_or_replies_the_error_message() {
    let (logs, _guard) = Logs::capture();
    let replies = replies(Transport::default());
    assert!(hangang(&replies, Some(&Report(Ok("수온 15도"))), &meta()).await);
    assert!(hangang(&replies, Some(&Report(Err("upstream down"))), &meta()).await);
    assert!(hangang::<_, Report>(&replies, None, &meta()).await);
    let error = replies.message("bot.hangang.error", &[]);
    assert_eq!(
        bodies(&replies),
        ["수온 15도".to_owned(), error.clone(), error]
    );
    assert_eq!(logs.count("hangang_report_failed"), 2);
}

#[test]
fn stock_candidates_are_bounded_and_replies_stay_in_the_room() {
    let candidates: Vec<Resolution> = (0..8)
        .map(|index| Resolution {
            symbol: format!("{index:06}"),
            name: format!("종목{index}"),
            market: Market::Kospi,
        })
        .collect();
    let listed = format_candidates(&candidates);
    assert_eq!(listed.lines().count(), 5);
    assert!(listed.starts_with(&format!("종목0 · 000000 ({})", Market::Kospi.as_str())));
    assert_eq!(stock_context(&meta()).thread_replies, Some(false));
}

#[tokio::test]
async fn stock_admission_refuses_blank_and_disabled_requests() {
    let replies = replies(Transport::default());
    assert_eq!(
        admit_stock(&replies, true, &meta(), "  ").await,
        Err(Outcome::Success)
    );
    assert_eq!(
        admit_stock(&replies, false, &meta(), "삼성전자").await,
        Err(Outcome::Success)
    );
    assert_eq!(
        admit_stock(&replies, true, &meta(), " 삼성전자 ").await,
        Ok("삼성전자".to_owned())
    );
    assert_eq!(
        bodies(&replies),
        [
            replies.message("bot.stock.usage", &[]),
            replies.message("bot.stock.disabled", &[])
        ]
    );
}

#[test]
fn persona_names_and_help_identities_are_stable() {
    assert_eq!(
        display_name("unknown persona"),
        PersonaId::default().display_name()
    );
    assert_eq!(
        choice_list(),
        PersonaId::ALL.map(PersonaId::display_name).join(" / ")
    );
    assert_eq!(
        Some(help_client_request_id(&meta(), "status").as_str()),
        client_request_id(&meta(), "question-help-status", 0).as_deref()
    );
}
