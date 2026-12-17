# 텍스트 질문과 답변

질문에 답하고, 같은 대화의 후속 질문에는 해당 세션의 문맥을 반영한다.

## 하위 기능

일반·인용 질문, 장문 본문 복원, 입력·출력 가드와 선택적 누적 mute, 스킬·페르소나, 진행 알림, 검색 근거·YouTube 입력 영상, 파일 답변과 사용량 정산. 방 유형에 따라 RichText 또는 평문을 보낸다.

## 사용자 경로

`!질문 짧은 답을 주세요`. 카카오 답장으로 원문을 지정하거나 글 안에 지원 영상 URL과 시간 구간을 넣을 수 있다. 장문 미리보기 수신은 같은 원본 ID·세대와 원문을 확인한 뒤 파싱한다. [파서](../../chatbot-features/src/parse/question.rs) · [장문 경계](../../chatbot-features/src/longtext.rs) · [전달·정산](../../chatbot-service/src/staged.rs).

## verify 스크립트로 구동

```bash
scripts/verify/chatbotrs-runtime.sh message '!질문 짧은 답을 주세요' 'C1 고정 답변'
```

`provider.log`의 토큰 집계·생성 호출과 `step-1/replies.jsonl`의 답을 대조한다.

## 함정

공식 호스트명은 컨테이너 안의 TLS 대역으로만 연결된다. 고정 구조화 답변은 모델 품질·웹 검색·영상·첨부 파일 업로드·스트림 중단의 증거가 아니다. 출력 실패나 전달 결과 불명을 새 유료 요청으로 대체하지 않는다.

[재시도 로직](../../chatbot-provider/src/ai/attempt.rs)은 응답이 시작됐거나 전송 여부를 확인할 수 없으면 추가 요청을 보내지 않습니다. 병렬 보조 요청은 기본으로 꺼져 있습니다. 검색·보정 또는 이전 요청의 불명확한 결과를 뒤이은 HTTP 거절만으로 지우지 않는지 [오류 주입 시험](../../chatbot-commands/src/answer/tests/generation.rs)으로 확인하십시오.
