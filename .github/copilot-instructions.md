# ChatBotRs repository instructions

Before changing webhook admission, worker dispatch, paid-work admission, timeout handling, draw state, or provider error classification, read `docs/current/architecture/execution-partitions.md` and preserve its contracts.

## Execution ordering

- Use `ExecutionLane`, `ExecutionPartition`, and `ExecutionPartition::resolve` in `chatbot-features/src/types/execution_partition.rs` as the canonical execution-partition model.
- Do not make room/thread the default serialization unit for work with a reliable user identity.
- Preserve the concurrency matrix: cross-user standard work is parallel, one user's standard and draw work is parallel, and one user's same-lane work is ordered.
- Preserve the identity-less room/thread fallback. Do not synthesize a user identity to bypass it.
- Do not infer lanes independently in durable inbox, paid-work limiter, and handlers. Resolve once through the canonical builder and pass the typed result.
- Do not assemble persisted or limiter partition keys outside the canonical builder. In particular, do not copy the separator literal into consumers.
- Do not change the raw persisted encoding or SHA-256 representation without an explicit migration, compatibility plan, golden tests, rollout plan, and rollback plan.
- Do not solve head-of-line blocking only by increasing worker counts, queue sizes, or removing same-user ordering.

## Timeout and finalization

- Preserve `command.ask_timeout_ms >= AI_STREAM_TIMEOUT + command.cleanup_timeout_ms`.
- Use the shared timeout-budget calculator for defaults, normalization, startup validation, and runtime wiring.
- Reject an explicit worker profile that violates the budget. Do not silently overwrite explicit profile values.
- A timeout failure notice must use a cancellation-independent, bounded cleanup context, not the canceled generation context.
- If the timeout failure notice is delivered, mark the durable outcome terminal so the same webhook row does not call the provider again. Retry only when the notice could not be delivered.
- Keep lock release, quota cleanup, durable child completion, callbacks, channel close, and outcome recording exactly once under racing completion paths.

## Draw and provider behavior

- Do not classify image generation versus edit from prompt keywords such as `변경`, `삭제`, `this image`, `previous image`, `change`, or `remove`.
- Select edit mode only from actual image evidence: an attachment, an explicit image reply, or a valid current thread/open-chat draw `ImageState` containing image bytes.
- Do not reuse old room-root draw state implicitly. Metadata without image bytes is not edit evidence.
- Treat `CreateError::NoImage` as a request-level no-image outcome and exclude it from circuit-breaker failure accounting.
- Treat contradictory or malformed provider envelopes as breaker failures.
- Do not bypass, weaken, or reorder the output guard or safety recheck to make tests pass.

## Required verification

For concurrency or timeout changes, add or retain deterministic tests for the execution matrix, same-lane ordering, paid-work alignment, timeout boundaries, independent cleanup, and exactly-once finalization. Use real SQLite state DB tests for claim SQL, including retry barriers, identity-less legacy barriers, and competing claim workers. Run `bash scripts/ci/rust-gate.sh` (rustfmt, the clippy gate and the workspace tests) and the relevant SQLite state DB tests.
