# Image quota database outage

`IMAGE_QUOTA_DAILY > 0`인 runtime은 SQLite 상태 DB가 없으면 시작하지 않으며, 실행 중 draw 예약
(`ReserveDraw`)이 실패하면 image generation을 허용하지 않습니다. quota 사용량(`image_quota_usage`)과
draw 원장(`draw_operations`)은 모두 상태 DB에 있습니다. `IMAGE_QUOTA_FAIL_OPEN`은 읽지 않는
퇴역 설정입니다(fail-open 경로 삭제 08a61af12). 키가 있으면 시작을 막던 존재 기준 가드는 2026-10-06
당시 운영 원천(stack-secrets master, kt032 `bot.env`·`common.env`, 운영 컨테이너 env)에서 키 0건을
확인한 뒤 삭제했습니다.

## 진단

1. `systemctl status chatbotrs-bot.service`와 `sudo podman inspect --format '{{.State.Health.Status}}' chatbotrs-bot`로 bot health를 확인하고, `sudo podman exec chatbotrs-bot /app/chat-bot probe-ready-runtime` 출력의 `dependencies.stateDB` 값을 확인합니다.
2. bot log에서 `image_quota_database_missing`, 예약 실패가 남는 `draw_generation_failed`,
   정산 실패가 남는 `draw_operation_finalize_failed`, `sqlitedb:` 오류의 count와 최초·최종 시각만 확인합니다.
   사용자 ID와 error 원문은 evidence artifact로 복사하지 않습니다.
3. `/var/lib/chat-bot-rs/state/`와 `chatbotrs-state.db`의 존재, 소유자, 권한(디렉터리는 소유자 전용),
   호스트 디스크 여유만 확인합니다.
4. [읽기 전용 상태 DB 조회](webhook-inbox.md#observation)로 `image_quota_usage`·`draw_operations`의 존재와
   건수만 확인합니다.

## 복구

- 원인은 상태 디렉터리 마운트·권한, 디스크 공간, 파일 손상, schema 중 하나로 좁혀 해당
  owner에서 복구합니다.
- quota bypass, daily limit 변경, exempt identity 추가, synthetic success 반환으로 복구하지
  않습니다.
- restart나 redeploy가 필요하면 별도 운영 승인을 받은 뒤 canonical deploy script를 사용합니다.
- health/readiness가 회복되고 `draw_generation_failed`·`draw_operation_finalize_failed`가 더 이상
  증가하지 않는지 확인합니다.

Database write, migration, secret sync, restart, redeploy, restore는 각각의 운영 승인과 runbook을
따릅니다. 결과가 불명확하면 image generation을 허용하지 않고 unavailable 상태를 유지합니다.
