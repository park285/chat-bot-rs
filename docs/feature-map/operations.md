# 운영자 준비 상태와 정기 작업

운영자는 프로세스 생존과 작업 가능 상태를 구분하고, 자동 정리 뒤 남은 기록을 확인한다.

## 하위 기능

- 기동 시 상태 DB 마이그레이션, 기동 전 worker profile·공급자 사전 점검, readiness 캐시 갱신, 상태 DB origin 영수증 확인과 작업자 지표.
- 세션 목록의 유령 항목 정리, 멘션·분석·질문 usage·outbox·이미지 quota·inbox 보존 기간 정리, stale claim 회수, 대화 문맥 압축. 사용자가 보는 목록·사용량·다음 질문의 문맥에 영향을 준다.

## 사용자 경로

- 주 H3: `GET /health`, `/ready`, `/ready/runtime`, `/metrics`(선택).
  진단 listener: `/metrics`, `/diagnostics/workers`.
  [주 라우터](../../chatbot/src/app/routes.rs) · [지표](../../chatbot/src/app/metrics.rs) · [기동](../../chatbot/src/runtime/serve.rs).
- `chat-bot --check-worker-profile` 및 `--check-ai-providers`, `healthcheck`가 운영 CLI다.
  SQLite 상태 DB에 origin 영수증(`chatbot_state_origin`)이 없으면 writer를 시작하지 않는다.
  빈 상태의 `--fresh-install`, dead inbox 종결 `resolve-webhook-inbox-dead` [CLI](../../chatbot/src/runtime/cli.rs)와 [영수증 처리](../../crates/state/src/storage/statedb.rs)가 별도 단계다.
  `scripts/systemd/chatbotrs-daily-log-rollup.timer`는 별도 호스트 타이머(00:05)다.
  수동 종단 처리 절차는 [inbox 운영 문서](../current/runbooks/webhook-inbox.md)를 따른다.

[수신함 종결 명령](../../chatbot/src/runtime/resolve.rs)은 이미 이행한 DB에 연결해 전송 없이 종결 기록을 남깁니다.
출력 실패로 종료 코드 1이 돌아와도 종결이 반영됐을 수 있습니다.
[대조 절차와 수신함·발송함의 서로 다른 보존 기준](../current/runbooks/webhook-inbox.md#dead-보존-종결)을 확인하십시오.
[명령행 회귀 시험](../../chatbot/src/runtime/tests/commands.rs)은 출력 실패 후 동일한 요청을 다시 실행해 추가 변경이 없음을 확인합니다.

## verify 스크립트로 구동

```bash
scripts/verify/chatbotrs-runtime.sh cold-start
```

명령은 전용 상태 DB·캐시·암호·CA를 만들며 원격 Podman·운영 자격·환경 파일을 사용하지 않는다.
`cold-start`는 빈 SQLite 상태 디렉터리를 준비한다.
origin 영수증 없는 writer 기동 거절을 확인하고 실제 `chat-bot --fresh-install`로 `fresh` 영수증을 받아야 한다.
상태 DB는 `wire state-sql`의 읽기 전용 연결로만 대조한다.
실행 중인 bot 옆에서 없는 ID로 `resolve-webhook-inbox-dead`를 실행해 쓰기 잠금 오류가 아닌 검사 거절(`dead-resolution-refusal.log`)과 이후 질문 처리를 확인한다.
`missing-origin-refusal.log`·`origin.after.json`, `valkey-generations`의 서로 다른 두 run ID, [스레드 문맥](sessions.md), [중복 영수증](admission.md)까지 확인한다.

## 함정

성공은 `exit-codes.txt`의 `drive=0`과 `cleanup=0` 모두가 있어야 한다.
`/health`나 컨테이너 기동만으로 판정하지 않는다.
표본은 한 방·사용자·스레드의 질문 두 개와 고정 하나다.
전체 데이터량, TTL 경계·압축 세그먼트·대용량 첨부, 실제 모델/카카오 전달, 다중 writer 장애, 운영 ACL·직접 TLS Valkey·백업·systemd 배포는 이 명령이 검증하지 않는다.
원본이나 이미지가 없거나 검사가 실패하면 해당 경로는 미검증이다.

0007까지 적용된 상태에서 새 바이너리를 시작할 때는 [이행 전 점검](../current/runbooks/webhook-inbox.md)을 먼저 확인하십시오.
`cold-start`의 새 DB로는 0009가 이미 시도한 구버전 작업을 분류하는 방식이나 원문 삭제를 검증할 수 없습니다.
0007 DB를 별도로 구성하는 [이행 시험](../../crates/quota/src/tests/command_migration.rs)을 사용하십시오.
