# 변경 이력

현재 릴리즈 버전은 루트 `VERSION`에서 관리하고 Git tag는 `r<version>` 형식을 사용합니다. 번호는 r1.0.0부터 다시 시작했으며, `v<version>` tag와 절은 이전 번호 체계의 기록입니다.
버전은 배포하거나 게시할 때만 올리며, 절차는 [릴리즈 버전 관리](docs/RELEASE_VERSIONING.md)를 따릅니다.
이 문서는 `미출시`와 최근 세 버전 구간(그 사이의 tag 없는 준비 구간은 세지 않음)만 유지하며, 이전 기록은 이 파일의 Git 이력과 tag에서 확인합니다.

## 미출시

- 작업 레인이 접수한 `JobRun`을 다시 박싱하지 않고 작업별 기록 범위 안에서 바로 실행합니다. Future를 만드는 중의 결과 보고와 패닉이 그 작업의 정산 한 번으로 이어지는 동작은 같으며, 이를 확인하는 회귀 시험을 추가했습니다.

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

## r1.0.50 - 2026-12-15

- 입력 준비나 대기열 등록이 실패했을 때 기존 대화가 지워지지 않도록 세션 계획과 저장을 분리했습니다. 그림과 질문이 겹쳐도 선택한 대화와 미완료 답변을 보호합니다.
- 모델이 응답을 시작한 후에는 같은 요청을 다시 보내지 않습니다. `AI_HEDGE_AFTER`를 따로 지정하지 않은 환경은 기본값이 20초에서 0으로 바뀌어 병렬 보조 요청이 꺼집니다.
- 답변·그림·요약·팩콘의 전송과 정산에서 처리권을 확인합니다. 처리권이 바뀐 작업은 새 발송과 영수증 기록을 중단하고, 확인된 답변의 사용량과 대화 기록은 복구할 수 있도록 보존합니다.
- 웹훅 중복 확인 쓰기를 묶고 빈 수신함의 쓰기와 대화방 선두 탐색을 줄였습니다. 강제 종료 중의 새 선점을 차단하고 세션과 멘션의 만료 처리 비용을 줄였습니다.
- **운영 이행**에는 SQLite 0008~0012가 포함됩니다. 0009는 실행 여부를 판정할 수 없는 과거 작업을 수동 검토로 옮기며 원문을 지웁니다. 전환 전 [대상 수와 백업 복원](docs/current/runbooks/webhook-inbox.md)을 검증하십시오. 이행된 DB에는 구버전 바이너리를 사용하지 마십시오.
- [부채 감사](docs/current/REFACTORING_AUDIT.md)에 경합 재현과 성능 비교를 기록했습니다. 실제 페르소나 설정, 모듈 의존 방향, 처리권과 복구 불변식을 검사합니다.
