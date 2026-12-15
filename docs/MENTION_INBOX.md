# Mention inbox thread digest

`mentioninbox`는 사용자가 같은 Kakao 방에서 놓친 멘션을 그 사용자의 다음 메시지 thread에 한 번만 알려주는 기능입니다. 기본값은 전체 room·user에 대해 켜져 있으며 room 또는 user 단위로 독립적으로 끌 수 있습니다.

## 사용자 동작

- 기능은 기본적으로 켜져 있습니다. `MENTION_INBOX_ENABLED=false`는 전역 긴급 중단입니다.
- Iris는 `messageObserverRoutes={"chatbotrs":"chatbotrs-observer"}`로 모든 non-own Kakao message를 ChatBotRs 관찰 route에 전달해야 합니다. `chatbotrs` primary message는 중복 전송하지 않습니다.
- `chatbotrs-observer`는 Mention Inbox admission·digest 발송과 URL이 허용된 direct type-2 이미지의 thread anchor 관찰 저장만 허용합니다. Iris가 일반 이미지 URL을 redaction하는 구성에서는 primary route의 canonical `src_type="2"` thread reference가 이미지 질문의 근거이며, `srcLogId`와 `threadId`가 일치해야 합니다. observer route는 일반 command, LLM, 이미지 분석·생성 pipeline을 실행하지 않으며 unknown route도 fail-closed 처리합니다. 관찰 이미지는 실제 URL이 전달된 경우에만 primary 질문이 같은 thread anchor를 명시할 때 기존 TTL 범위에서 조회됩니다. 누락 route는 기존 producer 호환을 위해 `chatbotrs` primary로 간주합니다.
- mention metadata를 observer route에서도 받도록 Iris `attachmentPayloadRoutes`에는 `chatbotrs`와 `chatbotrs-observer`를 모두 포함해야 합니다.
- room 또는 target user 중 하나라도 비활성화되어 있으면 그 대상의 멘션을 저장하지 않고 복귀 발송도 하지 않습니다.
- user opt-out은 다른 user에게 영향을 주지 않습니다. 같은 room에서 A만 꺼져 있으면 B의 멘션은 계속 저장·발송합니다.
- 사용자가 같은 방에 새 Kakao 메시지를 보내면 복귀로 판정합니다.
- 복귀 admission 시각보다 `MENTION_INBOX_RECENT_WINDOW` 이상 오래된 pending 멘션만 digest에 포함합니다.
- 기본 `10m` 미만의 멘션은 `ignored/recent_return`으로 종료하며 다음 활동에서 다시 표시하지 않습니다.
- 테스트 시 `MENTION_INBOX_RECENT_WINDOW=0s`로 설정하면 복귀 메시지보다 늦게 admission된 항목을 제외한 모든 pending 멘션을 바로 digest에 포함합니다.
- 한 digest는 최대 50건, 15,000 Unicode code point입니다. 남은 항목은 다음 활동에서 이어서 처리합니다.
- root 복귀 메시지는 그 `chat_log_id` 아래에 새 thread를 열고, 기존 thread 메시지는 관측된 `thread_id`에 답합니다. scope는 항상 `2`입니다.

## 설정

```dotenv
# 기본값 true. false는 전체 capture와 delivery를 중단합니다.
MENTION_INBOX_ENABLED=true
MENTION_INBOX_DISABLED_ROOM_IDS=
MENTION_INBOX_DISABLED_USER_IDS=
MENTION_INBOX_RECENT_WINDOW=10m

# pending 및 terminal 데이터의 기본 보존 기간
MENTION_INBOX_RETENTION=720h
MENTION_INBOX_PRUNE_INTERVAL=24h
MENTION_INBOX_PRUNE_BATCH_SIZE=500
```

disabled room/user 목록은 비어 있을 수 있으며 콤마로 구분한 canonical positive decimal ID만 허용합니다. 중복·빈 항목·선행 0·0·overflow 값은 global switch가 꺼져 있어도 시작 검증에 실패합니다. boolean, duration, integer 설정의 parse 오류도 기본값으로 대체하지 않고 시작을 차단합니다. recent window는 `0` 이상, 보존 기간은 `0`보다 크고 recent window 이상이어야 하며 prune batch는 1..10000 범위여야 합니다.

최종 판정은 `global ON && room ON && user ON`입니다. OFF 전환은 기존 pending row를 삭제하지 않지만 capture와 delivery 양쪽에서 즉시 차단합니다. retention 안에 다시 ON으로 전환하면 남아 있는 pending 항목은 이후 복귀 시 처리할 수 있습니다.

기존 `BANNED_USER_IDS`와 `BANNED_ROOM_IDS`는 capture와 return trigger 양쪽에 동일하게 적용됩니다.

## 저장 및 재시도 계약

멘션 capture, 최근 항목 ignore, due item claim은 `webhook_inbox` INSERT와 같은 SQLite 상태 DB transaction에서 실행됩니다. 중복 webhook admission은 recorder를 다시 실행하지 않습니다.

복귀 시 같은 방·대상 사용자에게 `preparing` 또는 `ready` 묶음이 남아 있으면 첫 발송 시각을 기준으로 자동 재전송 기한을 확인합니다. 발송 전에는 생성 시각을 씁니다. 만료됐고 현재 전송자가 없으면 이전 묶음을 실패 처리하고 같은 접수 트랜잭션에서 새 대상 항목을 선택합니다. 전송자가 잠금을 보유하거나 기한이 남아 있으면 기존 묶음을 유지합니다. 0010의 `idx_mention_active_expiration`은 진행 중인 묶음만 인덱싱합니다.

Claim ID는 `room_id`, target user ID, return message ID의 canonical 조합을 SHA-256한 값입니다. Markdown 본문은 최초 prepare에서 한 번만 저장하며, 전송 재시도는 저장된 body, reply thread, `clientRequestId`를 그대로 재사용합니다. Iris가 성공을 확인한 뒤 claim과 item은 한 transaction에서 delivered로 전이됩니다.

재시도 가능한 digest 발송 실패는 carrier webhook row의 durable 재시도 예산을 소모하지 않습니다. 발송 직전 첫 delivery attempt 시각을 내구적으로 고정하고, 실패한 발송 1회는 별도 repository transaction에서 claim `attempts` 증가, 3회 상한 판정, terminal 전이까지 원자적으로 기록됩니다. `attempts`가 3회 미만이면 claim은 `ready`로 남아 대상 사용자의 다음 활동 트리거에서 재시도하고, 3회째 실패는 같은 transaction에서 claim과 item을 terminal 처리합니다. 프로세스 안에서는 claim별 lock이 발송부터 결과 기록까지 직렬화하고, 상태 DB의 단일 writer transaction은 여러 실패 기록이 경쟁해도 `attempts` 상한과 단일 terminal 전이를 보장합니다. Iris `409 Conflict`는 confirmed sender가 동일 `clientRequestId`로 bounded retry하고, 계속 충돌하면 claim을 terminal 처리합니다. 첫 delivery attempt 후 144시간이 지난 claim도 Iris의 168시간 admission retention을 넘겨 중복 재수락되지 않도록 발송 없이 terminal 처리합니다. success, 적용된 실패 전이, 실패 기록 오류는 각각 결과 metric으로 관측하며 `Applied=false` 경쟁 결과는 중복 계상하지 않습니다. 기록 transaction이 오류로 끝나면 ERROR 로그 후 원래 pipeline을 계속하고, 다음 트리거가 저장된 claim 상태를 다시 읽어 재시도 여부를 결정합니다.

발송 외 단계(claim 적재·준비·완료)의 재시도 가능한 Iris 또는 DB 오류는 기존대로 durable webhook row를 retry 상태로 돌립니다. validation 오류나 Iris permanent 오류, 발송 3회째 실패는 다음 transaction으로 terminal 처리합니다.

- active claim: `preparing|ready -> failed`
- claimed item: `claimed -> ignored/permanent_failure`
- item의 `claim_id`는 `NULL`로 해제
- claim과 item의 terminal 시각은 동일한 transaction 시각으로 기록

이 transaction이 commit된 뒤에는 원래 사용자 메시지의 command·image·일반 메시지 처리를 계속합니다. 따라서 잘못된 digest claim 하나가 이후 활동을 반복해서 막지 않습니다. 반대로 permanent 오류의 failure transaction 자체가 실패하면 원래 pipeline을 진행하지 않고 현재 durable webhook row를 retry하여, active claim을 해제하지 못한 상태가 성공으로 확정되는 것을 막습니다.

`failed` claim과 `ignored/permanent_failure` item도 설정된 retention 이후 bounded prune 대상입니다. 보존 정리는 `MENTION_INBOX_ENABLED`와 무관하게 기동 직후 한 번, 이후 `MENTION_INBOX_PRUNE_INTERVAL`마다 `MENTION_INBOX_PRUNE_BATCH_SIZE` 단위 batch로 실행합니다. 그래서 `MENTION_INBOX_RETENTION`·`MENTION_INBOX_PRUNE_INTERVAL`·`MENTION_INBOX_PRUNE_BATCH_SIZE`는 꺼져 있어도 기동 시 검증합니다.

## 링크와 개인정보 경계

각 항목은 양의 10진수로 검증한 room/message/thread ID와 admission 시 저장한 원문 문맥만 사용해 다음 소유 HTTPS 링크 중 하나를 구성합니다.

```text
일반 메시지: https://short.holoshi.com/k/m/<room>/<message>
쓰레드 루트: https://short.holoshi.com/k/t/<room>/<thread>
쓰레드 자식: https://short.holoshi.com/k/t/<room>/<thread>/<message>
```

일반 메시지는 `메시지로 이동`, 쓰레드 루트와 자식은 `쓰레드로 이동`으로 표시합니다. 기존 row 또는 잘못된 thread metadata처럼 원문 문맥이 확정되지 않은 항목은 `위치 확인 불가`만 표시하고 링크를 만들지 않습니다. digest를 게시할 reply thread와 각 멘션의 원문 thread 문맥은 서로 다른 필드이며, 한쪽을 다른 쪽으로 추론하지 않습니다.

`short.holoshi.com`은 각 경로를 임의 입력 없이 고정된 `kakaotalk://chats/` target으로만 변환합니다. `/k/`는 유효한 경로의 `GET`을 User-Agent와 무관하게 허용하고 Kakao preview scraper를 먼저 거부하며, `HEAD`, 다른 method, query string, 비정규 path에는 `Location`을 보내지 않습니다. `/k` access log는 식별자 유출을 막기 위해 비활성화하고 응답은 `no-store`, `no-referrer`, `Vary: User-Agent`, `X-Robots-Tag`를 포함합니다. User-Agent는 위조할 수 있으므로 scraper 판정은 알려진 preview를 억제할 뿐 인증이나 완전한 봇 차단이 아닙니다.

원문이나 renderer는 `redirect.zugu.io`, raw custom scheme, 임의 scheme·host·URL, 사용자 제공 redirect target을 사용하지 않습니다.

원문 메시지 text는 저장하거나 digest에 다시 노출하지 않습니다. sender nickname snapshot은 저장 전에 제어문자를 제거하고 80 code point로 제한하며, 렌더 시 Markdown escape합니다. 로그와 metric label에는 raw user/room/message ID, nickname, 완성 URL, Markdown body를 기록하지 않습니다. opt-out 차단은 bounded `phase=admission|delivery`, `scope=global|room|user` label만 사용하는 `chat_bot_mention_inbox_policy_block_total`로 관측합니다.

## 스키마와 운영

마이그레이션 `0024_mention_inbox.sql`은 다음 테이블을 추가합니다.

- `mention_inbox_items`: `pending/claimed/delivered/ignored` 상태와 원본 메시지 locator
- `mention_digest_claims`: `preparing/ready/delivered/failed` 상태, 불변 reply target/body/client-request seed와 전송 시도 정보

마이그레이션 `0037_mention_inbox_source_context.sql`은 `mention_inbox_items`에 원문 `source_thread_scope`와 `source_thread_id`를 추가합니다. scope `0`은 unknown, `1`은 일반 메시지, `2` 이상은 thread이며, thread scope만 canonical positive `source_thread_id`를 가질 수 있습니다. 기존 row는 scope `0`으로 남고 자동 backfill하거나 일반 메시지로 추정하지 않습니다.

SQLite 상태 DB의 migration은 bot이 기동할 때 적용됩니다. 두 테이블의 필수 컬럼·제약·partial index, source-context 조합과 `failed/permanent_failure` terminal 계약은 상태 DB 스키마가 정합니다.

운영 rollout에서는 disabled room/user 목록을 먼저 검토하고, `/k/` provider를 먼저 게시·검증한 뒤 migration과 schema-aware ChatBotRs consumer를 배포합니다. 그 후 승인된 실기기 smoke에서 일반 메시지는 main chat 위치로, thread root와 child는 각각 의도한 thread 위치로 이동하는지 확인합니다. global, room 또는 user를 끄면 해당 범위의 새 capture와 전송이 즉시 중지되며 기존 데이터는 보존 기간에 따라 prune됩니다.

Observer route rollout은 반드시 observer-aware ChatBotRs를 먼저 배포한 뒤 Iris의 `chatbotrs-observer` endpoint, `attachmentPayloadRoutes`, `messageObserverRoutes`를 활성화하는 순서로 진행합니다. 구버전 ChatBotRs가 observer payload를 일반 command/LLM/image pipeline으로 처리할 수 있으므로 Iris fan-out을 먼저 켜서는 안 됩니다. 배포 중 ChatBotRs가 unknown route를 거부하거나 Iris delivery가 누적되면 fan-out 활성화를 중단합니다. Rollback은 반대로 Iris의 `messageObserverRoutes`를 먼저 비활성화한 뒤 ChatBotRs를 되돌립니다.
