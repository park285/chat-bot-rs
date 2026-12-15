#!/usr/bin/env bash
set -euo pipefail
unset CDPATH

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(cd "${SCRIPT_DIR}/../.." && pwd)"
cd "${ROOT_DIR}"

if (( $# )); then
  [[ $# == 1 && $1 == --audit ]] || { echo "usage: $0 [--audit]" >&2; exit 2; }
  exec bash scripts/ci/rust-gate.sh --audit
fi

unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_PREFIX

run_fmt=true
if [[ "${FULL_PRE_PUSH:-false}" != "true" && -n "${BASE_SHA:-}" && -n "${HEAD_SHA:-}" ]]; then
  base_commit="$(git rev-parse --verify --end-of-options "${BASE_SHA}^{commit}")"
  head_commit="$(git rev-parse --verify --end-of-options "${HEAD_SHA}^{commit}")"
  checkout_commit="$(git rev-parse --verify --end-of-options 'HEAD^{commit}')"
  if [[ "$head_commit" != "$checkout_commit" ]]; then
    echo '[pre-push] HEAD_SHA must resolve to the checkout HEAD' >&2
    exit 1
  fi
  checkout_status="$(git status --porcelain --untracked-files=normal)"
  if [[ -z "$checkout_status" ]]; then
    declare -A checks=()
    source scripts/ci/changed-checks.sh
    select_chatbot_checks "$base_commit" "$head_commit"
    if [[ "${checks[metadata]}" == true ]]; then
      echo "[pre-push] documentation/version-only change; skipping gate"
      exit 0
    fi
    run_fmt="${checks[fmt]}"
  fi
fi

echo "[pre-push] stack lint rules and comment ban (ast-grep, SQL, TLA+, Lean)"
bash scripts/ci/verify-tools.sh scan

if [[ "${FULL_PRE_PUSH:-false}" != "true" ]]; then
  if [[ "$run_fmt" == true ]]; then
    echo "[pre-push] cargo fmt --check"
    cargo fmt --all -- --check
  fi
  echo "[pre-push] fast local checks passed; GitHub Actions ci.yml (fast-gate) owns full rust/SQL/formal verification (set FULL_PRE_PUSH=true to run locally)"
  exit 0
fi

if [[ -n "${TEST_VALKEY_ADDR:-}" ]]; then
  echo "[pre-push] inherited TEST_VALKEY_ADDR rejected; the Rust gate provisions its own disposable Valkey" >&2
  exit 1
fi

echo "[pre-push] formal verification (TLC, Lean)"
bash scripts/ci/verify-tools.sh formal --require tla/DrawQuota --require tla/WebhookInbox --require tla/WebhookInboxRecovery --require tla/EmoticonReceipt --require tla/ReplyOwnership
echo "[pre-push] SQL contract check"
cargo run -q -p chatbot-tools --locked -- check-sql
RUST_GATE_PACKAGES=all bash scripts/ci/rust-gate.sh
bash scripts/ci/rust-gate.sh --audit

echo "[pre-push] chatbotrs full gate passed"
