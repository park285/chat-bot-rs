# 변경 이력

현재 릴리즈 버전은 루트 `VERSION`에서 관리하고 Git tag는 `r<version>` 형식을 사용합니다. 번호는 r1.0.0부터 다시 시작했으며, `v<version>` tag와 절은 이전 번호 체계의 기록입니다.
버전은 배포하거나 게시할 때만 올리며, 절차는 [릴리즈 버전 관리](docs/RELEASE_VERSIONING.md)를 따릅니다.
이 문서는 `미출시`와 최근 세 버전 구간(그 사이의 tag 없는 준비 구간은 세지 않음)만 유지하며, 이전 기록은 이 파일의 Git 이력과 tag에서 확인합니다.

## 미출시

## r1.0.38 - 2026-12-10

- **멀티 페르소나 v4.3 프롬프트·전환 격리·출력 가드·평가 하네스 고도화:** `configs/prompts.ko.yml`·`configs/personas.yml`·`configs/schemas/bot.json`에 비노출 프리밍 필드(`active_stance`, 최대 120자)와 언어별 적응형 이름·주어·어미 규칙, 모바일 문단 분할 기준, 간접 스키마 미러링 방지 규칙을 반영했습니다. `PersonaId` 다국어 별칭(`capubot`, `藍染惣右介`, `ミク`, `初音ミク`)을 추가하고, 세션 턴(`Turn.persona`)에 응답 페르소나를 선택 기록해 다른 페르소나로 전환된 뒤 이전 어시스턴트 발화에 `[previous_persona: <prev>]` 경계 표지를 붙여 히스토리 오염을 차단합니다. `memoryv2` 압축 프롬프트는 페르소나 중립적 3인칭 사실 문체(사용자 외부 화제 고유명사 보존)로 고정하고, `outputguard`에 내부 프롬프트 태그(`<persona_identity>`·`<active_persona>` 등, 범용 `<identity>` 제외)와 `[previous_persona:`·`[UNTRUSTED CONTEXT` 차단 규칙을 추가했습니다. `bot/answer/guarded.rs`는 `Offload::new(4 << 10, 4)` 인라인 임계값을 적용해 소형 입력의 불필요한 오프로드와 테스트 시계 경합을 없앴으며, `eval/persona/` Promptfoo A/B·품질·멀티턴·레드팀 평가 하네스를 추가했습니다. Fallback delta: none.
- **지정 사용자 이름 runbook 정정:** 정적 비밀 원본·manifest 변경은 `chatbotrs-ops`가 준비하고 `stack-platform-ops`를 거쳐 실행한다고 고치고, 점검할 컨테이너 이름을 `chatbotrs-bot`으로 바로잡았습니다. Fallback delta: none.
- **Go 퇴역 잔재 정리:** 메타에서 동기화하는 ast-grep 규칙 `.ast-grep/rules/no-comments.yml`에서 Go 블록(`no-comments-go`)을 지웠습니다. TLA+ `DrawQuota`·`WebhookInbox`·`WebhookInboxRecovery` 커버리지 문서의 Go 비교 절을 모델과 현재 구현의 차이로 다시 쓰고, 장기기억 퇴역 계약·이미지 quota runbook·feature map에서 Go 경로와 옛 서비스 이름을 지웠습니다. 배포 문서의 2026-10-23 Go 시절 배포·전용 CLIProxy 퇴역 기록과 날짜가 붙은 Go 시절 작업 문서·인계·리뷰 기록 6개를 지웠습니다(Git 이력에 남음). 시험이 읽지 않던 `cli.jsonl`의 Go 오류 문자열(`previous`) 156개를 지우고, provenance 시험 fixture의 출처를 `iris-client-rs`로 바꿨습니다. Fallback delta: none.
- **Go 비교 어댑터·골든 코퍼스와 PostgreSQL 시대 잔재 정리:** 시험의 Go 비교 어댑터(`Case { previous, expected, reason }`, golden의 `"previous"`·`"reason"`, `RUST_ONLY` 제외)를 모두 지우고 현재 Rust 기댓값만 비교합니다. `RUST_ONLY`로 빠져 있던 지표도 이제 단언합니다. Go 덤프 36개(5.61MB, `runtime/testdata/cli.jsonl` 포함)를 지우고 도메인 불변식·경계·오류 단위 시험으로 바꿔, `testdata/`가 47개 5.70MB에서 11개 94.2KB로 줄었습니다. `plaintext/quote.rs`와 내부 전용 `numeric::format_json`을 지웠고(`format_g`는 외부 계약이라 유지), `flags`·`resolve`, 관측 `# HELP` 문구, `promptguard` 정규식 오류 문구, `exposition` 시험의 `go_` 부정 단언을 정리했습니다. `scripts/ci/cargo-clippy-gate.py`의 파일 800줄 한도, 시험의 퇴역 PostgreSQL 비밀 키 4개, `retires_postgres_era_install` 시험을 지웠습니다. `--fresh-install` 대기 파일 이름은 `state-cutover.pending`에서 `fresh-install.pending`으로 바뀌었습니다. 이 파일은 신규 설치 때만 쓰므로 기존 상태 DB가 있는 배포에는 영향이 없습니다. 웹훅·상태 DB 스키마·`chatbot_state_origin` 영수증·지표 형식은 그대로입니다. Fallback delta: none.

## r1.0.37 - 2026-12-09

- **Nano Banana 3(`gemini-nano-banana-3`) 이미지 생성·편집 지원 및 기본 백엔드 전환:** `IMAGE_PROVIDER`(`gemini`|`vertex`|`openai`, 기본 `gemini`), `IMAGE_GENERATION_SIZE`(기본 `2K`), `IMAGE_GENERATION_ASPECT_RATIO`(기본 비움), `IMAGE_GENERATION_THINKING_LEVEL`(기본 `medium`)을 추가하고 Gemini/Vertex `:generateContent` 기반 단일 호출 이미지 생성(내장 Google 웹+이미지 검색 그라운딩)과 인라인 이미지 편집(`image/png`·`image/jpeg`·`image/webp` 전송 전 정규화 및 환불 계약)을 구현했습니다. 기존 OpenAI 2단계 그라운딩·편집 백엔드(`IMAGE_PROVIDER=openai`)와 일일 이미지 할당량·`draw_operations` 원장 정산 계약은 그대로 유지하며, 공급자별 모델 계열 검증(`gemini-*` vs OpenAI)·비스트리밍 헤더 타임아웃(`deadline` 맞춤)·`GOOGLE_SEARCH_IMAGE` 검색 호출 집계·`gemini-nano-banana-3` 토큰 단가(`gemini-images-2026-12-08`, `image_output == 0` 포함)를 적용했습니다. Fallback delta: none.

## r1.0.36 - 2026-12-09

- **공유 라이브러리 버전 상향:** `iris-client-rs` 0.3.1(웹훅 서명 검증과 서명 헤더 복사 축소), `iris-shared-logging` 0.2.2(로그 필드 병합 복사 축소), `iris-shared-httputil` 0.2.1(aws-lc-rs 상수 시간 비교)로 올리고, crates.io에서 yank된 serde·serde_core·serde_derive 1.0.229를 1.0.230으로 올렸습니다. Fallback delta: none.
- **상태 DB 쓰기 트랜잭션의 SQL 컴파일 재사용:** `storage/statedb.rs`의 `Tx::execute`·`Tx::query_row`가 연결의 prepared statement cache를 거치도록 해, 웹훅 nonce 기록·inbox 수락·claim·settle을 비롯한 쓰기 SQL을 호출마다 다시 컴파일하지 않습니다. 정적 SQL이 약 200개라 기본 캐시 용량 16에서는 LRU가 계속 밀려나 오히려 느려지므로(실측), 쓰기 연결의 캐시 용량을 256으로 잡습니다. 실제 스키마에서 웹훅 경로 SQL 6개를 실행하는 데 드는 CPU가 246~312µs에서 92~103µs로 줄었습니다(트랜잭션 롤백, fsync 제외 마이크로벤치). 이미지 답장의 `client_request_id` 계산에서 hex 다이제스트의 공백 정규화 단계를 뺐고 값은 같습니다. Fallback delta: none.
- **웹훅 수락의 본문 복사와 메시지 복제 제거:** inbox 수락이 `iris-client`가 넘긴 본문 `Bytes`를 그대로 TEXT로 바인딩해 본문 전체를 `String`으로 복사하지 않습니다. UTF-8 검사와 거절 결과는 같습니다. 멘션 recorder는 `AdmissionRecorder::prepare_admission`이 쓰기 잠금 밖에서 입력을 미리 만들고 같은 트랜잭션에서 기록하므로, 수락마다 하던 `Message` 전체 복제가 없어지고 단일 writer를 쥔 시간도 줄어듭니다. 멘션 기능이 꺼져 있으면 준비 단계도 건너뜁니다. prompt guard 평가 이벤트는 정책 다이제스트를 복제하지 않고 `Arc<str>`로 공유합니다(재지 않음). Fallback delta: none.
- **Go lint 규칙 제거:** Go 퇴역에 따라 메타에서 동기화하던 ast-grep 규칙 `.ast-grep/rules/no-real-sleep-in-go-tests.yml`을 지웠습니다. Fallback delta: none.
- **문서의 Go 시절 참조 정리:** 로그 롤링 정책은 shared-rs `logging`(`iris-shared-logging`, crates.io 버전 고정)을, webhook inbox runbook은 `iris_client::webhook::decode_message`와 `manual_review_inbox.sql`을 기준으로 다시 썼습니다. Fallback delta: none.
