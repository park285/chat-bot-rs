#!/usr/bin/env bash
set -euo pipefail

set +x +a
ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BUILD_IMAGE=1
BUILD_NO_CACHE=0
FOLLOW_LOGS=0
FRESH_INSTALL=0
EMOTICONS_DIR=""
export CHATBOTRS_COMMON_ENV_FILE="${CHATBOTRS_COMMON_ENV_FILE:-/etc/stack-secrets/chatbotrs/common.env}"
export CHATBOTRS_IMAGE_REF="${CHATBOTRS_IMAGE_REF:-localhost/chat-bot-rs-bot:local}"
readonly CHATBOTRS_AMBIENT_TAILSCALE_BIND_IP="${TAILSCALE_BIND_IP:-}"
readonly CHATBOTRS_AMBIENT_IRIS_PEER_IPV4="${IRIS_PEER_IPV4:-}"
CHATBOTRS_EFFECTIVE_REQUIRED_KEYS=(IRIS_BASE_URL IRIS_BOT_TOKEN IRIS_WEBHOOK_TOKEN)

usage() {
  cat <<'USAGE'
Usage: sudo scripts/chatbotrs-redeploy.sh [options]

rootful Podman + Quadlet(/etc/containers/systemd/chat-bot-rs) 배포다.
순서: candidate provenance·platform 검증 → Quadlet 설치 → AI 사전 검사 → 상태 DB 확인 → bot 정지
→ (선택) SQLite 상태 초기화 → bot 재생성.
SQLite 상태 DB(/var/lib/chat-bot-rs/state/chatbotrs-state.db)가 없으면 --fresh-install 없이는 bot을 멈추기 전에 거절한다.

Options:
  --no-build              기존 이미지(localhost/chat-bot-rs-bot:local)를 재사용
  --fresh-install         상태 DB가 없는 호스트에서만 빈 SQLite 상태를 만든다
  --emoticons-dir <path>  writer 정지 구간에서 해당 경로의 이모티콘 팩을 상태 DB에 멱등 동기화한다
  --no-cache              layer cache 없이 이미지 재빌드
  --follow-logs           배포 성공 후 bot journal follow
  -h, --help              도움말

기동 대기는 각 unit의 TimeoutStartSec과 Notify=healthy가 정한다.
USAGE
}

require_command() {
  local cmd="$1"
  if ! command -v "$cmd" >/dev/null 2>&1; then
    echo "[chatbotrs-redeploy] required command not found: $cmd" >&2
    exit 1
  fi
}

require_root() {
  if [[ "$(id -u)" != 0 ]]; then
    echo "[chatbotrs-redeploy] run as root (sudo); rootful Podman and system units require it" >&2
    exit 1
  fi
}

ensure_runtime_user_env() {
  CHATBOTRS_UID="${CHATBOTRS_UID:-$(chatbotrs_runtime_user_id)}"
  CHATBOTRS_GID="${CHATBOTRS_GID:-$(chatbotrs_runtime_group_id)}"

  if [[ ! "$CHATBOTRS_UID" =~ ^[1-9][0-9]*$ || ! "$CHATBOTRS_GID" =~ ^[1-9][0-9]*$ ]]; then
    echo "[chatbotrs-redeploy] refusing to run containers as root; set CHATBOTRS_UID/GID to a non-root runtime identity" >&2
    exit 1
  fi

  install -Z -d -m 0750 -o "$CHATBOTRS_UID" -g "$CHATBOTRS_GID" -- "$ROOT_DIR/logs"
  install -Z -d -m 0700 -o "$CHATBOTRS_UID" -g "$CHATBOTRS_GID" -- "$CHATBOTRS_STATE_DIR/state"
  [[ -e "$ROOT_DIR/logs/bot-chatbotrs.log" ]] ||
    install -Z -m 0644 -o "$CHATBOTRS_UID" -g "$CHATBOTRS_GID" /dev/null "$ROOT_DIR/logs/bot-chatbotrs.log"
}

resolve_inventory_addresses() {
  local canonical_bind canonical_peer

  canonical_bind="$(read_env_assignment_from_files TAILSCALE_BIND_IP "$CHATBOTRS_COMMON_ENV_FILE" || true)"
  canonical_peer="$(read_env_assignment_from_files IRIS_PEER_IPV4 "$CHATBOTRS_COMMON_ENV_FILE" || true)"
  if ! TAILSCALE_BIND_IP="$(chatbotrs_select_inventory_ipv4 "$CHATBOTRS_AMBIENT_TAILSCALE_BIND_IP" "$canonical_bind")"; then
    echo "[chatbotrs-redeploy] TAILSCALE_BIND_IP must equal the common.env inventory" >&2
    exit 1
  fi
  if ! IRIS_PEER_IPV4="$(chatbotrs_select_inventory_ipv4 "$CHATBOTRS_AMBIENT_IRIS_PEER_IPV4" "$canonical_peer")"; then
    echo "[chatbotrs-redeploy] IRIS_PEER_IPV4 must equal the common.env inventory" >&2
    exit 1
  fi
}

validate_chatbotrs_runtime_inputs() {
  resolve_inventory_addresses
  validate_effective_env_keys "$CHATBOTRS_COMMON_ENV_FILE" "$CHATBOTRS_BOT_ENV_FILE" -- "${CHATBOTRS_EFFECTIVE_REQUIRED_KEYS[@]}"
  require_runtime_infra_endpoints "$CHATBOTRS_BOT_ENV_FILE"
  require_runtime_secret_files "$CHATBOTRS_COMMON_ENV_FILE" "$CHATBOTRS_BOT_ENV_FILE"
}

write_staged_chatbotrs_host_files() {
  if [[ -n "$CURRENT_BOT_IMAGE_ID" ]]; then
    write_chatbotrs_state "$CURRENT_BOT_IMAGE_ID"
  else
    write_chatbotrs_state "$CHATBOTRS_CANDIDATE_IMAGE_ID"
  fi
  write_chatbotrs_bot_interpolated_env "${CHATBOTRS_BOT_INTERPOLATED_ENV_FILE}.candidate"
}

log_step() {
  printf '\n[chatbotrs-redeploy] %s\n' "$1"
}

restore_chatbotrs_install_on_failure() {
  local status=$?

  (( status != 0 )) || return 0
  (( CHATBOTRS_INSTALL_PENDING == 1 )) || exit "$status"
  echo "[chatbotrs-redeploy] a step before the writer stop failed; restoring the previous Quadlet units and host values" >&2
  if ! restore_previous_chatbotrs_install; then
    echo "[chatbotrs-redeploy] restoring the previous installation failed; check ${CHATBOTRS_QUADLET_DIR} and $(chatbotrs_previous_quadlet_dir) before chatbotrs restarts" >&2
  fi
  exit "$status"
}

commit_chatbotrs_install() {
  trap - EXIT
  preserve_previous_chatbotrs_install
}

stop_chatbotrs_on_activation_failure() {
  local status=$?

  (( status != 0 )) || return 0
  trap - EXIT
  echo "[chatbotrs-redeploy] candidate activation failed; stopping and masking the writer" >&2
  if ! stop_chatbotrs_writer; then
    echo "[chatbotrs-redeploy] writer hold is unconfirmed; inspect the unit and container before recovery" >&2
  fi
  exit "$status"
}

build_chatbotrs_candidate_image() {
  local -a args=(build --platform "$CHATBOTRS_TARGET_PLATFORM" -f "$ROOT_DIR/deploy/docker/Dockerfile" --target bot
    --build-arg "VERSION=${VERSION}" --build-arg "REVISION=${REVISION}" --build-arg "CREATED=${CREATED}"
    -t "$CHATBOTRS_IMAGE_REF")

  (( BUILD_NO_CACHE == 0 )) || args+=(--no-cache)
  podman "${args[@]}" "$ROOT_DIR"
}

render_chatbotrs_state() {
  CHATBOTRS_STATE_LINES=(
    "CHATBOTRS_ROOT=${ROOT_DIR}"
    "CHATBOTRS_UID=${CHATBOTRS_UID}"
    "CHATBOTRS_GID=${CHATBOTRS_GID}"
    "TAILSCALE_BIND_IP=${TAILSCALE_BIND_IP}"
    "IRIS_PEER_IPV4=${IRIS_PEER_IPV4}"
    "CHATBOTRS_IMAGE=$1"
    "CHATBOTRS_CANDIDATE_IMAGE=$2"
  )
}

write_chatbotrs_state() {
  render_chatbotrs_state "$1" "$CHATBOTRS_CANDIDATE_IMAGE_ID"
  write_chatbotrs_state_file "${CHATBOTRS_STATE_LINES[@]}"
}

cancel_probe() {
  local attempt group=$active_probe_pid
  active_probe_pid=
  trap '' HUP INT TERM
  cancelled=$1
  [[ -n "$group" ]] || return 0
  kill -TERM -- "-$group" 2>/dev/null || return 0
  for (( attempt=0; attempt<40; attempt++ )); do
    kill -0 -- "-$group" 2>/dev/null || return 0
    sleep 0.05 {CHATBOTRS_DEPLOY_LOCK_FD}>&-
  done
  kill -KILL -- "-$group" 2>/dev/null || true
}

run_probe_command() {
  local phase=$1 pid completed status=0
  shift
  [[ "$phase" == cleanup ]] || (( cancelled == 0 )) || return "$cancelled"
  set -m
  "$@" {CHATBOTRS_DEPLOY_LOCK_FD}>&- &
  pid=$!
  set +m
  if [[ "$phase" == verify ]]; then
    active_probe_pid=$pid
    if (( cancelled != 0 )); then cancel_probe "$cancelled"; fi
  fi
  wait -p completed "$pid" || status=$?
  active_probe_pid=
  if [[ ! -v completed ]]; then
    wait "$pid"
  else
    return "$status"
  fi
}

run_probe_cleanup() {
  run_probe_command cleanup timeout -k 2 30 "$@"
}

check_candidate_binaries() {
  local binary
  for binary in chat-bot healthcheck; do
    if ! run_probe_command verify podman cp "$probe:/app/$binary" "$dir/$binary" >/dev/null; then
      echo "[chatbotrs-redeploy] could not extract candidate /app/$binary" >&2
      return 1
    fi
  done
  run_probe_command verify python3 -I "$ROOT_DIR/scripts/lib/chatbotrs-binary-provenance.py" "$dir/chat-bot" "$dir/healthcheck" "$ROOT_DIR/Cargo.lock"
}

verify_candidate_binary_provenance() {
  local name owner dir probe identity probe_pattern active_probe_pid="" cancelled=0 status=0

  read -r name </proc/sys/kernel/random/uuid
  read -r owner </proc/sys/kernel/random/uuid
  name="chatbotrs-probe-$name"
  probe_pattern="^([0-9a-f]{64}) ${owner}$"
  trap 'cancel_probe 129' HUP
  trap 'cancel_probe 130' INT
  trap 'cancel_probe 143' TERM
  dir="$(mktemp -d)" || exit 1
  if ! run_probe_command verify podman create --pull=never --name "$name" --label "chatbotrs.probe=$owner" "$CHATBOTRS_CANDIDATE_IMAGE_ID" >"$dir/id"; then
    echo "[chatbotrs-redeploy] could not create a stopped probe container from the candidate image" >&2
    status=1
  fi
  if run_probe_cleanup podman container inspect --format '{{.ID}} {{index .Config.Labels "chatbotrs.probe"}}' "$name" >"$dir/identity" &&
    identity="$(<"$dir/identity")" &&
    [[ "$identity" =~ $probe_pattern ]]; then
    probe=${BASH_REMATCH[1]}
    if [[ "$status" == 0 && "$(<"$dir/id")" == "$probe" ]]; then
      check_candidate_binaries || status=$?
    else
      echo "[chatbotrs-redeploy] missing or mismatched probe container ID for $name" >&2
      status=1
    fi
    if ! run_probe_cleanup podman rm -f "$probe" >/dev/null; then
      echo "[chatbotrs-redeploy] could not remove probe container $probe" >&2
      if (( status == 0 )); then status=1; fi
    fi
  else
    echo "[chatbotrs-redeploy] could not confirm probe ownership for $name" >&2
    status=1
  fi
  if ! run_probe_cleanup rm -rf -- "$dir" && (( status == 0 )); then status=1; fi
  trap - HUP INT TERM
  (( cancelled == 0 )) || return "$cancelled"
  return "$status"
}

container_image_label() {
  local container_id="$1"
  local label="$2"

  podman inspect --format "{{ index .Config.Labels \"${label}\" }}" "$container_id"
}

verify_container_image_provenance() {
  local container_id="$1"
  local version revision created

  version="$(container_image_label "$container_id" "org.opencontainers.image.version")"
  revision="$(container_image_label "$container_id" "org.opencontainers.image.revision")"
  created="$(container_image_label "$container_id" "org.opencontainers.image.created")"

  if [[ -z "$version" || "$version" == "<no value>" || "$version" == "dev" || "$version" == "unknown" ]]; then
    echo "[chatbotrs-redeploy] container image has no exact version provenance" >&2
    return 1
  fi
  if [[ ! "$revision" =~ ^[0-9a-f]{40}$ ]]; then
    echo "[chatbotrs-redeploy] container image has incomplete source revision provenance" >&2
    return 1
  fi
  if [[ ! "$created" =~ ^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}Z$ ]]; then
    echo "[chatbotrs-redeploy] container image has no creation timestamp provenance" >&2
    return 1
  fi

  if [[ -n "${VERSION:-}" && "$version" != "$VERSION" ]]; then
    echo "[chatbotrs-redeploy] image VERSION does not match requested build: configured=${VERSION}, actual=${version}" >&2
    return 1
  fi
  if [[ -n "${CREATED:-}" && "$created" != "$CREATED" ]]; then
    echo "[chatbotrs-redeploy] image CREATED does not match requested build: configured=${CREATED}, actual=${created}" >&2
    return 1
  fi

  require_matching_revision "image REVISION" "${REVISION:-}" "$revision" || return 1

  echo "[chatbotrs-redeploy] image provenance verified: version=${version}, revision=${revision}"
}

run_chatbotrs_candidate_preflights() {
  log_step "validating runtime configuration and AI provider readiness"
  run_chatbotrs_oneshot chatbotrs-bot-preflight.service
}

verify_chatbotrs_candidate_container() {
  verify_running_chatbotrs_candidate_image chatbotrs-bot
  verify_container_image_provenance chatbotrs-bot
}

activate_chatbotrs_candidate() {
  require_chatbotrs_writer_absent
  require_chatbotrs_state_db
  rm -f -- "$CHATBOTRS_FRESH_INSTALL_FILE"
  sync -f "$CHATBOTRS_STATE_DIR"
  write_chatbotrs_state "$CHATBOTRS_CANDIDATE_IMAGE_ID"
  trap stop_chatbotrs_on_activation_failure EXIT
  log_step "starting chatbotrs bot"
  systemctl unmask chatbotrs-bot.service
  start_chatbotrs_service_healthy chatbotrs-bot.service chatbotrs-bot
  verify_chatbotrs_candidate_container
  rm -f -- "$CHATBOTRS_ACTIVATION_PENDING_FILE"
  trap - EXIT
}

while (($# > 0)); do
  case "$1" in
    --no-build) BUILD_IMAGE=0 ;;
    --fresh-install) FRESH_INSTALL=1 ;;
    --emoticons-dir)
      shift
      if (($# == 0)) || [[ -z "$1" ]]; then
        echo "[chatbotrs-redeploy] --emoticons-dir requires a directory path" >&2
        exit 1
      fi
      EMOTICONS_DIR="$1"
      ;;
    --emoticons-dir=*)
      EMOTICONS_DIR="${1#*=}"
      if [[ -z "$EMOTICONS_DIR" ]]; then
        echo "[chatbotrs-redeploy] --emoticons-dir requires a directory path" >&2
        exit 1
      fi
      ;;
    --no-cache) BUILD_NO_CACHE=1 ;;
    --follow-logs) FOLLOW_LOGS=1 ;;
    -h|--help) usage; exit 0 ;;
    *)
      echo "[chatbotrs-redeploy] unknown option: $1" >&2
      usage >&2
      exit 1
      ;;
  esac
  shift
done

require_root
. "$ROOT_DIR/scripts/lib/chatbotrs-runtime-env.sh"
. "$ROOT_DIR/scripts/lib/chatbotrs-build-metadata.sh"
. "$ROOT_DIR/scripts/lib/chatbotrs-image-candidate.sh"
. "$ROOT_DIR/scripts/lib/chatbotrs-quadlet.sh"
CHATBOTRS_ACTIVATION_PENDING_FILE="${CHATBOTRS_STATE_DIR}/.activation.pending"
. "$ROOT_DIR/scripts/lib/chatbotrs-state-origin.sh"
for command_name in podman systemctl journalctl python3 sha256sum flock timeout; do
  require_command "$command_name"
done

install -d -m 0700 -- "$CHATBOTRS_STATE_DIR"
exec {CHATBOTRS_DEPLOY_LOCK_FD}>>"${CHATBOTRS_STATE_DIR}/.redeploy.lock"
if ! flock -n "$CHATBOTRS_DEPLOY_LOCK_FD"; then
  echo "[chatbotrs-redeploy] another redeploy owns the deployment state" >&2
  exit 1
fi
if [[ -e "$CHATBOTRS_STATE_DIR/fresh-install.pending" || -L "$CHATBOTRS_STATE_DIR/fresh-install.pending" ]]; then
  echo '[chatbotrs-redeploy] 미해결 상태 초기화입니다. 상태 DB와 writer 차단 상태를 확인하기 전에는 재시도하지 마십시오.' >&2
  exit 1
fi

if [[ -n "$EMOTICONS_DIR" ]]; then
  validate_chatbotrs_emoticons_dir "$EMOTICONS_DIR"
fi

cd "$ROOT_DIR"
ensure_runtime_user_env
inspect_chatbotrs_vault_gate_dropins
if ! chatbotrs_vault_gate_installed; then
  validate_chatbotrs_runtime_inputs
fi
configure_chatbotrs_build_metadata "$ROOT_DIR"
CHATBOTRS_TARGET_PLATFORM="$(chatbotrs_host_platform)"

log_step "redeploying chatbotrs (target platform ${CHATBOTRS_TARGET_PLATFORM}, runtime uid/gid ${CHATBOTRS_UID}:${CHATBOTRS_GID})"
if (( BUILD_IMAGE == 1 )); then
  log_step "build provenance: version=${VERSION}, revision=${REVISION}; dependency versions come from the reviewed Cargo.lock"
  log_step "building chatbotrs image"
  build_chatbotrs_candidate_image
fi

resolve_and_bind_chatbotrs_candidate_image
verify_candidate_binary_provenance
echo "[chatbotrs-redeploy] candidate binary provenance verified against Cargo.lock"
if ! chatbotrs_vault_gate_installed; then
  render_chatbotrs_bot_interpolated_env
fi

initial_install_matches_candidate() {
  [[ -f "$CHATBOTRS_FRESH_INSTALL_FILE" && ! -L "$CHATBOTRS_FRESH_INSTALL_FILE" &&
     $(stat -c '%a:%u:%s' -- "$CHATBOTRS_FRESH_INSTALL_FILE") == "600:$EUID:72" &&
     $(cat -- "$CHATBOTRS_FRESH_INSTALL_FILE") == "$CHATBOTRS_CANDIDATE_IMAGE_ID" ]]
}

CURRENT_BOT_IMAGE_ID=""
if [[ -e "$CHATBOTRS_STATE_FILE" || -L "$CHATBOTRS_STATE_FILE" ]]; then
  if [[ ! -f "$CHATBOTRS_STATE_FILE" ]] ||
    ! CURRENT_BOT_IMAGE_ID="$(read_env_assignment "$CHATBOTRS_STATE_FILE" CHATBOTRS_IMAGE)" ||
    ! chatbotrs_state_value_is_plain "$CURRENT_BOT_IMAGE_ID"; then
    echo "[chatbotrs-redeploy] $CHATBOTRS_STATE_FILE exists but CHATBOTRS_IMAGE is unreadable or not a plain state value; restore a verified previous state before redeploying" >&2
    exit 1
  fi
else
  initial_install_recorded=0
  if [[ -e "$CHATBOTRS_FRESH_INSTALL_FILE" || -L "$CHATBOTRS_FRESH_INSTALL_FILE" ]]; then
    if ! initial_install_matches_candidate; then
      echo "[chatbotrs-redeploy] incomplete initial installation does not match this candidate; refusing fresh-install classification" >&2
      exit 1
    fi
    initial_install_recorded=1
  fi
  if ! initial_load_state="$(systemctl show -p LoadState --value chatbotrs-bot.service)"; then
    echo "[chatbotrs-redeploy] cannot confirm the bot unit state; refusing fresh-install classification" >&2
    exit 1
  fi
  initial_container_status=0
  podman container exists chatbotrs-bot || initial_container_status=$?
  if [[ "$initial_container_status" != 1 ]] ||
    [[ "$initial_load_state" != not-found && ( "$initial_load_state" != masked || "$initial_install_recorded" != 1 ) ]]; then
    echo "[chatbotrs-redeploy] existing or unconfirmed bot has no Quadlet image state; refusing fresh-install classification" >&2
    exit 1
  fi
  if [[ "$initial_install_recorded" == 1 ]]; then
    echo "[chatbotrs-redeploy] resuming the recorded initial installation for the same candidate"
  fi
fi
if (( FRESH_INSTALL )) && [[ -n $CURRENT_BOT_IMAGE_ID ]]; then
  if [[ $CURRENT_BOT_IMAGE_ID != "$CHATBOTRS_CANDIDATE_IMAGE_ID" ]] ||
     ! initial_install_matches_candidate || ! require_chatbotrs_writer_absent; then
    echo '[chatbotrs-redeploy] 기존 설치에는 신규 상태를 승인할 수 없습니다.' >&2
    exit 1
  fi
fi
if (( FRESH_INSTALL )); then
  require_chatbotrs_state_db_absent
fi
if [[ -z "$CURRENT_BOT_IMAGE_ID" ]] && podman container exists chatbotrs-bot; then
  echo "[chatbotrs-redeploy] existing bot without deployment state is not a first installation; restore verified state" >&2
  exit 1
fi
CHATBOTRS_RETAIN_ROLLBACK=0
if [[ -e "$CHATBOTRS_ACTIVATION_PENDING_FILE" ]]; then
  CHATBOTRS_RETAIN_ROLLBACK=1
fi

require_chatbotrs_mcs_policies
log_step "installing Quadlet units and host values"
trap restore_chatbotrs_install_on_failure EXIT
if [[ -z "$CURRENT_BOT_IMAGE_ID" ]]; then
  install_chatbotrs_quadlet_units --mask-bot
else
  install_chatbotrs_quadlet_units
fi
keep_previous_chatbotrs_host_files
reload_chatbotrs_quadlet_units

if chatbotrs_vault_gate_installed; then
  log_step "refreshing Azure Key Vault gated secrets"
  run_chatbotrs_oneshot iris-vault-gate@chatbotrs-bot.service
  validate_chatbotrs_runtime_inputs
  render_chatbotrs_bot_interpolated_env
fi
write_staged_chatbotrs_host_files

run_chatbotrs_candidate_preflights
if (( FRESH_INSTALL == 0 )); then
  require_chatbotrs_state_db
  check_chatbotrs_templates
fi

commit_chatbotrs_install
log_step "stopping chatbotrs before application replacement"
touch -- "$CHATBOTRS_ACTIVATION_PENDING_FILE"
stop_chatbotrs_writer
require_chatbotrs_writer_absent
write_chatbotrs_state "${CURRENT_BOT_IMAGE_ID:-$CHATBOTRS_CANDIDATE_IMAGE_ID}"
activate_chatbotrs_bot_interpolated_env "$CHATBOTRS_BOT_INTERPOLATED_ENV_FILE"

if (( FRESH_INSTALL )) && ! complete_chatbotrs_fresh_install; then
  echo '[chatbotrs-redeploy] SQLite 상태 초기화를 수용하지 않았습니다. writer를 열지 말고 차단 상태와 상태 DB를 확인하십시오.' >&2
  exit 1
fi

if [[ -n "$EMOTICONS_DIR" ]]; then
  log_step "syncing emoticon packs into SQLite state database"
  if ! run_chatbotrs_emoticon_sync "$EMOTICONS_DIR"; then
    echo '[chatbotrs-redeploy] 이모티콘 동기화에 실패했습니다. writer(chatbotrs-bot.service)는 mask·정지 상태입니다. 상태 DB와 입력 디렉터리를 확인하십시오.' >&2
    exit 1
  fi
fi

activate_chatbotrs_candidate

log_step "redeploy completed successfully"
exec {CHATBOTRS_DEPLOY_LOCK_FD}>&-

if (( FOLLOW_LOGS == 1 )); then
  log_step "following logs"
  journalctl -o cat -f -u chatbotrs-bot.service
fi
