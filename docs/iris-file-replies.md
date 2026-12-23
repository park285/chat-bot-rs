# Iris generic file replies

ChatBotRs exposes Iris `type=file` as an optional reply capability without changing the existing
text/image `ReplySender` contract. The production `irisreply::Sender<T>` implements the capability
over `ReplyTransport` backed by `iris-client` (`iris-client-rs`).

Existing image and draw paths continue to use Kakao image replies because image replies and generic
file replies have different user-visible behavior. The only file reply entry point is
`irisreply::Sender::send_file`, which the model answer path uses for the bounded text
artifacts described later in this document.

## Payload source

```rust
let command = FileReplyCommand {
    room_id,
    file_name: "report.txt".to_string(),
    content_type: "text/plain".to_string(),
    data: Bytes::from_static(b"report body"),
    client_request_id: format!("chatbotrs:file:{canonical_message_id}:report-v1"),
    thread_id,
};
let outcome = sender.send_file(command, tracker).await?;
```

`Bytes` holds an immutable ref-counted payload buffer passed into `iris_client::ReplyFile::new`.
Its content and length remain unchanged across any bounded admission retries until `send_file`
returns.

## Required contracts

- `client_request_id` is mandatory in ChatBotRs's file reply adapter. It must be deterministic for the
  same semantic file reply and satisfy Iris's 8..160 byte ASCII contract.
- ChatBotRs가 파일 답변의 유한 앱 재시도를 소유합니다. Iris가 조회 가능한 request ID로 접수하면
  그 ID를 보존하고 이후 일시적인 확인 실패는 상태 조회만 재시도합니다. 접수 재전송과 상태 조회 재시도는
  같은 횟수 한도와 backoff를 쓰되 횟수는 따로 세며, 상태 조회 재시도는 접수된 뒤 처음부터 셉니다.
  원래 timeout/deadline 예산은 둘 다에 적용합니다.
  `iris-client`(`iris-client-rs`)의 일반 admission 시도는 앱 시도당 한 번이며,
  `401 AUTH_EPOCH_MISMATCH`에 한해서만 같은 논리 호출 안에서 epoch를 다시 조회하고 최대 한 번 재서명합니다.
  epoch 조회·재서명은 원래 deadline 안에서 수행하고, bootstrap 실패 시 보호 요청은 보내지 않습니다.
  접수 전 재전송은 같은 `client_request_id`·파일 metadata·바이트를 유지하며 multipart boundary만 달라질 수 있습니다.
  기존 결과 불명 처리는 바꾸지 않습니다.
- A valid numeric `threadId` is preserved for file replies, but the outbound `threadScope` is always
  normalized to Kakao's file-reply scope `2`. Inbound scope `3` must never leak into the multipart
  metadata. Invalid or missing thread IDs continue to downgrade to the room root without a scope.
- Queued replies are confirmed through `/reply-status`; a missing accepted response is an error, not
  a successful no-op. Confirmation ends 35 seconds after admission, including retries of failed status
  reads. A reply still unconfirmed at that point has an unknown outcome and is not sent again.
- `iris-client` validates file name, MIME type, size, digest, multipart envelope,
  per-attempt body, and admission cancellation.
- The Iris limits are one file, 30 MiB maximum file size, 31 MiB maximum multipart body, 64 KiB
  metadata, 255 UTF-8 bytes for the file name and 127 bytes for the MIME type.

## Model-generated artifacts

When strict structured outputs are available, the normal `!질문` path can select
`response_mode: artifact`. Supported formats are `html`, `txt`, `csv`, and `code`; PDF and binary
generation are not supported. Short code remains a normal Markdown answer unless the user asks for
a downloadable file or the source is materially less usable in chat.

The model returns UTF-8 source, a base file name, and an allowlisted format. It cannot provide a
filesystem path, URL, MIME type, or executable action. The application owns the remaining contract:

- source is limited to 128 KiB and one artifact per answer;
- HTML is parsed as a fragment, active/resource-loading subtrees and attributes are removed, and a
  static document with a restrictive CSP is produced;
- CSV is parsed and reserialized, with spreadsheet formula-leading cells escaped;
- code languages and extensions are mapped by a fixed allowlist, and code is never executed;
- file names reject path separators, controls, and mismatched extensions;
- exact sanitized bytes are atomically staged with usage in `question_reply_outbox` before delivery;
- `ClientRequestID` is derived from the canonical message identity and artifact digest;
- confirmed fresh/duplicate/conflict delivery uses the same outbox state machine as text answers;
- finalized, blocked, and session-deletion transitions scrub artifact bytes immediately, while retention
  removes terminal tombstones on the existing schedule.

If strict structured outputs, durable outbox persistence, or confirmed Iris file delivery is
unavailable, artifact delivery fails closed. Providers without strict structured output support keep
the existing text answer behavior and are not told that artifact generation is available.
