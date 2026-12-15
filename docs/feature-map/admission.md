# 메시지 수신과 중복 처리

Iris가 수신 성공을 받는 시점과 사용자가 답장을 받는 시점은 다르다.

## 하위 기능

- 웹훅 서명·메시지 ID 확인, 본문과 메타데이터의 원자적 수락, 재전송 중복 판정.
- 방·스레드·사용자·실행 종류별 순서와 처리권, 재기동 후 대기 작업 회수, 재시도와 수동 검토.

## 사용자 경로

Iris가 `POST /webhook/iris`로 HMAC v3 서명 본문과 `X-Iris-Message-Id`를 전송한다. `chatbotrs` 및 빈 route는 주 경로, `chatbotrs-observer`는 멘션·이미지 관찰 경로다. `kakao_feed`는 주 경로에서 별도 관측하며 명령으로 다시 실행하지 않는다. [등록](../../chatbot/src/app/ingress.rs) · [분기](../../chatbot/src/platform/irisroute.rs) · [피드](../../chatbot/src/bot/service/routing.rs).

## verify 스크립트로 구동

```bash
run=$(scripts/verify/chatbotrs-runtime.sh preference)
cat "$run/step-1/webhook.json" "$run/step-1/admission.txt" "$run/step-1/inbox.txt"
run=$(scripts/verify/chatbotrs-runtime.sh cold-start)
cat "$run/replay.admission" "$run/replay.before.json" "$run/replay.after.json" "$run/replay-and-followup.replies" "$run/exit-codes.txt"
```

200 뒤 같은 ID의 inbox가 `completed|1|{}|`인지 확인한다. 첫 200만으로는 처리 성공을 알 수 없다.

`cold-start`는 종료된 첫 질문의 본문과 `messageId`를 그대로 두고 새 서명 nonce로 재전송한다. 빈 Valkey에서 새 writer가 이를 200으로 수락해도 같은 상태 DB 행의 ID·시도 횟수·종단 시각은 바뀌면 안 된다. 바로 이어서 같은 스레드의 **다른** 질문을 보낸다. 원래 Iris 답장 ID가 재사용되지 않고, 처음과 후속 질문을 합해 생성 호출이 두 번뿐이며, 후속 답변이 한 번만 기록되는지 비교한다.
### Iris 응답을 확인할 수 없는 경우

```bash
run=$(scripts/verify/chatbotrs-runtime.sh iris-failure)
cat "$run/failure-admission.txt" "$run/failure-inbox.txt" "$run/exit-codes.txt"
```

웹훅은 200으로 접수됩니다. Iris가 답장을 받지 못한 경우 `failure-inbox.txt`에는 `manual_review|1|outcome_unknown`이 남고, `replies.jsonl`에는 수락한 답장이 없어야 합니다. DB 이행 전 확인 사항은 [웹훅 운영 절차](../current/runbooks/webhook-inbox.md)를 참조하십시오.

## 함정

[WebhookInbox 모델](../../verification/tla/WebhookInbox/COVERAGE.md)은 두 메시지의 영속 수락과 응답을 검사한다. 이 실험은 완료된 메시지 ID의 중복만 다룬다. 서명 nonce 자체의 재사용, 처리 중 강제 종료, 시계 역행·보존 기한 만료·동시 중복 폭주는 주입하지 않는다. 수동 검토 행은 임의 재생하지 않는다([운영 절차](../current/runbooks/webhook-inbox.md)).
