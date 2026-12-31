# ChatBotRs

In iris-stack, load the stack rules once if missing: `../AGENTS.md` here or `../../../AGENTS.md` in `.worktrees/<group>/<repo>`.

## Crate boundaries

Normal dependencies point to lower layers only. A dev-dependency may target a crate only if that crate does not depend on the caller. Layers, highest first:

1. `chat-bot`
2. `chatbot-service`
3. `chatbot-commands`
4. `chatbot-draw`, `chatbot-mentioninbox`
5. `chatbot-emoticon`, `chatbot-media`, `chatbot-quota`
6. `chatbot-admin`, `chatbot-features`
7. `chatbot-claude`, `chatbot-inbox`, `chatbot-openaicompat`, `chatbot-session`, `chatbot-vertexai`
8. `chatbot-provider`
9. `chatbot-analytics-store`, `chatbot-state`, `chatbot-valkey`
10. `chatbot-guard`, `chatbot-market`, `chatbot-observability`
11. `chatbot-platform`

## Verify

- For `chatbot/`, `crates/*/`, `configs/skills/` or root Cargo files, run `RUST_GATE_PACKAGES=all bash scripts/ci/rust-gate.sh`. For tools or deploy scripts alone, set `RUST_GATE_PACKAGES=chatbot-tools`. Leave `TEST_VALKEY_ADDR` unset so the gate owns disposable Valkey.
- For one crate, iterate with `cargo clippy -p <crate> --all-targets`. For SQL, run `cargo run -q -p chatbot-tools --locked -- check-sql`. Preserve the PR [fast-gate](.github/workflows/ci.yml). Full local checks: `FULL_PRE_PUSH=true bash scripts/ci/pre-push-gate.sh`.
- Treat warnings as failures. Fix them at the source without `#[allow]` or `#[expect]`. Keep dependencies direct, without facades or wrappers. Reserve comments for machine directives. Keep Claude additions in untracked `CLAUDE.md` importing `@AGENTS.md`.

## Persona evaluation

- Let's check Bash and JS syntax and grade synthetic replies offline with networking disabled. `bash eval/persona/run-eval.sh plan ab` previews [evaluation](eval/persona/run-eval.sh) calls only.
- Live generation, judging and external services require approval for the cases and call cap. Reuse that approval within scope. If authentication is missing, request only the missing setup and keep credential values private.

## Code Review Rules

- Require HMAC v3 and canonical `X-Iris-Message-Id`. Commit inbox admission before HTTP 200. Return 503 on persistence failure. Preserve restart durability and [execution partition order](docs/current/architecture/execution-partitions.md). Within a room/thread, serialize identified requests by user and lane. Requests without an identity share a separate partition across lanes.
- When a change adds a condition that refuses input, show by test which previously answered inputs it now blocks. Start those tests from the received webhook, with thread and reply cases taken from `thread_reference_vectors.json`.
- [SQLite](README.md#sqlite-정본과-valkey-캐시) owns durable state and [session context](docs/current/LONG_TERM_MEMORY_RETIREMENT.md). Valkey suppresses duplicate notices. Enforce one writer via `<STATE_DB_PATH>.lock`. HA requires session redesign. Keep long-term memory retired and limit `user_preferences` to thread replies and personas.
- Preserve admission → context → guards → generation → durable staging → Iris. Use Iris grafts for thread images. Drain workers and one finalizer per async command, draw or summary before closing clients. Preserve `/ready/runtime` and `chat_bot_worker_*`.

## Operations

Test with disposable services first. For approved work use `chatbotrs-ops` for runtime, config and deployment, and `stack-platform-ops` for secrets. Preserve master/manifest/read-only mirror authority. Use local `.env` only for development and exclude `kimi.env` from every environment. Deploy only [verified Dockerfile binaries](docs/RELEASE_VERSIONING.md#릴리즈-절차).
