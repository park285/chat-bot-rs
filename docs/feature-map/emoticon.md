# 팩콘 조회와 이미지 전송

등록된 팩에서 항목을 골라 방에 이미지를 보냅니다.

## 하위 기능

목록과 분류 조회, 키 선택, 이미지 전송, 선택 결과와 전송 영수증의 보존을 다룹니다.

## 사용자 경로

`!팩콘 목록` 또는 `!팩콘 <키>`를 사용합니다. 스레드에서 요청해도 방의 루트로 답합니다. [명령 해석](../../chatbot-features/src/parse/emoticon.rs), [선택과 조회](../../chatbot-features/src/emoticon/respond.rs), [전송](../../chatbot-service/src/commands/emoticon.rs), [영수증](../../chatbot-features/src/emoticon/store/delivery.rs)을 확인하십시오.

## verify 스크립트로 구동

```bash
scripts/verify/chatbotrs-runtime.sh message '!팩콘 예제' '이모티콘 데이터가 아직 준비되지 않았습니다.'
```

새 DB에는 팩이 없습니다. 해당 안내와 수신함의 완료 행을 대조하십시오. 팩이 있는 경우는 [서비스 시험](../../chatbot-service/src/tests/emoticon.rs)에서 팩을 제거하고 재기동해도 이전 이미지와 요청 ID가 유지되는지 확인합니다.

## 함정

안내 전송만으로 이미지 전송이나 팩 동기화를 확인할 수 없습니다. [EmoticonReceipt](../../verification/tla/EmoticonReceipt/COVERAGE.md)는 병렬 실행과 재기동 중의 선택·정산 상태를 검사합니다. 카카오 기기에서의 실제 표시는 검증하지 않습니다.
