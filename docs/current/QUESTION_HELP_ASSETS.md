# 질문 도움말 자산 계약

`chatbot-features/src/questionhelp/assets/catalog.json`이 질문 도움말의 편집 가능한 의미 원본이다. 이 catalog가 카드 순서, 카드별 명령과 설명, 전체 텍스트 도움말, PNG 파일명과 승인 SHA-256을 소유한다.

`commands-basic.png`, `commands-session-user.png`, `commands-image-tools.png`는 승인된 렌더 결과다. 저장소에는 현재 이 PNG를 재현하는 deterministic raster renderer가 없다. 따라서 PNG의 픽셀과 catalog 의미가 일치하는지는 시각 검토가 소유하고, 테스트는 다음 경계를 강제한다.

- catalog가 유효한 JSON이며 필수 의미 필드가 비어 있지 않다.
- catalog 순서가 `basic`, `session-user`, `image-tools`이고 각 PNG의 SHA-256이 승인값과 일치한다.
- runtime 전체 텍스트 도움말이 catalog의 모든 카드 제목, 명령, 설명을 포함한다.
- `!이미지`는 더 이상 명령으로 처리하지 않으며 도움말에도 노출하지 않는다.

## 카드 변경 절차

1. `catalog.json`의 명령, 설명, 순서 또는 제목을 먼저 수정한다.
2. 동일한 의미를 반영한 PNG를 디자인 도구에서 다시 렌더한다. 기존 3장 순서와 시각 체계를 바꾸는 경우 별도 제품 검토가 필요하다.
3. 각 PNG를 직접 열어 잘림, 대비, 글자 오류와 catalog 의미의 일치를 검토한다.
4. `sha256sum chatbot-features/src/questionhelp/assets/*.png`로 승인 후보 hash를 계산하고 catalog의 `sha256`을 갱신한다.
5. `cargo test --locked -p chatbot-features --lib questionhelp`를 실행한다.

이미지를 읽기 어려운 사용자는 `!도움 질문 텍스트`로 동일한 전체 의미를 텍스트로 받을 수 있다. 일반 `!도움` 응답에도 이 명령을 안내한다. 이미지 전송 기능이 없거나 typed-nil인 경우에도 같은 텍스트 경로를 사용한다.
