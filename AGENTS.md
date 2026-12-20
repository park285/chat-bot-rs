# ChatBotRs

In iris-stack, apply stack rules once. If not loaded, use `../AGENTS.md` from this root (`../../../AGENTS.md` in `.worktrees/<group>/<repo>`).

## Verify

- Use the [change selector](scripts/ci/changed-checks.sh) for [fast-gate](.github/workflows/ci.yml). `chatbot/`, `crates/`, `configs/skills/` or root Cargo inputs → `RUST_GATE_PACKAGES=all bash scripts/ci/rust-gate.sh`. For tools/deploy alone select `chatbot-tools`. Use the gate's disposable Valkey, never a shared `TEST_VALKEY_ADDR`.
- Iterate with `cargo clippy -p <crate> --all-targets`. SQL → `cargo run -q -p chatbot-tools --locked -- check-sql`. Full local gate → `FULL_PRE_PUSH=true bash scripts/ci/pre-push-gate.sh`.
- [Persona](eval/persona/run-eval.sh) → check Bash/JS syntax and grade synthetic replies offline. `bash eval/persona/run-eval.sh plan ab` estimates calls only. Never drop `plan` without live usage approval.
- Fail warnings. No `#[allow]`, `#[expect]`, facades, wrappers or comments except machine directives. Keep Claude additions in untracked `CLAUDE.md` importing `@AGENTS.md`.

## Code Review Rules

- Use [workspace package names and paths](Cargo.toml). Normal dependencies point down; dev-dependencies must not introduce a cycle. Layers, omitting `chatbot-` from library names: `chat-bot` → service → commands → draw, mentioninbox → emoticon, media, quota → admin, features → claude, inbox, openaicompat, session, vertexai → provider → state, valkey → guard, market, observability → platform.
- Require HMAC v3 and canonical `X-Iris-Message-Id`. Commit inbox admission before 200; return 503 on persistence failure. Preserve restart durability and [partition order](docs/current/architecture/execution-partitions.md): room/thread plus user and lane when identified, room/thread alone without identity.
- [SQLite](README.md#sqlite-정본과-valkey-캐시) owns durable state and [session context](docs/current/LONG_TERM_MEMORY_RETIREMENT.md). Valkey suppresses duplicate notices. Keep one writer via `<STATE_DB_PATH>.lock`. HA needs session redesign. No long-term memory. Only thread replies and personas belong in `user_preferences`.
- Preserve admission → context → guards → generation → durable staging → Iris. Thread images use Iris grafts. Drain workers and one finalizer per async command, draw or summary before closing clients. Keep `/ready/runtime` and `chat_bot_worker_*`.

## Operations

Use `chatbotrs-ops` for runtime/config/deploy and `stack-platform-ops` for secrets. Test disposable services first. Preserve master/manifest/read-only mirror authority. Local `.env` is dev-only. Never consume `kimi.env`. Deploy only [verified Dockerfile binaries](docs/RELEASE_VERSIONING.md#릴리즈-절차).
