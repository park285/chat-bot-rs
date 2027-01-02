# 웹훅 수신 확인과 같은 파티션의 처리권

**결과:** 같은 실행 파티션의 두 메시지에 대해 네 불변식이 모두 통과했다. 네 불변식은 영속 수락, 메타데이터, HTTP 응답, 처리권 단일성이다. DB 수락 시각이 역행해도, 먼저 수락한 행이 `processing`이면 후속 행은 처리권을 얻지 못한다.

동기화 커밋: 1404019cc4f8d92f521e8642c14098772d360311

`assemble.rs`에서 등록한 준비 상태 갱신 작업이 패닉을 일으키거나 조기에 끝나면 `background.rs`의 감시 작업이 이를 알리고 `serve.rs`에서 런타임을 중지합니다. 종료 기한을 넘겨 강제로 취소한 경우에는 정리 기한 초과만 보고합니다. 종료 요청이 동시에 도착해도 정리가 끝난 뒤 패닉 신호를 다시 확인하고 정리 오류와 함께 반환합니다. 일반적인 준비 확인 실패는 갱신을 중단하지 않습니다. 수락과 선점 순서는 그대로이며 갱신 작업의 패닉과 정상 취소는 `chatbot/src/app/tests/server.rs`에서 검사합니다.

`chatbot/src/app/close.rs`는 수신 중지 기한이 지난 뒤 작업자를 정리하는 동안 확인된 오류도 반환합니다. 종료가 확인되지 않으면 출력을 마감하지 않습니다. 수락 트랜잭션과 HTTP 응답 순서는 그대로이며, 종료 시점의 오류 수집은 `chatbot/src/app/tests/close.rs`에서 검사합니다.
`assemble.rs`와 `close.rs`는 자식 작업의 신규 실행을 차단한 뒤 수신함 작업자를 중지합니다. 차단 기한 초과와 실패 뒤의 재호출은 모델 범위 밖이며 `chatbot/src/app/tests/close.rs`와 `chatbot/src/app/tests/drains.rs`에서 검사합니다.
차단 실패를 확인한 호출은 반납을 기다리기 전에 새 수락과 선점, 대기 중인 작업의 실행을 즉시 막습니다. 반납 대기 중 호출을 취소하더라도 이 차단은 유지되며 이미 실행 중인 작업의 취소는 다음 종료 단계가 맡습니다. 이 순서는 모델 밖이며 `failed_quiesce_stops_admission_before_the_release_wait_can_be_cancelled`에서 확인합니다.
차단 성공을 기한이 지난 뒤에야 확인하면 새 선점을 멈추고 실행 중인 부모의 정리는 다음 호출까지 미룹니다. 기동 자체에 실패한 경우는 재호출할 앱이 없어서 정리 콜백의 패닉을 보고하고 나머지 정리를 계속합니다. 콜백 호출이나 대기 중 오류가 난 뒤 같은 단계의 캡처를 해제하다 패닉이 나도 앞선 오류를 원인으로 남깁니다. 이 동작은 모델 밖이며 `startup_cleanup_keeps_close_failures_when_dropping_the_hook_panics`에서 확인합니다. 두 경우 모두 수락과 파티션 선점의 트랜잭션은 같습니다.
실행 중인 작업은 중단 요청과 실제 취소를 구분합니다. 합류 시점의 결과는 [수신함 복구](../WebhookInboxRecovery/COVERAGE.md)의 입력이며 수락·선점 순서에 영향을 주지 않습니다.

`chatbot/src/app/{assemble,readiness}.rs`와 `crates/webhook-inbox/src/consume.rs`는 유효한 Iris 준비 확인 결과가 있어야 새 선점을 요청합니다. 쓰기 트랜잭션과 처리기 배정 때 같은 준비 구간인지 확인하므로, 작업 시작 전에 장애와 복구가 연달아 일어나도 이전 선점을 쓰지 않습니다.
확인을 기다리는 동안에도 웹훅 수락과 같은 파티션의 순서 조건은 동일합니다. 대기는 모델의 무변화 단계이며 실제 갱신과 재개는 `chatbot/src/app/tests/readiness.rs`와 `crates/webhook-inbox/src/tests/{runtime,dispatch}.rs`에서 검사합니다.

`chatbot/src/app/serve.rs`는 `iris_h3` 요청 본문을 감싸지 않고 `Ingress::respond`에 넘깁니다. 본문 수신 시간 초과는 `iris-client`의 처리기가 408로 응답하며, 수락 트랜잭션을 시작하기 전이라 이 모델의 동작에 닿지 않습니다.

`chatbot/src/app/routes.rs`는 등록한 경로와 글자까지 같은 요청만 웹훅 처리기로 보냅니다. 다른 표기의 경로는 수락 트랜잭션을 시작하기 전에 404로 끝나므로 이 모델의 동작에 닿지 않습니다.

수신 프로필을 런타임 설정으로 변환하는 코드는 `chatbot/src/app/settings.rs`에 있습니다.
`chatbot/src/app/tests/settings.rs`가 15개 필드를 대조합니다.
`Repository`의 임대와 보존 기간, 영속 커밋 후 수락 응답, 파티션 순서 및 수락 기한은 동일합니다.
`crates/state/src/storage/statedb.rs`의 0013 이관은 별도 테이블에 요약 안내의 해시를 보관하며 수신함 수락과 파티션 선두의 처리권, HTTP 응답 시점을 변경하지 않습니다.
`iris-client-rs` 0.5.0(`399cf4974c84525d0da5912206d6c1a6b65d64ff`)과 `iris-shared-h3` 0.4.1에서도 서명과 본문 해시를 검증한 뒤 nonce를 기록합니다. 본문을 해석하고 헤더와 메시지 ID가 일치하는지 확인한 뒤에만 수신함에 요청을 넘깁니다.
본문 처리 중 다른 작업으로 전환해도 저장 성공·중복은 200, 저장 실패·커밋 결과 불명은 503입니다.
`chatbot/src/app/ingress.rs`의 HTTP/3 서버는 전체 연결 128개 가운데 한 주소에 32개까지만 허용합니다. 초과한 연결은 요청을 읽기 전에 거절하므로 수락 트랜잭션과 응답 순서에 영향을 주지 않습니다.

`iris-shared-sqlitedb` 0.3.3은 읽기·쓰기 연결의 SQL 문 캐시를 256개로 맞춘다.
단일 writer의 트랜잭션, 임시 데이터의 메모리 저장과 커밋 결과 분류는 유지한다.
`iris-client-rs` 0.3.5는 본문 수신 전에 서명과 콘텐츠 유형을 확인하고 본문 해시가 일치하면 nonce를 기록한다.
중복 검사와 수락 기한은 각각 `ReplayStore`와 `Shared::admit`에서 설정한다.
SDK는 별도 타이머 없이 저장소의 결과를 기다린다.
종료 시 수락 취소와 커밋 결과 불명에 대한 503 응답은 유지한다.

`statedb.rs`에 등록한 0007은 팩콘 영수증을 추가한다. inbox 행을 지울 때 해당 영수증도 지우며, 수락·처리권 부여·draw 과금의 SQL과 트랜잭션 경계는 유지된다.

`seal.sha256`이 모델·설정과 아래 대응표의 구현 파일과 고정 의존성 버전을 봉인한다. 봉인한 파일이 바뀌면 `verify-tools.sh formal`이 실패하므로, 대응을 다시 확인한 뒤 `formal --update-seal`로 갱신한다.

검사 대상은 두 가지다.
하나는 `shared-rs`의 `sqlitedb` 단일 writer와 `crates/state/src/storage/webhook_inbox/queries/`의 inbox SQL이고, 다른 하나는 `iris-client-rs` 저장소의 Rust `iris-client` webhook 처리기다.
inbox SQL은 `crates/state/src/storage/webhook_inbox/queries/`에 있고, `claim_inbox.sql`에는 `AND status = 'pending'` 방어 조건이 있다.
실행 파티션은 `README.md`의 Durable webhook admission 절과 `docs/current/runbooks/webhook-inbox.md`가 정의한다.

상태 DB는 `crates/state/src/storage/statedb/migrations/0003_rename_scope_chatbotrs.sql`이 한 트랜잭션에서 다시 만든 `iris_webhook_inbox`(`id INTEGER PRIMARY KEY AUTOINCREMENT`, `CHECK (scope = 'chatbotrs')`, `UNIQUE (scope, message_id)`; 기존 `id`와 `sqlite_sequence` 최댓값을 보존한다)와 `0001_baseline.sql`의 `chatbot_webhook_inbox_metadata`를 쓴다.
쓰기는 모두 `crates/state/src/storage/statedb.rs`의 `StateDb::write`를 거쳐 `sqlitedb`의 단일 writer 연결에서 `BEGIN IMMEDIATE` 트랜잭션(`writer.rs`의 `TransactionBehavior::Immediate`)으로 실행된다.
writer gate는 한 번에 한 보유자만 들인다.
그래서 수락 트랜잭션이 열려 있는 동안에는 다른 수락, claim, 성공 정산이 실행되지 않는다.
모델은 이를 `HoldingWriter = {}` 가드로 나타낸다.
마이그레이션 러너와 nonce 구현은 이 모델로 검증하지 않았다.

## 실행

저장소 루트에서 기본 설정의 네 불변식을 함께 검사한다.

```sh
TLC_WORKERS=2 bash scripts/ci/verify-tools.sh formal
```

고정 `tla2tools` 1.7.4(TLC 2.19)와 작업자 2개로 탐색했다.
생성 상태 29,599개, 고유 상태 12,190개, 깊이 22, 남은 상태 0개, 종료 코드 0이다(2026-12-09, main `d55af9de0` 동기화).
PostgreSQL 기준 모델은 claim과 성공 정산이 열린 수락 트랜잭션과 교차할 수 있어 상태 31,087개를 생성했다.
고유 상태 수는 같다.

## 규칙과 위반 시 피해

| 규칙 | 보장하려는 내용과 피해 | 결과 |
|---|---|---|
| `AcknowledgedIsDurable` | 한 번이라도 200을 보낸 메시지는 보존 기간 안에서 재기동해도 커밋된 행이 남아야 한다. 아니면 발신자는 재시도를 멈췄는데 요청이 사라진다. | 통과 |
| `VisibleRowsHaveMetadata` | 공개된 모든 inbox 행에는 같은 트랜잭션에서 작성한 메타데이터가 있어야 한다. 아니면 `store.rs:claim`의 `require_metadata`가 정상 본문까지 처리기에 넘기지 못한다. | 통과 |
| `AdmissionResponseMatchesResult` | 인증 후 수락과 중복 수락은 200, 저장 실패와 커밋 결과 불명은 503이어야 한다. 아니면 불필요한 재전송이나 유실이 생긴다. | 통과 |
| `OneProcessingPerPartition` | 같은 실행 파티션에서 동시에 `processing`인 행은 최대 하나여야 한다. 아니면 선행 명령을 정산하기 전에 후속 명령도 처리권을 얻는다. | 통과 |

HTTP 상태는 서버의 `WriteHeader` 호출이지, 발신자가 응답을 읽었다는 뜻이 아니다. 커밋 성공 뒤 연결이 끊겨 503 또는 무응답이 되고, 같은 메시지가 새 서명으로 다시 들어오는 경우도 허용한다.

## 코드와 모델의 대응

입구는 `chatbot/src/app/ingress.rs`의 `webhook_handler`가 만든 `iris-client` `webhook::Handler`와 그 `Handler::handle`이다.
`Ingress::respond`가 `POST /webhook/iris`를 이 처리기로 보낸다.
모델은 전송 인증(HMAC v3·nonce), 본문 디코드, 헤더와 본문의 메시지 ID 일치 검사를 지난 뒤에서 시작한다.
파티션 키는 `chatbot/src/app/assemble.rs`가 주입한 `crates/emoticon/src/parse.rs:ordering_partition_key`, `crates/features/src/types/execution_partition.rs`의 `ExecutionPartition::resolve`·`ordering_partition_key`, 그리고 `crates/state/src/storage/webhook_inbox/repository.rs`의 `stable_message_id`·`admission_row`에 맞춘다.
A와 B는 canonical ID가 서로 다르고 방·스레드·사용자·실행 lane은 같다.
**방 전체에 FIFO를 요구하지 않는다.**

아래 저장소 파일의 기준 경로는 `crates/state/src/storage/webhook_inbox/`이고, SQL은 그 아래 `queries/`다.
writer는 `shared-rs` `sqlitedb`의 `writer.rs`·`gate.rs`다.
각 동작은 외부에 효과가 보이는 한 지점이다.
같은 task 안의 로깅이나 함수 반환처럼 그 사이에 일어나는 일은 상태를 바꾸지 않는다.

| 동작 | 한 단계에 해당하는 소스 지점 |
|---|---|
| `AdmitInbox` | `webhook_inbox/repository.rs:Repository::admit`가 `StateDb::write`로 writer를 얻고 `BEGIN IMMEDIATE` 트랜잭션 안에서 `store.rs:admit` → `admit_inbox.sql`을 실행한다. ID는 writer를 쥔 상태에서 `AUTOINCREMENT`로 발급되고, 중복은 `ON CONFLICT (scope, message_id) DO NOTHING`이다. 커밋 전에는 다른 연결이 이 행을 볼 수 없다. `created_at`은 같은 트랜잭션 안의 `Tx::now_ms()`이며 벽시계라 역행할 수 있다. 모델의 `HoldingWriter = {}` 가드는 writer가 하나뿐이라 수락이 서로 겹치지 않는다는 뜻이다. |
| `InsertMetadata` | 같은 트랜잭션에서 `store.rs:admit`이 `insert_metadata.sql` 문 하나로 메타데이터를 넣고 `created_at`을 돌려받은 뒤 recorder 쓰기를 실행한다. recorder 입력은 `Repository::admit`이 writer를 얻기 전에 `AdmissionRecorder::prepare_admission`으로 메시지에서 계산해 두며(순수 계산), recorder의 SQL은 모두 이 트랜잭션 안에서 실행된다. 운영 조립에서는 `chatbot/src/app/assemble.rs`가 `with_admission_recorder`로 recorder를 넣는다. recorder 내부 자료는 관찰하지 않는다. 메타데이터 문이나 recorder의 오류는 `AdmitAbort::Failed`가 되어 이후 rollback으로 나타난다. |
| `Commit` | `sqlitedb` `writer.rs`의 `transaction.commit()`이 WAL에 확정되는 순간 inbox와 메타데이터가 함께 보이고 writer가 풀린다(`connect.rs`의 `journal_mode = wal`, `synchronous = full`). 식별자 유일성은 `uq_iris_webhook_inbox_identity UNIQUE (scope, message_id)`가 보장한다. 마감을 넘긴 쓰기는 커밋하지 않고 되돌리며(`WriteError::Expired`), 모델에서는 `Rollback`의 실패 분기다. |
| `CommitResult` | 같은 COMMIT 호출이 돌려준 결과로, 서버 확정과 분리했다. 커밋 오류는 `WriteError::CommitUnknown`이고 `Repository::admit`이 `AdmissionResult::OutcomeUnknown`으로 바꾸며, `crates/webhook-inbox/src/admission.rs:Shared::admit`의 오류가 되어 503이 된다. 확정된 행에 실패 결과가 돌아오는 경우도 모델이 허용한다. |
| `Rollback` | 미확정 트랜잭션의 rollback 완료다(`writer.rs`가 닫는 쪽 오류에 rollback한다). 새 행의 준비 값은 사라진다. 커밋 직전 busy wait 설정을 되돌리지 못하면 `writer.rs`가 커밋하지 않고 rollback한 뒤 `WriteError::RolledBack`을 돌려주고, `Repository::admit`이 이를 `AdmissionResult::Failed`(503)로 바꾼다. 이 경우도 이 분기의 실패 결과다. 중복 경로는 `store.rs:admit`이 비공개 sentinel `AdmitAbort::Duplicate`로 트랜잭션을 되돌리고, `Repository::admit`이 이를 `Admitted::Duplicate`로, `Shared::admit`이 `Admission::AlreadyAdmitted`로 돌려준다. |
| `WriteHeader` | `iris-client` `webhook/handler.rs`의 `admission_status`다. `Admission::Accepted`와 `Admission::AlreadyAdmitted`는 200, 오류·시간 초과·종료는 모두 503이다. `close()` 뒤의 요청은 `authorize`가 서명과 JSON 콘텐츠 유형을 확인하고 `authorize_body`가 본문 해시를 대조한 뒤 `lifecycle.enter()`가 거절해 nonce 기록과 수락 없이 503으로 끝내므로 이 모델의 동작에 닿지 않는다. 수락 slot은 nonce 확인 전에 잡아 `admit`까지 유지한다. 정확한 수락 결과는 `crates/webhook-inbox/src/admission.rs`가 지표로 따로 남긴다. `acknowledged`와 `wrongResponse`는 결과를 관찰하는 이력일 뿐 제품의 저장 필드가 아니다. |
| `Redelivery` | 같은 canonical ID의 유효한 새 요청이 admission 경계에 도착한다. 발신자가 200을 못 읽었거나 503을 받았어도 다시 도착할 수 있다. nonce 재사용은 수락 전에 `handler.rs`의 `check_nonce`가 거절하므로 새 서명이어야 한다. |
| `ProcessLoss` / `StartProcess` | 각각 프로세스 소실과 새 프로세스 기동이다. 소실 자체가 DB를 지우지는 않는다. 소실 순간 진행 중이던 COMMIT은 WAL 복구에서 확정되거나 버려진다. 모델은 이를 기동 전의 `Commit` 또는 `Rollback`으로 나타낸다. 기동할 때 이전 HTTP 결과는 쓰지 않는다. claim 토큰은 claim마다 새로 만든 16바이트 난수(`webhook_inbox/repository.rs:claim_token`)라 기존 `processing`의 토큰은 새 프로세스의 소유가 아니다. |
| `ClaimBatch` | `crates/webhook-inbox/src/consume.rs`의 poll → `webhook_inbox/repository.rs:Repository::claim` → `store.rs:claim`이 writer 트랜잭션 하나에서 `claim_candidates.sql`, `partition_heads.sql`과 후보별 `claim_inbox.sql`, 메타데이터 확인을 실행해 `processing`을 확정한다. 후보는 같은 `(scope, ordering_key)`의 `pending`·`processing` 중 `min(id)`인 선두가 `pending`이고 `available_at <= now`일 때만 허용된다. 만료된 lease는 자동으로 회수하지 않는다. 여러 키의 적격 선두 사이에서만 `(available_at, created_at, id)` 순서로 한도를 적용한다. 이 모델은 키 하나만 다룬다. 한 행이라도 실패하면 배치 전체가 rollback된다. |
| `MarkSucceeded` | `crates/webhook-inbox/src/settle.rs` → `webhook_inbox/settle.rs:Repository::settle` → `store.rs:transition`이다. 자식 작업에 일을 넘긴 행은 `crates/webhook-inbox/src/item.rs:run`이 `settlements` 추적기에 띄운 task에서 자식 결과를 기다린 뒤 같은 정산을 부른다. 한 트랜잭션에서 `complete_inbox.sql`, 적용 행 수 확인(`fenced`), `update_retry_errors.sql`을 실행하고 COMMIT한다. `complete_inbox.sql`이 살아 있는 토큰으로 성공한 정산만 그린다. 정산 쓰기는 `Priority::High`라 대기 중인 일반 쓰기보다 먼저 writer를 얻는다(`gate.rs`의 높은 우선순위 대기열). writer는 여전히 하나이고 대기 순서만 바뀐다. 모델의 `HoldingWriter = {}` 가드는 writer가 빌 때 어느 동작이든 고를 수 있으므로 이 순서도 이미 탐색 범위 안에 있다. |

## 모델과 구현의 차이

아래 구현 동작은 모두 모델의 동작 안에 들어가거나 모델 범위 밖이며, 모델을 고치지 않았다.

- 수락 전에 본문이 UTF-8이 아니면 `AdmissionResult::Rejected`로 트랜잭션 없이 503을 돌려준다(`webhook_inbox/repository.rs:admission_row`, 테스트 `store_rejection_is_counted_as_rejected`).
  행이 생기지 않는 실패 응답이라 `Rollback` 뒤 503과 같은 결과다.
- 마감을 넘긴 쓰기는 커밋하지 않고 되돌린다(`WriteError::Expired`, 테스트 `expired_admission_deadline_writes_nothing`). `Rollback`의 실패 분기에 해당한다.
- 디코드할 수 없는 본문은 claim과 같은 트랜잭션 안에서 `manual_review`로 보낸다(`store.rs:claim`, 테스트 `undecodable_payload_is_dead_lettered_inside_the_claim`). 이 모델은 디코드 실패를 다루지 않는다.
- claim 결과를 받기 전에 future가 버려지거나 커밋 결과가 불명이면 `release_claim_token.sql`로 토큰을 반납한다(`webhook_inbox/repository.rs`의 `ReleaseGuard`, `ClaimUnknown`). 이 모델 밖이다.

## 선두 선택 규칙

선두는 수락 시각이 아니라 수락 순번(`id`)이 가장 작은 행이다(`min(id)`).
시각으로 고르면 늦게 커밋한 B의 수락 시각이 A보다 이를 때 A가 처리 중이어도 B가 선두가 된다(아래 `OneProcessingPerPartition` 변이).
모델은 시계 범위와 불변식을 그대로 두고 이 경우를 기본 설정에서 검사한다.

## 검출력 확인

다음 변이는 `CONSTANT Mutation`과 `mutations/*.cfg`로 저장소 안에 두어 `verify-tools.sh formal`이 매번 실행하며, 각각 종료 12와 표시한 불변식 위반을 기대한다: `RollbackAccepts` → `AcknowledgedIsDurable`, `CommitWithoutMetadata` → `VisibleRowsHaveMetadata`, `DuplicateUnavailable` → `AdmissionResponseMatchesResult`, `OrderByInsertedAt` → `OneProcessingPerPartition`.
변이 설정은 대상 불변식만 검사하고, 기본 설정은 `Mutation = "None"`이라 상태 공간이 그대로다.

아래 표의 변이는 모두 저장소 밖 사본에서 SQLite 기준 모델에 하나씩 넣어 확인했다.
그중 위 문단에 적은 변이만 `mutations/*.cfg`로 저장소 안에서 자동 실행된다.
변이를 넣지 않은 사본은 다시 통과했다(29,599개 생성, 종료 0).
Rust 코드로 대응을 다시 쓴 뒤(2026-12-04) 네 변이를 다시 넣어 모두 같은 깊이에서 종료 12와 해당 불변식 위반을 확인했다.
r1.0.26 동기화(2026-12-05)에서 네 변이를 다시 넣어 모두 표와 같은 깊이에서 종료 12와 해당 불변식 위반을 확인했다.
main `d55af9de0` 동기화(2026-12-09)에서도 네 변이를 다시 넣어 모두 표와 같은 깊이에서 종료 12와 해당 불변식 위반을 확인했다.

| 규칙 | 망가뜨린 경계 | 관찰한 결과 |
|---|---|---|
| `AcknowledgedIsDurable` | `Rollback`의 신규 행 실패 분기에서 `failed` 대신 `accepted`를 반환한다. | 삽입 → 취소 → 존재하지 않는 행에 200. 깊이 4, 종료 12, `AcknowledgedIsDurable` 위반. |
| `VisibleRowsHaveMetadata` | `Commit`에서 `metadata`를 바꾸지 않는다. `insert_metadata.sql`이 INSERT 없이 `created_at`만 돌려주는 경우에 해당한다. | 삽입 → 메타데이터 문 성공 → 커밋 직후 누락. 깊이 4, 종료 12, `VisibleRowsHaveMetadata` 위반. SQL을 DB에서 실행한 테스트는 아니다. |
| `AdmissionResponseMatchesResult` | `WriteHeader`에서 `accepted`만 200으로, `duplicate`는 503으로 잘못 분류한다. | 커밋 → 프로세스 소실 → 재기동 → 기존 행 충돌 → 중복 수락에 503. 깊이 9, 종료 12, `AdmissionResponseMatchesResult` 위반. |
| `OneProcessingPerPartition` | `Older(a,b)`만 `(insertedAt, rowID)` 오름차순 비교로 되돌렸다. `ClockSamples={1,2}`와 기본 설정은 그대로다. | A를 `(id=1, 시각=2)`로 수락·커밋하고 claim했다. 이어서 B가 `(id=2, 시각=1)`로 수락·커밋되자 B도 claim됐다. 8단계 뒤 둘 다 `processing`, 종료 12, `OneProcessingPerPartition` 위반. |

## 한계와 재동기화

- 범위는 단일 DB·scope·실행 파티션, 메시지 2개, ID별 동시 HTTP 시도 1개, 순차 소비 루프 1개다. 반복 재전송과 프로세스 소실 횟수에는 제한이 없다. 메시지 수나 파티션 수를 일반화한 증명이 아니며, 진행성 검사도 아니다.
- writer가 하나뿐이라 삽입·메타데이터·커밋은 다른 쓰기와 교차하지 않는다.
  응답과 재전송은 어느 시점에나 끼어들 수 있다.
  `rowID`는 writer 안에서 발급된 삽입 순번의 상대값이다.
  `AUTOINCREMENT`가 번호를 재사용하지 않고 실행 중에 ID를 직접 넣지 않는다는 계약을 전제로 한다.
  rollback이나 중복으로 생기는 번호 구멍은 비교에 영향이 없다.
  두 시각 표본은 증가·동률·역행을 모두 허용한다.
- claim은 `available_at <= now`가 참이고 빈 슬롯이 있는 시점만 나타낸다.
  lease가 살아 있는 짧은 구간의 claim과 성공 정산만 포함한다.
  `processing` 도중 죽은 프로세스의 claim은 이 모델에서 회수하지 않는다.
  `pending`이 재기동 뒤에도 남는 것은 보지만, 모든 행이 끝내 처리된다는 것까지 보장하지 않는다.
- reader 연결의 스냅샷 시점, writer 대기 시간 초과, 우선 쓰기에 밀린 일반 쓰기의 대기 시간, 오류별 지연, SQLite 파일·WAL 손상과 백업 범위는 다루지 않는다.
- HMAC 계산·정규화·nonce·위조 방지, 파티션 키 인코딩과 해시 충돌은 검증하지 않았다.
  recorder 부수 효과와 after-commit hook, 삭제·dead 해소, 실제 사용자 응답 순서도 마찬가지다.
  만료·회수·재시도·수동 검토와 정산 펜싱은 `../WebhookInboxRecovery/COVERAGE.md`가 다룬다.
  finalizer 개수, 종료 예산, 공유 클라이언트 close, writer guard 역시 범위 밖이다.
  writer 대기와 취소는 `crates/webhook-inbox/src/tests/admission.rs`의 `admission_deadline_is_reported_with_its_result`와 `shared-rs` `sqlitedb`의 writer 테스트가, rollback은 `crates/state/src/storage/webhook_inbox/tests/admission.rs`의 `recorder_failure_rolls_back_the_webhook_row`가, HTTP 상태 매핑은 `iris-client`의 `durable_admission_outcomes_map_to_statuses_and_metrics`가 따로 검사한다.
  커밋 결과 불명(`CommitUnknown`)이 503이 되는 경로와, 열린 수락 트랜잭션의 행이 reader에 보이지 않는다는 점을 직접 검사하는 Rust 테스트는 없다.
  이 모델은 그 테스트를 대신하지 않는다.
- 위 파일이나 두 의존성 버전이 바뀌면 각 동작이 언제 보이는지 다시 확인한다. 같은 시계 범위에서 기본 설정의 통과와 관련 변이의 불변식 위반을 확인한 뒤에만 동기화 커밋을 옮긴다.

## r1.0.45 구현 대조

명령 해석에서 변환을 제거해도 이미지 분류와 파티션 결정은 유지됩니다. 기동 시 0004 이전 이미지 문맥의 보존과 복원은 접수 전에 끝납니다. 이 변환은 r1.0.63까지만 있으며, 이후 빌드는 변환되지 않은 DB를 접수 전에 거절합니다. 거절은 `crates/state/src/storage/statedb/tests.rs`에서 검증합니다.

## r1.0.46 구현 대조

`chatbot/src/app/assemble.rs`의 변경은 `Parts`·`Maintenance`를 통해 `session_locker`와 `settings.session`을 `start_loops`의 `loops::expiry_domains`로 전달하는 경로뿐이며, `start_inbox`·`ordering_partition_key`·`with_admission_recorder`·`webhook_handler` 및 `iris_webhook_inbox` SQL·트랜잭션 경계는 변경되지 않았습니다.
같은 파일과 `inputs.rs`, `crates/observability/src/health.rs`에서 Valkey 확인과 관측 루프, 종료 단계를 없앤 변경도 위 경로와 Iris 준비 확인, 자식 작업 차단 순서를 바꾸지 않습니다.
`state_expiry`의 `session` 도메인도 기존과 동일하게 `StateDb::write` 단일 writer 경계를 따르며 `iris_webhook_inbox`를 읽거나 쓰지 않습니다.

## 1a76e37e 기준 작업 트리의 선두 선택

`711c1587`부터 HTTP 수락, 파티션 키, 선점과 완료 경로를 확인했습니다.
입구의 커밋 순서와 네 불변식의 범위를 유지했습니다.
`claim_candidates.sql`은 마감된 대기 후보를 `available_at, created_at, id` 순으로 읽습니다.
같은 키의 더 작은 활성 ID가 있으면 해당 후보를 건너뜁니다.
첫 묶음이 찼는데 막힌 행이 있으면 인덱스에서 각 파티션의 가장 작은 활성 ID를 순회한 뒤 기한과 상태를 적용합니다.
선두가 재시도를 기다리거나 처리 중이면 뒤 행이 선점될 수 없습니다.

`crates/webhook-inbox/src/consume.rs`는 처리 공간이 생기거나 다음 대기 기한이 되면 다시 조회합니다.
`crates/webhook-inbox/src/item.rs`는 실행 슬롯을 얻고도 대기 기한을 한 번 더 확인합니다.
정산 쓰기는 동일 메시지, 살아 있는 토큰과 임대를 요구합니다.
대기 시간, 폴링 횟수, SQL 실행 비용과 배치 크기는 이 모델의 검증 대상에 포함하지 않습니다.
만료 뒤의 정산과 로컬 복구는 [WebhookInboxRecovery](../WebhookInboxRecovery/COVERAGE.md)에서 다룹니다.

강제 종료 시점과 요청 회수 완료는 별개입니다.
`chatbot/src/app/serve.rs`가 HTTP/3 서버에 유예 시간을 전달합니다.
`chatbot/src/app/close.rs`는 입구와 접수 작업의 결과를 확인한 뒤에만 최종 출력을 닫습니다.
자식 작업에 먼저 보낸 중지 신호만으로는 완료를 확정하지 않습니다.
진단 서버의 대기 제한은 `chatbot/src/app/listener.rs`에 적용하며 DB·클라이언트는 호출자가 정한 전체 종료 기한을 사용합니다.
이 종료 시각과 실제 소켓·태스크 수명은 네 불변식으로 증명하지 않으며 `chatbot/src/app/tests/close.rs`와 `chatbot/src/app/tests/server.rs`에서 따로 검증합니다.
CLI에서 기동·종료 실패 원인별로 민감한 값을 가리는 동작은 정산과 종료 순서를 바꾸지 않습니다. `chatbot/src/runtime/tests/serve.rs`는 한 오류에 여러 줄의 값이 있어도 뒤따르는 정리 오류를 함께 보고하는지 확인합니다.

### 공통 DB 경계와 종결 사유

`crates/platform/src/sqlite.rs`의 쓰기 경계에서 기존 단일 writer와 커밋 결과를 유지합니다.
`crates/state/src/storage/statedb.rs`가 스키마를 준비한 뒤에만 서비스를 엽니다.
`crates/platform/src/inbox_status.rs`에서 종결 사유와 관측용 이름을 정의하며 실제 소유권 판정은 `crates/state/src/storage/webhook_inbox/settle.rs`에 남습니다.
0011·0012의 세션 선택 값, 인덱스와 미완료 답변 뷰는 수락 키나 파티션 순서를 변경하지 않습니다.
세션 정리의 묶음 크기와 입구 쓰기의 경합은 SQLite 시험에서 별도로 측정합니다.

## r1.0.50의 선점과 중복 확인

선점 전 `poll`은 읽기 연결에서 처리할 행을 확인합니다. 비어 있으면 다음 시각을 돌려주며 작성자를 기다리지 않습니다. 이때 읽은 행으로 처리권을 부여하지 않습니다. `claim`은 단일 쓰기 트랜잭션에서 다시 고릅니다.

위 1a76e37e 작업 트리에서 쓰던 첫 묶음 방식은 `store.rs::heads`의 두 인덱스 순회로 교체했습니다.
실행 가능 시각으로 읽다가 가로막힌 후보마다 `partition_heads.sql`에서 순서 키 하나의 최소 ID를 확인합니다.
시각 순으로 필요한 개수를 채우거나 시각 순회가 먼저 끝나면 그 결과가 정확합니다.
키 순회가 먼저 끝나면 모든 순서 키를 이미 검사했으므로 그중 실행 가능한 앞쪽 결과가 정확합니다.
둘 다 같은 `available_at, created_at, id` 순위를 사용하며 결과를 합치지 않습니다.
실제 SQL과 Rust 선택은 `tests/candidates.rs`에서 키별 최소 활성 ID를 직접 조회하는 기준과 비교합니다.

`replay.rs`의 중복 확인은 수락 이전 단계입니다.
대기 중인 쓰기가 있으면 최대 32개 확인을 모으되 커밋이 확정되어야 결과를 돌려줍니다.
불확실한 커밋에서는 다시 쓰지 않습니다.
먼저 들어온 요청의 짧은 기한 때문에 미반영이 확정된 후속 요청만 자기 기한 안에서 단독으로 한 번 더 시도합니다.
모든 요청이 취소된 경우, 종료 중 재진입, 부분 취소와 롤백은 `replay/tests.rs` 및 `tests/maintenance.rs`가 검사합니다.
이 비용과 대기열은 수신함의 네 불변식과 별개입니다.

`crates/webhook-inbox/src/consume.rs`는 강제 종료 신호가 오면 대기 중인 선점 조회를 우선 취소합니다.
읽기 풀에 여유가 생긴 뒤 새 처리권을 얻고 아무도 작업하지 않는 상황을 `crates/webhook-inbox/src/tests/shutdown.rs`에서 재현했습니다.
수정 전에는 시도 횟수 1인 `processing`, 수정 후에는 시도 횟수 0인 `pending`으로 남습니다.
모델은 읽기 풀 포화와 종료 시간 자체를 다루지 않습니다.
