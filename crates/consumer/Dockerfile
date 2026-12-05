# syntax=docker/dockerfile:1.7
# Build from the workspace root using the tasks image's static Kafka linkage.

ARG RUST_VERSION=1.99
ARG DEBIAN_CODENAME=trixie

FROM rust:${RUST_VERSION}-${DEBIAN_CODENAME} AS chef
RUN cargo install cargo-chef --locked
WORKDIR /build

FROM chef AS planner
COPY . .
RUN cargo chef prepare --recipe-path recipe.json

FROM chef AS builder
COPY --from=planner /build/recipe.json recipe.json
RUN cargo chef cook --profile dist --recipe-path recipe.json
COPY . .
RUN cargo build --profile dist --bin consumer \
 && objcopy --only-keep-debug target/dist/consumer target/dist/consumer.debug \
 && objcopy --strip-debug --add-gnu-debuglink=target/dist/consumer.debug target/dist/consumer \
 && mkdir -p /out && cp target/dist/consumer /out/consumer

FROM gcr.io/distroless/cc-debian13:nonroot AS runtime

LABEL org.opencontainers.image.title="consumer" \
      org.opencontainers.image.description="Kafka consumer worker for task.created events (rust-basics)" \
      org.opencontainers.image.vendor="wundernightmare" \
      org.opencontainers.image.source="https://github.com/wundernightmare/rust-basics" \
      org.opencontainers.image.licenses="UNLICENSED"

WORKDIR /app
COPY --from=builder --chown=65532:65532 /out/consumer ./consumer

# Health/metrics HTTP (Prometheus /metrics on the same port)
EXPOSE 8083

USER 65532:65532
ENTRYPOINT ["/app/consumer"]
