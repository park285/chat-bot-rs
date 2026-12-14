# 변경 이력

현재 릴리즈 버전은 루트 `VERSION`에서 관리하고 Git tag는 `r<version>` 형식을 사용합니다. 번호는 r1.0.0부터 다시 시작했으며, `v<version>` tag와 절은 이전 번호 체계의 기록입니다.
버전은 배포하거나 게시할 때만 올리며, 절차는 [릴리즈 버전 관리](docs/RELEASE_VERSIONING.md)를 따릅니다.
이 문서는 `미출시`와 최근 세 버전 구간(그 사이의 tag 없는 준비 구간은 세지 않음)만 유지하며, 이전 기록은 이 파일의 Git 이력과 tag에서 확인합니다.

## r1.0.48 - 2026-12-14

- **페르소나 준수율 개선 및 미쿠 설명 문체 정비:** `configs/prompts.ko.yml`의 앞단 공통 가드레일과 중복·어시스턴트형 지시를 경량화해 `<active_persona>` 우선순위를 높이고, `configs/personas.yml`의 `miku`에서 수식·개념·이미지·기술 설명의 강의체·표제어 개조식·상투적 후속 제안을 억제하며 가벼운 지식·개념 설명의 16세 구어 호응과 1회 이하 `♪` 기준을 정비했습니다. `eval/persona/`에 구어체 후속 제안·강의체/표제어 개조식 검사(`miku_no_lecture_style`)와 회귀 케이스 `T30-miku-math-concept`를 추가했습니다.

## r1.0.47 - 2026-12-14

- 웹훅 수신 시 본문을 읽기 전에 서명과 콘텐츠 유형을 확인합니다. 중복 검사와 수신 기록의 기한은 SQLite 저장소에서 관리하고 SDK는 커밋 결과를 기다립니다. `iris-client-rs` 0.3.4, `iris-shared-h3` 0.3.2, `iris-shared-sqlitedb` 0.3.1, `redis` 1.8.5를 적용했습니다.
- H3 서버는 개인 키 파일의 권한을 확인합니다. SQLite는 임시 데이터를 메모리에 저장합니다.

## r1.0.46 - 2026-12-13

- **세션 상한 기본값 축소 및 자동 정리(생성 시·주기적 prune):** 사용자당 세션 상한 기본값(`SESSION_MAX_COUNT`)을 `50`에서 `20`으로 낮추고, 새 세션 생성(`!질문`, `!그림`, `!세션 새로`) 시 상한에 도달하면 고정(pin)·미정산 답장(`question_reply_outbox`)·진행 중 그림 작업(`draw_operations`)·삭제 진행 중(`session_deletion_tombstones`) 세션을 제외한 오래된 만료 세션부터 같은 SQLite 쓰기 트랜잭션 안에서 자동 정리합니다. `state_expiry` 주기 루프에도 `session` 도메인을 추가해 상한 초과 세션과 `SESSION_TTL`이 지난 미인덱스 `session_metadata`를 1분 간격으로 정리하되, `InMemoryLocker`에 활성 작업 락(`Session`·`Ask`·`Draw`·`Image`)이 잡힌 소유자와 비정규 레거시 행은 건너뜁니다.
- **세션 상한 도달 전용 오류 안내 및 작업 락 순서 정렬:** 모든 세션이 고정·미정산·진행 중 상태로 보호되어 자동 정리로 공간을 확보하지 못하면 `bot.session.errors.max_count` 안내 메시지를 반환하도록 분리했습니다. `!질문`, 이미지 `!질문`, `!그림`, `!세션 새로`가 세션을 생성·전환·정리하기 전에 작업 락을 먼저 확보하도록 순서를 맞추고, 루트 세션 채택(`resolve_root`) 시 활성 포인터 만료 시각을 갱신하며, `session_sequence_counters` 부재 시에도 시퀀스가 역행하지 않도록 채번을 정리보다 먼저 실행합니다. 형식 모델 세 개(`DrawQuota`, `WebhookInbox`, `WebhookInboxRecovery`)의 `seal.sha256`과 `COVERAGE.md`를 동기화했습니다(모델 동작 변경 없음). Fallback delta: none.
