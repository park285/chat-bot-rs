# 주식 조회 카드

종목명이나 심볼로 국내·미국 종목을 찾아 일봉 요약 카드를 받는다.

## 하위 기능

별칭·심볼 검색과 동명 후보 구분, 짧은 일봉 이력, 루트 이미지 전송, 비활성·조회 오류 안내.

## 사용자 경로

`!주식`, `!주식 삼성전자`, `!주식 IREN`. [파서](../../chatbot-features/src/parse.rs) · [처리기](../../chatbot-service/src/commands/stock.rs) · [종목 해석](../../chatbot-market/src/stock/resolver.rs).

## verify 스크립트로 구동

```bash
scripts/verify/chatbotrs-runtime.sh message '!주식' '!주식 <종목명 또는 심볼>'
```

인자 없는 명령의 사용법을 검사한다. 비활성 상태에서 종목 요청은 카드 성공으로 간주하지 않는다.

## 함정

Toss 인증·종목 목록·시세·일봉 페이지 대역이 없어 실제 카드 경로는 미실행이다. 실 키, 외부 허용 IP, 실제 시세로 바꾸지 않는다. 개발용 `cargo run -p chat-bot --bin tossinvest-openapi-check -- -spec <file>`은 명세 정합성 검사이지 시세 조회가 아니다.
