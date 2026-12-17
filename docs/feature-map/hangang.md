# 한강 수온

관측소별 수온과 갱신 시각을 읽는다.

## 하위 기능

관측소 정렬, 소수점 한 자리 수온, 평균 수온에 맞는 문구, 조회 실패 안내.

## 사용자 경로

`!한강`. [명령](../../chatbot-service/src/commands/hangang.rs) · [측정값 해석](../../chatbot-market/src/integrations/hangang/client.rs) · [표시](../../chatbot-market/src/integrations/hangang/report.rs).

## verify 스크립트로 구동

```bash
scripts/verify/chatbotrs-runtime.sh message '!한강' '선유 17.5°C'
```

로컬 TLS 대역이 선유 측정값 하나를 반환한다. `provider.log`에 `GET /hangang`이 있어야 한다.

## 함정

첨부 문구는 고정되지 않으므로 온도와 지점으로 비교한다. 이 경로는 실시간 수온이나 외부 공급자의 가동 상태를 검증하지 않는다.
