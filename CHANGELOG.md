# 변경 이력

현재 릴리즈 버전은 루트 `VERSION`에서 관리하고 Git tag는 `r<version>` 형식을 사용합니다. 번호는 r1.0.0부터 다시 시작했으며, `v<version>` tag와 절은 이전 번호 체계의 기록입니다.
버전은 배포하거나 게시할 때만 올리며, 절차는 [릴리즈 버전 관리](docs/RELEASE_VERSIONING.md)를 따릅니다.
이 문서는 `미출시`와 최근 세 버전 구간(그 사이의 tag 없는 준비 구간은 세지 않음)만 유지하며, 이전 기록은 이 파일의 Git 이력과 tag에서 확인합니다.

## 미출시

## r1.0.45 - 2026-12-12

- iris-client-rs 0.3.3과 iris-shared-workercontract 0.2.1을 사용합니다. 공유 설정 해석 오류와 종료 후 새 요청을 차단하고 Tokio 1.54.2와 aws-lc-rs 1.20.0을 반영했습니다.
- 이모티콘 첫 선택과 발송 결과를 SQLite에 보존해 중단 뒤 복구합니다. 결과가 불명인 발송은 자동으로 반복하지 않습니다. 새 DB 이력은 0007까지 적용합니다.
- 문맥을 읽지 못하면 이미지 생성을 막고, 초기화와 미결 답장 복구 사이의 경합을 차단합니다. 요약 조회 오류가 이전 처리 위치를 지우지 않습니다.
- 변환 명령과 도움말, 안내 이미지에서 관련 기능을 제거했습니다.
- 텍스트·이미지 질문의 공급자 시도, 답장 접수·확인, 사용량 확정과 세션 반영을 `question_ref`로 연결합니다. 이미 보낸 답장의 후속 처리를 재개할 때는 `reply_resumed`를 기록합니다.

- 페르소나 평가에서 빈 응답·잘린 생성·출력 차단·잘못된 대화 순서를 걸러냅니다. T29의 문장 종결 검사와 모의 대화의 턴별 채점을 연결했습니다. 모의 사용자는 설정된 심사 모델을 사용합니다. 비공개 `active_stance`는 평가 기록에서 제외하고 실패 전까지 확인된 토큰 사용량을 집계합니다.
- **rustls 0.23.49:** `rustls`를 0.23.49로 올리고 `Cargo.toml` 하한도 같은 판으로 맞췄습니다. 0.23.45부터 TLS 1.3 서버가 HelloRetryRequest 뒤 `pre_shared_key`가 빠진 두 번째 ClientHello를 거부하던 회귀(rustls/rustls#3520)가 이 판에서 고쳐졌습니다. 이 판부터 TLS 1.3 클라이언트는 키 공유를 `X25519MLKEM768`과 `SECP384R1`로 보내고(이전 `X25519MLKEM768`·`X25519`), 서버는 클라이언트가 지원하는 그룹 가운데 가장 안전한 것을 고릅니다. Fallback delta: none.

## r1.0.44 - 2026-12-11

- **의존성 갱신과 h3 패닉 노출 제거:** `iris-shared-h3` 0.3.1, `iris-shared-healthprobe` 0.3.1, `iris-shared-sqlitedb` 0.3.0, `iris-client-rs` 0.3.2로 올리고 호환 범위 의존성을 갱신했습니다. 이전 `iris-shared-h3` 0.3.0은 h3 0.0.8을 써서, 인바운드 웹훅·관리 경로에 인증 전 상대가 잘린 DATA 프레임과 FIN을 보내면 요청 태스크가 h3 단언으로 패닉했습니다(hyperium/h3#386). 이제 연결이 `H3_FRAME_ERROR`로 닫힙니다. `sqlitedb`가 재노출하는 `rusqlite` 0.44에 맞춰 `ToSqlOutput` 대신 `ValueRef`를 직접 바인딩하고 `extended_code`(`NonZero<i32>`)를 `get()`으로 읽습니다. 저장 값과 오류 분류는 같습니다. `rusqlite` 0.44(`libsqlite3-sys` 0.41)로 번들 SQLite가 3.54.1에서 3.55.0으로 바뀝니다. `cpufeatures` 0.3.2가 새로 들인 빌드 스크립트(`rustc --print target-features`로 `OUT_DIR`에 매크로 생성)를 검토해 `deny.toml` 허용 목록에 버전을 고정해 넣었습니다. 형식 모델 세 개의 `seal.sha256`을 갱신했습니다(모델 동작에 닿는 변경 없음). Fallback delta: none.

## r1.0.43 - 2026-12-11

- **Quadlet 재배포 시 Azure Key Vault 관문 drop-in 보존 및 사전 검사 전 시크릿 갱신:** `scripts/lib/chatbotrs-quadlet.sh`에 정규 `50-iris-vault-gate.conf` 검증·스테이징(`inspect_chatbotrs_vault_gate_dropins`, `stage_chatbotrs_vault_gate_dropins`)을 추가해 `/etc/containers/systemd/chat-bot-rs` 전체 교체 및 `.chatbotrs-quadlet.previous` 복구 시에도 `tools/ops/vault-publish.py`가 설치한 두 유닛(`chatbotrs-bot`·`chatbotrs-bot-preflight`)의 관문 drop-in을 유지하고, 부분 누락·바이트 변조·심볼릭 링크·비정규 권한·비관리 drop-in은 호스트 변경 전에 거부합니다. 관문이 설치된 호스트에서는 `scripts/chatbotrs-redeploy.sh`가 후보 바이너리 출처 검증·`quadlet -dryrun`·`daemon-reload` 통과 직후(기존 writer 정지 전) `iris-vault-gate@chatbotrs-bot.service`를 실행해 `/etc/stack-secrets/chatbotrs/`를 최신 고정 버전으로 동기화한 뒤 입력 검증·`bot-interpolated.env.candidate` 보간·`quadlet.env` 기록 및 `chatbotrs-bot-preflight.service` 사전 검사를 수행합니다. `tools/chatbot-tools/tests/scripts/`에 실제 Podman Quadlet 생성기 기반 보존·거부·복구 및 빈 tmpfs 갱신·실패 시 writer 유지 통합 테스트를 추가했습니다. Fallback delta: none.
