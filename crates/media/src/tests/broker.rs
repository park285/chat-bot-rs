use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use chatbot_platform::digest::sha256_hex;
use iris_client::MediaChunkResponse;
use iris_client::webhook::{MESSAGE_TYPE_FILE, MESSAGE_TYPE_PHOTO};

use super::support::{
    Blocking, GIF, Scripted, chunk, chunks, gif_data, multi_ref, parts, photo_ref,
};
use crate::{
    Assembler, BatchBudget, MAX_CHUNK_BYTES, MAX_IMAGE_BYTES, Media, MediaError, MediaRef,
    MediaRefParts,
};

type ResponseMutation = fn(&mut MediaChunkResponse);
type Expectation = fn(&MediaError) -> bool;
type MutationCase = (ResponseMutation, Expectation);
type ScriptCase = (Vec<MediaChunkResponse>, Expectation);

async fn assemble(
    responses: Vec<MediaChunkResponse>,
    media_ref: &MediaRef,
) -> Result<Media, MediaError> {
    Assembler::new(Scripted::new(responses))
        .assemble(media_ref, None, None)
        .await
}

#[tokio::test]
async fn a_single_chunk_keeps_its_decoded_buffer_through_verification() {
    use crate::chunk::{Limits, validate_chunk_response};

    let media_ref = photo_ref();
    let limits = Limits::new(media_ref.kind(), None);
    let data = gif_data(MAX_CHUNK_BYTES);
    let first = validate_chunk_response(
        chunk(&data, data.len(), true),
        &media_ref,
        &media_ref.chunk_request(0),
        limits,
    )
    .await
    .expect("first chunk");
    let buffer = first.data.as_ptr();
    let assembler = Assembler::new(Scripted::default());
    let media = assembler
        .collect_remaining(&media_ref, first, limits)
        .await
        .expect("media");
    assert_eq!(media.data.as_ptr(), buffer);
    assert_eq!(media.data, data);
    assert_eq!(assembler_requests(&assembler).len(), 0);
}

#[tokio::test]
async fn every_chunk_request_carries_the_lossless_identity() {
    let data = gif_data(2 * MAX_CHUNK_BYTES + 6);
    let media_ref = MediaRef::new(MediaRefParts {
        chat_id: "9223372036854775806".to_owned(),
        chat_log_id: "9223372036854775805".to_owned(),
        ..parts(MESSAGE_TYPE_PHOTO, 1)
    })
    .expect("ref");
    let assembler = Assembler::new(Scripted::new(chunks(&data, MAX_CHUNK_BYTES, GIF, 1)));
    let media = assembler
        .assemble(&media_ref, None, None)
        .await
        .expect("assemble");
    assert_eq!(media.data, data);
    assert!(
        media.data.capacity() < 3 * MAX_CHUNK_BYTES,
        "retained {} for {} bytes",
        media.data.capacity(),
        media.data.len(),
    );
    let requests = assembler_requests(&assembler);
    let offsets: Vec<i64> = requests
        .iter()
        .map(iris_client::MediaChunkRequest::offset)
        .collect();
    let chunk_bytes = i64::try_from(MAX_CHUNK_BYTES).expect("chunk bytes");
    assert_eq!(offsets, [0, chunk_bytes, 2 * chunk_bytes]);
    for request in requests {
        assert_eq!(request, media_ref.chunk_request(request.offset()));
        assert_eq!(request.length(), chunk_bytes);
    }
}

fn assembler_requests(assembler: &Assembler<Scripted>) -> Vec<iris_client::MediaChunkRequest> {
    assembler.fetcher().requests()
}

#[tokio::test]
async fn multi_photo_requires_and_enforces_the_shared_budget() {
    let first = multi_ref(0);
    let second = multi_ref(1);
    let missing = Assembler::new(Scripted::default())
        .assemble(&first, None, None)
        .await;
    assert!(matches!(missing, Err(MediaError::BudgetMissing)));
    let budget = BatchBudget::new(&first).expect("budget");
    budget
        .reserve(&first, 11 * 1024 * 1024)
        .expect("first")
        .commit();
    assert!(matches!(
        budget.reserve(&second, 10 * 1024 * 1024),
        Err(MediaError::TooLarge)
    ));
    assert!(matches!(
        budget.reserve(&first, 1),
        Err(MediaError::AlreadyConsumed)
    ));
    let foreign = MediaRef::new(MediaRefParts {
        message_id: "another-message".to_owned(),
        ..second.parts()
    })
    .expect("foreign");
    assert!(matches!(
        budget.reserve(&foreign, 1),
        Err(MediaError::BudgetMismatch)
    ));
    assert!(matches!(
        BatchBudget::new(&photo_ref()),
        Err(MediaError::BudgetMismatch)
    ));
}

#[test]
fn dropped_reservations_release_their_bytes() {
    let budget = BatchBudget::new(&multi_ref(0)).expect("budget");
    let half = i64::try_from(MAX_IMAGE_BYTES / 2).expect("half");
    let held = budget.reserve(&multi_ref(0), half).expect("first");
    assert!(matches!(
        budget.reserve(&multi_ref(0), 1),
        Err(MediaError::AlreadyConsumed)
    ));
    drop(held);
    budget
        .reserve(&multi_ref(0), half)
        .expect("released")
        .commit();
    budget
        .reserve(&multi_ref(1), half)
        .expect("second")
        .commit();
}

struct PausedSecondChunk {
    first: Scripted,
    pending: tokio::sync::Notify,
}

impl crate::ChunkFetcher for PausedSecondChunk {
    async fn fetch_chunk(
        &self,
        request: &iris_client::MediaChunkRequest,
    ) -> Result<MediaChunkResponse, crate::FetchError> {
        if request.offset() == 0 {
            return self.first.fetch_chunk(request).await;
        }
        self.pending.notify_one();
        std::future::pending().await
    }
}

#[tokio::test]
async fn cancelling_the_next_chunk_releases_the_photo_and_its_bytes() {
    let photo = multi_ref(1);
    let budget = BatchBudget::new(&photo).expect("budget");
    let assembler = Assembler::new(PausedSecondChunk {
        first: Scripted::new(chunks(
            &gif_data(MAX_CHUNK_BYTES + 1),
            MAX_CHUNK_BYTES,
            GIF,
            2,
        )),
        pending: tokio::sync::Notify::new(),
    });
    {
        let assembly = assembler.assemble(&photo, Some(&budget), None);
        tokio::pin!(assembly);
        tokio::select! {
            () = assembler.fetcher().pending.notified() => {}
            result = &mut assembly => panic!("unexpected completion: {result:?}"),
        }
        assert!(matches!(
            budget.reserve(&photo, 1),
            Err(MediaError::AlreadyConsumed)
        ));
    }
    budget
        .reserve(&photo, i64::try_from(MAX_IMAGE_BYTES).expect("image limit"))
        .expect("cancelled photo released");
}

#[tokio::test]
async fn media_count_must_match_and_stay_stable() {
    let data = b"GIF89a payload";
    let mut changing = chunks(&gif_data(MAX_CHUNK_BYTES + 6), MAX_CHUNK_BYTES, GIF, 2);
    changing[1].media_count = 3;
    for responses in [
        chunks(data, data.len(), GIF, 0),
        chunks(data, data.len(), GIF, 1),
        changing,
    ] {
        let budget = BatchBudget::new(&multi_ref(0)).expect("budget");
        let result = Assembler::new(Scripted::new(responses))
            .assemble(&multi_ref(0), Some(&budget), None)
            .await;
        assert!(matches!(result, Err(MediaError::Metadata)));
        budget
            .reserve(
                &multi_ref(0),
                i64::try_from(MAX_IMAGE_BYTES).expect("image limit"),
            )
            .expect("invalid photo released");
    }
}

#[tokio::test]
async fn stale_chunks_are_not_replayed() {
    let data = b"GIF89a payload";
    let mut first = chunk(&data[..6], data.len(), false);
    first.sha256 = sha256_hex(data);
    let scripted = Scripted::new(vec![first.clone(), first.clone(), first]);
    let result = Assembler::new(scripted)
        .assemble(&photo_ref(), None, None)
        .await;
    assert!(matches!(result, Err(MediaError::Incomplete)));
}

#[tokio::test]
async fn a_short_final_chunk_answers_a_max_length_request() {
    let assembler = Assembler::new(Scripted::new(chunks(b"GIF89a", 6, GIF, 1)));
    let media = assembler
        .assemble(&photo_ref(), None, None)
        .await
        .expect("assemble");
    assert_eq!((media.mime_type.as_str(), media.total), (GIF, 6));
    assert_eq!(media.sha256_hex, sha256_hex(b"GIF89a"));
    let length = assembler_requests(&assembler)[0].length();
    assert_eq!(length, i64::try_from(MAX_CHUNK_BYTES).expect("length"));
}

#[tokio::test]
async fn fetcher_contract_violations_are_classified() {
    let cases: [MutationCase; 7] = [
        (
            |r| r.sha256 = "A".repeat(64),
            |e| matches!(e, MediaError::Integrity),
        ),
        (
            |r| r.sha256.insert(0, ' '),
            |e| matches!(e, MediaError::Integrity),
        ),
        (
            |r| r.mime_type = "image/gif; charset=utf-8".to_owned(),
            |e| matches!(e, MediaError::Format),
        ),
        (
            |r| r.mime_type = "image/😀".to_owned(),
            |e| matches!(e, MediaError::Format),
        ),
        (
            |r| r.mime_type = "image/gif;private".to_owned(),
            |e| matches!(e, MediaError::Format),
        ),
        (
            |r| r.mime_type = format!("{}/b", "a".repeat(127)),
            |e| matches!(e, MediaError::Format),
        ),
        (
            |r| {
                r.total_length = i64::try_from(MAX_CHUNK_BYTES).expect("bytes") + 1;
                r.eof = false;
            },
            |e| matches!(e, MediaError::Incomplete),
        ),
    ];
    for (mutate, expected) in cases {
        let mut response = chunk(b"GIF89a", 6, true);
        mutate(&mut response);
        let error = assemble(vec![response], &photo_ref())
            .await
            .expect_err("violation");
        assert!(expected(&error), "{error:?}");
    }
}

#[tokio::test]
async fn malformed_or_noncanonical_base64_is_rejected() {
    for invalid in ["", "AAE", "AB==", "AAAA AA=", "AAF=", "AA==AA=="] {
        let mut response = chunk(b"GIF89a", 6, true);
        invalid.clone_into(&mut response.chunk_base64);
        let result = assemble(vec![response], &photo_ref()).await;
        assert!(
            matches!(result, Err(MediaError::InvalidChunkResponse)),
            "{invalid:?}"
        );
    }
}

#[tokio::test]
async fn unstable_metadata_integrity_and_magic_are_rejected() {
    let data = gif_data(MAX_CHUNK_BYTES + 6);
    let mut total = chunks(&data, MAX_CHUNK_BYTES, GIF, 1);
    total[0].total_length += 1;
    let mut mime = chunks(&data, MAX_CHUNK_BYTES, GIF, 1);
    mime[1].mime_type = "image/png".to_owned();
    let mut sha = chunks(b"GIF89a payload", 14, GIF, 1);
    sha[0].sha256 = "0".repeat(64);
    let mut premature = chunk(&data[..6], data.len(), true);
    premature.sha256 = sha256_hex(&data);
    let cases: [ScriptCase; 5] = [
        (total, |e| matches!(e, MediaError::Metadata)),
        (mime, |e| matches!(e, MediaError::Metadata)),
        (sha, |e| matches!(e, MediaError::Integrity)),
        (chunks(b"not-a-gif", 32, GIF, 1), |e| {
            matches!(e, MediaError::Format)
        }),
        (vec![premature], |e| matches!(e, MediaError::Incomplete)),
    ];
    for (responses, expected) in cases {
        let error = assemble(responses, &photo_ref())
            .await
            .expect_err("rejected");
        assert!(expected(&error), "{error:?}");
    }
}

#[tokio::test]
async fn files_skip_image_checks_and_byte_limits_apply_from_the_first_chunk() {
    let file_ref = MediaRef::new(parts(MESSAGE_TYPE_FILE, 1)).expect("file ref");
    let media = assemble(
        chunks(b"file bytes", 10, "application/octet-stream", 1),
        &file_ref,
    )
    .await
    .expect("file");
    assert_eq!(media.mime_type, "application/octet-stream");
    let mut oversized = chunk(b"file bytes", MAX_IMAGE_BYTES + 1, false);
    oversized.mime_type = "application/octet-stream".to_owned();
    let scripted = Scripted::new(vec![oversized]);
    let assembler = Assembler::new(scripted);
    let result = assembler
        .assemble(&file_ref, None, Some(MAX_IMAGE_BYTES))
        .await;
    assert!(matches!(result, Err(MediaError::TooLarge)));
    assert_eq!(assembler_requests(&assembler).len(), 1);
}

#[tokio::test(start_paused = true)]
async fn assembly_expires_after_the_broker_timeout() {
    let assembler = Assembler::new(Blocking);
    let media_ref = photo_ref();
    let pending = assembler.assemble(&media_ref, None, None);
    let result = tokio::time::timeout(Duration::from_secs(60), pending).await;
    assert!(matches!(result, Ok(Err(MediaError::Expired))));
}

#[tokio::test(flavor = "current_thread")]
async fn the_largest_image_is_decoded_and_hashed_off_the_runtime_within_budget() {
    let data = gif_data(MAX_IMAGE_BYTES);
    let assembler = Assembler::new(Scripted::new(chunks(&data, MAX_CHUNK_BYTES, GIF, 1)));
    let yielded = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&yielded);
    tokio::spawn(async move { flag.store(true, Ordering::SeqCst) });
    let started = Instant::now();
    let media = assembler
        .assemble(&photo_ref(), None, None)
        .await
        .expect("assembled");
    assert!(started.elapsed() < Duration::from_secs(30));
    assert!(yielded.load(Ordering::SeqCst));
    assert_eq!(media.sha256_hex, sha256_hex(&data));
    assert_eq!(media.data, data);
    assert!(
        media.data.capacity() <= MAX_IMAGE_BYTES + MAX_CHUNK_BYTES,
        "retained {} for {} bytes",
        media.data.capacity(),
        media.data.len(),
    );
    assert_eq!(
        assembler.fetcher().requests().len(),
        MAX_IMAGE_BYTES / MAX_CHUNK_BYTES
    );
}
