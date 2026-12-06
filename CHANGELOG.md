# 변경 이력

현재 릴리즈 버전은 루트 `VERSION`에서 관리하고 Git tag는 `r<version>` 형식을 사용합니다. 번호는 r1.0.0부터 다시 시작했으며, `v<version>` tag와 절은 이전 번호 체계의 기록입니다.
버전은 배포하거나 게시할 때만 올리며, 절차는 [릴리즈 버전 관리](docs/RELEASE_VERSIONING.md)를 따릅니다.
이 문서는 `미출시`와 최근 세 버전 구간(그 사이의 tag 없는 준비 구간은 세지 않음)만 유지하며, 이전 기록은 이 파일의 Git 이력과 tag에서 확인합니다.

## 미출시

## r1.0.31 - 2026-12-07

- **`iris-shared-envutil 0.2.1` 갱신으로 `0440`·`0640` 그룹 읽기 시크릿 파일 수용 복구:** `shared-rs` `v0.2.1`(`envutil::secret::check` `0o7137` 권한 마스크)을 반영해 `0400`·`0600`뿐 아니라 `root:chatbotrs-runtime` `0440`·`0640` 시크릿 파일 계약도 정상 수용하도록 복구했습니다. Fallback delta: none.

## r1.0.30 - 2026-12-07

- **자체 DEFLATE 디코더 제거 및 `flate2::Decompress` 전환:** `guardtext/inflate.rs`의 535줄 자체 허프만·LZ77·비트 리더 구현을 기존 의존성 `flate2::Decompress`로 교체하고, 연결된 gzip 멤버 상한(64개)과 디코더·청크 버퍼(`Scratch`) 재사용으로 다중 빈 멤버 CPU·메모리 증폭을 차단했습니다. 또한 `zlib` 트레일링 가비지를 거절하고 `limit` 도달 조기 절단 시 `complete = false`를 반환하도록 계약을 정리했습니다. Fallback delta: none.
- **`Offload::try_run` 취소 안전성 확보 및 취소 분류 분리:** `Offload::run`의 무조건 `JoinError::into_panic()`을 `Offload::try_run -> Result<T, Canceled>`로 바꿔 셧다운 취소 시 패닉을 없앴습니다. 웹훅 첨부 파싱(`parse_off_runtime`) 취소 시 `Attribution::report(Outcome::Failed)`를 기록해 성공 정산 유실을 막고, 답변·교정·요약·미디어·이모티콘의 오프로드 취소를 안전 차단(`BotSafetyBlocked`) 및 `StillPromise`·`GuardUnavailable`와 분리했습니다. Fallback delta: none.
- **Unicode PUA 치환 제거 및 `promptguard` `\u{E100}` 분할 우회 차단:** `guardtext/normalize.rs`의 `\u{E000}`·`\u{E001}` PUA 플레이스홀더를 `'m'`·`'M'` 경계 분할로 대체해 실제 PUA 입력 변조를 없앴습니다. `promptguard`는 단일 입력의 `\u{E100}` 분할과 `join_parts`를 제거하고 명시적 `PartsCheckRequest`·`check_parts`, 비-UTF-8(`0xff`) 도메인 분리 캐시 키, 복수 파트 디코딩 누적(`commit_part`)을 적용했습니다. Fallback delta: none.
- **오류 모델 `Error`·`source()` 누락 보완:** `SessionError`·`CompactError`·`StoreError`의 `Storage` 원인 위임(`source.source()`)과 `CleanupFailure`·`RunFailure`·`StatsError`·`SummaryError`·`CountError`·`Invalid`의 `std::error::Error` 구현을 보완해 `errorchain::Chain` 중복 출력 없이 오류 체인을 보존합니다. Fallback delta: none.
- **수동 RFC3339·KST 변환을 `time` 크레이트로 통합:** `bot/image/observed/stamp.rs`와 `session/memoryv2/memtypes/timestamp.rs`의 중복 수동 바이트 파서를 엄격 검사를 유지한 `time::OffsetDateTime::parse(..., &Rfc3339)`로 통합하고, `bot/response/renderer.rs`·`admin/paging.rs`·`bot/profile/display.rs`에 `time` 기반 KST·UTC 변환과 패닉 없는 범위 초과 폴백을 적용했습니다. Fallback delta: none.
- **`MessageContext` 센티널 필드 `Option` 전환:** `own_question_prompt`·`session_origin_thread_id`·`room_link_id`를 `Option<String>`으로, `source_created_at_ms`를 `Option<NonZeroU64>`로 전환해 빈 문자열 및 `0`/음수 센티널 의존을 줄였습니다. Fallback delta: none.

## r1.0.29 - 2026-12-07

- **공용 crate `crates.io` `0.2.0` 전환 및 Rust-native v1.0 정리:** `shared-rs` 9종(`iris-shared-*`)과 `iris-client-rs` 의존성을 Git 핀에서 `crates.io` `0.2.0`으로 전환하고 `deny.toml`의 `allow-git`을 비웠습니다. `gotext` 의존성을 제거하고 `chatbot/src/platform/duration.rs`·`chatbot/src/platform/numeric.rs` 네이티브 구현으로 대체했으며, `shared-rs`·`iris-client-rs` v0.2.0(`kakaoformat` 마크다운 평문 변환 및 `jsonv` `-0` 정수 수용 등)에 맞춰 `irisreply`·`memberidentity`·`profile`·`runtime` 골든과 관련 테스트를 갱신했습니다. Fallback delta: none.
- **Vertex AI 인증을 `google-cloud-auth` SDK로 전환(ADC 자동 탐색 미사용):** 자체 RSA/JWT/OAuth 토큰 발급·캐싱·갱신 구현을 공식 `google-cloud-auth = "1.19.0"`(`service_account::Builder`, `user_account::Builder`)으로 교체했습니다. ADC 자동 탐색(`credentials::Builder::default()`, gcloud 기본 경로, GCE/GKE 메타데이터 서버 폴백)은 사용하지 않으며 `GOOGLE_APPLICATION_CREDENTIALS` 명시적 파일 경로를 필수로 요구합니다. 비활성 선택 의존성 `chrono`의 `RUSTSEC-2026-0543`만 `.cargo/audit.toml`에 예외 등록했습니다. Fallback delta: none.
- **SQLite 그림 편집 이미지 정규화 및 스트림 Base64 중복 제거:** 마이그레이션 `0004_normalize_draw_image_context.sql`로 `draw_image_context`를 `draw_image_blobs`(원본 바이너리 `BLOB`)와 `draw_image_scopes`(FK `ON DELETE CASCADE`)로 분리해 Base64 JSON 중복 저장을 없앴고, `openaicompat/image.rs`의 스트림 수신 버퍼도 Base64 원문 대신 SHA-256 다이제스트(`sha256`)만 보관해 중복 디코딩을 방지합니다. Fallback delta: none.
- **미디어/장문 CDN 다운로드 SSRF 방어 강화:** `chatbot/src/bot/media/download/dns.rs`의 `PublicDnsResolver`(`reqwest::dns::Resolve`)가 해석된 모든 주소를 정규화해 사설·루프백·링크로컬·CGNAT·예약 IP 및 빈 응답을 fail-closed로 차단하며, `VerifiedUrl` 타입 경계, `https_only(true)`, TLS 1.2+, 5초 `connect_timeout`, 본문 수신 전 `Content-Length` 상한 검사를 함께 강제합니다. Fallback delta: none.
- **1-pass JSON 파싱 축소 (`jsonstrict`·응답·SSE 스트림):** `jsonstrict`의 `reject_duplicate_names` + `serde_json` 2패스를 `jsonv::from_bytes`/`from_str` 단일 패스로 통합하고, `bot/service/incoming.rs`·`bot/response`→`bot/answer`·`openaicompat` SSE 스트림 파서의 중복 파싱을 제거했습니다. 비처리·실패 이벤트 내 비표준 필드 내성을 위해 `Checked<T>`/`CheckedText`/`CheckedInt`/`CheckedList`를 사용합니다. Fallback delta: none.
- **파일 로그 큐 드롭 지표 노출 (`iris_stack_logging_file_dropped_total`):** 비동기 파일 로그 큐 포화로 드롭된 레코드 수를 `iris_stack_logging_file_dropped_total` counter로 Prometheus `/metrics`에 노출합니다. Fallback delta: none.
