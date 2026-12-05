# syntax=docker/dockerfile:1.7
# Build from the workspace root using the same distroless layout as ping.

ARG RUST_VERSION=1.99
ARG DEBIAN_CODENAME=trixie
FROM rust:${RUST_VERSION}-${DEBIAN_CODENAME} AS chef
RUN cargo install cargo-chef --locked
WORKDIR /build
# Resolve the full dependency graph into recipe.json (changes only when a
# Cargo.toml / Cargo.lock changes, so the cook layer below caches well).
FROM chef AS planner
COPY . .
RUN cargo chef prepare --recipe-path recipe.json
FROM chef AS builder
# Pass 1: compile every dependency at the `dist` profile. Cached until
# recipe.json changes.
COPY --from=planner /build/recipe.json recipe.json
RUN cargo chef cook --profile dist --recipe-path recipe.json
# Pass 2: compile the application binary, then split debug info + strip.
COPY . .
RUN cargo build --profile dist --bin heartbeat \
 && objcopy --only-keep-debug target/dist/heartbeat target/dist/heartbeat.debug \
 && objcopy --strip-debug --add-gnu-debuglink=target/dist/heartbeat.debug target/dist/heartbeat \
 && mkdir -p /out && cp target/dist/heartbeat /out/heartbeat
# distroless/cc carries glibc + libgcc for a dynamically-linked Rust binary —
# no shell, no package manager, nothing writable outside /tmp.
FROM gcr.io/distroless/cc-debian13:nonroot AS runtime

LABEL org.opencontainers.image.title="heartbeat" \
      org.opencontainers.image.description="Minimal background heartbeat worker (rust-basics)" \
      org.opencontainers.image.vendor="wundernightmare" \
      org.opencontainers.image.source="https://github.com/wundernightmare/rust-basics" \
      org.opencontainers.image.licenses="UNLICENSED"

WORKDIR /app
COPY --from=builder --chown=65532:65532 /out/heartbeat ./heartbeat

# health/readiness + Prometheus /metrics
EXPOSE 8081

USER 65532:65532
ENTRYPOINT ["/app/heartbeat"]
