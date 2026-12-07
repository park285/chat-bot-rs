# 변경 이력

현재 릴리즈 버전은 루트 `VERSION`에서 관리하고 Git tag는 `r<version>` 형식을 사용합니다. 번호는 r1.0.0부터 다시 시작했으며, `v<version>` tag와 절은 이전 번호 체계의 기록입니다.
버전은 배포하거나 게시할 때만 올리며, 절차는 [릴리즈 버전 관리](docs/RELEASE_VERSIONING.md)를 따릅니다.
이 문서는 `미출시`와 최근 세 버전 구간(그 사이의 tag 없는 준비 구간은 세지 않음)만 유지하며, 이전 기록은 이 파일의 Git 이력과 tag에서 확인합니다.

## 미출시

- **크레이트 의존성(`iris-shared-h3`·`iris-shared-healthprobe`·`iris-client-rs` `0.3.0`, `iris-shared-logging` `0.2.1`) 동기화 및 적대적 리뷰 결함 수정:** `claim_inbox.sql`에 `AND status = 'pending'` 방어 조건을 추가하고, `bot/quota/tests/properties.rs`를 독립 오라클·전체 `draw_operations` 행 대조(`48`케이스)·CA 픽스처(`startup.rs`/`startup.jsonl`)로 강화했으며, `DrawQuota`(`seal.sha256`, `COVERAGE.md`, `mutations/DoubleRefund.cfg`)와 `WebhookInbox{,Recovery}` 설명 및 검증 자산(`verify-tools.sh`)을 동기화했습니다. Fallback delta: none.

## r1.0.32 - 2026-12-07

- **시크릿 `Zeroizing` 전환 및 민감 헤더·디버그 노출 차단:** 설정(`Secret`)·프로바이더·토스증권·Valkey·관리자 헬스체크(`AdminHeaders`) 경로의 시크릿 재복제를 `Zeroizing`·`Bytes::from_owner`로 제거하고 `HeaderValue::set_sensitive(true)` 및 `Debug` 마스킹을 적용했으며, 토스증권 OAuth `access_token`의 헤더 유효성을 캐시 전 검증해 잘못된 토큰의 캐시 오염을 차단했습니다. Fallback delta: none.
- **오류 체인 보존 및 `thiserror::Error` 전환:** `workerbudget`·`bot/service`·`irisreply/transport`·`draw/controller/admit`·`runtime/error`·`stock/render`·`question/pruner`에서 문자열 평탄화를 제거해 타입화된 `Error::source()` 체인을 보존했고, 호환 오류 타입을 `#[derive(thiserror::Error)]`로 전환하면서 `valkey::ConfigError` 접두사·`ai::transport::ClientError` 중복 방지·`StageError` 이중 실패 포맷 계약을 맞췄습니다. Fallback delta: none.
- **도메인 뉴타입 도입 및 빈 문자열 센티널 제거:** `SessionId`·`RoomId`·`UserId`·`ThreadId`를 `admin::Target`·`chatstats::Scope`·`quota::DrawRequest` 경계에 적용하고, `image_model`·`MessageContext` 스레드 키·`irisreply::identity`·`StatusError`·`tossinvest::ApiError`·`load_session_target`·`Reply::columns`의 빈 문자열 센티널을 `Option`으로 치환했습니다. Fallback delta: none.
- **`Default` 초기화 축소 및 기간 유틸리티 정리:** 무효 센티널을 생성하던 프로덕션 `Default` 구현을 제거하거나 `#[cfg_attr(test, derive(Default))]`로 제한하고 `MessageContext::with_scope`·`ReplyPolicy::new` 등 명시 생성자로 전환했으며, `platform/duration.rs`에 `parse_non_negative`를 추가하고 외부 계약이 없는 내부 로그 출력만 표준 `Duration` 형식으로 정리했습니다(`platform/numeric.rs` 계약 보존). Fallback delta: none.

## r1.0.31 - 2026-12-07

- **`iris-shared-envutil 0.2.1` 갱신으로 `0440`·`0640` 그룹 읽기 시크릿 파일 수용 복구:** `shared-rs` `v0.2.1`(`envutil::secret::check` `0o7137` 권한 마스크)을 반영해 `0400`·`0600`뿐 아니라 `root:chatbotrs-runtime` `0440`·`0640` 시크릿 파일 계약도 정상 수용하도록 복구했습니다. Fallback delta: none.

## r1.0.30 - 2026-12-07

- **자체 DEFLATE 디코더 제거 및 `flate2::Decompress` 전환:** `guardtext/inflate.rs`의 535줄 자체 허프만·LZ77·비트 리더 구현을 기존 의존성 `flate2::Decompress`로 교체하고, 연결된 gzip 멤버 상한(64개)과 디코더·청크 버퍼(`Scratch`) 재사용으로 다중 빈 멤버 CPU·메모리 증폭을 차단했습니다. 또한 `zlib` 트레일링 가비지를 거절하고 `limit` 도달 조기 절단 시 `complete = false`를 반환하도록 계약을 정리했습니다. Fallback delta: none.
- **`Offload::try_run` 취소 안전성 확보 및 취소 분류 분리:** `Offload::run`의 무조건 `JoinError::into_panic()`을 `Offload::try_run -> Result<T, Canceled>`로 바꿔 셧다운 취소 시 패닉을 없앴습니다. 웹훅 첨부 파싱(`parse_off_runtime`) 취소 시 `Attribution::report(Outcome::Failed)`를 기록해 성공 정산 유실을 막고, 답변·교정·요약·미디어·이모티콘의 오프로드 취소를 안전 차단(`BotSafetyBlocked`) 및 `StillPromise`·`GuardUnavailable`와 분리했습니다. Fallback delta: none.
- **Unicode PUA 치환 제거 및 `promptguard` `\u{E100}` 분할 우회 차단:** `guardtext/normalize.rs`의 `\u{E000}`·`\u{E001}` PUA 플레이스홀더를 `'m'`·`'M'` 경계 분할로 대체해 실제 PUA 입력 변조를 없앴습니다. `promptguard`는 단일 입력의 `\u{E100}` 분할과 `join_parts`를 제거하고 명시적 `PartsCheckRequest`·`check_parts`, 비-UTF-8(`0xff`) 도메인 분리 캐시 키, 복수 파트 디코딩 누적(`commit_part`)을 적용했습니다. Fallback delta: none.
- **오류 모델 `Error`·`source()` 누락 보완:** `SessionError`·`CompactError`·`StoreError`의 `Storage` 원인 위임(`source.source()`)과 `CleanupFailure`·`RunFailure`·`StatsError`·`SummaryError`·`CountError`·`Invalid`의 `std::error::Error` 구현을 보완해 `errorchain::Chain` 중복 출력 없이 오류 체인을 보존합니다. Fallback delta: none.
- **수동 RFC3339·KST 변환을 `time` 크레이트로 통합:** `bot/image/observed/stamp.rs`와 `session/memoryv2/memtypes/timestamp.rs`의 중복 수동 바이트 파서를 엄격 검사를 유지한 `time::OffsetDateTime::parse(..., &Rfc3339)`로 통합하고, `bot/response/renderer.rs`·`admin/paging.rs`·`bot/profile/display.rs`에 `time` 기반 KST·UTC 변환과 패닉 없는 범위 초과 폴백을 적용했습니다. Fallback delta: none.
- **`MessageContext` 센티널 필드 `Option` 전환:** `own_question_prompt`·`session_origin_thread_id`·`room_link_id`를 `Option<String>`으로, `source_created_at_ms`를 `Option<NonZeroU64>`로 전환해 빈 문자열 및 `0`/음수 센티널 의존을 줄였습니다. Fallback delta: none.
