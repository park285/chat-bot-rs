# 변경 이력

현재 릴리즈 버전은 루트 `VERSION`에서 관리하고 Git tag는 `r<version>` 형식을 사용합니다. 번호는 r1.0.0부터 다시 시작했으며, `v<version>` tag와 절은 이전 번호 체계의 기록입니다.
버전은 배포하거나 게시할 때만 올리며, 절차는 [릴리즈 버전 관리](docs/RELEASE_VERSIONING.md)를 따릅니다.
이 문서는 `미출시`와 최근 세 버전 구간(그 사이의 tag 없는 준비 구간은 세지 않음)만 유지하며, 이전 기록은 이 파일의 Git 이력과 tag에서 확인합니다.

## 미출시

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

## r1.0.51 - 2026-12-16

- 기동과 정기 점검에서 매번 암호 라이브러리를 초기화하던 비용을 줄였습니다. `iris-shared-h3`와 `iris-shared-healthprobe` 0.3.3을 사용하며 HTTP/3 연결과 인증서 검증은 매번 새로 합니다.
- 기존처럼 `/health`만 확인하며 주기와 장애 판정 기준을 유지합니다. 이전 이미지로 복구할 때는 이전 Quadlet을 함께 설치합니다.
