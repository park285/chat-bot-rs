# 답장 발송과 영수증의 처리권

동기화 커밋: b474ac83e4b6faf9d90bf87bd2addec0818be11b

런타임이 중지되면 `crates/webhook-inbox/src/item.rs`가 작업자를 기다리던 선점을 반납합니다. 앱이 반납을 기다리는 구간은 답장 발송 표식을 만들기 전이며, 이미 실행 중인 작업의 인계 승인과 영수증 처리 순서는 그대로입니다.

진행 안내와 본답은 각각 독립된 `Delivery::run`입니다. 생성이 끝나면 진행 안내를 취소하지만 접수·조회 횟수, 인계 직전 승인과 본답 영수증 대기 조건은 바뀌지 않습니다.
앞서 접수 429를 받은 적이 없고 미전송이 확인된 안내만 재시도 대기 중의 취소를 결과 불명으로 기록하지 않습니다. 다음 인계를 승인하면 다시 발송 중으로 봅니다.
진행 안내를 취소한 뒤 이전 답변을 저장하는 도중 호출자가 중단되면 정리 기한 안에서 쓰기 결과를 추적합니다. 같은 선점에 속한 본답의 저장이 확인된 경우에만 안내의 불확실성을 해소합니다. 새 요청 ID의 인계 직전 승인을 기다리는 동안에는 직전 미전송과 앞선 429를 구분합니다.
안내와 본답의 결과 합산, 여러 조각 중 일부만 전달된 경우는 단일 전송 모델 밖입니다. `crates/service/src/tests/recovery/question/progress.rs`와 `crates/service/src/tests/replies.rs`에서 확인합니다.

`crates/service/src/lane.rs`에서 작업자 대기를 마치면 대기열 표식을 한 번만 제거합니다. 폐기된 작업도 정산이 끝날 때까지 예약을 유지합니다. 작업자 허가증, 답장 전송 표식과 영수증을 기다리는 순서에는 변화가 없습니다.

종료나 시간 초과로 작업을 중단한 뒤 정리 중 패닉이 발생하면 이를 기록하되 이미 결정한 정산 사유는 유지합니다. `crates/service/src/lane/tests.rs`가 두 종료 사유를 검사합니다. 대기열 포화 안내 예약은 `queuefull.rs`가 저장 응답까지 소유하고, 취소 시 자기 토큰만 해제합니다. 이 안내와 질문 도움말 카드의 전송 제한은 수신함의 발송 처리권과 별개이며 모델 밖입니다.
실행하지 않은 작업과 정산을 마친 유료 작업 슬롯을 해제할 때도 패닉을 기록하고 정산 결과를 부모에게 넘깁니다. `Finalize`의 영수증 대기 순서와 발송 권한은 바뀌지 않습니다.
주식 이미지와 조회 실패 안내는 같은 명령의 전송으로 추적합니다. 작업 중단을 요청해도 실제로 정상 종료했다면 그 결과와 등록된 영수증을 사용합니다. 마지막 실행에서 반환한 결과와 중단 요청의 순서는 모델에 포함하지 않으며 `crates/service/src/lane/tests.rs`와 `crates/webhook-inbox/src/tests/shutdown.rs`에서 확인합니다.

전송 표식이나 직전 전송의 승인을 재사용하면 새 담당자가 정산한 뒤에 이전 담당자가 또 보낼 수 있습니다.
전송을 확인한 작업이 취소되었을 때 등록된 영수증을 기다리지 않고 처리권을 놓으면, 실제로 발송한 답변을 미전송으로 남길 수 있습니다.
도착했을 수 있는 답장을 미전송으로 분류하면 수신함이 그 명령을 처음부터 다시 실행합니다.
상태 조회의 재시도를 재전송 횟수와 합쳐 세면 늦게 접수된 답장은 조회를 충분히 재시도하지 못하고 결과 불명으로 끝납니다.

## 범위와 구현 대응

답장 하나를 보내는 `Delivery::run` 한 번과 원래 담당자 한 명, 만료와 후임자 한 명을 모델링합니다.
`owned`는 동일 메시지와 토큰, 유효한 임대가 모두 일치한 경우입니다.
`replaced`는 후임자의 임대가 유효해도 원래 토큰과 다른 경우입니다.
후임자가 어떤 경로로 들어왔는지와 수신함의 최종 상태는 [수신함 복구 모델](../WebhookInboxRecovery/COVERAGE.md)에서 별도로 다룹니다.
아래에서 경로 없이 적은 `delivery.rs`, `failure.rs`, `policy.rs`는 `crates/features/src/irisreply/`에 있습니다.

| 전이 | 실제 코드와 한계 |
|---|---|
| `Stage` | `crates/service/src/reply.rs::send_command_image` 및 `crates/service/src/commands/longtext.rs`의 효과 표식과 `crates/quota/src/usage/repository.rs`의 답변 준비를 구분합니다. DB 실패로 발송이 불가능한 경우는 발송 전 중단에 포함합니다. |
| `Expire`, `Replace` | `crates/state/src/storage/webhook_inbox/effect.rs::current_id`와 `queries/select_stale_claim.sql`에 입력되는 임대·토큰을 추상화합니다. 실제 시간 대신 기존 임대가 끝난 뒤 새 토큰이 올 수 있도록 합니다. |
| `Authorize`, `Dispatch` | `crates/service/src/scope.rs::ReplyGuard`가 발송 시도와 취소 결과를 추적합니다. `crates/features/src/irisreply/delivery.rs::handoff`가 첫 전송, 429 뒤의 재전송, 요청 ID 재발급마다 전송 직전에 승인을 확인합니다. 거절되면 다시 시도하지 않고 끝납니다. 표식 저장과 승인은 별개입니다. 모델도 확인과 전송 사이의 만료를 허용합니다. |
| `Reissue` | `delivery.rs::admit`이 부르는 SDK의 `send_with_reissue`가 인계 전 거절을 받으면 접수 시도 하나 안에서 요청 ID를 최대 두 번 재발급합니다. 새 접수 시도는 처음 요청 ID로 돌아갑니다. |
| `RefuseAdmission` | `failure.rs::DeliveryError::is_retryable`이 참인 접수 거절입니다. 미전송이 확인된 오류(인증 세대 조회에서 받은 429 포함)는 `unsent`, Iris가 접수를 거절한 429는 `limited`입니다. `policy.rs::RetryPolicy::backoff`가 남은 횟수를 확인합니다. |
| `EndAdmission` | 다시 보내지 않는 접수 오류입니다. 방 미참여와 명시적 영구 거절, 재발급 소진은 `permanent`입니다. 5xx와 연결 단절, 잘못된 접수 응답, 결과 불명·미인식 충돌, 다시 시도할 수 없는 미전송 오류는 `ambiguous`입니다. |
| `Admit` | SDK가 202와 접수 필드를 검증한 뒤 `delivery.rs::attempt`가 상태 조회로 넘깁니다. 중복을 포함해 접수만으로 바로 정산하는 전이는 없습니다. `success=false`도 `EndAdmission`의 `ambiguous`입니다. |
| `SettleStatus`, `FailStatus` | `delivery.rs::poll_until_settled`의 최종 상태와 재시도할 수 있는 조회 오류입니다. 재시도할 수 없는 조회 오류와 알 수 없는 상태는 `ambiguous`, 봇이 방에 없다는 실패는 `permanent`입니다. |
| `Elapse`, `TimeOut` | 접수 시점부터 35초인 확인 기한입니다. 시각 대신 언제든 일어날 수 있는 전이로 나타냅니다. |
| `Resume` | `delivery.rs::run`의 대기가 끝난 시점입니다. 접수 전이면 `sends`를 올려 승인부터 다시 받고, 접수 뒤면 `queries`를 올려 상태만 다시 조회합니다. |
| `Cancel`, `CommitReceipt` | `crates/service/src/runtime/answer.rs::settle_detached`가 등록한 영수증은 호출자 취소 후에도 남습니다. `crates/commands/src/question/replies.rs::settle`와 `crates/quota/src/usage/repository.rs::transition`이 실제 쓰기 트랜잭션에서 소유권을 다시 확인합니다. 동기 처리하는 표식의 중단은 영수증 없이 끝날 수 있습니다. 승인이 거절된 뒤 표식을 되돌리는 `crates/features/src/types/context.rs::not_sent`도 같은 소유권 확인을 거치므로 영수증 쓰기에 포함합니다. |
| `Finalize` | `crates/service/src/lane.rs`의 `join_receipts` 및 `crates/webhook-inbox/src/processing.rs`의 자식 결과 합산에 대응합니다. 착수한 영수증의 결과를 기다린 뒤 담당 작업을 종결합니다. |

전송 루프의 변수는 `delivery.rs::run`의 지역 변수를 따릅니다.

| 변수 | 구현 |
|---|---|
| `sends`, `queries` | 같은 이름의 재시도 횟수이며 둘 다 0에서 시작합니다. |
| `generation` | `send_with_reissue`의 재발급 세대입니다. |
| `admitted` | Iris가 응답 본문을 돌려줬는지입니다. 상태를 다시 조회할 때 `cached`가 남아 있는 것에 해당합니다. |
| `limited`, `remembered` | `limited`는 접수 429를 한 번이라도 받았다는 기록이고, `remembered`는 `rate_limited`에 저장된 거절입니다. 마지막 전송에서 받은 429는 저장하지 않으므로 둘을 나눕니다. |
| `elapsed` | 다음 조회를 시작하면 확인 기한에 닿거나 기한이 이미 지났다는 뜻입니다. |
| `cause`, `outcome` | 마지막 오류와 `Unconfirmed::from`, `last_error`를 거친 결과입니다. `unsent`는 `NotSent`이며 `crates/service/src/reply.rs::delivery_outcome`이 `Failed`로 옮깁니다. 결과가 나오기 전에 취소되면 `none`으로 남습니다. |

한도는 구현 값 그대로 접수 시도 7번(`SendLimit`), 상태 조회 시도 7번(`QueryLimit`), 재발급 2번(`ReissueLimit`)입니다.
앞의 두 값은 `RetryPolicy::DEFAULT`에서 옵니다.
한 접수 시도에서 최대 세 번 인계하므로 답장 하나의 승인은 최대 21번이며, 모델은 이를 모두 따로 확인합니다.

| 불변식 | 검사 내용 |
|---|---|
| `EachGrantOwned` | 모든 전송의 승인 시점에 처리권이 유효합니다. |
| `ReceiptOwned` | 다른 담당자의 영수증을 쓰지 않습니다. |
| `ReceiptDrained` | 대기 중인 영수증을 남겨 둔 채 최종 처리가 끝나지 않습니다. |
| `SendsBounded` | 접수 시도는 7번, 시도마다 승인은 3번을 넘지 않습니다. |
| `QueriesBounded` | 상태 조회 시도는 7번을 넘지 않습니다. |
| `StatusBudgetKept` | 조회 횟수가 다 되어 끝났다면 조회를 7번 모두 시도한 것입니다. 일곱 번째 전송에서 접수된 답장도 같습니다. |
| `AdmittedStopsHandoff` | 접수된 뒤에는 승인을 받거나 보내지 않습니다. |
| `WindowStopsRetry` | 확인 기한에 닿으면 조회를 다시 시도하지 않습니다. |
| `LimitedNotUnsent` | 접수 429를 받은 답장은 미전송으로 끝나지 않습니다. |
| `AdmittedUnsentOnlyFailed` | 접수 뒤 상태 조회에서 별도 사유 없는 `failed`를 확인해야 미전송으로 끝납니다. 그전에 429를 받았다면 결과 불명입니다. |
| `PermanentKept` | 영구 실패는 429를 받은 뒤에도 영구 실패로 남습니다. |

`TypeOK`는 자료형을 확인합니다.

모델은 다음을 단순화합니다.

- 대기 시간(200ms부터 두 배씩, `Retry-After`, 상한 5초), 조회 간격과 35초 기한의 실제 길이를 다루지 않습니다. 횟수 소진과 기한 도달이 어느 순서로든 일어날 수 있다고 봅니다. 아직 끝나지 않은 상태를 되풀이해 조회하는 것은 상태가 변하지 않는 단계입니다.
- Iris와 SDK의 응답은 분류한 결과로만 구분하며 어떤 순서로든 올 수 있습니다. SDK가 오류를 미전송, 429, 영구 실패로 나누는 판단은 검사하지 않습니다.
- 요청 ID 충돌(내용 불일치, 이미 존재)의 결과는 호출하는 쪽에 따라 다릅니다.
  이미지는 영구 실패, 일반 텍스트는 결과 불명이고, 저장한 답변은 차단 기록에 성공하면 영구 실패, 아니면 결과 불명입니다.
  모델은 `permanent`와 `ambiguous` 양쪽으로 나타내므로 `PermanentKept`는 이 충돌의 분류를 보장하지 않습니다.
- 요청 ID의 문자열은 다루지 않습니다. 재발급 ID를 만들지 못해 바로 끝나는 경우는 `EndAdmission`의 `permanent`에 포함합니다.
- 어떤 결과 뒤에도 영수증 쓰기가 올 수 있다고 봅니다. 실제로 쓰는 경우보다 넓은 범위입니다.

승인 뒤 네트워크에서 실제 인계되기 전까지 임대가 유지된다는 보장은 없습니다.
SDK는 인증 세대가 맞지 않으면 `send` 한 번 안에서 한 차례 다시 서명해 보내며, 이때 승인을 다시 확인하지 않습니다.
재발급 한도는 SDK의 `REPLY_REISSUE_MAX_GENERATIONS`입니다.
봉인은 SDK의 버전만 확인하므로 버전이 같은 채 고정 커밋만 바뀌면 드러나지 않습니다.
`iris-client-rs` `ee40b17e24ae99cd7d1cc9755d0357ea7f6bbb6d`에서 별도 사유 없는 인계 전 충돌에만 ID를 재발급하고 매번 인계 승인을 다시 확인합니다. 원래 본문과 기한을 유지하는 인증 갱신은 재발급으로 세지 않습니다. 202 영수증을 받더라도 인계 확인 전에는 성공이 아닙니다. 방 미참여는 영구 실패, 잘못된 영수증과 미확인 충돌은 결과 불명으로 남깁니다. `irisreply/tests/delivery.rs`가 이 분기를 검사하며 소유권과 승인 전이는 바뀌지 않습니다.
`iris-shared-sqlitedb` 0.3.3의 문장 캐시 확장은 영수증 저장 시점이나 처리권 확인 조건을 바꾸지 않습니다.
이 한도는 `crates/features/src/irisreply/tests/delivery.rs::exhausted_pre_handoff_reissues_remain_distinct_from_unconfirmed_conflicts`가 확인합니다.

처리권 없이 보내는 답장, 요청 ID가 없거나 이미지 묶음의 대상이 섞여 전송 루프에 들어가지 않는 경우, 나눠 보낸 답변의 조각별 결과를 합치는 규칙은 다루지 않습니다.
취소된 발송을 `ReplyAttempt`가 결과 불명으로 보고하는 동작도 모델 밖입니다.
외부 표시 횟수, 공급자 동작, 운영 지연, 재시도가 실제로 끝난다는 진행성, SQLite 드라이버 내부의 커밋 결과 불명도 이 모델에서 증명하지 않습니다.
실제 DB와 전송 모의체를 사용하는 아래 Rust 시험이 구현과의 차이를 검사합니다.
전송 횟수, 대기 시간과 결과 분류는 `crates/features/src/irisreply/tests/{retry,delivery}.rs`가 가상 시계로 확인합니다.

## 검증과 반례

```sh
TLC_WORKERS=2 bash scripts/ci/verify-tools.sh tlc verification/tla/ReplyOwnership/ReplyOwnership.tla
cargo test -p chatbot-service --locked --lib -- tests::recovery::ownership tests::wiring
cargo test -p chatbot-features --locked irisreply
TLC_WORKERS=2 bash scripts/ci/verify-tools.sh formal --require tla/DrawQuota --require tla/WebhookInbox --require tla/WebhookInboxRecovery --require tla/EmoticonReceipt --require tla/ReplyOwnership
```

접수 직후 정산을 제거한 모델에서 TLC가 1,847,168개 상태를 생성하고 고유 상태 1,083,602개를 깊이 90까지 탐색했습니다. 대기 상태는 0개였습니다.
전송 횟수, 상태 조회와 결과 분류를 넣기 전에는 생성 상태 300개, 고유 상태 164개, 깊이 13이었습니다.
다음 변이 15개는 각각 예상한 불변식에서 종료 코드 12를 반환했습니다.
표는 처음 발견한 위반을 기준으로 합니다.

| 변이 | 깨진 불변식과 재현 순서 |
|---|---|
| `TrustMarker`, `IgnoreToken` | `EachGrantOwned`. 표식을 저장하고 임대 만료 또는 새 토큰 발급 후 이전 담당자에게 승인합니다. 수정 전 DB 트리거로 표식 직후 토큰을 교체하면 실제 모의 전송 1건이 나왔습니다. 수정 후 0건입니다. |
| `TrustReissue` | `EachGrantOwned`. 첫 요청이 인계 전 거절됩니다. 담당자가 바뀌어도 이전 승인을 재사용합니다. |
| `TrustResend` | `EachGrantOwned`. 여섯 번 거절된 뒤 일곱 번째 전송만 이전 승인을 재사용합니다. 뒤쪽 전송의 승인도 검사한다는 확인입니다. |
| `WriteExpired`, `WriteReplaced` | `ReceiptOwned`. 임대가 끝나거나 토큰이 바뀐 뒤에도 쓰기를 허용합니다. 최단 반례는 승인이 거절된 뒤의 쓰기이며, 전송에 성공한 영수증이 대기하는 동안 임대를 잃는 순서에서도 위반합니다. |
| `SkipWait` | `ReceiptDrained`. 발송을 확인한 뒤 발송함 영수증을 등록하고 호출자가 취소되면 영수증의 결과가 오기 전에 최종 처리를 끝냅니다. 승인 거절이나 미전송 뒤 `not_sent`는 호출자가 직접 기다리므로 취소 뒤 대기하는 영수증으로 세지 않습니다. |
| `OverrunSends` | `SendsBounded`. 재전송 한도를 하나 넘겨 여덟 번째 접수 시도를 시작합니다. |
| `OverrunQueries` | `QueriesBounded`. 조회 한도를 하나 넘겨 여덟 번째 조회 시도를 시작합니다. |
| `SharedCounter` | `StatusBudgetKept`. #352 이전처럼 재전송과 조회 재시도를 합쳐 셉니다. 한 번 거절된 뒤 접수된 답장은 조회를 여섯 번만 시도하고 끝납니다. 일곱 번째 전송에서 접수된 답장은 첫 조회 실패에서 끝납니다. |
| `ResendAdmitted` | `AdmittedStopsHandoff`. 접수된 답장의 상태 조회가 실패하면 상태를 다시 조회하지 않고 답장을 다시 보냅니다. |
| `IgnoreWindow` | `WindowStopsRetry`. 확인 기한에 닿은 뒤에도 조회 재시도를 기다립니다. |
| `ForgetLimit` | `LimitedNotUnsent`. 429를 기억하지 않아 다음 승인이 거절되면 미전송으로 끝납니다. |
| `StatusAsUnsent` | `AdmittedUnsentOnlyFailed`. 접수 뒤의 상태 조회 오류를 접수 오류처럼 미전송으로 분류합니다. |
| `DowngradePermanent` | `PermanentKept`. 429를 받은 뒤의 영구 실패를 결과 불명으로 바꿉니다. |

일반 답장과 긴 글 안내는 발송 전에 요청의 방 ID로 문구를 고릅니다. 문구 조회는 메모리에 보관한 게시본을 읽으며 처리권 검사, 영수증 등록과 정산을 수행하지 않습니다.

`crates/service/src/reply.rs`는 저장을 마친 명령으로 표시된 답장이 전송되지 않으면 발송이 끝난 뒤 영구 실패를 함께 보고합니다.
승인과 인계, 영수증 등록이 모두 끝난 다음의 보고이며 새 인계를 만들지 않으므로 `Authorize`, `Dispatch`, `Finalize` 전이는 바뀌지 않습니다.
