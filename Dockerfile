# syntax=docker/dockerfile:1

FROM node:22-bookworm-slim AS web
WORKDIR /app/web
COPY web/package.json ./
RUN npm install
COPY web/ ./
RUN npm run build

FROM rust:1-bookworm AS chef
RUN cargo install cargo-chef --locked
WORKDIR /app

FROM chef AS planner
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
RUN cargo chef prepare --recipe-path recipe.json

FROM chef AS builder
COPY --from=planner /app/recipe.json recipe.json
RUN cargo chef cook --release --recipe-path recipe.json -p fp-server
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
RUN cargo build --release -p fp-server

FROM debian:bookworm-slim AS runtime
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd -r -m -d /data app
WORKDIR /app
COPY --from=builder /app/target/release/fp-server /usr/local/bin/fp-server
COPY --from=web /app/web/dist ./web/dist
ENV WEB_DIST=/app/web/dist
ENV PORT=3000
EXPOSE 3000
USER app
VOLUME ["/data"]
CMD ["fp-server", "/data"]
