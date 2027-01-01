# 웹훅 inbox의 lease 회수·재시도·수동 검토와 정산 펜싱

같은 파티션의 메시지 두 개, 선점 네 번, 시도 한도 두 번을 가정합니다. 여섯 불변식이 통과했습니다. 처리권을 가진 작업자도 임대가 끝나면 직접 정산할 수 없으며, 복구자는 저장된 증거에 따라 재시도와 수동 검토, 완료를 구분합니다.

동기화 커밋: 3eaec2618370ab908683ac60845017f5856bdc80

자식 작업 차단에 실패하거나 기한을 넘겨 수신함 종료가 미뤄져도 `crates/webhook-inbox/src/item.rs`는 작업자를 기다리는 동안과 확보한 직후에 런타임 중지를 확인합니다. 실행 전이면 `NotRun`의 `unattempted`로 반납하고 실행 중이면 기존 정산을 따릅니다. `consume.rs`의 선점 조회부터 `item.rs`의 실행 시작 또는 반납 정산까지 추적합니다. `chatbot/src/app/close.rs`는 차단 실패 시 전체 종료 기한 안에서 작업자 종료 예산을 한 번 더 배정해 반납을 기다립니다. 반납 기한이 지나면 차단 오류와 함께 보고합니다. 실제 종료 시간은 모델 밖이며 `chatbot/src/app/tests/drains.rs`에서 작업자 하나와 서로 다른 두 파티션으로 종료 직후의 시도 횟수를 확인합니다. `crates/webhook-inbox/src/tests/dispatch.rs`에서 정산 지연과 재호출을 검사합니다.

종료 중 핸들러 실행 전에 반납이나 만료 처리가 실패하면 `shared.rs`의 `close`는 작업자가 멈춘 뒤에도 `CloseError::Settlement`를 반환합니다. 종료를 다시 호출해도 이 오류를 유지합니다. 앱은 작업자 대기 기한 초과와 구별하여 자식 작업과 출력, 공유 자원 정리를 계속합니다. 정산 트랜잭션과 처리권 검사는 같습니다. 모델 밖인 반납 대기 취소와 기한 이후의 오류는 `cancelled_release_preserves_a_late_refund_failure_on_close`, 두 만료 경로는 `failed_predispatch_settlements_only_affect_overlapping_shutdown`, 자원 정리는 `failed_refunds_survive_close_retries_without_blocking_cleanup`에서 확인합니다.

강제 종료가 선점 조회를 중단하거나 선점한 묶음의 반납을 건너뛰면 처리권 반환을 확인할 수 없어 재호출 때도 정산 오류가 남습니다. 실행 중인 핸들러만 기한을 넘겼다면 정산 완료 뒤 정상 종료할 수 있습니다. 이 구분은 `crates/webhook-inbox/src/tests/shutdown.rs`에서 임시 DB로 검사합니다.

Iris 준비를 확인하기 전에는 `Claim`을 시작하지 않습니다. 쓰기 트랜잭션 안에서도 준비 여부를 확인하며, 선점 후 실행 직전에 준비가 풀리면 `NotRun`을 거쳐 원래 대기 시각으로 반납합니다. `RecoverExpired`와 `SweepStalePending`은 계속 실행합니다. 준비 확인을 기다리는 시간은 모델 밖입니다.
생성이 끝날 때 전송 중인 진행 안내의 불확실성은 본답을 저장하기 전까지 보존합니다. 본답이 저장되면 `waiting` 증거를 따르며, 본답 발송 중단이나 부분 전송은 여전히 결과 불명입니다.
진행 안내 자체는 복구 때 다시 시작하지 않습니다. 명령 하나의 증거를 나타내는 모델의 범위는 그대로이며 `crates/service/src/tests/recovery/question/progress.rs`에서 안내 취소와 본답 재개를 대조합니다.

앱에서 프로필을 `chatbot_inbox::Settings`로 변환하고 수신함에서 검증합니다.
`crates/service/src/lane.rs`는 작업자 대기가 끝나면 시작·만료·종료 경로 모두에서 대기열 표식을 한 번만 제거합니다.
정산과 유료 작업 슬롯 반환을 마친 뒤 마무리 예약을 돌려주고 부모에게 결과를 알립니다. 예약을 잡지 못한 거절은 다른 작업의 예약을 돌려주지 않습니다.
`HandlerDone`은 작업을 중단하려 한 시점이 아니라 합류 후 보고를 합친 결과를 받습니다. 강제 종료 중 정상 반환한 작업은 재시도로 바꾸지 않습니다. 주식 조회 실패 안내도 발송을 맡은 작업에 귀속하며 영구 거절과 불명은 각각 `permanent`, `unknown`으로 남깁니다. 마지막 실행과 취소 요청의 경합은 모델 밖입니다. `crates/webhook-inbox/src/tests/shutdown.rs`에서 SQLite 완료·수동 검토 행을, `crates/service/src/tests/handlers.rs`에서 전송 도중 취소된 안내의 귀속을 대조합니다.
실행 전 폐기나 유료 작업 슬롯 반환 중 패닉은 원래 정산 사유를 바꾸지 않습니다. 정산 콜백과 부모에게 전달되는 결과, 후속 작업의 예약 가능 여부를 `crates/service/src/lane/tests.rs`에서 검사합니다. 임대 회수와 영속 기록 분류의 전이는 그대로입니다.
`chatbot/src/app/assemble.rs`에서 자식 작업 시작 차단을 수신함 종료보다 앞에 둡니다. 차단 확인이 늦어져도 임대 만료와 선점 토큰 검사는 그대로 적용합니다. 종료 순서와 재호출은 모델 밖이며 앱의 `close`와 `drains` 시험에서 확인합니다.
이미지 문맥은 기존과 동일한 마지막 8개를 검사하고 Vertex AI는 한 이벤트를 해석한 뒤에만 버퍼를 재사용합니다.
`crates/vertex-ai/src/lib.rs`는 이 해석을 `iris-shared-llm`에 맡깁니다. OpenAI와 Claude 역시 같은 크레이트에서 이름 있는 SSE 이벤트를 읽습니다. 응답 해석을 옮겨도 전송 전 실패와 전송 후 불확실한 결과는 구분하며, 유료 호출의 시작 기록과 복구 분류, 시도 횟수는 바뀌지 않습니다.
호출 증거와 불명 상태의 분류는 동일합니다.

`iris-shared-sqlitedb` 0.3.3은 읽기·쓰기 연결의 SQL 문 캐시를 256개로 맞춘다. 만료된 선점의 복구와 정산은 기존과 같은 트랜잭션에서 처리하고, 선점 토큰과 임대 기한을 확인한다.

`seal.sha256`이 모델·설정과 아래 대응표의 구현 파일과 고정 의존성 버전을 봉인한다. 봉인한 파일이 바뀌면 `verify-tools.sh formal`이 실패하므로, 대응을 다시 확인한 뒤 `formal --update-seal`로 갱신한다.

`crates/state/src/storage/webhook_inbox/queries/`의 SQL과 `crates/state/src/storage/webhook_inbox`, `crates/webhook-inbox/src`의 정산·복구를 대조합니다.
수락과 HTTP 응답은 [WebhookInbox](../WebhookInbox/COVERAGE.md), 이미지 할당량과 호출은 [DrawQuota](../DrawQuota/COVERAGE.md)에서 검사합니다.
이 모델은 원장, 발송 기록, 커서, 턴과 사용량의 조합을 메시지별 증거 값 하나로 나타냅니다.
하나의 메시지가 여러 실행 명령을 동시에 나타내지 않는다고 가정합니다.

## 실행

저장소 루트에서 실행한다.

```sh
TLC_WORKERS=2 bash scripts/ci/verify-tools.sh tlc verification/tla/WebhookInboxRecovery/WebhookInboxRecovery.tla
```

TLC 2026.12.16(tla2tools 1.8.0)에서 생성 상태 83,363,999개, 고유 상태 10,040,221개, 깊이 25, 남은 상태 0개로 종료 코드 0을 확인했습니다.
[미실행 정산과 증거 전이](#미실행-정산과-증거-전이)를 코드에 맞추기 전에는 생성 상태 69,949,389개, 고유 상태 9,257,041개, 깊이 23이었습니다.
그 전에 [증거별 보고 결과](#증거별-보고-결과)를 넓힐 때는 고유 상태 수와 깊이가 그대로였고, 생성 상태만 68,144,909개에서 `done`을 넓힌 뒤 69,209,149개를 거쳐 69,949,389개로 늘었습니다.
그보다 앞선 모델의 고유 상태 수는 5,571,049개였습니다.
`bash scripts/ci/verify-tools.sh formal`은 정상 설정과 변이 11개를 검사합니다.
구현 대조에는 아래 시험도 사용합니다.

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

SQL의 기준 경로는 `crates/state/src/storage/webhook_inbox/queries/`, Rust 파일의 기준 경로는 저장소 루트다.
정산과 복구는 모두 `StateDb::write` 트랜잭션 하나이며 `update_retry_errors.sql` 메타데이터 갱신을 함께 한다.

| 동작 | 한 단계에 해당하는 소스 지점 |
|---|---|
| `Claim` | `crates/webhook-inbox/src/consume.rs`의 poll → `crates/state/src/storage/webhook_inbox/repository.rs:Repository::claim` → `crates/state/src/storage/webhook_inbox/store.rs:claim`이 한 트랜잭션에서 `claim_candidates.sql`과 `claim_inbox.sql`을 실행한다. 파티션별로 `pending`·`processing` 행 중 `min(id)`인 선두가 `pending`일 때만 선점하고, `attempts`를 1 올리며 새 토큰(16바이트 난수)과 lease를 쓴다. `available_at`, 배치 한도, 빈 슬롯은 추상화해 언제든 선점할 수 있게 둔다. |
| `EvidenceProgress` | `0009_inbox_command_effect.sql`의 뷰, 질문 발송함, `chat_summary_deliveries`, 그림 원장, 팩콘 영수증을 추상화합니다. 저장한 답변은 `waiting`, 결과가 확인되지 않은 생성·발송은 `started`, 살아 있는 그림 예약은 `live`입니다. 수신자가 확인된 그림과 로컬에서 마칠 수 있는 답변·요약은 `done`입니다. 확정 거절은 `permanent`입니다. 미발송이 확인된 작업은 `started`에서 `none`으로, 세션과 함께 취소된 답변은 이전 증거에서 `done`으로 [바뀝니다](#미실행-정산과-증거-전이). |
| `HandlerDone` | `crates/webhook-inbox/src/processing.rs`가 상위 작업과 등록된 자식 결과를 합칩니다. 결과 불명이 우선합니다. `crates/webhook-inbox/src/item.rs`는 실행 결과와 정산을 분리합니다. `crates/state/src/storage/webhook_inbox/settle.rs::command_decision`은 생성 증거가 불명확하거나 후속 저장이 남은 성공 보고를 검토 대상으로 바꿉니다. 작업 통계와 분석 기록은 정산에서 확정한 결과를 사용합니다. 증거마다 나올 수 있는 결과는 [아래](#증거별-보고-결과)에 정리했습니다. |
| `NotRun` | 처리기가 돌지 않은 경우다. 큐 거절이나 종료로 처리기가 돌지 않았으면 `crates/webhook-inbox/src/settle.rs`가 `Settlement::Unattempted`로 바꾼다(`unattempted`). claim 커밋 뒤 종료가 시작되면 `crates/webhook-inbox/src/consume.rs`의 `dispatch_claimed`가 남은 행을 띄우지 않고 `release_cancelled`로 `finalize(…, Outcome::Shutdown, false)`를 불러 같은 `unattempted` 정산을 한다. 강제 종료나 반납 대기 시간 초과면 정산 없이 lease 회수로 넘어간다. `crates/webhook-inbox/src/item.rs`의 `run`에서 큐 대기 시간이 이미 지났거나 대기 중 만료되면 `stale`이다. |
| `Settle` | `Repository::settle`은 `complete_inbox.sql`, `release_inbox_at.sql`, `defer_inbox_until.sql`, `manual_review_inbox.sql`에서 범위, 행 ID, 메시지 ID, 처리 토큰, `processing` 상태, `lease_until > now`를 확인합니다. 기한이 지난 소유자의 쓰기는 적용하지 않습니다. 증거 확인과 상태·메타데이터 갱신은 한 번의 쓰기 트랜잭션입니다. `unattempted`도 `command_decision`을 거치므로 증거에 따라 [완료나 수동 검토로 끝날 수 있습니다](#미실행-정산과-증거-전이). |
| `LeaseExpires` | 실행 중 언제든 임대가 끝날 수 있습니다. `lease_until == now`일 때 정산은 불가능하며, `select_expired_inbox.sql`의 `lease_until < now`가 참이 될 때 복구합니다. 모델에서 이 간격은 상태 변화가 없는 시간입니다. |
| `RecoverExpired` | `crates/webhook-inbox/src/maintain.rs`와 `crates/state/src/storage/webhook_inbox/recovery.rs`가 기한과 ID로 페이지를 이동합니다. `InboxDrawReconciler`는 살아 있는 예약을 제외하고 만료된 할당량을 정리합니다. `classify_inbox.sql`이 명령 상태를 읽고 `apply_inbox_recovery.sql`과 로컬 완료 처리가 같은 트랜잭션에서 실행됩니다. `waiting`과 `none`은 한도 안에서만 재시도합니다. |
| `SweepStalePending` | 오래된 대기 행은 `select_stale_inbox.sql`로 고릅니다. `started`, `permanent`, `waiting`은 수동 검토로 보냅니다. `none`은 대기 만료로 끝내고 `done`은 남은 로컬 처리를 함께 커밋합니다. |

## 모델과 구현의 차이

- 디코드 실패는 claim과 같은 트랜잭션 안에서 `manual_review`로 보낸다(`store.rs:claim`).
  디코드 전이가 실패하면 claim 전체가 되돌려져 행은 시도 수 그대로 `pending`에 남는다.
  "동작 하나가 트랜잭션 하나"라는 모델 가정과 맞는다.
  이 모델은 디코드 실패를 다루지 않는다.
- claim future가 결과를 받기 전에 버려지면 `ReleaseGuard`가 `release_claim_token.sql`을 높은 우선순위로 실행하고, 커밋 결과가 불명이면 같은 토큰으로 반납한다(`crates/state/src/storage/webhook_inbox/repository.rs`).
  반납이 실패하면 lease 회수가 처리한다.
  모델 밖이다.
- `crates/provider/src/config/workers.rs`는 프로필에 없는 worker를 0으로 더한다.

## 검출력 확인

`mutations/*.cfg`의 각 설정이 의도한 한 속성에서 종료 12를 반환했다.
`HeadPendingOnly`는 파티션 선두를, `RecoverLiveLease`는 살아 있는 처리권을 무시한다.
`ReleaseWithoutToken`, `CompleteWithoutToken`, `ReviewWithoutToken`은 각각 재시도·성공·보류 정산에서 토큰 비교만 제거한다.

`FailedAsDone`은 팩콘 영구 실패를 완료 처리하고 `ReplayUnknown`은 결과 불명을 재시도한다.
둘 다 `RecoveryRespectsEvidence`를 위반한다.
`RetryExhausted`는 복구에서 시도 소진을 무시해 세 번째 선점 시 `AttemptsBounded`를 위반한다.
아래는 원래 다섯 경합의 대표 경로다.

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
- 과거 모델의 반례는 만료된 실행이 뒤늦게 그림을 시작하는 순서였습니다.
  현재 구현은 예약, 유료 검색, 이미지 생성 직전의 쓰기, 멘션 전과 이미지 발송 전의 읽기에서 수신함과 그림 처리권을 검사합니다.
  이 모델은 네트워크 호출 자체를 원자적 동작으로 가정하지 않습니다.
  최종 확인 직후 임대가 만료되거나 프로세스가 종료되는 경우까지 외부 인계 횟수를 증명하지 않습니다.
- `Reconcile`은 같은 트랜잭션 안의 증거와 변경된 행 상태를 비교한다.
  `live` 제외는 전이의 전제다.
  모델은 증거 하나로 분류한 결과를 입력받으므로 두 원장 동시 존재 시 SQL의 우선순위, 사유 문자열, payload 정리까지 검증하지 않는다.
  실제 판정은 `crates/state/src/storage/webhook_inbox/tests/recovery.rs`와 `settle.rs`의 시험으로 확인한다.
- 디코드 실패, 선점 오류 뒤 `release_claim_token.sql` 반납, 종료 행 정리, `crates/state/src/storage/webhook_inbox/resolution.rs:resolve_dead`는 모델에 없다.
  `resolve_dead`는 메타데이터를 `closed_without_replay`로 표시하고 대기 답장을 막을 뿐 행을 되살리지 않는다.
  `completed`·`manual_review` 행을 `pending`이나 `processing`으로 되돌리는 SQL이 없다는 것은 코드를 읽어 확인했다.
- `apply_inbox_recovery.sql`에 넘기는 `available_at`·`terminal_at`은 벽시계 값이다. 트랜잭션 시각과 다를 수 있지만 상태 판정에는 쓰이지 않는다.
- 위 파일이나 `shared-rs` `sqlitedb` 버전이 바뀌면 각 동작의 트랜잭션 경계와 SQL 조건을 다시 확인한다. 기본 설정의 통과와 위 변이의 위반을 다시 확인한 뒤에만 동기화 커밋을 옮긴다.

## 팩콘 영수증과 복구 판정

`classify_inbox.sql`은 기존 draw 증거 외에 `emoticon_command_replies`를 같은 복구 트랜잭션에서 읽습니다.
팩콘의 `prepared`는 기존 `none`처럼 재처리 후보이고, `handoff_completed`는 `done`, `outcome_unknown`은 `started`처럼 분류합니다.
팩콘 `failed`는 `permanent`로 분리해 시도 수나 대기 만료에 관계없이 수동 검토로 보내는지 검사합니다.
draw의 `failed`는 기존대로 `done`입니다.
실제 분류와 사유는 `crates/state/src/storage/webhook_inbox/tests/recovery.rs::emoticon_receipts_preserve_prepared_delivered_unknown_and_permanent_results`가 검증합니다.
선택한 이미지와 요청 ID의 보존은 [EmoticonReceipt](../EmoticonReceipt/COVERAGE.md)와 `crates/service/src/tests/emoticon.rs`에서 따로 검사합니다.

복구 후보 선택, 살아 있는 lease 제외, 토큰·lease·시도 수 펜싱과 단일 writer 트랜잭션 경계는 그대로입니다.
명령 전송 실패의 `Failed`·`Permanent`·`Unknown` 보고와 중단된 발송의 `Unknown` 보고는 기존 `HandlerDone` 결과 집합에 포함됩니다.
보내기 전에 팩콘 영수증을 읽거나 저장하지 못한 실행은 `Failed`로 보고합니다.
이때 증거는 `none`이며 모델은 `none`에서 `failed` 보고를 이미 허용합니다.
`crates/service/src/tests/emoticon.rs`의 `an_unreadable_receipt_before_any_send_is_retried`와 `an_unstored_selection_before_any_send_is_retried_and_then_sent_once`가 이 보고와 재실행 뒤 한 번 발송을 검사합니다.

## r1.0.45 구현 대조

보류 중인 이미지 작업의 세션 조회 실패는 예약 전에 끝납니다.
발송의 실패·영구 거절·결과 불명은 기존 `HandlerDone` 결과에 대응합니다.
세션 초기화·감사 기록과 0004 이전 이미지의 복원은 이 모델의 증명 범위 밖입니다. r1.0.63 이후 빌드가 복원 대신 수행하는 거절도 마찬가지입니다.
`crates/service/src/reply.rs`의 `delivery_outcome`과 `crates/features/src/irisreply/transport.rs`의 인계 전 충돌 판정을 검증 대상에 포함했습니다.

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
| `done` | 확인된 이미지 인계, 반영된 커서, 확정된 요약 영수증, 세션·턴·사용량이 일치하는 전달 완료 답변, 세션과 함께 취소된 답변 | 필요한 커서 반영과 발송함 정리를 같은 쓰기 트랜잭션 안에서 마칩니다. |
| `permanent` | 팩콘 실패, 제공자의 명시적 거절, 요약 인계 거절, 차단된 발송함, 긴 글 오류 안내 | 영구 실패로 남깁니다. 0009 이전에 보낸 긴 글 안내는 `long_text` 표식이 없어 일반 안내처럼 종결합니다. |

`ExpiredCannotSettle`은 상태 변경을 검사합니다.
실제 토큰·메시지 ID 대조, 잔여 본문, 트랜잭션 롤백, 영수증과 사용량의 사용자·금액 대조는 SQLite 시험에서 확인합니다.
`crates/service/src/tests/recovery`는 생성 중 임대 상실, 전송 여부가 갈리는 경우와 커서 저장 재개를 다룹니다.
`crates/quota/src/tests/command_migration.rs`는 구버전 변환을 다룹니다.
`crates/webhook-inbox/src/tests/diagnostics.rs`는 저장소가 판정을 바꿨을 때 시도 횟수와 분석 결과를 확인합니다.
이 시험은 외부 제공자의 과금이나 네트워크 단절 뒤 실제 인계 횟수를 보증하지 않습니다.

`permanent`에 해당하는 공급자 거절은 `crates/provider/src/ai/attempt.rs`의 모든 시도와 응답 헤더, `crates/provider/src/ai/generator.rs`의 이전 작업 여부를 함께 봅니다.
시간 초과 뒤 보조 요청만 거절되거나, 보정 요청 전에 이미 외부 작업이 있었거나, HTTP 성공 뒤 스트림에 4xx가 실렸다면 `started`에 해당합니다.
답변 전에 따로 하던 유료 검색은 없어졌습니다.
`crates/commands/src/answer/engine.rs`는 지시문 보호 검사를 마친 뒤 생성 요청 바로 앞에서만 생성 시작을 기록하므로, 검사에서 막힌 답변은 `none`에 남습니다.
이 순서는 `instructions_that_cannot_be_protected_block_before_generation`에서 확인하며 모형의 전이는 그대로입니다.
모형은 HTTP 응답을 해석하지 않습니다.
이 구분은 제공자별 실제 응답 형식의 로컬 시험과 `crates/commands/src/answer/tests/generation.rs`에서 확인합니다.
`crates/provider/src/ai/exchange.rs`의 `read_error_body`는 오류 본문을 5초까지만 기다립니다.
본문이 멈춰도 받은 HTTP 상태로 판정하므로 재시도하지 않는 4xx는 `permanent`에 해당합니다.

[0009 이행](../../../docs/current/runbooks/webhook-inbox.md)은 최초 거절이 확인되는 대기 행을 보존합니다.
구버전의 그림 예약·해제 기록만으로는 검색이 실행되었는지 알 수 없어 모호한 행은 수동 검토로 전환합니다.
구버전의 자료 변환과 종단 본문 삭제도 모형 밖이며, 두 번 다시 여는 DB 시험에서 결과와 단일 환불을 확인합니다.

### 실행 정보의 소유권

`crates/observability/src/analytics/attempt.rs`와 `crates/platform/src/inbox_status.rs`가 관측 자료와 영구 사유 이름을 정의합니다.
병렬 시도와 재시도 판단은 `crates/provider/src/ai/attempt.rs`, 토큰·기한 확인과 종결은 `crates/state/src/storage/webhook_inbox`가 담당합니다.
단일 writer의 시각과 커밋 결과는 `crates/platform/src/sqlite.rs`에서 전달합니다.

`crates/session/src/planning.rs`의 비영속 계획을 복구 근거로 쓰지 않습니다.
응답이나 그림이 저장되기 전에 재시작한 경우 영수증과 현재 임대로 판정합니다.
진행 중인 그림과 재선택한 세션, 다시 색인할 세션의 경합은 `crates/service/src/tests/recovery/draw.rs`에서 확인합니다.
0011의 선택 세대와 0012의 인덱스와 미완료 답변 뷰, 주기 정리의 조회·삭제 비용은 이 모형의 상태 공간에 포함하지 않습니다.

### 외부 작업 직전과 복구 시점

`crates/service/src/reply.rs`에서 이미지 전송 표식 저장을 마치기 전에 쓰기 권한을 기다리다 중단되면 아직 발송을 시도하지 않았습니다.
프로필과 종목 카드가 표식을 기록한 뒤의 중단은 결과 불명으로 유지합니다.
기록을 시작한 뒤 호출자가 사라지는 경합에서도 `crates/state/src/storage/webhook_inbox/settle.rs`가 영속 증거를 다시 확인합니다.
이는 각각 `none`과 `started` 증거로 구분합니다.

실행 중인 요약 영수증은 `started`입니다.
전송을 확인해 커서만 남은 요약(`cursor`)과 턴·사용량까지 저장돼 발송함 정리만 남은 답변(`finalize`)은 `classify_inbox.sql`이 완료로 분류하므로 `done`입니다.
아직 보내지 않은 저장 답변(`staged`)과 보냈지만 턴이나 사용량 저장이 확인되지 않은 답변(`delivered`)은 `waiting`입니다.
대기 안내가 다음 입력에 섞여 같은 요약을 다시 발송하지 않는지, 목록에서 세션이 사라져도 기존 답변을 반영할 자리를 보호하는지는 `crates/service/src/tests/recovery/{receipts,draw,delivery}.rs`에서 확인합니다.
모델은 안내문이나 자릿수 자체를 해석하지 않습니다.

## r1.0.50에서의 발송 승인과 정산

`EvidenceProgress`는 입력 가능한 증거를 넓게 허용합니다.
그 증거를 누가 기록했는지와 승인 후 실제 발송까지의 구간은 [ReplyOwnership](../ReplyOwnership/COVERAGE.md)에서 분리해 검사합니다.
기존 복구 모델의 증거 범위와 시도 한도를 유지합니다.

실행 경로의 답변·요약 영수증, 턴 추가, 팩콘 전이는 쓰기 트랜잭션에서 메시지와 처리권을 다시 대조합니다.
복구 작업은 영속 증거와 현재 복구 권한을 사용합니다.
질문 전송 확인 뒤 호출자가 중단돼도 `crates/webhook-inbox/src/processing.rs`와 `crates/service/src/lane.rs`가 등록된 정산 결과를 기다립니다.
긴 사용량 쓰기 대기로 정리 예산을 넘지 않도록 접수 기한을 제한합니다.
이행 전에는 `verify-state-backup`에서 수신함의 미처리 작업을 확인합니다.
백업의 정합성과 0009의 변환 자체는 Rust 시험에서 별도로 다룹니다.

`crates/webhook-inbox/src/consume.rs`는 강제 종료 신호가 오면 대기 중인 선점 조회를 우선 취소합니다.
읽기 풀에 여유가 생긴 뒤 새 처리권을 얻고 아무도 작업하지 않는 상황을 `crates/webhook-inbox/src/tests/shutdown.rs`에서 재현했습니다.
수정 전에는 시도 횟수 1인 `processing`, 수정 후에는 시도 횟수 0인 `pending`으로 남습니다.
모델은 읽기 풀 포화와 종료 시간 자체를 다루지 않습니다.

명령별 안내와 요약에서 제외하는 문구는 같은 방별 게시본을 참조합니다.
0013 이관으로 추가한 방별 안내 해시는 진행 안내를 보내기 전에 기록하며, 요약 생성이나 발송을 증명하는 자료로 쓰지 않습니다.
안내의 유효 기간이 충분하면 읽기 한 번으로 확인합니다.
0013이 이관 당시의 방을 기록한 `chat_summary_legacy_rooms`와 첫 게시본 대조는 제거했으며, 0015가 그 표를 삭제합니다.
커서 버전이 같고 미확인 전송의 범위와 같거나 그 안에 속하면 생성을 보류합니다.
원본의 메시지 번호가 초기화된 경우에는 별도 기준을 적용합니다.

모델에서 발송이 시작된 원본은 `started`, 확인을 마치고 커서만 남은 원본은 `done`입니다.
별도 요청이 안내를 제외한 뒤 보류되는 경우는 그 요청에 유료 작업을 추가하지 않습니다.
수신함의 선점·복구, 인계 및 완료 전이는 동일합니다.
`ReplayUnknown`과 `FinishWaiting` 반례로 기존 증거 판정 조건을 확인합니다.
문구 일치, 7일 조회 기한, 저장소 번호 재설정과 SQL의 검색 계획은 모델 밖입니다.
`crates/commands/src/chatstats/tests/notices.rs`와 `tests/summary_job.rs`에서 0015의 표 삭제, 게시 변경 전후와 추가 사용자 입력, 범위가 줄어든 재시도, 쓰기 경합과 만료 정리를 확인합니다.

`crates/features/src/irisreply/delivery.rs`는 전송 확인을 접수 시점부터 35초까지 기다리고, 상태 조회를 재시도해도 같은 기한을 씁니다.
기한 안에 확인하지 못한 답장은 전처럼 다시 보내지 않고 `Unknown`으로 보고합니다.
멘션 모음은 전처럼 사용자의 다음 메시지에서 같은 요청 ID로 다시 보냅니다.
`crates/draw/src/controller/job.rs`는 그림 앞에 보내는 멘션을 10초까지만 기다립니다.
모델은 대기 시간과 조회 횟수를 다루지 않으므로 `HandlerDone`의 결과 집합과 복구 전이는 그대로입니다.

`crates/features/src/irisreply/failure.rs`는 Iris가 접수를 거절한 429를 같은 요청 ID로 최대 7번까지 보냅니다.
끝까지 거절되면 전처럼 `Unknown`으로 보고하므로 명령을 다시 실행하지 않고 수동 검토로 보냅니다.
`crates/features/src/irisreply/delivery.rs`는 429를 받은 답장이 그 뒤 연결 거절, Iris의 `failed` 응답, 인계 직전의 승인 거절처럼 `Failed`에 해당하는 오류로 끝나도 `Unknown`으로 보고합니다.
승인 거절은 처리권 조회에 실패해도 생기므로 예외로 두지 않습니다.
`crates/draw/src/controller/job.rs`의 10초 제한은 그림 앞에 보내는 멘션의 재전송도 끊으며, 이때는 `Unknown`입니다.
모델은 전송 횟수와 대기 시간을 다루지 않으므로 `HandlerDone`의 결과 집합과 복구 전이는 그대로입니다.

`crates/features/src/irisreply/delivery.rs`는 접수 재전송 횟수와 접수 뒤 상태 조회의 재시도 횟수를 따로 셉니다.
전송은 전처럼 최대 7번이고 조회 재시도는 접수 시점부터 35초 안에서 끝나며, 확인하지 못한 답장은 전처럼 `Unknown`으로 보고합니다.
모델은 전송 횟수, 조회 횟수와 대기 시간을 다루지 않으므로 `HandlerDone`의 결과 집합과 복구 전이는 그대로입니다.

`crates/features/src/types/reply.rs`의 `ReplyPolicy::effect_committed`는 답장보다 먼저 저장을 마친 명령을 표시합니다.
이 표시가 있는 답장이 `Failed`로 끝나면 `crates/service/src/reply.rs`의 `Replies::settle`이 `Permanent`를 함께 보고해 수신함이 명령을 다시 실행하지 않고 수동 검토로 보냅니다.
`!관리자 세션리셋`, `!세션 새로`, 가드 위반을 센 차단 안내가 여기에 해당합니다.
세 명령은 `none` 증거에서 끝나며, 저장된 답변을 재개하다 차단되면 `waiting`입니다.
입력 차단은 모두 생성을 시작하기 전에 일어납니다.
모델은 두 증거에서 `permanent` 보고와 그 뒤의 `manual_review` 전이를 이미 허용합니다.
전송에 성공했거나 결과가 불명인 답장의 보고는 그대로이므로 이 표시 때문에 `HandlerDone`의 결과 집합이나 복구 전이가 바뀌지는 않습니다.
세션과 위반 횟수의 저장 자체는 모델 밖이며 `crates/service/src/tests/recovery/committed.rs`에서 다시 실행하지 않는지 확인합니다.

`crates/state/src/storage/webhook_inbox/resolution.rs`의 `resolve_dead`는 운영자가 `--allow-missing-outbox`를 지정하면 답변 발송함이 없는 `manual_review` 행도 종결합니다.
이때 종결 메타데이터의 세 필드만 바꾸고 발송함 행을 만들지 않으므로, 증거와 `manual_review` 상태는 그대로입니다.
종결은 전처럼 모델에 없고 이 변경도 모델의 전이와 무관합니다.
수신함 상태와 발송함이 바뀌지 않는지는 `crates/state/src/storage/webhook_inbox/tests/resolution.rs`에서, 종결한 명령을 다시 선점하지 않는지는 `crates/service/src/tests/recovery/committed.rs`에서 확인합니다.

## 증거별 보고 결과

`HandlerOutcomes`의 여섯 행을 코드와 대조했습니다.
아래 보고는 `crates/webhook-inbox/src/processing.rs`의 `finish_parent`와 `join`이 상위 작업과 하위 작업의 결과를 합치고, `command_decision`이 저장된 증거에 따라 고친 뒤의 값입니다.
`crates/webhook-inbox/src/settle.rs`의 `settlement`는 처리기가 실행된 뒤의 `Rejected`, `Panic`, `Shutdown`, `Timeout`, `Canceled`도 재시도로 정산하므로 모델에서는 모두 `failed`입니다.
하위 작업이 대기 기한을 넘겨 보고한 `Stale`은 `NotRun`의 `stale`에 해당합니다.

- **이전 약속:** `started` 증거에서는 `unknown`만, `permanent` 증거에서는 `permanent`와 `unknown`만 보고합니다.
- **새 약속:** `started` 증거에서 `permanent`도, `permanent` 증거에서 `failed`도 보고할 수 있습니다. `none`, `live`, `waiting`은 이전과 같고 `done`은 [다음 절](#완료-증거가-있는-실행의-보고-결과)에서 다룹니다.

추가한 두 보고는 그 전부터 코드에서 가능했지만 모델에 빠져 있었습니다.

| 증거 | 정산까지 오는 보고 | 코드 근거 |
|---|---|---|
| `none` | `success`, `failed`, `permanent`, `unknown` | `decision`이 비어 있으면 `command_decision`이 보고를 바꾸지 않습니다. `crates/service/src/reply.rs`의 `send_command`는 전송 결과를 이 네 가지로 보고합니다. |
| `live` | `unknown` | 실행이 끝났는데 그림 원장이 유효한 `reserved`나 `provider_started`로 남는 것은 예약, 정산, 해제 가운데 하나의 저장을 확인하지 못했을 때뿐입니다. `crates/draw/src/controller/settle.rs`의 `finish_operation`, `crates/draw/src/controller/admit.rs`의 `reserve`와 `release_unclaimed`, `crates/service/src/lane.rs`의 `finalize`는 이때 모두 `Unknown`을 보고합니다. `combine`에서 `Unknown`이 우선하므로 안내가 거절돼도 바뀌지 않습니다. |
| `started` | `permanent`, `unknown` | `command_decision`은 `generating`과 `summarizing`에서 모든 보고를 `unknown`으로 바꾸고, `unknown`에서는 `permanent`만 그대로 둡니다. 검색을 거친 그림을 환불한 뒤 실패 안내가 영구 거절되면 이 `permanent`가 나옵니다. 저장 답변, 긴 글 안내, 프로필 이미지의 발송이 영구 거절됐을 때도 같으며, 저장 답변은 `crates/service/src/tests/recovery/delivery.rs`에서 확인합니다. 검색을 거치지 않은 그림과 팩콘은 `decision`이 비어 있지만, 원장이나 영수증이 `outcome_unknown`이거나 `provider_started`인 채 예약이 만료됐으면 실행도 `Unknown`을 보고합니다. |
| `waiting` | `failed`, `permanent`, `unknown` | `staged`와 `delivered`에서 `success`는 `command_decision`이 `unknown`으로 바꿉니다. 답변을 보내지 못했거나 턴·사용량을 저장하지 못하면 `failed`입니다. 저장된 답변을 재개하다 차단됐을 때 그 안내가 영구 거절되거나, 위반을 센 안내가 전송되지 않으면 `permanent`입니다. |
| `done` | `success`, `failed`, `permanent`, `unknown` | `finished`에서는 `success`와 `failed`가 모두 완료로 끝납니다. `finalize`와 `cursor`에서 `success`는 `unknown`으로 바뀝니다. `failed`와 `permanent`가 남는 경로는 다음 절에 있습니다. |
| `permanent` | `failed`, `permanent`, `unknown` | `decision`이 `permanent`이면 `unknown`을 뺀 모든 보고가 `permanent`가 됩니다. 긴 글 안내의 전달을 확인했지만 발송함 정리가 남은 `finalize_permanent`에서는 `failed`가 그대로 남습니다. `crates/service/src/commands/longtext.rs`의 `deliver`가 정리에 실패한 경우입니다. 이때 `success`는 `unknown`으로 바뀝니다. 팩콘 영수증이 `failed`이면 실행은 `Permanent`나 `Unknown`만 보고합니다. |

`permanent` 증거의 `failed`는 한도 안에서 재시도합니다.
다음 실행은 저장된 안내를 찾아 발송함 정리만 다시 하므로 안내를 또 보내거나 답변을 생성하지 않습니다.
저장소 밖 사본에서 정리를 한 번 실패시키면 두 번째 시도에서 `permanent`로, 계속 실패시키면 여섯 번째 시도에서 시도 한도로 `manual_review`가 됐습니다.
안내는 두 경우 모두 한 번만 전송됐습니다.

이전 모델에는 추가한 두 보고를 고르는 전이가 없었고, 새 모델에는 있는 것을 사본에서 확인했습니다. 고유 상태 수가 그대로인 이유는 다음 절과 같습니다. 정상 설정은 통과했고 변이 11개는 모두 의도한 불변식에서 종료 12를 반환했습니다.

사본에서 `started` 증거의 `permanent` 보고를 항상 `pending`으로 돌리거나, `permanent` 증거의 `failed` 보고를 한도를 채운 뒤에도 `pending`으로 돌리면 `AttemptsBounded`를 위반합니다.
앞의 보고를 한도 안에서만 `pending`으로 돌리거나 뒤의 보고를 `completed`로 끝내면 여섯 불변식이 모두 통과합니다.
이 모델이 보고와 정산 결과를 비교하지 않는다는 다음 절의 한계가 여기에도 적용됩니다.

## 완료 증거가 있는 실행의 보고 결과

- **이전 약속:** `done` 증거에서 끝난 실행은 `success`나 `unknown`만 보고합니다.
- **새 약속:** `done` 증거에서도 `failed`와 `permanent`를 보고할 수 있습니다. `permanent`는 보고한 시도에서 바로 `manual_review`로 끝나고, `failed`는 한도 안에서 재시도하며 한도를 채우면 `manual_review`로 끝납니다.

횟수를 돌려주지 않는 그림 실패를 사용자에게 알리지 못했을 때 완료로 끝내지 않기로 하면서 약속을 바꿨습니다. `failed`와 남은 횟수 안내의 `permanent`는 그 전부터 코드에서 가능했지만 모델에 빠져 있었습니다.

| 보고 | `done` 증거에서 정산까지 오는 경로 |
|---|---|
| `permanent` | `crates/draw/src/controller/settle.rs`의 `settle`은 그림 원장에 `failed`를 저장한 뒤 실패 안내를 보내지 못하면 `Permanent`를 보고합니다. 정산 기한이 지나 안내를 시도하지 못한 경우도 같습니다. 남은 횟수 안내가 영구 거절된 경우에도 `Permanent`가 보고됩니다. `command_decision`은 이 보고를 바꾸지 않습니다. |
| `failed` | 검색을 거치지 않은 그림(편집, OpenAI가 아닌 백엔드)은 수신함에 실행 증거를 남기지 않아 `chatbot_inbox_command_state`의 `decision`이 비어 있습니다. 원장이 `failed`나 `handoff_completed`여도 접수 안내나 남은 횟수 안내가 미전송이면 `command_decision`이 `failed` 보고를 그대로 둡니다. 다음 실행은 확정된 원장을 보고 그림을 다시 만들지 않습니다. 전달이 확인돼 로컬 반영만 남은 답변(`finalize`)과 요약(`cursor`)에서도 `command_decision`은 `failed` 보고를 그대로 둡니다. 다음 실행은 생성과 전송을 되풀이하지 않고 남은 반영만 다시 시도합니다. |

검색을 거친 그림은 `decision`이 `finished`이므로 `command_decision`이 `failed` 보고를 완료로 바꿉니다.
모델에서는 `success`에 해당합니다.
전송 여부를 확인하지 못한 안내는 `crates/webhook-inbox/src/outcome.rs`의 `combine`에서 `Unknown`이 우선하므로 전처럼 `unknown`입니다.
그림 예약의 환불이나 결과 불명 정산을 확인하지 못하면 예약 당시의 남은 횟수는 안내하지 않습니다. 시작 쓰기가 미확정일 때 결과 불명 정산까지 실패하면 원래 예약은 만료 후 환불될 수 있습니다. 결과 불명 정산에 성공하면 차감은 유지됩니다. `crates/service/src/tests/recovery/charged.rs`에서 두 경우의 원장과 안내를 구분합니다. 두 경우 모두 수신함에는 `Unknown`을 보고하며 재실행 조건은 바뀌지 않습니다.

고유 상태 수가 그대로인 것은 `EvidenceProgress`가 `HandlerDone`과 `Settle` 사이에도 일어나기 때문입니다.
`none`에서 `failed`나 `permanent`를 보고한 뒤 증거가 `done`이 된 상태를 이전 모델도 이미 탐색했고, 이번에는 그 상태로 가는 전이만 늘었습니다.
정상 설정은 통과했고 변이 11개는 모두 의도한 불변식에서 종료 12를 반환했습니다.

이 모델의 불변식은 `done` 증거의 `permanent` 보고가 재시도되지 않는다는 것을 검사하지 못합니다.
저장소 밖 사본에서 이 보고를 `failed`처럼 한도 안에서 `pending`으로 돌리거나 `completed`로 끝내도 여섯 불변식이 모두 통과했습니다.
`RecoveryRespectsEvidence`는 복구가 저장된 증거를 따랐는지만 비교하고, 실행이 보고한 결과와 정산된 상태는 비교하지 않습니다.
한도를 채운 `failed`나 `permanent`까지 `pending`으로 돌리면 세 번째 선점에서 `AttemptsBounded`를 위반합니다.
재시도하지 않는지는 `crates/service/src/tests/recovery/charged.rs`에서, 정산 기한이 지난 경우의 보고는 `crates/draw/src/controller/tests/interrupt.rs`에서 확인합니다.

그림 원장에 `failed`를 저장한 뒤 행을 정산하기 전에 프로세스가 끝나면 `classify_inbox.sql`이 완료로 분류해 행이 `completed`로 끝납니다.
모델에서도 `done` 증거는 복구에서 `completed`입니다.
원장에는 안내를 보냈는지가 남지 않으므로, 이 경우까지 수동 검토로 보내려면 저장 증거를 바꿔야 합니다.

## 미실행 정산과 증거 전이

처리기가 돌지 않은 `unattempted` 정산과 `EvidenceProgress`의 전이를 코드와 대조해 두 가지를 고쳤습니다. 모두 그 전부터 코드에 있었지만 모델에 빠져 있던 동작입니다.

- **이전 약속:** `unattempted`는 증거와 관계없이 행을 `pending`으로 돌립니다. `started`는 `none`으로 돌아가지 않고 `permanent`는 바뀌지 않습니다.
- **새 약속:** `unattempted`는 저장된 판정에 따라 완료나 수동 검토로 끝날 수 있습니다. `started`는 `none`으로, `permanent`는 `done`으로 바뀔 수 있습니다.

`crates/state/src/storage/webhook_inbox/settle.rs`의 `command_decision`은 `Unattempted` 정산에도 적용됩니다.
`UnattemptedVerdicts`는 이 판정을 증거별로 나타냅니다.
`pending`으로 돌아가면 시도 횟수를 돌려주고, 종결되면 횟수를 그대로 둡니다.

| 증거 | `chatbot_inbox_command_state`의 `decision` | `unattempted` 정산 결과 |
|---|---|---|
| `none` | 비어 있음 | `pending` |
| `live` | 검색을 시작한 그림 예약은 `unknown`, 나머지 예약은 비어 있음 | `unknown`이면 `manual_review`, 비어 있으면 `pending` |
| `started` | `generating`, `summarizing`, `unknown`. 검색을 거치지 않은 그림과 팩콘은 비어 있음 | 비어 있으면 `pending`, 나머지는 `manual_review` |
| `waiting` | `staged`, `delivered` | `pending` |
| `done` | `finished`, `finalize`, `cursor`. 검색을 거치지 않은 그림과 팩콘은 비어 있음 | `finished`이면 `completed`, 나머지는 `pending` |
| `permanent` | `permanent`, `finalize_permanent`. 팩콘은 비어 있음 | `permanent`이면 `manual_review`, 나머지는 `pending` |

`finished`는 실제로 생깁니다.
스레드에서 한 `!질문`의 답변이 전송되지 않으면 행은 저장된 답변과 함께 `pending`에서 재시도를 기다립니다.
그 사이 같은 사용자가 같은 방의 다른 스레드에서 `!세션 삭제`를 보내면 파티션이 달라 먼저 실행됩니다.
`crates/commands/src/sessioncmd/delete.rs`의 `delete_one`은 대기 중인 답변을 확인하지 않고, `crates/quota/src/usage/queries/cancel_session_replies.sql`이 답변을 `canceled`로 바꿉니다.
그 뒤 선점한 행을 처리기에 넘기기 전에 종료가 시작되면 `unattempted` 정산이 행을 완료로 끝냅니다.
취소된 답변은 다시 실행해도 할 일이 없습니다.
반면 `generating`, `summarizing`, `unknown`, `permanent` 판정을 가진 행이 `pending`으로 돌아가는 경로는 코드에서 찾지 못했습니다.
모델은 선점 전에도 증거가 바뀔 수 있으므로 이 조합까지 탐색합니다.

추가한 증거 전이는 다음과 같습니다.

| 전이 | 코드 근거 |
|---|---|
| `started` → `none` | `crates/service/src/reply.rs`의 `send_command_image`는 이미지 발송 표식을 저장한 뒤 미발송이 확인되면 `not_sent`로 표식을 지웁니다. `change_command_effect.sql`이 `command_effect`를 비우므로 판정이 `unknown`에서 빈 값으로 돌아갑니다. |
| `permanent` → `done` | 요청 ID가 충돌한 답변은 `crates/quota/src/usage/queries/block_reply.sql`이 `blocked`로 바꿉니다. 행을 정산하기 전에 프로세스가 끝나고 사용자가 그 세션을 삭제하면 `cancel_session_replies.sql`이 `blocked`도 `canceled`로 바꿉니다. 임대가 끝난 뒤의 복구는 이 행을 수동 검토가 아니라 `completed`로 끝냅니다. 세션 한도나 보관 기간에 따른 정리도 `staged`와 `delivered` 답변의 세션만 보호하므로 같은 일이 생길 수 있습니다. |

`none`, `live`, `started`, `waiting` 사이의 나머지 변화는 모델의 여러 단계로 이어집니다.
`done`에서 다른 증거로 돌아가는 경로는 코드에서 찾지 못했습니다.
주기 정리는 끝나지 않은 수신함 행의 답변, 턴, 사용량과 그림 원장을 지우지 않습니다.
세션 삭제는 답변 취소와 같은 트랜잭션에서 실행됩니다.

저장소 밖 사본에서 실제 이관 SQL과 정산·복구 코드로 두 경로를 실행했습니다.
재시도를 기다리던 답변을 취소한 뒤의 `unattempted` 정산과, 충돌한 답변의 세션을 삭제한 뒤의 복구는 모두 `completed`로 끝났습니다.
세션을 삭제하지 않으면 앞의 행은 `pending`, 뒤의 행은 `permanent` 사유의 `manual_review`가 됐습니다.
저장소의 시험에는 완료나 수동 검토로 끝나는 `unattempted` 정산이 아직 없습니다.
`blocked`를 `canceled`로 바꾸는 단계는 `crates/quota/src/usage/tests/deletion.rs`에서 확인합니다.

이전 모델에는 추가한 네 전이가 없고 새 모델에는 모두 있는 것을 사본에서 확인했습니다.
정상 설정은 통과했고 변이 11개는 모두 의도한 불변식에서 종료 12를 반환했습니다.
새 종결 정산에서 토큰 비교를 빼면 `LiveClaimKeepsRow`를, 임대 확인을 빼면 `ExpiredCannotSettle`을 위반합니다.
앞의 두 절에 적은 사본 실험 여덟 개도 새 모델에서 다시 실행해 같은 결과를 얻었습니다.

불변식은 `unattempted` 정산이 증거에 맞는 상태로 끝났는지는 검사하지 못합니다.
사본에서 `done`을 `manual_review`로, `live`, `started`, `permanent`를 `completed`로 바꿔도 여섯 불변식이 모두 통과했습니다.
`RecoveryRespectsEvidence`는 만료 복구, 오래된 대기 행 정리와 `stale` 정산만 비교하기 때문입니다.

## 스레드 원문 확인과 본인 세션 조회

`crates/service/src/pipeline.rs`는 스레드의 원문을 확인하지 못하면 거절하기 전에 질문한 사용자의 세션이 그 스레드에 연결되어 있는지 읽습니다.
이 조회는 배차보다 앞서며 수신함, 발송함, 세션을 쓰지 않으므로 증거는 `none`에 머뭅니다.
연결된 세션이 있으면 원문이 있는 질문과 같은 배차 경로로 들어가고, 없으면 전처럼 안내를 발송함에 저장해 보냅니다.
조회가 실패하면 기존 세션 조회 실패와 같은 안내를 보내며, 그 결과는 `HandlerDone`이 `none`에서 허용하는 보고에 포함됩니다.
선점, 정산, 복구의 트랜잭션 경계와 증거 분류는 바뀌지 않아 모델과 설정을 고치지 않았습니다.
`crates/service/src/tests/recovery.rs`는 다른 시험이 실행 함수와 조회 함수를 함께 쓰도록 공개 범위만 넓혔습니다.
세 결과는 `crates/service/src/tests/threads.rs`에서 확인합니다.
