# ChatBotRs 기능 검증 지도

카카오 대화와 관리 HTTP에서 보이는 결과를 실제 `chat-bot` 바이너리로 확인한다.
각 페이지의 「사용자 경로」는 제품 표면이고 「verify 스크립트로 구동」은 그중 격리해서 재현하는 경로다.
명령의 적용 범위는 [파서](../../crates/emoticon/src/parse.rs), 공개 HTTP는 [라우터](../../chatbot/src/app/routes.rs)가 정본이다.

## 시작 조건

저장소 루트에서 [드라이버](../../scripts/verify/chatbotrs-runtime.sh)를 실행한다.
사용 가능한 로컬 Podman, `openssl`, `jq`가 필요하다.
드라이버는 `chat-bot`과 `chatbot-tools`를 고정된 Rust Alpine 이미지 안에서 정적 musl 바이너리로 빌드하며, Cargo registry와 target 캐시는 Podman volume에 남는다.
Podman 저장소에 드라이버가 digest로 고정한 Valkey 9.2.2 이미지가 있어야 한다.
없으면 실패하며 다른 이미지를 선택하지 않는다.

매번 비공개 `/tmp` 작업 영역, `c1-chatbotrs-`로 시작하는 새 내부 브리지와 두 컨테이너, 새 토큰·TLS 인증서를 만든다.
Valkey·봇·대역은 그 실행의 sandbox 컨테이너 네트워크 네임스페이스에서만 loopback을 사용한다.
호스트에 포트를 공개하지 않는다.
SQLite 상태 DB 재조회는 `wire state-sql`의 읽기 전용 연결로 한다.
`.env`, `kimi.env`, 운영 CA·키·세션을 넘기지 않는다.

## 한 번 실행하고 증거 다시 열기

```bash
scripts/verify/chatbotrs-runtime.sh --help
run=$(scripts/verify/chatbotrs-runtime.sh preference)
cat "$run/identity.txt" "$run/doctor.json"
cat "$run/step-1/webhook.json" "$run/step-1/admission.txt" "$run/step-1/replies.jsonl"
cat "$run/step-1/inbox.txt" "$run/preferences.txt" "$run/exit-codes.txt" "$run/cleanup.log"
```

1. 빈 SQLite 상태 DB에서 origin 영수증 없는 기동 거절을 확인한 뒤 `--fresh-install`로 `fresh` 영수증을 기록한다.
   저장소의 `crates/provider/src/config/testdata/stack-worker-profile.json`과 `configs`로 새 바이너리를 띄운다.
   OpenAI 호스트명은 이 실행의 TLS 대역으로만 해석한다.
   provider 체크에서는 모델 목록을, 질문에서는 고정된 구조화 SSE 답변을 받는다.
2. doctor는 `GET /admin/status`에서 관리자 42와 `ready`인 `chatbotrs-test`를 읽는다. `build.txt`와 `binaries.sha256`가 빌드 식별 자료다. 포트가 열렸다는 사실만으로 진행하지 않는다.
3. 실제 H3 입력에 `chatbot-tools http3-webhook-smoke`가 v3 서명을 붙인다.
   반환 코드, canonical ID가 일치하는 inbox의 종단 행, 별도 Iris 대역이 받은 방·본문·영수증을 비교한다.
   `preference`는 추가로 상태 DB의 `42|0`이 아니면 실패한다.
   요청은 재전송하지 않는다.
4. 각 실행은 성공·실패 시 자기 컨테이너 ID와 브리지만 제거한다.
   마지막 stdout 한 줄이 증거 경로다.
   `drive=0`과 `cleanup=0`을 확인한다.
   임시 인프라 삭제 뒤에도 `/tmp/c1-chatbotrs-evidence.*`의 자료는 남는다.
   `message`는 한 채팅, `scenario`는 순서 있는 합성 이벤트 묶음, `api`는 같은 인스턴스에 대한 관리자 H3 요청이다.
   성공한 다른 진입점으로 실패를 덮지 않는다.

## 기능 색인

- [메시지 수신과 중복 처리](admission.md): Iris가 수신 성공을 받는 시점과 사용자가 답장을 받는 시점은 다르다.
- [도움말과 사용량 현황](help.md): 사용자가 답장 위치와 오늘의 이미지·질문 사용량을 보고 명령 사용법을 찾는다.
- [텍스트 질문과 답변](answer.md): 질문에 답하고, 같은 대화의 후속 질문에는 해당 세션의 문맥을 반영한다.
- [이미지·파일 질문](image-question.md): 첨부 사진이나 답장으로 지정한 사진의 내용을 묻는다.
- [그림 생성과 이어 그리기](draw.md): 새 이미지를 만들거나 첨부·답장·직전 이미지의 수정을 요청한다.
- [팩콘 조회와 이미지 전송](emoticon.md)에서는 등록된 키를 찾고 같은 요청의 이미지와 전송 ID를 유지하는 방법을 확인합니다.
- [개인 답장 위치와 페르소나](preferences.md): 사용자별로 답장 위치와 질문에 적용할 말투를 저장한다.
- [대화 세션 관리](sessions.md): 세션 목록에서 이전 대화를 선택하거나 새 대화를 만들고 고정·해제·삭제할 수 있다.
- [내 계정과 방 식별자](identity.md): 일대일 일반 채팅에서 자신의 사용자 ID 또는 현재 방 ID를 확인한다.
- [프로필과 닉네임 찾기](profiles.md): 프로필 이미지와 닉네임 이력을 조회하고 닉네임 변경을 알린다.
- [놓친 멘션 알림](mentions.md): 자리를 비운 사용자가 같은 방에서 다시 활동하면 놓친 멘션과 원문 링크를 받는다.
- [최근 채팅 요약](summary.md): 요청자가 최근 대화를 요약해 달라고 하면 진행 안내 뒤 결과 또는 새 메시지가 없다는 안내를 받는다.
- [채팅량과 회원 통계](stats.md): 방의 최근 채팅량 순위와 멘션한 회원의 대화 통계를 보여준다.
- [한강 수온](hangang.md): 관측소별 수온과 갱신 시각을 읽는다.
- [주식 조회 카드](stock.md): 종목명이나 심볼로 국내·미국 종목을 찾아 일봉 요약 카드를 받는다.
- [관리자 조회와 세션 초기화](admin.md): 권한이 있는 관리자가 상태·감사 기록·집계·세션을 조회하고 대상 세션을 초기화한다.
- [운영자 준비 상태와 정기 작업](operations.md): 운영자는 프로세스 생존과 작업 가능 상태를 구분하고, 자동 정리 뒤 남은 기록을 확인한다.

## 모델과 검증 경계

형식 모델은 다섯 가지입니다.
[WebhookInbox](../../verification/tla/WebhookInbox/COVERAGE.md)는 파티션 내 수락과 순서, [WebhookInboxRecovery](../../verification/tla/WebhookInboxRecovery/COVERAGE.md)는 임대 만료와 증거별 복구를 다룹니다.
[DrawQuota](../../verification/tla/DrawQuota/COVERAGE.md)는 그림 할당량과 공급자 시작·정산을, [EmoticonReceipt](../../verification/tla/EmoticonReceipt/COVERAGE.md)는 같은 팩콘 요청의 선택과 전송 영수증을, [ReplyOwnership](../../verification/tla/ReplyOwnership/COVERAGE.md)은 답장 발송과 영수증 기록의 처리권, 재전송과 상태 조회의 한도, 결과 분류를 다룹니다.
각 모형은 명시된 상태 범위 안에서 검사합니다.

Iris 대역은 `/reply`에 도착한 내용과 `202 queued` 영수증을 기록하고, 별도 `/reply-status/{requestId}` 조회에 `handoff_completed`를 반환한다.
수신 측 카카오 표시나 실제 Iris의 서명 재검증·멱등성·전달 성공을 뜻하지 않는다.
빈 이력·통계, 한강 고정 측정값, 멘션 최근 창 1ms, 비활성 Toss도 드라이버 조건이다.
공개 서비스의 실제 데이터, 유료 모델 품질, DB 장애, 보존 기간 경과는 이 실행으로 판단하지 않는다.
