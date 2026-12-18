# 내 계정과 방 식별자

일대일 일반 채팅에서 자신의 사용자 ID 또는 현재 방 ID를 확인한다.

## 하위 기능

방과 사용자 ID의 구분, 단체·오픈·불명 방에서 원본 식별자 노출 방지.

## 사용자 경로

`!내아이디`, `!룸아이디`를 추가 인자 없이 보낸다. [명령 처리](../../chatbot-service/src/dispatch.rs) · [방별 공개 범위](../../chatbot-service/src/tests/wiring.rs).

## verify 스크립트로 구동

```bash
scripts/verify/chatbotrs-runtime.sh message '!내아이디' '42'
```

```bash
scripts/verify/chatbotrs-runtime.sh message '!룸아이디' '81'
```

## 함정

이 둘은 관리자 명령이 아니다. `DirectChat`과 오픈 일대일 방은 다르다. 실제 회원 정보 대신 합성 ID만 쓴다.
