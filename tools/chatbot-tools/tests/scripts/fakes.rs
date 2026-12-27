pub const SYSTEMCTL: &str = r#"#!/usr/bin/env bash
set -euo pipefail
s="$FAKE_STATE"
state() { sed -n "s/^$1=//p" "$FAKE_STATE_FILE" 2>/dev/null | tail -n 1; }
record() { printf '%s\n' "$*" >>"$s/events"; }
unit="${*: -1}"
state_db="$(dirname "$FAKE_STATE_FILE")/state/chatbotrs-state.db"
case "$1" in
  daemon-reload) record "systemctl daemon-reload" ;;
  show)
    if [[ "$unit" == chatbotrs-bot.service ]]; then
      case "$*" in
        *UnitFileState*) if [[ -e "$s/bot-masked" ]]; then echo "${FAKE_UNIT_FILE_STATE:-masked}"; else echo generated; fi; exit 0 ;;
        *ActiveState*) if [[ -e "$s/bot-active" ]]; then echo active; else echo "${FAKE_ACTIVE_STATE:-failed}"; fi; exit 0 ;;
      esac
    fi
    if [[ "$unit" == chatbotrs-bot.service && -e "$s/bot-masked" ]]; then echo masked
    elif [[ -f "$FAKE_QUADLET_DIR/${unit%.service}.container" ]]; then echo loaded
    else echo not-found; fi ;;
  mask)
    record "systemctl $* deployed=$(state CHATBOTRS_IMAGE)"
    if [[ -n "${FAKE_FAIL_ACTIVE_BOT_STOP:-}" && -e "$s/bot-active" ]]; then exit 24; fi
    touch "$s/bot-masked"
    if [[ "$2" == --now ]]; then rm -f "$s/bot-active"; fi ;;
  unmask)
    record "systemctl $*"
    rm -f "$s/bot-masked"
    if [[ -n "${FAKE_FAIL_UNMASK:-}" ]]; then exit 23; fi ;;
  start)
    case "$unit" in
      chatbotrs-bot.service)
        [[ -f "$state_db" ]] || exit 94
        if [[ -e "$s/bot-masked" ]]; then
          echo "Failed to start $unit: Unit $unit is masked." >&2
          exit 1
        fi
        printf '%s\n' "${FAKE_RUNNING_BOT_IMAGE:-$(state CHATBOTRS_IMAGE)}" >"$s/bot-image"
        touch "$s/bot-active"
        record "systemctl start $unit image=$(state CHATBOTRS_IMAGE)"
        if [[ "$unit" == "${FAKE_FAIL_UNIT:-}" ]]; then exit 23; fi ;;
      *)
        record "systemctl start $unit candidate=$(state CHATBOTRS_CANDIDATE_IMAGE) deployed=$(state CHATBOTRS_IMAGE)"
        if [[ "$unit" == chatbotrs-bot-preflight.service ]]; then
          env_dir="$(dirname "$FAKE_STATE_FILE")"
          cat "$env_dir/bot-interpolated.env" >"$s/live-env-at-preflight" 2>/dev/null || :
          cat "$env_dir/bot-interpolated.env.candidate" >"$s/candidate-env-at-preflight" 2>/dev/null || :
        fi
        if [[ "$unit" == "${FAKE_FAIL_UNIT:-}" ]]; then
          echo "Job for $unit failed because a timeout was exceeded." >&2
          exit 1
        fi ;;
    esac ;;
  *) record "systemctl unexpected $*"; exit 99 ;;
esac
"#;

pub const PODMAN: &str = r#"#!/usr/bin/env bash
set -euo pipefail
s="$FAKE_STATE"
printf 'podman %s\n' "$*" >>"$s/events"
if env | grep -Fqf "$s/canaries"; then printf 'podman environment exposed a secret\n' >>"$s/events"; fi
state_dir="$(dirname "$FAKE_STATE_FILE")"
signal_deploy_group() {
  read -r pid _ _ _ group _ <"/proc/$FAKE_DEPLOY_PID/stat"
  [[ $group == "$pid" && $pid -gt 1 ]] || exit 95
  kill -s "$FAKE_SIGNAL" -- "-$group"
}
case "$1" in
  info) printf '%s\n' "$FAKE_PLATFORM" ;;
  image)
    case "$5" in
      localhost/chat-bot-rs-bot:local|"sha256:$FAKE_BOT_ID") ;;
      *) exit 125 ;;
    esac
    case "$4" in
      '{{.Id}}') printf '%s\n' "$FAKE_BOT_ID" ;;
      '{{.Os}}/{{.Architecture}}') printf '%s\n' "$FAKE_PLATFORM" ;;
      *) exit 98 ;;
    esac ;;
  inspect)
    case "$3|$4" in
      '{{.Image}}|chatbotrs-bot') sed 's/^sha256://' "$s/bot-image" ;;
      '{{.State.Status}}|'*) printf 'running\n' ;;
      *.State.Health*'|chatbotrs-bot') printf '%s\n' "${FAKE_BOT_HEALTH:-healthy}" ;;
      *org.opencontainers.image.version*) printf '%s\n' "$VERSION" ;;
      *org.opencontainers.image.revision*) printf '%s\n' "$REVISION" ;;
      *org.opencontainers.image.created*) printf '%s\n' "$CREATED" ;;
      *) exit 97 ;;
    esac ;;
  container)
    if [[ $2 == inspect ]]; then
      [[ $3 == --format && $4 == *chatbotrs.probe* && $5 == "$(<"$s/probe-name")" ]] || exit 95
      if [[ ${FAKE_PROBE_FAILURE:-} == inspect-signal ]]; then signal_deploy_group; fi
      cat "$s/probe"
      exit 0
    fi
    case "$3" in
      chatbotrs-bot) if [[ -n "${FAKE_BOT_EXISTS_STATUS:-}" ]]; then exit "$FAKE_BOT_EXISTS_STATUS"; fi; [[ -e "$s/bot-active" ]] ;;
      *) exit 1 ;;
    esac ;;
  network)
    [[ $2 == inspect && $4 == '{{.ID}}' && $5 == chat-bot-rs_default ]]
    printf '%064d\n' 6 ;;
  run)
    if [[ $* == *"--entrypoint /app/chat-bot sha256:$FAKE_BOT_ID templates check" ]]; then
      [[ $* == *"--pull=never"* && $* == *"--network none "* && $* == *"--security-opt label=level:s0:c902,c903 "* ]] || exit 95
      [[ $* == *"--volume $state_dir/state:/app/state:ro,idmap "* && $* == *"--env STATE_DB_PATH=/app/state/chatbotrs-state.db "* ]] || exit 95
      printf 'templates-check\n' >>"$s/events"
      [[ ${FAKE_TEMPLATES_CHECK:-ok} == ok ]] || exit 94
      exit 0
    fi
    [[ $* == *"--pull=never"* && $* == *"--network $(printf '%064d' 6) "* && $* == *"--security-opt label=level:s0:c902,c903 "* ]] || exit 95
    [[ $* == *"--user $CHATBOTRS_UID:$CHATBOTRS_GID "* && $* == *"--env STATE_DB_PATH=/app/state/chatbotrs-state.db "* ]] || exit 95
    mounted=
    for arg in "$@"; do [[ $arg != *:/app/state:idmap ]] || mounted=${arg%%:*}; done
    [[ $mounted == "$state_dir/state" && -d $mounted ]] || exit 95
    [[ -e $s/bot-masked && ! -e $s/bot-active && -s $state_dir/fresh-install.pending ]] || exit 94
    if [[ $* == *"--entrypoint /app/chat-bot sha256:$FAKE_BOT_ID templates init" ]]; then
      [[ -f $mounted/chatbotrs-state.db && ! -e $mounted/templates.db ]] || exit 94
      printf 'templates-init\n' >>"$s/events"
      [[ ${FAKE_INIT_RESULT:-ok} != failed-templates ]] || exit 1
      : >"$mounted/templates.db"
      exit 0
    fi
    [[ $* == *"--entrypoint /app/chat-bot sha256:$FAKE_BOT_ID --fresh-install" ]] || exit 95
    printf 'state-init --fresh-install\n' >>"$s/events"
    case "${FAKE_INIT_RESULT:-ok}" in
      failed) exit 1 ;;
      missing-db) exit 0 ;;
      unknown) : >"$mounted/chatbotrs-state.db"; exit 125 ;;
      ok|failed-templates) : >"$mounted/chatbotrs-state.db" ;;
      writer-returned) : >"$mounted/chatbotrs-state.db"; touch "$s/bot-active" ;;
      *) exit 95 ;;
    esac ;;
  create)
    [[ $# == 7 && $2 == --pull=never && $3 == --name && $4 == chatbotrs-probe-?* ]] || exit 95
    [[ $5 == --label && $6 == chatbotrs.probe=?* && $7 == "sha256:$FAKE_BOT_ID" ]] || exit 95
    printf 'probe-created %s\n' "$7" >>"$s/events"
    printf '%s\n' "$4" >"$s/probe-name"
    printf '%064d %s\n' 7 "${6#*=}" >"$s/probe"
    case ${FAKE_PROBE_FAILURE:-} in
      foreign) printf '%064d other\n' 8 >"$s/probe"; exit 125 ;;
      create) exit 125 ;;
      group)
        signal_deploy_group
        exit 125 ;;
    esac
    printf '%064d\n' 7 ;;
  cp)
    [[ "$3" == *:* ]] || printf 'fixture binary\n' >"$3"
    [[ ${FAKE_PROBE_FAILURE:-} != extract ]] || exit 1 ;;
  rm)
    [[ $# == 3 && $2 == -f && $3 == "$(printf '%064d' 7)" ]] || exit 95
    [[ ${FAKE_PROBE_FAILURE:-} != remove ]] || exit 1
    if [[ ${FAKE_PROBE_FAILURE:-} == interrupt ]]; then
      read -r verifier <"$s/verifier-pid"
      [[ $verifier =~ ^[1-9][0-9]*$ && ! -e /proc/$verifier && ! -e $s/verifier-expired ]] || exit 95
    fi
    if [[ ${FAKE_PROBE_FAILURE:-} == remove-signal ]]; then signal_deploy_group; fi
    rm "$s/probe" ;;
  *) exit 95 ;;
esac
"#;

pub const JOURNALCTL: &str = r#"#!/usr/bin/env bash
printf 'journalctl %s\n' "$*" >>"$FAKE_STATE/events"
printf 'fixture journal\n'
"#;

pub const QUADLET: &str = r#"#!/usr/bin/env bash
set -euo pipefail
printf 'quadlet %s\n' "$*" >>"$FAKE_STATE/events"
staging="${QUADLET_UNIT_DIRS%%:*}"
[[ "$1" == -dryrun && -f "$staging/chatbotrs-bot.container" && ! -L "$staging/chatbotrs-bot.container.d/10-runtime.conf" ]] || exit 2
if [[ -n "${FAKE_QUADLET_FAIL:-}" ]]; then
  echo "quadlet: fixture rejected the staged units" >&2
  exit 1
fi
"#;

pub const ID: &str = r#"#!/bin/sh
if [ "$#" -eq 1 ] && [ "$1" = -u ]; then echo 0; exit 0; fi
exec /usr/bin/id "$@"
"#;

pub const PROVENANCE: &str = r#"#!/usr/bin/env bash
[[ $# == 5 && $1 == -I && $2 == */scripts/lib/chatbotrs-binary-provenance.py && $5 == */Cargo.lock ]] || exit 96
if [[ ${FAKE_PROBE_FAILURE:-} == interrupt ]]; then
  mkfifo "$FAKE_STATE/verifier-wait" || exit 96
  printf '%s\n' "$$" >"$FAKE_STATE/verifier-pid" || exit 96
  kill -s "$FAKE_SIGNAL" "$FAKE_DEPLOY_PID" || exit 96
  read -r -t 5 <> "$FAKE_STATE/verifier-wait"
  : >"$FAKE_STATE/verifier-expired"
  exit 96
fi
for binary in "$3" "$4"; do
  [[ -s "$binary" ]] || exit 96
  printf 'provenance %s\n' "${binary##*/}" >>"$FAKE_STATE/events"
  if [[ ${binary##*/} == "${FAKE_PROVENANCE_REJECT:-}" ]]; then
    echo "chatbotrs-binary-provenance: $binary: fixture rejected" >&2
    exit 42
  fi
done
"#;

pub const BUILD_METADATA_STUB: &str = r#"#!/usr/bin/env bash
configure_chatbotrs_build_metadata() {
  export FAKE_DEPLOY_PID=$$
  VERSION=1.2.3
  REVISION=cccccccccccccccccccccccccccccccccccccccc
  CREATED=2026-11-04T00:00:00Z
  export VERSION REVISION CREATED
}
require_matching_revision() { [[ "$2" == "$3" ]]; }
"#;
