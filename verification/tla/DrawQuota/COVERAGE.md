# 이미지 생성 할당량과 공급자 호출 1회

**결과:** 같은 사용자의 메시지 2개, 메시지마다 겹칠 수 있는 처리 시도 2개, 날짜 2개, 한도 1과 2에서 다섯 불변식이 모두 통과했다.
사용량 행은 과금 뒤 환불되지 않은 draw 수와 항상 같고, 한 메시지의 공급자 호출은 한 번만 일어나며, 이미지를 보냈을 수 있는 draw는 환불되지 않는다.

동기화 커밋: b474ac83e4b6faf9d90bf87bd2addec0818be11b

이미지 요청은 빈 발화를 제외한 문맥의 마지막 8개를 시간순으로 검사합니다.
차단된 문장을 앞선 발화로 채우지 않습니다.
작업자 대기 종료 시 대기열에서 한 번만 제거하며, 할당량 예약·호출·정산 순서와 중단 복구 조건은 동일합니다.
거절·만료·종료로 실행하지 않은 작업을 버리다 패닉이 나도 `SkipStart`에서 정산으로 넘어갑니다. `crates/service/src/lane/tests.rs`는 정산 예약이 있는 거절과 없는 거절, 폐기 사유와 예약 반환을 검사합니다. Rust 소멸자의 실행은 모델 밖입니다.
실행 중 중단 요청을 받더라도 마지막 실행에서 정상 반환하면 완료한 작업으로 정산합니다. `lane/tests.rs`에서 실제 취소와 구별합니다. `Finish`가 따르는 공급자 호출 기록과 환불 조건은 바뀌지 않습니다.
Vertex AI의 이벤트 디코딩 시 버퍼를 빌리며 전송 횟수는 변하지 않습니다.
`crates/vertex-ai/src/lib.rs`와 `image.rs`는 스트림 분리와 응답 해석을 `iris-shared-gemini` 0.1.2에 맡깁니다. 데이터가 빈 이벤트는 건너뜁니다. 이미지 요청은 전처럼 한 번만 보내고, 응답을 읽은 뒤의 오류는 `ImageError::never_sent`에 해당하지 않습니다. 따라서 `Generate`의 호출 횟수와 환불 조건은 그대로입니다.
`crates/state/src/storage/statedb.rs`의 0013 이관은 별도 테이블에 요약 안내의 해시를 보관합니다.
이미지 생성 예약과 차감, 공급자 호출 또는 환불 전이를 변경하지 않습니다.

`iris-shared-sqlitedb` 0.3.3은 읽기·쓰기 연결의 SQL 문 캐시를 256개로 맞춘다. 예약과 과금, 시작 표식, 정산과 환불의 트랜잭션 경계는 그대로다.

`statedb.rs`에 등록한 0007은 팩콘 영수증을 추가한다. inbox 행을 지울 때 해당 영수증도 지우며, 수락·처리권 부여·draw 과금의 SQL과 트랜잭션 경계는 유지된다.

검사 대상은 `crates/quota/src`(`draws.rs`, `ledger.rs`, `retention.rs`, `reconciler.rs`)의 draw 원장과 사용량 SQL, 이를 부르는 `crates/draw/src/controller`(`admit.rs`, `job.rs`, `settle.rs`), 작업 실행과 정산 순서를 정하는 `crates/service/src/lane.rs`(거절 정산을 누가 맡는지는 `lane/admission.rs`의 `Refusal::holds_reservation`이 정한다)와 `crates/features/src/types/job.rs`의 `ChildJob`, 그리고 만료·정리 로직인 `crates/quota/src/retention.rs`(정리 대상 목록은 `crates/commands/src/question/targets.rs`)다.
쓰기는 모두 `crates/state/src/storage/statedb.rs`의 `StateDb::write`가 `shared-rs` `sqlitedb`의 단일 writer 트랜잭션으로 실행하므로, 아래 동작 하나는 트랜잭션 하나다.
공급자에 보내지 않은 오류의 판정은 `crates/draw/src/creator/error.rs`의 `ProviderFailure::never_sent`(Gemini/Vertex는 `crates/vertex-ai/src/image.rs`의 `ImageError::never_sent`)다.
Go에서 옮긴 SQL 파일은 `crates/quota/src/queries/`에 있고, 내용이 바뀐 파일은 처리권이 살아 있는 `provider_started` → `released` 전이를 더한 `transition_draw.sql`과, 정리 대상 scope를 `'chatbotrs'`로 바꾼 `prune_draw_operations.sql`이다.

## 실행

저장소 루트에서 실행한다.

```sh
TLC_WORKERS=2 bash scripts/ci/verify-tools.sh tlc verification/tla/DrawQuota/DrawQuota.tla
```

`TLC_WORKERS=2 bash scripts/ci/verify-tools.sh formal`도 이 모델을 함께 실행한다.
고정 `tla2tools` 1.7.4(TLC 2.19)와 작업자 2개로 생성 상태 23,306,400개, 고유 상태 5,245,636개, 깊이 27, 남은 상태 0개, 종료 코드 0이었다(2026-12-09, main `d55af9de0` 동기화).
약 52초 걸린다.

## 규칙과 위반 시 피해

| 규칙 | 보장하려는 내용과 피해 | 결과 |
|---|---|---|
| `TypeOK` | 변수 범위. | 통과 |
| `UsageMatchesLedger` | 행이 있는 날짜의 `image_quota_usage.usage_count`는 그 날짜에 과금된 뒤 환불되지 않은 draw(`reserved`, `provider_started`, `handoff_completed`, `failed`, `outcome_unknown`) 수와 같다. 행이 없고 정리된 적도 없는 날짜에는 그런 draw가 없다. 이중 환불이면 한도를 넘는 유료 생성이 생기고, 환불 누락이면 사용자가 쓰지 않은 횟수를 잃는다. `refund_usage.sql`의 `max(0, usage_count - ?3)`가 음수를 0으로 덮으므로 사용량 열만 봐서는 이중 환불이 보이지 않는다. 그래서 같은 날짜에 과금 draw가 둘 이상 생기는 한도 2를 포함한다. | 통과 |
| `WithinLimit` | 한 날짜에 과금된 draw 수는 한도를 넘지 않는다. 넘으면 일일 한도를 초과한 유료 생성이 된다. | 통과 |
| `SingleProviderCall` | 메시지 하나의 공급자 호출은 최대 한 번이다. 아니면 같은 메시지로 유료 생성이 두 번 일어난다. 호출은 `Generate`가 공급자 결과(거절·이미지 없음·크기 초과·그 밖의 오류·이미지)를 낼 때 센다. 공급자에 보내지 않은 오류는 호출이 아니다. 이전 규칙 `SingleProviderStart`는 `start_draw` 성공을 최대 한 번으로 셌다. 보내지 않은 오류를 환불하면 그 draw가 `released`가 되어 재전달이 다시 시작할 수 있으므로, 2026-12-05 사용자 결정(공급자에 닿지 않은 draw 오류는 환불)에 따라 약속을 "시작"에서 "호출"로 바꿨다. | 통과 |
| `DeliveredStaysCharged` | 이미지를 보냈을 수 있는 메시지의 draw는 `provider_started`, `handoff_completed`, `outcome_unknown` 중 하나로 남는다. 아니면 결과를 받은 생성이 환불되거나 다시 생성된다. | 통과 |

## 코드와 모델의 대응

아래 SQL 파일의 기준 경로는 `crates/quota/src/queries/`, Rust 파일의 기준 경로는 저장소 루트다. 토큰은 시도 식별자로, `claim_expires_at`과 현재 시각의 비교는 행마다 `rowLive`로 나타낸다.

| 동작 | 한 단계에 해당하는 소스 지점 |
|---|---|
| `Reserve` | `crates/quota/src/draws.rs:Enforcer::reserve_draw`의 `StateDb::write` 트랜잭션 하나다. 새 행이면 `insert_draw.sql`과 사용량 과금(`reserve_usage.sql`, `set_draw_remaining.sql`)을 실행한다. 기존 행이면 `replay`가 `crates/quota/src/ledger.rs:expire_draw`(`expire_draws.sql`, `refund_usage.sql`)로 만료분을 먼저 정산하고 `read_draw.sql`로 상태를 읽는다. `released`이면 `reclaim_draw.sql`로 새 토큰과 현재 날짜를 넣고 그 날짜에 다시 과금한다. `released`가 아니면 새 예약이 아님을 돌려주고, `crates/draw/src/controller/admit.rs`의 `reserve`는 작업을 만들지 않는다. 한도 초과(`Exceeded`)면 트랜잭션 오류로 삽입·만료 정산·회수가 모두 rollback된다. 커밋 결과가 불명(`quota::Error::CommitUnknown`)이면 `reserve`가 `quota_failed`로 사용자에게 `OUTCOME_UNKNOWN` 안내를 보내고 `Reservation::OutcomeUnknown`을 돌려준다. 호출부는 작업을 만들지 않고 `Processing::report(Outcome::Unknown)`을 한다. 예약이 실제로 커밋됐으면 과금된 `reserved` 행이 작업 없이 남으며, 모델에서는 `Reserve` 뒤 그 시도가 멈춘 채 `LeaseExpires`·`Sweep`이 만료·환불하는 경로다. |
| `SkipStart` | 공급자 시작 전에 정산으로 가는 경우다. `crates/service/src/lane.rs`의 거절·큐 대기 만료·종료, `crates/draw/src/controller/job.rs`의 유료 작업 슬롯 거절, 시작 전 grounding 실패가 해당한다. 대기열 포화 거절은 정산 예약을 잡은 `Finalizer::Reserved` 작업이 정산 세마포어 안에서, 정산 예약 한도 초과·닫힌 lane 거절은 `submit`이 끝까지 기다리는 별도 task가 정산 세마포어 없이 `settle`을 부른다. 종료 단계의 `quiesce` 뒤에는 대기 중인 작업이 시작하지 않고 `Shutdown`으로 정산된다. 단계 기록이 `Queued`나 `Started`이므로 `crates/draw/src/controller/settle.rs`의 `settled`는 `released`를 요청한다. 아래 `Start`에서 시작 전이가 커밋되지 않은 실패도 같은 결과다. |
| `Start` | `crates/draw/src/controller/job.rs:Controller::start` → `crates/quota/src/draws.rs:start_draw` → `transition_draw.sql`의 `reserved` → `provider_started`다. 토큰이 같고 `claim_expires_at > Tx::now_ms()`일 때만 적용된다. 커밋 결과가 불명(`CommitUnknown`)이면 `outcome_unknown`으로 정산한다. 그 밖의 실패(적용 행 없음, 마감 초과, 저장 오류)는 시작이 커밋되지 않은 경우라 `released`로 정산하고 환불한다. |
| `Generate` | `crates/draw/src/controller/job.rs`의 `generation_finish`다. 공급자에 보내지 않은 오류(`crates/draw/src/creator/error.rs`의 `ProviderFailure::never_sent`: OpenAI의 차단기 열림·잘못된 요청·미지원·지시문 오류, Gemini/Vertex의 요청 빌드·토큰 획득·모델 파라미터 오류)는 `released`(`unsent`)라 호출로 세지 않는다. 재시도 중 앞 시도를 보낸 뒤 열린 차단기는 `openaicompat`이 `BreakerOpenAfterAttempt`로 구분하므로 `never_sent`가 아니고 `outcome_unknown`이다. Gemini/Vertex 이미지 요청은 hedge 없이 한 번만 시도한다. `crates/vertex-ai/src/image.rs`가 `self.policy.single()`을 쓰고, `crates/provider/src/ai/attempt.rs`의 `Policy::single`이 시도 상한을 1로 두고 `hedge_after`를 비운다. 거절·이미지 없음·크기 초과는 `failed`, 그 밖의 오류는 `outcome_unknown`이고, 이미지가 있으면 발송 단계로 간다. 이 셋과 이미지는 호출로 센다. |
| `CheckClaim` | `crates/quota/src/draws.rs:check_draw`(`check_draw.sql`, reader 연결, 벽시계)다. 실패하면 보내지 않고 `outcome_unknown`으로 정산한다. |
| `SendImage` | `crates/draw/src/controller/job.rs`가 부르는 `send_guarded_mention`과 `send_guarded_image`다. 확인과 발송 사이에 만료·정리가 끼어들 수 있다. 발송 오류여도 이미 전달됐을 수 있어 `delivered`를 참으로 둔다. 성공이면 `handoff_completed`, 실패면 `outcome_unknown`이다. 성공 기록은 대화 상태 저장 전에 단계 기록에 남으므로 그 뒤 시간 초과가 나도 `handoff_completed`로 정산한다. |
| `Finish` | `crates/draw/src/controller/settle.rs:finish_operation` → `crates/quota/src/draws.rs:finish_draw` → `transition`이 한 트랜잭션(`Priority::High`)에서 `transition_draw.sql`과, 결과가 `released`이고 과금된 draw면 `refund_usage.sql`을 실행한다. `transition_draw.sql`은 `provider_started`에서 `handoff_completed`·`failed`·`released`로 갈 때 처리권이 살아 있어야 한다(`claim_expires_at > ?4`, 모델의 `rowLive`). 적용되지 않으면 `ClaimLost`이고 행은 그대로다. `crates/service/src/lane.rs`는 실행 task가 끝나거나 시간 초과·종료로 중단된 task의 종료를 기다린 뒤에만(또는 실행하지 않고) `ChildJob`의 `settle`을 한 번 부르므로 정산은 실행 단계 뒤에 온다. 거절된 작업은 `run`을 실행하지 않고 버린 뒤 `settle`만 한 번 부른다. |
| `LeaseExpires` | 벽시계가 그 행의 `claim_expires_at`을 지난다. 행마다 따로 일어나므로 만료 순서를 모두 허용한다. |
| `Sweep` | `crates/quota/src/retention.rs:expire_due_draw_claims`(`select_due_draws.sql` → `ledger.rs:expire_draws`)와 inbox 복구가 부르는 `crates/quota/src/reconciler.rs:InboxDrawReconciler::reconcile_inbox_draws`다. 만료된 `reserved`는 `released`와 환불, 만료된 `provider_started`는 `outcome_unknown`이 된다. |
| `NextDay` | KST 날짜가 바뀐다. |
| `PruneUsage` | `crates/quota/src/retention.rs:prune_usage_before` → `prune_usage_before.sql`이다. 과금된 활성 draw(`charged`이고 `reserved`, `provider_started`, `outcome_unknown`)가 가리키지 않는 과거 날짜 행만 지운다. 모델은 오늘보다 이른 모든 날짜를 허용하므로 실제 보존 기간(`AI_USAGE_RETENTION_DAYS`, 기본 30, 최소 7)보다 넓다. |

## 모델과 구현의 차이

- **시작 실패:** 커밋 결과 불명만 `outcome_unknown`이고, 시작 전이가 커밋되지 않은 실패는 공급자를 부르지 않았으므로 `released`와 환불이다.
  모델의 `Start` 실패 분기(`outcome_unknown`)에 대응하는 구현 경로는 없고, 구현의 결과는 같은 상태에서 가능한 `SkipStart` → `Finish`(`released`) 경로와 같다.
  모델은 이 경로를 이미 탐색하므로 고치지 않았다.
  이 분기를 직접 검사하는 Rust 테스트는 없다.
- **grounding 순서:** 시작 전에 grounding을 하고 실패하면 `released`와 환불이다(`grounding_failures_are_refunded`, `interruptions_before_the_provider_call_are_refunded`).
  `SkipStart`에 해당한다.
  Gemini/Vertex 백엔드는 grounding 없이 프롬프트를 그대로 넘기므로(`Grounded::passthrough`) 이 실패 분기는 OpenAI 백엔드에만 있다.
- **보내지 않은 공급자 오류:** 공급자에 닿지 않은 오류(OpenAI의 차단기 열림·잘못된 요청·미지원·지시문 오류, Gemini/Vertex의 요청 빌드·토큰 획득·모델 파라미터 오류)는 `provider_started` → `released`로 정산하고 환불한다(2026-12-05 사용자 결정).
  `errors_raised_before_the_provider_call_are_refunded`(잘못된 편집 이미지 형식)가 검사한다.
  환불된 draw는 재전달 때 다시 회수될 수 있으므로 `SingleProviderCall`이 공급자 호출만 센다.
- **발송 뒤 시간 초과:** 발송 성공을 먼저 기록하므로 시간 초과 뒤에도 `handoff_completed`로 정산한다(`delivered_images_settle_as_handled_after_a_timeout`). `SendImage` 성공 경로에 해당한다.
- **inbox 복구 연결:** 운영 조립 `chatbot/src/runtime/production.rs:core`가 `Core.reconciler`에 `InboxDrawReconciler`를 넣는다.
  `chatbot/src/runtime/serve.rs:launch`가 이를 `Parts.reconciler`로 넘기고, `chatbot/src/app/assemble.rs`가 inbox `Repository::new`에 주입해 `recover_expired_claims`가 부른다.

## 검출력 확인

아래 `DoubleRefund` 변이는 `mutations/DoubleRefund.cfg`로 저장소 안에서 `verify-tools.sh formal`과 함께 자동 실행되며, 나머지 다섯 변이는 저장소 밖 사본에 하나씩 넣었다.
다른 불변식이 먼저 위반되는 변이는 대상 불변식만 둔 설정으로 다시 실행했다.
변이 없는 원본은 위 결과대로 통과했다.
Rust 코드로 대응을 다시 쓴 뒤(2026-12-04) 다섯 변이를 다시 넣어 모두 같은 깊이에서 종료 12와 해당 불변식 위반을 확인했다.
공급자에 보내지 않은 오류의 환불을 반영한 뒤(2026-12-05) 다섯 변이와 새 분류 변이를 다시 넣어 모두 종료 12와 표의 불변식 위반을 확인했다.
깊이가 바뀐 행에는 날짜를 적었다.
r1.0.26 동기화(2026-12-05)에서 여섯 변이를 다시 넣어 모두 표와 같은 깊이에서 종료 12와 표의 불변식 위반을 확인했다.
main `d55af9de0` 동기화(2026-12-09)에서도 여섯 변이를 다시 넣어 모두 표와 같은 깊이에서 종료 12와 표의 불변식 위반을 확인했다.
main `1404019cc` 동기화(2026-12-22)와 main `2d31949d1` 동기화(2026-12-23)에서는 저장소 밖 다섯 변이를 다시 넣어 모두 표와 같은 깊이에서 종료 12와 표의 불변식 위반을 확인했다.

| 규칙 | 망가뜨린 경계 | 관찰한 결과 |
|---|---|---|
| `UsageMatchesLedger` | `transition_draw.sql`이 이미 `released`인 행에도 `released` 전이를 허용한다(이중 환불). | 한도 2. m1 예약 → 작업 미실행 → m2 예약 → m1 만료 → 만료 정산 환불 → m1 정산 환불. 깊이 7, 종료 12. |
| `UsageMatchesLedger` | `crates/quota/src/draws.rs:transition`의 환불 조건에서 `landed == DrawState::Released`를 뺀다. | 한도 1. 예약 → 공급자 시작에서 환불. 깊이 3, 종료 12. |
| `WithinLimit` | `reserve_usage.sql`의 `WHERE image_quota_usage.usage_count < ?3`을 뺀다. | 한도 1. 두 메시지 예약. 깊이 3, 종료 12. |
| `SingleProviderCall` | `reclaim_draw.sql`이 `outcome_unknown`도 회수한다. | 대상만 둔 설정: 예약 → 시작 → 생성 → 정산 → 재전달 예약 → 시작 → 생성. 깊이 8, 종료 12(2026-12-05). |
| `SingleProviderCall` | `crates/draw/src/creator/error.rs`의 `ProviderFailure::never_sent`가 공급자에 닿은 오류도 포함한다(모델: `outcome_unknown` 결과를 `released`로 정산). | 기본 설정. 예약 → 시작 → 생성 → 정산 환불 → 재전달 예약 → 시작 → 생성. 깊이 8, 종료 12(2026-12-05). |
| `DeliveredStaysCharged` | `expire_draws.sql`이 만료된 `provider_started`도 `released`로 바꾸고 환불한다. | 기본 설정에서는 `SingleProviderCall`이 먼저 위반된다(깊이 8). 대상만 둔 설정: 예약 → 시작 → 생성 → 확인 → 발송 → 만료 → 재전달 예약. 깊이 8, 종료 12(2026-12-05). |

## 범위와 한계

만료 정리가 먼저 예약을 환불한 뒤 늦은 작업이 다시 환불을 요청하면 정산 결과는 미확정이다. 이때 예약 때의 남은 횟수는 안내하지 않는다.
`crates/draw/src/controller/tests/interrupt.rs`에서 만료 정리와 늦은 정산을 순서대로 실행해 사용량과 안내를 확인한다. `crates/service/src/tests/recovery/charged.rs`는 시작과 결과 불명 정산의 커밋을 모두 확인하지 못한 경우에도 나중에 환불될 수 있는 잔액을 안내하지 않는지 검사한다. 안내 내용은 모델 밖이며 `Sweep`과 `Finish`의 원장 전이는 바뀌지 않는다.

- 사용자 1명, 메시지 2개, 메시지마다 시도 2개, 날짜 2개, 한도 1과 2다. 같은 메시지의 재전달은 언제든 겹칠 수 있게 두어 inbox 처리권보다 넓게 탐색한다. 진행성(모든 draw가 언젠가 정산됨)은 검사하지 않는다.
- 면제 방·사용자와 한도 0은 제외했다. 이때 `charged`가 거짓이라 사용량을 건드리지 않는다. 모델의 draw는 모두 과금 대상이다.
- 날짜는 트랜잭션 시점의 `day`로 둔다. 실제로는 `Enforcer::reserve_draw`가 KST 날짜를 트랜잭션 직전에 읽어 자정 근처에서는 전날로 과금될 수 있다. 최소 보존 기간이 7일이라 그 날짜 행이 이미 정리됐을 수는 없다.
- `prune_draw_operations.sql`의 draw 행 삭제는 제외했다. 같은 메시지의 inbox 행이 남아 있으면 지우지 않으므로, 재전달은 기존 draw를 본다. inbox 보존 기간 뒤의 재전달은 inbox 계약 밖이다.
- 소유자·대상 불일치 오류와 DB 오류의 rollback, `remaining` 표시값, 사용자 메시지, `Processing::report(Outcome::Unknown)`, `classify_inbox.sql`의 inbox 상태 분류는 TLA+ 모델에서 제외했다.
  `crates/quota/src/tests/properties.rs`의 SQLite `proptest` 상태 머신 오라클이 실제 SQLite 트랜잭션 위에서 예약·한도 초과 롤백·시작·체크·정산·만료·수거·구식 토큰 거부(`ClaimLost`)와 `draw_operations.state`·사용량 행 일치를 추가 검증하며, 그 밖의 경로는 `crates/quota/src/tests/draws.rs`, `crates/quota/src/tests/reconciler.rs`, `crates/state/src/storage/webhook_inbox/tests/recovery.rs`, `crates/quota/src/tests/retention.rs`, `crates/commands/src/question/tests/prune.rs`와 `crates/draw/src/controller/tests/`가 검사한다.
- 위 파일(`seal.sha256`에 봉인한 quota SQL·control/reconciler/job 경로와 `never_sent` 판정 파일 포함)이나 `shared-rs` `sqlitedb` 버전이 바뀌면 각 동작의 트랜잭션 경계를 다시 확인한다.
  기본 설정의 통과와 위 변이의 위반을 다시 확인한 뒤에만 동기화 커밋을 옮긴다.

## r1.0.45 구현 대조

세션 문맥을 읽지 못하면 그림 예약 전에 중단합니다.
예약 뒤의 원장·정산·환불 전이에는 변화가 없습니다.
준비 실패에서 예약과 작업이 없고 잠금이 해제되는지는 `session_read_failure_prevents_paid_reservation_and_releases_all_locks`에서 확인합니다.

## r1.0.46 구현 대조

`crates/draw/src/controller/admit.rs`에서 `resolve_session`을 `LockScope::Draw`와 `snapshot_locks`(`LockScope::Ask`·`LockScope::Image`) 확보 뒤로 옮겼으며, 세션 해석과 준비는 여전히 `reserve` 이전에 끝납니다.
예약 뒤의 `draw_operations` 원장·사용량·정산·환불 전이와 SQL은 변경되지 않았습니다.

## 1a76e37e 기준 작업 트리의 예약과 정산

`711c1587` 이후의 실제 쓰기 경계를 다시 확인했습니다. 기존 모델의 호출 횟수는 **이미지 생성·편집 공급자 호출**을 뜻합니다. 웹 검색 요청 수와 커밋을 기다리는 Rust future의 상태는 모델의 변수가 아닙니다.

| 모델 경계 | 구현과 별도 검증 |
|---|---|
| `Reserve` | `crates/commands/src/sessioncmd/planning.rs`는 기존 대화를 지우지 않고 사용할 세션과 필요한 자리를 결정합니다. `crates/quota/src/draws.rs`는 소유자·스레드·삭제 상태·수신함 임대를 확인한 뒤 예약과 할당량을 한 트랜잭션에서 적용합니다. 새 예약이 취소된 호출자에게 돌아오면 `reserve_owned`가 같은 토큰의 예약만 환불합니다. |
| `SkipStart` | OpenAI 검색 전에 `begin_grounding`이 수신함과 그림의 처리권을 검사합니다. 검색 실패와 이미지 요청 전 취소는 환불됩니다. 유료 검색이 시작된 뒤 결과가 불명확하면 웹훅 복구가 자동 재시도를 막습니다. |
| `Start` | `start_draw`가 두 임대와 삭제 상태를 확인합니다. 쓰기 성공을 확인한 뒤에만 메모리의 `ProviderRequested` 단계로 갑니다. 명시적으로 커밋 여부가 불명확하면 보수적으로 `outcome_unknown`을 유지합니다. DB 대기 도중 취소되어 이미지 호출이 없었을 때는 `reserved` 또는 `provider_started`에서 같은 토큰으로 환불할 수 있습니다. |
| `CheckClaim` | 멘션 직전과 실제 이미지 직전에 각각 다시 검사합니다. 두 번째 확인 뒤 실제 전송 사이에 임대가 끝날 수 있습니다. 모델은 그 사이의 네트워크 인계를 원자적으로 보장하지 않습니다. |
| `Finish` | 환불·결과 불명·확정 인계는 원장의 토큰과 상태를 기준으로 정산합니다. 만료된 수신함이 새 작업이나 발송을 시작할 권한과 이미 발생한 비용을 정산할 책임을 구분합니다. |

다섯 불변식과 기존 상태 범위를 유지했습니다.
별도 사본에서 만료 후 환불은 `DeliveredStaysCharged`, 한도 무시는 `WithinLimit`, 잘못된 재선점과 발송 분류는 각각 `SingleProviderCall`, 시작 시 사용량 훼손은 `UsageMatchesLedger`를 위반했습니다.
다섯 변이 모두 종료 코드는 12였습니다.
저장소 내 `DoubleRefund`는 정식 검사에서 따로 실행합니다.
`crates/draw/src/controller/admit/tests.rs`의 취소 시험, `tests/interrupt.rs`와 `crates/service/src/tests/recovery/draw.rs`에서 실제 트랜잭션과 중단 시점을 검사합니다.

0009를 적용할 때 구버전 예약·해제 행만으로는 검색 미실행을 확정할 수 없습니다.
최초 대기열 거절이 입증된 경우를 제외하고 시도 이력이 있는 해당 수신함 행은 수동 검토 대상입니다.
구버전의 검색 호출 횟수는 이 모형이 세지 않습니다.
기한이 지난 예약의 이미지 할당량은 기존 `Sweep`과 같은 원장 정리에서 처리합니다.
`crates/quota/src/tests/command_migration.rs`가 두 번 재기동해도 한 번만 환불되는지 검사합니다.

### 세션 용량과 저장 순서

`crates/session/src/planning.rs`에서 작업이 살아 있는 동안 질문과 그림의 대상 ID를 공유합니다.
`crates/commands/src/sessioncmd/planning.rs`는 만료된 목록에 다시 들어갈 세션까지 세고, 같은 ID를 두 작업이 사용하면 한 자리로 셉니다.
선택 변경은 `activation_id`로 구분합니다.
실제 저장 시점에 남은 작업과 진행 중인 그림 기록을 다시 확인합니다.
그림이 완료되면 이전 계획이 계속 자리를 점유하지 않습니다.
이 규칙은 `crates/service/src/tests/recovery/draw.rs`에서 순서를 바꿔 검증하며, 할당량 모델의 상태 변수에는 포함하지 않습니다.

`crates/platform/src/sqlite.rs`가 읽기 작업을 추적하고 쓰기 트랜잭션의 시각을 정합니다.
`crates/state/src/storage/statedb.rs`는 0004 이전 그림이 남은 DB를 거절한 뒤 스키마 적용과 영수증 복원을 순서대로 요청합니다.
0011은 활성 선택의 세대 값을 추가하며, 0012는 만료·진행 중인 그림·미완료 답변 인덱스와 복구에 필요한 세션을 조회하는 뷰를 추가합니다.
둘 다 예약·차감·환불 상태 전이를 변경하지 않습니다.

`crates/session/src/queries/count_owned_sessions.sql`과 `occupies_session_slot.sql`은 목록에 남아 있지 않은 세션의 미완료 답변도 예약으로 봅니다.
기존 답변 여러 건과 같은 세션의 새 작업은 한 자리만 점유합니다.
목록 만료 전후의 복구와 새 그림의 순서를 바꾼 경합은 Rust 통합 시험으로 검사합니다.
이 경우의 세션 용량은 모델의 이미지 횟수 한도와 별개입니다.

## r1.0.50에서의 그림 멘션과 인계

`crates/draw/src/controller/job.rs`의 `DrawHandoff`는 수신함과 그림 예약의 처리권을 검사합니다.
`crates/service/src/runtime/jobs.rs`에서 닉네임을 조회한 후 실제 멘션 인계와 이미지 인계에 같은 검사를 사용합니다.
전송을 재발급할 때도 `crates/features/src/irisreply/delivery.rs`에서 다시 검사합니다.
이 변경으로 공급자 호출 횟수, 예약과 환불의 기준은 달라지지 않습니다.
재발급 시점은 [ReplyOwnership](../ReplyOwnership/COVERAGE.md)과 `crates/service/src/tests/recovery/ownership.rs`에서 다룹니다.
그림·수신함 토큰의 실제 결합은 Rust 시험으로 확인합니다.

그림 요청의 승인·정산 안내는 요청의 방 ID로 SQLite에서 읽어 둔 문구를 선택합니다. 예약, 사용량 기록, 환불의 판정과 트랜잭션 경계는 유지합니다.

`crates/features/src/irisreply/delivery.rs`는 전송 확인을 접수 시점부터 35초까지 기다리고, 상태 조회를 재시도해도 같은 기한을 씁니다.
확인하지 못한 이미지는 전처럼 `outcome_unknown`으로 정산하며 다시 생성하거나 보내지 않습니다.
그림 앞에 보내는 멘션은 `crates/draw/src/controller/job.rs`에서 10초까지만 기다린 뒤 이미지 인계 직전의 검사로 넘어갑니다.
모델은 대기 시간을 다루지 않으므로 예약, 공급자 호출과 환불의 전이는 그대로입니다.

`crates/features/src/irisreply/delivery.rs`는 Iris가 이미지 접수를 429로 거절하면 같은 이미지와 요청 ID로 최대 7번까지 보냅니다.
보낼 때마다 `DrawHandoff`가 처리권을 새로 확인하므로 `CheckClaim` 뒤에 `SendImage`가 오는 순서는 그대로입니다.
끝까지 거절되거나, 429를 받은 뒤 전송되지 않은 것이 확인된 채 끝나도 전처럼 `outcome_unknown`으로 정산하고 환불하지 않습니다.
모델은 한 실행 안의 전송 횟수를 다루지 않으므로 예약, 공급자 호출과 환불의 전이는 그대로입니다.

`crates/features/src/irisreply/delivery.rs`는 접수 재전송 횟수와 접수 뒤 상태 조회의 재시도 횟수를 따로 셉니다.
이미지는 전처럼 최대 7번까지 보내고, 조회 재시도는 접수 시점부터 35초 안에서 끝납니다.
모델은 한 실행 안의 전송 횟수와 대기 시간을 다루지 않으므로 예약, 공급자 호출과 환불의 전이는 그대로입니다.

`crates/service/src/reply.rs`는 세션 초기화·생성이나 가드 위반 횟수를 저장한 뒤 답장을 보내지 못하면 명령을 다시 실행하지 않고 영구 실패로 보고합니다.
그림 요청에서는 예약 전에 입력이 차단된 경우만 여기에 해당합니다.
예약과 이미지 정산에 쓰는 안내는 이 표시를 쓰지 않으므로 예약, 공급자 호출과 환불의 전이는 그대로입니다.

`crates/draw/src/controller/settle.rs`는 원장에 `failed`를 저장한 뒤 실패 안내를 보내지 못하면 수신함에 영구 실패를 보고합니다.
정산 기한이 지나 안내를 시도하지 못한 경우도 같습니다.
보고는 `Finish`의 원장 쓰기가 끝난 다음에 정해지고 사용량을 바꾸지 않습니다.
수신함은 이 메시지를 다시 실행하지 않는데, 모델은 두 번째 시도가 없는 경로도 이미 포함합니다.
따라서 예약, 공급자 호출과 환불의 전이는 그대로입니다.
`crates/service/src/tests/recovery/charged.rs`에서 공급자를 다시 부르지 않고 사용량이 1로 남는지 확인합니다.
