# 놓친 멘션 알림

자리를 비운 사용자가 같은 방에서 다시 활동하면 놓친 멘션과 원문 링크를 받는다.

## 하위 기능

멘션 대상별 저장·중복 제거, 최근 항목 제외, 복귀 시 한 번에 최대 50건 준비, 발송 확인과 보존 기간 정리.

## 사용자 경로

`chatbotrs` 또는 `chatbotrs-observer` 웹훅의 `mentions[].userId`로 대상을 식별한다. 이후 그 대상의 메시지가 같은 방에서 수락되면 복귀를 처리한다. 별도 `!` 명령이나 예약 발송 시각은 없다. [수락 정책](../../chatbot-features/src/mentioninbox/admission.rs) · [발송](../../chatbot-features/src/mentioninbox/delivery/controller.rs).

## verify 스크립트로 구동

```bash
scripts/verify/chatbotrs-runtime.sh scenario <<'JSON'
{"event":{"route":"chatbotrs-observer","text":"@검증 전달","userId":"99","sender":"보낸이","mentions":[{"userId":"42","nickname":"검증","at":[0],"len":2}]},"expect":null}
{"event":{"room":"82","text":"다른 방입니다"},"expect":null}
{"event":{"userId":"43","text":"다른 사용자입니다"},"expect":null}
{"event":{"text":"돌아왔습니다"},"expect":"놓친 멘션 1건"}
{"event":{"text":"다시 왔습니다"},"expect":null}
JSON
```

첫 수락과 다른 방·사용자에게는 발송이 없다. 원래 대상이 같은 방에 복귀한 단계의 `replies.jsonl`에는 보낸이·원문 링크와 복귀 메시지의 `threadId`가 있고, 다음 복귀는 같은 멘션을 다시 보내지 않는다. 링크를 열지 않는다.

## 함정

대기 시간을 흉내 내려고 운영 시계를 바꾸지 않는다. 드라이버만 최근 창을 1ms로 줄인다(기본 10분). 일반방 평문에는 일반 숫자 `1`이 표시된다. 회원 조회 대역이 없어 보낸이 표시는 저장한 이름으로 나온다. 다이제스트 자체는 [수락 모델](../../verification/tla/WebhookInbox/COVERAGE.md)의 검증 범위가 아니다.

복귀할 때 이전 묶음의 발송 기한이 지났고 전송 중인 작업도 없다면 [접수 트랜잭션](../../chatbot-features/src/mentioninbox/admission/window.rs)에서 이전 묶음을 정리하고 새 항목을 선택합니다. 위 시나리오로는 실제 자동 재전송 기한의 경과를 검증할 수 없습니다.
