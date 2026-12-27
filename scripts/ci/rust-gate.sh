#!/usr/bin/env bash
set -euo pipefail
unset CDPATH

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "${ROOT_DIR}"

usage() {
  echo "usage: $0 [--audit]" >&2
  exit 2
}

if (( $# )); then
  [[ $# == 1 && $1 == --audit ]] || usage
  echo "[rust] cargo audit"
  cargo audit -D warnings
  echo "[rust] cargo deny"
  cargo deny --locked check -D warnings
  exit
fi

echo "[rust] cargo fmt --check"
cargo fmt --all -- --check

if [[ "${RUST_GATE_PACKAGES:-all}" == all ]]; then
  selection=(--workspace)
  mapfile -t packages < <(cargo metadata --locked --no-deps --format-version 1 | jq -er '.packages[].name')
  wait "$!"
else
  read -r -a packages <<< "${RUST_GATE_PACKAGES//$'\n'/ }"
  (( ${#packages[@]} )) || usage
  selection=("${packages[@]/#/--package=}")
fi

test_args=()
for pkg in "${packages[@]}"; do
  case "$pkg" in
    chatbot-platform) test_args+=(--features "chatbot-platform/iris,chatbot-platform/sqlite") ;;
    chatbot-observability) test_args+=(--features "chatbot-observability/reports") ;;
  esac
  cargo clippy --locked --all-targets -p "$pkg" -- -D warnings
done
cargo clippy --locked --all-targets "${selection[@]}" --all-features -- -D warnings

if [[ "${packages[*]}" != chatbot-tools ]]; then
  source scripts/ci/lib/ephemeral-valkey.sh
  trap ephemeral_valkey_trap_exit EXIT
  trap ephemeral_valkey_trap_int INT
  trap ephemeral_valkey_trap_term TERM
  start_ephemeral_valkey "${VALKEY_TEST_IMAGE:-}" "chatbotrs-rusttest" "${VALKEY_TEST_READY_TIMEOUT:-60}"
fi
cargo test --locked "${selection[@]}" "${test_args[@]}"
