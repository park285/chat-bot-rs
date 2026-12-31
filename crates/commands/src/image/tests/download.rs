use std::assert_matches;
use std::sync::atomic::Ordering;
use std::time::Duration;

use chatbot_media::{
    ContentTypeError, DownloadError, ImageSource, MAX_IMAGE_BYTES, MediaError, UrlError,
};
use chatbot_state::testsupport::logs::Logs;
use tokio::time::Instant;

use super::support::{self, Fake, Gallery, Harness, Served, USER, context, locked, source};
use crate::answer::ImagePreparation;
use crate::image::{Failure, Origin, Settings, Sources};

const ASK: &str = "!질문 이 사진 뭐야?";
const SECRET: &str = "signed-query-token-fragment";

fn urls(names: &[&str]) -> Vec<ImageSource> {
    names
        .iter()
        .map(|name| ImageSource::url(&format!("https://example.test/{name}")).expect("url"))
        .collect()
}

fn serve(fake: &Fake, name: &str, served: Served) {
    locked(&fake.served).insert(format!("https://example.test/{name}"), served);
}

async fn ask(harness: &Harness, sources: &[ImageSource]) -> ImagePreparation {
    assert!(
        harness
            .handle(&context(USER), ASK, Origin::Attached(sources))
            .await
    );
    harness.drain().await;
    harness.asks().pop().expect("image answer").prepared
}

fn image(bytes: usize) -> Served {
    Served::Image(vec![b'x'; bytes], "image/png".to_owned())
}

#[tokio::test]
async fn images_reach_the_answer_in_order_with_shrinking_limits() {
    let fake = Fake::default();
    serve(&fake, "first", image(5));
    serve(&fake, "second", image(6));
    let harness = Harness::with(Gallery::images(1), fake).await;
    let ImagePreparation::Ready(images) = ask(&harness, &urls(&["first", "second"])).await else {
        panic!("images must be ready");
    };
    let lengths: Vec<usize> = images.iter().map(|image| image.data.len()).collect();
    assert_eq!(lengths, [5, 6]);
    let limits: Vec<usize> = locked(&harness.fake().downloads)
        .iter()
        .map(|(_, limit)| *limit)
        .collect();
    assert_eq!(limits, [MAX_IMAGE_BYTES, MAX_IMAGE_BYTES - 5]);
    harness.close().await;
}

#[tokio::test]
async fn partial_failures_fail_closed() {
    let cases = [
        ("second", Served::Status(500)),
        ("second", image(11 << 20)),
        ("second", image(0)),
    ];
    for (name, served) in cases {
        let fake = Fake::default();
        serve(&fake, "first", image(11 << 20));
        serve(&fake, name, served);
        let harness = Harness::with(Gallery::images(1), fake).await;
        let prepared = ask(&harness, &urls(&["first", "second"])).await;
        assert_eq!(
            prepared,
            ImagePreparation::Notice("bot.image.download_failed".to_owned())
        );
        assert_eq!(harness.replies(), ["bot.image.download_failed"]);
        harness.close().await;
    }
}

#[tokio::test]
async fn download_failure_logs_carry_no_url_or_error_detail() {
    let (logs, _guard) = Logs::capture();
    let fake = Fake::default();
    let name = format!("image?token={SECRET}");
    serve(&fake, &name, Served::Status(500));
    let harness = Harness::with(Gallery::images(1), fake).await;
    ask(&harness, &urls(&[&name])).await;
    let lines = logs.lines("image_download_failed");
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].field("source_kind"), "url");
    assert_eq!(lines[0].field("reason"), "unknown");
    assert_eq!(
        lines[0].field("user_id"),
        chatbot_platform::digest::log_ref(USER)
    );
    logs.assert_absent(&[SECRET, USER]);
    harness.close().await;
}

const SHORT_JOB: Duration = Duration::from_millis(300);

async fn stalled(gallery: Gallery, fake: Fake, sources: &[ImageSource]) {
    let settings = Settings {
        job_timeout: SHORT_JOB,
        ..support::settings()
    };
    let harness = Harness::configured(gallery, fake, settings).await;
    let started = Instant::now();
    let prepared = ask(&harness, sources).await;
    let elapsed = started.elapsed();
    assert_eq!(
        prepared,
        ImagePreparation::Notice("bot.image.download_failed".to_owned())
    );
    assert!(elapsed >= SHORT_JOB, "{elapsed:?}");
    assert!(elapsed < Duration::from_secs(20), "{elapsed:?}");
    harness.close().await;
}

#[tokio::test]
async fn stalled_url_downloads_end_at_the_job_deadline() {
    let fake = Fake::default();
    fake.stall_downloads.store(true, Ordering::SeqCst);
    stalled(Gallery::images(1), fake, &urls(&["slow"])).await;
}

#[tokio::test]
async fn stalled_media_assembly_ends_at_the_job_deadline() {
    let photo = [source("photo").expect("photo")];
    stalled(Gallery::stalled(), Fake::default(), &photo).await;
}

async fn phase_expiry(harness: &Harness, sources: &[ImageSource]) -> Duration {
    let sources = Sources::new(sources).expect("valid sources");
    let started = Instant::now();
    let downloaded = harness
        .controller
        .download(&sources, started + Duration::from_secs(600))
        .await;
    let Err(failed) = downloaded else {
        panic!("stalled download must fail");
    };
    assert_eq!(failed.failure.reason(), "timeout");
    started.elapsed()
}

#[tokio::test(start_paused = true)]
async fn stalled_fetches_end_at_the_phase_budget() {
    let fake = Fake::default();
    fake.stall_downloads.store(true, Ordering::SeqCst);
    let harness = Harness::with(Gallery::images(1), fake).await;
    assert_eq!(
        phase_expiry(&harness, &urls(&["slow"])).await,
        Duration::from_secs(30)
    );
    harness.close().await;
    let harness = Harness::with(Gallery::stalled(), Fake::default()).await;
    let photo = [source("photo").expect("photo")];
    assert_eq!(
        phase_expiry(&harness, &photo).await,
        Duration::from_secs(30)
    );
    harness.close().await;
}

#[tokio::test]
async fn capability_batches_use_the_assembler() {
    let harness = Harness::new().await;
    let sources: Vec<ImageSource> = ["multi:0/2", "multi:1/2"]
        .into_iter()
        .filter_map(source)
        .collect();
    let ImagePreparation::Ready(images) = ask(&harness, &sources).await else {
        panic!("capability images must be ready");
    };
    let data: Vec<&[u8]> = images.iter().map(|image| image.data.as_slice()).collect();
    assert_eq!(data, [b"GIF89aimage-0".as_slice(), b"GIF89aimage-1"]);
    assert_eq!(locked(&harness.fake().downloads).len(), 0);
    assert_eq!(harness.gallery().requests_for(0), 1);
    assert_eq!(harness.gallery().requests_for(1), 1);
    harness.close().await;
}

fn gif(length: usize) -> Vec<u8> {
    let mut data = vec![0; length];
    data[..6].copy_from_slice(b"GIF89a");
    data
}

#[tokio::test]
async fn multi_photo_batches_share_one_byte_budget() {
    let gallery = Gallery::new(vec![gif(11 << 20), gif(10 << 20)], "image/gif");
    let harness = Harness::with(gallery, Fake::default()).await;
    let sources: Vec<ImageSource> = ["multi:0/2", "multi:1/2"]
        .into_iter()
        .filter_map(source)
        .collect();
    let prepared = ask(&harness, &sources).await;
    assert_eq!(
        prepared,
        ImagePreparation::Notice("bot.image.download_failed".to_owned())
    );
    assert_eq!(harness.gallery().requests_for(1), 1);
    harness.close().await;
}

#[tokio::test]
async fn file_capabilities_accept_only_real_images() {
    let cases = [
        (b"GIF89aimage".to_vec(), "image/gif", true),
        (b"%PDF-1.7".to_vec(), "application/pdf", false),
        (b"GIF89a image".to_vec(), "image/png", false),
        (b"not an image".to_vec(), "image/gif", false),
    ];
    for (data, mime, accepted) in cases {
        let harness = Harness::with(Gallery::new(vec![data], mime), Fake::default()).await;
        let file = [source("file").expect("file")];
        let prepared = ask(&harness, &file).await;
        if accepted {
            assert_matches!(
                prepared,
                ImagePreparation::Ready(ref images) if images[0].mime_type == "image/gif",
            );
        } else {
            assert_eq!(
                prepared,
                ImagePreparation::Notice("bot.image.file_analysis_unsupported".to_owned())
            );
        }
        harness.close().await;
    }
}

#[test]
fn failure_reasons_stay_in_the_bounded_label_set() {
    let cases = [
        (
            Failure::Url(DownloadError::Url(UrlError::NotHttps)),
            "invalid",
        ),
        (Failure::Url(DownloadError::Redirect), "invalid"),
        (Failure::Url(DownloadError::Status(404)), "unknown"),
        (Failure::Url(DownloadError::TooLarge { limit: 1 }), "size"),
        (
            Failure::Url(DownloadError::ContentType(ContentTypeError(
                "text/html".to_owned(),
            ))),
            "format",
        ),
        (Failure::Media(MediaError::Metadata), "invalid"),
        (Failure::Media(MediaError::TooLarge), "size"),
        (Failure::Media(MediaError::Integrity), "integrity"),
        (Failure::Media(MediaError::Format), "format"),
        (Failure::Media(MediaError::Incomplete), "incomplete"),
        (Failure::Media(MediaError::Expired), "timeout"),
        (
            Failure::Media(MediaError::Fetch("unclassified".into())),
            "unknown",
        ),
        (Failure::TooLarge, "size"),
        (Failure::Empty, "incomplete"),
        (Failure::Expired, "timeout"),
    ];
    for (failure, reason) in cases {
        assert_eq!(failure.reason(), reason, "{failure}");
    }
}

#[test]
fn source_sets_are_validated_before_any_copy() {
    let eleven = urls(&["0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10"]);
    assert!(Sources::new(&eleven).is_err());
    assert!(Sources::new(&eleven[..10]).is_ok());
    assert!(Sources::new(&[]).is_err());
    let mixed = [source("photo").expect("photo"), eleven[0].clone()];
    assert!(Sources::new(&mixed).is_err());
}
