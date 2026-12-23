# 웹훅 inbox의 lease 회수·재시도·수동 검토와 정산 펜싱

같은 파티션의 메시지 두 개, 선점 네 번, 시도 한도 두 번을 가정합니다. 여섯 불변식이 통과했습니다. 처리권을 가진 작업자도 임대가 끝나면 직접 정산할 수 없으며, 복구자는 저장된 증거에 따라 재시도와 수동 검토, 완료를 구분합니다.

동기화 커밋: 2bb5ec3647ab85ed374c3097c6b36f4dfcf79e0b

앱에서 프로필을 `chatbot_inbox::Settings`로 변환하고 수신함에서 검증합니다. `crates/service/src/lane.rs`는 작업자 대기가 끝나면 시작·만료·종료 경로 모두에서 대기열 표식을 한 번만 제거합니다. 마무리 예약은 정산 뒤에 반환합니다. 이미지 문맥은 기존과 동일한 마지막 8개를 검사하고 Vertex AI는 한 이벤트를 해석한 뒤에만 버퍼를 재사용합니다. 호출 증거와 불명 상태의 분류는 동일합니다.

`iris-shared-sqlitedb` 0.3.2는 읽기 풀에서 만료된 연결을 분리해 잠금 밖에서 닫는다. 단일 writer의 트랜잭션, 임시 데이터의 메모리 저장과 커밋 결과 분류는 유지한다.

`seal.sha256`이 모델·설정과 아래 대응표의 구현 파일과 고정 의존성 버전을 봉인한다. 봉인한 파일이 바뀌면 `verify-tools.sh formal`이 실패하므로, 대응을 다시 확인한 뒤 `formal --update-seal`로 갱신한다.

`crates/state/src/storage/webhook_inbox/queries/`의 SQL과 `crates/state/src/storage/webhook_inbox`, `crates/webhook-inbox/src`의 정산·복구를 대조합니다. 수락과 HTTP 응답은 [WebhookInbox](../WebhookInbox/COVERAGE.md), 이미지 할당량과 호출은 [DrawQuota](../DrawQuota/COVERAGE.md)에서 검사합니다. 이 모델은 원장, 발송 기록, 커서, 턴과 사용량의 조합을 메시지별 증거 값 하나로 나타냅니다. 하나의 메시지가 여러 실행 명령을 동시에 나타내지 않는다고 가정합니다.

## 실행

저장소 루트에서 실행한다.

```sh
TLC_WORKERS=2 bash scripts/ci/verify-tools.sh tlc verification/tla/WebhookInboxRecovery/WebhookInboxRecovery.tla
```

TLC 2.19에서 생성 상태 68,144,909개, 고유 상태 9,257,041개, 깊이 23, 남은 상태 0개로 종료 코드 0을 확인했습니다. 이전 모델의 고유 상태 수는 5,571,049개였습니다. `bash scripts/ci/verify-tools.sh formal`은 정상 설정과 변이 11개를 검사합니다. 구현 대조에는 아래 시험도 사용합니다.

```sh
cargo test --locked -p chatbot-service -p chatbot-state -p chatbot-inbox --lib -- storage::webhook_inbox::tests::recovery storage::webhook_inbox::tests::settle tests::recovery:: tests::diagnostics::
```

## 규칙과 위반 시 피해

| 규칙 | 보장하려는 내용과 피해 | 결과 |
|---|---|---|
| `TypeOK` | 변수 범위. | 통과 |
| `ClaimFollowsPartitionOrder` | `processing`인 행은 같은 파티션의 앞선 행이 모두 `completed`나 `manual_review`일 때만 있다. 아니면 앞 명령이 끝나기 전이나 재시도를 기다리는 동안 뒤 명령이 실행돼 답장 순서가 뒤바뀐다. `manual_review` 행은 운영 보류라 뒤 행을 막지 않는다. | 통과 |
| `RecoveryRespectsEvidence` | 복구 직후 상태를 복구 전 원장 증거·시도 수·대기 만료와 비교한다. 영구 실패나 결과 불명을 완료로 오인하거나 재시도하면 정산 기록이 사라지거나 중복 전송될 수 있다. | 통과 |
| `AttemptsBounded` | 미실행 반납이 시도 수를 돌려주고 소진된 행은 다시 선점되지 않아야 한다. 아니면 재시도 한도를 넘는다. | 통과 |
| `LiveClaimKeepsRow` | 살아 있는 처리권은 소유자가 정산하거나 임대가 끝날 때까지 유지됩니다. 다른 토큰으로 결과를 덮어쓰면 이 규칙을 위반합니다. | 통과 |
| `ExpiredCannotSettle` | 토큰이 같아도 임대가 끝난 작업자는 행의 상태를 바꿀 수 없습니다. 별도 복구 전이가 해당 행을 판정합니다. | 통과 |

## 코드와 모델의 대응

SQL의 기준 경로는 `crates/state/src/storage/webhook_inbox/queries/`, Rust 파일의 기준 경로는 저장소 루트다. 정산과 복구는 모두 `StateDb::write` 트랜잭션 하나이며 `update_retry_errors.sql` 메타데이터 갱신을 함께 한다.

| 동작 | 한 단계에 해당하는 소스 지점 |
|---|---|
| `Claim` | `crates/webhook-inbox/src/consume.rs`의 poll → `crates/state/src/storage/webhook_inbox.rs:Repository::claim` → `crates/state/src/storage/webhook_inbox/store.rs:claim`이 한 트랜잭션에서 `claim_candidates.sql`과 `claim_inbox.sql`을 실행한다. 파티션별로 `pending`·`processing` 행 중 `min(id)`인 선두가 `pending`일 때만 선점하고, `attempts`를 1 올리며 새 토큰(16바이트 난수)과 lease를 쓴다. `available_at`, 배치 한도, 빈 슬롯은 추상화해 언제든 선점할 수 있게 둔다. |
| `EvidenceProgress` | `0009_inbox_command_effect.sql`의 뷰, 질문 발송함, `chat_summary_deliveries`, 그림 원장, 팩콘 영수증을 추상화합니다. 저장한 답변은 `waiting`, 결과가 확인되지 않은 생성·발송은 `started`, 살아 있는 그림 예약은 `live`입니다. 수신자가 확인된 그림과 로컬에서 마칠 수 있는 답변·요약은 `done`입니다. 확정 거절은 `permanent`입니다. |
| `HandlerDone` | `crates/webhook-inbox/src/processing.rs`가 상위 작업과 등록된 자식 결과를 합칩니다. 결과 불명이 우선합니다. `crates/webhook-inbox/src/item.rs`는 실행 결과와 정산을 분리합니다. `crates/state/src/storage/webhook_inbox/settle.rs::command_decision`은 생성 증거가 불명확하거나 후속 저장이 남은 성공 보고를 검토 대상으로 바꿉니다. 작업 통계와 분석 기록은 정산에서 확정한 결과를 사용합니다. |
| `NotRun` | 처리기가 돌지 않은 경우다. 큐 거절이나 종료로 처리기가 돌지 않았으면 `crates/webhook-inbox/src/settle.rs`가 `Settlement::Unattempted`로 바꾼다(`unattempted`). claim 커밋 뒤 종료가 시작되면 `crates/webhook-inbox/src/consume.rs`의 `dispatch_claimed`가 남은 행을 띄우지 않고 `release_cancelled`로 `finalize(…, Outcome::Shutdown, false)`를 불러 같은 `unattempted` 정산을 한다. 강제 종료나 반납 대기 시간 초과면 정산 없이 lease 회수로 넘어간다. `crates/webhook-inbox/src/item.rs`의 `run`에서 큐 대기 시간이 이미 지났거나 대기 중 만료되면 `stale`이다. |
| `Settle` | `Repository::settle`은 `complete_inbox.sql`, `release_inbox_at.sql`, `defer_inbox_until.sql`, `manual_review_inbox.sql`에서 범위, 행 ID, 메시지 ID, 처리 토큰, `processing` 상태, `lease_until > now`를 확인합니다. 기한이 지난 소유자의 쓰기는 적용하지 않습니다. 증거 확인과 상태·메타데이터 갱신은 한 번의 쓰기 트랜잭션입니다. |
| `LeaseExpires` | 실행 중 언제든 임대가 끝날 수 있습니다. `lease_until == now`일 때 정산은 불가능하며, `select_expired_inbox.sql`의 `lease_until < now`가 참이 될 때 복구합니다. 모델에서 이 간격은 상태 변화가 없는 시간입니다. |
| `RecoverExpired` | `crates/webhook-inbox/src/maintain.rs`와 `crates/state/src/storage/webhook_inbox/recovery.rs`가 기한과 ID로 페이지를 이동합니다. `InboxDrawReconciler`는 살아 있는 예약을 제외하고 만료된 할당량을 정리합니다. `classify_inbox.sql`이 명령 상태를 읽고 `apply_inbox_recovery.sql`과 로컬 완료 처리가 같은 트랜잭션에서 실행됩니다. `waiting`과 `none`은 한도 안에서만 재시도합니다. |
| `SweepStalePending` | 오래된 대기 행은 `select_stale_inbox.sql`로 고릅니다. `started`, `permanent`, `waiting`은 수동 검토로 보냅니다. `none`은 대기 만료로 끝내고 `done`은 남은 로컬 처리를 함께 커밋합니다. |

## 모델과 구현의 차이

- 디코드 실패는 claim과 같은 트랜잭션 안에서 `manual_review`로 보낸다(`store.rs:claim`). 디코드 전이가 실패하면 claim 전체가 되돌려져 행은 시도 수 그대로 `pending`에 남는다. "동작 하나가 트랜잭션 하나"라는 모델 가정과 맞는다. 이 모델은 디코드 실패를 다루지 않는다.
- claim future가 결과를 받기 전에 버려지면 `ReleaseGuard`가 `release_claim_token.sql`을 높은 우선순위로 실행하고, 커밋 결과가 불명이면 같은 토큰으로 반납한다(`crates/state/src/storage/webhook_inbox.rs`). 반납이 실패하면 lease 회수가 처리한다. 모델 밖이다.
- `crates/provider/src/config/workers.rs`는 프로필에 없는 worker를 0으로 더한다.

## 검출력 확인

`mutations/*.cfg`의 각 설정이 의도한 한 속성에서 종료 12를 반환했다. `HeadPendingOnly`는 파티션 선두를, `RecoverLiveLease`는 살아 있는 처리권을 무시한다. `ReleaseWithoutToken`, `CompleteWithoutToken`, `ReviewWithoutToken`은 각각 재시도·성공·보류 정산에서 토큰 비교만 제거한다.

`FailedAsDone`은 팩콘 영구 실패를 완료 처리하고 `ReplayUnknown`은 결과 불명을 재시도한다. 둘 다 `RecoveryRespectsEvidence`를 위반한다. `RetryExhausted`는 복구에서 시도 소진을 무시해 세 번째 선점 시 `AttemptsBounded`를 위반한다. 아래는 원래 다섯 경합의 대표 경로다.

| 규칙 | 망가뜨린 경계 | 관찰한 결과 |
|---|---|---|
| `ClaimFollowsPartitionOrder` | `claim_candidates.sql`의 선두 집합을 `pending` 행만으로 계산한다. | A 선점 → B 선점. 깊이 3, 종료 12. |
| `LiveClaimKeepsRow` | `release_inbox_at.sql`에서 `claim_token = ?3`을 뺀다. | A 선점(t1) → lease 만료 → 복구로 `pending` → A 선점(t2) → t1 결과 `failed` → t1 정산이 t2가 쥔 행을 `pending`으로. 깊이 7, 종료 12. |
| `LiveClaimKeepsRow` | `manual_review_inbox.sql`에서 `claim_token = ?3`을 뺀다. | 같은 순서에서 t1의 `unknown` 정산이 t2가 쥔 행을 `manual_review`로. 깊이 7, 종료 12. |
| `LiveClaimKeepsRow` | `complete_inbox.sql`에서 `claim_token = ?3`을 뺀다. | 같은 순서에서 t1의 `success` 정산이 t2가 쥔 행을 `completed`로. 깊이 7, 종료 12. |
| `LiveClaimKeepsRow` | 살아 있는 임대를 `RecoverLiveLease`로 회수합니다. | 종료 12 |
| `ExpiredCannotSettle` | `SettleExpired`가 만료된 토큰으로 직접 정산합니다. | 종료 12 |
| `RecoveryRespectsEvidence` | `DropWaiting`이 대기 기한을 넘긴 미완료 건을 완료합니다. | 종료 12 |
| `RecoveryRespectsEvidence` | `FinishWaiting`이 재개할 수 있는 미완료 건을 완료합니다. | 종료 12 |

## 범위와 한계

- 파티션 하나, 메시지 2개, 선점 4번, 시도 한도 2다(시험용 프로필 값은 6, `crates/provider/src/config/testdata/stack-worker-profile.json:10`). 진행성(모든 행이 끝남)은 검사하지 않는다.
- 과거 모델의 반례는 만료된 실행이 뒤늦게 그림을 시작하는 순서였습니다. 현재 구현은 예약, 유료 검색, 이미지 생성 직전의 쓰기, 멘션 전과 이미지 발송 전의 읽기에서 수신함과 그림 처리권을 검사합니다. 이 모델은 네트워크 호출 자체를 원자적 동작으로 가정하지 않습니다. 최종 확인 직후 임대가 만료되거나 프로세스가 종료되는 경우까지 외부 인계 횟수를 증명하지 않습니다.
- `Reconcile`은 같은 트랜잭션 안의 증거와 변경된 행 상태를 비교한다. `live` 제외는 전이의 전제다. 모델은 증거 하나로 분류한 결과를 입력받으므로 두 원장 동시 존재 시 SQL의 우선순위, 사유 문자열, payload 정리까지 검증하지 않는다. 실제 판정은 `crates/state/src/storage/webhook_inbox/tests/recovery.rs`와 `settle.rs`의 시험으로 확인한다.
- 디코드 실패, 선점 오류 뒤 `release_claim_token.sql` 반납, 종료 행 정리, `crates/state/src/storage/webhook_inbox/resolution.rs:resolve_dead`는 모델에 없다. `resolve_dead`는 메타데이터를 `closed_without_replay`로 표시하고 대기 답장을 막을 뿐 행을 되살리지 않는다. `completed`·`manual_review` 행을 `pending`이나 `processing`으로 되돌리는 SQL이 없다는 것은 코드를 읽어 확인했다.
- `apply_inbox_recovery.sql`에 넘기는 `available_at`·`terminal_at`은 벽시계 값이다. 트랜잭션 시각과 다를 수 있지만 상태 판정에는 쓰이지 않는다.
- 위 파일이나 `shared-rs` `sqlitedb` 버전이 바뀌면 각 동작의 트랜잭션 경계와 SQL 조건을 다시 확인한다. 기본 설정의 통과와 위 변이의 위반을 다시 확인한 뒤에만 동기화 커밋을 옮긴다.

## 팩콘 영수증과 복구 판정

`classify_inbox.sql`은 기존 draw 증거 외에 `emoticon_command_replies`를 같은 복구 트랜잭션에서 읽습니다. 팩콘의 `prepared`는 기존 `none`처럼 재처리 후보이고, `handoff_completed`는 `done`, `outcome_unknown`은 `started`처럼 분류합니다. 팩콘 `failed`는 `permanent`로 분리해 시도 수나 대기 만료에 관계없이 수동 검토로 보내는지 검사합니다. draw의 `failed`는 기존대로 `done`입니다. 실제 분류와 사유는 `crates/state/src/storage/webhook_inbox/tests/recovery.rs::emoticon_receipts_preserve_prepared_delivered_unknown_and_permanent_results`가 검증합니다. 선택한 이미지와 요청 ID의 보존은 [EmoticonReceipt](../EmoticonReceipt/COVERAGE.md)와 `crates/service/src/tests/emoticon.rs`에서 따로 검사합니다.

복구 후보 선택, 살아 있는 lease 제외, 토큰·lease·시도 수 펜싱과 단일 writer 트랜잭션 경계는 그대로입니다. 명령 전송 실패의 `Failed`·`Permanent`·`Unknown` 보고와 중단된 발송의 `Unknown` 보고는 기존 `HandlerDone` 결과 집합에 포함됩니다. 보내기 전에 팩콘 영수증을 읽거나 저장하지 못한 실행은 `Failed`로 보고합니다. 이때 증거는 `none`이며 모델은 `none`에서 `failed` 보고를 이미 허용합니다. `crates/service/src/tests/emoticon.rs`의 `an_unreadable_receipt_before_any_send_is_retried`와 `an_unstored_selection_before_any_send_is_retried_and_then_sent_once`가 이 보고와 재실행 뒤 한 번 발송을 검사합니다.

## r1.0.45 구현 대조

보류 중인 이미지 작업의 세션 조회 실패는 예약 전에 끝납니다. 발송의 실패·영구 거절·결과 불명은 기존 `HandlerDone` 결과에 대응합니다. 세션 초기화·감사 기록과 0004 이전 이미지의 복원은 이 모델의 증명 범위 밖입니다. `crates/service/src/reply.rs`의 `delivery_outcome`과 `crates/features/src/irisreply/transport.rs`의 인계 전 충돌 판정을 검증 대상에 포함했습니다.

## r1.0.46 구현 대조

당시 그림 잠금과 세션 판단은 예약보다 앞에서 실행됐습니다. 현행 예약 인계와 저장 증거는 아래 대조를 따릅니다.

## 1a76e37e 기준 작업 트리의 복구 경계

`711c1587` 이후의 변경을 `1a76e37e` 및 현재 작업 트리와 대조했습니다. 아직 커밋되지 않은 구현은 `seal.sha256`과 함께 확인합니다.

| 증거 | 실제 판단 근거 | 복구 시 처리 |
|---|---|---|
| `none` | 생성·발송 시작 증거가 없는 요청, 미발송이 확인돼 해제된 작업 | 한도 안에서 재시도합니다. 대기 기한이 지난 경우 폐기합니다. |
| `live` | 아직 유효한 그림 예약 또는 진행 중인 그림 호출 | 행을 건드리지 않고 다음 후보로 이동합니다. |
| `started` | 생성 중 연결 단절, 확인되지 않은 이미지·요약 인계, 임대 만료 후 남은 유료 검색 기록 | 재생성하지 않고 수동 검토로 보냅니다. 이미지 생성 전의 예약 환불과 검색 결과 분류는 별개입니다. |
| `waiting` | 인계 시작 증거가 없는 저장 답변, 인계됐지만 턴·사용량 확인이 필요한 답변 | 저장된 작업만 재개합니다. 대기 기한이나 시도 한도를 넘으면 검토로 보냅니다. |
| `done` | 확인된 이미지 인계, 반영된 커서, 확정된 요약 영수증, 세션·턴·사용량이 일치하는 전달 완료 답변 | 필요한 커서 반영과 발송함 정리를 같은 쓰기 트랜잭션 안에서 마칩니다. |
| `permanent` | 팩콘 실패, 제공자의 명시적 거절, 요약 인계 거절, 차단된 발송함, 긴 글 오류 안내 | 영구 실패로 남깁니다. 긴 글은 고유 요청 ID가 일치할 때만 구버전 안내로 복구합니다. |

`ExpiredCannotSettle`은 상태 변경을 검사합니다. 실제 토큰·메시지 ID 대조, 잔여 본문, 트랜잭션 롤백, 영수증과 사용량의 사용자·금액 대조는 SQLite 시험에서 확인합니다. `crates/service/src/tests/recovery`는 생성 중 임대 상실, 전송 여부가 갈리는 경우와 커서 저장 재개를 다룹니다. `crates/quota/src/tests/command_migration.rs`는 구버전 변환을 다룹니다. `crates/webhook-inbox/src/tests/diagnostics.rs`는 저장소가 판정을 바꿨을 때 시도 횟수와 분석 결과를 확인합니다. 이 시험은 외부 제공자의 과금이나 네트워크 단절 뒤 실제 인계 횟수를 보증하지 않습니다.

`permanent`에 해당하는 공급자 거절은 `crates/provider/src/ai/attempt.rs`의 모든 시도와 응답 헤더, `crates/provider/src/ai/generator.rs`의 이전 작업 여부를 함께 봅니다. 시간 초과 뒤 보조 요청만 거절되거나, 검색·보정 요청 전에 이미 외부 작업이 있었거나, HTTP 성공 뒤 스트림에 4xx가 실렸다면 `started`에 해당합니다. 모형은 HTTP 응답을 해석하지 않습니다. 이 구분은 제공자별 실제 응답 형식의 로컬 시험과 `crates/commands/src/answer/tests/generation.rs`에서 확인합니다. `crates/provider/src/ai/exchange.rs`의 `read_error_body`는 오류 본문을 5초까지만 기다립니다. 본문이 멈춰도 받은 HTTP 상태로 판정하므로 재시도하지 않는 4xx는 `permanent`에 해당합니다.

[0009 이행](../../../docs/current/runbooks/webhook-inbox.md)은 최초 거절이 확인되는 대기 행을 보존합니다. 구버전의 그림 예약·해제 기록만으로는 검색이 실행되었는지 알 수 없어 모호한 행은 수동 검토로 전환합니다. 구버전의 자료 변환과 종단 본문 삭제도 모형 밖이며, 두 번 다시 여는 DB 시험에서 결과와 단일 환불을 확인합니다.

### 실행 정보의 소유권

`crates/observability/src/analytics/attempt.rs`와 `crates/platform/src/inbox_status.rs`가 관측 자료와 영구 사유 이름을 정의합니다. 병렬 시도와 재시도 판단은 `crates/provider/src/ai/attempt.rs`, 토큰·기한 확인과 종결은 `crates/state/src/storage/webhook_inbox`가 담당합니다. 단일 writer의 시각과 커밋 결과는 `crates/platform/src/sqlite.rs`에서 전달합니다.

`crates/session/src/planning.rs`의 비영속 계획을 복구 근거로 쓰지 않습니다. 응답이나 그림이 저장되기 전에 재시작한 경우 영수증과 현재 임대로 판정합니다. 진행 중인 그림과 재선택한 세션, 다시 색인할 세션의 경합은 `crates/service/src/tests/recovery/draw.rs`에서 확인합니다. 0011의 선택 세대와 0012의 인덱스와 미완료 답변 뷰, 주기 정리의 조회·삭제 비용은 이 모형의 상태 공간에 포함하지 않습니다.

### 외부 작업 직전과 복구 시점

`crates/service/src/reply.rs`에서 이미지 전송 표식 저장을 마치기 전에 쓰기 권한을 기다리다 중단되면 아직 발송을 시도하지 않았습니다. 프로필과 종목 카드가 표식을 기록한 뒤의 중단은 결과 불명으로 유지합니다. 기록을 시작한 뒤 호출자가 사라지는 경합에서도 `crates/state/src/storage/webhook_inbox/settle.rs`가 영속 증거를 다시 확인합니다. 이는 각각 `none`과 `started` 증거로 구분합니다.

실행 중인 요약 영수증은 `started`, 전송을 확인해 커서만 남은 경우와 저장한 답변을 반영할 수 있는 경우는 `waiting`입니다. 대기 안내가 다음 입력에 섞여 같은 요약을 다시 발송하지 않는지, 목록에서 세션이 사라져도 기존 답변을 반영할 자리를 보호하는지는 `crates/service/src/tests/recovery/{receipts,draw,delivery}.rs`에서 확인합니다. 모델은 안내문이나 자릿수 자체를 해석하지 않습니다.

## r1.0.50에서의 발송 승인과 정산

`EvidenceProgress`는 입력 가능한 증거를 넓게 허용합니다. 그 증거를 누가 기록했는지와 승인 후 실제 발송까지의 구간은 [ReplyOwnership](../ReplyOwnership/COVERAGE.md)에서 분리해 검사합니다. 기존 복구 모델의 증거 범위와 시도 한도를 유지합니다.

실행 경로의 답변·요약 영수증, 턴 추가, 팩콘 전이는 쓰기 트랜잭션에서 메시지와 처리권을 다시 대조합니다. 복구 작업은 영속 증거와 현재 복구 권한을 사용합니다. 질문 전송 확인 뒤 호출자가 중단돼도 `crates/webhook-inbox/src/processing.rs`와 `crates/service/src/lane.rs`가 등록된 정산 결과를 기다립니다. 긴 사용량 쓰기 대기로 정리 예산을 넘지 않도록 접수 기한을 제한합니다. 이행 전에는 `verify-state-backup`에서 수신함의 미처리 작업을 확인합니다. 백업의 정합성과 0009의 변환 자체는 Rust 시험에서 별도로 다룹니다.

`crates/webhook-inbox/src/consume.rs`는 강제 종료 신호가 오면 대기 중인 선점 조회를 우선 취소합니다. 읽기 풀에 여유가 생긴 뒤 새 처리권을 얻고 아무도 작업하지 않는 상황을 `crates/webhook-inbox/src/tests/shutdown.rs`에서 재현했습니다. 수정 전에는 시도 횟수 1인 `processing`, 수정 후에는 시도 횟수 0인 `pending`으로 남습니다. 모델은 읽기 풀 포화와 종료 시간 자체를 다루지 않습니다.

명령별 안내와 요약에서 제외하는 문구는 같은 방별 게시본을 참조합니다. 0013 이관으로 추가한 방별 안내 해시는 진행 안내를 보내기 전에 기록하며, 요약 생성이나 발송을 증명하는 자료로 쓰지 않습니다. 안내의 유효 기간이 충분하면 읽기 한 번으로 확인합니다. 0013 이관 당시 커서나 `sending`·`confirmed` 기록이 있던 방을 고정합니다. 첫 게시본의 안내를 이관 시점까지의 대화와 대조하며, 다른 사용자가 먼저 요약하거나 이후 커서가 생겨도 이관 대상은 변하지 않습니다. 대조 기한이 지나면 안내 갱신마다 이관 당시의 방 ID를 최대 64개씩 삭제합니다. 커서 버전이 같고 미확인 전송의 범위와 같거나 그 안에 속하면 생성을 보류합니다. 원본의 메시지 번호가 초기화된 경우에는 별도 기준을 적용합니다.

모델에서 발송이 시작된 원본은 `started`, 확인을 마치고 커서만 남은 원본은 `waiting`입니다. 별도 요청이 안내를 제외한 뒤 보류되는 경우는 그 요청에 유료 작업을 추가하지 않습니다. 수신함의 선점·복구, 인계 및 완료 전이는 동일합니다. `ReplayUnknown`과 `FinishWaiting` 반례로 기존 증거 판정 조건을 확인합니다. 문구 일치, 7일 조회 기한, 저장소 번호 재설정과 SQL의 검색 계획은 모델 밖입니다. `crates/commands/src/chatstats/tests/notices.rs`와 `tests/summary_job.rs`에서 0012 DB를 이관한 첫 요청, 게시 변경 전후와 추가 사용자 입력, 범위가 줄어든 재시도, 쓰기 경합과 만료 정리를 확인합니다.

`crates/features/src/irisreply/delivery.rs`는 전송 확인을 접수 시점부터 35초까지 기다리고, 상태 조회를 재시도해도 같은 기한을 씁니다. 기한 안에 확인하지 못한 답장은 전처럼 다시 보내지 않고 `Unknown`으로 보고합니다. 멘션 모음은 전처럼 사용자의 다음 메시지에서 같은 요청 ID로 다시 보냅니다. `crates/draw/src/controller/job.rs`는 그림 앞에 보내는 멘션을 10초까지만 기다립니다. 모델은 대기 시간과 조회 횟수를 다루지 않으므로 `HandlerDone`의 결과 집합과 복구 전이는 그대로입니다.

`crates/features/src/irisreply/failure.rs`는 Iris가 접수를 거절한 429를 같은 요청 ID로 최대 7번까지 보냅니다. 끝까지 거절되면 전처럼 `Unknown`으로 보고하므로 명령을 다시 실행하지 않고 수동 검토로 보냅니다. `crates/features/src/irisreply/delivery.rs`는 429를 받은 답장이 그 뒤 연결 거절, Iris의 `failed` 응답, 인계 직전의 승인 거절처럼 `Failed`에 해당하는 오류로 끝나도 `Unknown`으로 보고합니다. 승인 거절은 처리권 조회에 실패해도 생기므로 예외로 두지 않습니다. `crates/draw/src/controller/job.rs`의 10초 제한은 그림 앞에 보내는 멘션의 재전송도 끊으며, 이때는 `Unknown`입니다. 모델은 전송 횟수와 대기 시간을 다루지 않으므로 `HandlerDone`의 결과 집합과 복구 전이는 그대로입니다.

`crates/features/src/irisreply/delivery.rs`는 접수 재전송 횟수와 접수 뒤 상태 조회의 재시도 횟수를 따로 셉니다. 전송은 전처럼 최대 7번이고 조회 재시도는 접수 시점부터 35초 안에서 끝나며, 확인하지 못한 답장은 전처럼 `Unknown`으로 보고합니다. 모델은 전송 횟수, 조회 횟수와 대기 시간을 다루지 않으므로 `HandlerDone`의 결과 집합과 복구 전이는 그대로입니다.
