# 답장 발송과 영수증의 처리권

동기화 커밋: b474ac83e4b6faf9d90bf87bd2addec0818be11b

`crates/service/src/lane.rs`에서 작업자 대기를 마치면 대기열 표식을 한 번만 제거합니다. 폐기된 작업도 정산이 끝날 때까지 예약을 유지합니다. 작업자 허가증, 답장 전송 표식과 영수증을 기다리는 순서에는 변화가 없습니다.

전송 표식이나 직전 전송의 승인을 재사용하면 새 담당자가 정산한 뒤에 이전 담당자가 또 보낼 수 있습니다. 전송을 확인한 작업이 취소되었을 때 등록된 영수증을 기다리지 않고 처리권을 놓으면, 실제로 발송한 답변을 미전송으로 남길 수 있습니다.

## 범위와 구현 대응

단일 메시지와 원래 담당자 한 명, 만료와 후임자 한 명을 모델링합니다. `owned`는 동일 메시지와 토큰, 유효한 임대가 모두 일치한 경우입니다. `replaced`는 후임자의 임대가 유효해도 원래 토큰과 다른 경우입니다. 후임자가 어떤 경로로 들어왔는지와 수신함의 최종 상태는 [수신함 복구 모델](../WebhookInboxRecovery/COVERAGE.md)에서 별도로 다룹니다.

| 전이 | 실제 코드와 한계 |
|---|---|
| `Stage` | `crates/service/src/reply.rs::send_command_image` 및 `crates/service/src/commands/longtext.rs`의 효과 표식과 `crates/quota/src/usage/repository.rs`의 답변 준비를 구분합니다. DB 실패로 발송이 불가능한 경우는 발송 전 중단에 포함합니다. |
| `Expire`, `Replace` | `crates/state/src/storage/webhook_inbox/effect.rs::current_id`와 `queries/select_stale_claim.sql`에 입력되는 임대·토큰을 추상화합니다. 실제 시간 대신 기존 임대가 끝난 뒤 새 토큰이 올 수 있도록 합니다. |
| `Authorize`, `Dispatch` | `crates/service/src/scope.rs::ReplyGuard`가 발송 시도와 취소 결과를 추적합니다. `crates/features/src/irisreply/delivery.rs::handoff`가 전송 직전에 승인을 확인합니다. 표식 저장과 승인은 별개입니다. 모델도 확인과 전송 사이의 만료를 허용합니다. |
| `Response` | 인계 전 거절로 재발급하는 경우, 영수증이 필요한 경우, 불명 등 추가 인계 없이 멈추는 경우를 나눕니다. 최초 요청과 한 번의 후속 요청을 탐색합니다. |
| `Cancel`, `CommitReceipt` | `crates/service/src/runtime/answer.rs::settle_detached`가 등록한 영수증은 호출자 취소 후에도 남습니다. `crates/commands/src/question/replies.rs::settle`와 `crates/quota/src/usage/repository.rs::transition`이 실제 쓰기 트랜잭션에서 소유권을 다시 확인합니다. 동기 처리하는 표식의 중단은 영수증 없이 끝날 수 있습니다. |
| `Finalize` | `crates/service/src/lane.rs`의 `join_receipts` 및 `crates/webhook-inbox/src/processing.rs`의 자식 결과 합산에 대응합니다. 착수한 영수증의 결과를 기다린 뒤 담당 작업을 종결합니다. |

`EachGrantOwned`는 각 승인 시점에 처리권이 유효함을, `ReceiptOwned`는 다른 담당자의 영수증을 쓰지 않음을 검사합니다. `ReceiptDrained`는 대기 중인 영수증을 남겨 둔 채 최종 처리가 끝나지 않음을 검사합니다. `TypeOK`는 자료형과 탐색 범위를 확인합니다.

승인 뒤 네트워크에서 실제 인계되기 전까지 임대가 유지된다는 보장은 없습니다. 외부 표시 횟수, 공급자 동작, 운영 지연, 계속되는 재시도의 종료, SQLite 드라이버 내부의 커밋 결과 불명도 이 모델에서 증명하지 않습니다. 실제 DB와 전송 모의체를 사용하는 아래 Rust 시험이 구현과의 차이를 검사합니다.

## 검증과 반례

```sh
TLC_WORKERS=2 bash scripts/ci/verify-tools.sh tlc verification/tla/ReplyOwnership/ReplyOwnership.tla
cargo test -p chatbot-service --locked --lib -- tests::recovery::ownership tests::wiring
TLC_WORKERS=2 bash scripts/ci/verify-tools.sh formal --require tla/ReplyOwnership
```

TLC 2.19는 300개 상태를 생성하고 고유 상태 164개를 깊이 13까지 탐색했습니다. 남은 상태는 0개이며 정상 설정은 변이 검사 전후 모두 종료 코드 0입니다. 다음 변이는 각각 예상한 불변식에서 종료 코드 12를 반환했습니다.

| 변이 | 깨진 불변식과 재현 순서 |
|---|---|
| `TrustMarker`, `IgnoreToken` | `EachGrantOwned`. 표식을 저장하고 임대 만료 또는 새 토큰 발급 후 이전 담당자에게 승인합니다. 수정 전 DB 트리거로 표식 직후 토큰을 교체하면 실제 모의 전송 1건이 나왔습니다. 수정 후 0건입니다. |
| `TrustReissue` | `EachGrantOwned`. 첫 요청이 인계 전 거절됩니다. 담당자가 바뀌어도 이전 승인을 재사용합니다. |
| `WriteExpired`, `WriteReplaced` | `ReceiptOwned`. 영수증이 대기하는 동안 임대가 끝나거나 토큰이 바뀌어도 쓰기를 허용합니다. |
| `SkipWait` | `ReceiptDrained`. 영수증 등록 뒤 호출자가 취소되면 영수증의 결과가 오기 전에 최종 처리를 끝냅니다. |

일반 답장과 긴 글 안내는 발송 전에 요청의 방 ID로 문구를 고릅니다. 문구 조회는 메모리에 보관한 게시본을 읽으며 처리권 검사, 영수증 등록과 정산을 수행하지 않습니다.

`crates/features/src/irisreply/delivery.rs`는 전송 확인을 접수 시점부터 35초까지 기다리고, 상태 조회를 재시도해도 같은 기한을 씁니다. 조회 재시도는 새 인계를 만들지 않고 인계 직전의 승인 검사도 그대로이므로 `Authorize`, `Dispatch`, `Response` 전이는 바뀌지 않습니다.

`crates/features/src/irisreply/failure.rs`는 Iris가 접수를 거절한 429를 같은 요청 ID로 다시 보냅니다. 다시 보낼 때마다 `handoff`가 승인을 새로 확인하므로 인계 전 거절로 재발급할 때와 같은 `Response`, `Authorize`, `Dispatch` 전이에 해당합니다. 끝까지 거절되면 추가 인계 없이 멈추고 전처럼 결과 불명으로 분류합니다. 다시 보내기 직전에 승인이 거절돼도 인계하지 않으며, 이미 429를 받은 답장이므로 결과 불명으로 분류합니다.

`crates/features/src/irisreply/delivery.rs`는 접수 재전송 횟수와 접수 뒤 상태 조회의 재시도 횟수를 따로 셉니다. 접수 시도는 전처럼 최대 7번입니다. 한 시도 안에서 인계 전 거절로 요청 ID를 재발급하는 경우(최대 2번)를 포함해, 인계할 때마다 `handoff`가 승인을 확인합니다. 조회 재시도는 새 인계를 만들지 않으므로 `Authorize`, `Dispatch`, `Response` 전이는 바뀌지 않습니다.

`crates/service/src/reply.rs`는 저장을 마친 명령으로 표시된 답장이 전송되지 않으면 발송이 끝난 뒤 영구 실패를 함께 보고합니다. 승인과 인계, 영수증 등록이 모두 끝난 다음의 보고이며 새 인계를 만들지 않으므로 `Authorize`, `Dispatch`, `Response`, `Finalize` 전이는 바뀌지 않습니다.
