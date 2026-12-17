use std::collections::BTreeMap;
use std::sync::atomic::Ordering;

use chatbot_features::draw::Base;
use chatbot_features::types::{LockScope, MessageContext};
use serde::{Deserialize, Serialize};

use super::support::{
    Fake, Gallery, Harness, Previous, Served, context, describe, locked, sources,
};
use crate::answer::ImagePreparation;
use crate::image::Origin;

const LARGE: usize = 11 << 20;
const HUGE: usize = 21 << 20;
const ANCHOR: &str = "anchor-1";

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Case {
    pub entry: String,
    pub text: String,
    pub user: String,
    pub sources: Vec<String>,
    pub stored: Option<Vec<String>>,
    pub message_type: String,
    pub attachment: bool,
    pub previous: String,
    pub served: BTreeMap<String, String>,
    pub media: String,
    pub queue: String,
    pub busy: String,
    pub resolve: String,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Observed {
    pub handled: bool,
    pub replies: Vec<String>,
    pub ignored: u64,
    pub accepted: u64,
    pub draws: Vec<String>,
    pub asks: Vec<String>,
    pub downloads: Vec<String>,
    pub remember: String,
}

fn served(kind: &str) -> Served {
    match kind {
        "fail" => Served::Status(500),
        "big" => Served::Image(vec![b'x'; LARGE], "image/png".to_owned()),
        "huge" => Served::Image(vec![b'x'; HUGE], "image/png".to_owned()),
        "empty" => Served::Image(Vec::new(), "image/png".to_owned()),
        _ => Served::Image(b"image-bytes".to_vec(), "image/jpeg".to_owned()),
    }
}

fn fake(case: &Case) -> Fake {
    let fake = Fake::default();
    *locked(&fake.served) = case
        .served
        .iter()
        .map(|(url, kind)| (url.clone(), served(kind)))
        .collect();
    *locked(&fake.previous) = match case.previous.as_str() {
        "yes" => Previous::Present,
        "error" => Previous::Broken,
        _ => Previous::Missing,
    };
    match case.busy.as_str() {
        "ask" => locked(&fake.busy).insert(LockScope::Ask),
        "image" => locked(&fake.busy).insert(LockScope::Image),
        _ => false,
    };
    fake.reject.store(case.queue == "reject", Ordering::SeqCst);
    fake.unresolved
        .store(case.resolve == "fail", Ordering::SeqCst);
    fake
}

fn media_count(specs: &[String]) -> usize {
    specs
        .iter()
        .filter_map(|spec| spec.strip_prefix("multi:"))
        .filter_map(|spec| spec.split_once('/'))
        .filter_map(|(_, count)| count.parse().ok())
        .max()
        .unwrap_or(1)
}

fn gallery(case: &Case) -> Gallery {
    let specs = case.stored.as_deref().unwrap_or(&case.sources);
    let count = media_count(specs).max(media_count(&case.sources)).min(16);
    let mut large = vec![0; LARGE];
    large[..6].copy_from_slice(b"GIF89a");
    match case.media.as_str() {
        "big" => Gallery::new(vec![large; count], "image/gif"),
        "pdf" => Gallery::new(vec![b"%PDF-1.7".to_vec()], "application/pdf"),
        "badmagic" => Gallery::new(vec![b"GIF89a image".to_vec()], "image/png"),
        _ => Gallery::images(count),
    }
}

fn observed_context(user: &str) -> MessageContext {
    MessageContext {
        chat_log_id: "ask-1".to_owned(),
        thread_id: ANCHOR.to_owned(),
        observed_thread_id: ANCHOR.to_owned(),
        thread_scope: 3,
        ..context(user)
    }
}

async fn remember(harness: &Harness, case: &Case) -> String {
    let Some(stored) = &case.stored else {
        return String::new();
    };
    let root = MessageContext {
        chat_log_id: ANCHOR.to_owned(),
        ..context(super::support::USER)
    };
    match harness.controller.remember(&root, &sources(stored)).await {
        Ok(()) => "ok".to_owned(),
        Err(_) => "error".to_owned(),
    }
}

async fn dispatch(harness: &Harness, case: &Case) -> bool {
    let list = sources(&case.sources);
    let context = context(&case.user);
    let origin = match case.entry.as_str() {
        "attached" => Origin::Attached(&list),
        "referenced" | "thread" => Origin::Referenced {
            sources: &list,
            thread: case.entry == "thread",
        },
        "unavailable" => Origin::Unavailable {
            message_type: &case.message_type,
            attachment_present: case.attachment,
        },
        "observed" => {
            let asked = observed_context(&case.user);
            return harness.handle(&asked, &case.text, Origin::Observed).await;
        }
        "ask" => {
            harness.controller.ask_without_image(&context).await;
            return true;
        }
        _ => {
            harness.controller.tip(&context).await;
            return true;
        }
    };
    harness.handle(&context, &case.text, origin).await
}

fn draw_line(command: &chatbot_features::draw::Command) -> String {
    let (base, source) = match &command.base {
        Base::Previous => ("previous", String::new()),
        Base::Upload(source) => ("upload", describe(source)),
        Base::Reference(source) => ("reference", describe(source)),
    };
    format!("{base}|{source}|{}", command.prompt)
}

fn ask_lines(harness: &Harness) -> Vec<String> {
    harness
        .asks()
        .into_iter()
        .filter_map(|asked| match asked.prepared {
            ImagePreparation::Ready(images) => {
                let images: Vec<String> = images
                    .iter()
                    .map(|image| format!("{}:{}", image.mime_type, image.data.len()))
                    .collect();
                Some(format!("{}|{}", asked.prompt, images.join(",")))
            }
            ImagePreparation::Notice(_) => None,
        })
        .collect()
}

pub async fn run(case: &Case) -> Observed {
    let harness = Harness::with(gallery(case), fake(case)).await;
    let remember = remember(&harness, case).await;
    let handled = dispatch(&harness, case).await;
    harness.drain().await;
    let observed = Observed {
        handled,
        replies: harness.replies(),
        ignored: harness.ignored(),
        accepted: harness.accepted(),
        draws: harness
            .draws()
            .iter()
            .map(|(_, command)| draw_line(command))
            .collect(),
        asks: ask_lines(&harness),
        downloads: locked(&harness.fake().downloads)
            .iter()
            .map(|(url, _)| url.clone())
            .collect(),
        remember,
    };
    harness.close().await;
    observed
}
