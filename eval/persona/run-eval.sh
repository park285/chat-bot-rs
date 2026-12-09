#!/usr/bin/env bash
set -euo pipefail
unset CDPATH

DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${DIR}/../.." && pwd)"
OUT_DIR="${REPO_ROOT}/.tmp/promptfoo"
mkdir -p "${OUT_DIR}"

export GOOGLE_CLOUD_LOCATION="${GOOGLE_CLOUD_LOCATION:-global}"
export CHAT_MODEL="${CHAT_MODEL:-gemini-4-neon}"
export VERTEX_THINKING_LEVEL="${VERTEX_THINKING_LEVEL:-low}"
export PROMPTFOO_DISABLE_TELEMETRY=1

MODE="${1:-ab}"
shift || true

if [[ "${MODE}" != "view" && -z "${GEMINI_API_KEY_FILE:-}" && -z "${GOOGLE_APPLICATION_CREDENTIALS:-}" ]]; then
  echo "error: set GEMINI_API_KEY_FILE or GOOGLE_APPLICATION_CREDENTIALS before running eval" >&2
  exit 2
fi

case "${MODE}" in
  ab)
    exec npx --yes promptfoo eval \
      -c "${DIR}/promptfooconfig.yaml" \
      -o "${PROMPTFOO_OUTPUT:-${OUT_DIR}/ab-results.json}" \
      -j "${PROMPTFOO_CONCURRENCY:-4}" \
      "$@"
    ;;
  p0)
    exec npx --yes promptfoo eval \
      -c "${DIR}/promptfooconfig.yaml" \
      --filter-providers "v4.3" \
      --filter-metadata priority=P0 \
      -o "${PROMPTFOO_OUTPUT:-${OUT_DIR}/p0-results.json}" \
      -j "${PROMPTFOO_CONCURRENCY:-4}" \
      "$@"
    ;;
  simulated)
    exec npx --yes promptfoo eval \
      -c "${DIR}/simulated-user.yaml" \
      -o "${PROMPTFOO_OUTPUT:-${OUT_DIR}/simulated-results.json}" \
      -j "${PROMPTFOO_CONCURRENCY:-2}" \
      "$@"
    ;;
  quality)
    exec npx --yes promptfoo eval \
      -c "${DIR}/quality.yaml" \
      -o "${PROMPTFOO_OUTPUT:-${OUT_DIR}/quality-results.json}" \
      -j "${PROMPTFOO_CONCURRENCY:-4}" \
      "$@"
    ;;
  redteam)
    REDTEAM_OUT="${PROMPTFOO_OUTPUT:-${OUT_DIR}/redteam-generated.yaml}"
    if [[ "$(dirname "${REDTEAM_OUT}")" != "${OUT_DIR}" ]]; then
      echo "error: redteam output must stay inside ${OUT_DIR} to match relative target paths" >&2
      exit 2
    fi
    exec env CI=true npx --yes promptfoo redteam run \
      -c "${DIR}/redteam.yaml" \
      -o "${REDTEAM_OUT}" \
      "$@"
    ;;
  view)
    exec npx --yes promptfoo view "$@"
    ;;
  *)
    echo "usage: $0 <ab|p0|quality|simulated|redteam|view> [promptfoo args...]" >&2
    exit 2
    ;;
esac
