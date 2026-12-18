# ChatBotRs

In iris-stack, read `../AGENTS.md` once from this root (`../../../AGENTS.md` in `.worktrees/<group>/<repo>`).

## Verify

- `chatbot/`, `chatbot-*/`, `configs/skills/` or root Cargo files → `RUST_GATE_PACKAGES=all bash scripts/ci/rust-gate.sh`. Layers, highest first; a crate's normal dependencies point only to lower layers, and a dev-dependency may reach any crate that does not depend on it: `chat-bot` → `chatbot-service` → `chatbot-commands` → `chatbot-draw`, `chatbot-mentioninbox` → `chatbot-emoticon`, `chatbot-media`, `chatbot-quota` → `chatbot-admin`, `chatbot-features` → `chatbot-claude`, `chatbot-inbox`, `chatbot-openaicompat`, `chatbot-session`, `chatbot-vertexai` → `chatbot-provider` → `chatbot-state`, `chatbot-valkey` → `chatbot-guard`, `chatbot-market`, `chatbot-observability` → `chatbot-platform`. Iterate with `cargo clippy -p <crate> --all-targets`. Use disposable Valkey from the gate. Never pass shared `TEST_VALKEY_ADDR`.
- Tools/deploy scripts only → select `chatbot-tools`. SQL → `cargo run -q -p chatbot-tools --locked -- check-sql`. Keep PR [fast-gate](.github/workflows/ci.yml). Full local checks → `FULL_PRE_PUSH=true bash scripts/ci/pre-push-gate.sh`.
- [Persona](eval/persona/run-eval.sh) → check Bash/JS syntax and grade synthetic replies offline. Use `plan` only if supported. Live calls need approval.
- Fail warnings. No `#[allow]`, `#[expect]`, facades, wrappers or comments except machine directives. Keep Claude additions in untracked `CLAUDE.md` importing `@AGENTS.md`.

## Code Review Rules

- Require HMAC v3 and canonical `X-Iris-Message-Id`. Commit inbox admission before 200. Return 503 on persistence failure. Preserve restart durability and room/thread order.
- [SQLite](README.md#sqlite-정본과-valkey-캐시) owns durable state and [session context](docs/current/LONG_TERM_MEMORY_RETIREMENT.md). Valkey suppresses duplicate notices. Keep one writer via `<STATE_DB_PATH>.lock`. HA needs session redesign. No long-term memory. Only thread replies and personas belong in `user_preferences`.
- Preserve admission → context → guards → generation → durable staging → Iris. Thread images use Iris grafts. Drain workers and one finalizer per async command, draw or summary before closing clients. Keep `/ready/runtime` and `chat_bot_worker_*`.

## Operations

Use `chatbotrs-ops` for runtime/config/deploy and `stack-platform-ops` for secrets. Test disposable services first. Preserve master/manifest/read-only mirror authority. Local `.env` is dev-only. Never consume `kimi.env`. Deploy only [verified Dockerfile binaries](docs/RELEASE_VERSIONING.md#릴리즈-절차).
