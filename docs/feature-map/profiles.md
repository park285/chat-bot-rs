# 프로필과 닉네임 찾기

프로필 이미지와 닉네임 이력을 조회하고 닉네임 변경을 알린다.

## 하위 기능

프로필 이미지, 이전 닉·현재 닉·고정닉의 정확 일치 검색, 방별 고정닉 목록, 닉 변경 이벤트 중복 억제.

## 사용자 경로

`!프로필 @사용자`, `!누구 @사용자`, `!닉검색 검색어`, `!고정닉`, `!고정닉 이름`. `member_nickname_updated` 이벤트는 별도 명령 없이 변경 안내를 낸다. [파서](../../chatbot-features/src/parse.rs) · [닉 변경](../../chatbot-features/src/memberidentity.rs) · [조회 구성](../../chatbot-features/src/profile/lookup.rs).

## verify 스크립트로 구동

```bash
scripts/verify/chatbotrs-runtime.sh message '!프로필' '!프로필 @닉네임'
```

```bash
scripts/verify/chatbotrs-runtime.sh message '!고정닉' '등록된 고정닉이 없습니다'
```

## 함정

`@이름` 문자열만으로 회원 ID가 생기지 않는다. 성공적인 이미지/이력 조회에는 Iris 회원·이벤트·미디어 fixture가 필요하다. 고정닉 설정 파일이나 실사용자 데이터를 읽지 않는다.
