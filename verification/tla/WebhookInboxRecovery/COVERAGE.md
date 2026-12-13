# 웹훅 inbox의 lease 회수·재시도·수동 검토와 정산 펜싱

**결과:** 같은 실행 파티션의 메시지 2개(A가 먼저 수락), claim 4번, 최대 시도 2에서 다섯 불변식이 모두 통과했다. lease 만료와 복구, 재시도, 미실행 반납, 큐 대기 만료, 수동 검토, draw와 팩콘 증거 분류가 섞여도 파티션 순서가 지켜진다. lease가 살아 있는 claim의 행은 이전 claim의 늦은 정산이나 복구가 바꾸지 못한다.

동기화 커밋: 711c15870344e9ca108b28d5aaf459d13bed7fa1

`seal.sha256`이 모델·설정과 아래 대응표의 구현 파일과 고정 의존성 버전을 봉인한다. 봉인한 파일이 바뀌면 `verify-tools.sh formal`이 실패하므로, 대응을 다시 확인한 뒤 `formal --update-seal`로 갱신한다.

검사 대상은 `chatbot/src/storage/webhook_inbox/queries/`의 inbox SQL과 `chatbot/src/storage/webhook_inbox`·`chatbot/src/inbox`의 정산·복구 경로다. `claim_inbox.sql`에는 `AND status = 'pending'` 방어 조건이 있다. 검토한 코드는 위 동기화 커밋의 Rust 구현과 고정 의존성 `iris-shared-sqlitedb` 0.3.0, `iris-client-rs` 0.3.3(crates.io, `Cargo.lock`)이다. `sqlitedb` 0.3.0은 0.2.0과 코드가 같고 `rusqlite`만 0.44로 올렸다. 수락과 HTTP 응답은 `../WebhookInbox/`가, draw 원장 내부(과금, 공급자 호출 1회)는 `../DrawQuota/`가 검사한다. 이 모델은 draw 원장과 팩콘 영수증의 상태를 증거 값으로만 쓴다. 같은 메시지가 두 명령을 실행하지 않는다고 가정한다.

## 실행

저장소 루트에서 실행한다.

```sh
TLC_WORKERS=2 bash scripts/ci/verify-tools.sh tlc verification/tla/WebhookInboxRecovery/WebhookInboxRecovery.tla
```

고정 TLC 2.19에서 생성 31,087,300개, 고유 5,571,049개, 깊이 23, 남은 상태 0개로 종료 0을 확인했다. `bash scripts/ci/verify-tools.sh formal`은 정상 설정과 여덟 변형을 모두 실행한다. SQLite 복구·정산 시험도 17건을 통과했다.

```sh
cargo test --locked -p chat-bot --lib -- storage::webhook_inbox::tests::recovery storage::webhook_inbox::tests::settle
```

## 규칙과 위반 시 피해

| 규칙 | 보장하려는 내용과 피해 | 결과 |
|---|---|---|
| `TypeOK` | 변수 범위. | 통과 |
| `ClaimFollowsPartitionOrder` | `processing`인 행은 같은 파티션의 앞선 행이 모두 `completed`나 `manual_review`일 때만 있다. 아니면 앞 명령이 끝나기 전이나 재시도를 기다리는 동안 뒤 명령이 실행돼 답장 순서가 뒤바뀐다. `manual_review` 행은 운영 보류라 뒤 행을 막지 않는다. | 통과 |
| `RecoveryRespectsEvidence` | 복구 직후 상태를 복구 전 원장 증거·시도 수·대기 만료와 비교한다. 영구 실패나 결과 불명을 완료로 오인하거나 재시도하면 정산 기록이 사라지거나 중복 전송될 수 있다. | 통과 |
| `AttemptsBounded` | 미실행 반납이 시도 수를 돌려주고 소진된 행은 다시 선점되지 않아야 한다. 아니면 재시도 한도를 넘는다. | 통과 |
| `LiveClaimKeepsRow` | claim을 받은 실행은 lease가 만료되거나 자기 정산을 마칠 때까지 행을 쥔다. 그동안 행은 `processing`이고 토큰은 그 실행의 것이다. 아니면 lease 만료로 회수된 뒤 늦게 끝난 이전 실행이 새 소유자가 처리 중인 행을 `completed`, `pending`, `manual_review`로 바꾸거나, 복구가 lease가 살아 있는 행을 회수해 같은 메시지가 겹쳐 실행되거나 진행 중인 처리가 보류된다. 관찰 변수 `held`는 선점 때 참이 되고, 그 행의 lease 만료와 그 실행의 정산 때 거짓이 된다. 정산 조건을 옮긴 값이 아니라 행 상태와 비교하므로, 토큰 조건이 빠진 정산이나 lease를 보지 않는 복구가 있으면 위반이 된다. | 통과 |

## 코드와 모델의 대응

SQL의 기준 경로는 `chatbot/src/storage/webhook_inbox/queries/`, Rust 파일의 기준 경로는 `chatbot/src/`다. 정산과 복구는 모두 `StateDb::write` 트랜잭션 하나이며 `update_retry_errors.sql` 메타데이터 갱신을 함께 한다.

| 동작 | 한 단계에 해당하는 소스 지점 |
|---|---|
| `Claim` | `inbox/consume.rs`의 poll → `storage/webhook_inbox.rs:Repository::claim` → `storage/webhook_inbox/store.rs:claim`이 한 트랜잭션에서 `claim_candidates.sql`과 `claim_inbox.sql`을 실행한다. 파티션별로 `pending`·`processing` 행 중 `min(id)`인 선두가 `pending`일 때만 선점하고, `attempts`를 1 올리며 새 토큰(16바이트 난수)과 lease를 쓴다. `available_at`, 배치 한도, 빈 슬롯은 추상화해 언제든 선점할 수 있게 둔다. |
| `EvidenceProgress` | draw 원장과 팩콘 영수증을 분류한 증거의 변화다. 팩콘은 `none`에서 바로 `started`, `done`, `permanent`로 갈 수 있다. draw는 다음 전이를 거친다. `none` → `live`(예약), `live` → `none`(공급자 시작 전 해제, 공급자에 보내지 않은 오류로 처리권이 살아 있는 `provider_started`를 `released`로 정산한 환불(`bot/quota/queries/transition_draw.sql`), 또는 만료 환불), `live` → `started`(`provider_started` 뒤 claim 만료, 또는 `outcome_unknown` 정산), `live` → `done`(`handoff_completed`, `failed`)이다. `started`와 `done`은 끝 상태다. 이전 실행을 포함한 어느 실행이든 일으킬 수 있게 환경 동작으로 둔다. |
| `HandlerDone` | 처리기와 `inbox/processing.rs:Processing`이 합친 결과다(`inbox/outcome.rs`의 `combine`에서 `Unknown`이 우선한다). 시간 초과나 종료 때 처리기는 `cleanup_timeout` 동안 더 돌고, 그 안에 끝나면 자신의 결과로, 아니면 처리기를 중단하고 시간 초과나 종료 결과로 정산한다(`inbox/item.rs`의 `wind_down`). 증거가 `live`·`started`면 `bot/quota/draws.rs:Enforcer::reserve_draw`가 새 예약이 아님을 돌려주고, `bot/draw/controller/admit.rs`의 `reserve`가 `duplicate_reservation`으로 `Reservation::OutcomeUnknown`을 돌려주면 `Controller::handle`이 `Processing::report(Outcome::Unknown)`으로 `unknown`을 만든다. `reserve_draw`의 커밋 결과가 불명(`quota::Error::CommitUnknown`)일 때도 같은 경로로 `unknown`이다. `done`이면 `success`나 `unknown`, `none`이면 `success`, `failed`, `permanent`, `unknown` 중 하나다. draw 작업이 최종 단계(`Stage::Done`)를 기록했으면 `bot/draw/controller/settle.rs`가 시간 초과·패닉·종료로 끝났어도 `unknown`이 아닌 한 `success`를 돌려준다. 모델의 `done` 결과 집합이 이를 포함한다. |
| `NotRun` | 처리기가 돌지 않은 경우다. 큐 거절이나 종료로 처리기가 돌지 않았으면 `inbox/settle.rs`가 `Settlement::Unattempted`로 바꾼다(`unattempted`). claim 커밋 뒤 종료가 시작되면 `inbox/consume.rs`의 `dispatch_claimed`가 남은 행을 띄우지 않고 `release_cancelled`로 `finalize(…, Outcome::Shutdown, false)`를 불러 같은 `unattempted` 정산을 한다. 강제 종료나 반납 대기 시간 초과면 정산 없이 lease 회수로 넘어간다. `inbox/item.rs`의 `run`에서 큐 대기 시간이 이미 지났거나 대기 중 만료되면 `stale`이다. |
| `Settle` | `inbox/settle.rs` → `storage/webhook_inbox/settle.rs:Repository::settle` → `store.rs:transition`이다. 자식 작업을 기다리는 행은 `inbox/item.rs:run`이 `settlements` 추적기에 띄운 task에서 정산한다. `success`는 `complete_inbox.sql`(토큰, `processing`, `lease_until > now`)이다. `failed`는 `dead_reason`이 선점 때 읽은 시도 수(`Item.attempts`)로 판정해 한도 전이면 `release_inbox_at.sql`(토큰, `processing`, lease 검사 없음), 한도에 닿으면 `manual_review_inbox.sql`이다. 모델도 선점 때의 시도 수를 실행 기록에 저장해 쓴다. `permanent`·`unknown`은 `inbox/outcome.rs:Outcome::dead_reason`이 정한 종료 사유로, 한도 소진과 함께 `manual_review_inbox.sql`(토큰, `processing`)로 간다. `unattempted`는 `defer_inbox_until.sql`(시도 수 1 감소)이다. `stale`은 `Settlement::StaleClaim` → `storage/webhook_inbox/recovery.rs:reconcile`에서 `select_stale_claim.sql`(토큰, `processing`, `lease_until > now`) → 복구 판정(stale)이다. 적용 행이 없으면 `fenced`가 `ClaimLost`를 돌려주고 행은 그대로다. 정산 쓰기는 `Priority::High`다. |
| `LeaseExpires` | 벽시계가 `lease_until`을 지난다. 처리 중 언제든 일어나게 두었다. 설정 검증(`config/workers.rs`의 `processing_envelope_ms`, `inbox/settings.rs`의 실행 시 확인)이 lease를 큐 대기·시도 시간과 시간 초과·종료 뒤 정리 유예(`cleanup_timeout`)를 더한 값보다 길게 요구하므로(`inbox/settings.rs`는 정리 유예를 두 번 더한다), 실제로 처리기보다 먼저 만료되는 것은 프로세스 정지나 시계 이동 때다. |
| `RecoverExpired` | `inbox/maintain.rs` → `storage/webhook_inbox/recovery.rs:Repository::recover_expired_claims` → `reconcile`이 한 트랜잭션에서 `select_expired_inbox.sql`, `bot/quota/reconciler.rs:InboxDrawReconciler::reconcile_inbox_draws`(`read_inbox_draws.sql`, 만료분 `expire_draws`; draw claim이 살아 있으면 blocked로 제외), `classify_inbox.sql`, `apply_inbox_recovery.sql`(같은 토큰·`lease_until`·`attempts`일 때만), 메타데이터 기록을 실행한다. 판정은 `permanent` 또는 `started` → `manual_review`, `done` → `completed`, 시도 한도 → `manual_review`, 그 밖 → `pending`이다. 적용 행이 하나라도 어긋나면 draw·quota·메타데이터 변경까지 함께 되돌린다. |
| `SweepStalePending` | `inbox/maintain.rs` → `recovery.rs:Repository::mark_stale_before` → `select_stale_inbox.sql`(큐 최대 대기보다 오래된 `pending`) → `reconcile`(stale)이다. `started`나 `permanent`면 `manual_review`, 그 밖은 `completed`(`inbox age exceeded`)다. 나이는 추상화해 언제든 정리될 수 있게 둔다. |

## 모델과 구현의 차이

- 디코드 실패는 claim과 같은 트랜잭션 안에서 `manual_review`로 보낸다(`store.rs:claim`). 디코드 전이가 실패하면 claim 전체가 되돌려져 행은 시도 수 그대로 `pending`에 남는다. "동작 하나가 트랜잭션 하나"라는 모델 가정과 맞는다. 이 모델은 디코드 실패를 다루지 않는다.
- claim future가 결과를 받기 전에 버려지면 `ReleaseGuard`가 `release_claim_token.sql`을 높은 우선순위로 실행하고, 커밋 결과가 불명이면 같은 토큰으로 반납한다(`storage/webhook_inbox.rs`). 반납이 실패하면 lease 회수가 처리한다. 모델 밖이다.
- `config/workers.rs`는 프로필에 없는 worker를 0으로 더한다.

## 검출력 확인

`mutations/*.cfg`의 각 설정이 의도한 한 속성에서 종료 12를 반환했다. `HeadPendingOnly`는 파티션 선두를, `RecoverLiveLease`는 살아 있는 처리권을 무시한다. `ReleaseWithoutToken`, `CompleteWithoutToken`, `ReviewWithoutToken`은 각각 재시도·성공·보류 정산에서 토큰 비교만 제거한다.

`FailedAsDone`은 팩콘 영구 실패를 완료 처리하고 `ReplayUnknown`은 결과 불명을 재시도한다. 둘 다 `RecoveryRespectsEvidence`를 위반한다. `RetryExhausted`는 복구에서 시도 소진을 무시해 세 번째 선점 시 `AttemptsBounded`를 위반한다. 아래는 원래 다섯 경합의 대표 경로다.

| 규칙 | 망가뜨린 경계 | 관찰한 결과 |
|---|---|---|
| `ClaimFollowsPartitionOrder` | `claim_candidates.sql`의 선두 집합을 `pending` 행만으로 계산한다. | A 선점 → B 선점. 깊이 3, 종료 12. |
| `LiveClaimKeepsRow` | `release_inbox_at.sql`에서 `claim_token = ?3`을 뺀다. | A 선점(t1) → lease 만료 → 복구로 `pending` → A 선점(t2) → t1 결과 `failed` → t1 정산이 t2가 쥔 행을 `pending`으로. 깊이 7, 종료 12. |
| `LiveClaimKeepsRow` | `manual_review_inbox.sql`에서 `claim_token = ?3`을 뺀다. | 같은 순서에서 t1의 `unknown` 정산이 t2가 쥔 행을 `manual_review`로. 깊이 7, 종료 12. |
| `LiveClaimKeepsRow` | `complete_inbox.sql`에서 `claim_token = ?3`을 뺀다. | 같은 순서에서 t1의 `success` 정산이 t2가 쥔 행을 `completed`로. 깊이 7, 종료 12. |
| `LiveClaimKeepsRow` | `select_expired_inbox.sql`에서 `lease_until < ?2`를 뺀다. | A 선점 → 복구가 lease가 살아 있는 행을 회수. 깊이 3, 종료 12. |

## 범위와 한계

- 파티션 하나, 메시지 2개, 선점 4번, 시도 한도 2다(시험용 프로필 값은 6, `chatbot/src/config/testdata/stack-worker-profile.json:10`). 진행성(모든 행이 끝남)은 검사하지 않는다.
- 첫 실행에서 "공급자 시작 뒤 같은 메시지를 다시 선점하지 않는다"를 규칙으로 두었더니 반례가 나왔다(깊이 7). 실행 t1이 lease를 넘겨 계속 도는 동안 복구가 행을 `pending`으로 돌린다. 그 뒤 t1이 draw를 예약하고 공급자를 시작하고, 행이 t2로 다시 선점된다. 코드를 읽어 이 순서가 가능함을 확인했다. draw 예약과 전송 직전 확인은 inbox 토큰이나 lease를 보지 않고 `draw_operations`의 자체 토큰만 쓴다(`chatbot/src/bot/quota/queries/insert_draw.sql`, `reclaim_draw.sql`, `check_draw.sql:3`). t2는 `Enforcer::reserve_draw`에서 새 예약이 아님을 받고, `chatbot/src/bot/draw/controller/admit.rs`의 `reserve`가 `Reservation::OutcomeUnknown`을 돌려주면 `Controller::handle`이 `Processing::report(Outcome::Unknown)`을 불러 행을 `manual_review`로 보낸다. 공급자 중복 호출은 DrawQuota의 `SingleProviderCall`이 막는다. 남는 피해는 두 가지로 추론한다. t1이 이미지를 보내도 행은 `manual_review`로 남아 운영자에게 거짓 보류가 보인다. 그 사이 같은 파티션의 B가 처리되면 A의 이미지가 B의 답장보다 늦게 갈 수 있다. 처리기가 lease를 넘겨 도는 것은 lease가 벽시계로 비교되므로 프로세스 정지나 벽시계가 앞으로 뛸 때다. 설정 검증이 lease를 실행 envelope보다 길게 강제한다. inbox 토큰은 정산만 막고 실행 중인 처리기의 부수 효과는 막지 않는다는 lease 방식의 한계라서, 그 규칙은 두지 않고 이 순서는 한계로 남긴다. 실제 실행으로 재현하지는 않았다.
- `Reconcile`은 같은 트랜잭션 안의 증거와 변경된 행 상태를 비교한다. `live` 제외는 전이의 전제다. 모델은 증거 하나로 분류한 결과를 입력받으므로 두 원장 동시 존재 시 SQL의 우선순위, 사유 문자열, payload 정리까지 검증하지 않는다. 실제 판정은 `storage/webhook_inbox/tests/recovery.rs`와 `settle.rs`의 시험으로 확인한다.
- 디코드 실패, 선점 오류 뒤 `release_claim_token.sql` 반납, 종료 행 정리, `chatbot/src/storage/webhook_inbox/resolution.rs:resolve_dead`는 모델에 없다. `resolve_dead`는 메타데이터를 `closed_without_replay`로 표시하고 대기 답장을 막을 뿐 행을 되살리지 않는다. `completed`·`manual_review` 행을 `pending`이나 `processing`으로 되돌리는 SQL이 없다는 것은 코드를 읽어 확인했다.
- `apply_inbox_recovery.sql`에 넘기는 `available_at`·`terminal_at`은 벽시계 값이다. 트랜잭션 시각과 다를 수 있지만 상태 판정에는 쓰이지 않는다.
- 위 파일이나 `shared-rs` `sqlitedb` 버전이 바뀌면 각 동작의 트랜잭션 경계와 SQL 조건을 다시 확인한다. 기본 설정의 통과와 위 변이의 위반을 다시 확인한 뒤에만 동기화 커밋을 옮긴다.

## 팩콘 영수증과 복구 판정

`classify_inbox.sql`은 기존 draw 증거 외에 `emoticon_command_replies`를 같은 복구 트랜잭션에서 읽습니다. 팩콘의 `prepared`는 기존 `none`처럼 재처리 후보이고, `handoff_completed`는 `done`, `outcome_unknown`은 `started`처럼 분류합니다. 팩콘 `failed`는 `permanent`로 분리해 시도 수나 대기 만료에 관계없이 수동 검토로 보내는지 검사합니다. draw의 `failed`는 기존대로 `done`입니다. 실제 분류와 사유는 `storage/webhook_inbox/tests/recovery.rs::emoticon_receipts_preserve_prepared_delivered_unknown_and_permanent_results`가 검증합니다. 선택한 이미지와 요청 ID의 보존은 [EmoticonReceipt](../EmoticonReceipt/COVERAGE.md)와 `bot/service/tests/emoticon.rs`에서 따로 검사합니다.

복구 후보 선택, 살아 있는 lease 제외, 토큰·lease·시도 수 펜싱과 단일 writer 트랜잭션 경계는 그대로입니다. 명령 전송 실패의 `Failed`·`Permanent`·`Unknown` 보고와 중단된 발송의 `Unknown` 보고는 기존 `HandlerDone` 결과 집합에 포함됩니다.

## r1.0.45 구현 대조

보류 중인 이미지 작업의 세션 조회 실패는 예약 전에 끝납니다. 발송의 실패·영구 거절·결과 불명은 기존 `HandlerDone` 결과에 대응합니다. 세션 초기화·감사 기록과 0004 이전 이미지의 복원은 이 모델의 증명 범위 밖입니다. `bot/service/reply.rs`의 `delivery_outcome`과 `bot/irisreply/transport.rs`의 인계 전 충돌 판정을 검증 대상에 포함했습니다.

## r1.0.46 구현 대조

`chatbot/src/bot/draw/controller/admit.rs`의 락·세션 해석 순서 변경은 모두 `reserve` 이전에 실행되며, 중복 예약의 `Reservation::OutcomeUnknown` 보고·정산 펜싱·복구 판정 SQL과 트랜잭션 경계에는 영향이 없습니다.
