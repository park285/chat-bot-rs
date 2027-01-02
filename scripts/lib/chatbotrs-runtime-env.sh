#!/usr/bin/env bash

read_env_assignment() {
  local file="$1"
  local key="$2"
  awk -v want="$key" '
    /^[[:space:]]*(#|$)/ { next }
    {
      line = $0
      sub(/^[[:space:]]*export[[:space:]]+/, "", line)
      eq = index(line, "=")
      if (eq == 0) { next }
      key = substr(line, 1, eq - 1)
      sub(/^[[:space:]]+/, "", key)
      sub(/[[:space:]]+$/, "", key)
      if (key == want) { print substr(line, eq + 1); found = 1 }
    }
    END { if (!found) exit 1 }
  ' "$file" | tail -n 1
}

strip_env_value_quotes() {
  local value="$1"
  if [[ "$value" == \"*\" && "$value" == *\" ]]; then printf '%s\n' "${value:1:${#value}-2}"; return; fi
  if [[ "$value" == \'*\' && "$value" == *\' ]]; then printf '%s\n' "${value:1:${#value}-2}"; return; fi
  printf '%s\n' "$value"
}

read_env_assignment_from_files() {
  local key="$1" file candidate value found=0
  shift
  for file in "$@"; do
    if candidate="$(read_env_assignment "$file" "$key" 2>/dev/null)"; then
      found=1
      value="$candidate"
    fi
  done
  (( found == 1 )) || return 1
  strip_env_value_quotes "$value"
}

chatbotrs_runtime_user_id() {
  if [[ -n "${SUDO_UID:-}" && "${SUDO_UID:-0}" != "0" ]]; then
    printf '%s\n' "$SUDO_UID"
    return
  fi
  id -u
}

chatbotrs_runtime_group_id() {
  local group_entry

  group_entry="$(getent group chatbotrs-runtime 2>/dev/null || true)"
  if [[ -n "$group_entry" ]]; then
    printf '%s\n' "$group_entry" | awk -F: '{print $3}'
    return
  fi
  id -g
}

chatbotrs_validate_ipv4() {
  local address="$1" octet
  local -a octets

  [[ "$address" =~ ^([0-9]{1,3}\.){3}[0-9]{1,3}$ ]] || return 1
  IFS=. read -r -a octets <<<"$address"
  for octet in "${octets[@]}"; do
    (( 10#$octet <= 255 )) || return 1
  done
}

chatbotrs_select_inventory_ipv4() {
  local ambient="$1" canonical="$2"

  chatbotrs_validate_ipv4 "$canonical" || return 1
  [[ -z "$ambient" || "$ambient" == "$canonical" ]] || return 1
  printf '%s' "$canonical"
}

validate_rendered_env_file() {
  local file="$1" required_key
  shift || true
  if [[ ! -r "$file" ]]; then echo "[chatbotrs-redeploy] rendered env file not readable: $file" >&2; exit 1; fi
  if ! awk '
    /^[[:space:]]*(#|$)/ { next }
    {
      line = $0
      sub(/^[[:space:]]*export[[:space:]]+/, "", line)
      eq = index(line, "=")
      if (eq == 0) { exit 1 }
      key = substr(line, 1, eq - 1)
      sub(/^[[:space:]]+/, "", key)
      sub(/[[:space:]]+$/, "", key)
      if (key !~ /^[A-Za-z_][A-Za-z0-9_]*$/) { exit 1 }
    }
  ' "$file"; then
    echo "[chatbotrs-redeploy] rendered env file has invalid KEY=VALUE format: $file" >&2
    exit 1
  fi
  for required_key in "$@"; do
    if ! read_env_assignment "$file" "$required_key" >/dev/null; then
      echo "[chatbotrs-redeploy] ${file##*/} missing required env key: ${required_key}" >&2
      exit 1
    fi
  done
}

validate_effective_env_keys() {
  local files=() required_key file
  while (($# > 0)); do
    if [[ "$1" == "--" ]]; then shift; break; fi
    files+=("$1"); shift
  done
  for file in "${files[@]}"; do validate_rendered_env_file "$file"; done
  for required_key in "$@"; do
    if ! read_env_assignment_from_files "$required_key" "${files[@]}" >/dev/null; then
      echo "[chatbotrs-redeploy] effective env missing required key: ${required_key}" >&2
      exit 1
    fi
  done
}

CHATBOTRS_METRICS_AUTH_TOKEN_FILE_DEFAULT="/etc/stack-secrets/chatbotrs/certs/metrics-auth-token"
CHATBOTRS_CONTAINER_CERTS_DIR="/run/chatbotrs/certs"
CHATBOTRS_HOST_CERTS_DIR="/etc/stack-secrets/chatbotrs/certs"
CHATBOTRS_CONTAINER_SECRETS_DIR="/run/chatbotrs/secrets"
CHATBOTRS_HOST_SECRETS_DIR="/etc/stack-secrets/chatbotrs/secrets"
# shellcheck disable=SC2034
CHATBOTRS_BOT_ENV_FILE="/etc/stack-secrets/chatbotrs/bot.env"
CHATBOTRS_OPTIONAL_SECRET_FILE_KEYS=(
  ADMIN_TOKEN
  ADMIN_ROOM_IDS
  ADMIN_USER_IDS
  ADMIN_USER_ROLES
  BANNED_ROOM_IDS
  BANNED_USER_IDS
  DESIGNATED_USER_NAMES
  IMAGE_QUOTA_EXEMPT_ROOM_IDS
  IMAGE_QUOTA_EXEMPT_USER_IDS
  NICKNAME_HISTORY_DISPLAY_LIMITS
)
CHATBOTRS_UNIT_H3_BOOT_FILES=(
  "CHATBOTRS_H3_CERT_FILE:chatbotrs-h3.crt"
  "CHATBOTRS_H3_KEY_FILE:chatbotrs-h3.key"
)

require_secret_file_ready() {
  local key="$1" path="$2" mode size

  if [[ -L "$path" ]]; then
    echo "[chatbotrs-redeploy] ${key}_FILE must not be a symlink: ${path}" >&2
    return 1
  fi
  if [[ ! -e "$path" ]]; then
    echo "[chatbotrs-redeploy] ${key}_FILE is missing: ${path}" >&2
    return 1
  fi
  if [[ ! -f "$path" ]]; then
    echo "[chatbotrs-redeploy] ${key}_FILE must be a regular file: ${path}" >&2
    return 1
  fi

  if ! mode="$(stat -c '%a' "$path" 2>/dev/null)" || ! size="$(stat -c '%s' "$path" 2>/dev/null)"; then
    echo "[chatbotrs-redeploy] ${key}_FILE cannot be inspected: ${path}" >&2
    return 1
  fi
  if [[ ! "$mode" =~ ^[0-7]+$ || ! "$size" =~ ^[0-9]+$ ]]; then
    echo "[chatbotrs-redeploy] ${key}_FILE metadata is unusable: ${path}" >&2
    return 1
  fi
  if (( size == 0 )); then
    echo "[chatbotrs-redeploy] ${key}_FILE is empty: ${path}" >&2
    return 1
  fi

  if (( (8#$mode & 8#400) == 0 || (8#$mode & 8#137) != 0 )); then
    echo "[chatbotrs-redeploy] ${key}_FILE has insecure permissions ${mode}: ${path}" >&2
    return 1
  fi

  if ! grep -q '[^[:space:]]' "$path" 2>/dev/null; then
    echo "[chatbotrs-redeploy] ${key}_FILE is whitespace-only: ${path}" >&2
    return 1
  fi
}

require_boot_file_ready() {
  local key="$1" path="$2"

  if [[ -L "$path" ]]; then
    echo "[chatbotrs-redeploy] ${key} must not be a symlink: ${path}" >&2
    return 1
  fi
  if [[ ! -e "$path" ]]; then
    echo "[chatbotrs-redeploy] ${key} is missing: ${path}" >&2
    return 1
  fi
  if [[ ! -f "$path" ]]; then
    echo "[chatbotrs-redeploy] ${key} must be a regular file: ${path}" >&2
    return 1
  fi
  if [[ ! -r "$path" ]]; then
    echo "[chatbotrs-redeploy] ${key} is not readable: ${path}" >&2
    return 1
  fi
  if [[ ! -s "$path" ]]; then
    echo "[chatbotrs-redeploy] ${key} is empty: ${path}" >&2
    return 1
  fi
}

resolve_metrics_auth_token_file() {
  local common_env_file="$1" value

  value="${CHATBOTRS_METRICS_AUTH_TOKEN_FILE:-}"
  if [[ -z "$value" ]]; then
    value="$(read_env_assignment_from_files CHATBOTRS_METRICS_AUTH_TOKEN_FILE "$common_env_file" || true)"
  fi

  printf '%s\n' "${value:-$CHATBOTRS_METRICS_AUTH_TOKEN_FILE_DEFAULT}"
}

resolve_host_secret_file_path() {
  local path="$1"

  case "$path" in
    "$CHATBOTRS_CONTAINER_CERTS_DIR")
      printf '%s\n' "$CHATBOTRS_HOST_CERTS_DIR"
      ;;
    "$CHATBOTRS_CONTAINER_CERTS_DIR"/*)
      printf '%s/%s\n' "$CHATBOTRS_HOST_CERTS_DIR" "${path#"$CHATBOTRS_CONTAINER_CERTS_DIR"/}"
      ;;
    "$CHATBOTRS_CONTAINER_SECRETS_DIR")
      printf '%s\n' "$CHATBOTRS_HOST_SECRETS_DIR"
      ;;
    "$CHATBOTRS_CONTAINER_SECRETS_DIR"/*)
      printf '%s/%s\n' "$CHATBOTRS_HOST_SECRETS_DIR" "${path#"$CHATBOTRS_CONTAINER_SECRETS_DIR"/}"
      ;;
    *)
      printf '%s\n' "$path"
      ;;
  esac
}

require_runtime_secret_files() {
  local common_env_file="$1" key path spec filename failures=0

  path="$(resolve_metrics_auth_token_file "$common_env_file")"
  path="$(resolve_host_secret_file_path "$path")"
  require_secret_file_ready CHATBOTRS_METRICS_AUTH_TOKEN "$path" || failures=$((failures + 1))

  for key in "${CHATBOTRS_OPTIONAL_SECRET_FILE_KEYS[@]}"; do
    path="$(read_env_assignment_from_files "${key}_FILE" "$@" || true)"
    [[ -n "$path" ]] || continue
    path="$(resolve_host_secret_file_path "$path")"
    require_secret_file_ready "$key" "$path" || failures=$((failures + 1))
  done

  for spec in "${CHATBOTRS_UNIT_H3_BOOT_FILES[@]}"; do
    key="${spec%%:*}"
    filename="${spec#*:}"
    path="${CHATBOTRS_HOST_CERTS_DIR}/${filename}"
    require_boot_file_ready "$key" "$path" || failures=$((failures + 1))
  done

  path="${CHATBOTRS_H3_CA_CERT_FILE:-}"
  if [[ -z "$path" ]]; then
    path="$(read_env_assignment_from_files CHATBOTRS_H3_CA_CERT_FILE "$common_env_file" || true)"
  fi
  if [[ -n "$path" && "$path" != "$CHATBOTRS_CONTAINER_CERTS_DIR/iris-ca.pem" ]]; then
    echo "[chatbotrs-redeploy] HEALTHCHECK_CA_CERT_FILE must use the unit-owned ${CHATBOTRS_CONTAINER_CERTS_DIR}/iris-ca.pem" >&2
    failures=$((failures + 1))
  fi
  path="$CHATBOTRS_CONTAINER_CERTS_DIR/iris-ca.pem"
  path="$(resolve_host_secret_file_path "$path")"
  require_boot_file_ready HEALTHCHECK_CA_CERT_FILE "$path" || failures=$((failures + 1))

  if (( failures > 0 )); then
    echo "[chatbotrs-redeploy] refusing to mutate the running stack: ${failures} runtime secret file(s) failed preflight; check /etc/stack-secrets and re-run" >&2
    exit 1
  fi

  echo "[chatbotrs-redeploy] runtime secret files preflight ok"
}
