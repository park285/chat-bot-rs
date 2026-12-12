#!/usr/bin/env bash
set -euo pipefail

DEFAULT_VALKEY_TEST_IMAGE="docker.io/valkey/valkey:9.2.2-alpine3.25@sha256:ae04a5023e8dcdcf6aee74542ca38e1e55769bad888e7b2fb99c232b6a63b21a"
VALKEY_TEST_CONTAINER=""
VALKEY_TEST_OWNER_SENTINEL_KEY="ci:ephemeral-valkey:owner-token"

cleanup_ephemeral_valkey() {
  if [[ -n "${VALKEY_TEST_CONTAINER}" ]]; then
    podman rm -f "${VALKEY_TEST_CONTAINER}" >/dev/null 2>&1 || true
    VALKEY_TEST_CONTAINER=""
  fi
  unset TEST_VALKEY_ADDR TEST_VALKEY_OWNER_TOKEN
}

ephemeral_valkey_trap_exit() {
  if (( ${BASH_SUBSHELL:-0} > 0 )); then
    return
  fi

  cleanup_ephemeral_valkey
}

ephemeral_valkey_trap_int() {
  cleanup_ephemeral_valkey
  exit 130
}

ephemeral_valkey_trap_term() {
  cleanup_ephemeral_valkey
  exit 143
}

start_ephemeral_valkey() {
  local image="${1:-${DEFAULT_VALKEY_TEST_IMAGE}}"
  local container_prefix="$2"
  local ready_timeout="$3"

  [[ "${container_prefix}" =~ ^[A-Za-z0-9][A-Za-z0-9_.-]*$ ]] || {
    echo "[pre-push] invalid ephemeral valkey container prefix" >&2
    exit 1
  }

  VALKEY_TEST_CONTAINER="${container_prefix}-$$-${RANDOM}"
  echo "[pre-push] starting ephemeral valkey image=${image} container=${VALKEY_TEST_CONTAINER}"
  local platform
  platform="$(podman info --format '{{.Host.OS}}/{{.Host.Arch}}')"
  podman run -d --rm --name "${VALKEY_TEST_CONTAINER}" \
    --platform "${platform}" \
    --log-driver k8s-file \
    --label io.iris.observability.logs=exclude \
    -p 127.0.0.1::6379 \
    "${image}" >/dev/null

  local port_line port
  port_line="$(podman port "${VALKEY_TEST_CONTAINER}" 6379/tcp 2>/dev/null | head -n1 || true)"
  port="${port_line##*:}"
  if [[ ! "${port}" =~ ^[0-9]+$ ]]; then
    echo "[pre-push] failed to resolve mapped host port for ${VALKEY_TEST_CONTAINER}" >&2
    exit 1
  fi

  local deadline=$((SECONDS + ready_timeout))
  until podman exec "${VALKEY_TEST_CONTAINER}" valkey-cli ping 2>/dev/null | grep -x PONG >/dev/null \
    && bash -c 'exec 3<>"/dev/tcp/127.0.0.1/${1}"' _ "${port}" 2>/dev/null; do
    if (( SECONDS >= deadline )); then
      echo "[pre-push] valkey not ready after ${ready_timeout}s" >&2
      podman logs --tail 30 "${VALKEY_TEST_CONTAINER}" >&2 2>&1 || true
      exit 1
    fi
    sleep 0.2
  done

  local owner_token set_reply
  owner_token="$(openssl rand -hex 16)"
  [[ "${owner_token}" =~ ^[0-9a-f]{32}$ ]] || {
    echo "[pre-push] failed to generate bounded hexadecimal valkey ownership token" >&2
    exit 1
  }
  set_reply="$(printf '%s' "${owner_token}" \
    | podman exec -i "${VALKEY_TEST_CONTAINER}" valkey-cli -x SET "${VALKEY_TEST_OWNER_SENTINEL_KEY}")"
  if [[ "${set_reply}" != "OK" ]]; then
    echo "[pre-push] failed to write ephemeral valkey ownership sentinel" >&2
    exit 1
  fi

  export TEST_VALKEY_OWNER_TOKEN="${owner_token}"
  export TEST_VALKEY_ADDR="127.0.0.1:${port}"
  echo "[pre-push] valkey ready; TEST_VALKEY_ADDR=${TEST_VALKEY_ADDR}"
}
