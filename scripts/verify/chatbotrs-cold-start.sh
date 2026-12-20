#!/usr/bin/env bash
# shellcheck disable=SC2154

source_run_id() { vcli info server | awk -F: '$1=="run_id" {sub(/\r$/, "", $2); print $2}'; }
origin_row() { state_sql "SELECT json_object('disposition', disposition, 'source_target_id', source_target_id, 'recorded_at', recorded_at, 'counts', json(counts)) FROM chatbot_state_origin WHERE singleton = 1"; }

initialize_state() {
  local rc=0
  podman exec "${bot_env[@]}" "$sandbox" /work/bot templates init >"$evidence/templates-init.log" 2>&1
  podman exec "${bot_env[@]}" "$sandbox" /work/bot templates status >"$evidence/templates-status.json"
  jq -e '.stored_generation==1 and .applied_generation==1' "$evidence/templates-status.json" >/dev/null
  podman exec "${bot_env[@]}" "$sandbox" /work/bot templates check >"$evidence/templates-check.json"
  jq -e '.generation==1' "$evidence/templates-check.json" >/dev/null
  timeout 35 podman exec "${bot_env[@]}" "$sandbox" /work/bot >"$evidence/missing-origin-refusal.log" 2>&1 || rc=$?
  [[ $rc == 1 ]]
  grep -Fq 'state database has no origin receipt' "$evidence/missing-origin-refusal.log"
  podman exec "${bot_env[@]}" "$sandbox" /work/bot --fresh-install >"$evidence/fresh-install.log" 2>&1
  origin_row >"$evidence/origin.after.json"
  jq -e '.disposition=="fresh" and .source_target_id==null and .recorded_at>0 and .counts=={}' "$evidence/origin.after.json" >/dev/null
}

replace_valkey() {
  local old_id old_password new_id deadline proof=${1:-$evidence}
  old_id=$(source_run_id)
  old_password=$vk_password
  podman rm -fv "$vk" >"$proof/removed-valkey.id"
  rm -f -- "$work/vk.cid"
  vk_password=$(openssl rand -hex 24)
  printf %s "$vk_password" >"$work/valkey-password"
  # shellcheck disable=SC2034
  vk_user=default vk_auth=$vk_password
  start_valkey no
  deadline=$((SECONDS+30))
  until vcli ping | grep -qx PONG; do (( SECONDS < deadline )) || return 1; sleep .25; done
  configure_cache_acl
  new_id=$(source_run_id)
  [[ $old_id =~ ^[0-9a-f]{40}$ && $new_id =~ ^[0-9a-f]{40}$ && $old_id != "$new_id" ]]
  vcli dbsize >"$proof/cold-dbsize"
  grep -qx 0 "$proof/cold-dbsize"
  printf '%s\n%s\n' "$old_id" "$new_id" >"$proof/valkey-generations"
  if VALKEYCLI_AUTH=$old_password podman exec -e VALKEYCLI_AUTH "$vk" "${valkey_command[@]}" SET chatbot:writer-guard c1-obsolete NX >"$proof/obsolete-writer-refusal" 2>&1; then return 1; fi
  grep -Eq 'WRONGPASS|NOAUTH' "$proof/obsolete-writer-refusal"
  [[ $(vcli exists chatbot:writer-guard) == 0 ]]
}

stop_writer() {
  local kind=$1 deadline
  podman exec "$sandbox" /work/chatbot-tools wire "$kind-stop" >"$evidence/$kind.stop"
  deadline=$((SECONDS+60))
  until podman exec "$sandbox" sh -ec 'read -r pid ticks <"/work/$1.process"; test -d "/proc/$pid" || exit 0; read -r stat <"/proc/$pid/stat"; set -- ${stat##*) }; test "${20}" != "$ticks"' sh "$kind"; do
    (( SECONDS < deadline )) || return 1
    sleep .25
  done
}

cold_event() {
  drive_step "$(jq -cn --arg text "$1" --arg expect "$2" '{event:{threadId:"701",text:$text},expect:$expect}')"
}

session_readback() {
  podman exec -e "ADMIN_TOKEN=$admin" "$sandbox" /work/chatbot-tools wire http GET '/admin/sessions?roomId=81&userId=42&threadId=701' '' >"$evidence/session.$1.json" 2>"$evidence/session.$1.status"
  grep -qx 'HTTP 200' "$evidence/session.$1.status"
}

pinned_session() {
  state_sql "SELECT session_id FROM session_metadata WHERE room_id='81' AND user_id='42' AND seq=1 AND pinned = 1"
}

inbox_row() {
  state_sql "SELECT json_object('id', id, 'scope', scope, 'message_id', message_id, 'ordering_key', ordering_key, 'payload', json(payload), 'status', status, 'attempts', attempts, 'available_at', available_at, 'claim_token', claim_token, 'lease_until', lease_until, 'terminal_at', terminal_at, 'terminal_reason', terminal_reason, 'created_at', created_at, 'updated_at', updated_at) FROM iris_webhook_inbox WHERE message_id='message:c1-journey-1'"
}

seed_conversation() {
  cold_event '!질문 C1-SEED-71 기억해 주세요' 'C1 고정 답변'
  cold_event '!세션 핀 1' '세션 [1]을 고정했습니다'
  session_readback before
  jq -e '.turnCount==2 and any(.turns[]; .role=="user" and (.contentPreview|contains("C1-SEED-71")))' "$evidence/session.before.json" >/dev/null
  pinned_session >"$evidence/pinned.before"
  grep -Exq '[0-9A-HJKMNP-TV-Z]{26}' "$evidence/pinned.before"
  inbox_row >"$evidence/replay.before.json"
  jq -e '.status=="completed" and .attempts==1' "$evidence/replay.before.json" >/dev/null
}

continue_conversation() {
  local replies
  pinned_session | cmp "$evidence/pinned.before" -
  state_sql "SELECT m.session_id FROM session_metadata m JOIN session_catalog_index i USING(room_id,user_id,session_id) JOIN session_context_parts p USING(session_id) WHERE m.room_id='81' AND m.user_id='42' AND m.seq=1 AND m.pinned = 1 AND m.pin_expires_at IS NULL AND p.part='recent' AND p.expires_at IS NULL" | cmp "$evidence/pinned.before" -
  session_readback restored
  diff -u <(jq -S . "$evidence/session.before.json") <(jq -S . "$evidence/session.restored.json")
  replies=$(wc -l <"$work/replies.jsonl")
  post_webhook "$evidence/step-1/webhook.json" >"$evidence/replay.admission" 2>&1
  grep -Fq 'status=200 message_id=c1-journey-1' "$evidence/replay.admission"
  if podman exec "${bot_env[@]}" "$sandbox" /work/bot resolve-webhook-inbox-dead -ids=999999 -operator=c1 >"$evidence/dead-resolution-refusal.log" 2>&1; then return 1; fi
  grep -Fq 'dead resolution requires every inbox row to exist' "$evidence/dead-resolution-refusal.log"
  cold_event '!질문 C1-FOLLOW-83 이어서 답해 주세요' 'C1 고정 답변'
  inbox_row | tee "$evidence/replay.after.json" | cmp "$evidence/replay.before.json" -
  tail -n "+$((replies+1))" "$work/replies.jsonl" >"$evidence/replay-and-followup.replies"
  jq -es --slurpfile seed "$evidence/step-1/replies.jsonl" '
    ($seed|map(.request.clientRequestId)) as $old |
    length>0 and all(.[]; .request.clientRequestId as $id | ($id|type)=="string" and ($old|index($id))==null)
    and ([.[] | select(.request.data|contains("C1 고정 답변"))]|length)==1' "$evidence/replay-and-followup.replies" >/dev/null
  [[ $(grep -c '^generation ' "$work/provider.log") == 2 ]]
  grep -qx 'generation seed=true followup=true' "$work/provider.log"
  session_readback continued
  jq -e '.turnCount==4 and any(.turns[]; .role=="user" and (.contentPreview|contains("C1-FOLLOW-83")))' "$evidence/session.continued.json" >/dev/null
  origin_row | cmp "$evidence/origin.after.json" -
  pinned_session | cmp "$evidence/pinned.before" -
}
