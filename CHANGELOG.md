# 변경 이력

현재 릴리즈 버전은 루트 `VERSION`에서 관리하고 Git tag는 `r<version>` 형식을 사용합니다. 번호는 r1.0.0부터 다시 시작했으며, `v<version>` tag와 절은 이전 번호 체계의 기록입니다.
버전은 배포하거나 게시할 때만 올리며, 절차는 [릴리즈 버전 관리](docs/RELEASE_VERSIONING.md)를 따릅니다.
이 문서는 `미출시`와 최근 세 버전 구간(그 사이의 tag 없는 준비 구간은 세지 않음)만 유지하며, 이전 기록은 이 파일의 Git 이력과 tag에서 확인합니다.

## 미출시

- **공유 라이브러리 버전 상향:** `iris-client-rs` 0.3.1(웹훅 서명 검증과 서명 헤더 복사 축소), `iris-shared-logging` 0.2.2(로그 필드 병합 복사 축소), `iris-shared-httputil` 0.2.1(aws-lc-rs 상수 시간 비교)로 올리고, crates.io에서 yank된 serde·serde_core·serde_derive 1.0.229를 1.0.230으로 올렸습니다. Fallback delta: none.
- **상태 DB 쓰기 트랜잭션의 SQL 컴파일 재사용:** `storage/statedb.rs`의 `Tx::execute`·`Tx::query_row`가 연결의 prepared statement cache를 거치도록 해, 웹훅 nonce 기록·inbox 수락·claim·settle을 비롯한 쓰기 SQL을 호출마다 다시 컴파일하지 않습니다. 정적 SQL이 약 200개라 기본 캐시 용량 16에서는 LRU가 계속 밀려나 오히려 느려지므로(실측), 쓰기 연결의 캐시 용량을 256으로 잡습니다. 실제 스키마에서 웹훅 경로 SQL 6개를 실행하는 데 드는 CPU가 246~312µs에서 92~103µs로 줄었습니다(트랜잭션 롤백, fsync 제외 마이크로벤치). 이미지 답장의 `client_request_id` 계산에서 hex 다이제스트의 공백 정규화 단계를 뺐고 값은 같습니다. Fallback delta: none.
- **웹훅 수락의 본문 복사와 메시지 복제 제거:** inbox 수락이 `iris-client`가 넘긴 본문 `Bytes`를 그대로 TEXT로 바인딩해 본문 전체를 `String`으로 복사하지 않습니다. UTF-8 검사와 거절 결과는 같습니다. 멘션 recorder는 `AdmissionRecorder::prepare_admission`이 쓰기 잠금 밖에서 입력을 미리 만들고 같은 트랜잭션에서 기록하므로, 수락마다 하던 `Message` 전체 복제가 없어지고 단일 writer를 쥔 시간도 줄어듭니다. 멘션 기능이 꺼져 있으면 준비 단계도 건너뜁니다. prompt guard 평가 이벤트는 정책 다이제스트를 복제하지 않고 `Arc<str>`로 공유합니다(재지 않음). Fallback delta: none.
- **Go 퇴역 잔재 정리:** 메타에서 동기화하는 ast-grep 규칙 `.ast-grep/rules/no-comments.yml`에서 Go 블록(`no-comments-go`)을 지웠습니다. TLA+ `DrawQuota`·`WebhookInbox`·`WebhookInboxRecovery` 커버리지 문서의 Go 비교 절을 모델과 현재 구현의 차이로 다시 쓰고, 장기기억 퇴역 계약·이미지 quota runbook·feature map에서 Go 경로와 옛 서비스 이름을 지웠습니다. 배포 문서의 2026-10-23 Go 시절 배포·전용 CLIProxy 퇴역 기록과 날짜가 붙은 Go 시절 작업 문서·인계·리뷰 기록 6개를 지웠습니다(Git 이력에 남음). 시험이 읽지 않던 `cli.jsonl`의 Go 오류 문자열(`previous`) 156개를 지우고, provenance 시험 fixture의 출처를 `iris-client-rs`로 바꿨습니다. Fallback delta: none.

- **Go lint 규칙 제거:** Go 퇴역에 따라 메타에서 동기화하던 ast-grep 규칙 `.ast-grep/rules/no-real-sleep-in-go-tests.yml`을 지웠습니다. Fallback delta: none.

- **문서의 Go 시절 참조 정리:** 로그 롤링 정책은 shared-rs `logging`(`iris-shared-logging`, crates.io 버전 고정)을, webhook inbox runbook은 `iris_client::webhook::decode_message`와 `manual_review_inbox.sql`을 기준으로 다시 썼습니다. Fallback delta: none.

## r1.0.35 - 2026-12-08

- **캐시·singleflight를 공용 `iris-shared-cache` `0.1.0`으로 통합 및 최적화:** 이모티콘(`bot/emoticon/cache.rs`, `bot/emoticon/store.rs`)의 수동 SIEVE 캐시와 비동기 singleflight를 `cache::sieve::SieveCache`·`cache::flight::SingleFlight`로 교체하고, 프롬프트 가드(`platform/promptguard/cache.rs`, `guard.rs`)를 읽기 무경합 `ConcurrentSieveCache`와 동기 `SyncFlight`로 전환했습니다(리더 패닉 시 팔로워 1회 재병합으로 thundering herd 방지). Fallback delta: none.

## r1.0.34 - 2026-12-08

- **릴리즈 버전 범프:** `r1.0.33` 이후 추가 코드 변경 없이 요청에 따라 버전 번호를 `1.0.34`로 올렸습니다. Fallback delta: none.

## r1.0.33 - 2026-12-07

- **이모티콘(`!팩콘`) SQLite 상태 DB 편입 및 핫 패스 최적화:** 호스트 파일 경로(`EMOTICON_DIR`, `/app/state/emoticons`) 의존성과 `EMOTICON_WORK` 오프로드 스레드 풀을 제거하고, `0005_emoticon_packs.sql` 마이그레이션(`STRICT, WITHOUT ROWID` 메타데이터 테이블 + 콘텐츠 주소 지정 `emoticon_blobs` + `idx_emoticon_items_blob`)으로 이모티콘 데이터를 `chatbotrs-state.db`에 일원화했습니다. 적재 시 사전 트랜스코딩(`transcode::smaller`, APNG `acTL` 보존)으로 정본 127장 용량을 15MB → 3.89MB로 절감하고, zero-`unsafe` O(1) SIEVE 캐시·`AtomicU64` 리비전 확인·단일 읽기 스냅샷(`unchecked_transaction`)·취소 안전 Async SingleFlight·사전 포맷팅 캐시·라이브 동기화 중 `MissingBlob` 자동 리로드 재시도를 적용했습니다. `chat-bot sync-emoticons` 서브커맨드와 `chatbotrs-redeploy.sh --emoticons-dir`(심볼릭 링크·비일반 파일 사전 차단, `cp -RP`, 최소 권한, 시그널 정리 트랩)을 추가했습니다. Fallback delta: none.
- **크레이트 의존성(`iris-shared-h3`·`iris-shared-healthprobe`·`iris-client-rs` `0.3.0`, `iris-shared-logging` `0.2.1`, `serde_json` 보안 패치) 동기화 및 적대적 리뷰 결함 수정:** `claim_inbox.sql`에 `AND status = 'pending'` 방어 조건을 추가하고, `bot/quota/tests/properties.rs`를 독립 오라클·전체 `draw_operations` 행 대조(`48`케이스)·CA 픽스처(`startup.rs`/`startup.jsonl`)로 강화했으며, `DrawQuota`(`seal.sha256`, `COVERAGE.md`, `mutations/DoubleRefund.cfg`)와 `WebhookInbox{,Recovery}` 설명 및 검증 자산(`verify-tools.sh`)을 동기화했습니다. Fallback delta: none.
