# Deploy Assets

## Image

- `docker/Dockerfile`: 운영 target `bot`은 Docker build context의 Rust workspace를 `cargo auditable build --locked --release`로 빌드해 `/app/chat-bot`과 `/app/healthcheck`를 담습니다. 공용 crate는 `Cargo.lock`이 고정한 git revision으로만 받습니다. 빌드는 `$BUILDPLATFORM`에서 `linux/arm64`·`linux/amd64`로 교차 컴파일하며, C 부분(bundled SQLite, aws-lc-sys, 공용 crate가 아직 쓰는 ring)용 교차 gcc는 base image가 기록한 Debian snapshot에서 설치합니다(`docker/cross-toolchain.sh`). base image는 모두 digest로 고정하고, `rust-toolchain.toml`의 채널이 빌드 image의 rustc와 다르면 빌드가 실패합니다. 실행 image는 `gcr.io/distroless/cc-debian13`(glibc, libgcc)이며 uid/gid 1000으로 돌고, `TZ=Asia/Seoul`은 봇이 고정 오프셋으로 해석하므로 tzdata를 요구하지 않습니다.
- 각 바이너리에는 cargo-auditable 의존성 목록(`.dep-v0`)과 빌드에 쓴 `Cargo.lock`의 SHA-256(`.chatbotrs.cargo-lock`)이 들어 있습니다. helper는 후보 이미지를 바인딩한 직후, 호스트를 바꾸기 전에 멈춘 probe 컨테이너에서 두 바이너리를 꺼내 `scripts/lib/chatbotrs-binary-provenance.py`로 checkout의 `Cargo.lock`과 대조합니다. 목록에 `Cargo.lock`에 없는 이름·버전·출처 종류가 있거나 digest가 다르면 거절합니다. 빌드 context는 `docker/Dockerfile.dockerignore`가 정합니다.

## Quadlet

- `quadlet/chat-bot-rs/`: rootful Podman Quadlet units installed to `/etc/containers/systemd/chat-bot-rs/` by `scripts/chatbotrs-redeploy.sh` only: `chatbotrs-bot.container`, `chatbotrs-bot-preflight.container` and `chatbotrs.network`. The bot starts at boot and uses `HealthOnFailure=stop`; the preflight one-shot runs only from the helper. The install replaces the whole directory, so units that a release no longer ships disappear from the installed set.
- `chatbotrs-runtime.conf` is the shared drop-in (symlinked per unit, dereferenced on install) so that the preflight runs with exactly the bot configuration.
- The bot keeps its state in `/var/lib/chat-bot-rs/state`, outside every release checkout, created by the helper as `0700` and owned by the runtime UID/GID. On SELinux hosts the stack host-security profile must label it `container_file_t` (`deploy/rhel-host-security/hololive-seoul.conf` `CONTAINER_RW_PATHS`) before the first `--fresh-install`; otherwise the bot cannot write it. `chatbotrs-runtime.conf` mounts it at `/app/state` with `idmap` and sets `STATE_DB_PATH=/app/state/chatbotrs-state.db`, so the bot and every runtime one-shot see the same file.
- The bot joins only `chatbotrs.network` (`chat-bot-rs_default`, `172.24.0.0/16`, interface `pm-cbrs`).
- Every read-only unit sets `ReadOnlyTmpfs=false`; the only writable paths are the explicit `Tmpfs=` mounts (`noexec,nosuid,nodev`) and bind mounts.

## Valkey

ChatBotRs는 자체 Valkey를 띄우지 않습니다. 후보 앱 입력은 `VALKEY_URL=rediss://100.100.1.8:16380/0`, `VALKEY_USERNAME=chatbotrs-cache`, `VALKEY_PASSWORD_FILE=/run/chatbotrs/secrets/valkey-cache-password`, `VALKEY_TLS_CA_FILE=/run/chatbotrs/certs/iris-ca.pem`입니다. 새 principal은 도움말·큐 포화 안내에만 접근합니다. 구 `chatbotrs` 자격을 재사용하지 않습니다. Sentinel 입력, 다른 호스트·DB 번호, 평문 연결은 허용하지 않습니다. 직접 연결 전환 자체로는 복제·AOF·데이터를 해제하지 않습니다.

### SQLite 상태 DB

bot은 SQLite 상태 DB(`/var/lib/chat-bot-rs/state/chatbotrs-state.db`, 컨테이너 `/app/state/chatbotrs-state.db`)의 origin 영수증이 `fresh` 또는 `imported`일 때만 기동합니다. `imported`는 PostgreSQL에서 한 번 이관한 운영 상태의 영수증입니다. PostgreSQL은 퇴역했으며 bot과 helper 모두 연결하지 않습니다.

1. **일반 재배포**는 상태 DB 파일이 있어야 합니다. 파일이 없으면 helper는 writer를 멈추기 전에 거절하고 기존 writer를 그대로 둡니다. origin 영수증은 bot이 기동할 때 검사합니다.
2. **새 호스트**는 `--fresh-install`을 사용합니다. 상태 DB 파일이 이미 있으면 writer를 멈추기 전에 거절합니다. helper는 writer를 정지한 뒤 후보 이미지의 `/app/chat-bot --fresh-install`을 bot과 같은 runtime 자격·마운트·MCS level로 한 번 실행해 빈 상태 DB에 `fresh` 영수증을 기록합니다. 기존 설치·빈 Valkey·미해결 시도의 재시작은 신규 초기화 근거가 아닙니다.
3. 초기화 전에 helper는 `/var/lib/chat-bot-rs/fresh-install.pending`에 후보 이미지 ID와 초기화 선택(`fresh`)을 기록합니다. 초기화가 실패하거나 결과를 확인하지 못하면 이 파일을 남기고 writer를 기동하지 않습니다. 이 파일이 있으면 helper는 실행을 거절합니다. 상태 DB의 `chatbot_state_origin`과 writer 차단 상태를 독립 확인한 뒤 운영자가 정리합니다.

운영자는 `sudo` 전에 후보 checkout의 게시 출처를 확인합니다. 후보는 신뢰할 수 있는 위치에 준비한 root 소유·타 사용자 쓰기 불가의 독립 clone이며, 외부 worktree·object alternates·config include 없이 공식 annotated tag의 detached HEAD여야 합니다. 기존 서비스 사용자 소유 checkout의 `.git`을 후보에 복사하거나 그 위치에서 root로 Git·hook·filter·스크립트를 실행하지 않습니다.

`quadlet.env`가 없으면 helper는 systemd 조회 성공과 bot 컨테이너 부재를 먼저 확인합니다. 기존 unit이나 컨테이너가 남았거나 조회 결과가 불명이면 첫 설치로 판단하지 않습니다. 최초 mask 직전에는 보호된 `.fresh-install.pending`에 후보 이미지 ID를 기록하고 상태 파일 게시 후 제거합니다. 그 사이 중단된 설치는 같은 후보의 기록과 컨테이너 부재를 재확인한 경우에만 재개하므로, 기존 설치의 상태 유실을 신규 설치로 바꾸지 않습니다.

The production metrics listener binds inside the container and requires a bearer token of at least 32 bytes. By default, the redeploy helper renders `CHATBOTRS_METRICS_AUTH_TOKEN_FILE=/run/chatbotrs/certs/metrics-auth-token` into the bot env; health and readiness endpoints remain on their existing listeners and do not use this token.

The bot requires `/run/chatbotrs/worker-profile/stack-worker-profile.json`. The runtime drop-in binds only the dedicated host directory `/etc/stack-secrets/chatbotrs/worker-profile`, read-only; podman refuses to create the container when the source is missing. Atomic replacement of the file is visible through this directory mount; the running process still loads it only at startup. The redeploy script validates the exact candidate image/profile before stopping the bot. Credentials retain their separate certs/secrets/vertex mounts; the bot never receives the migrator directory or the whole secret root.

AI 설정은 [직접 API 일괄 전환](../README.md#직접-api-설정-일괄-전환) 계약을 따릅니다. `CLIPROXY_*`와 `CHAT_PROVIDER=cliproxy`를 새 바이너리와 함께 사용할 수 없으며 자동 변환·호환 경로는 없습니다. OpenAI 답변 또는 활성 draw에는 `OPENAI_API_KEY[_FILE]`, DeepSeek 답변에는 별도의 `DEEPSEEK_API_KEY[_FILE]`가 필요합니다. native-only·draw 비활성은 이 두 키를 요구하지 않습니다.

재배포 preflight는 검증된 immutable 후보 이미지의 `/app/chat-bot --check-ai-providers`를 기존 bot 중지·인프라 변경 전에 실행합니다. bot unit과 같은 순서의 env(`bot.env` → 이번 배포의 후보 `bot-interpolated.env.candidate` → 고정 `Environment=` 순으로 우선. bot의 `bot-interpolated.env`는 writer 정지 뒤 교체)와 컨테이너의 secret mount를 봇 설정 로더로 읽으며, canonical worker profile의 draw 활성 상태에 따라 필요한 공급자의 공식 HTTPS models endpoint만 인증 검사합니다. `CHAT_PROVIDER=vertex`이면 `GOOGLE_APPLICATION_CREDENTIALS`의 자격 증명 파일을 bot 시작과 같은 파서로 읽어, 지원하지 않는 형식이나 누락을 writer 정지 전에 거부합니다(네트워크 호출 없음). 호스트에서 소스를 컴파일하거나 crate를 내려받지 않으므로 `--no-build`는 이미지 내부 바이너리로 검증합니다. 바이너리 provenance 검사에는 호스트의 `python3`(표준 라이브러리만 사용)가 필요합니다.

공급자별 요청 제한은 전체 5초, 연결·TLS handshake 각각 2초이며 재시도나 redirect는 허용하지 않습니다. 인증 실패 시 응답 본문·키를 출력하지 않고 배포를 중단합니다. 이 검사는 생성·편집 모델의 가용성과 비용을 검증하지 않습니다. 운영 키·모델·환경변수 전환과 배포는 별도 승인 대상입니다.

2026-10-23 09:58 KST에 kt032를 `f07ca6c7d54e20f90084aca9548f01acfcdadd9b`의 `release-f07ca6c7d54e-r1` 이미지로 전환했습니다. 기존 eMudhra CA 차단 bundle·실행 설정을 보존한 amd64 후보를 kapu에서 빌드·검증하고 전송했으며 원격 빌드는 없었습니다. 승인된 `common.env`·`bot.env` 이관 후 후보의 공식 OpenAI models 인증, H3 health/readiness, 인증된 `/ready/runtime`, metrics의 무인증 401·인증 200, 기존 worker profile hash 일치를 확인했습니다. 실행 환경의 `CLIPROXY_*`는 0개이며 일반 답변의 Vertex 모델과 그림 모델·timeout·프로필은 바꾸지 않았습니다. PostgreSQL·Valkey는 기존 보안 이미지를 유지했고 재생성되지 않았습니다. 유료 생성·메시지 발송 스모크는 하지 않았습니다.

당시 공유 infra 설정의 immutable ID를 유지하기 위해 배포 호출에는 정본 `POSTGRES_IMAGE=iris-stack-postgres:18.6-gosu-abfbf36aa6e8db5967697d0a8bca82d3c2c9c2b8`를 명시했습니다. 이 태그가 실행 중인 보안 이미지와 같은 ID임을 먼저 확인했고, helper의 provenance·전환 검사가 이를 다시 검증했습니다. `ALLOW_PG_IMAGE_SWAP`은 사용하지 않았습니다.

첫 직접 API 전환 당시의 직전 복구 이미지는 CA 차단을 포함한 `release-c25aee241d97-r2`였습니다. 아래 후속 배포 후 현재·직전 두 release만 남기는 보존 정책에 따라 해당 태그를 양 호스트에서 제거했습니다. 더 오래된 proxy 기반 바이너리를 복구하려면 검증된 이미지 재준비, 전용 proxy의 명시적 재활성화, 구형 AI 설정 이름·키 파일 참조 복원을 함께 승인받아야 합니다. 비밀값 없는 이전 설정 자료는 kapu의 `/home/kapu/work/releases/chatbotgo-direct-ai-f07ca6c7d54e/rollback-ai-settings.json`에 보존했습니다. 이미지나 구 설정만 되돌려서는 복구되지 않습니다.

### 전용 CLIProxy 퇴역 — 2026-10-23

제공된 `local://dedicated-proxy-retirement-results.json`과 `local://proxy-retirement-consumer-health.json`의 완료 기록에 따르면 kapu·kt032 양쪽의 `cliproxy-chatbotgo-compose.service`는 disabled·inactive(dead)이며, 전용 컨테이너와 8788 listener는 각각 0개입니다. 전용 bind 데이터·설정·이미지·launcher는 복구용으로 보존했습니다. kapu의 공유 8787과 공개 API는 그대로 유지하며, 다른 봇 컨테이너는 재생성하지 않았습니다. 제공된 후속 상태 기록은 ChatBotGo·TwentyQ의 healthy 및 health/readiness 성공, Hololive 내부 readiness 성공, 공유 공개 API health `ok`를 보고합니다.

2026-10-23 13:29 KST에 후속 정리 revision `a4efff5edf9cffe9722a9a04a2b36f9d1f3c7a75`를 kt032에 배포했습니다. 영상 full-static 초안은 폐기했고 기존 정책을 유지하며 실패 안내 문구·grounding 테스트 fixture만 독립적으로 반영했습니다. kapu의 전체 게시 게이트(PostgreSQL 통합·generation 포함 race·lint·NilAway·취약점 검사)와 실제 메시지 로더 스모크를 통과한 소스로 이미지를 만들었습니다. 기존 CA bundle·런타임 설정·source layer 보존과 이미지 안 메시지 파일 일치를 확인한 뒤 원격 no-build helper로 적용했습니다.

배포 후 실제 H3 health/readiness, 무인증 `/ready/runtime`의 401과 관리자 인증 성공, 배포된 메시지 로더, metrics의 무인증 401·인증 200, loaded/source worker profile hash 일치를 확인했습니다. 기존 모델·timeout·프로필과 CA 차단을 유지했으며 PostgreSQL·Valkey는 재생성하지 않았습니다. 기동 이후 새 오류는 관측되지 않았고 유료 생성·메시지 발송은 하지 않았습니다.

현재 `release-a4efff5edf9c-r1`과 직전 `release-f07ca6c7d54e-r1`을 양 호스트에 보존합니다. 즉시 롤백은 `f07ca6c7d54e` checkout·이미지와 현재 직접 API 설정을 사용하므로 전용 proxy 재기동이 필요하지 않습니다. 운영 코드나 실패 경로의 신규 fallback은 없습니다.

Use repository scripts for operational restarts:

```bash
sudo ./scripts/chatbotrs-redeploy.sh
```

For read-only status, use the unit and container names:

```bash
systemctl status chatbotrs-bot.service
sudo podman ps --filter name=chatbotrs
```

## Prepared cache policy (not deployed)

These source changes do **not** authorize production sync, recreation or policy activation. Keep the previous image, Quadlet units and compatible profile as one rollback unit.

### Writer stop and rollback

- writer 정지 뒤 실패하면 자동 rollback·재시도를 하지 않습니다. bot unmask·기동·최종 health/image 검증 실패에도 writer를 다시 mask·정지합니다. Podman 조회 오류는 컨테이너 부재로 취급하지 않으며, mask·정지를 확인하지 못하면 원래 실패 코드를 유지하고 `writer hold is unconfirmed`를 보고합니다. 이때 실제 unit·container 상태를 확인하기 전에는 복구를 진행하지 마십시오. 직전 unit·state/image·보간 env는 `.rollback`으로 보존합니다. writer를 정지한 배포는 활성화를 마칠 때까지 `/var/lib/chat-bot-rs/.activation.pending`을 남기고, 이 표식이 있는 재시도만 기존 `.rollback`을 유지합니다. 운영자가 미리 mask한 경우처럼 표식이 없으면 지금 설치된 세대가 새 `.rollback`이 됩니다. 외부 worker profile, 인증서와 비밀은 승인된 운영 복구점으로 별도 보존해야 합니다. 호환 image/profile을 함께 되돌리는 운영 결정 없이 구 bot만 재시작하면 안 됩니다. 검증 완료 뒤의 로그 추적 중단은 writer를 정지하지 않습니다.
- PostgreSQL을 쓰던 설치에서 넘어오면 Quadlet 디렉터리 교체로 `chatbotrs-postgres`·migration unit이 설치 목록에서 빠집니다. helper는 이미 실행 중인 `chatbotrs-postgres.service`를 멈추지 않고, 메타 저장소 `install.sh`가 소유한 `/etc/containers/systemd/<unit>.container.d/50-mcs-level.conf`도 지우지 않습니다. 서비스 정지·볼륨 삭제·MCS drop-in 정리는 운영 퇴역 절차가 맡습니다. 볼륨을 지운 뒤에는 PostgreSQL을 쓰던 이전 릴리스로 되돌릴 수 없습니다.

### Worker-profile path migration (W-17)

Before using this unit layout, the secrets owner must prepare the following approved move, not copy credentials into a new tree:

- Master: `/home/kapu/work/stack-secrets/hosts/hololive-seoul/chatbotrs/stack-worker-profile.json` → `chatbotrs/worker-profile/stack-worker-profile.json` under the same host master.
- Host: `/etc/stack-secrets/chatbotrs/worker-profile/stack-worker-profile.json`; container: `/run/chatbotrs/worker-profile/stack-worker-profile.json`.
- In `/home/kapu/work/stack-secrets/hosts/hololive-seoul/manifest`, replace the old file row with the new relative file path and add the `chatbotrs/worker-profile` directory row. Prepared metadata is directory `0750 root:chatbotrs-runtime`, file `0640 root:chatbotrs-runtime`; encode the verified numeric runtime group GID in the manifest's `<mode> <uid> <gid> <relative-path>` format. Do not guess a GID or change existing credential rows. The wrapper already resolves this runtime group.
- This directory contains only the profile, not env files, credentials, symlinks to credentials, or private keys. Preserve the directory inode when atomically replacing its profile file. Separately approve master/manifest edits and scoped sync; none were performed here.
- Validate the selected image with the new path and a compatible profile, and rehearse atomic file replacement in a disposable bind mount. Rollback must select the prior compatible image/profile/layout together; an old image alone is insufficient. Remove the obsolete source/manifest path only as part of the approved paired cutover.

### Valkey 메모리 정책과 과거 HA 관측

아래는 구 상태 그룹의 측정과 HA 시험 기록입니다. 현재 전환의 수용 조건은 위의 chat-bot-rs 전용 primary 확인·상태 승계·영수증 확인입니다. 측정 기록만으로 AOF를 끄거나 복구 볼륨을 폐기할 수 없습니다.

Before rollout, retain dated evidence covering representative peaks and TTL/retry cycles: used_memory/peak/dataset/overhead, used_memory_rss and fragmentation, client/output buffers, key count and expiration rates, evicted_keys, rejected/OOM commands, container memory peak/OOM/restarts, workload/concurrency and collection coverage. Demonstrate that these fit both caps with a reviewed reserve; do not blindly raise either cap. Prove existing-stack alert coverage for memory-to-maxmemory **and** container/RSS headroom, absent/stale exporter data and OOM/write errors, with owner, labels, thresholds, pending duration, delivery route and a delivered test alert recorded. Alert deployment/coverage evidence is a rollout prerequisite, not claimed by this repository.

**Activation blocked — 2026-10-18 supplied parent inspection:** Prometheus queries for `redis_memory_used_bytes`, max-memory and RSS metrics, and the 30-day `evicted_keys` window returned empty vectors. A bounded existing-rule search found `HostOOMKilled` but no Redis/Valkey memory/noeviction alert owner. Empty vectors do not prove low memory usage or zero eviction; a host OOM alert does not prove advance warning or write-failure coverage. Establish actual target coverage and the memory/alert evidence above before activation. This evidence was supplied by the coordinating inspection; no production probe was run by this source change.

Local preparation now includes the bounded in-process numeric sampler and existing-stack Prometheus/Grafana rules. A real 4MiB Valkey smoke verified OOM write rejection without losing the existing coordination lease, RESP3 INFO handling, HTTP metric omission on a 2s query timeout, recovery, and sampler-before-client shutdown. The 17 source and generated-query PromQL timelines cover thresholds, initial positive counters, resets, observation outages and recovery; generated healthy samples are explicit zeroes. This is not production peak/RSS headroom evidence, a live Grafana evaluation, or a delivered alert. Those activation prerequisites remain.

한도에서는 조정 상태를 퇴거시키지 않고 새 쓰기가 실패할 수 있습니다. 격리 native Valkey에서 OOM과 기존 marker 보존, AOF rewrite 오류·공간 부족 쓰기 오류의 `1 0` 관측, 공간 회복 후 같은 프로세스의 `1 1`·쓰기 재개를 확인했습니다. HA fixture는 replica 부족의 `NOREPLICAS`, 실제 failover·알림 유실 후 재조회, AOF cold start의 값·TTL·역할 보존을 검증했습니다. 운영 peak/알림 전달 수용은 별개이며 PING만으로 쓰기 가능성을 판정하지 않습니다. eviction fallback이나 결과 불명 쓰기의 재시도는 추가하지 않습니다.

### Historical pricing and index retirement (D-24)

Analytics SQL bounds each model's price at the next `since` (inclusive start, exclusive end); the estimator (`chatbot/src/platform/analytics/aggregate.rs`) sorts the price table once per aggregation and selects the latest effective price without sorting/copying it per observation. Persisted cost/version remain immutable; only eligible unpriced historical rows are estimated. Tests cover version boundaries, reversed price order, other models, unchanged saved receipts, overflow/search-partial cases and equal observation counts across summary/series/groups.
