# 대화 세션 관리

세션 목록에서 이전 대화를 선택하거나 새 대화를 만들고 고정·해제·삭제할 수 있다.

## 하위 기능

목록·생성·명시적 불러오기, 고정·해제, 삭제와 현재 대상 초기화. 대화 턴과 세션 목록·고정 상태의 정본은 SQLite 상태 DB다. 임시 Valkey가 비어도 기존 대화를 이어야 한다.

## 사용자 경로

`!세션`, `!세션 새로`, `!세션 1`, `!세션 핀 1`, `!세션 핀해제 1`, `!세션 삭제 1`, `!리셋`. [문법](../../chatbot/src/bot/parse/session.rs) · [세션 명령](../../chatbot/src/bot/sessioncmd/commands.rs) · [관리자 경로](admin.md).

## verify 스크립트로 구동

```bash
scripts/verify/chatbotrs-runtime.sh message '!세션' '세션이 없습니다'
scripts/verify/chatbotrs-runtime.sh cold-start
```

새 DB·Valkey에서 빈 목록을 확인한다. 여러 조작이 필요하면 `scenario`에 서로 다른 수신 순서로 넣어 같은 인스턴스에서 처리한다.

`cold-start`는 42가 방 81의 스레드 701에 질문하고 1번 세션을 고정한 뒤 writer를 정지하고 Valkey를 교체한다. 새 인스턴스의 `cold-dbsize`는 `0`이어야 한다. `session.before.json`과 `session.restored.json`의 원래 두 턴, `pinned.before`의 세션 ID와 상태 DB 목록을 대조한다. 후속 질문 후에는 `session.continued.json`에 네 턴이 있고 `provider.log`의 같은 생성 입력에 원래 질문과 후속 질문의 서로 다른 표식이 모두 있어야 한다. 대역의 고정 답변만으로는 이어진 대화를 판정하지 않는다.

## 함정

명시적 불러오기는 그 명령에 연결된 스레드에만 적용한다. 이후 일반 채팅의 독립 질문을 전역 활성 포인터에 합치면 안 된다. 소유자 세션 수가 `SESSION_MAX_COUNT`(기본 20) 이상이면 새 세션 생성과 주기 `state_expiry`가 고정·진행 중 outbox 답변·진행 중 그림 작업·삭제 진행 중 상태가 아니고 활성 작업 락이 잡히지 않은 오래된 세션부터 자동 삭제(tombstone 포함)한다. 빈 목록은 TTL·유령 인덱스 정리나 고정 충돌을 검증하지 않는다.
