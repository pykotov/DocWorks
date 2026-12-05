# syntax=docker/dockerfile:1

# ---------------------------------------------------------------------------
# Stage 1: release build
# ---------------------------------------------------------------------------
FROM rust:1.96-slim-bookworm AS builder

WORKDIR /app

# Cargo metadata first (layer cache), then sources.
COPY Cargo.toml Cargo.lock ./
COPY src ./src

RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/app/target \
    cargo build --release

# ---------------------------------------------------------------------------
# Stage 2: runtime
# ---------------------------------------------------------------------------
FROM debian:bookworm-slim AS runtime

# curl — healthcheck; libstdc++6 — libpdfium; libfreetype6 — font shaping.
RUN apt-get update && apt-get install -y --no-install-recommends \
        ca-certificates \
        curl \
        libstdc++6 \
        libfreetype6 \
    && rm -rf /var/lib/apt/lists/*

# Prebuilt pdfium 8125 (matches the pdfium_8125 API used by pdfium-render 0.9.6).
# Extracted to /usr/local/lib so the dynamic loader finds libpdfium.so.
RUN curl -fsSL \
        -o /tmp/pdfium.tgz \
        "https://github.com/bblanchon/pdfium-binaries/releases/download/chromium/8125/pdfium-linux-x64.tgz" \
    && mkdir -p /usr/local/lib \
    && tar -xzf /tmp/pdfium.tgz -C /usr/local/lib \
    && rm -f /tmp/pdfium.tgz \
    && ldconfig

# Application: binary + local OCR models + markdown fonts.
RUN useradd -m appuser
WORKDIR /app
COPY --from=builder /app/target/release/docworks /app/docworks
COPY models/ /app/models/
COPY fonts/ /app/fonts/
# Default root for server-side file parameters (mount a volume here).
RUN mkdir -p /srv/docs
USER appuser

# Security: the service binds 127.0.0.1 only by default.
# - DOCWORKS_API_KEY=<key> enables auth (X-API-Key / Authorization: Bearer header)
#   and automatically opens the port on all interfaces.
# - DOCWORKS_ALLOW_PUBLIC_BIND=1 (or true/yes/on) binds all interfaces WITHOUT auth
#   — an explicit operator decision, not recommended.
ENV DOCWORKS_FILE_ROOT=/srv/docs \
    DOCWORKS_FONTS_DIR=fonts \
    DOCWORKS_OCR_MODELS_DIR=models \
    DOCWORKS_PORT=12549

EXPOSE 12549

HEALTHCHECK --interval=30s --timeout=5s --start-period=15s \
    CMD curl -fsS http://127.0.0.1:12549/health || exit 1

ENTRYPOINT ["/app/docworks"]
