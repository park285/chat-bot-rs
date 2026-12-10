#!/usr/bin/env bash

CHATBOTRS_QUADLET_SOURCE_DIR="${ROOT_DIR}/deploy/quadlet/chat-bot-rs"
CHATBOTRS_QUADLET_DIR="${CHATBOTRS_QUADLET_DIR:-/etc/containers/systemd/chat-bot-rs}"
CHATBOTRS_STATE_DIR="${CHATBOTRS_STATE_DIR:-/var/lib/chat-bot-rs}"
CHATBOTRS_STATE_FILE="${CHATBOTRS_STATE_DIR}/quadlet.env"
CHATBOTRS_FRESH_INSTALL_FILE="${CHATBOTRS_STATE_DIR}/.fresh-install.pending"
CHATBOTRS_BOT_INTERPOLATED_ENV_FILE="${CHATBOTRS_STATE_DIR}/bot-interpolated.env"
CHATBOTRS_QUADLET_GENERATOR="${CHATBOTRS_QUADLET_GENERATOR:-/usr/libexec/podman/quadlet}"
CHATBOTRS_INSTALL_PENDING=0
CHATBOTRS_VAULT_GATE_DROPIN="50-iris-vault-gate.conf"
CHATBOTRS_VAULT_GATE_INSTALLED=0
CHATBOTRS_QUADLET_UNITS=(
  chatbotrs-bot-preflight.service
  chatbotrs-bot.service
)
CHATBOTRS_MCS_UNITS=(chatbotrs-bot chatbotrs-bot-preflight)
CHATBOTRS_BOT_INTERPOLATED_KEYS=(
  "LOG_MAX_SIZE_MB|LOG_MAX_SIZE_MB|5|"
  "LOG_MAX_BACKUPS|LOG_MAX_BACKUPS|5|"
  "LOG_MAX_AGE_DAYS|LOG_MAX_AGE_DAYS|30|"
  "LOG_COMPRESS|LOG_COMPRESS|true|"
  "LOG_LEVEL|LOG_LEVEL||"
  "MESSAGES_PATH|MESSAGES_PATH||"
  "PROMPTS_PATH|PROMPTS_PATH||"
  "HTTP_READ_HEADER_TIMEOUT|HTTP_READ_HEADER_TIMEOUT||"
  "HTTP_SHUTDOWN_TIMEOUT|HTTP_SHUTDOWN_TIMEOUT||"
  "READY_RUNTIME_PUBLIC|READY_RUNTIME_PUBLIC||"
  "HEALTHCHECK_SERVER_NAME|CHATBOTRS_H3_SERVER_NAME|chatbotrs.kapu.ts.net|"
  "CHATBOTRS_METRICS_ADDR|CHATBOTRS_METRICS_ADDR|0.0.0.0:31091|"
  "CHATBOTRS_METRICS_ALLOW_NON_LOOPBACK|CHATBOTRS_METRICS_ALLOW_NON_LOOPBACK|true|"
  "CHATBOTRS_METRICS_AUTH_TOKEN_FILE|CHATBOTRS_METRICS_AUTH_TOKEN_FILE|/run/chatbotrs/certs/metrics-auth-token|"
  "SESSION_TTL|SESSION_TTL||"
  "GUARD_ENABLED|GUARD_ENABLED||"
  "GUARD_CACHE_SIZE|GUARD_CACHE_SIZE||"
  "GUARD_CACHE_TTL|GUARD_CACHE_TTL||"
  "GUARD_RULEPACKS_DIR|GUARD_RULEPACKS_DIR||"
  "IRIS_HTTP_TIMEOUT_SECONDS|IRIS_HTTP_TIMEOUT_SECONDS||"
  "IMAGE_QUOTA_DAILY|IMAGE_QUOTA_DAILY||required"
  "IMAGE_VISION_MIN_BUDGET|IMAGE_VISION_MIN_BUDGET||"
  "IMAGE_VISION_TIMEOUT|IMAGE_VISION_TIMEOUT||"
  "OPENAI_API_KEY|OPENAI_API_KEY||"
  "OPENAI_API_KEY_FILE|OPENAI_API_KEY_FILE||"
  "AI_MODEL_CONTEXT_WINDOW_FALLBACK|AI_MODEL_CONTEXT_WINDOW_FALLBACK||"
  "CHAT_PROVIDER|CHATBOTRS_CHAT_PROVIDER|vertex|"
  "CHAT_MODEL|CHATBOTRS_CHAT_MODEL|gemini-4-neon|"
  "VERTEX_THINKING_LEVEL|VERTEX_THINKING_LEVEL|low|"
  "VERTEX_SERVICE_TIER|VERTEX_SERVICE_TIER|standard|"
  "GEMINI_API_KEY_FILE|GEMINI_API_KEY_FILE||"
  "GEMINI_THINKING_LEVEL|GEMINI_THINKING_LEVEL|low|"
  "ANTHROPIC_API_KEY_FILE|ANTHROPIC_API_KEY_FILE||"
  "ANTHROPIC_WORKSPACE_ID|ANTHROPIC_WORKSPACE_ID||"
  "ANTHROPIC_EFFORT|ANTHROPIC_EFFORT||"
  "WEB_SEARCH_MODE|WEB_SEARCH_MODE|native|"
  "GOOGLE_CLOUD_PROJECT|GOOGLE_CLOUD_PROJECT||"
)

installed_mcs_policy() {
  local dir="${CHATBOTRS_QUADLET_DIR%/*}/$1.container.d" level=s0:c902,c903 file extra
  file="$dir/50-mcs-level.conf"
  [[ $(realpath -e -- "$file") == "$file" && -f $file ]] || return 1
  [[ $(stat -c '%u:%a' "$dir") == "$EUID:755" ]] || return 1
  case $(stat -c '%u:%a' "$file") in "$EUID":600|"$EUID":640|"$EUID":644) ;; *) return 1 ;; esac
  extra=$(find "$dir" -mindepth 1 -maxdepth 1 ! -name 50-mcs-level.conf -print -quit) || return 1
  [[ -z $extra ]] || return 1
  cmp -s -- "$file" <(printf '[Container]\nSecurityLabelLevel=%s\n' "$level") || return 1
  printf '%s\n' "$level"
}

require_chatbotrs_mcs_policies() {
  local unit
  for unit in "${CHATBOTRS_MCS_UNITS[@]}"; do
    installed_mcs_policy "$unit" >/dev/null && continue
    echo "[chatbotrs-redeploy] ${unit} has no host MCS policy; run deploy/rhel-host-security/install.sh on this host before redeploying" >&2
    return 1
  done
}

chatbotrs_host_platform() {
  podman info --format '{{.Host.OS}}/{{.Host.Arch}}'
}

chatbotrs_common_env_value() {
  local key="$1" raw

  if [[ -v "$key" ]]; then
    printf '%s' "${!key}"
    return 0
  fi
  raw="$(read_env_assignment "$CHATBOTRS_COMMON_ENV_FILE" "$key" 2>/dev/null)" || return 0
  strip_env_value_quotes "$raw" | tr -d '\n'
}

render_chatbotrs_bot_interpolated_env() {
  local spec target source default required value

  CHATBOTRS_BOT_INTERPOLATED_LINES=()
  for spec in "${CHATBOTRS_BOT_INTERPOLATED_KEYS[@]}"; do
    IFS='|' read -r target source default required <<<"$spec"
    value="$(chatbotrs_common_env_value "$source")" || return 1
    [[ -n "$value" ]] || value="$default"
    if [[ -z "$value" && "$required" == required ]]; then
      echo "[chatbotrs-redeploy] ${source} must be set in common.env" >&2
      return 1
    fi
    if [[ "$value" == *$'\n'* || "$value" == *$'\r'* ]]; then
      echo "[chatbotrs-redeploy] ${source} must be a single-line value" >&2
      return 1
    fi
    CHATBOTRS_BOT_INTERPOLATED_LINES+=("${target}=${value}")
  done
}

activate_chatbotrs_bot_interpolated_env() {
  local out="$1"

  mv -f -- "${out}.candidate" "$out"
}

write_chatbotrs_bot_interpolated_env() {
  local out="$1" tmp

  install -d -m 0700 -- "$(dirname -- "$out")"
  tmp="$(mktemp "$(dirname -- "$out")/.bot-interpolated.env.XXXXXX")"
  chmod 0600 -- "$tmp"
  printf '%s\n' "${CHATBOTRS_BOT_INTERPOLATED_LINES[@]}" >"$tmp"
  mv -f -- "$tmp" "$out"
}

chatbotrs_state_value_is_plain() {
  [[ "$1" =~ ^[A-Za-z0-9_./:@+=-]+$ ]]
}

write_chatbotrs_state_file() {
  local tmp line key value

  for line in "$@"; do
    key="${line%%=*}"
    value="${line#*=}"
    if [[ ! "$key" =~ ^[A-Z][A-Z0-9_]*$ ]] || ! chatbotrs_state_value_is_plain "$value"; then
      echo "[chatbotrs-redeploy] refusing to write unsafe Quadlet state value for ${key}" >&2
      return 1
    fi
  done
  install -d -m 0700 -- "$CHATBOTRS_STATE_DIR"
  tmp="$(mktemp "${CHATBOTRS_STATE_DIR}/.quadlet.env.XXXXXX")"
  printf '%s\n' '# scripts/chatbotrs-redeploy.sh가 관리한다. 직접 고치지 않는다.' "$@" >"$tmp"
  chmod 0600 -- "$tmp"
  mv -f -- "$tmp" "$CHATBOTRS_STATE_FILE"
}

chatbotrs_previous_quadlet_dir() {
  printf '%s/.chatbotrs-quadlet.previous\n' "$(dirname -- "$(dirname -- "$CHATBOTRS_QUADLET_DIR")")"
}

chatbotrs_vault_gate_installed() {
  (( CHATBOTRS_VAULT_GATE_INSTALLED == 1 ))
}

chatbotrs_vault_gate_dropin() {
  local gate="iris-vault-gate@$1.service"
  printf '[Unit]\nWants=%s\nAfter=%s\n\n[Service]\n' "$gate" "$gate"
  printf "ExecCondition=+/bin/sh -c '/usr/bin/systemctl start --no-ask-password %s || exit 255'\n" "$gate"
}

stage_chatbotrs_vault_gate_dropins() {
  local staging="$1" unit

  inspect_chatbotrs_vault_gate_dropins || return 1
  chatbotrs_vault_gate_installed || return 0
  for unit in "${CHATBOTRS_MCS_UNITS[@]}"; do
    if ! chatbotrs_vault_gate_dropin "$unit" >"$staging/${unit}.container.d/$CHATBOTRS_VAULT_GATE_DROPIN" ||
      ! chmod 0644 -- "$staging/${unit}.container.d/$CHATBOTRS_VAULT_GATE_DROPIN"; then
      return 1
    fi
  done
}

inspect_chatbotrs_vault_gate_dropins() {
  local existing="" previous unit dir file extra canonical_existing found=0

  CHATBOTRS_VAULT_GATE_INSTALLED=0
  previous="$(chatbotrs_previous_quadlet_dir)"
  if [[ -e "$CHATBOTRS_QUADLET_DIR" || -L "$CHATBOTRS_QUADLET_DIR" ]]; then
    existing="$CHATBOTRS_QUADLET_DIR"
  elif [[ -e "$previous" || -L "$previous" ]]; then
    existing="$previous"
  else
    return 0
  fi
  if [[ -L "$existing" || ! -d "$existing" ]]; then
    echo "[chatbotrs-redeploy] Quadlet directory is not a regular directory: ${existing}" >&2
    return 1
  fi
  canonical_existing="$(realpath -e -- "$existing")" || return 1

  extra="$(find "$existing" -mindepth 1 -maxdepth 1 -name '*.d' \
    ! -name 'chatbotrs-bot.container.d' ! -name 'chatbotrs-bot-preflight.container.d' -print -quit)" || return 1
  if [[ -n "$extra" ]]; then
    echo "[chatbotrs-redeploy] unexpected Quadlet drop-in directory: ${extra}" >&2
    return 1
  fi

  for unit in "${CHATBOTRS_MCS_UNITS[@]}"; do
    dir="$existing/${unit}.container.d"
    if [[ -L "$dir" || ( -e "$dir" && ! -d "$dir" ) ]]; then
      echo "[chatbotrs-redeploy] ${unit} has an invalid Quadlet drop-in directory: ${dir}" >&2
      return 1
    fi
    [[ -d "$dir" ]] || continue
    extra="$(find "$dir" -mindepth 1 -maxdepth 1 \
      ! -name 10-runtime.conf ! -name "$CHATBOTRS_VAULT_GATE_DROPIN" -print -quit)" || return 1
    if [[ -n "$extra" ]]; then
      echo "[chatbotrs-redeploy] ${unit} has an unmanaged Quadlet drop-in: ${extra}" >&2
      return 1
    fi
    file="$dir/$CHATBOTRS_VAULT_GATE_DROPIN"
    if [[ -e "$file" || -L "$file" ]]; then
      found=$((found + 1))
    fi
  done

  (( found > 0 )) || return 0
  if (( found != ${#CHATBOTRS_MCS_UNITS[@]} )); then
    echo "[chatbotrs-redeploy] incomplete ${CHATBOTRS_VAULT_GATE_DROPIN} across Quadlet units; run tools/ops/vault-publish.py install-units before redeploying" >&2
    return 1
  fi

  for unit in "${CHATBOTRS_MCS_UNITS[@]}"; do
    dir="$existing/${unit}.container.d"
    file="$dir/$CHATBOTRS_VAULT_GATE_DROPIN"
    if [[ -L "$file" || ! -f "$file" ]] ||
      [[ "$(realpath -e -- "$file" 2>/dev/null || true)" != "${canonical_existing}/${unit}.container.d/${CHATBOTRS_VAULT_GATE_DROPIN}" ]] ||
      [[ "$(stat -c '%u:%a' "$dir")" != "$EUID:755" ]]; then
      echo "[chatbotrs-redeploy] ${unit} has an invalid ${CHATBOTRS_VAULT_GATE_DROPIN}; run tools/ops/vault-publish.py install-units before redeploying" >&2
      return 1
    fi
    case "$(stat -c '%u:%a' "$file")" in
      "$EUID":600|"$EUID":640|"$EUID":644) ;;
      *)
        echo "[chatbotrs-redeploy] ${unit} has insecure permissions on ${CHATBOTRS_VAULT_GATE_DROPIN}" >&2
        return 1
        ;;
    esac
    if ! cmp -s -- "$file" <(chatbotrs_vault_gate_dropin "$unit"); then
      echo "[chatbotrs-redeploy] ${unit} ${CHATBOTRS_VAULT_GATE_DROPIN} differs from canonical gate drop-in; run tools/ops/vault-publish.py install-units before redeploying" >&2
      return 1
    fi
  done
  CHATBOTRS_VAULT_GATE_INSTALLED=1
}

install_chatbotrs_quadlet_units() {
  local parent staging previous temporary

  parent="$(dirname -- "$CHATBOTRS_QUADLET_DIR")"
  previous="$(chatbotrs_previous_quadlet_dir)"
  install -d -m 0755 -- "$parent"
  staging="$(mktemp -d "$(dirname -- "$parent")/.chatbotrs-quadlet.XXXXXX")"
  if ! cp -RL -- "${CHATBOTRS_QUADLET_SOURCE_DIR}/." "$staging/" ||
    ! chmod -R u=rwX,go=rX -- "$staging"; then
    rm -rf -- "$staging"
    echo "[chatbotrs-redeploy] failed to stage Quadlet units" >&2
    return 1
  fi
  if ! stage_chatbotrs_vault_gate_dropins "$staging"; then
    rm -rf -- "$staging"
    return 1
  fi
  if ! QUADLET_UNIT_DIRS="$staging" "$CHATBOTRS_QUADLET_GENERATOR" -dryrun >/dev/null; then
    rm -rf -- "$staging"
    echo "[chatbotrs-redeploy] Quadlet dry-run rejected the staged units; nothing was installed" >&2
    return 1
  fi
  if [[ "${1:-}" == --mask-bot ]]; then
    temporary="$(mktemp "${CHATBOTRS_FRESH_INSTALL_FILE}.XXXXXX")" || return
    if ! printf '%s\n' "$CHATBOTRS_CANDIDATE_IMAGE_ID" >"$temporary" ||
      ! chmod 0600 -- "$temporary" || ! mv -- "$temporary" "$CHATBOTRS_FRESH_INSTALL_FILE"; then
      rm -f -- "$temporary"
      rm -rf -- "$staging"
      return 1
    fi
    if ! systemctl mask chatbotrs-bot.service; then
      rm -rf -- "$staging"
      return 1
    fi
  fi
  CHATBOTRS_INSTALL_PENDING=1
  if [[ -e "$previous" ]]; then
    rm -rf -- "$CHATBOTRS_QUADLET_DIR"
  elif [[ -e "$CHATBOTRS_QUADLET_DIR" ]]; then
    mv -- "$CHATBOTRS_QUADLET_DIR" "$previous"
  fi
  mv -- "$staging" "$CHATBOTRS_QUADLET_DIR"
}

keep_previous_chatbotrs_host_files() {
  local temporary

  if [[ ! -e "${CHATBOTRS_STATE_FILE}.previous" && -e "$CHATBOTRS_STATE_FILE" ]]; then
    temporary="$(mktemp "${CHATBOTRS_STATE_FILE}.previous.XXXXXX")" || return
    if ! cp -p -- "$CHATBOTRS_STATE_FILE" "$temporary" || ! mv -- "$temporary" "${CHATBOTRS_STATE_FILE}.previous"; then
      rm -f -- "$temporary"
      return 1
    fi
  fi
  if [[ ! -e "${CHATBOTRS_BOT_INTERPOLATED_ENV_FILE}.previous" && -e "$CHATBOTRS_BOT_INTERPOLATED_ENV_FILE" ]]; then
    cp -p -- "$CHATBOTRS_BOT_INTERPOLATED_ENV_FILE" "${CHATBOTRS_BOT_INTERPOLATED_ENV_FILE}.previous"
  fi
}

restore_previous_chatbotrs_install() {
  local previous

  (( CHATBOTRS_INSTALL_PENDING == 1 )) || return 0
  CHATBOTRS_INSTALL_PENDING=0
  previous="$(chatbotrs_previous_quadlet_dir)"
  if [[ -d "$previous" ]]; then
    rm -rf -- "$CHATBOTRS_QUADLET_DIR" || return 1
    mv -- "$previous" "$CHATBOTRS_QUADLET_DIR" || return 1
  fi
  rm -f -- "${CHATBOTRS_BOT_INTERPOLATED_ENV_FILE}.candidate" || return 1
  if [[ -e "${CHATBOTRS_BOT_INTERPOLATED_ENV_FILE}.previous" ]]; then
    mv -f -- "${CHATBOTRS_BOT_INTERPOLATED_ENV_FILE}.previous" "$CHATBOTRS_BOT_INTERPOLATED_ENV_FILE" || return 1
  fi
  if [[ -e "${CHATBOTRS_STATE_FILE}.previous" ]]; then
    mv -f -- "${CHATBOTRS_STATE_FILE}.previous" "$CHATBOTRS_STATE_FILE" || return 1
  fi
  systemctl daemon-reload
}

preserve_previous_chatbotrs_install() {
  local previous item
  previous="$(chatbotrs_previous_quadlet_dir)"
  if [[ -d "$previous" ]]; then
    if [[ "${CHATBOTRS_RETAIN_ROLLBACK:-0}" == 1 && -d "${previous}.rollback" ]]; then
      rm -rf -- "$previous"
    else
      rm -rf -- "${previous}.rollback"
      mv -- "$previous" "${previous}.rollback"
    fi
  fi
  for item in "$CHATBOTRS_STATE_FILE" "$CHATBOTRS_BOT_INTERPOLATED_ENV_FILE"; do
    if [[ -e "${item}.previous" ]]; then
      if [[ "${CHATBOTRS_RETAIN_ROLLBACK:-0}" == 1 && -e "${item}.rollback" ]]; then
        rm -rf -- "${item}.previous"
      else
        rm -rf -- "${item}.rollback"
        mv -- "${item}.previous" "${item}.rollback"
      fi
    fi
  done
}

reload_chatbotrs_quadlet_units() {
  local unit load_state

  systemctl daemon-reload
  for unit in "${CHATBOTRS_QUADLET_UNITS[@]}"; do
    load_state="$(systemctl show -p LoadState --value "$unit" 2>/dev/null || true)"
    [[ "$load_state" != loaded ]] || continue
    if [[ "$unit" == chatbotrs-bot.service && "$load_state" == masked &&
      -f "${CHATBOTRS_QUADLET_DIR}/chatbotrs-bot.container" ]]; then
      continue
    fi
    echo "[chatbotrs-redeploy] Quadlet generator did not produce ${unit} (LoadState=${load_state:-unknown})" >&2
    return 1
  done
}

run_chatbotrs_oneshot() {
  local unit="$1" since status=0

  since="$(date +%s)"
  systemctl start "$unit" || status=$?
  journalctl --no-pager -o cat -u "$unit" --since "@${since}" || true
  return "$status"
}

chatbotrs_container_health() {
  podman inspect --format '{{if .State.Health}}{{.State.Health.Status}}{{else}}{{.State.Status}}{{end}}' "$1" 2>/dev/null || true
}

start_chatbotrs_service_healthy() {
  local unit="$1" container="$2" verb="${3:-start}" status

  if ! systemctl "$verb" "$unit"; then
    echo "[chatbotrs-redeploy] ${unit} did not become healthy" >&2
    journalctl --no-pager -o cat -u "$unit" -n 60 || true
    return 1
  fi
  status="$(chatbotrs_container_health "$container")"
  if [[ "$status" != healthy ]]; then
    echo "[chatbotrs-redeploy] ${container} health after start: ${status:-unknown}" >&2
    return 1
  fi
  echo "[chatbotrs-redeploy] ${container} healthy"
}

require_chatbotrs_container_stopped() {
  local container="$1" status

  if podman container exists "$container"; then
    if ! status="$(podman inspect --format '{{.State.Status}}' "$container")"; then
      echo "[chatbotrs-redeploy] cannot confirm ${container} state" >&2
      return 1
    fi
    case "$status" in
      created|exited|stopped) return 0 ;;
      *)
        echo "[chatbotrs-redeploy] ${container} is not stopped (state: ${status:-unknown})" >&2
        return 1
        ;;
    esac
  else
    status=$?
    (( status == 1 )) && return 0
    echo "[chatbotrs-redeploy] cannot confirm ${container} absence (podman exit ${status})" >&2
    return 1
  fi
}

require_chatbotrs_writer_absent() {
  local mask active exists=0
  mask="$(systemctl show -p UnitFileState --value chatbotrs-bot.service)" || return 1
  active="$(systemctl show -p ActiveState --value chatbotrs-bot.service)" || return 1
  podman container exists chatbotrs-bot || exists=$?
  [[ "$mask" == masked && ( "$active" == failed || "$active" == inactive ) && "$exists" == 1 ]]
}

stop_chatbotrs_writer() {
  systemctl mask --now chatbotrs-bot.service || return 1
  require_chatbotrs_container_stopped chatbotrs-bot || return 1
  echo "[chatbotrs-redeploy] chatbotrs-bot writer stopped"
}
