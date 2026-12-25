# 관리자 조회와 세션 초기화

권한이 있는 관리자가 상태·감사 기록·집계·세션을 조회하고 대상 세션을 초기화한다.

## 하위 기능

읽기와 변경 권한 분리, 대상 room/user/thread 해석, 감사 페이지, 사용자별 호출 한도, 잠금 점유 시 변경 거절.

## 사용자 경로

- 관리 방에서 `!관리자`, `!관리자 상태`, `!관리자 감사`, `!관리자 세션`, `!관리자 세션리셋` 또는 `!관리자 세션초기화`.
  감사는 `limit`, `offset`, `since`, `cursor`를 받는다.
  `nextCursor`는 다음 페이지의 시작 위치를 나타내는 십진 문자열이다.
  비어 있지 않은 `cursor`가 `offset`보다 우선한다.
  세션 조회는 `roomId`, `userId`, 선택 `threadId`와 조회 범위 옵션을 사용한다.
- H3 `GET /admin/status`, `GET /admin/audit`, `GET /admin/sessions?roomId=81&userId=42`, `POST /admin/sessions/reset`(JSON 대상), `GET /admin/analytics?window=24h|7d|30d`, `GET /admin/metrics`(활성 시).
  `X-Admin-Token`과 `X-Admin-User-Id`가 필요하다.
  [권한·라우팅](../../crates/admin/src/handler.rs) · [분석 조회](../../crates/admin/src/handler.rs) · [관리 채팅](../../crates/emoticon/src/parse/admin.rs).

## verify 스크립트로 구동

```bash
scripts/verify/chatbotrs-runtime.sh message '!관리자 상태' '관리자 상태: ready'
```

```bash
scripts/verify/chatbotrs-runtime.sh api GET '/admin/analytics?window=24h' '' 200 '24h'
```

빈 실행의 기간별 스냅샷을 받는다. 각 실행의 doctor는 `GET /admin/status`에서 주체 42와 `admin` 역할을 별도로 확인한다.

## 함정

조회가 성공해도 reset 성공이 아니다.
reset에는 operator 이상과 실제 대상이 필요하다.
`409 session target busy`는 작업 전 거절이며 저장소 오류는 500이다.
빈 DB로 실제 대화 삭제를 입증할 수 없다.
HTTP와 관리 채팅은 호출 한도를 공유한다.
