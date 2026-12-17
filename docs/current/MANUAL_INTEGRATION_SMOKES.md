# 수동 통합 스모크 실행 계약

이 저장소에는 외부 provider를 접촉해 기본 테스트와 자동 CI에서 의도적으로 제외한 스모크가 있습니다. 이 경로들은 자동화 누락이 아닌 **명시적 수동 전용 검증**이며, 실행자는 대상과 비용·비밀정보 사용을 확인한 뒤 실행해야 합니다.

## 공통 실행기

저장소 루트에서 다음 runner를 사용합니다.

```bash
bash scripts/ci/manual-smokes.sh <claude-live|openai-live|vertex-live|gemini-live>
```

각 스모크는 `#[ignore]`가 붙은 Rust 테스트 하나입니다. runner는 해당 `RUN_*_LIVE_SMOKE=true`를 설정하고 `cargo test --locked -p chat-bot --lib <테스트 경로> -- --ignored --exact`로 정확히 그 테스트만 실행합니다. 일반 `cargo test` 또는 pre-push gate는 이 스모크를 실행하지 않습니다.

| 모드 | 게이트 변수 | 테스트 | 필요한 설정 |
| --- | --- | --- | --- |
| `claude-live` | `RUN_CLAUDE_LIVE_SMOKE` | `tests::provider::claude::claude_live_smoke` | `ANTHROPIC_API_KEY[_FILE]`, `ANTHROPIC_WORKSPACE_ID`, `CHAT_MODEL` |
| `openai-live` | `RUN_OPENAI_LIVE_SMOKE` | `tests::provider::openaicompat::openai_responses_live_smoke` | `OPENAI_API_KEY[_FILE]`, `CHAT_MODEL`(공식 OpenAI API 전용) |
| `vertex-live` | `RUN_VERTEX_LIVE_SMOKE` | `tests::provider::vertexai::vertex_live_smoke` | `GOOGLE_APPLICATION_CREDENTIALS`, `GOOGLE_CLOUD_PROJECT`, `CHAT_MODEL` |
| `gemini-live` | `RUN_GEMINI_LIVE_SMOKE` | `tests::provider::vertexai::gemini_api_live_smoke` | `GEMINI_API_KEY[_FILE]`, `CHAT_MODEL` |

계약:

- 실제 외부 provider를 호출하므로 네트워크 사용, 과금, rate limit이 발생할 수 있습니다. 실행 전 비용 승인이 필요합니다.
- 비밀값을 명령행 인자나 로그에 출력하지 않습니다. 가능하면 secret file을 사용합니다.
- 일회용 Valkey·SQLite·Iris 대역으로 webhook부터 답장까지 확인하는 검사는 `scripts/verify/chatbotrs-runtime.sh`가 맡습니다.

## Iris 연결 도구

Iris에 실제로 연결하는 수동 점검은 `tools/chatbot-tools`의 하위 명령이 맡습니다.

| 명령 | 용도 | 입력 |
| --- | --- | --- |
| `bash scripts/http3-control-smoke.sh` | `chatbot-tools http3-control-smoke`로 Iris H3 제어 경로 확인 | `CHATBOTRS_HTTP3_LIVE_SMOKE=1`, `IRIS_TRANSPORT=h3`, `IRIS_BASE_URL`, `IRIS_H3_CA_FILE`, `IRIS_H3_SERVER_NAME` |
| `cargo run -q -p chatbot-tools --locked -- iris-profile-media-smoke -case <roomID:userID>` | 프로필 이미지 조회 경로 확인(`-case` 반복 가능, `-timeout`) | `IRIS_BASE_URL`, `IRIS_TRANSPORT`, `IRIS_H3_CA_FILE`, `IRIS_H3_SERVER_NAME`, `IRIS_BOT_TOKEN[_FILE]`, `IRIS_HTTP_TIMEOUT_SECONDS` |
| `cargo run -q -p chatbot-tools --locked -- http3-loadtest -url <URL> -ca <PEM>` | HTTP/3 GET 부하 측정(`-transport`, `-duration`, `-concurrency`, `-timeout`, `-server-name`) | 명령행 플래그 |

## 자동화 경계

이 스모크를 자동화하려면 repository secret, 허용 provider, 비용 상한, 실행 주기와 실패 대응 정책에 대한 별도 승인이 필요합니다. 승인 전에는 scheduled 또는 PR workflow에 배선하지 않습니다.
