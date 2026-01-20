# Build stage - use nightly-bookworm for edition2024 + matching glibc
FROM rustlang/rust:nightly-bookworm AS builder

WORKDIR /app

# Copy manifests, source, and migrations
COPY fly-benchmark-engine/Cargo.toml fly-benchmark-engine/Cargo.lock ./
COPY fly-benchmark-engine/src ./src
COPY fly-benchmark-engine/migrations ./migrations

# Build release binary
RUN cargo build --release --bin fly-bench

# Build stage for redlite server binary
FROM rustlang/rust:nightly-bookworm AS redlite-builder

WORKDIR /build
COPY redlite/crates /build/crates
WORKDIR /build/crates/redlite
RUN cargo build --release --bin redlite

# Build stage for redlite Python SDK
FROM python:3.11-slim AS python-builder

RUN apt-get update && apt-get install -y curl build-essential && rm -rf /var/lib/apt/lists/*
RUN curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
ENV PATH="/root/.cargo/bin:${PATH}"
RUN pip install maturin

WORKDIR /build
COPY redlite/sdks/redlite-python /build/sdks/redlite-python
COPY redlite/crates /build/crates
WORKDIR /build/sdks/redlite-python
RUN maturin build --release -o /wheels

# Runtime stage - minimal image
FROM debian:bookworm-slim

WORKDIR /app

# Install runtime dependencies including Python for benchmark scripts
RUN apt-get update && apt-get install -y \
    ca-certificates \
    curl \
    python3 \
    python3-pip \
    python3-venv \
    && apt-get clean \
    && rm -rf /var/lib/apt/lists/*

# Create a Python virtual environment for benchmark dependencies
RUN python3 -m venv /opt/bench-venv
ENV PATH="/opt/bench-venv/bin:${PATH}"

# Install common benchmark dependencies
RUN pip install --no-cache-dir click pyyaml rich redis

# Copy and install redlite wheel from python-builder
COPY --from=python-builder /wheels/*.whl /tmp/
RUN pip install /tmp/*.whl && rm /tmp/*.whl

# Copy redlite server binary from redlite-builder
COPY --from=redlite-builder /build/crates/redlite/target/release/redlite /usr/local/bin/redlite

# Install Litestream for SQLite replication to Tigris
RUN curl -L https://github.com/benbjohnson/litestream/releases/download/v0.3.13/litestream-v0.3.13-linux-amd64.tar.gz \
    | tar xz -C /usr/local/bin litestream

# Install flyctl for machine discovery
RUN curl -L https://fly.io/install.sh | sh
ENV PATH="/root/.fly/bin:${PATH}"

# Create temp directory for uploaded binaries
RUN mkdir -p /tmp/binaries && chmod 777 /tmp/binaries

# Create data directory for orchestrator database (Phase 2.6)
RUN mkdir -p /data && chmod 777 /data
VOLUME ["/data"]

# Copy binary and migrations from builder
COPY --from=builder /app/target/release/fly-bench /usr/local/bin/fly-bench
COPY --from=builder /app/migrations /app/migrations

# Copy Litestream configuration
COPY fly-benchmark-engine/litestream.yml /etc/litestream.yml

# Runner listens on port 4444 by default
EXPOSE 4444

# Default: runner mode on port 4444
# Override with: fly machine run --command "fly-bench orchestrator -p 8080"
CMD ["fly-bench", "runner", "-p", "4444"]
