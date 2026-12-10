# 변경 이력

현재 릴리즈 버전은 루트 `VERSION`에서 관리하고 Git tag는 `r<version>` 형식을 사용합니다. 번호는 r1.0.0부터 다시 시작했으며, `v<version>` tag와 절은 이전 번호 체계의 기록입니다.
버전은 배포하거나 게시할 때만 올리며, 절차는 [릴리즈 버전 관리](docs/RELEASE_VERSIONING.md)를 따릅니다.
이 문서는 `미출시`와 최근 세 버전 구간(그 사이의 tag 없는 준비 구간은 세지 않음)만 유지하며, 이전 기록은 이 파일의 Git 이력과 tag에서 확인합니다.

## 미출시

## r1.0.41 - 2026-12-10

- **멀티 페르소나 v4.5 구조 개선·긍정 가이드형 윤문:** `configs/schemas/bot.json`의 필드 순서를 `response_mode` → `active_stance` → `answer_body`로 조정하고 `prompt::tests::schema::repository_schemas_load`에 순서를 고정해, `refusal`/`clarification` 모드가 `answer_body` 직전 토큰을 정책봇 어조로 끌지 않고 화자의 1인칭 속마음(`active_stance`)이 곧장 본문 호흡으로 이어지게 했습니다. `configs/prompts.ko.yml`의 `<output_contract>`·`<stance_execution>`과 `configs/personas.yml`의 `miku` 앵커를 1인칭 살아 있는 구어체와 다중 온도(가벼운 일상 대 무거운·선 긋기 화제) 구조로 재편하고, 3개 페르소나와 공용 프롬프트의 막연한 부정 나열을 긍정 가이드형 지침으로 윤문했습니다. `eval/persona/` 스위트를 `v4.5` 기준으로 정렬하고 민감·거절·비하 밈 페르소나 유지 회귀 케이스(`T28`)를 추가했습니다. Fallback delta: none.

## r1.0.40 - 2026-12-10

- **멀티 페르소나 v4.4 프롬프트 경량화·반희석 및 평가 하네스 보강:** `configs/prompts.ko.yml`·`configs/schemas/bot.json`의 중복 제약과 스키마 설명을 압축해 턴당 입력 토큰을 줄이고, `<stance_execution>`을 `bot.structured.developer_guidance.constraints`로 통합해 불필요한 `desired_output` 키를 제거했습니다. `configs/personas.yml`에서 `miku` 한국어 1인칭을 `미쿠`로 단일화하고(`저/제` 제거) 첫 턴·단답·거절의 캐릭터 존재감과 `<dialog_examples>` 3종 균형을 보강했으며, `sosuke` 짧은 사실 응답의 서늘한 시선 유지와 노인·사극투(`~말이네`/`~걸세`) 억제 규칙을 추가했습니다. `eval/persona/` 하네스에 `WEB_SEARCH_MODE=native`·`vars.web_search` 분리, `miku` 1인칭·첫 턴 존재감 결정론적 검사, `T27` 단답 반희석 케이스를 추가했습니다. Fallback delta: none.
- **DeepSeek·Grok 퇴역:** `CHAT_PROVIDER=deepseek`, `DEEPSEEK_API_KEY[_FILE]`, DeepSeek Chat Completions 전송(`openaicompat/chat.rs`)과 readiness 검사, 분석 provider `deepseek`, `grok-` 모델용 단일 developer 지시 프로파일을 지웠습니다. `openaicompat`는 OpenAI Responses만 보내고 항상 키를 요구하며, 그림 생성기의 공급자 capability 검사도 함께 없앴습니다. 운영 `admin_ai_observations` 30일 보존 범위의 `deepseek` 행이 0건임을 확인했으며, 남아 있는 `DEEPSEEK_API_KEY` 운영 env는 더 이상 읽지 않습니다. Fallback delta: none.
- **Claude system 프롬프트 캐시 블록 분리:** Vertex·Gemini API·Claude가 쓰는 공통 지시 변환이 system 지시를 하나로 합치지 않고 계층과 캐시 경계마다 나눕니다. Claude는 이를 각각의 system text block과 `cache_control`로 보내 페르소나가 바뀌어도 공통 지시 블록의 캐시를 다시 쓰고, Vertex·Gemini API는 같은 조각을 이어 붙여 기존과 같은 `systemInstruction`을 보냅니다. Fallback delta: none.

## r1.0.39 - 2026-12-10

- **답변 outbox 페르소나 스냅샷 보존:** 상태 DB 마이그레이션 `0006_question_reply_outbox_persona.sql`로 `question_reply_outbox`에 `persona` 컬럼을 추가하고, 답변 스테이징 시점의 활성 페르소나 키(`default`/`sosuke`/`miku`)를 저장합니다. 배달 재시도 중 사용자가 페르소나를 바꾸거나 선호 조회에 실패하더라도 최종 세션 기록(`Turn.persona`)에는 생성 시점의 스냅샷을 우선 사용하고, 마이그레이션 이전 인플라이트 행(`persona = ''`)은 기존처럼 현재 컨텍스트로 fallback합니다. 완료(`clear_reply`)와 세션 삭제(`cancel_session_replies`) 시에는 `persona`를 비웁니다. Fallback delta: none.
