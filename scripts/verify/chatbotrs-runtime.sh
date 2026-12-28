#!/usr/bin/env bash
set -euo pipefail

usage() {
  cat <<'USAGE'
Usage: scripts/verify/chatbotrs-runtime.sh preference|cold-start|iris-failure
       scripts/verify/chatbotrs-runtime.sh message 'CHAT COMMAND' 'EXPECTED REPLY SUBSTRING'
       scripts/verify/chatbotrs-runtime.sh scenario < synthetic-events.jsonl
       scripts/verify/chatbotrs-runtime.sh api GET|POST /local-route 'BODY' STATUS 'EXPECTED SUBSTRING'
       scripts/verify/chatbotrs-runtime.sh --help

Every mode starts a new SQLite state DB. cold-start pins a real conversation, replaces the
writer and its Valkey with an empty authenticated instance, and resends an event.
Build the bot, launch an owned Valkey and a sandbox container on an internal bridge,
check admin status, drive a signed H3 webhook, compare reply and inbox read-back,
remove the containers and print the private evidence directory. preference also
checks that thread replies were disabled for user 42, not merely acknowledged.
message uses one DirectChat message from 42 in room 81, without attachments.
scenario takes one JSON object per line: {"event":{"text":"!내아이디"},"expect":"42"}.
Event fields override the synthetic DirectChat defaults (messageId is assigned).
Use "expect":null to require silence up to completion of this inbox item.
No dotenv, production services or published host ports. Fixed OpenAI response;
Iris serves readiness, epoch, empty history/stats and reply acceptance. Requires local gate
images, Podman, openssl and jq. The bot and chatbot-tools are built as static musl binaries in a
pinned Rust Alpine image. Podman volumes retain the Cargo registry, target cache and a
Rust toolchain for each architecture and rust-toolchain.toml revision.
USAGE
}

case ${1:-} in
  --help|-h) usage; exit 0 ;;
  cold-start|iris-failure) [[ $# == 1 ]] || { usage >&2; exit 2; } ;;
  preference) [[ $# == 1 ]] || { usage >&2; exit 2; }; text='!질문 쓰레드 끄기'; expected='질문 답장을 이제 채팅방 루트로 보냅니다.' ;;
  message) [[ $# == 3 && -n $2 && -n $3 ]] || { usage >&2; exit 2; }; text=$2; expected=$3 ;;
  scenario) [[ $# == 1 ]] || { usage >&2; exit 2; } ;;
  api) [[ $# == 6 && ( $2 == GET || $2 == POST ) && $3 == /* && $5 =~ ^[1-5][0-9][0-9]$ && -n $6 ]] || { usage >&2; exit 2; } ;;
  *) usage >&2; exit 2 ;;
esac
mode=$1
case $(uname -m) in
  x86_64) platform=linux/amd64 ;;
  aarch64) platform=linux/arm64 ;;
  *) echo 'Unsupported local architecture' >&2; exit 1 ;;
esac
cd "$(dirname "$0")/../.."
umask 077
evidence=$(mktemp -d /tmp/c1-chatbotrs-evidence.XXXXXXXX)
work=$(mktemp -d /tmp/c1-chatbotrs-work.XXXXXXXX)
prefix="c1-chatbotrs-$(openssl rand -hex 10)"
network=''
vk_image='docker.io/valkey/valkey:9.2.2-alpine3.25@sha256:63acba13b60aa26caba528dd1db935fc635607daf043cd49f76162187059784c'
rust_image='docker.io/library/rust:1.100.1-alpine3.25@sha256:1906bb6dd3d6de828a5b0707f06fb35c1f1de4e79c3bceb0193df54e7caa6d32'
cleanup() {
  local rc=$? cleanup_rc=0 id kind file
  trap - EXIT INT TERM
  set +e
  for file in bot.log iris.log replies.jsonl provider.log; do
    if [[ -f $work/$file ]]; then cp "$work/$file" "$evidence/" || cleanup_rc=1; fi
  done
  for kind in vk sandbox; do
    if [[ -s $work/$kind.cid ]]; then
      id=$(cat "$work/$kind.cid")
      podman rm -f -v "$id" >>"$evidence/cleanup.log" 2>&1 || cleanup_rc=1
    fi
  done
  if [[ -n $network ]]; then podman network rm "$network" >>"$evidence/cleanup.log" 2>&1 || cleanup_rc=1; fi
  rm -rf -- "$work" || cleanup_rc=1
  printf 'drive=%d\ncleanup=%d\n' "$rc" "$cleanup_rc" >"$evidence/exit-codes.txt"
  printf '%s\n' "$evidence"
  if (( rc != 0 )); then exit "$rc"; fi
  exit "$cleanup_rc"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
exec 2> >(tee "$evidence/stderr.log" >&2)

dependency_refusal() (
  set +e
  local kind id state
  for kind do
    id=$(<"$work/$kind.cid")
    [[ $id =~ ^[0-9a-f]{64}$ ]] || continue
    state=$(timeout -k 1 3 podman inspect --format '{{.State.Status}} {{.State.ExitCode}} {{.State.OOMKilled}}' "$id" 2>/dev/null)
    [[ $state =~ ^[a-z]+[[:space:]][0-9]+[[:space:]](true|false)$ ]] || state=unknown
    printf '%s state=%s\n' "$kind" "$state"
    timeout -k 1 3 podman logs --tail 64 "$id" 2>&1 | head -c 65536 |
      awk -v kind="$kind" '
        /evdns_base_new failed/{reason["dns-init"]=1}
        /[Pp]ermission denied/{reason["permission-denied"]=1}
        /[Aa]ddress already in use|[Cc]annot bind/{reason["bind"]=1}
        /[Aa]uthentication failed|[Ll]ogin failed/{reason["authentication"]=1}
        /[Cc]ertificate verify failed|TLS handshake failed/{reason["tls"]=1}
        /[Ii]nvalid configuration|[Cc]annot load config/{reason["configuration"]=1}
        END{if (!length(reason)) print kind " log-reason=unclassified"; for (r in reason) print kind " log-reason=" r}'
    if (( PIPESTATUS[0] != 0 )); then printf '%s log-sample=incomplete\n' "$kind"; fi
  done >"$evidence/dependency-refusal.txt"
)

build_static() {
  local toolchain
  toolchain=$(sha256sum rust-toolchain.toml)
  local -a run=(podman run --rm --platform "$platform" --pull=never --security-opt label=disable -v "$PWD:/src:ro" -w /src
    -v "chatbotrs-verify-rustup-${platform#*/}-${toolchain%% *}:/rustup" -e RUSTUP_HOME=/rustup
    -v chatbotrs-verify-cargo-registry:/usr/local/cargo/registry -v chatbotrs-verify-target:/target
    -v "$work:/out" -e CARGO_TARGET_DIR=/target -e "CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-3}" "$rust_image")
  "${run[@]}" sh -ec 'rustup toolchain install --no-self-update --no-update
    cargo build --locked --release -p chat-bot --bin chat-bot -p chatbot-tools --bin chatbot-tools
    install -m 0755 /target/release/chat-bot /out/bot
    install -m 0755 /target/release/chatbot-tools /out/chatbot-tools
    rustc -vV
    sha256sum Cargo.lock' >"$evidence/build.txt" 2>"$evidence/build.log"
}
[[ -z ${CONTAINER_HOST:-}${CONTAINER_CONNECTION:-} ]] || { echo 'Local Podman is required' >&2; exit 1; }
writer_identity_files() {
  local name=$1 binary=$2
  stat -Lc '%d %i' "$work/$binary" >"$work/$name.executable"
  printf '%s\0' "/work/$binary" >"$work/$name.argv"
}
build_static
if [[ $mode == cold-start ]]; then writer_identity_files bot bot; fi
sha256sum "$work/bot" "$work/chatbot-tools" >"$evidence/binaries.sha256"
cp -R configs "$work/"
cp crates/provider/src/config/testdata/stack-worker-profile.json "$work/profile.json"
openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj /CN=c1-fixture-ca -addext 'basicConstraints=critical,CA:TRUE' -addext 'keyUsage=critical,keyCertSign,cRLSign' -keyout "$work/ca.key" -out "$work/ca.pem" >"$evidence/cert.log" 2>&1
openssl req -new -newkey rsa:2048 -nodes -subj /CN=c1-fixture -keyout "$work/key.pem" -out "$work/server.csr" >>"$evidence/cert.log" 2>&1
printf '%s\n' 'subjectAltName=IP:127.0.0.1,DNS:api.openai.com' 'basicConstraints=critical,CA:FALSE' 'keyUsage=critical,digitalSignature,keyEncipherment' 'extendedKeyUsage=serverAuth' >"$work/server.ext"
openssl x509 -req -in "$work/server.csr" -CA "$work/ca.pem" -CAkey "$work/ca.key" -CAcreateserial -days 1 -extfile "$work/server.ext" -out "$work/cert.pem" >>"$evidence/cert.log" 2>&1
admin=$(openssl rand -hex 32)
printf %s "$admin" >"$work/admin.token"
sign=$(openssl rand -hex 32)
network=$(podman network create --internal --disable-dns --driver bridge "$prefix")
network_id=$(podman network inspect --format '{{.ID}}' "$network")
[[ $network_id =~ ^[0-9a-f]{64}$ ]]
network=$network_id
podman run --platform "$platform" --pull=never --http-proxy=false -d --stop-signal=KILL --name "$prefix-sandbox" --cidfile "$work/sandbox.cid" --network "$network" --add-host api.openai.com:127.0.0.1 --dns 127.0.0.1 --dns-search . \
  -v "$work:/work:Z" --entrypoint tail "$vk_image" -f /dev/null >"$evidence/sandbox.id"
sandbox=$(cat "$work/sandbox.cid")
vk_password=$(openssl rand -hex 24)
printf %s "$vk_password" >"$work/valkey-password"
vk_user=default vk_auth=$vk_password
mkdir -m 0755 "$work/valkey-tls"
cp "$work"/{ca,cert,key}.pem "$work/valkey-tls/"
chmod 0444 "$work/valkey-tls"/{ca,cert,key}.pem
start_valkey() {
  local aof=$1
  podman run --platform "$platform" --pull=never --http-proxy=false -d --name "$prefix-vk" --cidfile "$work/vk.cid" --network "container:$sandbox" \
    -v "$work/valkey-tls:/fixture:ro,Z" "$vk_image" valkey-server --bind 127.0.0.1 --port 0 --tls-port 6379 \
    --tls-cert-file /fixture/cert.pem --tls-key-file /fixture/key.pem --tls-ca-cert-file /fixture/ca.pem \
    --tls-auth-clients no --appendonly "$aof" --save '' --requirepass "$vk_password" >>"$evidence/vk.id"
  vk=$(<"$work/vk.cid")
}
valkey_command=(valkey-cli --tls --cacert /fixture/ca.pem -h 127.0.0.1 -e --raw)
vcli() { VALKEYCLI_AUTH=$vk_auth podman exec -e VALKEYCLI_AUTH "$vk" "${valkey_command[@]}" --user "$vk_user" "$@"; }
configure_cache_acl() {
  local digest
  digest=$(sha256sum "$work/valkey-cache-password")
  vcli acl setuser chatbotrs-cache on "#${digest%% *}" '~chatbot:question-help-cards:*' '~chatbot:queue-full-notice:*' \
    +auth +hello +ping +select +role '+client|setinfo' '+client|tracking' +set +delifeq +info >/dev/null
}
start_valkey no
deadline=$((SECONDS+60))
until vcli ping | grep -x PONG >/dev/null; do
  if (( SECONDS >= deadline )); then dependency_refusal sandbox vk; echo 'Disposable dependencies not ready' >&2; exit 1; fi
  sleep 0.25
done
openssl rand -hex 24 | tr -d '\n' >"$work/valkey-cache-password"
configure_cache_acl
podman exec -d "$sandbox" sh -c 'exec /work/chatbot-tools wire iris >/work/replies.jsonl 2>/work/iris.log' >"$evidence/iris-exec.id"
podman exec -d "$sandbox" sh -c 'exec /work/chatbot-tools wire provider >/work/provider.log 2>&1' >"$evidence/provider-exec.id"
mkdir -m 0700 "$work/state"
state_db=/work/state/chatbotrs-state.db
state_sql() { podman exec "$sandbox" /work/chatbot-tools wire state-sql "$state_db" "$1"; }
bot_env=(--workdir /work -e STACK_WORKER_PROFILE_FILE=/work/profile.json -e "STATE_DB_PATH=$state_db" -e LOG_DIR=/tmp/bot-logs -e VALKEY_URL=rediss://127.0.0.1:6379/0 -e VALKEY_TLS_CA_FILE=/work/ca.pem
  -e VALKEY_USERNAME=chatbotrs-cache -e VALKEY_PASSWORD_FILE=/work/valkey-cache-password
  -e CHAT_PROVIDER=openai -e CHAT_MODEL=gpt-5.6-terra -e IMAGE_PROVIDER=openai
  -e "OPENAI_API_KEY=$(openssl rand -hex 20)" -e SSL_CERT_FILE=/work/ca.pem -e WEB_SEARCH_MODE=disabled -e IRIS_BASE_URL=https://127.0.0.1:3001
  -e IRIS_TRANSPORT=h3 -e IRIS_H3_CA_FILE=/work/ca.pem -e "IRIS_WEBHOOK_TOKEN=$sign" -e "IRIS_BOT_TOKEN=$(openssl rand -hex 32)"
  -e CHATBOTRS_H3_ADDR=127.0.0.1:31001 -e CHATBOTRS_H3_CERT_FILE=/work/cert.pem -e CHATBOTRS_H3_KEY_FILE=/work/key.pem
  -e HANGANG_API_URL=https://127.0.0.1/hangang -e IMAGE_QUOTA_DAILY=5
  -e MENTION_INBOX_RECENT_WINDOW=1ms
  -e ADMIN_ENABLED=true -e ADMIN_TOKEN_FILE=/work/admin.token -e ADMIN_USER_IDS=42 -e ADMIN_ROOM_IDS=81)
deadline=$((SECONDS+10))
until podman exec "$sandbox" awk '$2=="0100007F:01BB" && $4=="0A" {ready=1} END {exit !ready}' /proc/net/tcp; do
  if (( SECONDS >= deadline )); then echo 'TLS provider fixture did not bind' >&2; exit 1; fi
  sleep 0.1
done
podman exec "${bot_env[@]}" "$sandbox" /work/bot --check-ai-providers >"$evidence/provider-check.json" 2>"$evidence/preflight.log"
. scripts/verify/chatbotrs-cold-start.sh
step=0
post_webhook() {
  podman exec -i -e "IRIS_WEBHOOK_TOKEN=$sign" "$sandbox" /work/chatbot-tools http3-webhook-smoke -url https://127.0.0.1:31001/webhook/iris -ca /work/ca.pem <"$1"
}
drive_step() {
  local spec=$1 dir id lines deadline
  step=$((step+1))
  dir="$evidence/step-$step"
  mkdir "$dir"
  id="c1-journey-$step"
  jq -c --arg id "$id" --arg log "$((910+step))" '{route:"chatbotrs",room:"81",userId:"42",chatLogId:$log,roomType:"DirectChat",type:"1",sender:"검증"} + .event + {messageId:$id}' <<<"$spec" >"$dir/webhook.json"
  jq '.expect' <<<"$spec" >"$dir/expected.json"
  lines=$(wc -l <"$work/replies.jsonl")
  post_webhook "$dir/webhook.json" >"$dir/admission.txt" 2>&1
  grep -Fq "status=200 message_id=$id " "$dir/admission.txt"
  deadline=$((SECONDS+35))
  while :; do
    state_sql "SELECT status, attempts, payload, terminal_reason FROM iris_webhook_inbox WHERE message_id='message:$id'" >"$dir/inbox.txt"
    if grep -q '^completed|' "$dir/inbox.txt"; then break; fi
    if grep -q '^manual_review|' "$dir/inbox.txt" || (( SECONDS >= deadline )); then echo "Step $step: expected a completed inbox receipt" >&2; exit 1; fi
    sleep 0.25
  done
  while :; do
    tail -n "+$((lines+1))" "$work/replies.jsonl" >"$dir/replies.jsonl"
    if jq -es --slurpfile want "$dir/expected.json" --slurpfile event "$dir/webhook.json" '
      if $want[0]==null then length==0 else
        any(.[]; .request.room==$event[0].room and (.request.data|contains($want[0])) and .response.delivery=="queued" and .response.requestId=="c1-receipt")
      end' "$dir/replies.jsonl" >/dev/null; then break; fi
    if [[ $(<"$dir/expected.json") == null ]] || (( SECONDS >= deadline )); then echo "Step $step: unexpected Iris replies" >&2; exit 1; fi
    sleep .25
  done
}
initialize_state
start_bot() {
  podman exec -d "${bot_env[@]}" "$sandbox" sh -ec 'read -r stat </proc/$$/stat; set -- ${stat##*) }; printf "%s %s\n" "$$" "${20}" >/work/bot.process; exec /work/bot >>/work/bot.log 2>&1' >>"$evidence/bot-exec.id"
  local deadline=$((SECONDS+35))
  printf 'GET /admin/status\nX-Admin-User-Id: 42\n' >"$evidence/doctor-request.txt"
  until podman exec -e "ADMIN_TOKEN=$admin" "$sandbox" /work/chatbot-tools wire http GET /admin/status '' >"$evidence/doctor.json" 2>"$evidence/doctor.err" && grep -qx 'HTTP 200' "$evidence/doctor.err" && jq -e '.status=="ready" and .adminUserId=="42" and .adminRole=="admin" and .runtime.stackWorkerProfile.profileId=="chatbotrs-test"' "$evidence/doctor.json" >/dev/null; do
    if [[ -s $work/bot.process ]] && ! podman exec "$sandbox" sh -ec 'read -r pid ticks </work/bot.process; read -r stat </proc/$pid/stat; set -- ${stat##*) }; test "${20}" = "$ticks"' >"$evidence/bot-liveness.txt" 2>&1; then
      echo 'Bot process exited before authenticated readiness; inspect private bot.log evidence' >&2
      exit 1
    fi
    if (( SECONDS >= deadline )); then echo 'Authenticated admin/status did not become ready' >&2; exit 1; fi
    sleep 0.25
  done
}
start_bot
if [[ $mode == cold-start ]]; then
  seed_conversation
  stop_writer bot
  cp "$evidence/doctor.json" "$evidence/doctor.before-restart.json"
  replace_valkey
  start_bot
  continue_conversation
fi
printf 'network=%s\nsandbox=%s\nvalkey=%s\n' "$network" "$sandbox" "$vk" >"$evidence/identity.txt"
if [[ $mode == cold-start ]]; then exit 0; fi
if [[ $mode == iris-failure ]]; then
  : >"$work/iris-reject-replies"
  jq -cn '{route:"chatbotrs",room:"81",userId:"42",chatLogId:"991",roomType:"DirectChat",type:"1",text:"!한강",messageId:"c1-iris-failure"}' >"$evidence/failure-webhook.json"
  post_webhook "$evidence/failure-webhook.json" >"$evidence/failure-admission.txt" 2>&1
  grep -Fq 'status=200 message_id=c1-iris-failure ' "$evidence/failure-admission.txt"
  deadline=$((SECONDS+35))
  while :; do
    state_sql "SELECT status, attempts, terminal_reason FROM iris_webhook_inbox WHERE message_id='message:c1-iris-failure'" >"$evidence/failure-inbox.txt"
    if grep -qx 'manual_review|1|outcome_unknown' "$evidence/failure-inbox.txt"; then break; fi
    if grep -q '^completed|' "$evidence/failure-inbox.txt" || (( SECONDS >= deadline )); then echo 'Iris admission failure did not preserve an unknown inbox outcome' >&2; exit 1; fi
    sleep 0.25
  done
  [[ ! -s $work/replies.jsonl ]] || { echo 'Unavailable Iris unexpectedly accepted a reply' >&2; exit 1; }
  exit 0
fi
if [[ $mode == api ]]; then
  printf '%s %s\n%s\n' "$2" "$3" "$4" >"$evidence/api-request.txt"
  printf '%s\n%s\n' "$5" "$6" >"$evidence/api-expected.txt"
  podman exec -e "ADMIN_TOKEN=$admin" "$sandbox" /work/chatbot-tools wire http "$2" "$3" "$4" >"$evidence/api-response.txt" 2>"$evidence/api-status.txt"
  grep -qx "HTTP $5" "$evidence/api-status.txt"
  grep -Fq -- "$6" "$evidence/api-response.txt"
  exit 0
fi
if [[ $mode == scenario ]]; then
  jq -ces 'if length>0 and all(.[]; (.event|type)=="object" and has("expect") and (.expect==null or ((.expect|type)=="string" and (.expect|length)>0))) then .[] else error("expected event and nonempty expected reply or null") end' >"$evidence/scenario.jsonl"
else
  jq -cn --arg text "$text" --arg expected "$expected" '{event:{text:$text},expect:$expected}' >"$evidence/scenario.jsonl"
fi
while IFS= read -r spec; do drive_step "$spec"; done <"$evidence/scenario.jsonl"
if [[ $mode == preference ]]; then
  state_sql "SELECT user_id, thread_replies_enabled FROM user_preferences ORDER BY user_id" >"$evidence/preferences.txt"
  [[ $(cat "$evidence/preferences.txt") == '42|0' ]] || { echo "Expected preferences 42|0, observed $(cat "$evidence/preferences.txt")" >&2; exit 1; }
fi
