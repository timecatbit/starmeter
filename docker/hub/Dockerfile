FROM rust:1.89-slim AS builder
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
RUN cargo build --release --locked -p starmeter-hub

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/*
COPY --from=builder /src/target/release/starmeter-hub /usr/local/bin/starmeter-hub
VOLUME ["/data"]
ENV STARMETER_HUB_LISTEN=0.0.0.0:9870
ENV STARMETER_HUB_DATA=/data
EXPOSE 9870
ENTRYPOINT ["/usr/local/bin/starmeter-hub"]
