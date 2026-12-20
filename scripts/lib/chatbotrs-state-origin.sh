#!/usr/bin/env bash

chatbotrs_state_db_file() {
  printf '%s/state/chatbotrs-state.db\n' "$CHATBOTRS_STATE_DIR"
}

require_chatbotrs_state_db() {
  local db
  db=$(chatbotrs_state_db_file)
  [[ -f $db && ! -L $db && ! -L ${db%/*} ]] || {
    echo "[chatbotrs-redeploy] SQLite 상태 DB(${db})가 없습니다. 새 호스트는 --fresh-install로 만드십시오." >&2
    return 1
  }
  local templates="${db%/*}/templates.db"
  [[ -f $templates && ! -L $templates ]] || {
    echo "[chatbotrs-redeploy] SQLite 템플릿 DB(${templates})가 없습니다. 첫 전환 전에 templates init을 실행하십시오." >&2
    return 1
  }
}

require_chatbotrs_state_db_absent() {
  local db sidecar
  db=$(chatbotrs_state_db_file)
  local templates="${db%/*}/templates.db"
  [[ ! -e $db && ! -L $db && ! -e $templates && ! -L $templates ]] || {
    echo "[chatbotrs-redeploy] SQLite 상태 DB(${db}) 또는 템플릿 DB가 이미 있습니다. --fresh-install 없이 배포하십시오." >&2
    return 1
  }
  for sidecar in "$templates"-wal "$templates"-shm "$templates"-journal "$templates.lock"; do
    if [[ -e $sidecar || -L $sidecar ]]; then
      echo "[chatbotrs-redeploy] 기존 템플릿 DB 보조 파일을 확인하십시오. 초기화를 중단합니다." >&2
      return 1
    fi
  done
}

check_chatbotrs_templates() {
  local level
  local -a args
  level=$(installed_mcs_policy chatbotrs-bot) || return 1
  chatbotrs_scoped_container_args args none 60
  args+=(--security-opt "label=level:${level}" --env STATE_DB_PATH=/app/state/chatbotrs-state.db)
  args+=(--volume "${CHATBOTRS_STATE_DIR}/state:/app/state:ro,idmap" --entrypoint /app/chat-bot)
  podman "${args[@]}" "$CHATBOTRS_CANDIDATE_IMAGE_ID" templates check >/dev/null
}

run_chatbotrs_state_init() {
  local conf="$CHATBOTRS_QUADLET_DIR/chatbotrs-runtime.conf" network id level line value
  local -a args
  network=$(sed -n 's/^NetworkName=//p' "$CHATBOTRS_QUADLET_DIR/chatbotrs.network") || return 1
  [[ $network == chat-bot-rs_default ]] || return 1
  id=$(podman network inspect --format '{{.ID}}' "$network") || return 1
  [[ $id =~ ^[0-9a-f]{64}$ ]] || return 1
  level=$(installed_mcs_policy chatbotrs-bot) || return 1
  chatbotrs_scoped_container_args args "$id" 900
  args+=(--security-opt "label=level:${level}" --env-file "$CHATBOTRS_BOT_ENV_FILE" --env-file "$CHATBOTRS_BOT_INTERPOLATED_ENV_FILE")
  while IFS= read -r line; do
    value=${line#*=}
    value=${value//'${CHATBOTRS_ROOT}'/$ROOT_DIR}
    value=${value//\/var\/lib\/chat-bot-rs\//$CHATBOTRS_STATE_DIR/}
    value=${value//'${IRIS_PEER_IPV4}'/$IRIS_PEER_IPV4}
    case "$line" in
      Environment=*) args+=(--env "$value") ;;
      AddHost=*) args+=(--add-host "$value") ;;
      Volume=*) args+=(--volume "$value") ;;
    esac
  done <"$conf" || return 1
  require_chatbotrs_writer_absent || return 1
  record_chatbotrs_fresh_install_pending || return 1
  podman "${args[@]}" --entrypoint /app/chat-bot "$CHATBOTRS_CANDIDATE_IMAGE_ID" --fresh-install 2>/dev/null || return 1
  require_chatbotrs_writer_absent || return 1
  podman "${args[@]}" --entrypoint /app/chat-bot "$CHATBOTRS_CANDIDATE_IMAGE_ID" templates init >/dev/null || return 1
}

record_chatbotrs_fresh_install_pending() {
  local pending="$CHATBOTRS_STATE_DIR/fresh-install.pending"
  (umask 077; set -o noclobber; printf '%s\n' "$CHATBOTRS_CANDIDATE_IMAGE_ID" fresh >"$pending") || return 1
  sync -f "$pending" && sync -f "$CHATBOTRS_STATE_DIR"
}

chatbotrs_scoped_container_args() {
  local -n target_args=$1
  # shellcheck disable=SC2034
  target_args=(run --rm --pull=never "--timeout=$3" --read-only --read-only-tmpfs=false --userns=auto:size=65536 --user "$CHATBOTRS_UID:$CHATBOTRS_GID"
    --network "$2" --cap-drop=all --security-opt=no-new-privileges --memory=512m --pids-limit=256 --tmpfs '/tmp:size=64m,mode=1777,noexec,nosuid,nodev' --log-driver=none)
}

confirm_chatbotrs_fresh_install_hold() {
  if require_chatbotrs_writer_absent; then return 0; fi
  if ! stop_chatbotrs_writer || ! require_chatbotrs_writer_absent; then
    echo '[chatbotrs-redeploy] writer 차단 상태를 확인할 수 없습니다. 호스트에서 즉시 확인하십시오.' >&2
  fi
  return 1
}

complete_chatbotrs_fresh_install() {
  local pending="$CHATBOTRS_STATE_DIR/fresh-install.pending"
  confirm_chatbotrs_fresh_install_hold || return 1
  if ! run_chatbotrs_state_init; then
    confirm_chatbotrs_fresh_install_hold || return 1
    if [[ -e $pending ]]; then
      echo '[chatbotrs-redeploy] SQLite 상태 초기화 결과를 확정하지 못했습니다. 상태 DB와 템플릿 DB를 확인하기 전에는 재실행하지 마십시오.' >&2
    fi
    return 1
  fi
  confirm_chatbotrs_fresh_install_hold && require_chatbotrs_state_db || return 1
  check_chatbotrs_templates || return 1
  rm -- "$pending" && sync -f "$CHATBOTRS_STATE_DIR"
}

validate_chatbotrs_emoticons_dir() {
  local source_dir="$1" resolved entry name bad found=0
  resolved="$(realpath -e -- "$source_dir")" || {
    echo "[chatbotrs-redeploy] emoticons source directory not found: ${source_dir}" >&2
    return 1
  }
  [[ -d "$resolved" && ! -L "$source_dir" ]] || {
    echo "[chatbotrs-redeploy] emoticons source path must be a real directory: ${source_dir}" >&2
    return 1
  }
  for entry in "$resolved"/*; do
    [[ -e "$entry" || -L "$entry" ]] || continue
    name="${entry##*/}"
    [[ -d "$entry" && ! -L "$entry" ]] || continue
    [[ "$name" =~ ^[a-z0-9_-]{1,64}$ ]] || continue
    bad="$(find "$entry" \( -type l -o \( ! -type f -a ! -type d \) \) -print -quit)" || return 1
    if [[ -n "$bad" ]]; then
      echo "[chatbotrs-redeploy] emoticons source contains symlink or non-regular file: ${bad}" >&2
      return 1
    fi
    if [[ ! -f "${entry}/manifest.json" || -L "${entry}/manifest.json" ]]; then
      echo "[chatbotrs-redeploy] emoticon pack is missing regular manifest.json: ${entry}" >&2
      return 1
    fi
    found=1
  done
  if (( found == 0 )); then
    echo "[chatbotrs-redeploy] no valid emoticon pack directory found under: ${resolved}" >&2
    return 1
  fi
}

run_chatbotrs_emoticon_sync() {
  local source_dir="$1"
  validate_chatbotrs_emoticons_dir "$source_dir" || return 1
  (
    set -euo pipefail
    local conf="$CHATBOTRS_QUADLET_DIR/chatbotrs-runtime.conf" network id level line value resolved entry name stage=""
    local -a args
    trap '[[ -z "$stage" ]] || rm -rf -- "$stage"' EXIT INT TERM
    resolved="$(realpath -e -- "$source_dir")"
    network=$(sed -n 's/^NetworkName=//p' "$CHATBOTRS_QUADLET_DIR/chatbotrs.network")
    [[ $network == chat-bot-rs_default ]]
    id=$(podman network inspect --format '{{.ID}}' "$network")
    [[ $id =~ ^[0-9a-f]{64}$ ]]
    level=$(installed_mcs_policy chatbotrs-bot)
    chatbotrs_scoped_container_args args "$id" 900
    args+=(--security-opt "label=level:${level}" --env-file "$CHATBOTRS_BOT_ENV_FILE" --env-file "$CHATBOTRS_BOT_INTERPOLATED_ENV_FILE")
    while IFS= read -r line; do
      value=${line#*=}
      value=${value//'${CHATBOTRS_ROOT}'/$ROOT_DIR}
      value=${value//\/var\/lib\/chat-bot-rs\//$CHATBOTRS_STATE_DIR/}
      value=${value//'${IRIS_PEER_IPV4}'/$IRIS_PEER_IPV4}
      case "$line" in
        Environment=*) args+=(--env "$value") ;;
        AddHost=*) args+=(--add-host "$value") ;;
        Volume=*) args+=(--volume "$value") ;;
      esac
    done <"$conf"
    stage="$(mktemp -d "${CHATBOTRS_STATE_DIR}/.emoticon-sync.XXXXXX")"
    for entry in "$resolved"/*; do
      [[ -d "$entry" && ! -L "$entry" ]] || continue
      name="${entry##*/}"
      [[ "$name" =~ ^[a-z0-9_-]{1,64}$ ]] || continue
      cp -RP -- "$entry" "${stage}/${name}"
    done
    chown -R "${CHATBOTRS_UID}:${CHATBOTRS_GID}" -- "$stage"
    chmod -R u=rX,go= -- "$stage"
    args+=(--volume "${stage}:/run/chatbotrs/emoticons-import:ro,idmap,Z")
    require_chatbotrs_writer_absent
    podman "${args[@]}" --entrypoint /app/chat-bot "$CHATBOTRS_CANDIDATE_IMAGE_ID" \
      sync-emoticons -dir /run/chatbotrs/emoticons-import -migrate
  )
}
