# 변경 이력

현재 릴리즈 버전은 루트 `VERSION`에서 관리하고 Git tag는 `r<version>` 형식을 사용합니다. 번호는 r1.0.0부터 다시 시작했으며, `v<version>` tag와 절은 이전 번호 체계의 기록입니다.
버전은 배포하거나 게시할 때만 올리며, 절차는 [릴리즈 버전 관리](docs/RELEASE_VERSIONING.md)를 따릅니다.
이 문서는 `미출시`와 최근 세 버전 구간(그 사이의 tag 없는 준비 구간은 세지 않음)만 유지하며, 이전 기록은 이 파일의 Git 이력과 tag에서 확인합니다.

## 미출시

- **의존성 갱신과 h3 패닉 노출 제거:** `iris-shared-h3` 0.3.1, `iris-shared-healthprobe` 0.3.1, `iris-shared-sqlitedb` 0.3.0, `iris-client-rs` 0.3.2로 올리고 호환 범위 의존성을 갱신했습니다. 이전 `iris-shared-h3` 0.3.0은 h3 0.0.8을 써서, 인바운드 웹훅·관리 경로에 인증 전 상대가 잘린 DATA 프레임과 FIN을 보내면 요청 태스크가 h3 단언으로 패닉했습니다(hyperium/h3#386). 이제 연결이 `H3_FRAME_ERROR`로 닫힙니다. `sqlitedb`가 재노출하는 `rusqlite` 0.44에 맞춰 `ToSqlOutput` 대신 `ValueRef`를 직접 바인딩하고 `extended_code`(`NonZero<i32>`)를 `get()`으로 읽습니다. 저장 값과 오류 분류는 같습니다. `rusqlite` 0.44(`libsqlite3-sys` 0.41)로 번들 SQLite가 3.54.1에서 3.55.0으로 바뀝니다. `cpufeatures` 0.3.2가 새로 들인 빌드 스크립트(`rustc --print target-features`로 `OUT_DIR`에 매크로 생성)를 검토해 `deny.toml` 허용 목록에 버전을 고정해 넣었습니다. 형식 모델 세 개의 `seal.sha256`을 갱신했습니다(모델 동작에 닿는 변경 없음). Fallback delta: none.

## r1.0.43 - 2026-12-11

- **Quadlet 재배포 시 Azure Key Vault 관문 drop-in 보존 및 사전 검사 전 시크릿 갱신:** `scripts/lib/chatbotrs-quadlet.sh`에 정규 `50-iris-vault-gate.conf` 검증·스테이징(`inspect_chatbotrs_vault_gate_dropins`, `stage_chatbotrs_vault_gate_dropins`)을 추가해 `/etc/containers/systemd/chat-bot-rs` 전체 교체 및 `.chatbotrs-quadlet.previous` 복구 시에도 `tools/ops/vault-publish.py`가 설치한 두 유닛(`chatbotrs-bot`·`chatbotrs-bot-preflight`)의 관문 drop-in을 유지하고, 부분 누락·바이트 변조·심볼릭 링크·비정규 권한·비관리 drop-in은 호스트 변경 전에 거부합니다. 관문이 설치된 호스트에서는 `scripts/chatbotrs-redeploy.sh`가 후보 바이너리 출처 검증·`quadlet -dryrun`·`daemon-reload` 통과 직후(기존 writer 정지 전) `iris-vault-gate@chatbotrs-bot.service`를 실행해 `/etc/stack-secrets/chatbotrs/`를 최신 고정 버전으로 동기화한 뒤 입력 검증·`bot-interpolated.env.candidate` 보간·`quadlet.env` 기록 및 `chatbotrs-bot-preflight.service` 사전 검사를 수행합니다. `tools/chatbot-tools/tests/scripts/`에 실제 Podman Quadlet 생성기 기반 보존·거부·복구 및 빈 tmpfs 갱신·실패 시 writer 유지 통합 테스트를 추가했습니다. Fallback delta: none.

## r1.0.42 - 2026-12-10

- **페르소나 정적 퓨샷 제거 및 `miku` 사실·검색 구어체 교정:** `configs/personas.yml`에서 세 페르소나(`default`·`sosuke`·`miku`)의 `<dialog_examples>` 블록을 제거해 2문장 단답 리듬·장식 표식 과적합을 없애고 턴당 입력 토큰을 줄였으며, `chatbot/src/bot/promptcomposer/tests/layout.rs`의 정적 예시 개수 검사를 페르소나 앵커 `GenerationProtection` 보호 검증(`repository_personas_protect_their_identity`)으로 정리하고 `docs/feature-map/preferences.md`를 4개 슬롯 구조에 맞춰 동기화했습니다. `miku`의 기본 종결 목록에서 `-거든요`를 분리해 병렬 연결(`-(이)랑`, `-고요`) 중심으로 다듬고(이유·배경 설명에만 허용, 단순 사실 나열 말미 배제), `♪` 제외 대상에 사실·검색 안내를 복원했으며, `configs/prompts.ko.yml` `<grounding_and_search>`에 위키·기사식 번역투 병렬(`A와 B, 그리고 C는`) 억제 지침을 보강했습니다. `eval/persona/`에 `no_dangling_geodeunyo` 결정론적 검사와 병렬 크레딧 전달 회귀 케이스(`T29-miku-credit-facts`)를 추가했습니다. Fallback delta: none.

## r1.0.41 - 2026-12-10

- **멀티 페르소나 v4.5 구조 개선·긍정 가이드형 윤문:** `configs/schemas/bot.json`의 필드 순서를 `response_mode` → `active_stance` → `answer_body`로 조정하고 `prompt::tests::schema::repository_schemas_load`에 순서를 고정해, `refusal`/`clarification` 모드가 `answer_body` 직전 토큰을 정책봇 어조로 끌지 않고 화자의 1인칭 속마음(`active_stance`)이 곧장 본문 호흡으로 이어지게 했습니다. `configs/prompts.ko.yml`의 `<output_contract>`·`<stance_execution>`과 `configs/personas.yml`의 `miku` 앵커를 1인칭 살아 있는 구어체와 다중 온도(가벼운 일상 대 무거운·선 긋기 화제) 구조로 재편하고, 3개 페르소나와 공용 프롬프트의 막연한 부정 나열을 긍정 가이드형 지침으로 윤문했습니다. `eval/persona/` 스위트를 `v4.5` 기준으로 정렬하고 민감·거절·비하 밈 페르소나 유지 회귀 케이스(`T28`)를 추가했습니다. Fallback delta: none.
