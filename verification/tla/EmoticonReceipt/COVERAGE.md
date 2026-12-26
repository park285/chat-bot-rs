# 팩콘 이미지 선택과 전송 영수증

팩콘 명령 하나를 두 실행이 처리하거나 영수증 저장 직후 프로세스가 끝나더라도 같은 메시지의 이미지와 요청 ID가 바뀌면 안 된다. 늦은 응답이 이미 정산한 영수증을 뒤집으면 복구 시 다른 결과로 분류될 수 있다.

동기화 커밋: b474ac83e4b6faf9d90bf87bd2addec0818be11b

`iris-shared-sqlitedb` 0.3.3은 읽기·쓰기 연결의 SQL 문 캐시를 256개로 맞춘다. 최초 선택의 삽입과 재조회는 계속 한 트랜잭션에서 처리하고, 확정한 영수증을 덮어쓰지 않는다.

## 구현 대응

경로는 저장소 루트 기준이다. `crates/emoticon/src/store/delivery.rs`의 DB 트랜잭션이 끝나는 지점과 `crates/service/src/commands/emoticon.rs`의 외부 호출을 분리한다.

`Store::pick`은 `Read`에서 영수증이 없을 때만 새 이미지 후보를 고르는 경로에 있다.
팩 갱신 후 바뀐 위치를 찾는 동안 잠금을 풀었다면 다시 잠근 뒤 같은 방·조회 범위의 최신 선택을 읽는다.
중복 경로의 가중치와 선택 순서는 Rust 시험으로 검사한다.
모델은 `Prepare`가 서로 다른 후보를 받을 수 있도록 두며, 경쟁에서 먼저 저장된 이미지와 요청 ID를 따르는지는 그대로 검증한다.

| 전이 | 구현과 관찰 |
|---|---|
| `Read` | `emoticon`에서 `Store::load_delivery`가 기존 영수증을 읽는다. 없으면 이미지를 고르고, 준비된 영수증은 저장된 명령으로 복원한다. 종결 상태면 전송 없이 결과만 보고한다. |
| `Prepare` | `prepare_delivery`는 `crates/features/src/irisreply/identity.rs`에서 이미지 요청 ID를 만든다. `insert_command_reply.sql`의 충돌 무시와 `read_command_reply.sql` 재조회를 같은 쓰기 트랜잭션으로 실행한다. 두 실행이 모두 빈 행을 읽었어도 먼저 저장된 선택을 사용한다. |
| `PrepareFailure` | 준비 트랜잭션이 반영되지 않은 오류에서 발신하지 않는다. 반영됐지만 응답을 받지 못한 경우는 `Prepare` 뒤 `Abandon`으로 표현한다. 두 경우와 `Read`의 조회 오류는 이 실행이 보내기 전에 끝나므로 구현이 `Outcome::Failed`로 보고하고, 다음 실행은 영수증부터 다시 읽는다. 저장하지 못한 이미지의 발송 한도를 되돌리는 메모리 상태는 모델에 없다. |
| `Dispatch` | `send_prepared`가 저장된 이미지와 요청 ID를 `send_image`에 전달한다. 영수증을 읽은 뒤 발신하기 전에 다른 실행이 정산할 수 있다. |
| `Settle` | `record_send`와 `settle_command_reply.sql`은 `prepared`인 행만 바꾼다. 재시도 가능하면 본문을 유지하고, `handoff_completed`·`outcome_unknown`·`failed`면 본문을 비운다. 재조회 결과가 최종 판정을 정한다. |
| `Abandon`, `Restart` | 발신 전후 중단이나 정산 미반영은 저장된 행을 그대로 둔다. 재시작은 모든 실행의 작업 상태를 잃고 영수증부터 다시 읽는다. |

## 검증 결과

같은 메시지 하나와 서로 다른 이미지 두 개를 둔다. 이미지와 요청 ID는 각각 독립된 필드로 추적한다. 각 실행은 재시작 전까지 한 번 시도한다. 두 설정 모두 남은 상태 0개, 종료 0이었다.

| 설정 | 실행 수 | 재시작 상한 | 생성 / 고유 / 깊이 |
|---|---:|---:|---:|
| `EmoticonReceipt.cfg` | 2 | 1 | 1,087 / 322 / 8 |
| `ThreeHandlers.cfg` | 3 | 2 | 19,145 / 3,712 / 11 |

다음 변형은 TLC에서 각각 지정한 불변식 위반과 종료 12를 확인했다.

| 불변식 | 관찰 기준 | 검출한 변형 |
|---|---|---|
| `FirstSelectionPinned` | 최초 저장된 요청 ID는 재시작과 경쟁 이후에도 유지된다. | `ReplaceWinner`, `LoseOnRestart` |
| `DispatchUsesSelection` | 보낼 때 이미지와 요청 ID 모두 최초 저장된 선택과 맞는다. | `UseLocalChoice`, `IgnoreWriteError`, `NewRequestOnReplay` |
| `TerminalReadStops` | 종결 영수증을 읽은 실행은 전송 허가를 받지 않는다. | `ReplayFinal` |
| `TerminalStable` | 최초 종결 상태는 뒤늦은 정산에 의해 바뀌지 않는다. | `OverwriteFinal` |
| `RetryHasBytes` | 준비 상태에는 최초 이미지가 남는다. | `ClearRetry` |
| `TerminalReleasesBytes` | 종결 상태에는 이미지 본문이 남지 않는다. | `KeepBytes` |

`OverwriteFinal`의 최단 반례는 7단계다.
첫 실행이 조회·준비·발신하고 두 번째 실행이 같은 준비 영수증을 읽는다.
첫 실행이 성공으로 정산한 뒤 두 번째 실행이 발신하고 결과 불명으로 정산한다.
실제 SQL의 `WHERE state = 'prepared'`는 두 번째 갱신을 막는다.
실제 SQLite 시험 `late_settlements_preserve_the_first_terminal_receipt`는 첫 정산과 늦은 정산의 16개 조합에서 반환값, 재조회 상태와 남은 이미지 크기를 비교한다.
`competing_image_selections_keep_the_first_persisted_bytes_and_identity`와 `selected_image_and_request_id_survive_restart_and_pack_removal`은 다른 선택과 재시작을 검사한다.

`ClearRetry`와 `KeepBytes`는 상태와 본문 길이가 어긋나도록 만든 변형이다.
실제 마이그레이션 `0007_emoticon_command_replies.sql`에도 준비 상태에서는 1~10,485,760바이트, 종결 상태에서는 0바이트를 요구하는 제약이 있다.
두 변형은 이 제약이 사라진 경우까지 포함한 검출력 시험이다.

## 경계와 재현

이 모델은 영수증이 삭제되기 전의 한 메시지를 다룬다.
같은 식별자에 방과 사용자가 일치하고, 서로 다른 두 이미지의 요청 ID가 다르며, 저장된 해시와 바이트가 유효하다고 가정한다.
해시 충돌, 물리적 손상, 외부 서비스의 중복 억제, 네트워크 전달 성공, 재시도 횟수와 최종 완료는 제외한다.
이미 준비 영수증을 읽은 다른 실행의 발신까지 막는다고 주장하지 않는다.
영수증을 근거로 한 수신함의 재처리·수동 검토는 [WebhookInboxRecovery](../WebhookInboxRecovery/COVERAGE.md)에서 검증한다.
메시지 정리 시 해당 영수증만 삭제하는 동작은 `deleting_an_inbox_row_only_releases_its_own_emoticon_receipt`가 검사한다.

```sh
TLC_WORKERS=2 bash scripts/ci/verify-tools.sh formal --require tla/EmoticonReceipt
cargo test --locked -p chatbot-service -p chatbot-state --lib -- tests::emoticon storage::webhook_inbox::tests::recovery storage::webhook_inbox::tests::settle
```

## r1.0.45 구현 대조

팩콘이 일반 명령과 같은 발송 판정 함수를 사용합니다.
준비된 영수증을 읽은 다음에도 인계 전 실패만 재시도하며, 인계 여부가 불분명하면 기존 영수증을 유지합니다.
`crates/service/src/reply.rs`의 `delivery_outcome`과 `crates/features/src/irisreply/transport.rs`의 인계 전 충돌 판정을 검증 대상에 포함했습니다.

## 1a76e37e 기준 작업 트리의 전송 판정

`711c1587` 이후 `crates/features/src/irisreply/{sender,delivery,failure}.rs`, `crates/service/src/commands/emoticon.rs`와 `crates/state/src/storage/webhook_inbox/queries/classify_inbox.sql`을 대조했습니다.
요청 ID와 선택한 이미지의 저장, 최종 영수증의 단방향 전이는 유지합니다.
Iris가 인계 전 거절을 반복해 재발급 횟수를 소진한 경우와 인계 여부가 불확실한 경우를 구분합니다.
`failed`는 영구 실패, `outcome_unknown`은 재전송 없이 검토, `handoff_completed`는 완료입니다.
실제 상태 조회 실패 및 처리 중단은 Rust 시험에서 다룹니다.
모델은 외부 수신자의 실제 표시 횟수나 응답을 보장하지 않습니다.

프로필과 주식 카드의 전송 시도 범위는 `crates/service/src/reply.rs`에서 각 명령의 외부 작업 표식 저장 이후에 시작합니다.
팩콘은 공통 전송 판정을 쓰지만 `crates/service/src/commands/emoticon.rs`의 별도 요청 ID와 준비한 이미지 재사용 절차를 유지합니다.
두 종류의 표식을 혼용하지 않습니다.

## r1.0.50에서의 팩콘 처리권

`crates/emoticon/src/store/delivery.rs`의 이미지 준비와 전송 정산은 각각 같은 쓰기 트랜잭션에서 현재 수신함 처리권을 검사합니다.
교체된 담당자가 이미지 바이트를 지우는 경우를 `crates/service/src/tests/recovery/ownership.rs`가 검사합니다.
모델은 여러 실행이 준비된 결과를 읽고 경쟁하는 순서를 계속 허용합니다.
실제 구현보다 넓은 경합 범위에서 선택과 최종 영수증의 불변성을 검사하기 위해서입니다.
임대 만료·교체 전후의 승인은 [ReplyOwnership](../ReplyOwnership/COVERAGE.md)을 함께 확인하십시오.

`crates/service/src/reply.rs`는 방별 문구를 선택한 뒤 기존 발송·정산 경로를 호출합니다. 이모티콘 영수증과 수신함 처리권의 검사 순서는 유지합니다.

`crates/features/src/irisreply/delivery.rs`는 전송 확인을 접수 시점부터 35초까지 기다리고, 상태 조회를 재시도해도 같은 기한을 씁니다.
기한 안에 확인하지 못한 팩콘은 전처럼 다시 보내지 않고 `outcome_unknown`으로 남깁니다.
모델은 대기 시간을 다루지 않으므로 선택한 이미지, 요청 ID와 종결 상태의 전이는 그대로입니다.

`crates/features/src/irisreply/failure.rs`는 Iris가 접수를 거절한 429를 같은 이미지와 요청 ID로 최대 7번까지 보냅니다.
끝까지 거절된 팩콘은 전처럼 `outcome_unknown`으로 남깁니다.
`crates/features/src/irisreply/delivery.rs`는 429를 받은 뒤 연결이 거절되거나 Iris가 `failed`로 답한 팩콘도 결과 불명으로 판정하므로 같은 상태로 남습니다.
모델은 한 실행 안의 전송 횟수를 다루지 않으므로 선택한 이미지, 요청 ID와 종결 상태의 전이는 그대로입니다.

`crates/features/src/irisreply/delivery.rs`는 접수 재전송 횟수와 접수 뒤 상태 조회의 재시도 횟수를 따로 셉니다.
팩콘은 전처럼 최대 7번까지 보내고, 조회 재시도는 접수 시점부터 35초 안에서 끝납니다.
모델은 한 실행 안의 전송 횟수와 대기 시간을 다루지 않으므로 선택한 이미지, 요청 ID와 종결 상태의 전이는 그대로입니다.

`crates/service/src/reply.rs`는 저장을 마친 명령으로 표시된 답장이 전송되지 않으면 영구 실패를 함께 보고합니다. 팩콘은 이 표시를 쓰지 않으며 발송 판정과 영수증 정산도 그대로이므로 선택한 이미지, 요청 ID와 종결 상태의 전이는 바뀌지 않습니다.
