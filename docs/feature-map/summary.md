# 최근 채팅 요약

요청자가 최근 대화를 요약해 달라고 하면 진행 안내 뒤 결과 또는 새 메시지가 없다는 안내를 받는다.

## 하위 기능

최근 7일·최대 1,000건의 새 채팅, 건별 입력 제한, 방·사용자·스레드의 요약 위치, 진행과 결과를 구분한 전송.

## 사용자 경로

추가 인자 없이 `!요약`. [워크 큐와 발송](../../chatbot-commands/src/chatstats/summary/job.rs) · [cursor 이후 조회](../../chatbot-commands/src/chatstats/summary/loader.rs).

## verify 스크립트로 구동

```bash
scripts/verify/chatbotrs-runtime.sh message '!요약' '요약할 새 채팅이 없습니다'
```

Iris 대역의 `/query/recent-messages`가 빈 목록을 준다. `step-1/replies.jsonl`에서 진행 안내와 빈 결과의 서로 다른 `clientRequestId`를 비교한다.

## 함정

진행 안내만 왔다고 완료가 아니다. 빈 결과는 실제 메시지 요약 품질, 1,000건 페이지 경계나 최종 발송 뒤의 cursor 저장을 검증하지 않는다. cursor 이후 새 메시지가 1,000건을 넘으면 최신 1,000건만 요약되고 더 오래된 미요약 메시지는 건너뛴다.

[발송 영수증](../../chatbot-commands/src/chatstats/cursor/delivery.rs)은 최종 전송 전에 목표 위치와 예상 버전을 기록합니다. 전송이 확인되고 위치 갱신만 실패하면 다음에는 해당 위치만 반영합니다. [복구 시험](../../chatbot-service/src/tests/recovery/receipts.rs)에서 저장 실패와 전송 거절을 구별해 확인하십시오.

전송 여부가 확인되지 않은 범위에서 `!요약`을 다시 요청하면 `bot.chat_summary.delivery_pending` 안내를 보냅니다. 이 키가 없거나 빈 설정에서는 기존 오류 안내를 사용합니다. 명령 본문, 진행·대기·빈 결과 안내 및 이전 요약 본문은 새 대화로 세지 않습니다. 새 메시지를 추가한 뒤에만 같은 위치에서 다른 범위로 진행하는지 [최근 대화 재입력 시험](../../chatbot-service/src/tests/recovery/receipts.rs)으로 확인합니다. 본문의 일치 여부로 안내문을 식별하므로 사용자가 안내와 완전히 같은 문장을 입력한 경우도 제외합니다.
