# Mora Photos v0.4 — Synology DS920+ (linux/amd64) production image
# Build:  docker compose -f docker-compose.nas.yml build
#
# Rust: edition 2024 let-chains need >= 1.88 and locked deps need >= 1.89,
# so the builder tracks current stable instead of 1.86.

FROM rust:1-bookworm AS core
WORKDIR /src
COPY Cargo.* ./
COPY crates ./crates
RUN cargo build --release -p mora-cli

FROM node:22-slim AS web
WORKDIR /web
RUN corepack enable
COPY web/package.json web/pnpm-lock.yaml ./
RUN pnpm install --frozen-lockfile
COPY web/ ./
RUN pnpm build

FROM debian:bookworm-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates \
 && rm -rf /var/lib/apt/lists/*
COPY --from=core /src/target/release/mora /usr/local/bin/mora
COPY --from=web /web/dist /app/web
ENV MORA_BIND=0.0.0.0:2288 \
    MORA_DB=/data/mora.db \
    MORA_CACHE_DIR=/cache \
    MORA_WEB_DIST=/app/web
EXPOSE 2288
VOLUME ["/data", "/cache"]
ENTRYPOINT ["mora"]
CMD ["serve"]
