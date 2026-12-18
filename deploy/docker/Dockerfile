# syntax=docker/dockerfile:1.29.0@sha256:572cebbc2b15e6f84c077742952674889cb63cd5e9b80abdffcbe587b6f19183
FROM --platform=$BUILDPLATFORM docker.io/library/rust:1.100.1-slim-trixie@sha256:391b75c3f92c9be38199a8c5b93a4e05394f1b33e288aac99f327706f918a578 AS toolchain

ARG TARGETARCH
ARG CARGO_AUDITABLE_VERSION=0.7.8
WORKDIR /src
COPY --link rust-toolchain.toml ./
COPY --link deploy/docker/cross-toolchain.sh /usr/local/bin/cross-toolchain
RUN build_arch="$(dpkg --print-architecture)" && \
    cross-toolchain "$TARGETARCH" "$build_arch" /usr/local/share/chatbotrs/target.env
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    toolchain="$(rustup show active-toolchain)" && \
    cargo "+${toolchain%% *}" install --locked --version "$CARGO_AUDITABLE_VERSION" cargo-auditable

FROM toolchain AS build

COPY --link deploy/docker/check-glibc.sh /usr/local/bin/check-glibc
COPY --link Cargo.toml Cargo.lock ./
COPY --link chatbot ./chatbot
COPY --link chatbot-admin ./chatbot-admin
COPY --link chatbot-claude ./chatbot-claude
COPY --link chatbot-commands ./chatbot-commands
COPY --link chatbot-draw ./chatbot-draw
COPY --link chatbot-emoticon ./chatbot-emoticon
COPY --link chatbot-features ./chatbot-features
COPY --link chatbot-guard ./chatbot-guard
COPY --link chatbot-inbox ./chatbot-inbox
COPY --link chatbot-market ./chatbot-market
COPY --link chatbot-media ./chatbot-media
COPY --link chatbot-mentioninbox ./chatbot-mentioninbox
COPY --link chatbot-observability ./chatbot-observability
COPY --link chatbot-openaicompat ./chatbot-openaicompat
COPY --link chatbot-platform ./chatbot-platform
COPY --link chatbot-provider ./chatbot-provider
COPY --link chatbot-quota ./chatbot-quota
COPY --link chatbot-service ./chatbot-service
COPY --link chatbot-session ./chatbot-session
COPY --link chatbot-state ./chatbot-state
COPY --link chatbot-valkey ./chatbot-valkey
COPY --link chatbot-vertexai ./chatbot-vertexai
COPY --link tools/chatbot-tools ./tools/chatbot-tools
COPY --link configs ./configs
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,target=/usr/local/cargo/git,sharing=locked \
    --mount=type=cache,target=/src/target,sharing=locked \
    . /usr/local/share/chatbotrs/target.env && \
    cargo auditable build --locked --release -p chat-bot --bin chat-bot --bin healthcheck && \
    install -d /out && \
    sha256sum Cargo.lock | cut -d ' ' -f 1 > /out/cargo-lock.sha256 && \
    for binary in chat-bot healthcheck; do \
      "$OBJCOPY" --add-section .chatbotrs.cargo-lock=/out/cargo-lock.sha256 \
        --set-section-flags .chatbotrs.cargo-lock=noload,readonly \
        "target/$CARGO_BUILD_TARGET/release/$binary" "/out/$binary"; \
    done && \
    check-glibc "$READELF" 2.39 /out/chat-bot /out/healthcheck

FROM --platform=$BUILDPLATFORM docker.io/library/rust:1.100.1-slim-trixie@sha256:391b75c3f92c9be38199a8c5b93a4e05394f1b33e288aac99f327706f918a578 AS config-assets

COPY --link configs/ /out/configs/
RUN find /out/configs -type d -exec chmod 0755 {} + && \
    find /out/configs -type f -exec chmod 0644 {} + && \
    printf 'app:x:1000:1000:app:/tmp:/sbin/nologin\n' > /out/passwd && \
    printf 'app:x:1000:\n' > /out/group

FROM gcr.io/distroless/cc-debian13@sha256:d3060f1f46d2e4b2e11b5dfc1244df4402ec9f3e3cc2ecca5eae6bd1ee76890a AS bot

ARG VERSION=dev
ARG REVISION=unknown
ARG CREATED=unknown
LABEL org.opencontainers.image.title="chat-bot-rs" \
      org.opencontainers.image.source="https://github.com/park285/chat-bot-rs" \
      org.opencontainers.image.version="${VERSION}" \
      org.opencontainers.image.revision="${REVISION}" \
      org.opencontainers.image.created="${CREATED}"

ENV TZ=Asia/Seoul
WORKDIR /app

COPY --from=config-assets --link /out/passwd /etc/passwd
COPY --from=config-assets --link /out/group /etc/group
COPY --from=config-assets --chown=1000:1000 --link /out/configs/ /app/configs/
COPY --from=build --chown=1000:1000 --link /out/chat-bot /app/chat-bot
COPY --from=build --chown=1000:1000 --link /out/healthcheck /app/healthcheck

EXPOSE 31001/tcp 31001/udp 31091/tcp
USER 1000:1000
ENTRYPOINT ["/app/chat-bot"]
