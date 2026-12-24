# Durable webhook inbox runbook

## Contract

Execution lane, persisted partition encoding, paid-work admission, timeout, draw-state, and provider breaker invariants are defined in [`../architecture/execution-partitions.md`](../architecture/execution-partitions.md). Treat that document as a correctness contract, not a tuning guide.

`POST /webhook/iris` returns `200 OK` only after the HMAC-verified original Iris webhook body is committed to the SQLite state database table `iris_webhook_inbox`. A commit failure returns `503`, so Iris keeps its existing outbox retry contract. `X-Iris-Message-Id` is the unique idempotency key. The stored payload is the Iris body itself, not an SDK struct encoding; a claim restores it with the Rust `iris-client` `webhook::decode_message`, and a row that cannot be restored goes to `manual_review` without retry.

The runtime keeps all common inbox writes (admission, claims, transitions, recovery, and terminal
pruning) in `crates/state/src/storage/webhook_inbox/queries/`. Every write runs in one `BEGIN IMMEDIATE` transaction on the single
writer connection. Bot-owned bounded recovery calls the required `RecoveryReconciler`
(`quota::InboxDrawReconciler`) in the same transaction: it reads the candidates' `draw_operations`, expires
lease-expired draws through the quota ledger `expire_draws` (the single owner of the draw expiry transition and grouped
quota refunds), and returns pre-transition draw states. Inbox SQL only classifies with that evidence and skips
candidates whose draw is still leased. It returns decisions
with the exact inbox identity, attempt, claim-token, and lease snapshot to transaction-bound
`apply_inbox_recovery.sql`, then updates bot metadata in at most six outcome groups. Any lost snapshot
fence or missing metadata rolls back the inbox, draw, quota, and metadata changes together.
The common table has four states:

- `pending`: waiting for the first attempt or a scheduled retry
- `processing`: owned by a claim token and `lease_until`
- `completed`: handling completed or the inbox age expired (`terminal_reason = 'inbox age exceeded'`)
- `manual_review`: permanent failure, decode failure, exhausted attempts, or an unknown provider/reply outcome; no automatic replay

Public transition labels remain `succeeded`, `retry`, `dead`, and `stale`. The metadata side table
`chatbot_webhook_inbox_metadata` stores failure detail, retry observation, and operational
resolution. `retry_scheduled` distinguishes a scheduled retry from an unattempted queue return;
it does not own claim eligibility. The core row owns status, identity, attempts, lease, and retention.

Claim 수는 managed inbox queue의 실제 빈 slot로 제한하므로 local pool 포화가 실행 attempt를 소비하지 않습니다. `ordering_key`는 `<room/thread digest>:<user/lane partition digest>`입니다. 기존 두 digest의 입력과 encoding은 보존합니다. user identity가 없으면 기존 canonical builder의 room/thread partition을 사용합니다. 구 schema의 NULL partition 활성 행은 전환 전에 drain하며 새 runtime은 구 테이블을 읽지 않습니다. Queue rejection remains retryable so a durably admitted command is not lost. The overload notice says the command will be retried automatically; `queueFullNoticeSuppressWindow` suppresses repeated notices while the same durable row is retried. 억제 창은 Valkey `chatbot:queue-full-notice:{<room>}:<message key>`의 `SET NX PX 60000`이라 재시작과 writer 인계 뒤에도 이어지고, 안내 전송이 실패하면 `DELIFEQ`로 자기 창만 지워 다음 재시도가 다시 알립니다. 이 해제마저 Valkey 오류로 실패하면 `queue_full_notice_release_failed` 경고 로그를 남기고, 창이 60초 TTL로 만료될 때까지 같은 방·안내 종류의 재알림이 억제될 수 있습니다. 창 확인이 Valkey 오류로 실패하면 안내를 보내고(fail-open) `queue_full_notice_gate_failed` 경고 로그를 남기므로, 장애 중에는 재시도마다 안내가 중복될 수 있습니다. 오류여도 `SET NX`가 서버에 적용됐을 수 있으므로, 그 뒤 안내 전송이 실패하면 같은 token으로 `DELIFEQ`를 보내 그 창을 닫습니다. Command timeout은 cancellation-independent cleanup context로 실패 안내 전송에 성공하면 terminal 처리하고, 안내 전송도 실패한 경우에만 retry합니다. `command.ask_timeout_ms`는 항상 `AI_STREAM_TIMEOUT + command.cleanup_timeout_ms` 이상이어야 합니다. `command.image_timeout_ms`는 `30s cumulative referenced image download + IMAGE_VISION_TIMEOUT + 15s execution margin` 이상이어야 하며 cancellation-independent cleanup은 별도 processing lease 예산으로 계산합니다. Shutdown/panic/cancellation은 retryable입니다. A processing lease must be strictly greater than the full lifetime after claim: inbox queue age, handler execution and the inbox cleanup grace a timed-out or shut-down handler gets to finish before it is aborted, followed by the longest child command/draw/summary queue and execution path, its reserved finalizer queue and cleanup, and inbox database settlement. Finalizer wait uses the configured capacity and concurrency; parent cancellation does not end managed child work. The committed test profile has a 1890000ms upper bound and a 1920000ms processing lease. These are fixture values, not evidence of the active production profile. Prepare the operating profile explicitly and validate it with `--check-worker-profile` before deployment; invalid values are rejected without substitution. Draw cleanup must also cover the cancellation-independent 3000ms quota release. Expired claims are changed to `retry` on the next consumer maintenance pass, including after restart.

외부 발송과 SQLite 커밋은 서로 다른 작업입니다. 처리 중 종료하면 같은 메시지가 다시 선택될 수 있습니다. `message_id`와 Iris 요청 ID를 유지하고, 사용 가능한 영수증에 따라 재개할 단계를 고릅니다. 생성·검색·전송의 실제 결과를 확인할 수 없으면 자동 반복을 막습니다.

| 마지막으로 확인된 내용 | 다음 동작 |
| --- | --- |
| 외부 작업을 시작하기 전의 거절 또는 미실행 확인 | 횟수와 나이 한도 안에서 재시도합니다. |
| 관리자 세션 초기화, 새 세션 또는 가드 위반 횟수를 저장한 뒤 답장 미전송 확인 | `manual_review / permanent`로 보냅니다. 저장한 결과는 그대로 두고 명령을 다시 실행하지 않습니다. |
| 횟수를 돌려주지 않는 그림 실패를 저장한 뒤 실패 안내의 미전송 확인 또는 정산 기한 초과로 안내를 시도하지 못함 | `manual_review / permanent`로 보냅니다. 그림을 다시 요청하지 않고 횟수도 그대로 둡니다. |
| 생성·검색 시작 후 결과 없음, 전송 여부 미확정 | `manual_review / outcome_unknown`으로 보냅니다. 실패 안내가 전달됐어도 동일합니다. |
| 앞선 작업 없이 공급자가 HTTP 요청을 명확히 거절함 | `provider_rejected`를 기록하고 `permanent`로 종결합니다. HTTP 성공 뒤 스트림 내부의 오류, 검색·보정·다른 요청의 미확정 결과는 이 근거가 될 수 없습니다. |
| 답변이나 장문 복원 실패 안내만 `staged`, 발송 시작 증거 없음 | 동일한 본문과 요청 ID를 씁니다. 잠금이 바쁘면 보존하고 다시 시도합니다. |
| 답변 `delivered`, 후처리 미완료 | 재발송 없이 원장, 턴, 세션별 완료 기록을 대조합니다. 재개 가능한 범위를 벗어나면 수동 검토합니다. |
| 요약 `sending` | 발송을 확인하지 못했다면 같은 범위를 자동 재발송하지 않습니다. 전송이 거절됐다는 확실한 기록이 뒤늦게 확인되면 거절 상태를 복구합니다. |
| 요약 `confirmed` | 저장된 대상과 예상 버전을 확인해 커서만 반영합니다. 성공하면 `applied`가 됩니다. |
| 프로필·주식 이미지 `image_delivered` | 같은 이미지를 다시 보내지 않습니다. |
| 팩콘 선택이 저장됨 | 기존 `emoticon_command_replies`의 상태와 저장된 선택을 사용합니다. |

정산 시점에 유효한 토큰과 임대가 있어야 합니다. 재시도 가능 시각이 임대 종료보다 늦어도 만료 후 복구 단계에서 미시도·미완료 작업을 다시 판정합니다. 수동 검토는 자동 재발송 권한이 아닙니다. [명령 증거 뷰](../../../crates/state/src/storage/statedb/migrations/0009_inbox_command_effect.sql), [정산](../../../crates/state/src/storage/webhook_inbox/settle.rs), [임대 복구 분류](../../../crates/state/src/storage/webhook_inbox/queries/classify_inbox.sql)를 함께 확인하십시오.

Draw recovery does not depend on dispatching an over-age message back to its handler. Expired claim
recovery, pending stale sweeps, and token-fenced stale submissions classify its durable receipt:
`provider_started` becomes `outcome_unknown`/`manual_review`; existing unknown remains manual review;
known handoff/failure completes; an expired unattempted reservation is released/refunded once.
The existing age and attempt policy still applies to safe unattempted work. Live or contended draw
claims are not overwritten. Reconciliation progress counts matched operations, not grouped quota
refund rows, so a full batch continues within the existing maintenance budget.

Resolving an inbox manually does not authorize replaying or deleting its unknown draw receipt.
The receipt has its own retention contract; the inbox payload and identity retain the policy below.

Terminal transitions (`completed`, `manual_review`) immediately replace `payload` with an empty JSON object. The row keeps only the idempotency identity and operational state needed to reject duplicate delivery and diagnose lifecycle state; retryable rows retain the payload until they reach a terminal state.

Terminal identity rows are retained for the worker profile `webhook_inbox.terminal_retention_ms`, which must be longer than the Iris admission retention of 168 hours (`iris.ReplyAdmissionRetention`, so at least 604800001ms) and at most 30 days; both `--check-worker-profile` and repository construction reject other values. Rows are then pruned automatically in bounded batches. Each maintenance pass deletes at most 10 batches of 1,000 `completed` or `manual_review` rows whose `terminal_at` is older than the retention cutoff. Non-terminal rows are never selected. This bounds long-term table/index growth while keeping the duplicate-delivery window longer than the Iris admission window; changing the retention requires an explicit review against the Iris redelivery SLA.

## Startup prerequisite

bot은 기동할 때 SQLite 상태 DB의 migration을 적용하고 `chatbot_state_origin` 영수증을 확인한 뒤 inbox를 엽니다. 별도 migration 단계나 schema 검증 명령은 없습니다. PostgreSQL 시절의 0041/0043/0054 이관 절차는 PostgreSQL 퇴역으로 끝났으며 Git 기록에 남아 있습니다.

The repository constructor rejects retention shorter than the shared replay horizon. The committed worker profile retains terminal identities for eight days (691200000ms).

## SDK v3 and referenced media cutover

`v6.0.0`은 Iris 생산자가 먼저 canonical webhook을 방출한 뒤 적용합니다. 새 payload는 본문
`messageId`가 필수이고 `X-Iris-Message-Id`와 같아야 합니다. 본문·방은 `Msg`·`Room` 하나로 전달하고
멘션 `userId`는 문자열만 허용합니다. type 2 참조 답장은 양수 `srcLogId`가 있으면 `src_media`를,
없으면 `src_images: []`와 `src_images_truncated: true`를 사용합니다. `src_attachment` URL은
더 이상 이미지 원본으로 소비하지 않으며 type 27·71의 `src_images`는 유지합니다.

1. Iris 생산자를 먼저 배포하고 canonical `messageId` 및 type 2 표현을 확인합니다. 기존 ChatBotRs는
   이 payload의 `src_media`와 이미지 사용 불가 표현을 처리할 수 있습니다. Iris outbox의 구 형식
   전달·재시도도 이 소비자가 처리하도록 두고, 구 형식 backlog가 0건임을 확인합니다.
2. 상위 webhook 전달을 중단하고 구 ChatBotRs worker를 drain합니다. `iris_webhook_inbox`의
   `pending`·`processing`이 0건임을 본문 없이 확인합니다. SDK v2가 저장한 구 webhook JSON에는
   v3에서 거절하는 `MessageJSON.message`·`chat_id`가 있을 수 있으므로 활성 행이 남으면
   `v6.0.0`으로 전환하지 않습니다.
3. 승인된 `v6.0.0` 배포 후 schema 검증과 readiness, 새 수신의 정본 ID·중복 방지 및 type 2
   이미지 사용 가능/불가 결과를 확인한 다음 상위 전달을 재개합니다. 이전 inbox가 남았다면
   배포를 중단하고 old consumer로 drain한 뒤 다시 검증합니다.

## Raw-body inbox cutover

2026-10-28 raw-body 전환(`3b60c8cb`)을 포함한 릴리스부터 `iris_webhook_inbox.payload`는 HMAC 검증을 통과한 Iris 원본
webhook 본문이며 claim 때 `iris_client::webhook::decode_message`로 복원합니다. 이전 릴리스가 저장한 SDK 구조체
형식 행은 복원에 실패해 재시도 없이 `manual_review`로 갑니다. 이때 수동 검토 전이가 본문을 `{}`로
지우므로(`manual_review_inbox.sql`) 되살릴 수 없습니다. 활성 행을 남긴 채 전환하지 않습니다.
같은 릴리스부터 Iris 송신 요청에 `threadScope`를 넣지 않습니다. Iris의 `clientRequestId` semantic
hash가 `thread_scope` 원값을 입력으로 쓰는 동안에는, 전환 전에 `threadScope=2`로 admission된 답장을
전환 뒤 같은 `clientRequestId`로 재발송하면 `CLIENT_REQUEST_ID_PAYLOAD_MISMATCH`가 나고 ChatBotRs는
이를 종단 실패로 확정합니다.

1. Iris semantic hash가 `thread_scope`를 정규화(`thread_id`가 있으면 2, 없으면 없음)하는 Iris
   revision이 먼저 배포됐는지 Iris 소유 절차로 확인합니다. 배포되지 않았다면 이 절차의 2단계에서
   재발송 대상(`question_reply_outbox.state = 'staged'`, `mention_digest_claims.state IN
   ('preparing', 'ready')`)도 0건이 될 때까지 drain합니다.
2. 승인된 점검 창에서 상위 webhook 전달을 중지하고 이전 worker가 남은 행을 끝내게 둡니다. 본문 없이
   `SELECT status, count(*) FROM iris_webhook_inbox WHERE status IN ('pending', 'processing') GROUP BY status;`
   가 0건인지 확인한 뒤 이전 binary를 정상 종료합니다. 0건이 아니면 전환하지 않습니다.
3. 운영 worker profile의 `webhook_inbox.terminal_retention_ms`가 604800000보다 큰지(예: 691200000)
   새 이미지의 `--check-worker-profile`로 확인합니다. 168시간 이하이면 검증과 기동이 모두 실패합니다.
4. 승인된 새 이미지를 배포하고 schema 검증·readiness와 새 수신의 정상 claim을 확인한 다음 상위 전달을
   재개합니다. 전환 뒤 `webhook_inbox_dead_letter`의 `reason=decode_failure`가 늘면 전달을 다시
   중지하고 원인을 확인합니다.

이 전환 뒤 이전 binary로 되돌릴 때도 같은 방식으로 새 형식 활성 행을 먼저 0건으로 drain합니다.
이전 binary는 원본 본문 형식을 복원하지 못합니다.

## Markdown renderer retirement

구형 전처리기 퇴역과 평문 렌더러(`kakaoformat`)의 서식 모사 제거는 같은 원문으로 만드는
최종 전송 본문을 바꿉니다. 저장 스키마나 요청 ID가 유지돼도 이미 전송한 요청을 새 렌더러로
다시 만들면 같은 `clientRequestId`에 다른 본문을 보내는 충돌이 발생할 수 있습니다.

- durable inbox에 저장된 원본 webhook은 다시 처리될 수 있습니다. 전처리기 교체는 오픈채팅의
  RichText 요청에도 영향을 줍니다.
- 질문 답변과 첨부파일 설명의 outbox는 최종 평문이 아닌 Markdown 본문·`rich_text`·요청 ID를
  저장합니다. `rich_text=false`이면 재전송할 때 현재 `kakaoformat::render`를 호출합니다.
- 멘션 digest도 Markdown과 그 해시를 저장하고, `rich_text=false`이면 전송할 때 평문을 만듭니다. 전송 실패 후 inbox가
  완료됐어도 claim은 `ready`로 남을 수 있으므로 inbox 건수만으로 전환 여부를 판단하지 않습니다.

1. 상위 webhook 신규 전달을 중지하고 이전 바이너리(이전 렌더러 버전)로 미완료 작업을
   기존 확인·복구 절차에 따라 처리합니다. 결과가 불명인 작업은 전달 여부를 확인하거나 기존
   manual-review·무재전송 종결 절차를 따릅니다.
2. 다음 세 건수가 **각각 0**인지 상태 DB에서 확인합니다([조회 방법](#observation)). 본문을 조회할 필요는 없습니다.

   ```sql
   SELECT 'webhook_inbox' AS queue, count(*) AS active_rows
   FROM iris_webhook_inbox
   WHERE scope = 'chatbotrs' AND status IN ('pending', 'processing')
   UNION ALL
   SELECT 'question_reply_outbox', count(*)
   FROM question_reply_outbox
   WHERE state = 'staged'
   UNION ALL
   SELECT 'mention_digest_claims', count(*)
   FROM mention_digest_claims
   WHERE state IN ('preparing', 'ready');
   ```

3. 활성 작업이 없음을 확인한 뒤 이전 worker를 정상 종료하고 새 버전으로 교체합니다.
   schema 검증·readiness를 확인한 다음 상위 전달을 재개합니다.

활성 행이 남으면 교체를 보류합니다. 정상 종료만으로 drain이 끝났다고 판단하거나, 요청 ID 변경,
본문·상태 강제 수정, Iris receipt 삭제로 이 조건을 맞추지 않습니다. 이전 렌더러로 롤백할 때도
현재 버전의 활성 작업을 같은 절차로 먼저 처리합니다.

## Observation

Use application metrics rather than dumping payloads:

- `iris_stack_worker_queue_depth{stack_service="chatbotrs",stack_role="bot",worker="webhook_inbox"}` includes ready durable `pending`/`retry` backlog and excludes future retry/FIFO-blocked rows.
- `iris_stack_worker_in_flight{stack_service="chatbotrs",stack_role="bot",worker="webhook_inbox"}` counts inbox handlers currently running in this process, including the cleanup grace after a timeout or shutdown. It is not the number of state database `processing` rows: a claimed row waiting for a worker slot, or one whose handler has returned while its command, draw, or summary job is still running, stays `processing` without being counted here.
- `iris_stack_worker_oldest_queued_age_seconds{stack_service="chatbotrs",stack_role="bot",worker="webhook_inbox"}` reports the oldest ready row age.
- `iris_stack_worker_attempts_total{stack_service="chatbotrs",stack_role="bot",worker="webhook_inbox",outcome="..."}` reports common worker outcomes. Storage transition detail remains in the domain families below.
- `chat_bot_worker_inbox_transitions_total{transition="succeeded|retry|dead|stale|claim_lost|failed|released"}` owns storage-transition accounting, including lease recovery and the bulk stale sweep. `claim_lost` means another actor (lease recovery, stale sweep, or a competing consumer) had already moved the row, so this consumer's write matched no `processing` row; `failed` means the write itself failed and the row stays for lease recovery; `released` means a claimed row whose handler never started was returned to pending without consuming an attempt.
- `chat_bot_worker_inbox_dead_total{reason="permanent|max_attempts|decode_failure|outcome_unknown"}` counts dead-letter transitions from both the finalizer and lease recovery. Any increase needs triage before the configured terminal retention prunes the evidence; it does not prove that a reply was lost. `outcome_unknown` includes unknown draw-provider results and unknown Iris reply outcomes, including admission responses that do not prove non-delivery. Such rows remain in `manual_review` without automatic replay; unknown draws are not automatically refunded.
- `chat_bot_worker_inbox_dead_rows`, `chat_bot_worker_inbox_oldest_dead_age_seconds` (age since `terminal_at`), and `chat_bot_worker_inbox_oldest_retry_age_seconds` (age since admission `created_at`) expose retained dead rows and the oldest retry/dead ages. Dead rows are excluded from queue depth and backlog age.
- `chat_bot_worker_inbox_unresolved_dead_rows` counts core `status = 'manual_review'`이고 metadata `resolved_at IS NULL`인 행. Operational resolution reduces this gauge while retained dead rows, terminal ages, transition counters, and the common worker metrics keep their existing meaning. The terminal snapshot refreshes once per minute; the next scrape and any existing alert hold time also affect when resolution becomes visible.
- Dead-letter rows are logged once as `webhook_inbox_dead_letter` with `inbox_id`/`reason`, or with `reason=max_attempts, source=lease_recovery, rows=N` for the bulk recovery path. This log is the only per-row triage evidence for decode failures, because the `payload` column is redacted to `{}` on the dead transition.

Counter limitation: the decode-failure dead transition commits in the state database before the result reaches the consumer. If the commit outcome is unknown (`sqlitedb.ErrCommit`), the row is dead in the database while `chat_bot_worker_inbox_dead_total{reason="decode_failure"}` misses that increment. Reconcile against `SELECT count(*) FROM iris_webhook_inbox WHERE scope = 'chatbotrs' AND status = 'manual_review'` when the counter and `chat_bot_worker_inbox_dead_rows` disagree.

For database diagnosis, inspect only identifiers, status, timestamps, and attempt counts. Do not print the `payload` column into shared logs. Open the state database read-only on the host with `sudo /usr/local/bin/sqlite3 -readonly /var/lib/chat-bot-rs/state/chatbotrs-state.db`; the read-only connection never takes the writer. Use the absolute path: sudo's `secure_path` does not contain `/usr/local/bin`, and a distribution `sqlite3` on that path may lack the fix below. Check `/usr/local/bin/sqlite3 --version` first: the CLI must contain the WAL-reset fix, which means 3.51.3 or later or the 3.50.7 and 3.44.6 backports. Without the fix, two connections that write or checkpoint the same WAL database at the same instant can corrupt it ([WAL-reset bug](https://sqlite.org/wal.html)), so never open the live file with an older CLI. Installing or upgrading a CLI on the host is a host change that needs approval. Time columns are Unix milliseconds.

```sql
SELECT status, COUNT(*)
FROM iris_webhook_inbox
WHERE scope = 'chatbotrs'
GROUP BY status
ORDER BY status;

SELECT inbox.id, inbox.message_id, inbox.status, inbox.attempts,
       inbox.available_at, inbox.lease_until, inbox.created_at, inbox.terminal_at,
       inbox.terminal_reason, metadata.last_error
FROM iris_webhook_inbox AS inbox
JOIN chatbot_webhook_inbox_metadata AS metadata ON metadata.inbox_id = inbox.id
WHERE inbox.scope = 'chatbotrs'
ORDER BY inbox.created_at
LIMIT 100;
```

## Dead 보존 종결

[SQLite 초기 스키마](../../../crates/state/src/storage/statedb/migrations/0001_baseline.sql)부터 `chatbot_webhook_inbox_metadata`에 `resolved_at`, `resolved_by`, `resolution_disposition` 세 필드가 있습니다. 세 필드가 모두 `NULL`이면 미종결입니다. 종결은 core `status = 'manual_review'`에서만 허용하며, 세 필드가 모두 존재하고 작업자 이름은 양끝 공백을 제거한 1~128자여야 합니다. disposition은 `closed_without_replay` 하나만 지원합니다.

이 종결은 운영상 처리를 마쳤다는 기록입니다. 전송 성공이나 사용자의 미수신을 확정하지 않습니다. inbox의 `status`, `attempts`, `terminal_at`, `payload`, `message_id`와 metadata의 `last_error`와 outbox의 `reply_text`, canonical identity, `client_request_id`를 보존합니다. 재전송하거나 재시도 큐로 되돌리지 않습니다.

보존 시각은 수신함과 발송함에서 다르게 계산합니다. **운영 종결 직후에도 답변 본문은 남습니다.**

- [수신함과 종결 메타데이터](../../../crates/state/src/storage/webhook_inbox/queries/prune_inbox_manual_review.sql)는 작업자 프로필의 기존 보존 기간을 사용합니다. 수동 검토로 들어갈 때의 `iris_webhook_inbox.terminal_at`은 그대로입니다. 수신함 행을 지우면 종결 메타데이터도 함께 지웁니다.
- [발송함 정리](../../../crates/quota/src/usage/queries/prune_replies_before.sql)는 [`AI_USAGE_RETENTION_DAYS`](../../../crates/provider/src/config/runtime.rs)를 따릅니다. 기본값은 30일, 최솟값은 7일입니다. `staged`와 `delivered`의 기준은 `created_at`입니다. [무재전송 종결](../../../crates/state/src/storage/webhook_inbox/queries/block_dead_resolution_outbox.sql)로 `staged`가 `blocked`로 바뀌면 **발송함에 새로 기록한 `terminal_at`부터** 보존 기간을 계산합니다. 이미 `blocked`인 답변의 기준 시각은 바뀌지 않습니다. 수신함 행이 사라진 뒤에도 발송함 내용이 남을 수 있습니다.
- 두 정리 작업은 주기와 처리량에 따라 늦어질 수 있습니다. 수신함에서 사라졌다는 이유만으로 답변까지 삭제됐다고 판단하지 마십시오.

운영 종결은 대상 DB, inbox ID, 작업자와 무재전송 종결 범위에 대한 명시적 승인을 받은 뒤 수행합니다. 승인된 작업에는 [종결 명령](../../../chatbot/src/runtime/resolve.rs)만 사용합니다. [로컬 시험](../../../crates/state/src/storage/webhook_inbox/tests/resolution.rs)도 같은 [`resolve_dead`](../../../crates/state/src/storage/webhook_inbox/resolution.rs)를 실행합니다. SQL을 직접 작성해 대상 상태를 변경하지 마십시오.

명령은 쉼표로 구분한 양의 정수 ID 1~8개(`-ids`)와 작업자(`-operator`)를 받습니다. 누락·빈 값·잘못된 ID·중복·상한 초과, 존재하지 않거나 dead가 아닌 inbox, 전달 완료·기타 상태인 outbox, artifact가 하나라도 남아 있는 outbox, 충돌하거나 일부만 있는 종결 메타데이터는 전체 거절합니다. outbox가 없는 행이 하나라도 있으면 마찬가지로 전체 거절하며, 다른 거절 사유가 없으면 오류에 `--allow-missing-outbox`를 적습니다. 본문은 출력하지 않습니다.

`--allow-missing-outbox`를 붙이면 outbox가 없는 `manual_review` 행도 종결합니다. outbox가 있는 행의 규칙은 그대로이므로 두 종류를 한 번에 지정할 수 있습니다. 이 스위치는 다음 두 조건을 모두 만족할 때만 사용하십시오.

- 대상 행마다 outbox가 없는지, 전송을 막아야 할 답장이 남아 있지 않은지 운영자가 확인했습니다.
- 종결 승인에 outbox가 없는 행도 종결한다는 범위가 명시돼 있습니다.

outbox가 없는 행은 [읽기 전용 연결](#observation)로 확인합니다. `outbox_state`가 `NULL`이면 outbox가 없습니다.

```sql
SELECT inbox.id, inbox.terminal_reason, outbox.state AS outbox_state
FROM iris_webhook_inbox AS inbox
LEFT JOIN question_reply_outbox AS outbox ON outbox.canonical_message_id = inbox.message_id
WHERE inbox.scope = 'chatbotrs' AND inbox.id IN (101, 102);
```

outbox가 없다고 해서 답변을 저장한 적이 없다고 단정하지 마십시오. 발송함의 보존 기간이 먼저 끝나 지워졌을 수 있습니다. 스위치를 붙인 종결도 전송 성공이나 사용자의 미수신을 확정하지 않으며, 이미 Iris에 넘긴 답장의 전송을 막지 않습니다.

검사와 변경은 상태 DB의 쓰기 transaction(`BEGIN IMMEDIATE`) 하나에서 실행됩니다. text-only `staged` outbox만 `blocked`로 바꾸고, `terminal_at`이 비어 있을 때만 현재 시각을 넣습니다. 이미 `blocked`인 outbox와 기존 `terminal_at`은 변경하지 않습니다. outbox가 없는 행에는 outbox를 새로 만들지 않습니다. 종결 메타데이터는 세 필드가 모두 `NULL`인 행에만 설정합니다. 같은 작업자와 disposition으로 재실행하면 기존 감사값과 행을 변경하지 않습니다. 이미 종결된 inbox의 outbox가 `staged`이거나 다른 작업자의 기록이 있으면 스위치와 관계없이 전체 거절합니다. 변경 전후의 대상 행 전체를 비교하므로 허용되지 않은 변경이나 중간 실패는 transaction 전체를 되돌립니다.

이미 이행을 마친 운영 환경에서는 실행 중인 봇 컨테이너 안에서 같은 상태 DB에 연결합니다. 이 명령은 `StateDb::attach`로 접속하며 봇을 새로 기동하거나 스키마를 이행하지 않습니다. 아래 ID와 작업자는 예시이므로 승인된 값으로 바꿉니다.

```bash
sudo podman exec chatbotrs-bot /app/chat-bot resolve-webhook-inbox-dead -ids=101,102 -operator=operator-name
```

승인 범위에 outbox가 없는 행이 있으면 스위치를 붙입니다.

```bash
sudo podman exec chatbotrs-bot /app/chat-bot resolve-webhook-inbox-dead -ids=101,102 -operator=operator-name --allow-missing-outbox
```

성공하면 `dead resolution checked: target_rows=…, newly_resolved_rows=…, newly_blocked_rows=…, rows_without_outbox=…`를 출력하고 0으로 끝납니다. `rows_without_outbox`는 대상 가운데 outbox가 없는 행의 수이며, 이미 종결된 행도 셉니다. **종료 코드 1만으로는 미반영을 판단할 수 없습니다.**

- 옵션 해석 오류, ID 생략, 정수 변환 실패는 2입니다. 종결 처리를 시작하지 않습니다.
- 연결 실패, 중복 ID, 1~8개 범위 위반, 빈 작업자, 대상 검사 거절은 1입니다. 이 경우 해당 명령이 종결한 행은 없습니다.
- 커밋 결과 불명, DB 닫기 또는 출력 실패도 1입니다. `dead resolution committed`가 포함된 출력 오류는 종결 트랜잭션이 이미 성공한 뒤 발생했습니다. 닫기 오류가 본 작업 오류와 함께 발생하면 두 원인을 확인하십시오.
- 결과가 불명확하면 승인된 동일한 ID, 작업자, 스위치로 한 번 더 대조합니다. 이미 반영된 건만 있으면 새 변경 없이 `newly_resolved_rows=0`, `newly_blocked_rows=0`으로 끝납니다. 대상이 사라졌거나 충돌로 거절됐으면 성공으로 간주하지 마십시오. 결과 확인을 위해 원래 메시지를 재전송하지 마십시오.

## 종료와 재시작

수신 중지와 접수 종료를 요청한 뒤 유지 작업을 중단합니다. 이어서 자식 작업의 신규 실행을 막고 수신함의 부모 처리, 명령·그림·요약, 세션 압축을 차례로 정리합니다. 마지막으로 수신함 정산과 분석 기록을 비운 뒤 외부 클라이언트와 DB를 닫습니다. [실행 계약](../architecture/execution-partitions.md)과 [조립 순서](../../../chatbot/src/app/assemble.rs)를 참조하십시오.

HTTP/3의 유예 기한에 도달하면 남은 요청의 강제 종료를 시작합니다. 종료 완료를 기다리는 상한은 전체 종료 예산 안에서 별도로 적용합니다. 앞선 작업이 끝나기 전에 내린 중지 신호만으로 후속 단계가 끝났다고 간주하지 않습니다. 정산 중인 쓰기와 DB 이용자가 남으면 종료 기한 초과를 보고합니다. 재호출은 진행 중인 작업의 결과를 회수합니다.

일반 재시작 중에는 `processing` 행을 수동으로 고치지 마십시오. 실행 토큰과 영수증을 대조해 안전하게 재개할 작업을 고릅니다. 실데이터 변경, 배포, 재시작 및 비밀 설정 변경은 각각 운영 담당자의 승인 범위에서 수행합니다.

## 명령 응답과 초기화의 실패 경계

일반 명령과 비동기 명령의 직접 응답도 실제 Iris 전송 결과를 inbox 정산에 보고합니다. 전송 전 미실행이 확인되고 재시도 가능한 오류만 재처리합니다. 접수 후 상태 조회 실패, 응답 단절과 전송 중 취소는 `outcome_unknown`으로 수동 검토하며, 영구 거절은 `permanent`로 보류합니다. 이미 접수된 같은 요청은 동일 request ID로 확인합니다.

`!관리자 세션리셋`, `!세션 새로`와 가드 위반을 센 차단 안내는 예외입니다. 결과를 SQLite에 저장한 뒤 답장이 전송되지 않은 것이 확인되면 재시도하지 않고 바로 `permanent`로 보류합니다. 다시 실행하면 대상의 기억을 또 지우거나, 세션을 하나 더 만들거나, 메시지 하나를 여러 번 위반으로 세기 때문입니다. 이 행은 처리가 끝났고 답장만 빠진 상태이므로 명령을 다시 실행하지 말고, 필요하면 사용자에게 결과를 따로 알립니다. 답변 발송함이 없는 행은 [종결 명령](#dead-보존-종결)에 `--allow-missing-outbox`를 붙여야 종결할 수 있습니다. 종결하지 않은 행은 보존 기간이 지나 지워질 때까지 `chat_bot_worker_inbox_unresolved_dead_rows`에 남습니다. 그동안 스택 경보 `ChatbotrsInboxDeadRows`도 해제되지 않으므로 새 실패는 `chat_bot_worker_inbox_dead_total`의 증가량으로 구분합니다. `webhook_inbox_dead_letter`에는 명령 이름이 없습니다. 그보다 먼저 남는 오류 로그 `send_admin_message_failed`, `send_session_new_done_message_failed`, `send_safety_block_message_failed`로 구분합니다. 저장하지 못했다는 안내, 위반을 세지 않은 차단 안내, `!관리자`의 조회 명령은 전처럼 다시 실행합니다.

이미지를 요청한 뒤 실패해 횟수를 돌려주지 않는 `!그림`도 실패 안내가 전송되지 않은 것이 확인되거나 정산 기한이 지나 안내를 시도하지 못하면 `permanent`로 보류합니다. 사용자는 횟수가 줄어든 이유를 듣지 못한 상태이므로 그림을 다시 실행하지 말고, 필요하면 이유를 따로 알립니다. 할당량을 면제받은 사용자는 줄어든 횟수가 없지만 같은 방식으로 보류합니다. 종결 방법과 경보는 위 명령들과 같습니다. 실패 이유는 먼저 남는 로그로 구분합니다.

| 실패 이유 | 먼저 남는 로그 | 안내 미전송 로그 |
| --- | --- | --- |
| 공급자가 안전 정책으로 거절함 | `draw_generation_refused` | `send_safety_block_message_failed` |
| 응답에 이미지가 없음 | `draw_generation_no_image` | `send_draw_no_image_message_failed` |
| 이미지가 허용 크기를 넘음 | `draw_generation_failed`(`error`가 `generated image has N bytes`) | `send_draw_failure_message_failed` |

공급자에 보내지 못해 환불한 실패와 예약 전에 끝난 실패도 `draw_generation_failed`와 `send_draw_failure_message_failed`를 남기고, Iris가 안내를 영구 거절하면 `permanent`로 끝납니다. `error`가 위와 다르면 크기 초과로 보지 마십시오. 횟수를 돌려줬는지는 `message_id`가 같은 `draw_operations` 행의 `state`로 확인합니다. `failed`이면 돌려주지 않았고 `released`이면 돌려줬습니다. 예약 전에 끝났으면 이 행이 없습니다.

`send_safety_block_message_failed`는 가드 차단 안내뿐 아니라 공급자가 거절한 그림에서도 남으므로, 같은 방에 `draw_generation_refused`가 먼저 남았는지 보고 구분합니다. 정산 기한이 지나 안내를 시도하지 못한 행에는 안내 미전송 로그가 없습니다. 남은 횟수 안내만 전송되지 않았거나, 환불한 실패이거나, 안내의 전송 여부를 확인하지 못했다면 이 규칙을 적용하지 않고 전과 같이 처리합니다.

그림 실패를 저장한 뒤 inbox 행을 정산하기 전에 프로세스가 끝나면 이 보류가 적용되지 않습니다. 저장한 그림 기록에는 안내를 보냈는지가 없어, 복구가 실패한 그림을 처리 완료로 보고 행을 `completed`로 끝냅니다.

장문 복원 실패 안내는 `long-text-error` ID와 본문을 답변 outbox의 notice로 먼저 저장합니다. 안내 재처리는 이 notice만 전달하므로 원문 복원이 나중에 회복돼도 원래 질문을 생성하지 않습니다. 안내 전달이 확인된 뒤에만 기존 영구 종결 규칙을 적용합니다.

0007은 `emoticon_command_replies` 저장소를 추가하며 기존 inbox나 과거 전송에서 선택 증거를 역으로 생성하지 않습니다. 팩콘은 전송 전에 canonical message별 선택 bytes·SHA-256·팩 revision·항목 키·request ID를 `emoticon_command_replies`에 저장합니다. 미결 응답은 팩 교체·삭제 후에도 재선택하지 않으며 최초 bytes와 ID를 재사용합니다. 전달 완료·결과 불명·영구 실패 영수증은 이미지를 다시 보내지 않고 bytes를 비웁니다. inbox 완료 행 정리 때 연결된 선택 영수증도 함께 삭제합니다. 이미 보낸 영수증은 복구 시 완료로, 결과 불명과 영구 실패는 수동 검토로 분류합니다. 이 보장은 0007 적용 후 선택 영수증 커밋부터 시작하고 기존 terminal retention 안에서만 유지됩니다. 영수증이 없던 과거 전송의 중복을 소급 차단하지 않습니다.

세션 초기화는 같은 쓰기 트랜잭션에서 대상 세션의 `staged`·`delivered` 답변이 없는지 확인하고, 미완료 답변이 있으면 busy로 거절합니다. 관리자 초기화와 감사 행도 같은 트랜잭션으로 커밋하며 감사 저장 실패는 대화 삭제를 롤백합니다. 이전 답변의 늦은 세션 반영은 남겨 둔 turn application 원장으로 차단합니다.

0004 미적용 DB의 미만료 그림 문맥은 원래 migration 실행 전에 payload·owner·scope·시각을 검증해 `chatbot_draw_context_0004`에 보존합니다. 원래 SQL과 migration 원장 체크섬은 유지합니다. migration 커밋 뒤 종료되면 다음 기동이 보존 테이블의 복원·대조를 재개하며 검증 실패는 기동을 중단합니다. 이미 0004로 삭제된 과거 데이터의 복구 기능은 아닙니다. 이 한시적 변환은 0004 이전 DB 지원을 종료할 때 함께 제거할 수 있으며 소유자는 ChatBotRs StateDb입니다.

## 0007 적용과 복구 한계

r1.0.45의 writer가 처음 DB를 열면 `0007_emoticon_command_replies.sql`이 발송 영수증 테이블과 inbox 삭제에 맞춘 정리 트리거를 추가합니다. 신규 선택부터 원본과 요청 ID를 보관하며 이전 발송의 증거를 만들지 않습니다. `--check-ai-providers`가 성공하더라도 DB 이행은 writer가 시작할 때 이루어집니다.

0007이 반영된 DB는 이력이 0006까지인 r1.0.44에서 `UnknownMigration`으로 거절됩니다. 이행 후에는 DB와 영수증을 그대로 두고 0007을 이해하는 후속 빌드로 복구합니다. 이행 완료 여부를 확인할 수 없는 경우에도 이전 이미지로 자동 전환하지 않습니다. 이력 삭제, 수동 재전송, DB 복원은 이 절차에 포함되지 않습니다.

## 0008부터 0013까지 적용하기 전

**0009는 과거에 시도했지만 실행 여부를 확인할 수 없는 행을 수동 검토로 전환하고 원본 본문을 `{}`로 바꿉니다.** 이 결과는 이행된 DB 안에서 되돌릴 수 없습니다. 이전 버전으로 접수를 멈추고, 처리 중인 작업과 재시도 대기열을 비운 다음 일관된 DB 백업과 복구 가능성을 확인하십시오. 새 버전이 DB를 처음 열기 전에 이행 대상을 확인해야 합니다. 이전 바이너리는 새 이력이 있는 DB를 열 수 없습니다. 운영 중 쓰기 이력과 외부 발송을 따로 되돌리면 중복이 생길 수 있으므로 자동으로 이전 DB를 덮어쓰지 마십시오.

### 백업 복원과 재기동 시험

운영 파일을 그대로 복사하면 WAL에만 남은 변경을 놓칠 수 있습니다. 승인된 같은 호스트에 권한이 `0700`인 전용 디렉터리를 만들고 SQLite 온라인 백업 API로 독립된 `0600` 파일을 만드십시오. 서비스 중에는 예행 시험을 할 수 있습니다. 최종 판정은 재배포 잠금 아래 작성자를 멈추고 DB 전용 잠금을 확보한 뒤 다시 합니다. 대기·처리 중인 수신, 미완료 답변, 그림, 멘션과 준비 중인 팩콘이 남으면 전환하지 마십시오.

검증된 배포 이미지에 최종 백업을 읽기 전용으로, 별도 작업 공간을 쓰기 가능하게 연결합니다. 운영 DB·설정·인증 정보와 네트워크를 연결하지 않습니다. 다음 명령은 예시 컨테이너 경로를 사용합니다.

```sh
/app/chat-bot verify-state-backup --backup /vault/backup.db --work-dir /proof/rehearsal --expect-migrations 7
```

`--work-dir`는 상위 디렉터리만 존재하는 절대 경로여야 합니다. 명령은 파일 링크나 WAL·SHM·저널이 딸린 백업을 거부합니다. 원본을 복사한 후 사본에서 이행 전 원장 수와 기원, 수신함 미처리 건수, 무결성과 외래 키를 검사합니다. 운영 이행 경로를 두 번 열어 기원과 수신함 행 수가 유지되는지도 확인합니다. 성공 시 `{"before":7,"after":13,"integrity":"ok","reopened":true}`를 반환합니다. 실패한 작업 디렉터리도 비공개로 유지합니다. 출력만으로는 업무 데이터별 대조를 대신할 수 없습니다.

이행 전에 중단했다면 원장과 파일 상태를 확인하고 기존 버전의 기동 가능성을 판단합니다. 새 버전이 DB를 연 뒤에는 이행 상태부터 확인하고, 호환되는 검증 빌드로 복구합니다. 이전 DB를 자동 복원하거나 이전 이미지로 관리 명령을 실행하지 마십시오.

### 0009 영향 조회

다음 읽기 전용 조회는 0007까지 적용된 DB 사본에서 사용자 정보나 본문을 출력하지 않고 0009의 수동 검토 대상 수를 확인합니다. 결과가 있다면 기존 버전에서 처리를 마칠 수 있는지 먼저 확인하고, 남은 건은 이행에 따른 본문 소실을 운영자가 검토해야 합니다. 조회 이후에도 쓰기가 이어지면 수치가 바뀔 수 있습니다.

```sql
SELECT i.status, count(*) AS review_count
FROM iris_webhook_inbox AS i
WHERE i.scope = 'chatbotrs' AND i.status IN ('pending', 'processing') AND i.attempts > 0
  AND NOT EXISTS (
      SELECT 1 FROM draw_operations
      WHERE message_id = i.message_id AND state NOT IN ('reserved', 'released')
  )
  AND NOT (
      i.status = 'pending' AND i.attempts = 1
      AND EXISTS (
          SELECT 1 FROM chatbot_webhook_inbox_metadata
          WHERE inbox_id = i.id AND last_error = 'rejected'
      )
      AND NOT EXISTS (SELECT 1 FROM question_reply_outbox WHERE canonical_message_id = i.message_id)
      AND NOT EXISTS (SELECT 1 FROM draw_operations WHERE message_id = i.message_id AND state <> 'released')
  )
  AND NOT EXISTS (SELECT 1 FROM emoticon_command_replies WHERE canonical_message_id = i.message_id)
  AND NOT EXISTS (
      SELECT 1 FROM question_reply_outbox
      WHERE canonical_message_id = i.message_id AND state <> 'staged'
  )
GROUP BY i.status
ORDER BY i.status;
```

- 0008은 요약 커서의 버전과 발송 영수증을 추가합니다. 과거 발송을 추정해 영수증을 만들지 않습니다.
- 0009는 명령별 외부 작업 단계와 이미지 질문 여부를 저장합니다. 처음 대기열에서 거절된 것이 확실한 행은 되살릴 수 있습니다. 이때 `pending`, 시도 한 번, `last_error='rejected'`와 모순되는 영수증이 없는지 확인합니다. 이후 처리 없이 대기열에 반환되면 `retry_scheduled`만 바뀔 수 있습니다. `processing`이나 두 번 이상 시도한 행에는 이 예외를 적용하지 않습니다.
- 0009가 비우는 것은 수신함의 `payload`입니다. 발송함의 `staged` 답변·첨부는 보존됩니다. 올바른 소유자의 미삭제 세션에 연결된 답변은 0012 이후 세션 목록이 만료돼도 한 자리를 차지하며, 수신함을 수동 검토로 옮겼다는 이유로 자동 전송하지 않습니다. 텍스트만 있는 답변은 별도로 승인된 무재전송 종결로 `blocked`가 되면 더 이상 자리를 예약하지 않습니다. 유효한 세션 목록 자체는 그대로 남습니다. 첨부가 있는 답변은 위 종결 명령의 대상이 아닙니다. [기존 보존 기한에 따른 정리](../../../crates/quota/src/usage/queries/prune_replies_before.sql)는 대기·처리 중인 수신함에 연결된 답변을 제외합니다.
- 구버전 그림의 `reserved` 또는 `released`만으로는 유료 검색을 실행하지 않았다고 판정할 수 없습니다. 대기열 거절 증거가 없으면 자동 재개하지 않습니다. 기존 할당량 정리 절차가 만료된 이미지 예약분만 한 번 환불합니다. `provider_started`와 전송 완료 행의 기존 정산 규칙은 유지합니다.
- 구버전 장문 안내는 저장된 요청 ID가 원래 ID 계산 결과와 일치할 때만 구별합니다. 거절 기록을 복원하거나 이미 적용한 그림의 중복 방지 표식을 정리할 때도 근거가 부족한 항목은 보존합니다.
- 0010은 진행 중인 멘션 묶음의 만료 시각에 부분 인덱스를 추가합니다. 0011은 활성 세션을 다시 고른 경우까지 구별하는 16바이트 선택 식별자를 추가합니다.

- [0012](../../../crates/state/src/storage/statedb/migrations/0012_session_pruning.sql)는 `session_metadata.updated_at`, 진행 중인 `draw_operations.session_id`, 미완료 답변의 방·사용자·세션에 인덱스를 추가합니다. `chatbot_pending_answer_sessions` 뷰는 이미 준비하거나 전달한 답변을 반영할 세션의 자리를 예약합니다. 기존 행의 값은 바뀌지 않습니다. 생성하는 동안 단일 쓰기 연결을 점유하며 DB와 WAL에 여유 공간이 필요합니다. 복구 가능한 사본에서 이행 소요 시간과 실제 크기 증가를 먼저 측정하십시오. 활성 목록 10만 건을 넣은 합성 DB에서 갱신 시각 인덱스 하나를 추가할 때 약 2.8 MiB가 더 필요했습니다. 이 수치는 운영 DB의 필요 공간을 보장하지 않습니다.
- [0013](../../../crates/state/src/storage/statedb/migrations/0013_summary_notices.sql)은 `chat_summary_notices`에 방과 요약 진행·빈 대화·발송 보류 문구의 해시, 만료 시각을 저장합니다. 문구 원문은 넣지 않습니다. 7일 조회 구간과 최대 작업 시간 24시간, 초 단위 경계를 포함합니다. 유효 기간이 충분하면 쓰기 없이 읽고, 갱신할 때 만료 행을 한 번에 최대 64개씩 지웁니다. 이전 안내와 정확히 같은 문장을 사람이 보내면 구분할 수 없습니다. 0013 이관 시점에 요약 커서 또는 전송 중이거나 전송이 확인된 기록이 있는 방의 ID만 `chat_summary_legacy_rooms`에 한 번 보관합니다. 이 목록은 이후의 커서 생성이나 영수증 정리로 바뀌지 않습니다. 해당 방에서 이관 시각까지의 메시지만 최초 게시본과 대조합니다. 7일 조회 구간이 지나면 더 이상 대조하지 않으며, 안내를 갱신할 때 목록에서 최대 64건씩 삭제합니다. 같은 커서 버전의 미확인 전송이 포함하는 범위는 생성 전에 보류합니다. 메시지 저장소의 번호가 초기화된 경우에는 새 범위를 별도로 판정합니다.

목록의 만료와 대화 기록의 만료는 별개입니다. [주기 정리](../../../chatbot/src/app/loops.rs)는 읽기 연결에서 최대 512건을 찾고 16건씩 다시 검사해 삭제합니다. 정리 도중 쓰기 기한이 끝나면 이전에 확정한 묶음은 남고 다음 주기에 대상을 새로 고릅니다. `state_expiry_failed`의 `domain=session`이 반복되면 적체와 쓰기 대기를 함께 확인하십시오. 정리 시간을 재려고 서비스의 쓰기 연결을 점유하지 마십시오.

[두 번 재기동하는 이행 시험](../../../crates/quota/src/tests/command_migration.rs)은 자동 처리 대상 보존, 불명확한 처리의 격리, 할당량 환불과 외래 키 일관성을 확인합니다.
