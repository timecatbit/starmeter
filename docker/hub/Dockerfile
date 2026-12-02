FROM --platform=$BUILDPLATFORM node:22-slim AS ui-builder
WORKDIR /src
COPY app/package.json app/package-lock.json ./app/
RUN npm --prefix app ci
COPY app/vite.config.ts app/svelte.config.js app/tsconfig.json ./app/
COPY app/ui ./app/ui
COPY assets ./assets
RUN npm --prefix app run build

FROM rust:1.89-slim-bookworm AS builder
RUN apt-get update && apt-get install -y --no-install-recommends pkg-config libssl-dev ca-certificates && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY assets ./assets
COPY --from=ui-builder /src/app/ui/dist ./app/ui/dist
COPY app/src-tauri/Cargo.toml ./app/src-tauri/Cargo.toml
# Stub the Tauri app crate so Cargo loads the workspace manifest cleanly with --locked without compiling GUI deps.
RUN mkdir -p app/src-tauri/src && printf 'fn main() {}\n' > app/src-tauri/src/main.rs && printf 'fn main() {}\n' > app/src-tauri/build.rs
RUN cargo build --release --locked -p starmeter-hub

FROM debian:bookworm-slim
LABEL org.opencontainers.image.source="https://github.com/timecatbit/starmeter" \
      org.opencontainers.image.description="Starmeter Hub — self-hosted multi-machine AI usage aggregation server" \
      org.opencontainers.image.licenses="MIT"
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl libssl3 && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --create-home --home-dir /data starmeter \
    && mkdir -p /data && chown -R starmeter:starmeter /data
COPY --from=builder /src/target/release/starmeter-hub /usr/local/bin/starmeter-hub
USER starmeter
VOLUME ["/data"]
ENV STARMETER_HUB_LISTEN=0.0.0.0:9870
ENV STARMETER_HUB_DATA=/data
EXPOSE 9870
HEALTHCHECK --interval=30s --timeout=3s --start-period=5s --retries=3 \
    CMD curl -fsS http://127.0.0.1:9870/healthz || exit 1
ENTRYPOINT ["/usr/local/bin/starmeter-hub"]
