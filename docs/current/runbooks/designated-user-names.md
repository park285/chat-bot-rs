# ChatBotRs designated user names runbook

Status: active
Scope: ChatBotRs fixed display-name map (`DESIGNATED_USER_NAMES`)

## Purpose

`DESIGNATED_USER_NAMES` maps a `(Kakao room id, Kakao user id)` pair to a designated display name. ChatBotRs uses it to render the `고정닉 : [...]` line in nickname-history and member-identity responses, the `!고정닉` list, the `!고정닉 <name>` reverse search, and the designated-name source in `!닉검색`.

Designated names are **room-isolated**: the same user id can carry a different designated name per room, and a name registered in one room is never shown in another.

## Format

Each entry is `roomID/userID:name`, comma- or newline-separated. The `roomID` and `userID` are split on the first `/`.

```text
DESIGNATED_USER_NAMES=<room-id-a>/<user-id-a>:철수,<room-id-a>/<user-id-b>:영희,<room-id-b>/<user-id-a>:카푸치노
```

- `<room-id-a>/<user-id-a>:철수` — in room `<room-id-a>`, user `<user-id-a>` shows as `철수`.
- `<room-id-b>/<user-id-a>:카푸치노` — the same user id shows differently in room `<room-id-b>`.

`roomID` and `userID` are numeric Kakao ids. Configuration loading rejects any entry whose key is
not `roomID/userID` with both parts non-empty, and `NICKNAME_HISTORY_DISPLAY_LIMITS` follows the same
key rule. The error reports only entry counts or positions, never ids or names.
- An entry **without** a `/` (legacy global `userID:name`) fails startup — there is no global fallback
  and no silent drop.

## Source of Truth

- Static-secret master and manifest: `chatbotrs-ops` prepares the change and owns its
  approval boundary; the master edit, manifest read and host sync run through
  `stack-platform-ops`, the only access path to stack secrets
- Host runtime mirror: resolved and verified by the owning ops workflow
- Unit input: the `chatbotrs-bot` Quadlet unit reads the host runtime mirror (`bot.env`)
- Runtime effect: the bot container must be recreated after the rendered env changes

Do not commit real user ids or the full map value. Treat the map as user identity data even though it is not a token.

## Migration from the global format

The room-isolation change is a breaking value-format change. The static-secret value must use `roomID/userID:name`; T18 (2026-09-26) confirmed that every production `DESIGNATED_USER_NAMES` and `NICKNAME_HISTORY_DISPLAY_LIMITS` entry already has this form. **A value that still contains a flat `userID:name` entry now fails startup.** Prefix each entry with the intended room id; an entry that should apply to several rooms must be duplicated once per room id.

## Update Rules

- Route designated-name changes through the `chatbotrs-ops` skill. It owns the approval
  boundary and the current static-secret/runbook path.
- Change the static master first. Do not edit `/etc/stack-secrets` directly.
- The static-secret sync and the container recreation are separate live actions and each
  requires its own current authorization.
- Replace the whole map atomically; do not maintain a second per-entry source of truth.
- Output only presence and entry counts (`DESIGNATED_USER_NAMES=present entries=N`). Never
  print or paste the map or raw Kakao identities into logs, issues, PRs, or evidence.

## Redacted Verification

Verify with counts rather than values:

- before update: target partial match count is exactly `1`
- after static-master update: the approved manifest records the intended revision
- after approved distribution: the host mirror reports old target match count `0` and new
  designated-name match count `1`
- after recreate: container env has the same counts
- service health: `GET /health` and `GET /ready` return ok/ready
- container status: `chatbotrs-bot` is healthy

For env-only redeploys, `scripts/chatbotrs-redeploy.sh --no-build` first checks the candidate image's binaries against the checkout's `Cargo.lock` (embedded dependency list and lock digest) and refuses before any host change when they differ; that is a separate binary-sync signal, not proof that the env failed to apply. Env success requires container recreation plus the redacted env counts and health checks above.

## Operational Routing

Use `chatbotrs-ops` for the bounded designated-name workflow and `stack-platform-ops` only
when that workflow routes a separately approved static-secret distribution step. Do not use
retired provider documents, direct `docker` commands, or direct runtime endpoint probes as an
alternate procedure.
