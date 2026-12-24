# 개인 답장 위치와 페르소나

사용자별로 답장 위치와 질문에 적용할 말투를 저장한다.

## 하위 기능

스레드 답장 켜기/끄기, 페르소나 선택지 조회·변경, 알 수 없는 이름 거절.

## 사용자 경로

`!질문 쓰레드 켜기|끄기`에서 `스레드`, `인쓰레드`도 받는다. `!질문 페르소나`로 목록을 보고 `!질문 페르소나 미쿠`처럼 지정한다. [명령 및 별칭](../../crates/emoticon/src/parse/question.rs) · [변경](../../crates/service/src/commands/preferences.rs) · [페르소나](../../crates/service/src/commands/persona.rs).

`!질문 페르소나 메스가키`는 장난스러운 반말로 답하되 잘못된 전제는 근거를 들어 바로잡는다. `メスガキ`, `mesugaki`로도 선택할 수 있다. 긴급한 상황에서는 놀리지 않고, 공지나 이메일 본문은 요청한 문체로 쓴다. `!질문 페르소나 기본`으로 카푸봇으로 돌아간다.

## 질문 프롬프트의 책임 경계

[기본 프롬프트](../../configs/prompts.ko.yml)는 `<security_boundary>`, `<response_envelope>`, `<output_contract>`, `<grounding_and_search>`, `<task_constraints>`, `<stance_execution>`, `<output_hygiene>` XML 블록으로 보안·페르소나 전환 경계·JSON 스키마·근거·검색·사실 오류 교정·번역투 2인칭 억제·카카오톡 모바일 줄바꿈·원문/코드 보존·후속 제안 금지 같은 공통 계약만 간결하게 정의하며 특정 페르소나의 대화 문체를 두지 않는다(`default`의 명시적 격식 보고서 예외만 허용). 기본 카푸봇(`persona.default.anchor`)과 등록 페르소나(`sosuke`, `miku`, `mesugaki`)는 모두 [페르소나 앵커](../../configs/personas.yml)의 `<active_persona>` 블록 안에 `<persona_identity>`, `<relational_stance>`, `<anti_assistant_boundary>`(성향 수준 역역할 프롬프팅), `<voice_style>` 4개 슬롯으로 분리되어 언어별 적응형 이름·1인칭, Soft-Steering 방어, 관계 온도·말투·일상 반응을 독립적으로 소유한다. [구조화 응답 스키마](../../configs/schemas/bot.json)는 `response_mode` 뒤·`answer_body` 앞의 비공개 `active_stance` 필드로 화자의 1인칭 구어 속마음과 호흡을 먼저 고정하며, [응답 파서](../../crates/features/src/response/parser.rs) 경계에서 `active_stance`를 폐기해 사용자 답장이나 세션 기록으로 노출하지 않는다. [Composer](../../crates/features/src/promptcomposer.rs)는 페르소나 중립 공통 prefix에 캐시 경계를 두고 활성 페르소나 앵커만 뒤쪽 identity 슬롯에 붙여 프롬프트 캐시 재사용(Claude는 계층별 system text block으로 분리)과 페르소나 간 오염 차단을 함께 유지하며, 직전과 다른 페르소나가 작성한 과거 어시스턴트 턴에는 `[previous_persona: <id>]` 표지를 붙여 전환 직후의 히스토리 말투 오염을 차단한다. [출력 가드](../../crates/guard/src/outputguard/rules.rs)는 내부 프롬프트 XML 태그명 유출을 차단하되 사용자가 제공한 일반 XML 입력은 허용한다.

## verify 스크립트로 구동

```bash
run=$(scripts/verify/chatbotrs-runtime.sh preference)
cat "$run/step-1/webhook.json" "$run/step-1/replies.jsonl" "$run/preferences.txt" "$run/exit-codes.txt"
```

초기 빈 DB에서 42가 끄기를 요청한다. 루트 전송 안내와 별도로 SQLite 상태 DB에서 읽은 유일한 행 `42|0`이 필요하다. 페르소나 조회는 다음과 같다.

```bash
scripts/verify/chatbotrs-runtime.sh message '!질문 페르소나' '고를 수 있는 페르소나'
```

## 함정

스레드 끄기는 outbound 위치만 바꾼다. inbound 스레드의 세션 및 이미지 참조를 없애지 않는다. 이 실행은 카카오 클라이언트의 실제 표시를 보증하지 않는다.

검출력 확인(2026-11-18): 저장소 밖 사본에서만 thread 답장 설정 저장 SQL(현재 `crates/state/src/storage/userprefs/queries/set_thread_replies_enabled.sql`)의 저장 값을 `NOT`으로 뒤집어 봇을 다시 빌드했다. 같은 명령에서 정상 빌드와 변이 빌드 모두 HTTP 200, `completed|1|{}|`, 같은 루트 전송 안내를 냈다. 정상은 `42|f`로 종료 0, 변이는 `Expected preferences 42|f, observed 42|t`로 종료 1이었다. 양쪽 모두 `cleanup=0` 뒤 증거를 다시 읽었다. 이는 답장만 검사하면 놓칠 수 있는 저장 오류의 예이며 제품 결함 보고가 아니다.
