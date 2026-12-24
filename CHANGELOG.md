# 변경 이력

현재 릴리즈 버전은 루트 `VERSION`에서 관리하고 Git tag는 `r<version>` 형식을 사용합니다. 번호는 r1.0.0부터 다시 시작했으며, `v<version>` tag와 절은 이전 번호 체계의 기록입니다.
버전은 배포하거나 게시할 때만 올리며, 절차는 [릴리즈 버전 관리](docs/RELEASE_VERSIONING.md)를 따릅니다.
이 문서는 `미출시`와 최근 세 버전 구간(그 사이의 tag 없는 준비 구간은 세지 않음)만 유지하며, 이전 기록은 이 파일의 Git 이력과 tag에서 확인합니다.

## 미출시

- Iris가 접수한 텍스트·파일·이미지 답장의 전송 확인을 12초가 아니라 35초까지 기다립니다. 12초를 넘겨 전송이 끝난 답장이 결과 불명으로 수동 검토에 남거나 여러 부분으로 나눈 답변의 뒷부분이 빠지는 일이 줄어듭니다. 상태 조회가 일시적으로 실패해 다시 조회해도 접수 시점부터 35초를 넘기지 않으며, 확인하지 못한 답장은 전처럼 다시 보내지 않습니다. 멘션 모음만 전처럼 사용자의 다음 메시지에서 같은 요청 ID로 다시 보내며 Iris가 중복을 거릅니다. 그림 앞에 보내는 멘션은 10초까지만 기다린 뒤 그림을 보냅니다. 상태 조회 간격은 처음 3초가 지나면 1초로 늘어납니다. Iris가 멈추면 답장 하나가 작업 슬롯을 최대 35초까지 잡을 수 있고, 그동안 명령을 보낸 사용자가 같은 방·쓰레드에서 보낸 다음 명령을 시작하지 않습니다(그림과 그 밖의 명령은 서로의 차례를 기다리지 않습니다. 다만 같은 방에서 그 사용자의 질문을 처리하는 동안 보낸 `!그림`은 처리 중이라는 안내를 받고 실행되지 않습니다). 작업별 제한 시간은 그대로입니다. 30초를 넘긴 확인 대기는 `chat_bot_answer_delivery_phase_duration_seconds`의 `+Inf` 구간에만 집계됩니다.
- 실제 연결에 쓰지 않고 기동 검사에만 쓰던 `AI_MAX_IDLE_CONNS`를 제거했습니다. 설정해도 읽지 않으며 `AI_MAX_IDLE_CONNS_PER_HOST`만 적용합니다. r1.0.54 이하는 이 변수가 없으면 20으로 보고 `AI_MAX_IDLE_CONNS_PER_HOST`가 더 크면 기동을 거절합니다. `AI_MAX_IDLE_CONNS_PER_HOST`를 20보다 크게 쓰는 곳에서 이전 버전으로 되돌릴 수 있어야 한다면 이 변수를 남겨 두세요.
- 답변 위에 현재 시각을 붙이는 `timestamp` 구역을 제거했습니다. 기본 `configs/response_renderer.yml`은 이 구역을 쓰지 않아 답변이 그대로입니다. `RESPONSE_RENDERER_PATH`로 지정한 파일의 `section_order`에 `timestamp`가 있으면 오류 없이 그 시각 줄만 나오지 않습니다. `timestamp_format`도 읽지 않습니다.
- `iris-shared-healthprobe`를 0.3.5로 올려 컨테이너 점검 리스너가 연결 수락에 실패해도 끝나지 않고 1초 뒤 다시 받습니다. 이전에는 열린 파일 한도에 한 번만 걸려도 리스너가 끝나, 서비스가 정상이어도 이후 컨테이너 점검이 모두 실패했습니다. 표준 오류 메시지는 `container healthcheck listener stopped`에서 `container healthcheck accept failed`로 바뀝니다.
- 팩콘을 보내기 전에 영수증을 읽거나 저장하지 못하면 결과 불명으로 수동 검토에 보내지 않고 다시 시도합니다. 계속 실패하면 시도 한도(`max_attempts`)로 끝납니다. 저장하지 못해 보내지 않은 이미지는 1분 2장 한도에 세지 않습니다.
- Claude, Vertex·Gemini API와 Anthropic 검색도 오류 본문을 5초까지만 기다립니다. HTTP 상태와 `Retry-After`는 그대로 쓰므로, 본문이 멈춰도 재시도하지 않는 4xx는 결과 불명이 아니라 공급자 거절로 남습니다. 5초를 넘긴 본문의 상세 정보는 남지 않습니다.
- Vertex·Gemini API `countTokens` 응답에 토큰 총합이 없거나 0이면 집계 오류로 처리합니다.
- Vertex·Gemini API 답변의 이미지 검색도 `chat_bot_web_search_tool_calls_total`과 분석 기록의 `search_requests`에 셉니다.
- `!닉검색`은 결과가 있는 이름을 매번 Iris에서 조회하고, 결과가 없는 이름만 5분간 기억합니다. 같은 방에서 5분 안에 다른 이름을 먼저 찾았을 때 일부 사용자가 빠질 수 있던 문제를 고쳤습니다. 이용이 차단된 사용자의 닉네임이 바뀌어도 그 방에서 기억한 "결과 없음"을 지웁니다. 변경 알림은 전처럼 보내지 않습니다. 로그 `nickname_projection_lookup_failed`·`nickname_projection_lookup_bounded`는 더 이상 나오지 않습니다. `nickname_projection_events` 테이블은 읽거나 쓰지 않으며 기존 행은 그대로 둡니다.
- Toss 응답에서 봇이 쓰지 않는 필드가 빠지거나 형식이 달라도 주식 카드와 종목 목록을 만듭니다. 장 일정의 `today`에 날짜가 없으면 전처럼 거절합니다.
- 웹 검색 출처와 미디어 다운로드가 같은 공개 주소 기준을 씁니다. 출처에서는 `fec0::/10`과 `64:ff9b::/48`을, 다운로드에서는 `2001::/23` 전체를 추가로 거절합니다.
- `GUARD_RULEPACKS_DIR`을 읽지 못하면 `walk rulepacks <경로>: <원인>` 오류로 기동을 멈춥니다. 종전에는 원인 없이 규칙 파일이 없다고만 알렸습니다. v3가 아닌 규칙 파일은 경로와 버전을 함께 알립니다.
- `session_memoryv2_compact_failed` 로그의 `error`에 해석 실패의 원인과 행·열을 남깁니다. 모델 응답 원문은 남기지 않습니다.
- 답변을 만들기 전 대화 압축이 실패하면 `generation_failed` 로그의 `failure_class`와 `chat_bot_llm_generation_failures_total`의 `reason`에 `generator_error` 대신 `rate_limited`·`provider_4xx`·`provider_5xx`·`transport_error`·`deadline_exceeded`로 원인을 구분해 남깁니다. 압축 결과를 해석하지 못하거나 검사에서 거절한 경우는 전처럼 `generator_error`입니다. `session_memoryv2_compact_failed`와 `pre_generation_compaction_failed` 로그의 `error`에도 공급자 오류가 나옵니다.
- Iris가 대기열이나 저장 한도 때문에 답장 접수를 거절(429)하면 같은 요청 ID로 처음을 포함해 최대 7번까지 보냅니다. `Retry-After`가 있으면 한 번에 5초, 모두 합쳐 30초까지 기다리고, 없으면 모두 합쳐 약 11초를 기다립니다. 현재 Iris는 429에 항상 `Retry-After: 1`을 보내므로 실제로는 모두 합쳐 약 13초입니다. 마지막에 접수된 답장도 그때부터 35초까지 전송을 확인하므로, 요청 자체에 걸리는 시간을 빼고 답장 하나가 약 48초까지 걸릴 수 있습니다. 그동안 작업 슬롯을 잡고, 명령을 보낸 사용자가 같은 방·쓰레드에서 보낸 다음 명령을 시작하지 않습니다. 이 순서는 사용자마다 따로 지키며, 같은 사용자라도 그림과 그 밖의 명령은 서로의 차례를 기다리지 않습니다. 다만 같은 방에서 그 사용자의 질문을 처리하는 동안 보낸 `!그림`은 처리 중이라는 안내를 받고 실행되지 않습니다. 끝까지 거절되면 전처럼 결과 불명으로 끝나 수동 검토에 남습니다. 다시 보내다가 연결 거절이나 전송 실패로 끝나도, 영구 실패가 아니면 결과 불명으로 남기고 원인을 `iris_reply_unsent_after_rate_limit` 로그에 기록합니다. 그림 앞에 보내는 멘션은 10초 제한에서 재전송이 끊기며, 이때도 전처럼 결과 불명으로 남습니다. 5xx와 연결 단절은 전처럼 다시 보내지 않습니다.
- 답장을 여러 번 다시 보낸 끝에 접수돼도 전송 상태 조회의 재시도 횟수를 처음부터 셉니다. 종전에는 접수 재전송과 상태 조회 재시도를 합쳐 세어, 일곱 번째 전송에서 접수된 답장은 상태 조회가 한 번만 일시적으로 실패해도 바로 결과 불명으로 수동 검토에 남았습니다. 이제 접수 시점부터 35초 안에서 최대 6번까지 다시 조회합니다. 답장을 보내는 횟수는 전처럼 최대 7번입니다.
- 관리자 세션 초기화(`!관리자 세션리셋`), `!세션 새로`, 가드 위반을 센 차단 안내는 처리가 끝난 뒤 답장이 전송되지 않은 것이 확인되면 명령을 다시 실행하지 않고 영구 실패(`permanent`)로 수동 검토에 남깁니다. 종전에는 수신함이 명령을 처음부터 다시 실행했습니다. 그래서 관리자 초기화는 그사이 시작한 대화까지 대상의 기억을 다시 지우고 감사 기록을 하나 더 남겼고, `!세션 새로`는 세션을 하나 더 만들거나 이미 만든 세션이 있는데도 세션 관리 기능을 사용할 수 없다고 답했으며, 차단된 메시지 하나를 여러 번 세어 mute에 이를 수 있었습니다. 이제 사용자는 이 답장을 받지 못하므로 운영자가 확인해야 합니다. `webhook_inbox_dead_letter`(`reason=permanent`)보다 먼저 남는 `send_admin_message_failed`, `send_session_new_done_message_failed`, `send_safety_block_message_failed` 로그로 어느 명령인지 구분합니다. 전송 여부를 확인하지 못한 답장은 전처럼 결과 불명으로 남고, 처리하지 못했다는 안내나 위반을 세지 않은 차단 안내(`GUARD_ESCALATION_ENABLED=false` 포함)는 전처럼 명령을 다시 실행해 보냅니다. 이미지를 요청한 뒤 실패해 횟수를 돌려주지 않는 `!그림`도 실패 안내가 전송되지 않은 것이 확인되거나 정산 기한이 지나 안내를 시도하지 못하면 `permanent`로 수동 검토에 남깁니다. 할당량을 면제받은 사용자의 그림도 같습니다. 종전에는 완료로 끝나서 사용자는 횟수가 줄어든 이유를 듣지 못했고, 수동 검토에도 나타나지 않았습니다. 안내를 나중에 다시 보내거나 횟수를 돌려주지는 않습니다. 그림은 `draw_generation_refused`, `draw_generation_no_image`, `draw_generation_failed` 로그가 먼저 남는 것으로 구분합니다. `draw_generation_failed`는 환불한 실패에서도 남으므로 `error`가 `generated image has N bytes`인지 확인합니다. 공급자가 거절한 그림도 `send_safety_block_message_failed`를 남깁니다. 환불한 실패는 전과 같이 처리합니다.
- `resolve-webhook-inbox-dead`에 `--allow-missing-outbox`를 추가했습니다. 이 스위치를 붙이면 답변 발송함이 없는 수동 검토 행도 종결할 수 있습니다. 종전에는 이런 행을 종결할 수 없어 보존 기간이 지날 때까지 `chat_bot_worker_inbox_unresolved_dead_rows`와 경보 `ChatbotrsInboxDeadRows`에 남았습니다. 종결은 기록만 남기며, 명령을 다시 실행하거나 답장을 보내지 않습니다. 스위치가 없으면 전처럼 거절하고, 다른 거절 사유가 없으면 오류에 스위치 이름을 적습니다. 결과 줄 끝에는 발송함이 없는 대상 행의 수인 `rows_without_outbox`를 덧붙입니다. 사용 조건은 [수신함 운영 문서](docs/current/runbooks/webhook-inbox.md#dead-보존-종결)에 있습니다.
- 닉네임 변경 알림을 보내지 못한 것이 확인되면 수신함이 다시 처리할 때 같은 요청 ID로 다시 보냅니다. 종전에는 이미 알린 변경으로 보고 알림 없이 완료로 처리했습니다. 같은 변경을 담은 다른 메시지는 전처럼 알리지 않습니다.
- 주식 카드 실패 로그 `stock_cards_failed`의 `error`에 원인을 남깁니다. 종목을 찾지 못했거나, 후보가 여럿이거나, 데이터가 부족한 경우에는 `error`를 남기지 않습니다.
- 긴 글 복원 실패 로그 `long_text_restore_failed`의 `error`에 Iris 조회 오류, 다운로드의 HTTP 상태나 시간 초과 같은 원인을 남깁니다.
- `chat_bot_bot_reply_failures_total`의 설명에 저장된 답변과 산출물 파일의 전송 실패만 센다고 밝혔습니다. 지표 이름과 집계 방식은 그대로입니다.
- 일일 로그 롤업이 강제 종료돼도 다음 실행을 막지 않습니다. 사본을 끝까지 쓰지 못하면 원본 로그를 비우지 않고 실패합니다. 원본을 비우는 중이나 그 뒤에 실패하면 사본을 보존하고 경로를 오류에 적습니다. 종전 스크립트로 되돌릴 때 필요한 절차는 [로그 롤링 정책](docs/current/architecture/log-rolling-policy.md)에 있습니다.
- 재배포의 `--emoticons-dir`은 팩 복사, 소유권·권한 변경, writer 정지 확인 중 하나라도 실패하면 가져오기 전에 멈춥니다.
- Clippy 관문은 cargo가 실패하면 컴파일 오류를 함께 출력합니다. `check-sql`은 SQLite 충돌 절을 쓴 inbox 직접 쓰기도 찾으며 PostgreSQL 전용 규칙은 적용하지 않습니다.
- 내부에서는 쓰지 않는 코드와 중복 구현을 지우고 공개 주소 판정, 공급자 요청·오류 처리, 설정 조립, 배포 스크립트의 공통 부분을 한곳으로 모았습니다. 명령이 맞는 처리기로 가는지 확인하는 시험을 추가했습니다.
- 여러 모듈이 따로 구현하던 64비트 정수의 실수 변환을 `chatbot-platform`의 공용 함수로 모았고, 주식 차트의 글자 위치 계산을 포함해 `fma`를 부르던 변환을 곱셈과 덧셈으로 바꿨습니다. 채팅 통계의 평균 글자 수, 동영상 FPS 조정, 세션 활동 시각과 토큰 예산, 분석 p95, `process_cpu_seconds_total` 값은 그대로입니다.
- `iris-shared-kakaoformat`을 0.2.2로, `iris-client-rs`의 고정 커밋을 `4f90005`로 올렸습니다. 서식 문자 이스케이프, 응답에서 JSON 값의 끝 찾기, 답장 종류·상태 문자열 변환의 내부 구현이 바뀌었으며 메시지 출력과 동작은 그대로입니다.

## r1.0.54 - 2026-12-21

- Iris 수신 미디어를 원본 바이트로 읽습니다. 새 `/media/chunk` 응답을 지원하는 Iris와 함께 갱신해야 합니다.
- 관리자 감사의 `nextCursor`를 십진 문자열로 바꿨습니다. 종전 커서는 사용할 수 없으므로 첫 페이지부터 다시 조회하세요.
- 이모티콘 팩에서 같은 후보 목록을 다시 쓸 때 목록 전체를 복사하거나 직전 파일을 찾으려고 매번 훑지 않습니다. 중복 항목의 선택 비중과 팩을 갱신한 뒤의 선택 순서는 그대로입니다. 동시에 요청한 이미지를 내부에서 다시 확인할 때는 캐시 사용 이력을 바꾸지 않습니다.
- 세션 문맥과 여러 필드를 검사할 때 PromptGuard의 판정만 읽어 상세 결과 복사를 줄였습니다. 요청별 출처, 차단 기준과 관찰 기록은 분리합니다.

## r1.0.53 - 2026-12-21

- 작업 레인이 접수한 `JobRun`을 다시 박싱하지 않고 작업별 기록 범위 안에서 바로 실행합니다. Future를 만드는 중의 결과 보고와 패닉이 그 작업의 정산 한 번으로 이어지는 동작은 같으며, 이를 확인하는 회귀 시험을 추가했습니다.
- `libc` 0.2.192와 Rust 빌드 단계 이미지 다이제스트 갱신(#338)을 함께 반영했습니다.

## r1.0.52 - 2026-12-20

- 봇 문구를 방별 오버라이드가 가능한 별도 SQLite 게시본(`templates.db`)으로 옮기고 `chat-bot templates` 관리 명령과 0013 요약 안내 해시 이관(`chat_summary_notices`·`chat_summary_legacy_rooms`)을 추가했습니다.
- 라이브러리 21개를 `crates/`로 옮기고 내부 경로와 공유 의존성 버전을 루트 `Cargo.toml`에 모았습니다. 설정과 상태 확인을 연결 구현에서 분리해 Valkey 클라이언트를 수정할 때 모델 연동과 명령 처리기를 다시 빌드하지 않습니다. 기존 패키지명과 실행 파일명은 유지했습니다.
- 런타임 설정 변환·관리 서버 조립·Claude/Vertex 스트림 디코딩·미디어 브로커·프로필 조회·지속시간 파싱을 정리하고, `iris-shared-templates`·`iris-shared-templates-sqlite` 0.1.0, `iris-shared-h3`·`iris-shared-healthprobe` 0.3.4, `iris-client-rs` 0.3.6을 반영했습니다.
- 상위 모듈에 의존하지 않던 `chatbot/src/platform`과 `mention_digest`를 새 작업공간 크레이트 `chatbot-platform`으로 분리했습니다. 실행 동작과 배포 바이너리 구성은 같으며, 공통 계층이 봇·앱 코드를 참조하지 못하는 규칙은 아키텍처 시험 대신 크레이트 경계가 강제합니다.
- 남은 `chatbot` 라이브러리에서 설정·모델 연동(`chatbot-provider`), SQLite 상태·수신함·세션(`chatbot-state`), 봇 기능 모듈(`chatbot-features`), 주식·외부 시세 연동(`chatbot-market`)을 크레이트로 분리했습니다. 실행 동작과 배포 바이너리 구성은 같습니다. 실제 provider 스모크 시험은 `tests::provider`로 옮겼고 `scripts/ci/manual-smokes.sh` 사용법은 그대로입니다.
- `chatbot`에 남아 있던 관리 HTTP와 감사 기록을 `chatbot-admin`, 질문·요약·이미지·세션·관리자 명령 처리기를 `chatbot-commands`, 메시지 처리 흐름을 `chatbot-service`로 분리했습니다. `chatbot`에는 앱 조립과 실행만 남으며 실행 동작과 배포 바이너리 구성은 같습니다. 관리 코드가 봇·앱 코드를 참조하지 못하는 규칙은 ast-grep 규칙과 아키텍처 시험 대신 크레이트 경계가 강제합니다. 이번 분리를 모두 마친 뒤 1줄 수정의 `clippy --workspace --all-targets`는 15.6~15.8초에서 7.9~8.0초로 줄었고, `chat-bot` 바이너리는 3.9% 커졌습니다.
- 큰 라이브러리 크레이트를 더 나눴습니다. 입력 검사(`chatbot-guard`), 지표와 분석(`chatbot-observability`), Valkey 연결(`chatbot-valkey`), 공급자 연동(`chatbot-claude`, `chatbot-openaicompat`, `chatbot-vertexai`), 세션(`chatbot-session`), 웹훅 수신함 처리(`chatbot-inbox`), 그림(`chatbot-draw`), 이모티콘과 명령 해석(`chatbot-emoticon`), 이미지·긴 글·프로필(`chatbot-media`), 사용량(`chatbot-quota`), 멘션 수신함(`chatbot-mentioninbox`)이 각각 크레이트가 됐습니다. 실행 동작과 배포 바이너리 구성은 같습니다.
- 병렬 시험이 공유 작업 허가를 기다릴 때 가상 시계가 앞서 흘러 답변 시험이 가끔 실패하던 문제를 고쳤습니다. 시험 빌드에만 적용됩니다.
