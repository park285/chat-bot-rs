#!/usr/bin/env bash
set -euo pipefail
unset CDPATH

DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${DIR}/../.." && pwd)"
OUT_DIR="${REPO_ROOT}/.tmp/promptfoo"
export GOOGLE_CLOUD_LOCATION="${GOOGLE_CLOUD_LOCATION:-global}"
export CHAT_MODEL="${CHAT_MODEL:-gemini-4-neon}"
export VERTEX_THINKING_LEVEL="${VERTEX_THINKING_LEVEL:-low}"
export PROMPTFOO_DISABLE_TELEMETRY=1
PACKAGE=promptfoo@0.127.0
PROMPTFOO=(npx --yes "$PACKAGE")

usage() {
  echo "usage: $0 [plan] <ab|p0|quality|simulated> [--current] [--case ID] [promptfoo args...]" >&2
  echo "       $0 <redteam|view> [promptfoo args...]" >&2
  exit 2
}

plan=false
if [[ "${1:-}" == plan ]]; then
  plan=true
  shift
fi
mode="${1:-ab}"
shift || true
current=false
case_id=""
concurrency=4
filters=()
case "$mode" in
  ab) config=promptfooconfig.yaml ;;
  p0) config=promptfooconfig.yaml; current=true; filters+=(--filter-metadata priority=P0) ;;
  simulated) config=simulated-user.yaml; concurrency=2 ;;
  quality) config=quality.yaml ;;
  redteam|view) [[ "$plan" == false && -z "${PERSONA_MAX_CALLS+x}" ]] || usage ;;
  *) usage ;;
esac

read_evaluation_yaml() {
  if command -v js-yaml >/dev/null && [[ "$(js-yaml --version)" == 5.5.0 ]]; then
    js-yaml "$DIR/$config"
  else
    npx --offline --ignore-scripts --yes --package="$PACKAGE" -- js-yaml "$DIR/$config"
  fi
}

estimate() {
  read_evaluation_yaml | node "$DIR/plan.mjs" "$mode" "$current" "$case_id" "$1"
}

if [[ "$mode" != redteam && "$mode" != view ]]; then
  while (( $# )); do
    case "$1" in
      --current) current=true; shift ;;
      --case) [[ -n "${2:-}" && -z "$case_id" ]] || usage; case_id="$2"; shift 2 ;;
      *) break ;;
    esac
  done
  if [[ "$plan" == true ]]; then
    (( $# == 0 )) || usage
    estimate json
    exit 0
  fi
  if [[ "$current" == true ]]; then
    filters+=(--filter-providers '^v4\.5$')
  fi
  if [[ -v PERSONA_MAX_CALLS && ! "$PERSONA_MAX_CALLS" =~ ^[1-9][0-9]*$ ]]; then
    echo 'PERSONA_MAX_CALLS must be a positive integer' >&2
    exit 2
  fi
  if [[ -n "$case_id" || ( -v PERSONA_MAX_CALLS && $# == 0 ) ]]; then
    format=pattern
    if (( $# == 0 )); then
      format=preflight
    fi
    pattern="$(estimate "$format")"
    if [[ -n "$case_id" ]]; then
      filters+=(--filter-pattern "$pattern")
    fi
  fi
fi

if [[ "$mode" != view && -z "${GEMINI_API_KEY_FILE:-}" && -z "${GOOGLE_APPLICATION_CREDENTIALS:-}" ]]; then
  echo "error: set GEMINI_API_KEY_FILE or GOOGLE_APPLICATION_CREDENTIALS before running eval" >&2
  exit 2
fi

mkdir -p "$OUT_DIR"
case "$mode" in
  redteam)
    REDTEAM_OUT="${PROMPTFOO_OUTPUT:-${OUT_DIR}/redteam-generated.yaml}"
    if [[ "$(dirname "$REDTEAM_OUT")" != "$OUT_DIR" ]]; then
      echo "error: redteam output must stay inside ${OUT_DIR} to match relative target paths" >&2
      exit 2
    fi
    exec env CI=true "${PROMPTFOO[@]}" redteam run -c "$DIR/redteam.yaml" -o "$REDTEAM_OUT" "$@"
    ;;
  view) exec "${PROMPTFOO[@]}" view "$@" ;;
esac

output="$mode"
if [[ -n "$case_id" || ( "$current" == true && "$mode" != p0 ) ]]; then
  output="$mode-selected"
fi
args=(eval --no-cache -c "$DIR/$config" "${filters[@]}" -o "${PROMPTFOO_OUTPUT:-$OUT_DIR/$output-results.json}"
      -j "${PROMPTFOO_CONCURRENCY:-$concurrency}" "$@")
if [[ ! -v PERSONA_MAX_CALLS ]]; then
  exec "${PROMPTFOO[@]}" "${args[@]}"
fi
PERSONA_CALL_DIR="$(mktemp -d "$OUT_DIR/calls.XXXXXXXX")"
export PERSONA_CALL_DIR
finish_budget() {
  local calls=("$PERSONA_CALL_DIR"/[0-9]*)
  printf 'Persona calls reserved: %d/%s\n' "${#calls[@]}" "$PERSONA_MAX_CALLS" >&2
  rm -rf -- "$PERSONA_CALL_DIR"
}
shopt -s nullglob
trap finish_budget EXIT
"${PROMPTFOO[@]}" "${args[@]}"
