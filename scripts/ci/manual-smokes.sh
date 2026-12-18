#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(cd "${SCRIPT_DIR}/../.." && pwd)"
cd "${ROOT_DIR}"

usage() {
  cat <<'EOF'
usage: bash scripts/ci/manual-smokes.sh <claude-live|openai-live|vertex-live|gemini-live|gemini-image-live|vertex-image-live>

  Billed provider smokes (stream, count, required search, image, memoryv2; Google adds YouTube video, a 20-minute agentic video and a one-minute clip of it):
  claude-live        ANTHROPIC_API_KEY[_FILE], ANTHROPIC_WORKSPACE_ID, CHAT_MODEL.
  openai-live        OPENAI_API_KEY[_FILE], CHAT_MODEL (official OpenAI API only).
  vertex-live        GOOGLE_APPLICATION_CREDENTIALS, GOOGLE_CLOUD_PROJECT, CHAT_MODEL.
  gemini-live        GEMINI_API_KEY[_FILE], CHAT_MODEL.
  gemini-image-live  GEMINI_API_KEY[_FILE], optional IMAGE_GENERATION_MODEL (default gemini-nano-banana-3).
  vertex-image-live  GOOGLE_APPLICATION_CREDENTIALS, GOOGLE_CLOUD_PROJECT, optional IMAGE_GENERATION_MODEL.
EOF
}

live_smoke() {
  local gate="$1" name="$2"
  export "${gate}=true"
  exec cargo test --locked -p chat-bot --lib "${name}" -- --ignored --exact --nocapture
}

if (( $# != 1 )); then
  usage >&2
  exit 2
fi

case "$1" in
  claude-live) live_smoke RUN_CLAUDE_LIVE_SMOKE tests::provider::claude::claude_live_smoke ;;
  openai-live) live_smoke RUN_OPENAI_LIVE_SMOKE tests::provider::openaicompat::openai_responses_live_smoke ;;
  vertex-live) live_smoke RUN_VERTEX_LIVE_SMOKE tests::provider::vertexai::vertex_live_smoke ;;
  gemini-live) live_smoke RUN_GEMINI_LIVE_SMOKE tests::provider::vertexai::gemini_api_live_smoke ;;
  gemini-image-live) live_smoke RUN_GEMINI_IMAGE_LIVE_SMOKE tests::provider::vertexai::gemini_image_live_smoke ;;
  vertex-image-live) live_smoke RUN_VERTEX_IMAGE_LIVE_SMOKE tests::provider::vertexai::vertex_image_live_smoke ;;
  -h|--help) usage ;;
  *)
    usage >&2
    exit 2
    ;;
esac
