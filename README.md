# chat-bot-rs

[코드·구조·성능 감사와 개선 결과](docs/current/REFACTORING_AUDIT.md)에 변경 이유, 측정 조건과 잔여 위험을 정리했습니다. 새 버전에서 기존 DB를 열기 전에는 [0009 본문 처리와 0012 인덱스 점검](docs/current/runbooks/webhook-inbox.md)을 확인하십시오.

## 공통 라이브러리 경계

[`chatbot/`](chatbot/)에서 실행 파일 `chat-bot`을 조립합니다. 라이브러리는 [`crates/`](crates/), 점검 도구는 [`tools/chatbot-tools/`](tools/chatbot-tools/)에 있습니다. 디렉터리와 Cargo 패키지 이름의 대응은 루트 [`Cargo.toml`](Cargo.toml)의 `[workspace.dependencies]`에서 확인할 수 있습니다. 예를 들어 웹훅 수신함은 `crates/webhook-inbox/`에 있고 `cargo test --locked -p chatbot-inbox`로 검사합니다. 문구 저장소는 `iris-shared-templates`·`iris-shared-templates-sqlite`와 `iris-shared-sqlitedb`를 사용하며 봇은 SDK를 `iris-client`로 참조합니다.

| 영역 | `crates/` 아래 디렉터리 |
| --- | --- |
| 메시지 처리와 명령 | `service`, `commands`, `features`, `admin`, `emoticon`, `market` |
| 웹훅과 멘션 수신 | `webhook-inbox`, `mention-inbox` |
| 미디어와 이미지 생성 | `media`, `draw` |
| 모델 설정과 연동, 입력 검사 | `provider`, `claude`, `openai-compat`, `vertex-ai`, `guard` |
| 세션과 사용량, 저장소 | `session`, `quota`, `state`, `valkey` |
| 공통 타입과 관측 | `platform`, `observability` |

공유하는 의존성의 버전과 내부 경로는 루트 `Cargo.toml`에 선언하고 각 패키지에서 필요한 기능을 선택합니다. 실제 빌드 버전은 `Cargo.lock`에 고정합니다. 봇은 `iris-client-rs`를 `iris-client`로 참조합니다. 외부 공통 크레이트는 환경 읽기(`envutil`), SQLite 상태 DB(`sqlitedb`), H3(`iris-h3`), 상태 확인(`healthprobe`), 작업자 계약(`workercontract`), 카카오 평문 서식(`kakaoformat`), 로깅(`logging`)을 맡습니다.

`chatbot-platform`의 `iris` 기능은 요청 ID와 채팅방 판정에, `sqlite` 기능은 상태 DB와 멘션 레이블을 읽을 때 사용합니다. `chatbot-guard`와 `chatbot-market`은 둘 다 요청하지 않습니다. 패키지별 의존성은 `cargo tree --locked -p chatbot-market -e normal`처럼 하나씩 확인하십시오. 여러 패키지를 함께 빌드하면 Cargo가 각 패키지에서 요청한 기능을 합칩니다.

`chatbot-observability`의 `reports` 기능은 분석 기록과 조회에 필요한 SQLite를 연결합니다. 앱과 관리자 도구에서 이 기능을 선택합니다. 관측값을 전달만 하는 공급자 패키지는 일반 빌드에서 사용하지 않습니다. 도움말 카드의 전송 제한은 `chatbot-service`에서 Valkey로 관리합니다.

분석 기록을 종료할 때는 새 관측을 받지 않고 진행 중인 쓰기가 끝날 때까지 기다립니다. 대기자가 취소되면 다음 호출이 같은 작업을 이어서 기다립니다. 기한이 지나면 대기열에 남은 관측과 저장을 확인하지 못한 관측을 기록 오류로 집계합니다. `Writer::close`는 대기 기한 만료(`Expired`), 작업 패닉(`Panicked`), 작업 취소(`Canceled`)를 구분합니다.

## 페르소나 평가

`eval/persona/run-eval.sh`는 Promptfoo 0.128.0을 사용합니다. `ab`와 `quality`는 기준 태그 `r1.0.37`과 현재 작업 트리를 비교합니다. `p0`는 현재 버전의 P0 사례만 실행합니다. `simulated`는 `JUDGE_MODEL`로 사용자 발화도 생성합니다. 별도 지정이 없으면 `CHAT_MODEL`을 사용합니다. 여섯 대화를 모두 마치면 사용자 발화 30회, 답변 30회, 채점 6회를 요청합니다.

먼저 `plan`으로 한 번씩 끝까지 실행할 때의 답변·모의 사용자·채점 호출 수를 확인합니다. 로컬 npm 캐시에 있는 Promptfoo의 `js-yaml`을 오프라인으로 실행하므로 인증이나 모델 호출이 없습니다. `--case`는 정확한 `metadata.case_id` 하나를 선택합니다. `--current`는 기준 버전을 제외하므로 A/B 비교에는 사용하지 않습니다.

```bash
bash eval/persona/run-eval.sh plan ab
bash eval/persona/run-eval.sh plan ab --current --case T02
bash eval/persona/run-eval.sh plan p0
bash eval/persona/run-eval.sh plan simulated --case T31-sim
```

실제 실행은 사용량 승인을 받은 뒤 `plan`만 빼고 실행합니다. 예를 들어 `PERSONA_MAX_CALLS=6 bash eval/persona/run-eval.sh ab --current --case T02`는 답변 5회와 채점 1회를 합쳐 최대 6회만 허용합니다. 제한은 실행별로 모든 로컬 평가 공급자가 공유하며 실패한 요청도 예약을 소비합니다. 추가 Promptfoo 인수가 없으면 예산 초과를 실행 전에 거부합니다. 추가 인수가 있으면 선택 범위가 달라질 수 있어 실행 중 상한만 적용합니다. `plan`은 추가 Promptfoo 인수를 받지 않습니다. 상한은 토큰이나 금액을 제한하지 않으며 별도로 지정하지 않으면 기존 실행 범위를 유지합니다. 선택 실행은 기본적으로 `<모드>-selected-results.json`에 저장합니다.

네 모드는 응답 캐시를 재사용하지 않습니다. 잘리거나 차단된 생성은 재요청하지 않습니다. 실패한 대화의 토큰 합계에는 공급자가 사용량을 반환한 호출만 포함합니다. 캐시된 입력은 전체 입력에 포함되므로 합계에 더하지 않습니다. `redteam`은 별도 외부 생성 경로여서 `plan`과 호출 상한을 지원하지 않습니다. 로컬 구문 검사는 `bash -n eval/persona/run-eval.sh`와 각 `.mjs` 파일의 `node --check`로 수행합니다.

## 메시지 서식 변환

오픈채팅의 새 Markdown 답변은 Iris `SendRichText`(`type:"richtext"`)로 전송합니다. 카카오 일반채팅은 RichText 서식을 표시하지 않으므로 일반채팅과 방 유형을 확인하지 못한 방의 답변은 `plaintext` 렌더러로 변환해 일반 텍스트로 전송합니다. 방 유형은 room type이 `O`로 시작하거나 room link가 있으면 오픈채팅으로 판정합니다. 굵게·기울임·취소선·스포일러는 Iris가 일반 본문과 UTF-16 범위로 변환합니다. 표는 카카오 네이티브 서식이 아니며 Iris의 일반 텍스트 변환 대상입니다. 답변 수식은 기존 순서대로 먼저 변환하고 나머지 Markdown·코드 원문은 유지합니다. 멘션 답변의 선두 `@닉네임`은 Markdown 구두점만 이스케이프하여 변환 후에도 원래 닉네임과 일치하게 합니다. 스레드·client request ID와 전송 결과 확인은 유지합니다.

RichText 전송 전에 Markdown 제목·강조·취소선·코드에 장식 문자나 보이지 않는 문자를 삽입하던 전처리기는 제거했습니다. 일반채팅의 평문 표현은 의존성으로 고정한 `shared-rs`의 `kakaoformat::render`가 담당합니다. 수식의 지수·집합·행렬처럼 의미를 전달하는 수학 표기는 유지합니다.

기존 `markdown` 카드 전송과 `PLAINTEXT_RENDER_ENABLED` 설정은 복구하지 않습니다. 실패 시 평문이나 구형 Markdown으로 다시 보내는 fallback도 없습니다. 평문 전송은 오픈채팅이 아닌 방의 새 답변과, 아래 저장 형식에 따라 `rich_text=false`로 저장된 기존 답변의 재생에만 씁니다.

현행 writer는 rich-text 열을 포함한 완료 스키마에서만 기동합니다(구 릴리스에서는 `0048_reply_rich_text.sql`에서 도입). `question_reply_outbox`와 `mention_digest_claims`의 `rich_text`는 기존 행에서 `false`이며, 새 답변 staging·새 digest 준비 때 오픈채팅이면 `true`, 그 밖의 방이면 `false`를 기록합니다. 재시작·중복 staging은 저장된 Markdown 본문·형식·ID를 재사용합니다. `rich_text=false` 평문 본문은 전송할 때 `kakaoformat::render`로 만들며 평문 전송은 일반채팅의 현행 경로로 유지합니다.

이번 전처리기 퇴역과 평문 렌더러(`kakaoformat`)의 새 버전 적용·롤백은 [렌더러 전환 절차](docs/current/runbooks/webhook-inbox.md#markdown-renderer-retirement)에 따라 기존 inbox·답변 outbox·멘션 claim을 이전 버전으로 처리한 뒤 진행합니다.

`0048`을 적용하면 구형 binary의 정확한 열 수 검사가 실패하므로 새 RichText 요청 생성 전에도 구형 binary로 재시작·롤백하지 않습니다. writer를 정지한 뒤 migration과 새 binary 교체를 같은 배포 창에서 수행하고 실패 시 검증된 새 revision으로 forward-fix합니다. 새 요청 저장 이후에는 같은 ID의 타입 변경 위험도 있습니다. 운영 DB에는 2026-10-28 v8.1.0 배포에서 `0048`을 적용했으므로 당시 파일은 구 릴리스에 고정됐습니다. 현행 설치에는 아래 단일 baseline을 사용합니다. SDK는 `iris-client`(`iris-client-rs`)의 RichText 전송, 서버는 기동 epoch 인증·RichText 지원 Iris와 카카오톡 26.9.1 대응 bridge가 필요합니다.

## 질문 상태와 쓰레드 답장

Kakao가 type=1 장문을 미리보기로 전달한 경우, 봇은 기존 Iris 이벤트 조회로 동일한
방·사용자·메시지·source generation을 확인하고 `sd=true` 첨부의 전체 텍스트를 복원한 뒤
명령을 파싱합니다. 복원은 15초·256 KiB로 제한되며, Kakao CDN의 `longtext/plain` 응답과
선언 크기·UTF-8·미리보기 prefix 일치를 검사합니다. 실패하면 내용을 나누어 다시 보내라는
안내를 보내고 잘린 질문으로 답변을 생성하지 않습니다. 원문에도 기존 prompt guard와
모델 입력 토큰 검사를 적용합니다.

`!요약`은 진행 안내와 최종 결과를 별도 응답 ID로 보냅니다. 최근 7일·최대 1,000건과
개별 메시지의 1,024자 요약 입력 제한은 유지하며, 이전 요약 cursor 이후의 메시지만
요약합니다. 새 메시지가 1,000건을 넘으면 가장 최근 1,000건을 요약하고, 그보다 오래된
미요약 메시지는 건너뜁니다.

`!질문`, `!도움`, `!도움 질문`은 쓰레드 답장, 오늘 이미지 사용량과 질문 토큰을 보여주는 개인화 상태 카드와 기본 → 세션·사용자 → 이미지·도구 순서의 정적 명령어 카드 3장을 전송합니다. 이미지 응답을 사용할 수 없으면 전체 명령어를 텍스트로 표시합니다. 정적 카드는 이미지 생성이나 일일 이미지 한도를 사용하지 않습니다. Ledger는 canonical message별로 최종 출력 검증을 통과한 `!질문` 또는 이미지 분석 최종 생성 1건만 기록하며 답변 본문이나 전달 target은 저장하지 않습니다. 전송 전 임시 outbox에는 검증·렌더링된 정확한 답변, session 저장용 답변, 전달 target/key, token usage와 model만 저장하고 prompt는 저장하지 않습니다. Iris의 `handoff_completed`가 확인되면 usage와 outbox 전달 상태를 함께 확정하고, session 반영 뒤 본문을 삭제합니다. 완료되지 않은 임시 본문과 이미 수렴한 session turn application도 `AI_USAGE_RETENTION_DAYS` 경계에서 제한된 batch로 정리하되, `iris_webhook_inbox`가 `pending`, `processing`인 canonical message는 재시도와 idempotency를 위해 계속 보존합니다. 이미지 생성과 백그라운드 모델 호출은 이 usage 범위에서 제외됩니다.

텍스트·파일과 재시도 이미지 sender는 Iris가 접수한 `requestId`를 같은 논리 호출 동안 보존합니다. 이후 일시적인 상태 조회 오류에는 해당 ID의 상태만 다시 조회합니다. 이때 횟수는 접수 재전송과 따로 처음부터 세며, 횟수 한도·backoff·context 예산은 그대로 적용합니다. `failed`·`outcome_unknown`이나 다른 요청의 영수증을 받으면 확인 실패로 끝냅니다. 이미지 접수 응답에 조회 가능한 ID가 없으면 결과 불명으로 처리합니다. Iris가 전송 전에 실패했다고 명시한 일시 오류와 접수를 거절한 429만 다시 접수합니다. 429로 끝까지 거절되거나 429를 받은 뒤 영구 실패가 아닌 오류로 끝나면 결과 불명으로 처리합니다.

이미지 분석의 vision·file·download 준비 실패 안내도 `question_reply_outbox.reply_kind = 'notice'`로 전송 전에 저장합니다. notice는 같은 canonical message의 최초 본문·전달 target·client request ID를 복원하며 이미지 재조회나 모델 생성, mention, session turn·metadata, token usage를 만들지 않습니다. `0039_question_reply_notice_kind.sql`은 기존 행을 `answer`로 유지하는 additive migration이지만 required schema를 25열로 변경합니다. 구 binary는 새 kind를 읽지 못하므로 migration 이후 혼합 실행과 단순 rollback은 지원하지 않으며, 별도 역 migration과 old-reader 검증 없이 새 binary로 roll-forward해야 합니다.

`!질문 쓰레드 켜기|끄기` 또는 `!질문 인쓰레드 켜기|끄기`로 사용자별 답장 위치를 저장할 수 있습니다. 끄더라도 수신 쓰레드는 세션과 이미지 상관관계에 계속 사용되고 outbound 답장만 채팅방 루트로 전송됩니다.

관리형 텍스트·이미지 질문은 SQLite 상태 DB `session_metadata`의 `room_id + user_id + thread_id` 바인딩으로 복원합니다. inbound thread가 없는 일반 질문은 `ChatLogID`를 root identity로 사용합니다. 독립 질문은 새 세션을 만들고, 같은 root의 재처리나 연결된 스레드의 후속 질문은 기존 세션을 이어갑니다. 같은 owner의 exact metadata → `explicit_load` → `implicit_reply` 순서를 유지합니다. thread와 root를 확인할 수 없거나 metadata 조회가 실패하면 다른 활성 세션을 읽지 않고 중단합니다. 같은 thread라도 방·사용자가 다르면 다른 owner입니다. 이미 섞인 과거 대화를 자동 분할하지 않으며, 유료 작업과 세션 변경의 동시성 경계는 `room + user`입니다. 해석한 세션 ID 하나로만 상태 DB의 본문·요약·턴을 읽고 씁니다. 빈 ID는 오류이며, catalog 없이 기동하지 않습니다.

질문과 이미지 분석은 준비 단계에서 세션 ID와 필요한 자리를 확인하고, 답변을 전송 대기열에 저장하는 트랜잭션에서 세션을 생성·활성화합니다. 그림은 전송을 확인한 뒤 턴을 기록할 때 생성합니다. 명시적인 새 세션 명령은 즉시 생성합니다. 입력 준비나 생성이 실패해도 이전 세션은 남습니다. 같은 스레드에서 동시에 시작한 질문과 그림은 같은 새 ID를 사용합니다. 그림을 기다리며 사용자가 세션을 다시 선택했다면 그 선택을 유지합니다.

`SESSION_MAX_COUNT`(기본 20)에 도달하면 새 세션을 저장하는 트랜잭션 안에서 정리할 세션을 고릅니다. 고정된 세션, 미완료 답변·그림, 동시에 진행하는 작업의 대상과 확보한 자리를 보호합니다. 정리할 수 있는 세션이 없으면 신규 작업을 거절합니다. 주기 정리는 소유자별 초과분과 `SESSION_TTL`이 지난 미인덱싱 메타데이터를 대상으로 하며 작업 중인 소유자는 건너뜁니다. 삭제 표식이 있는 ID를 다시 활성화하지 않습니다.

HTTP 관리자·adminchat·사용자 reset은 같은 관리형 session target resolver를 사용합니다. reset은 owner·ask·draw·image 잠금을 잡고, 잠금이 이미 점유돼 있으면 세션을 바꾸지 않고 `POST /admin/sessions/reset`이 409 `{"status":"error","error":"session target busy"}`로 거절합니다(실행하지 않았다고 확정된 거절). 잠금 키 해석이나 잠금 backend 오류는 점유가 아니므로 masked 경고(`admin_session_target_lock_key_unavailable`·`admin_session_target_lock_acquire_failed`)를 남기고 500 `admin session reset failed`로 냅니다. 세션 잠금은 프로세스 내 잠금이라 backend 오류는 locker가 구성되지 않았을 때만 생깁니다. 관리 조회(`GET /admin/sessions`)는 잠금 없이 owner 포인터를 해석해 순간 snapshot을 읽으므로 대상 사용자의 질문과 경쟁하지 않습니다. 관리자 요청은 `roomId`와 `userId`가 필수이며, 선택 `threadId`가 있으면 그 owner의 기존 스레드를, 없으면 기존 활성 세션을 대상으로 합니다. 조회/reset 때문에 세션을 만들거나 활성 포인터를 바꾸지 않으며, raw composite key를 해석하는 호환 경로는 없습니다. 다른 owner의 동일 thread는 별도 세션으로 남습니다.

고정·해제는 같은 세션의 본문 쓰기와 직렬화합니다. 고정하면 살아 있는 문맥의 만료를 해제하고, 해제하면 설정된 세션 TTL을 적용합니다. 이미 만료된 내용을 되살리지는 않습니다.

사용자가 `!세션 <번호>`로 명시적으로 불러온 `session_thread_bindings.binding_kind = 'explicit_load'` alias와 exact metadata는 같은 thread에서 `implicit_reply`보다 우선합니다. `!질문`과 이미지 질문은 Iris가 제공한 canonical `srcLogId`가 현재 `threadId`와 정확히 일치할 때만 `src_message`를 `[답장한 원문]`으로 인용합니다. 원문은 작성자와 무관하게 해당 질문의 참고 자료로 사용하며, 작성자의 세션이나 다른 대화 이력을 조회하지 않습니다. 인용은 기존 16,000자 제한과 생략 표시를 유지합니다. 스레드 이미지 선택은 기존 media 검증 경로를 따르며 type 27·71의 복합 이미지는 텍스트 인용만으로 활성화하지 않습니다. 사용 가능한 참조 이미지도 없고 원문이 누락되거나 ID가 불일치하면 질문한 사용자의 세션이 같은 방의 그 thread에 연결되어 있는지 확인합니다. 연결되어 있으면 원문을 인용하지 않고 그 세션의 대화만 이어서 답변합니다. 연결된 세션이 없으면 모델을 호출하지 않고 원문 확인 실패 안내를 outbox에 저장·전송하며, 안내에는 세션 turn이나 질문 사용량을 기록하지 않습니다. 세션 조회가 실패하면 세션이 없는 것으로 보지 않고 생성 실패 안내를 보냅니다. 두 결과는 `chat_bot_thread_reference_session_fallback_total`과 `chat_bot_thread_reference_refused_total`로 따로 세고 `thread_reference_unavailable` 로그의 `session_linked`로 구분합니다. 이 지표가 늘면 Iris가 원문을 전달하지 못한 이유부터 확인합니다. 일반톡에서 사용자가 실제 reply로 지정한 explicit reference grounding은 그대로 유지합니다.

참조 attachment가 없는 스레드 질문은 원문 누락 안내 전에 기존 관찰 이미지 경로를 확인합니다. 조회는 같은 방과 스레드의 이미지 및 기존 72시간 보존 기간에 한정하며, 이미지가 없으면 앞 문단과 같이 본인 세션을 확인해 답변하거나 안내합니다. 손상된 attachment나 불일치하는 원문 ID는 관찰 이미지로 대체하지 않습니다.

일반 채팅의 `!세션 <번호>`는 그 명령에 연결된 스레드에서만 선택한 세션을 이어갑니다. 이후 일반 채팅의 새 질문은 선택과 무관하게 독립 세션으로 시작합니다. `!세션 새로`도 해당 명령에 연결된 스레드에서 이어서 질문할 수 있습니다.

사용량 ledger, 임시 exact-reply outbox, 수렴한 session turn application, 지난 KST 날짜의 `image_quota_usage` 행의 보존 기간은 `AI_USAGE_RETENTION_DAYS`, 상태 조회의 전체 제한 시간은 `QUESTION_STATUS_LOOKUP_TIMEOUT`, 전송 전 staging과 전송 확인 후 확정의 DB 제한 시간은 `AI_USAGE_WRITE_TIMEOUT`이 소유합니다. 답변 전송 뒤 상태 DB에 대화 턴을 반영하는 예산은 `SESSION_APPEND_TIMEOUT`(기본 3s)입니다. 이 시간 예산들과 보존 기간의 기본값·양수 검증은 config가 소유하며, bot Service는 0 이하 값을 자체 기본값으로 바꾸지 않고 생성 시 거절합니다. 보존 기간은 durable inbox의 재시도·idempotency 범위를 덮도록 7일 이상이어야 합니다. 미해결 draw operation이 참조하는 quota 날짜의 집계는 자동 삭제하지 않습니다.

### SQLite 메시지 템플릿

봇은 `STATE_DB_PATH`와 같은 0700 디렉터리의 별도 파일 `templates.db`에서 한국어 안내 문구를 읽습니다. `MESSAGES_PATH`는 최초 `templates init`의 입력이며 기본값은 `configs/messages.ko.yml`입니다. 게시 이력은 템플릿 DB에 보관합니다. 상태 DB의 0013 이관은 요약 안내를 다시 대화로 집계하지 않도록 방과 안내 문구의 해시 및 만료 시각을 저장합니다. 프롬프트, 페르소나, 스킬과 답변 UI의 다국어 설정은 원래 파일에서 읽습니다.

- [설치와 편집](deploy/README.md#메시지-템플릿) 후 서버를 기동할 때 마지막 게시본을 검증하고 메모리에 고정합니다. 파일이 누락되거나 손상되면 기동을 거부합니다. 게시·롤백 반영에는 재기동이 필요합니다.
- 메시지는 같은 방의 변경, 전역 변경, 기본 문구 순으로 선택합니다. 답장 생성 중 SQL을 실행하지 않습니다. 값에 포함된 중괄호는 다시 해석하지 않습니다. 이미 준비한 답장은 원장에 저장한 본문과 요청 ID를 유지합니다.
- 기존 설정에서 선택 항목인 도움말 포함 현황판이나 요약 전송 보류 문구를 생략한 경우 기존의 간단한 현황판 또는 생성 실패 안내를 유지합니다. 동적 렌더링이 실패하면 로그에 문구 키와 오류만 남기고 해당 방의 `bot.errors.template_failed`를 사용합니다.

### SQLite 상태 DB

대화와 처리 원장의 정본은 `STATE_DB_PATH`가 가리키는 SQLite 파일입니다. 웹훅 inbox·nonce, 세션·thread binding, 답변 outbox·사용량 원장, 이미지 quota·draw 원장, 멘션 inbox, 감사·제재, 분석 관측, 사용자 설정이 모두 이 파일에 있습니다. 운영 경로는 컨테이너의 `/app/state/chatbotrs-state.db`(호스트 `/var/lib/chat-bot-rs/state/`)입니다. 드라이버는 SQLite를 함께 빌드하는 `rusqlite`이고, 연결과 단일 writer는 `shared-rs`의 `sqlitedb`가 소유합니다.

bot은 `<경로>.lock` 파일에 flock을 잡은 뒤 쓰기 연결 하나와 `query_only` 읽기 연결 풀을 엽니다. 모든 쓰기는 `BEGIN IMMEDIATE` transaction으로 직렬 실행됩니다. 설정은 WAL, `synchronous=FULL`, `foreign_keys=ON`, busy timeout 5초입니다. 상태 디렉터리는 소유자 전용이어야 하며, 그룹·기타 권한이 있으면 기동을 거절합니다. 다른 bot 프로세스는 같은 파일을 열 수 없으므로 writer 프로세스는 항상 하나이며 HA 구성은 지원하지 않습니다. 운영 명령 `resolve-webhook-inbox-dead`는 잠금 파일 없이 붙고, 쓰기는 SQLite 파일 잠금과 busy timeout으로 bot과 직렬화됩니다. 쓰기 처리량은 이 단일 연결이 상한입니다.

시각은 INTEGER 밀리초, KST 날짜는 TEXT로 저장합니다. 기동하면 schema migration(`sqlitedb_migrations` 원장)을 적용한 뒤 `chatbot_state_origin` 영수증을 확인합니다. 영수증이 `fresh` 또는 `imported`가 아니면 `state database has no origin receipt; writer cannot start`로 기동을 거절합니다. 상태 DB를 읽지 못했다고 빈 상태로 처리하지 않습니다. `/ready/runtime`의 의존성 필드는 `valkey`·`stateDB`·`iris`이며, `stateDB`는 영수증 조회 성공 여부입니다.

### 데이터베이스 배포

구 writer를 중지·차단한 뒤 상태 DB를 확인하고 새 writer를 기동합니다. 스키마는 bot이 기동할 때 `sqlitedb_migrations` 원장으로 적용하므로 별도 migration 단계가 없습니다. 선행 상태가 없는 새 호스트는 `--fresh-install`로 빈 상태 DB에 `fresh` 영수증을 기록합니다. 절차는 [SQLite 상태 DB 배포 계약](deploy/README.md#sqlite-상태-db)을 따릅니다. 운영 상태는 PostgreSQL에서 SQLite로 한 번 이관해 `imported` 영수증을 받았고, PostgreSQL은 퇴역했습니다.

### 이미지 생성의 durable 실행 경계 (migration 0045)

`draw_operations`는 canonical message별 실행 identity·owner·session·outbound target·quota 예약·claim token을 보존합니다. quota 예약과 operation 생성은 같은 상태 DB transaction이며, 같은 메시지의 재처리로 추가 차감하지 않습니다. quota 비활성·면제 사용자도 무과금 실행 영수증은 남깁니다. 새 prompt·이미지 원본 저장은 추가하지 않습니다.

provider 진입 전에 `provider_started`를 확정합니다. 그 이후 timeout·shutdown·crash 또는 claim 회수로 결과가 불명확하면 `outcome_unknown`과 inbox `manual_review`로 보존하며, 자동 재생성·재전송·환불하지 않습니다. provider가 확정적으로 이미지를 만들지 못한 결과는 `failed`이지만 기존 provider 시도 과금은 유지합니다. 요청을 provider에 보내기 전에 난 오류(차단기 열림, 잘못된 요청, 미지원, 지시문 오류)는 claim이 살아 있을 때 `provider_started`에서 `released`로 정산하고 환불합니다. 앞 시도를 보낸 뒤 재시도가 차단기에 막힌 경우는 provider가 요청을 받았을 수 있으므로 `outcome_unknown`입니다. provider 미진입을 영속 상태로 증명한 예약만 한 번 해제하고, 기존 inbox retry가 같은 canonical operation을 새 fence로 재예약할 수 있습니다.

lease가 지난 `reserved`의 `released`(charged면 환불)와 `provider_started`의 `outcome_unknown` 전이는 `crates/quota/src/ledger.rs`의 `expire_draws` 하나가 소유하며, inbox 회수(`quota::InboxDrawReconciler` 주입), 주기 정리, 같은 메시지 재예약이 모두 이 정본을 같은 transaction에서 호출합니다. 미해결 `outcome_unknown`은 자동 만료하지 않습니다. 확정 terminal operation도 `AI_USAGE_RETENTION_DAYS`가 지나고 같은 canonical inbox 행이 없어야 정리합니다. 결과 불명 상태를 임의로 삭제하거나 새 메시지로 재시도하면 별도 실행·과금이 될 수 있으므로 운영자가 증거를 확인해야 합니다.

현행 binary는 `draw_operations`가 있는 완료 스키마를 요구합니다. 운영 migration·배포는 별도 승인 절차이며, 구 binary 혼합 실행이나 구형 in-memory 실행 경로로의 fallback을 제공하지 않습니다. Iris 결과는 canonical `handoff_completed`만 완료로 취급하고 `queued`와 구분합니다. 진단 오류 본문이나 과거 `sent`·`delivered` 같은 별칭은 완료·안전 재발급의 증거가 아닙니다.

그림 편집 상태의 TTL은 24시간입니다. 마이그레이션 `0004_normalize_draw_image_context.sql`로 정규화된 상태 DB 테이블 `draw_image_blobs`(원본 바이너리 `image_data BLOB`)와 `draw_image_scopes`(FK `ON DELETE CASCADE`)에 이미지 본문·별칭·절대 만료 시각을 중복 없이 보관하고, 전역 및 사용자별 개수·바이트 상한을 같은 트랜잭션에서 검사합니다. 유료 이미지 생성의 과금·실행 결과는 별도 `draw_operations` 원장이 소유합니다.


Iris 웹훅(Webhook) 기반의 카카오톡 챗봇 애플리케이션입니다.

답변 생성과 세션 단위 대화 맥락 관리를 단일 Rust 봇 서비스가 담당하는 통합 챗봇 백엔드입니다.

### session thread binding 운영 (migrations 0030, 0032)

`0030_session_thread_bindings.sql`은 `session_thread_bindings` table과 자동 reply binding 기반을 추가합니다. `0032_session_binding_provenance.sql`은 기존 행을 삭제하지 않고 `implicit_reply`로 분류하고, 사용자가 `!세션`으로 불러온 alias만 `explicit_load`로 승격합니다. runtime resolution은 exact `(room_id, user_id, thread_id)` metadata를 우선하고, 같은 owner의 `explicit_load`와 `implicit_reply`를 그 다음으로 사용합니다.

* **Rollout:** 표준 경로는 `scripts/chatbotrs-redeploy.sh`입니다. `binding_kind`는 SQLite 상태 DB 스키마에 포함되며 bot이 기동할 때 적용됩니다.
* **Rollback:** 질문 root를 `room + user` 활성 포인터로 재사용하는 이전 binary는 독립 질문을 다시 합치므로 이 격리 계약을 보존하는 rollback 대상이 아닙니다. 0032 이전 binary도 현행 binding provenance 계약을 만족하지 않으므로 새 binary와 schema로 roll-forward합니다. 같은 owner의 `implicit_reply` 조회 자체는 현재도 스레드 연속성을 위해 유지합니다.
* **Roll-forward (schema repair):** 기존 원장을 삭제하거나 과거 SQL을 재생하지 않습니다. 검증된 백업을 복원하거나 별도 승인된 새 정방향 변경에서 현재 제약과 데이터를 함께 복구합니다.
* **Cap:** binding은 owner(`room_id` + `user_id`)당 최대 200개입니다. 자동 outbox 행은 `implicit_reply`로 남고, 같은 owner가 그 thread에서 후속 `!질문`을 보내면 해당 세션을 이어갑니다. 명시적 load는 같은 thread의 기존 implicit row를 사용자가 선택한 session의 `explicit_load`로 대체합니다. cap 도달 시 가장 오래된 binding을 축출하며, 소유 session 삭제 시 FK cascade로 capacity를 회수합니다.
* **계측:** binding 실패는 `chat_bot_session_thread_binding_failures_total{code}` counter로 관측하며 `code`는 `ptb01`·`ptb02`·`other`입니다. cap 축출은 별도 로그나 지표를 남기지 않습니다.
* **thread_id 불변:** `session_metadata.thread_id`는 생성 시점의 정본입니다. 상태 DB trigger `session_metadata_thread_immutable`이 이후의 `thread_id` UPDATE를 거절합니다(PostgreSQL 0051의 `guard_session_metadata_thread`를 이은 규칙). 구 binary가 UPDATE로 alias를 만들던 경로와 그 경로 전용 try-lock은 0051에서 퇴역했습니다.

---

## 시스템 아키텍처 및 처리 흐름 (Architecture)

```text
카카오톡 메시지 유입 -> Iris 웹훅 발송 (POST /webhook/iris) -> 챗봇 (Rust)
  ├─ HMAC 서명 검사 → 상태 DB nonce 예약 → 상태 DB inbox 수락 또는 중복 판정
  ├─ 사용자 입력 명령어 파싱 (예: !질문, !리셋, !관리자 등)
  ├─ SQLite 상태 DB에서 해당 대화의 세션 문맥 로드
  ├─ 내장 v3 보안 룰팩 검증(`chatbot_guard::promptguard`) -> 최종 프롬프트 빌드 -> 선택한 Vertex AI, Gemini API, Claude 또는 OpenAI로 직접 답변 생성
  └─ Iris /reply 엔드포인트 호출을 통한 답변 전달 -> 세션 최신화
```

### 핵심 컴포넌트 기술 스택

| 역할 분류 | 적용 기술 |
|---------|------|
| 답변 생성 (LLM) | Google Vertex AI·Gemini API(REST 직접 호출), Anthropic Claude Messages API 또는 OpenAI Responses |
| 세션·상태 저장소 | SQLite(`rusqlite`와 `sqlitedb`, 단일 writer) |
| 보안 가드레일 | 내장 promptguard v3(`crates/guard/src/promptguard`) + optional application rules-only overlay |
| JSON 엔진 | `serde_json` (`shared-rs` `jsonv`) |

> `CHAT_PROVIDER`로 답변 생성 서비스를 선택합니다. `crates/provider/src/ai`가 봇의 요청·응답·사용량·출처·오류 계약을 정하고, `iris-shared-llm`이 공급자별 프로토콜과 SSE 해석을 맡습니다. `crates/vertex-ai/src`와 `crates/claude/src`는 각 공급자의 HTTP API를 직접 호출하며, `crates/openai-compat/src`는 OpenAI Responses 전송과 이미지 생성·편집을 담당합니다.

---

## 빠른 시작 가이드 (Quick Start)

### 1. 로컬 환경 실행

```bash
# 환경 변수 설정 복사 및 수정
cp .env.example .env

# VALKEY_URL은 개발 전용 Valkey endpoint로, STATE_DB_PATH는 로컬 파일 경로로 수정
# 운영 static-secret mirror는 로컬 dependency provider가 아님

export STATE_DB_PATH="$PWD/.chatbotrs-state/chatbotrs-state.db"
install -d -m 0700 "$PWD/.chatbotrs-state"
CHATBOTRS_LOAD_DOTENV=true cargo run --locked -p chat-bot --bin chat-bot -- --fresh-install
cargo run --locked -p chat-bot --bin chat-bot -- templates init
cargo run --locked -p chat-bot --bin chat-bot -- templates status
cargo run --locked -p chat-bot --bin chat-bot -- templates check

# 챗봇 서버 실행
CHATBOTRS_LOAD_DOTENV=true cargo run --locked -p chat-bot --bin chat-bot
```

### 2. 운영 Quadlet 배포 구성

운영 host는 rootful Podman과 Quadlet을 사용합니다. `sudo scripts/chatbotrs-redeploy.sh`가 `deploy/quadlet/chat-bot-rs/` 정의를 dry-run한 뒤 `/etc/containers/systemd/chat-bot-rs/`에 설치합니다. bot은 호스트 `/var/lib/chat-bot-rs/state`를 `/app/state`에 마운트한 SQLite 상태 DB를 쓰고 중앙 TLS Valkey에 연결합니다. 호스트 값과 이미지 ID는 `/var/lib/chat-bot-rs/quadlet.env`, 보간 값은 `bot-interpolated.env`에 두며 두 파일은 0600입니다. `common.env`를 컨테이너에 전달하지 않습니다. 기존 writer를 멈출 때와 첫 설치 전 모두 writer를 mask합니다. 상태 초기화 결과가 불명이면 mask를 유지합니다. `quadlet.env`가 손상됐을 때 삭제하여 새 설치로 처리하지 않습니다. 후보 사전 검사는 후보 env를 사용하며, 현재 env는 기존 writer 정지 후에만 교체합니다. 정지 전 거절 및 설치 복구 절차는 [배포 계약](deploy/README.md)을 따릅니다.

기동과 정기 점검은 모두 `/app/healthcheck --container https://127.0.0.1:31001/health`를 실행합니다. PID 1의 봇이 매번 CA 파일을 읽고 새 HTTP/3 연결로 확인합니다. 외부 Iris와 저장소 상태를 포함하는 `/ready`는 별도로 확인합니다. 수동으로 독립 점검할 때는 `--container`를 생략합니다. 이전 이미지로 복구할 때는 짝이 맞는 Quadlet도 함께 복원합니다.

### 3. chatbotrs 전용 재배포 스크립트 실행

```bash
# 아래 명령은 control/runtime host의 운영 static env를 사용하며 별도 승인이 필요
./scripts/chatbotrs-redeploy.sh              # 빌드 + 재배포 + 헬스체크 수행
./scripts/chatbotrs-redeploy.sh --no-build   # 빌드 제외 후 재시작만 수행
./scripts/chatbotrs-redeploy.sh --follow-logs # 로그 모니터링 연계
```

---

## 상세 설정 가이드 (Configuration)

워커 정책은 `STACK_WORKER_PROFILE_FILE`의 strict 프로필이 소유하며, 그 밖의 동작 설정은 환경 변수로 통제합니다. 세부 스펙은 `.env.example` 파일을 참조하시기 바랍니다.

* **민감 키 관리:** `*_FILE` 접미사를 지원하여 파일 경로에서 직접 키를 주입할 수 있습니다(예: `OPENAI_API_KEY_FILE`). OpenAI 키는 `CHAT_PROVIDER=openai`이거나 draw 활성 + `IMAGE_PROVIDER=openai`일 때만 요구합니다.
* **숫자·불리언·duration 값:** 정수, 실수, 불리언, duration 환경 변수는 strict하게 읽습니다. 비어 있으면 기본값을 쓰고, 파싱할 수 없는 값(예: `SESSION_TTL=30sec`, `METRICS_ENABLED=maybe`)은 기본값으로 대체하지 않고 키 이름을 담은 설정 오류로 기동을 거절합니다. `AI_BREAKER_*` 계수의 음수·uint32 초과 값도 같은 방식으로 거절합니다.
* **모델·이미지 backend:** `CHAT_PROVIDER=vertex`는 `GOOGLE_APPLICATION_CREDENTIALS`로 지정한 명시적 서비스 계정 또는 `authorized_user` JSON 파일(권한 0400·0440·0600·0640, 심볼릭 링크 불가)만 읽어 `google-cloud-auth` SDK로 토큰을 발급·캐싱·갱신해 Vertex AI REST API를 직접 호출합니다(ADC 자동 탐색과 gcloud 기본 경로·GCE/GKE 메타데이터 폴백은 사용하지 않음). Vertex 구성은 `CHAT_MODEL=gemini-4-neon`, `GOOGLE_CLOUD_LOCATION=global`입니다. Google Search와 구조화 답변은 단일 생성 요청에서 처리합니다. `VERTEX_THINKING_LEVEL=low|medium|high`로 추론 수준을 설정하며 기본값은 `low`입니다. 생각 본문은 노출하지 않습니다. `VERTEX_SERVICE_TIER=standard|priority`(기본 `standard`)는 Vertex 요청의 처리 등급입니다. `priority`는 모든 Vertex 요청에 Priority PayGo 헤더 `X-Vertex-AI-LLM-Shared-Request-Type: priority`를 붙입니다. 실제 처리 등급은 응답의 `usageMetadata.trafficType`이 정하며, 공급자 여유 용량이 없으면 Standard로 처리·과금됩니다. 응답 등급은 analytics `billing.service_tier`와 `generation_succeeded` 로그의 `service_tier`(`standard`·`priority`·`flex`·`offpeak`·`provisioned`)에 남습니다. Gemini 4 `priority` 관측은 Standard 단가의 1.8배로 계산하고, 그 밖의 Standard가 아닌 등급은 `unpriced-tier`로 둡니다. 2026-11-26 같은 프로젝트 실측에서 priority 헤더를 붙인 요청은 `gemini-4-argon` 10건과 `gemini-4-carbon` 2건이 모두 `ON_DEMAND`였고, `gemini-4-neon`은 5건 중 1건만 `ON_DEMAND_PRIORITY`였습니다. Vertex·Gemini API 요청은 temperature를 보내지 않고 모델 기본값을 씁니다. 일반 답변의 provider·model 자동 fallback은 없습니다. Gemini 3.x와 Gemini 4(`gemini-4-argon`·`gemini-4-carbon`·`gemini-4-neon`) session은 실제 유지 품질을 위해 272,000 tokens을 의도적인 compaction 기준으로 사용합니다. 이 값은 Gemini 4의 공급자 최대 context를 뜻하지 않습니다. 그림 기능은 일반 답변 provider와 독립된 `IMAGE_PROVIDER=gemini|vertex|openai`(기본 `gemini`)로 선택하며, 일일 할당량(`IMAGE_QUOTA_DAILY`, `draw_operations` 원장)과 24시간 편집 상태는 모든 provider에서 동일하게 유지합니다. 기본 `gemini`(Gemini API `GEMINI_API_KEY[_FILE]`)와 `vertex`(Vertex AI `locations/global` + `GOOGLE_APPLICATION_CREDENTIALS`)는 `IMAGE_GENERATION_MODEL`(기본 `gemini-nano-banana-3`)로 `generateContent` 단일 요청을 보내며, 새 이미지 생성에는 모델 내장 Google 웹·이미지 검색 grounding(`googleSearch.searchTypes`)을 사용하고 편집은 `IMAGE_EDIT_MODEL`(기본 생성 모델과 동일)로 입력 이미지와 편집 지시를 전달합니다. 해상도는 `IMAGE_GENERATION_SIZE`(기본 `2K`, `1K|2K|4K|8K` 또는 custom `WxH`), 비율은 `IMAGE_GENERATION_ASPECT_RATIO`(기본 미지정으로 프롬프트·원본 비율 자동), 추론 수준은 `IMAGE_GENERATION_THINKING_LEVEL`(`minimal|medium|high`, 기본 `medium`)으로 설정합니다. `gemini-nano-banana-3` 관측은 2026-12-08 UTC부터 Standard 단가(입력 $1.50, 텍스트·thinking 출력 $7.50, 이미지 출력 $30.00 / 1M tokens)로 계산하며 검색 grounding이 실행되면 비용 미완료로 표시합니다. `IMAGE_PROVIDER=openai`는 기존 OpenAI 직접 API 경로를 유지해 새 이미지 생성은 `IMAGE_GENERATION_MODEL`(기본 `gpt-5.6-terra`)의 Responses `image_generation` tool과 필수 사전 web search grounding(호출당 1회 제한, 미실행 시 생성 전 실패)을 쓰고, 편집은 `IMAGE_EDIT_MODEL`(기본 `gpt-image-2`)의 `/v1/images/edits` SSE를 단 한 번 호출합니다. 유효 값이 하나뿐이던 `IMAGE_GENERATION_BACKEND`와 `IMAGE_GENERATION_GROUNDING`은 퇴역해 읽지 않습니다. `CHAT_PROVIDER=openai`의 기본 모델은 `gpt-5.6-terra`이며 `gpt-5.6*` session context window는 257,000 tokens입니다.
* **Claude 직접 연동:** `CHAT_PROVIDER=anthropic`은 OpenAI 호환 계층 없이 `crates/claude/src`로 `api.anthropic.com` Messages API를 직접 호출합니다. `ANTHROPIC_API_KEY` 또는 `ANTHROPIC_API_KEY_FILE`과 `CHAT_MODEL`이 필수이며 기본 모델은 없습니다. workspace에 묶이지 않은 키는 `ANTHROPIC_WORKSPACE_ID`(`anthropic-workspace-id` 헤더)가 필요합니다. 별도 `ANTHROPIC_*` env·로컬 profile 자동 인식은 끄고 이 설정 키만 씁니다. `ANTHROPIC_EFFORT=low|medium|high|xhigh|max`가 답변 effort이고 빈 값은 모델 기본값이며, 요청별 effort(memoryv2 patch의 `low` 등)가 우선합니다. thinking·temperature는 보내지 않고 생각 본문은 버립니다. 생성 요청은 스트리밍으로 받아 thinking 포함 64,000 tokens 상한과 호출자 deadline을 적용하므로 128KiB artifact 답변도 잘리지 않습니다. 구조화 답변은 `output_config.format` JSON schema이며, Claude가 거절하는 `maxItems`·`maxLength`·`minimum` 등은 요청 변환기가 description으로 옮기고 응답 검증·artifact·memoryv2 patch 검증이 계속 강제합니다. `WEB_SEARCH_MODE=native`는 같은 요청의 서버 측 `web_search_20260209`, token preflight는 `count_tokens`를 씁니다. 이미지 질문은 base64 image block으로 보내고 YouTube 영상 입력은 지원하지 않습니다. 일반 생성은 공통 재시도 정책을 따릅니다. `refusal`·`max_tokens` 등 `end_turn`이 아닌 종료는 해당 요청의 실패이고 다른 모델로 fallback하지 않습니다. 서버 측 검색 반복이 상한에 닿아 오는 `pause_turn`은 실패가 아니라 Messages API 계약대로 멈춘 응답을 붙여 같은 turn을 이어 받으며(최대 5회, 본문·검색·사용량은 합산), 상한을 넘으면 실패입니다. 공급자 오류는 HTTP status·오류 type·request_id만 남깁니다. `claude-*` session은 공급자가 1M을 지원해도 300,000 tokens로 고정해 압축하며 `AI_MODEL_CONTEXT_WINDOWS`의 Claude override는 기동 시 거절합니다. 실호출 검증은 `bash scripts/ci/manual-smokes.sh claude-live`와 `CHAT_PROVIDER=anthropic bash scripts/ci/manual-smokes.sh web-search-quality`입니다. 이미지 생성·편집은 일반 답변 공급자와 별개로 `IMAGE_PROVIDER`가 정합니다.
* **Gemini API 직접 연동:** `CHAT_PROVIDER=gemini`는 OpenAI 호환 endpoint 없이 Vertex와 같은 요청·응답 경로(`crates/vertex-ai/src`)로 Gemini API(`generativelanguage.googleapis.com`, `v1beta`)를 호출합니다. Gemini API는 `v1`에서 암묵적 캐시가 적중하지 않고 Vertex는 `v1`을 유지합니다. `GEMINI_API_KEY` 또는 `GEMINI_API_KEY_FILE`과 `CHAT_MODEL`이 필수이고 기본 모델은 없으며, `GEMINI_THINKING_LEVEL=low|medium|high`(기본 `low`)를 씁니다. 공식 endpoint는 코드에 고정되어 환경 변수로 바뀌지 않으므로 키가 다른 호스트로 가지 않습니다. Vertex와 차이는 인증(API 키 대 ADC·service account), region·데이터 위치 지정과 Vertex 요금표·quota가 없다는 점, 그리고 token preflight입니다. Gemini API `countTokens`는 systemInstruction·tools·generationConfig를 받지 않아 system 지시문을 맨 앞 user content로 세고 google_search tool·응답 스키마는 세지 않습니다. 운영 요청 기준 실측 오차는 약 840 tokens(Vertex `CountTokens`도 같은 이유로 약 620 tokens 적게 셈)이며 300k 이상 압축 기준에는 영향이 미미합니다. Google Search grounding, JSON schema, 이미지, 전체 YouTube 영상 입력은 Vertex와 같습니다. analytics provider는 `gemini_api`입니다. `gemini-4-argon` 비용은 Gemini API·Vertex global 공통 Standard 단가(입력 $2, 캐시 $0.1, thinking 포함 출력 $10 / 1M tokens, 2026-12-01 UTC부터 각각 두 배)로 계산하며 검색 grounding 요금은 월 무료 할당 때문에 요청 단위로 계산하지 않아 비용 미완료로 표시합니다. `gemini-4-carbon`은 Gemini API에서 같은 단가로 계산하고, Vertex 가격표에는 아직 없어(2026-11-11 확인) Vertex 관측은 `unpriced`로 둡니다. `gemini-4-neon`은 2026-11-18 UTC부터 Gemini API·Vertex global 공통 Standard 단가(입력 $3, 캐시 $0.15, thinking 포함 출력 $15 / 1M tokens)로 계산합니다. **검색 관측:** Gemini API는 최종 답에 grounding 근거가 붙지 않으면 검색을 실행했어도 `groundingMetadata`를 통째로 생략합니다. 그래서 검색 tool을 붙일 때 `toolConfig.includeServerSideToolInvocations=true`를 보내 응답 part의 `GOOGLE_SEARCH_WEB`·`GOOGLE_SEARCH_IMAGE` toolCall 검색어로 검색 실행을 세고(grounding 검색어 수와 큰 쪽), 출처는 grounding이 있을 때만 씁니다. 이 옵션은 Vertex가 지원하지 않아 Gemini API에만 보냅니다(2026-10-15 품질 E2E 10문항 계약 실패: 수정 전 5~9건, 수정 후 0건). 실호출 검증은 `bash scripts/ci/manual-smokes.sh gemini-live`와 `vertex-live`입니다.
* **생성 호출 단일 경로:** 모든 대화 provider는 `Complete` 하나만 제공하고 내부에서 스트림으로 받습니다. 봇은 부분 응답을 보내지 않으므로 별도 스트림 interface나 첫 token callback이 없고, `!질문` 진행 안내는 타이머로 보냅니다. 대화 생성은 연결 수립 실패 또는 408·429·500·502·503·504 응답을 받은 경우에만 전체 기한 안에서 다시 시도합니다. 60초를 넘는 `Retry-After`는 재전송을 중지합니다. 헤더 대기 기한 초과, 전송 뒤 연결 종료나 정상 헤더를 받은 뒤의 실패는 재전송하지 않습니다. `AI_MAX_ATTEMPTS`는 첫 시도를 포함해 기본 3회이며 1~5회로 설정할 수 있습니다. `AI_HEDGE_AFTER` 기본값은 `0s`입니다. 명시적으로 켜면 응답 헤더가 도착하기 전에만 시도 상한 안에서 보조 요청을 한 번 시작합니다. 이때 중복 과금이 생길 수 있습니다. 두 요청 중 하나라도 전송 결과가 불명확하면 추가 호출을 막고, 두 요청 모두 재시도 가능하면 각 `Retry-After`가 모두 지난 뒤 다시 시도합니다. 이미지 생성과 편집은 한 번만 시도합니다. OpenAI 오류 응답은 정제된 code·type·param·request ID만 남깁니다. 오류 본문의 상한은 OpenAI 64KiB(이미지 편집은 4KiB), 그 밖의 공급자 1MiB이며, 상한을 넘은 본문의 상세 정보는 남기지 않습니다. 이미지 생성 스트림의 비200 응답과 OpenAI 입력 토큰 집계(`/responses/input_tokens`)의 비2xx 응답도 같게 정제합니다. 모든 공급자의 오류 본문 읽기는 5초로 제한하며, 5초를 넘기면 본문의 상세 정보 없이 HTTP status와 응답 헤더로만 오류를 만듭니다. 직접 API client에는 전체 timeout이 없고, 호출마다 재시도와 SSE 본문 수신까지 포함한 기한을 둡니다. 텍스트 답변은 `AI_STREAM_TIMEOUT`, 이미지 질문은 `IMAGE_VISION_TIMEOUT`을 씁니다. session memory patch는 `AI_TIMEOUT`을 쓰되 worker profile의 `compaction` `attempt_timeout`에서 정한 작업 기한을 넘지 않습니다. `!요약` 생성은 환경 변수가 아니라 worker profile의 `summary` `attempt_timeout`을 따르며, 작업 시작부터 이 값에서 마무리 시간 30초를 뺀 시점까지입니다. 30초를 뺀 값이 `attempt_timeout`의 절반보다 짧으면 절반을 씁니다. 이미지 조사는 `IMAGE_GENERATION_GROUNDING_TIMEOUT`을 쓰되 그림 작업 기한을 넘지 않고, 이미지 생성과 편집은 그림 작업 기한에서 계산한 공급자 기한을 씁니다. 응답 헤더 대기는 시도마다 `AI_RESPONSE_HEADER_TIMEOUT`으로 제한합니다. 다만 이미지 조사는 `IMAGE_GENERATION_GROUNDING_RESPONSE_HEADER_TIMEOUT`을 쓰고, Gemini·Vertex 이미지 요청과 OpenAI 이미지 편집은 호출 기한까지 기다립니다. Vertex·Gemini API·Claude도 공통 정책을 적용합니다. 토큰 집계에서는 병행 호출을 끕니다. `disable_retries`가 설정된 생성 요청은 단발로 처리합니다. 영상 agentic 거절 시 생성 엔진이 static 요청으로 한 번 다시 생성하는 예외는 아래 YouTube 영상 질문 항목에 있습니다. **promise-only 교정:** 답변 본문이 미래 행동 약속뿐이면 교정 지시를 덧붙여 생성을 정확히 1회 더 호출하고, 교정 결과도 약속뿐이면 실패로 끝냅니다. web search를 허용한 요청과 영상 입력 요청은 교정 호출 없이 실패로 끝냅니다. 교정 호출의 사용량은 첫 호출과 필드별로 합산해 staged usage·일일 사용량·session turn에 기록하며, 공급자가 입력 토큰을 보고하지 않으면 실제로 마지막에 보낸 교정 요청으로 셉니다.
* **Structured output 단일 경로:** 질문 답변(`!질문`, 이미지 질문)과 memoryv2 patch는 JSON schema structured output 한 경로만 씁니다. chat generator가 strict(`json_schema`) 구조화 출력을 지원하지 않으면 기동을 거절하며, 구조화 출력을 끄고 계속하는 경로는 없습니다. `RESPONSE_SCHEMA_DIR`·`UI_LABELS_PATH`·`RESPONSE_RENDERER_PATH`는 항상 필수이고, 이를 끄던 `PROMPTS_STRUCTURED_OUTPUTS`는 퇴역했습니다.
* **환경 변수 파일 수동 로드:** 로컬 개발 환경에서 `.env` 파일을 읽으려면 `CHATBOTRS_LOAD_DOTENV=true`를 반드시 명시적으로 전달해야 합니다.
* **Toss 주식 카드:** `TOSSINVEST_ENABLED=true`일 때 `TOSSINVEST_CLIENT_ID`와 `TOSSINVEST_CLIENT_SECRET` 또는 각각의 `*_FILE`을 모두 설정합니다. 운영 파일은 `/run/chatbotrs/secrets`의 read-only mount를 사용하고, 현재 실행 호스트의 공인 egress IPv4를 Toss WTS 허용 목록에 먼저 등록해야 합니다. 로컬 `toss.env`는 추적하지 않으며 `Client Id` 같은 표시명이 아니라 위 canonical 환경 변수 이름을 사용합니다.
* **스킬 확장:** `SKILLS_DIR`(기본값 `configs/skills`) 아래의 검증된 `SKILL.md`를 시작 시 로드해 모든 `!질문`에 선택 적용합니다. 사용자용 스킬 선택 명령은 없으며, 자산 형식과 실행 경계는 [`docs/current/SKILLS.md`](docs/current/SKILLS.md)를 참조하십시오.
* **운영 환경 설정:** 운영 secret의 위치와 권한은 별도 배포 절차와 host manifest가 소유합니다. Quadlet unit은 bot 전용 `bot.env`와 helper가 `common.env`에서 렌더링한 `bot-interpolated.env`만 bot에 넘기고, 공통 설정 전체를 bot에 전달하지 않습니다. H3·health·metrics, logging·HTTP·session·guard, image quota, 공급자별 API 키 참조 등 필요한 runtime 설정만 선택 전달하며 `common.env`의 다른 비밀번호와 legacy Gemini key는 제외합니다. 재배포 helper는 `CHATBOTRS_CHAT_PROVIDER`·`CHATBOTRS_CHAT_MODEL`을 한 쌍으로 받아 `CHAT_PROVIDER`·`CHAT_MODEL`을 설정하며 소스 기본값은 `vertex`·`gemini-4-neon`입니다. `VERTEX_SERVICE_TIER`도 `common.env`에서 받아 전달하며 기본값은 `standard`입니다. **현재 hololive-seoul 운영값(2026-11-27 적용)은 `vertex`·`gemini-4-neon`이며**, `VERTEX_SERVICE_TIER=standard`, `VERTEX_THINKING_LEVEL=low`, `GOOGLE_CLOUD_LOCATION=global`과 `/run/chatbotrs/vertex/adc.json` service account로 Vertex를 호출합니다. 새 GCP 프로젝트는 Vertex AI 서비스 에이전트(`gcp-sa-aiplatform`, `roles/aiplatform.serviceAgent`)가 없으면 YouTube 영상 입력만 `500 INTERNAL`로 실패하므로 먼저 `gcloud beta services identity create --service=aiplatform.googleapis.com`으로 만듭니다. Gemini API 설정(`GEMINI_*`)은 되돌림용으로 남아 있습니다. 실제 적용값은 정적 파일의 기본값이 아니라 실행 컨테이너 환경으로 확인합니다. `WEB_SEARCH_MODE`의 기본값은 `native`입니다. `GOOGLE_CLOUD_LOCATION=global`은 고정합니다. 기존 `CHAT_*` env 값은 이 구성을 덮어쓰지 않습니다. 인증서와 ADC는 container에 read-only로 mount하며 Gemini API 대화 인증에는 ADC를 사용하지 않습니다. `.runlogs/*`는 진단용 보조 출력이므로 설정 소유자로 사용하지 마십시오.
* **Iris client 설정:** `iris-client`는 `IRIS_*` env를 읽지 않으므로 bot config가 `IRIS_BASE_URL`·`IRIS_BOT_TOKEN`·`IRIS_TRANSPORT`·`IRIS_H3_CA_FILE`·`IRIS_H3_SERVER_NAME`·`IRIS_HTTP_TIMEOUT_SECONDS`·`IRIS_WEBHOOK_TOKEN`을 읽어 클라이언트 옵션으로 넘깁니다. `IRIS_TRANSPORT`는 `h3`(기본)와 `http1`만 허용하고 그 밖의 값은 기동 검증에서 거절합니다. `http1`은 loopback `GET /health`·`/ready` 진단 전용이고 h3는 `https` base URL과 Iris CA 파일이 필수입니다. H3 dial guard는 기동 시 base URL host를 해석하지 못하면 기동을 거절합니다. readiness는 `http1` 진단 클라이언트를 발송 가능 상태로 표시하지 않습니다. H3의 Iris 확인은 `/ready`를 한 번만 호출하고 다음 readiness 갱신에서 다시 확인합니다. 갱신 주기 확인은 성공에서 실패로 바뀔 때 실패 원인을 `iris_ready_probe_failed`로 한 번 남기고, 회복하면 실패한 확인 횟수를 담은 `iris_ready_probe_recovered`를 남깁니다(관리 채팅의 수동 상태 조회는 매 실패를 남깁니다). inbound listener는 HTTP/3 하나이며 webhook은 handler의 HMAC 검증이 보호합니다.
* **Iris 기동 epoch 인증:** Rust `iris-client`는 보호 호출 전 같은 H3/TLS 대상의 공개 `GET /auth/epoch`를 조회·검증·캐시합니다. bootstrap이 실패하면 보호 요청을 보내지 않고 구형 인증으로 대체하지 않습니다. `401`과 검증된 `AUTH_EPOCH_MISMATCH`가 함께 온 경우만 원래 deadline·본문·`ClientRequestID`를 유지해 논리 호출당 최대 한 번 epoch를 갱신하고 재서명합니다. 일반 401·5xx·전송 오류는 이 인증 복구 경로로 재시도하지 않으며 앱의 기존 재시도·결과 불명·webhook v3·inbox 계약은 그대로입니다. 새 Iris와 소비자를 같은 배포 창에서 교체하고 롤백도 인증 호환 조합으로 수행해야 합니다. 운영 빌드와 배포에는 루트 `Cargo.toml`이 `iris-client-rs` Git 저장소의 커밋(`rev`)으로 고정하고 `Cargo.lock`에도 같은 커밋으로 기록된 SDK를 사용합니다.
* **Secret 입력:** 같은 키의 평문 값과 `<KEY>_FILE`을 함께 설정하면 어느 쪽도 고르지 않고 기동을 거절합니다.
* **로그 식별자:** `logging`은 `room`·`thread_id`·`session_thread_id`를 privacy 키로 받아 값을 가립니다. `user_id`는 상관관계를 위해 원문 대신 `chatbot_platform::digest::log_ref` 해시(SHA-256 앞 8바이트 hex)로 남깁니다.
* **로그 값 경계:** aggregate 원문 대신 같은 키 아래 최소 scalar/group·개수를 투영합니다. 미지원 객체·LogValuer 해소 실패·8단계 초과 group은 공통 sink에서 고정 사유로 차단합니다. PrivacyKeys와 error 정제를 유지하며, 무표식 문자열 비밀의 완전 탐지는 보장하지 않습니다.
* **출력 미완료:** strict JSON/schema 검사 후의 표시 필드도 보안 decode가 미완료이면 발송·outbox·artifact/session 저장을 거부합니다. rule hit가 없다는 이유로 `decode_incomplete`를 허용하지 않습니다. Responses의 terminal refusal은 empty/refusal sentinel 모두와 일치하며, 선행 delta는 반환하지 않고 breaker 실패 집계에서도 제외합니다.
* **인바운드/아웃바운드 토큰 분리:** 안전한 호출 제어를 위해 `IRIS_WEBHOOK_TOKEN`(인바운드 웹훅 검증용)과 `IRIS_BOT_TOKEN`(아웃바운드 `/reply` 서명용)은 별도의 값으로 분리해 관리하십시오. `IRIS_BOT_TOKEN`은 `iris-client`의 bot-control 서명에만 넘깁니다. `iris-client`는 Iris `/config*`(Inbound 역할) API를 제공하지 않으므로 이 토큰이 그 서명에 쓰이지 않습니다.
* **미디어·장문 CDN 다운로드 방어:** `chatbot-media`의 `download`와 `longtext/download`는 `PublicDnsResolver`(`reqwest::dns::Resolve`)로 해석된 모든 주소의 사설·루프백·링크로컬·CGNAT·예약 IP 및 빈 응답을 연결 전 fail-closed로 차단하고, `VerifiedUrl` 타입 경계·`https_only(true)`·TLS 1.2+·5초 연결 제한·본문 수신 전 `Content-Length` 상한 검사를 강제합니다.
* **Webhook HMAC 필수 계약:** Iris webhook은 항상 HMAC 서명을 요구합니다.
* **H3 본문 수신 예산:** webhook은 기존 `HTTP_READ_TIMEOUT`을 총 본문 수신 제한으로도 사용합니다. FIN을 보류하거나 조금씩 보내도 예산은 연장되지 않으며, 본문 완료 뒤 응답 쓰기·요청 context의 수명은 제한하지 않습니다.
* **발송 형식:** thread 이미지는 항상 Iris graft 경로로 thread를 보존해 보내고, 새 Markdown 답변은 오픈채팅이면 RichText, 그 밖의 방이면 평문으로 발송하며, 질문 답변은 structured output만 씁니다. 구형 저장 답변은 기존 평문 형식을 유지합니다.
* **Durable webhook admission:** 정상 운영 경로의 `POST /webhook/iris`는 `X-Iris-Message-Id` 기반 row를 SQLite 상태 DB `iris_webhook_inbox`에 commit한 뒤에만 `200 OK`를 반환합니다. commit 실패 시 `503`을 반환하여 Iris outbox retry를 유지하고, 미완료 row는 재기동 후 다시 claim합니다. 동일한 room/thread 안에서 user·execution lane별 durable ordering key로 순차 처리합니다. 전환은 [inbox runbook](docs/current/runbooks/webhook-inbox.md)의 `0041` drain·종단 receipt 이관 절차를 따릅니다. inbox payload는 HMAC 검증을 통과한 Iris 원본 webhook 본문이며 claim 때 `iris-client` webhook 디코더로 복원합니다. 복원하지 못한 행은 재시도 없이 수동 검토로 보냅니다. claim 문 뒤의 오류나 후속 단계(trace 조회·수동 검토 전이) 실패 시 runtime에 넘기는 항목만 processing으로 남기고 나머지는 같은 claim token으로 즉시 pending에 반납합니다. 종단·수동 검토 보존(worker profile `webhook_inbox.terminal_retention_ms`)은 Iris admission 보존 168시간(`iris_client::REPLY_ADMISSION_RETENTION`)보다 길어야 하며 같거나 짧으면 기동을 거절합니다.
* **Worker profile 계약:** `chat-bot`은 `STACK_WORKER_PROFILE_FILE`의 service-local Stack Worker Contract v1 파일을 strict하게 검증한 뒤 실제 SQLite/memory worker를 생성합니다. 파일이 없거나 identity/settings가 맞지 않으면 listener와 worker를 시작하기 전에 실패하며, `/diagnostics/workers`와 `iris_stack_worker_*`가 실제 runtime 상태를 노출합니다.

  draw의 활성화 정본은 `workers.draw.executor.enabled`입니다. 비활성 draw는 executor·admission·memory queue를 만들지 않고 진단에 disabled·depth 0을 보고합니다. 나머지 네 워커의 `enabled=false`는 기동 전에 거부합니다. 비활성이어도 프로필의 필수 settings·shape 검증은 유지합니다. 기존 `IMAGE_GENERATION_ENABLED`는 읽지 않으므로 이 값으로 이미지를 껐던 구성은 배포 전에 draw 프로필을 명시적으로 바꿔야 합니다.

  처리 lease는 inbox 대기·handler 이후 자식 command/draw/summary 대기·실행과 예약된 finalizer 정산까지 포함한 상한보다 길어야 합니다. 각 finalizer는 뒤따르는 inbox DB 정산도 포함합니다. 기존 24분 fixture는 이 전체 상한을 만족하지 않아 32분으로 변경했습니다. 운영 profile도 `--check-worker-profile`로 검증한 값으로 명시적으로 준비해야 하며, 검증 실패 시 기존 값으로 자동 대체하지 않습니다.

* **Prompt guard v3:** baseline policy와 한/영/일 rule은 `crates/guard/src/promptguard/rulepacks/`에서 바이너리에 embedded됩니다. `GUARD_RULEPACKS_DIR`은 비워 두는 것이 기본이며, 지정할 경우 policy가 없는 v3 `kind: rules` overlay만 허용됩니다. 규칙의 정규식은 Rust `regex` 문법을 그대로 따르므로 `\s`·`\w`·`\d`·`\b`는 Unicode 기준이며, 내장 규칙은 필요한 ASCII 범위를 직접 적습니다. 시작 로그의 `prompt_guard_policy_loaded.policy_digest`로 최종 유효 policy를 확인할 수 있습니다. 다른 rulepack version과 이전 guard API/config는 지원하지 않습니다.
* **Persistent enforcement:** session patch처럼 저장 또는 재사용되는 데이터는 `EnforcementPersistent`로 검사합니다. `Review`, `Block`, oversize 또는 guard unavailable이면 해당 쓰기/재사용을 fail closed로 중단합니다.
* **web search:** `WEB_SEARCH_MODE`는 `native`(기본값)와 `disabled`를 지원합니다. Vertex의 `native`는 같은 요청에 `GoogleSearch` tool과 기존 bot JSON schema를 전달해 검색·답변을 한 stream에서 처리합니다. OpenAI Responses의 `native`도 단일 completion 내 `web_search` 경로를 사용합니다. Native 요청은 SDK 재시도나 검색 없는 두 번째 답변을 만들지 않으며, provider 오류·불완전한 종료·timeout은 해당 답변 요청의 실패입니다. 검색 결과와 사용자 입력은 untrusted data로 취급합니다. 상세 계약은 [`docs/native-web-search.md`](docs/native-web-search.md)를 참조하십시오.
* **YouTube 영상 질문:** 현재 `!질문`에 포함된 지원 YouTube 링크는 Vertex에 실제 영상 입력으로 전달합니다. 영상별 static 토큰 집계로 길이를 추정해 5분 이상 영상은 모델 목록 없이 먼저 모델이 필요한 구간을 골라 보는 agentic 처리(Vertex는 해당 요청만 `v1beta1`)로, 5분 미만은 기본 static 처리로 보냅니다. agentic을 지원하지 않는 모델은 생성 요청을 출력 전에 `400 INVALID_ARGUMENT`(`Agentic video processing is not enabled`)로 거절하므로, 이때만 모든 영상을 static·프레임 상한으로 바꾸고 입력 예산을 다시 맞춘 뒤 같은 질문을 한 번 더 생성합니다(`video_agentic_rejected_switched_to_static`). 영상이 하나이고 질문에 `1:20:00~1:35:00` 같은 구간이 정확히 하나 있으면 그 구간만 static으로 보냅니다. 모든 영상이 static이면 총 추정 길이로 5,400프레임을 목표로 추출 빈도를 처음 집계 전부터 낮춥니다. 전체 입력을 토큰 사전 계산에 포함하고, 입력 허용 한도를 넘으면 agentic 영상을 static으로 바꾼 뒤(Vertex는 agentic 영상도 static 전체 크기로 집계) 프레임 상한과 최저 0.1fps의 입력 한도 맞춤을 적용합니다(`docs/native-web-search.md`). 정상 종료와 처리 방식별 영상 처리 증거가 확인된 URL만 웹 출처와 별도의 `입력 영상`으로 표시합니다. 실패 안내는 재질문과 선택적인 구간 지정 예시를 문단으로 나눠 보여 줍니다. 질문에 적힌 구간 밖의 임의 자르기·검색 결과로 영상 대체는 없고, 위 agentic 거절 외의 자동 재호출도 없습니다. 파일 답변도 파일과 함께 요약·출처 문구를 전달하고 두 전송을 확인한 뒤 완료합니다.
* **Gemini 4 입력 예산:** `gemini-4-argon`·`gemini-4-carbon`·`gemini-4-neon`의 대화 압축 기준 272,000 tokens와 공급자 입력 한도를 분리합니다. 입력 한도는 Argon 1,048,576 tokens이고, Carbon·Neon은 입력·출력(thinking 포함) 통합 1,048,576 tokens에서 스트리밍 한 구간의 최대 출력 65,536을 뺀 983,040 tokens입니다. 압축할 과거 대화가 없는 큰 영상·텍스트도 기본 안전 여유를 뺀 Argon 1,030,480, Carbon·Neon 964,944 tokens 미만이면 처리합니다. 영상만으로 압축 기준을 넘는 요청은 생성 전 대화 압축 3회 뒤에도 기준 아래로 내려가지 않으므로, 마지막 집계가 입력 허용 한도 안이면 압축된 대화로 생성합니다(`pre_generation_compaction_unconverged_video_admitted` 로그). 영상이 없는 요청의 미수렴은 계속 실패입니다. 과거 대화 압축은 기존 기준을 유지하며 `AI_MODEL_CONTEXT_WINDOWS`로 명시한 제한은 우선합니다. 큰 입력 처리에는 그만큼의 API 비용이 발생합니다.

### 직접 API 설정 일괄 전환

`CLIPROXY_*`와 `CHAT_PROVIDER=cliproxy`는 지원하지 않습니다. alias·자동 변환·구형 경로 fallback 없이 소스와 설정을 함께 전환합니다. CLIProxy/sub2api의 로그인·OAuth 세션 갱신은 봇 실행 계약이 아닙니다.

| 용도 | 새 설정 |
|---|---|
| 일반 답변 | `CHAT_PROVIDER=openai|vertex|gemini|anthropic`, `CHAT_MODEL` |
| OpenAI 인증 | `OPENAI_API_KEY` 또는 `OPENAI_API_KEY_FILE` |
| 답변·그림 추론 수준 | `CHAT_REASONING_EFFORT` |
| 생성 제한 시간 | `AI_TIMEOUT`, `AI_STREAM_TIMEOUT` |
| HTTP·breaker 설정 | 기존 해당 suffix의 `AI_*` 키 |
| 모델 한도 | `AI_MODEL_CONTEXT_WINDOWS`, `AI_MODEL_CONTEXT_WINDOW_FALLBACK` |

OpenAI endpoint는 `https://api.openai.com/v1`로 고정하며 별도 base URL 설정이 없습니다. temperature는 기존처럼 1로 고정합니다. 일반 답변 client로 가는 `CHAT_MODEL`·`IMAGE_VISION_MODEL`은 공급자 계열과 맞아야 합니다. `CHAT_PROVIDER=openai`에서 `claude-*` 모델이거나 `CHAT_PROVIDER=anthropic`에서 `claude-*`가 아닌 모델이면 기동을 거절합니다. OpenAI draw 모델은 이 검사 대상이 아닙니다.

재배포 사전 검사는 bot 중지 전에 immutable 후보 이미지의 `--check-ai-providers`를 실행합니다. bot과 같은 unit 설정(env-file·고정 env·secret mount)을 정본 설정 로더로 읽고, worker profile의 draw 활성 상태와 선택한 일반 답변 공급자로 필요한 공식 API만 검사합니다. 호스트에서 소스를 컴파일하지 않으므로 `--no-build`가 호스트 Cargo 캐시에 의존하지 않습니다. podman `--env-file`은 따옴표·인라인 주석·변수 보간을 해석하지 않으므로 `bot.env`에 그런 줄이 있으면 helper가 변경 전에 거부합니다. OpenAI 키와 해당 readiness는 `CHAT_PROVIDER=openai`이거나 draw 활성 + `IMAGE_PROVIDER=openai`일 때만 요구합니다.

기존 모델명은 유지하며, 운영 전환 전에는 공급자 키·모델·비용을 별도로 확인해야 합니다.

---

## 제공 명령어 목록 (Chat Commands)

| 대화창 명령어 | 설명 |
|------|------|
| `!도움` / `!도움 질문` | 대화 사용 안내 및 도움말 노출 |
| `!질문 <질문 내용>` | LLM 기반 질의응답 및 답변 생성 |
| `!룸아이디` / `!내아이디` | 현재 대화방 ID 또는 요청자 user ID 조회 |
| `!세션` / `!세션 <번호>` / `!세션 새로` | 활성 대화 세션 목록 조회, 세션 변경 및 신규 세션 개설 |
| `!세션 삭제 <번호>` | 지정된 대화 세션 내역 영구 삭제 |
| `!리셋` | 현재 활성화된 세션의 대화 컨텍스트 초기화 |
| `!주식 <종목명 또는 심볼>` | 토스증권 Open API로 국내·미국 주식의 화이트 테마 요약 이미지 한 장 조회. 쓰레드에서 요청해도 응답은 대화방 루트로 전송 |
| `!관리자 상태` | 챗봇 런타임 진단 상태 조회 (관리자 전용 대화방에서만 작동) |

**가드 위반 누적 mute:** `GUARD_ESCALATION_ENABLED=true`이면 SQLite 상태 DB가 방·사용자별 위반 횟수, mute 단계, 각 만료 시각을 보존합니다. 첫 위반 창은 `GUARD_ESCALATION_WINDOW`, 임계값은 `GUARD_ESCALATION_THRESHOLD`입니다. 임계 도달 시 횟수 초기화와 mute 설정을 함께 적용하고, 단계마다 기간을 두 배로 늘리되 `GUARD_ESCALATION_MAX_MUTE`를 넘지 않습니다. mute된 사용자의 명령은 응답 없이 무시합니다. mute 확인·위반 기록의 저장소 오류는 기존 **fail-open** 정책을 유지하며 `chat_bot_guard_escalation_fail_open_total{stage}`와 경고로 관측합니다.

mute 검사는 첨부·참조·관찰 이미지 질문과 저장된 이미지 준비 안내의 복원보다 먼저 적용합니다.
mute 중 해당 명령은 다운로드·모델 호출·안내 전송·outbox 변경을 하지 않습니다.
닉네임 이벤트와 비명령 이미지 관찰은 기존처럼 처리합니다.

`!주식`은 Toss의 인증 및 조회 전용 API만 사용합니다. 국내 KOSPI·KOSDAQ·KR_ETC와 미국 NYSE·NASDAQ·AMEX·US_ETC를 지원하며, 미국 종목은 USD로 표시하고 환율 변환은 하지 않습니다.

검색은 심볼·공식명·내장 별칭을 함께 사용합니다. 내장 심볼과 한글 별칭은 바로 해석하고, 등록되지 않은 심볼 형태의 입력은 활성 종목 목록에서 실제 심볼을 먼저 확인한 뒤 이름·별칭으로 찾습니다. 그래서 `PKC` 같은 영문 회사명을 잘못된 심볼로 보내지 않고 `KT`·`HP`처럼 실제 심볼과 다른 회사의 별칭이 겹치면 심볼을 우선합니다. 한국 `GS`는 `지에스` 또는 `GS지주`로 조회합니다. `crates/market/src/stock/assets/aliases.json`은 국내외 회사와 상장상품의 공식명 및 `하이닉스`, `삼전`, `마소`, `속슬`, `코루`, `타이거 미국S&P500` 같은 통용 별칭을 담는 단일 내장 룰팩입니다.

대소문자·공백·묶음 괄호·전각 ASCII 표기 차이를 정규화하고, `2배`와 `2X`는 같은 배수로 읽되 음수 부호와 주식 종류·환헤지 등의 구분은 유지합니다. 실제 심볼에 구분자가 있는 경우 `BRK.B`·`BRK-B`·`BRK/B`·`BRK B`도 조회할 수 있으며, 여러 실제 심볼이 같은 표기로 합쳐지면 후보를 안내합니다. 정확한 이름을 우선하고 없으면 두 글자 이상의 부분 이름 또는 여러 검색어의 교집합으로 검색합니다. 이름에 붙인 거래소·상품 구분은 `(KOSPI)`, `(NASDAQ)`, `(ETF)`, `(ETN)`, `(리츠)`, `(인프라펀드)`, `(신주인수권)`, `(보통주)`, `(우선주)`, `(주식)`, `(외국주식)`, `(DR)`, `(ADR)`처럼 지정할 수 있습니다. 예를 들어 `STX (KOSPI)`, `삼전(우선주)`, `코루ETF`, `2배 테슬라 ETF`, `ADR 하닉`을 지원합니다. 필터는 공급자의 상품 유형·주식 종류와 공식명에 별도 단어나 괄호로 명시된 상품 구분으로 판정합니다. 회사명 접미사만으로 상품 유형을 추정하지 않습니다. 이름에만 우선주·워런트 등이 명시되고 유형은 일반 주식으로 내려오는 경우에도 그 구분을 유지합니다. 공식명 자체에 포함된 `우선주`·`나스닥` 같은 투자 대상 표현은 별도의 검색 조건으로 오인하지 않습니다. 메타데이터와 공식명 어느 쪽에도 없는 상품 분류는 추정하지 않습니다.

후보가 여러 개면 이름·심볼·시장을 안내하고 사용자가 선택하도록 합니다. 활성 목록을 처음 읽는 조회는 시장별 호출 간격 때문에 수 초가 걸릴 수 있으며, 완성된 전체 목록만 24시간 메모리에 보관합니다. 목록 조회 실패 시 부분 목록·오래된 목록·다른 공급자로 검색을 이어가지 않습니다.

카드는 유효한 일봉이 한 개 이상이면 생성합니다. 최대 4페이지(페이지당 200개)를 조회하여 253개 일봉을 확보하거나 이력 끝에 도달하면, 확보한 데이터만 사용합니다. 조회 오류·비정상 커서·페이지 한도 초과는 짧은 정상 이력으로 취급하지 않습니다. 전일 대비는 일봉 2개부터, 1주·1달·3달·1년 수익률은 각각 6·22·64·253개부터 계산하고 그보다 적으면 `데이터 부족`으로 표시합니다. 고가·저가는 최근 최대 252개 일봉 기준이며 그보다 적으면 `조회기간`으로 표시합니다. 차트는 최근 최대 63개 일봉을 사용하고 짧은 이력에는 실제 날짜 범위와 거래일 수를 표시합니다. 일봉이 없으면 거래 이력 부족을 안내합니다.

카드의 시가총액은 Toss의 발행주식수와 현재가로 계산합니다. Toss 조회 API가 제공하지 않는 PER, PBR, 배당수익률, 투자의견과 회사 로고는 카드에서 생략하며 다른 공급자로 보충하지 않습니다. 제공 결과는 정보 조회용이며 투자 권유나 투자 자문이 아닙니다.

---

## 개발 및 테스트 (Development & Tests)

`iris-shared-llm` 0.1.0은 게시 전까지 `crates/iris-shared-llm`에 포함합니다. 별도의 `shared-rs` 체크아웃 없이 빌드할 수 있습니다. 사본은 직접 편집하지 않고 `shared-rs`의 `make llm-snapshot`으로 갱신합니다.

동시 실행, 정산 기한과 복구 판단은 [실행 계약](docs/current/architecture/execution-partitions.md)과 [웹훅 운영 절차](docs/current/runbooks/webhook-inbox.md)를 참조하십시오. 특히 0009 적용 전에 이전 버전에서 처리 중이던 행을 점검하십시오. 전송 여부를 판별할 영수증이 없는 일부 행은 수동 검토로 전환되며 종단 처리와 함께 본문이 지워집니다.

저장소 루트에서 다음 명령을 실행하면 `cargo fmt --check`, 패키지별 기본 기능과 전체 기능의 `cargo clippy --all-targets --locked -- -D warnings`, 일회용 Valkey를 쓰는 `cargo test --workspace --locked`를 실행합니다. 패키지 목록은 `jq`로 Cargo metadata에서 읽습니다. 단독 검사에서도 해당 시험이 빠지지 않도록 `chatbot-platform`을 고르면 `iris`와 `sqlite`를, `chatbot-observability`를 고르면 `reports`를 시험할 때 켭니다.

```bash
bash scripts/ci/rust-gate.sh
```

GitHub Actions의 `ci`는 PR에서 변경된 크레이트와 경로 의존성으로 연결된 소비자를 `cargo metadata`로 찾습니다. `chatbot/`·`crates/` 변경에는 작업공간 전체를 읽는 `chat-bot`과 `chatbot-tools`도 포함하고, SQL 계약과 형식 검증을 실행합니다. 배포 스크립트로 실제 `VERSION`과 커밋 정보를 확인합니다. 릴리스 번호만 바뀐 PR은 배포 스크립트를 검증하는 `chatbot-tools`를 선택합니다. 공통 Rust 입력, 소유자가 불확실한 경로, `main` push와 수동 실행은 Rust 전체를 검사합니다. 셸·평가 JavaScript 검사도 변경 경로로 선택하며 `fast-gate`는 선택한 작업의 성공을 요구합니다. `security`는 `main` push, 매주, 수동 실행에서 `cargo audit`·`cargo deny`를 실행합니다.

로컬 `scripts/ci/pre-push-gate.sh`는 기본 푸시에서 주석 금지 스캔을 실행하고 Rust 입력이 바뀌거나 범위를 확정할 수 없으면 `cargo fmt --check`도 실행합니다. `configs/skills/`와 시험 데이터의 Markdown도 제품 입력으로 분류합니다. 전체 로컬 검증(형식 검증·SQL 계약·Rust 게이트·`cargo audit`/`cargo deny`)은 `FULL_PRE_PUSH=true bash scripts/ci/pre-push-gate.sh`로 실행합니다. Rust 게이트는 자체 일회용 Valkey를 띄우므로 전체 pre-push는 상속된 `TEST_VALKEY_ADDR`를 거절합니다.

```bash
# 운영 이미지가 담는 두 바이너리 빌드
cargo build --locked --release -p chat-bot --bin chat-bot --bin healthcheck

# 격리형 수동 E2E 실행 계약
bash scripts/ci/manual-smokes.sh --help
# 세부 준비: docs/current/MANUAL_INTEGRATION_SMOKES.md
```

---

## 노출 엔드포인트 목록 (API Endpoints)

| HTTP 메서드 | URI 경로 | 목적 및 기능 설명 |
|---|---|---|
| POST | `/webhook/iris` | Iris 코어로부터 인바운드 이벤트를 수신하는 전용 웹훅 엔드포인트 |
| GET | `/health` | 서버 프로세스의 Liveness 헬스체크 |
| GET | `/ready` | 연결된 외부 인프라스트럭처의 상태 진단 (Readiness) |
| GET | `/ready/runtime` | 챗봇 백엔드의 전반적인 기동 및 자원 상태 진단 |
| GET | `/metrics` | Prometheus 포맷 기반의 서비스 성능 카운터 메트릭 (`iris_stack_logging_file_dropped_total` 등 포함) |

관리 API(`/admin/*`, `/ready/runtime`, `/admin/metrics`)는 인증·권한·한도 거절에 `{"status":"error","error":"<HTTP status text>"}` JSON 본문을 씁니다. `X-Admin-User-Id`별 한도(`ADMIN_RATE_LIMIT`/`ADMIN_RATE_WINDOW`, 기본 분당 60회)를 넘으면 429와 `Retry-After`(초, window 길이 올림)를 냅니다. 이 한도는 관리 API와 채팅 관리 명령(사용자 ID 기준)이 계수기 하나를 함께 쓰고, 관리 감사 로그도 HTTP와 채팅이 같은 기록기를 씁니다. `GET /admin/status`는 `/ready/runtime`과 같은 ready cache(`READY_CACHE_TTL`)와 `READY_TIMEOUT` 시간 예산을 써서, 의존성 하나가 멈춰도 예산 안에 degraded snapshot으로 응답합니다. Valkey·Iris·상태 DB는 이 예산 안에서 동시에 확인하므로 멈춘 의존성 하나가 다른 의존성의 결과를 바꾸지 않고, 캐시 유효 기간은 확인이 끝난 시각부터 셉니다. `READY_TIMEOUT`은 0보다 커야 하며 0 이하이면 기동을 거절합니다. 운영 호스트에서는 HTTP/3 client 없이 `sudo podman exec chatbotrs-bot /app/chat-bot probe-ready-runtime`으로 `/ready/runtime`을 확인합니다. 이 명령은 컨테이너의 봇 설정을 읽어 loopback의 `CHATBOTRS_H3_ADDR` port로 요청하고, TLS 신뢰는 `HEALTHCHECK_CA_CERT_FILE`·`HEALTHCHECK_SERVER_NAME`을 씁니다. 관리 API가 켜져 있으면 `ADMIN_TOKEN`과, 읽기 권한이 있는 관리자 ID 가운데 사전순으로 가장 작은 ID를 header로 보냅니다. 이 요청은 그 ID의 관리 API 한도를 한 번 씁니다. 출력은 HTTP 상태, `status`, `error`, `dependencies`, `stackWorkerProfile`만 담은 JSON 한 줄이고 관리자 ID와 토큰은 출력하지 않습니다. 200과 `ready`면 0, 그 밖의 응답이나 요청 실패는 1, 인자 오류는 2로 끝납니다. `GET /admin/audit`는 쓰기 명령을 보내지 않고 보존 기간 밖 항목을 목록에서 거를 뿐이며, 만료 항목 정리는 감사 기록(`Append`) 뒤에만 하고 그 정리 실패는 기록 성공을 바꾸지 않습니다(`admin_audit_prune_failed` 경고).

`GET /admin/analytics?window=24h|7d|30d`의 `groups[].provider`는 `crates/observability/src/analytics/observation.rs`의 `Provider` 닫힌 집합 `openai`·`vertex`·`gemini_api`·`anthropic`·`anthropic_compatible`이 정본입니다. webhook 요청 관측의 `chatbot`은 `operation=request`에만 쓰고 `requests`·`requestSeries`로만 집계하므로 `groups`에 나오지 않습니다. 집합 밖 이름이나 `chatbot`이 아닌 `request` 관측은 저장하지 않고 `recordingErrors`로 셉니다. 소비자(Iris Console)는 provider·model·operation의 형식(`[A-Za-z0-9._-]{1,128}`)만 검사합니다. 이름을 추가할 때는 이 집합·adapter·README를 함께 바꾸고, 제거할 때는 `admin_ai_observations` 30일 보존 범위에 그 이름의 행이 0건인지 먼저 확인합니다.

`estimatedCostUsd`는 비용 합계의 정확한 USD 값을 10진 문자열로 씁니다. 지수와 소수점 뒤 끝자리 0이 없고, 0은 `"0"`입니다. 내부 합계는 0.5 nanodollar 단위 정수이므로 소수는 최대 10자리입니다. 비용을 계산하지 못한 집합은 `null`입니다.

### SQLite 정본과 Valkey 캐시

Valkey가 비워져도 사라져도 되는 상태는 **질문 도움말 카드와 큐 포화 안내의 중복 억제 창**입니다. 캐시 초기화 직후 안내가 한 번 더 나갈 수 있습니다. 운영 앱은 `VALKEY_URL=rediss://100.100.1.8:16380/0`, `VALKEY_USERNAME`, `VALKEY_PASSWORD_FILE`, `VALKEY_TLS_CA_FILE`로 직접 연결합니다. 인증된 평문 TCP와 URL 자격 증명은 거절합니다.

대화 문맥·고정·활성 세션, 그림 편집 및 관찰 이미지 참조, 감사·제재, 웹훅 nonce는 SQLite 상태 DB가 정본입니다. 상태 DB를 읽지 못했다고 빈 대화로 처리하지 않습니다. 과금·inbox/outbox·결과 불명의 기존 원장도 그대로 옮겨 유지합니다. 단일 writer는 상태 파일의 flock이 보장하며 Valkey lease를 쓰지 않습니다.

SQLite 상태 DB는 이전 PostgreSQL 상태를 이관해 `imported` 영수증을 받았으며, writer는 origin 영수증 없이 시작하지 않습니다. 최종 Valkey 캐시는 `noeviction`, AOF off, 자동 RDB 저장 off로 운영합니다.

### Valkey 메모리·영속성 관측

기존 인증된 `/metrics`에 Valkey 숫자 관측을 함께 노출합니다. App이 소유한 sampler는 시작 직후 비동기 1회, 이후 15초마다 `VALKEY_URL`이 가리키는 단일 노드의 공유 연결로 `INFO memory stats errorstats persistence`를 읽습니다. 각 조회 제한은 2초이며 공유 node wrapper를 닫지 않습니다. scrape는 숫자 캐시만 읽습니다.

| 메트릭 | 의미 |
|---|---|
| `chat_bot_valkey_memory_used_bytes` | 실제 `used_memory` |
| `chat_bot_valkey_memory_rss_bytes` | 실제 프로세스 `used_memory_rss` |
| `chat_bot_valkey_memory_limit_bytes` | 실제 `maxmemory`; 0이면 제한 없음 |
| `chat_bot_valkey_evicted_keys_total{valkey_endpoint}` | 해당 노드의 `evicted_keys` counter |
| `chat_bot_valkey_oom_errors_total{valkey_endpoint}` | 해당 노드의 `errorstat_OOM` count counter |
| `chat_bot_valkey_noeviction` | 실제 `maxmemory_policy`가 `noeviction`이면 1, 그 외 0 |
| `chat_bot_valkey_observation_success` | 최신 조회가 성공했고 마지막 성공 후 32초 이내이면 1, 그 외 0 |
| `chat_bot_valkey_observation_last_success_timestamp_seconds` | 마지막 성공의 Unix 초; 성공 이력이 없으면 0 |
| `chat_bot_valkey_node_info{valkey_endpoint}` | 실제 INFO 조회 endpoint; 값 1 |
| `chat_bot_valkey_aof_enabled` | 실제 AOF 설정. 캐시 전용 단독 노드의 기대값은 0, 1은 예기치 않은 활성화 |

`job`/`instance`는 기존 scrape 라벨을 유지합니다. 두 counter는 `valkey_endpoint`별로 누적합니다. 최신 조회 실패, 필수 섹션·필드 누락, 잘못된 값 또는 32초 초과 정체 시 success는 0이고 현재 메모리·counter·정책·node·AOF 값은 **생략**합니다. 마지막 성공 시각만 보존하며 새 정상 조회가 오면 복원합니다. `aof_enabled`는 필수지만 AOF off에서는 마지막 쓰기·rewrite 상태가 없어도 정상입니다. 원문 INFO와 서버 오류 문자열은 로그에 남기지 않습니다. Errorstats 섹션이 있을 때만 OOM 행 부재를 0건으로 해석하며, 섹션 누락·비활성 통계는 정상 0으로 바꾸지 않습니다.

sampler는 기동 성공 조건·readiness 의미·worker attempt/outcome 계상과 독립적입니다. 종료 시 취소 후 join하고 공유 Valkey client를 닫습니다. join이 종료 예산 안에 끝나지 않으면 sampler를 중단하고 오류를 반환하며, 중단한 sampler가 끝나지 않으면 client를 보존합니다. 종료된 sampler는 현재 관측을 unavailable로 전환합니다.

종료는 worker profile 확인·상태 DB 만료 정리·ready cache warmer·Valkey sampler·mention inbox prune·analytics prune 루프를 모두 먼저 취소한 뒤 같은 종료 예산 안에서 기다립니다. 예산 안에 멈추지 않은 루프는 중단(abort)하고 종료는 `stop <루프>: deadline exceeded` 오류를 반환합니다. 중단한 루프가 HTTP 종료 예산 안에 끝나면 자원을 닫고, 동기 작업에 묶여 끝나지 않으면 그 루프가 쓸 수 있는 자원을 닫지 않습니다. 중단한 루프가 이미 시작한 상태 DB 쓰기는 끝까지 진행되고, 상태 DB 닫기는 그 쓰기가 끝난 뒤 checkpoint합니다. durable inbox의 queue sampler도 종료 때 join합니다.

사용량 비율은 양수인 maxmemory에서만 계산합니다. RSS/컨테이너 한도는 `valkey_endpoint`가 같은 노드끼리만 결합하며, 다른 호스트나 봇 컨테이너의 한도를 차용하지 않습니다. high-memory, OOM 쓰기 거절, 예상 밖 eviction, AOF 활성화, missing/stale 관측을 구분합니다.

