# Execution partition and worker timeout contract

이 문서는 webhook admission부터 durable inbox claim, command/draw worker, paid-work admission, timeout finalization까지의 직렬화 경계를 정의합니다.
이 계약은 worker 수나 queue 크기와 무관한 correctness contract입니다.

## Canonical execution partition

실행 partition은 `crates/features/src/types/execution_partition.rs`의 `ExecutionPartition`과 `ExecutionPartition::resolve`에서만 결정합니다.
durable inbox와 paid-work limiter는 서로 lane을 다시 추론하거나 key 문자열을 조립하지 않고 이 canonical 결과를 소비해야 합니다.

- identity: trim된 Kakao/Iris user ID
- lane: `standard` 또는 `draw`
- ordering partition key: durable inbox가 hash하기 전의 legacy-compatible raw key
- paid-work key: limiter가 사용하는 동일 identified key 또는 identity-less fallback key

`standard`에는 일반 질문과 일반 상태 변경 명령이 포함됩니다.
`draw`에는 이미지 생성/수정 작업만 포함됩니다.
새로운 lane을 추가하려면 resolver, durable claim, limiter, persisted compatibility test, 동시성 행렬을 함께 변경해야 합니다.

## Ordering key와 ordering partition

`ordering_key`는 `room + thread`의 대화 경계입니다. `ordering_partition`은 그 대화 경계 안에서 실제로 순서를 보존할 실행 partition입니다.

| 조합 | 실행 관계 |
| --- | --- |
| A/standard + B/standard | 병렬 |
| A/standard + A/draw | 병렬 |
| A/standard + A/standard | 직렬 |
| A/draw + A/draw | 직렬 |
| identity 없음, 같은 room/thread | lane과 무관하게 기존 범위로 직렬 fallback |

같은 room/thread라는 이유만으로 identified user 전체를 다시 하나의 queue로 합치지 않습니다. 반대로 같은 사용자의 같은 lane 순서를 제거하지 않습니다.

## Identity-less fallback

user identity가 없으면 기존 canonical builder가 room/thread digest를 partition으로 사용합니다.
이 partition의 standard/draw는 직렬화되고 identified partition과는 분리됩니다.

paid-work limiter는 같은 room/thread에서 lane을 제거한 fallback key를 사용합니다.
따라서 identity-less `standard`와 `draw`가 서로 우회하지 못합니다.
identity가 없는 작업을 임의의 가짜 user ID나 빈 문자열 + lane으로 분리하지 않습니다.

## Persisted key compatibility

identified partition의 hash 전 raw encoding은 다음과 같이 고정되어 있습니다.

```text
<trimmed-user-id>\x1f<lane>
```

repository는 이 raw key를 `sha256:<lowercase-hex>`로 변환합니다.
공용 inbox의 `ordering_key`는 `<room/thread digest>:<partition digest>`이며 각 digest의 기존 입력과 encoding은 유지합니다.

이 encoding을 바꾸면 동일한 logical partition이 두 key로 갈라져 같은 사용자의 같은 lane 작업이 동시에 실행될 수 있습니다.
변경이 필요하면 migration과 drain 전략, golden contract test, rollout/rollback 절차를 먼저 설계해야 합니다.
canonical builder 외부에서 separator나 persisted key를 직접 만들지 않습니다.

## 수신함 작업 선택과 소유권

[후보 선택 SQL](../../../crates/state/src/storage/webhook_inbox/queries/claim_candidates.sql)과 소유권 갱신은 SQLite 단일 작성자의 같은 트랜잭션에서 실행합니다.
실행 가능한 `pending` 행을 `available_at, created_at, id` 순으로 읽고 같은 `ordering_key`에 더 작은 `id`의 `pending` 또는 `processing` 행이 있으면 건너뜁니다.
선행 행이 재시도 대기 중이어도 뒤 행이 먼저 실행되지 않습니다.

[처리 가능 시각 인덱스와 순서 키 인덱스](../../../crates/state/src/storage/webhook_inbox/store.rs)를 함께 사용합니다.
시각 순서에서 막힌 행이 나오면 [키별 첫 행](../../../crates/state/src/storage/webhook_inbox/queries/partition_heads.sql)도 하나씩 읽습니다.
시각 순서의 결과가 확정되면 그대로 사용합니다.
모든 키를 먼저 확인했다면 그중 실행 가능한 행을 같은 기준으로 정렬합니다.
두 결과는 섞지 않습니다.
비어 있는 경우에는 읽기 연결에서 감지하고 쓰기를 생략합니다.
대기열의 남은 자리와 정산 허용량의 남은 자리 중 적은 쪽을 넘겨 선점하지 않습니다.
선점한 행은 작업자 자리가 날 때까지 기다릴 수 있습니다.
다음 실행 기한과 작업 완료 신호를 기다리며, 별도 신호가 없는 경우에도 설정된 주기로 확인합니다.

작업을 소유하려면 `UPDATE ... RETURNING`에서 상태를 바꾸고 시도 수, 토큰, 임대 기한을 받아야 합니다.
만료된 작업은 [복구 절차](../runbooks/webhook-inbox.md)를 거칩니다.
이전 토큰으로는 결과를 정산하거나 새 부수 효과를 시작할 수 없습니다.
이미 외부에 전달된 요청의 취소까지 보장할 수는 없습니다.

## 유료 작업과 세션

`ExecutionPartition::paid_work_key()`로 실행권을 얻습니다.
같은 사용자도 `standard`와 `draw`를 동시에 사용할 수 있습니다.
일반 신규 작업이 경합하면 `bot.errors.already_processing`으로 알립니다.
이미 저장한 답변을 재개할 때 잠금이 바쁘면 원래 답변을 보존하고 다시 시도합니다.
이때 별도 안내로 원래 작업을 완료하지 않습니다.

[세션 선택](../../../crates/commands/src/sessioncmd/planning.rs)은 소유자와 스레드, 현재 세션, 동시 작업이 확보한 자리를 확인합니다.
같은 새 스레드의 질문과 그림은 ID 하나를 공유합니다.
질문은 전송할 답변을 SQLite에 저장할 때, 그림은 전송을 확인한 뒤 턴을 기록할 때 [세션을 공개](../../../crates/commands/src/sessioncmd/publication.rs)합니다.
그전에는 기존 세션을 정리하지 않습니다.
작업 중 세션을 다시 불러오면 같은 세션이어도 선택 이력이 바뀝니다.
이후 그림 완료가 그 선택을 덮거나 다른 세션의 고정으로 필요한 자리가 사라지지 않도록 같은 이력을 확인합니다.

[진행 중인 세션 계획](../../../crates/session/src/planning.rs)은 소유자와 작업 종류에 따라 약한 참조로 보관합니다.
세션 메타데이터가 남아 있어도 목록에 유효한 항목이 없으면 다시 한 자리가 필요합니다.
다만 미완료 답변이 있으면 [해당 세션의 자리](../../../crates/session/src/queries/occupies_session_slot.sql)를 이미 점유한 것으로 봅니다.
[전체 사용량](../../../crates/session/src/queries/count_owned_sessions.sql)은 같은 세션의 여러 답변을 한 번만 세고, 다른 소유자나 삭제 표식이 있는 목록 밖 항목을 제외합니다.
동시 작업 간에 서로 다른 ID만 세고 실제로 저장할 때 끝난 작업의 보호를 해제합니다.
재시작 후에는 SQLite의 영수증과 임대 기록으로 판단합니다.

## 주기적인 세션 정리

[만료 루프](../../../chatbot/src/app/loops.rs)는 시작할 때와 1분마다 각 영역에 3초씩을 배정합니다.
세션은 [상한 초과분](../../../crates/session/src/queries/list_overflow_sessions.sql)을 먼저, 남은 수만큼 [목록에서 빠진 오래된 기록](../../../crates/session/src/queries/list_stale_unindexed_sessions.sql)을 고릅니다.
한 번에 512개까지 읽고, 대상이 없으면 세션 삭제용 쓰기 작업을 넣지 않습니다.
첫 조회에 바쁜 소유자가 많이 섞이면 같은 우선순위로 더 찾아봅니다.

쓰기 연결은 16개씩 묶어 같은 기한 안에 처리합니다.
각 트랜잭션에서 방·사용자·세션 ID를 모두 대조하고 잠금, 고정, 활성, 삭제 표식, 보류 중인 응답·그림을 다시 확인합니다.
순위는 보존 대상이 먼저이고 나머지는 살아 있는 문맥, 목록 점수, 갱신 시각, 순번, 세션 ID의 내림차순입니다.
삭제 후보보다 먼저 보존할 행이 상한 개수만큼 있으면 그 후보는 여전히 상한 밖입니다.
후보가 바뀌면 그 항목을 건너뛰며 같은 작업에서 다른 항목으로 대체하지 않습니다.
한 묶음의 오류는 해당 트랜잭션을 롤백합니다.
다음 주기에는 현재 DB에서 다시 고릅니다.

## 실행 시간 예산

외부 검색을 별도로 호출하는 경우에만 `grounding` 시간을 더합니다. [서비스 옵션](../../../crates/service/src/options.rs)과 [공통 계산](../../../crates/platform/src/workerbudget.rs)을 사용합니다.

```text
grounding = WEB_SEARCH_GROUNDING_TIMEOUT (별도 검색을 사용하는 경우), 그 외 0
command.ask_timeout_ms >= AI_STREAM_TIMEOUT + command.cleanup_timeout_ms + grounding
```

예를 들어 스트림 900초와 정리 15초에 검색을 사용하지 않으면 최소 915초입니다.
검색 예산이 30초면 최소 945초입니다.
명시한 값이 부족하면 기동을 거절합니다.
Toss 주식 명령은 인증, 검색, 거래시간·시세·차트 조회와 카드 렌더링을 포함해 `command.stock_timeout_ms`를 최소 240000ms로 설정해야 합니다.

Iris가 접수한 답장의 전송 확인은 텍스트·파일·이미지 모두 접수 시점부터 최대 35초 기다립니다.
[조회 간격](../../../crates/features/src/irisreply/policy.rs)은 처음 3초 동안 텍스트·파일 100ms, 이미지 300ms이고 그 뒤에는 1초입니다.
상태 조회가 일시적으로 실패해 다시 조회해도 이 기한은 늘어나지 않습니다.
기한 안에 확인하지 못하면 다시 보내지 않고 결과 불명으로 처리합니다.
멘션 모음은 예외로, 사용자의 다음 메시지에서 같은 요청 ID로 다시 보내며 Iris가 중복을 거릅니다.
그림 앞에 보내는 멘션은 그림을 보낼 시간을 남기도록 10초까지만 기다립니다.
이 대기는 작업별 제한 시간 안에 포함되므로, 남은 작업 시간이 35초보다 짧으면 작업 제한 시간이 먼저 끝납니다.

## 정산과 종료

[전송 승인](../../../verification/tla/ReplyOwnership/COVERAGE.md)은 전송 표식과 구분합니다.
각 인계와 재발급 직전에 현재 토큰과 임대를 확인합니다.
확인 후 이미 시작한 통신은 취소를 보장할 수 없습니다.
처리권을 잃은 담당자가 영수증·사용량·대화 턴을 덮어쓰지 않도록 쓰기 트랜잭션에서 처리권을 다시 확인합니다.

전송을 확인한 후 저장을 맡긴 영수증은 처리 중인 명령이나 수신함 작업에 등록합니다.
쓰기 대기 기한은 사용량 쓰기 한도와 해당 작업의 정리 한도 중 짧은 값입니다.
명령 작업은 영수증을 기다리는 시간을 최종 처리 예산에 포함합니다.
시작한 쓰기는 커밋 결과를 확인한 뒤 처리권을 놓습니다.

[명령 실행 단계](../../../crates/service/src/command.rs)와 실제 전송 결과를 함께 사용합니다.
실행 전 시간 초과·패닉은 별도 정리 예산으로 [안내](../../../crates/service/src/failure.rs)할 수 있습니다.
외부 호출이 시작됐으나 결과를 모르면 `outcome_unknown`으로 처리합니다.
명확한 영구 거절은 `permanent`로 처리합니다.
재시도 가능 여부를 결정할 때는 [영속 기록](../../../crates/state/src/storage/webhook_inbox/settle.rs)을 대조합니다.
안내 전송 성공만으로 불명확한 원래 작업을 성공 처리할 수 없습니다.

중단 요청과 마지막 실행이 겹치면 작업이 실제로 끝날 때까지 기다립니다.
정상 반환을 확인하면 중단 요청만으로 재시도하지 않습니다. 앞서 보고한 실패나 결과 불명, 자식 작업과 영수증의 결과는 그대로 정산에 반영합니다.
작업이 실제로 취소되면 시간 초과와 종료를 구분합니다.

[작업 실행기](../../../crates/service/src/lane.rs)는 작업마다 정산 함수를 한 번 호출합니다.
승인된 정산의 대기 포함 예산은 `cleanup_timeout × ceil(finalize_capacity / finalize_concurrency)`입니다.
정산 자체에는 남은 예산과 개별 정리 기한 중 짧은 쪽을 적용합니다.
허용량을 모두 쓴 상태의 제출 거절도 호출자 쪽에서 직접 정산합니다.

- 취소 가능한 대기가 기한을 넘기면 해당 작업을 끝내고 `Unknown`으로 보고합니다. 잠금과 실행권을 반납한 다음 자식 완료를 알립니다.
- [이미 시작한 정산 쓰기](../../../crates/features/src/types/job.rs)는 결과를 확인할 때까지 추적합니다.
  그동안 잠금과 정산 슬롯을 보유하므로 실제 대기는 설정 기한을 넘을 수 있습니다.
  쓰기 결과를 기다리던 중 기한을 넘겼다면 새 안내 전송을 시작하지 않습니다.
- 그림의 변경 잠금은 입력 준비부터 예약, 실행, 정산까지 유지합니다. SQLite의 예약 기한은 별도입니다. 공급자 호출 전 미실행이 확정되면 환불합니다. 호출 결과가 불명확하면 발송·과금을 임의로 되돌리지 않습니다.
- [종료 단계](../../../chatbot/src/app/close.rs)는 수신과 접수를 멈추고 작업을 정리한 뒤 마지막 출력을 비우고 클라이언트를 닫습니다.
  선행 작업이 남으면 하위 작업에 중지 신호를 보내더라도 다음 종료 요청에서 완료를 다시 확인합니다.
  제한 시간에 끝나지 않은 단계를 별도 작업으로 중복 시작하지 않습니다.

## Draw edit state selection

이미지 생성/수정 여부는 prompt keyword로 판정하지 않습니다. `변경`, `삭제`, `this image`, `previous image`, `change`, `remove` 같은 문자열은 edit evidence가 아닙니다.

edit은 다음 중 실제 image bytes가 있는 경우에만 선택합니다.

- 현재 메시지의 이미지 첨부
- 이미지 메시지에 대한 명시적 reply
- 현재 thread 또는 open-chat anchor에서 조회한 유효한 `DrawState`

metadata만 있고 bytes가 없는 state는 폐기합니다.
room root의 오래된 state는 암묵적으로 재사용하지 않습니다.
root에서 edit하려면 이미지 첨부나 이미지 reply 같은 명시적 연결이 필요합니다.
output guard와 안전 재검사는 이 선택 정책과 별개이며 우회하지 않습니다.

[그림 저장 형식](../../../crates/state/src/storage/draw_context/record.rs)은 좌표와 기록 시각을 검증합니다.
[편집 상태 조회](../../../crates/draw/src/state/store.rs)는 한 SQLite 읽기 트랜잭션 안에서 스레드·앵커 후보의 메타데이터와 길이를 확인한 뒤 선택한 본문 하나만 가져옵니다.
다른 쓰기가 같은 스레드의 그림을 바꿔도 이미 고른 메타데이터와 본문은 같은 시점에 속합니다.
과거 저장 형식의 변환은 [0004 이행 코드](../../../crates/state/src/storage/statedb/draw_migration/legacy.rs)가 담당합니다.

## Provider envelope and breaker accounting

이미지 provider terminal envelope는 다음과 같이 분류합니다.

| status/result | 결과 | breaker |
| --- | --- | --- |
| `failed` + result 없음 | `Failure::NoGeneratedImage` | 제외 |
| `failed` + result 있음 | contradictory/malformed envelope | failure |
| `completed` + result 없음 | malformed envelope | failure |
| `completed` + 정상 base64 result | 성공 | success |
| 실패 이벤트 + 거절 code | `Failure::ImageGenerationRefused` | 제외 |

`Failure::NoGeneratedImage`는 개별 요청에서 이미지가 생성되지 않은 정상적 결과이며 provider 전체 장애가 아닙니다. 반복되어도 circuit breaker를 열어서는 안 됩니다.

텍스트와 이미지 `/responses` SSE는 같은 이벤트 규칙을 따릅니다.
실패 판정은 header `event:` type을 우선하고, header가 없으면 payload `type`을 쓰며 둘 다 앞뒤 공백을 지운 값으로 비교합니다.
`error`, `response.error`, `response.failed`, `response.incomplete` 이벤트는 위 result envelope와 구별되는 종단 실패이며, header만 실패 type이고 payload가 JSON이 아니거나 payload type이 달라도 즉시 `Failure::StreamFailed`를 반환합니다.
이후 이벤트를 읽지 않으므로 뒤따르는 `response.completed`가 성공으로 바꾸거나 EOF가 no-image로 바꾸지 못합니다.
오류에는 공급자 응답 본문을 포함하지 않으며 breaker failure로 집계합니다.
예외는 이미지 생성·편집 스트림의 거절입니다.
실패 이벤트의 정제된 code(`code`, `error.code`, `response.error.code` 순)가 `image_content_policy_violation`이나 `moderation_blocked`이면 `Failure::StreamFailed`를 `Failure::ImageGenerationRefused`로 함께 감싸고, 이 오류는 breaker에서 제외합니다.
사용자 입력 때문에 생긴 거절이라 provider 장애가 아니기 때문입니다.
code는 `image_generation_refused`·`image_edit_refused` 로그에 남깁니다.

실패가 아닌 이벤트는 header와 payload type이 같아야 합니다.
`response.output_text.delta`, `response.output_item.done`(이미지), `response.completed` 같은 의미 이벤트는 payload type이 공백 없이 정확히 일치해야 합니다.
그 밖의 type은 요청하지 않는 partial image 이벤트를 포함해 JSON 전체를 엄격히 풀어 검증한 뒤 무시하며, 풀 수 없는 JSON이나 범위를 넘는 숫자는 malformed envelope입니다.

이미지 생성 스트림의 비200 응답은 오류 본문을 64KiB까지 최대 5초 동안 읽어 정제된 code·type·param과 header request ID만 남깁니다.
본문 읽기가 실패하거나 시간 상한에 걸리면 본문을 버리고 상태와 request ID만 남기며, HTTP status 분류와 breaker 집계는 본문과 무관합니다.

## Change checklist

동시성, timeout, draw state 또는 provider 분류를 변경하는 PR은 최소 다음을 검증합니다.

- persisted raw key와 digest golden test
- cross-user/cross-lane 병렬성 및 same-lane 직렬성
- 수신함 선행 행, 지연 재시도, 경쟁 선점, 임대 만료와 이전 토큰의 정산 거절
- paid-work limiter와 inbox의 canonical partition 일치
- 별도 검색 여부에 따른 실행 예산의 경계 바로 전과 경계값, 명시한 값의 보존
- 종단·재시도 분기, 정산 중 취소와 진행 중 쓰기, 반복 종료 시 정산 횟수
- keyword-only fresh generation과 image-bytes evidence
- no-image·거절 breaker exclusion과 malformed envelope failure
- `cargo test --workspace --locked`, 관련 상태 DB 테스트 및 repository CI
