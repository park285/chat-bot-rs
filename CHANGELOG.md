# 변경 이력

현재 릴리즈 버전은 루트 `VERSION`에서 관리하고 Git tag는 `r<version>` 형식을 사용합니다. 번호는 r1.0.0부터 다시 시작했으며, `v<version>` tag와 절은 이전 번호 체계의 기록입니다.
버전은 배포하거나 게시할 때만 올리며, 절차는 [릴리즈 버전 관리](docs/RELEASE_VERSIONING.md)를 따릅니다.
이 문서는 `미출시`와 최근 세 버전 구간(그 사이의 tag 없는 준비 구간은 세지 않음)만 유지하며, 이전 기록은 이 파일의 Git 이력과 tag에서 확인합니다.

## 미출시

## r1.0.40 - 2026-12-10

- **멀티 페르소나 v4.4 프롬프트 경량화·반희석 및 평가 하네스 보강:** `configs/prompts.ko.yml`·`configs/schemas/bot.json`의 중복 제약과 스키마 설명을 압축해 턴당 입력 토큰을 줄이고, `<stance_execution>`을 `bot.structured.developer_guidance.constraints`로 통합해 불필요한 `desired_output` 키를 제거했습니다. `configs/personas.yml`에서 `miku` 한국어 1인칭을 `미쿠`로 단일화하고(`저/제` 제거) 첫 턴·단답·거절의 캐릭터 존재감과 `<dialog_examples>` 3종 균형을 보강했으며, `sosuke` 짧은 사실 응답의 서늘한 시선 유지와 노인·사극투(`~말이네`/`~걸세`) 억제 규칙을 추가했습니다. `eval/persona/` 하네스에 `WEB_SEARCH_MODE=native`·`vars.web_search` 분리, `miku` 1인칭·첫 턴 존재감 결정론적 검사, `T27` 단답 반희석 케이스를 추가했습니다. Fallback delta: none.
- **DeepSeek·Grok 퇴역:** `CHAT_PROVIDER=deepseek`, `DEEPSEEK_API_KEY[_FILE]`, DeepSeek Chat Completions 전송(`openaicompat/chat.rs`)과 readiness 검사, 분석 provider `deepseek`, `grok-` 모델용 단일 developer 지시 프로파일을 지웠습니다. `openaicompat`는 OpenAI Responses만 보내고 항상 키를 요구하며, 그림 생성기의 공급자 capability 검사도 함께 없앴습니다. 운영 `admin_ai_observations` 30일 보존 범위의 `deepseek` 행이 0건임을 확인했으며, 남아 있는 `DEEPSEEK_API_KEY` 운영 env는 더 이상 읽지 않습니다. Fallback delta: none.
- **Claude system 프롬프트 캐시 블록 분리:** Vertex·Gemini API·Claude가 쓰는 공통 지시 변환이 system 지시를 하나로 합치지 않고 계층과 캐시 경계마다 나눕니다. Claude는 이를 각각의 system text block과 `cache_control`로 보내 페르소나가 바뀌어도 공통 지시 블록의 캐시를 다시 쓰고, Vertex·Gemini API는 같은 조각을 이어 붙여 기존과 같은 `systemInstruction`을 보냅니다. Fallback delta: none.

## r1.0.39 - 2026-12-10

- **답변 outbox 페르소나 스냅샷 보존:** 상태 DB 마이그레이션 `0006_question_reply_outbox_persona.sql`로 `question_reply_outbox`에 `persona` 컬럼을 추가하고, 답변 스테이징 시점의 활성 페르소나 키(`default`/`sosuke`/`miku`)를 저장합니다. 배달 재시도 중 사용자가 페르소나를 바꾸거나 선호 조회에 실패하더라도 최종 세션 기록(`Turn.persona`)에는 생성 시점의 스냅샷을 우선 사용하고, 마이그레이션 이전 인플라이트 행(`persona = ''`)은 기존처럼 현재 컨텍스트로 fallback합니다. 완료(`clear_reply`)와 세션 삭제(`cancel_session_replies`) 시에는 `persona`를 비웁니다. Fallback delta: none.

## r1.0.38 - 2026-12-10

- **멀티 페르소나 v4.3 프롬프트·전환 격리·출력 가드·평가 하네스 고도화:** `configs/prompts.ko.yml`·`configs/personas.yml`·`configs/schemas/bot.json`에 비노출 프리밍 필드(`active_stance`, 최대 120자)와 언어별 적응형 이름·주어·어미 규칙, 모바일 문단 분할 기준, 간접 스키마 미러링 방지 규칙을 반영했습니다. `PersonaId` 다국어 별칭(`capubot`, `藍染惣右介`, `ミク`, `初音ミク`)을 추가하고, 세션 턴(`Turn.persona`)에 응답 페르소나를 선택 기록해 다른 페르소나로 전환된 뒤 이전 어시스턴트 발화에 `[previous_persona: <prev>]` 경계 표지를 붙여 히스토리 오염을 차단합니다. `memoryv2` 압축 프롬프트는 페르소나 중립적 3인칭 사실 문체(사용자 외부 화제 고유명사 보존)로 고정하고, `outputguard`에 내부 프롬프트 태그(`<persona_identity>`·`<active_persona>` 등, 범용 `<identity>` 제외)와 `[previous_persona:`·`[UNTRUSTED CONTEXT` 차단 규칙을 추가했습니다. `bot/answer/guarded.rs`는 `Offload::new(4 << 10, 4)` 인라인 임계값을 적용해 소형 입력의 불필요한 오프로드와 테스트 시계 경합을 없앴으며, `eval/persona/` Promptfoo A/B·품질·멀티턴·레드팀 평가 하네스를 추가했습니다. Fallback delta: none.
- **지정 사용자 이름 runbook 정정:** 정적 비밀 원본·manifest 변경은 `chatbotrs-ops`가 준비하고 `stack-platform-ops`를 거쳐 실행한다고 고치고, 점검할 컨테이너 이름을 `chatbotrs-bot`으로 바로잡았습니다. Fallback delta: none.
- **Go 퇴역 잔재 정리:** 메타에서 동기화하는 ast-grep 규칙 `.ast-grep/rules/no-comments.yml`에서 Go 블록(`no-comments-go`)을 지웠습니다. TLA+ `DrawQuota`·`WebhookInbox`·`WebhookInboxRecovery` 커버리지 문서의 Go 비교 절을 모델과 현재 구현의 차이로 다시 쓰고, 장기기억 퇴역 계약·이미지 quota runbook·feature map에서 Go 경로와 옛 서비스 이름을 지웠습니다. 배포 문서의 2026-10-23 Go 시절 배포·전용 CLIProxy 퇴역 기록과 날짜가 붙은 Go 시절 작업 문서·인계·리뷰 기록 6개를 지웠습니다(Git 이력에 남음). 시험이 읽지 않던 `cli.jsonl`의 Go 오류 문자열(`previous`) 156개를 지우고, provenance 시험 fixture의 출처를 `iris-client-rs`로 바꿨습니다. Fallback delta: none.
- **Go 비교 어댑터·골든 코퍼스와 PostgreSQL 시대 잔재 정리:** 시험의 Go 비교 어댑터(`Case { previous, expected, reason }`, golden의 `"previous"`·`"reason"`, `RUST_ONLY` 제외)를 모두 지우고 현재 Rust 기댓값만 비교합니다. `RUST_ONLY`로 빠져 있던 지표도 이제 단언합니다. Go 덤프 36개(5.61MB, `runtime/testdata/cli.jsonl` 포함)를 지우고 도메인 불변식·경계·오류 단위 시험으로 바꿔, `testdata/`가 47개 5.70MB에서 11개 94.2KB로 줄었습니다. `plaintext/quote.rs`와 내부 전용 `numeric::format_json`을 지웠고(`format_g`는 외부 계약이라 유지), `flags`·`resolve`, 관측 `# HELP` 문구, `promptguard` 정규식 오류 문구, `exposition` 시험의 `go_` 부정 단언을 정리했습니다. `scripts/ci/cargo-clippy-gate.py`의 파일 800줄 한도, 시험의 퇴역 PostgreSQL 비밀 키 4개, `retires_postgres_era_install` 시험을 지웠습니다. `--fresh-install` 대기 파일 이름은 `state-cutover.pending`에서 `fresh-install.pending`으로 바뀌었습니다. 이 파일은 신규 설치 때만 쓰므로 기존 상태 DB가 있는 배포에는 영향이 없습니다. 웹훅·상태 DB 스키마·`chatbot_state_origin` 영수증·지표 형식은 그대로입니다. Fallback delta: none.
